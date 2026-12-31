"""Build a Type 2 AppImage from the native, committed desktop build."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from release_package import LICENSE_FILES, PRODUCT, RELEASE, build_receipt, digest, plain, require

TARGET = "x86_64-unknown-linux-gnu"
STAGED = Path("dist/linux-x86_64")
EXE = PRODUCT
APP_ID = "io.github.tom758258.bineditor-tool"
DESKTOP = APP_ID + ".desktop"
ICON = APP_ID + ".png"
DOC = Path("usr/share/doc") / PRODUCT
BIN = Path("usr/bin") / EXE
LINKS = {"AppRun": str(BIN), ".DirIcon": ICON, DESKTOP: "usr/share/applications/" + DESKTOP,
         ICON: "usr/share/icons/hicolor/256x256/apps/" + ICON}


def validate_elf(path, data):
    require(len(data) >= 64 and data[:7] == b"\x7fELF\x02\x01\x01"
            and data[16:18] in (b"\x02\0", b"\x03\0") and data[18:20] == b"\x3e\0"
            and path.stat().st_mode & 0o100, "Expected executable x86_64 ELF")


def staged(root):
    stage = root / STAGED
    require(not stage.is_symlink() and {p.name for p in stage.iterdir()} == {EXE, "build.json"},
            "Unexpected Linux staging contents")
    receipt = json.loads(plain(stage / "build.json"))
    require(receipt == build_receipt(root, stage / EXE, TARGET), "Linux build receipt mismatch")
    return receipt["version"], stage / EXE


def resources(root, work):
    assets = root / "scripts/linux"
    desktop = plain(assets / DESKTOP)
    require(desktop.splitlines() == [b"[Desktop Entry]", b"Type=Application", b"Name=BinEditor Tool",
                                    b"Exec=" + EXE.encode(), b"Icon=" + APP_ID.encode(),
                                    b"Terminal=false", b"Categories=Utility;"], "Invalid desktop entry")
    png = work / ICON
    subprocess.run(["convert", root / "apps/desktop/assets/bineditor-icon.png",
                    "-resize", "256x256", "-strip", png], check=True)
    files = {DOC / "LICENSE": plain(root / "LICENSE"),
             DOC / "THIRD_PARTY_NOTICES.txt": plain(assets / "THIRD_PARTY_NOTICES.txt"),
             DOC / "licenses/Linux.txt": plain(assets / "Linux.txt"),
             Path(LINKS[DESKTOP]): desktop, Path(LINKS[ICON]): plain(png)}
    for name in LICENSE_FILES:
        files[DOC / "licenses" / name] = plain(root / "licenses" / name)
    return files


def check_dir(directory, files):
    actual = {p.relative_to(directory) for p in directory.rglob("*")
              if p.is_symlink() or not p.is_dir()}
    require(actual == set(files) | {Path(k) for k in LINKS} | {BIN}, "Unexpected AppDir contents")
    for link, target in LINKS.items():
        path = directory / link
        require(path.is_symlink() and str(path.readlink()) == target, f"Invalid link: {link}")
    for name, data in files.items():
        require(plain(directory / name) == data, f"Incorrect file: {name}")
    data = plain(directory / BIN)
    validate_elf(directory / BIN, data)
    return digest(data)


def program_bytes(exe, work):
    # linuxdeploy patches RUNPATH. Check code and read-only assets independently.
    output = work / "sections"
    subprocess.run(["objcopy", "-O", "binary", "-j", ".text", "-j", ".rodata",
                    exe, output], check=True)
    return digest(plain(output))


def assemble(work, exe, files, image):
    directory = work / "AppDir"
    for name, data in files.items():
        if DOC in name.parents:
            dest = directory / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
    binary = work / EXE
    shutil.copyfile(exe, binary)
    binary.chmod(0o755)
    entry = work / DESKTOP
    entry.write_bytes(files[Path(LINKS[DESKTOP])])
    env = dict(os.environ, OUTPUT=str(image), NO_STRIP="1", ARCH="x86_64")
    subprocess.run(["linuxdeploy", "--appdir", directory, "-e", binary, "-i", work / ICON,
                    "-d", entry, "--output", "appimage"], cwd=work, env=env, check=True)
    require(program_bytes(exe, work) == program_bytes(directory / BIN, work),
            "Program code or embedded data changed")
    return check_dir(directory, files)


def check_image(image, work, files, expected):
    data = plain(image)
    validate_elf(image, data)
    require(data[8:11] == b"AI\x02", "Expected Type 2 AppImage")
    require(b"github.com/AppImage/type2-runtime/commit/fedfad5" in data[:1024 * 1024],
            "Unreviewed AppImage runtime; check its licenses before distribution")
    env = os.environ.copy()
    env.pop("APPIMAGE_EXTRACT_AND_RUN", None)
    subprocess.run([image, "--appimage-extract"], cwd=work, env=env, check=True,
                   stdout=subprocess.DEVNULL)
    require(check_dir(work / "squashfs-root", files) == expected, "Packaged executable differs")


def release(root, verify):
    version, exe = staged(root)
    dest = root / RELEASE
    name = f"{PRODUCT}-{version}-linux-x86_64.AppImage"
    output, checksum = dest / name, dest / "checksums.txt"
    # Keep the trusted local digest separate from both distributed files.
    record = root / "dist/linux-appimage.json"
    build = digest(plain(root / STAGED / "build.json"))
    if not verify:
        require(not any(os.path.lexists(p) for p in (output, checksum, record)),
                "Existing release or receipt; move it before packaging")
        dest.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root / "dist") as tmp:
        work = Path(tmp)
        files = resources(root, work)
        if verify:
            info = json.loads(plain(record))
            sha = digest(plain(output))
            require(info["build"] == build and sha == info["sha256"]
                    and plain(checksum) == f"{sha}  {name}\n".encode(),
                    "AppImage checksum mismatch")
            check_image(output, work, files, info["program"])
        else:
            image = work / name
            previous = os.umask(0o022)
            try:
                program = assemble(work, exe, files, image)
            finally:
                os.umask(previous)
            check_image(image, work, files, program)
            sha = digest(plain(image))
            summary = work / "checksums.txt"
            summary.write_bytes(f"{sha}  {name}\n".encode())
            receipt = work / "package.json"
            receipt.write_text(json.dumps({"build": build, "sha256": sha, "program": program}), encoding="utf-8")
            linked = []
            try:
                for source, path in ((receipt, record), (image, output), (summary, checksum)):
                    os.link(source, path)
                    linked.append((source, path))
            except OSError:
                for source, path in linked:
                    if path.exists() and source.samefile(path):
                        path.unlink()
                raise
    return output
