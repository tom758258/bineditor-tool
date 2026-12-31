"""Native Windows ZIP or Linux AppImage packaging and verification."""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import sys
import struct
import subprocess
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
PRODUCT = "bineditor-tool"
EXE = "BinEditor Tool.exe"
TARGET = "x86_64-pc-windows-msvc"
STAGED = Path("dist/windows-x64")
RELEASE = Path("release")
ICON = Path("apps/desktop/assets/bineditor-icon.ico")
NOTICE = Path("THIRD_PARTY_NOTICES.txt")
LICENSE_FILES = (
    "Desktop-direct.txt", "Egui-MIT.txt", "Image-MIT.txt",
    "JSON-MIT.txt", "JetBrainsMono-OFL.txt", "NotoSansTC-OFL.txt",
    "PulldownCmark-MIT.txt", "README.md", "THIRD_PARTY_LICENSES.txt",
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def plain(path):
    require(path.is_file() and not path.is_symlink(), f"Missing or invalid required file: {path.name}")
    require(path.stat().st_size > 0, f"Empty required file: {path.name}")
    return path.read_bytes()


def workspace_version(root):
    manifest = tomllib.loads(plain(root / "Cargo.toml").decode())
    version = manifest["workspace"]["package"]["version"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version), "Expected numeric product version")
    lock = tomllib.loads(plain(root / "Cargo.lock").decode())
    desktops = [p["version"] for p in lock["package"] if p["name"] == "bineditor-tool-desktop"]
    cores = [p["version"] for p in lock["package"] if p["name"] == "bineditor-tool-core"]
    require(desktops == cores == [version], "Workspace and lockfile versions differ")
    return version


def source_commit(root):
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    require(re.fullmatch(r"[0-9a-f]{40}", head), "Cannot identify source commit")
    require(subprocess.run(["git", "diff", "--quiet", "HEAD"], cwd=root).returncode == 0,
            "Tracked source has unsaved changes; build a committed revision")
    require(not subprocess.check_output(["git", "ls-files", "--others", "--exclude-standard"], cwd=root),
            "Untracked source files; build a clean revision")
    return head


def unpack(data, fmt, offset):
    size = struct.calcsize(fmt)
    require(0 <= offset <= len(data) - size, "Invalid PE or icon resource bounds")
    return struct.unpack_from(fmt, data, offset)


def pe_resources(data):
    """Read only PE32+ resource directories; no execution or platform dependency."""
    require(data[:2] == b"MZ", "Expected Windows EXE")
    (pe,) = unpack(data, "<I", 0x3C)
    require(data[pe:pe + 4] == b"PE\0\0", "Invalid PE signature")
    machine, count, _, _, _, optional_size, characteristics = unpack(data, "<HHIIIHH", pe + 4)
    require(machine == 0x8664 and characteristics & 2 and not characteristics & 0x2000,
            "Expected Windows x64 executable")
    optional = pe + 24
    require(optional_size >= 136 and unpack(data, "<H", optional) == (0x20B,),
            "Expected PE32+ executable")
    require(unpack(data, "<H", optional + 68) == (2,), "Expected Windows GUI subsystem (Release executable)")
    require(unpack(data, "<I", optional + 108)[0] >= 3, "Missing PE resource directory")
    resource_rva, resource_size = unpack(data, "<II", optional + 112 + 2 * 8)
    require(resource_rva and resource_size, "Missing PE resources")
    sections = []
    for i in range(count):
        offset = optional + optional_size + 40 * i
        _, virtual, raw_size, raw = unpack(data, "<IIII", offset + 8)
        sections.append((virtual, raw, raw_size))
    def locate(rva, size):
        for virtual, raw, raw_size in sections:
            if virtual <= rva and rva - virtual <= raw_size and size <= raw_size - (rva - virtual):
                offset = raw + rva - virtual
                require(offset + size <= len(data), "Truncated PE resource")
                return offset
        raise ValueError("Invalid PE resource address")
    base = locate(resource_rva, resource_size)
    def directory(relative):
        require(0 <= relative <= resource_size - 16, "Invalid resource directory")
        named, ids = unpack(data, "<HH", base + relative + 12)
        require(relative + 16 + (named + ids) * 8 <= resource_size, "Truncated resource directory")
        result = {}
        for i in range(named, named + ids):
            name, entry = unpack(data, "<II", base + relative + 16 + i * 8)
            require(not name & 0x80000000 and name not in result, "Unexpected resource identifier")
            result[name] = (bool(entry & 0x80000000), entry & 0x7FFFFFFF)
        return result
    result = {}
    for kind, expected in ((3, "icon"), (14, "group icon"), (16, "version")):
        node = directory(0).get(kind)
        require(node and node[0], f"Missing {expected} resource")
        for rid, (branch, child) in directory(node[1]).items():
            require(branch, "Invalid resource entry")
            for language, (nested, leaf) in directory(child).items():
                require(not nested and leaf <= resource_size - 16, "Invalid resource leaf")
                rva, size = unpack(data, "<II", base + leaf)
                offset = locate(rva, size)
                result[(kind, rid, language)] = data[offset:offset+size]
    return result


def icon_entries(ico):
    reserved, kind, count = unpack(ico, "<HHH", 0)
    require((reserved, kind, count) == (0, 1, 15), "Expected original 15-size ICO")
    result = []
    for i in range(count):
        offset = 6 + i * 16
        header = unpack(ico, "<BBBBHHI", offset)
        (start,) = unpack(ico, "<I", offset + 12)
        size = header[-1]
        require(header[5] == 32 and start + size <= len(ico), "Invalid original ICO layer")
        result.append((header, ico[start:start+size]))
    require(len({h[0] or 256 for h, _ in result}) == count, "Duplicate ICO dimensions")
    return result


def validate_exe(data, version, ico):
    resources = pe_resources(data)
    groups = [(k, v) for k, v in resources.items() if k[0] == 14]
    expected = icon_entries(ico)
    require(len(groups) == 1, "Expected one application icon group")
    (_, _, language), group = groups[0]
    require(unpack(group, "<HHH", 0) == (0, 1, len(expected))
            and len(group) == 6 + len(expected) * 14, "Wrong EXE icon group")
    for i, (header, original) in enumerate(expected):
        item = unpack(group, "<BBBBHHIH", 6 + i * 14)
        require(item[:-1] == header and resources.get((3, item[-1], language)) == original,
                "Embedded icon differs from approved ICO")
    versions = [v for k, v in resources.items() if k[0] == 16]
    require(len(versions) == 1, "Missing or ambiguous version resource")
    raw = versions[0]
    length, value_length, typ = unpack(raw, "<HHH", 0)
    key = "VS_VERSION_INFO\0".encode("utf-16le")
    require(length == len(raw) and value_length == 52 and typ == 0 and raw[6:6+len(key)] == key,
            "Invalid version resource")
    offset = (6 + len(key) + 3) & ~3
    fixed = unpack(raw, "<13I", offset)
    major, minor, patch = map(int, version.split("."))
    expected_ms, expected_ls = (major << 16) | minor, patch << 16
    require(fixed[0] == 0xFEEF04BD and fixed[2:6] == (expected_ms, expected_ls, expected_ms, expected_ls),
            "Windows file/product version mismatch")
    def children(start, end):
        while start < end:
            if end - start < 6 and not any(raw[start:end]):
                break
            total, units, value_type = unpack(raw, "<HHH", start)
            limit = start + total
            require(total >= 6 and limit <= end, "Invalid version string block")
            at = start + 6
            while at + 2 <= limit and raw[at:at+2] != b"\0\0":
                at += 2
            require(at + 2 <= limit, "Unterminated version string key")
            name = raw[start+6:at].decode("utf-16le")
            value_at = (at + 2 + 3) & ~3
            value_end = value_at + units * (2 if value_type else 1)
            require(value_end <= limit, "Truncated version string value")
            yield name, raw[value_at:value_end], (value_end + 3) & ~3, limit
            start = (limit + 3) & ~3
    strings = {}
    for name, _, child, end in children((offset + value_length + 3) & ~3, length):
        if name != "StringFileInfo":
            continue
        for _, _, table, table_end in children(child, end):
            for key, value, _, _ in children(table, table_end):
                decoded = value.decode("utf-16le").rstrip("\0")
                require(key not in strings or strings[key] == decoded, "Conflicting version strings")
                strings[key] = decoded
    require(strings.get("ProductName") == "BinEditor Tool"
            and strings.get("FileDescription") == "BinEditor Tool"
            and strings.get("FileVersion") == version
            and strings.get("ProductVersion") == version, "Windows name/version strings mismatch")


def build_receipt(root, exe, target=TARGET):
    version = workspace_version(root)
    data = plain(exe)
    if target == TARGET:
        validate_exe(data, version, plain(root / ICON))
    else:
        from linux_package import validate_elf
        validate_elf(exe, data)
    return {"version": version, "target": target, "commit": source_commit(root),
            "lock_sha256": digest(plain(root / "Cargo.lock")), "exe_sha256": digest(data)}


def staged_payload(root):
    stage = root / STAGED
    receipt = json.loads(plain(stage / "build.json"))
    require({p.name for p in stage.iterdir()} == {EXE, "build.json"},
            "Unexpected files in build staging directory")
    exe = stage / EXE
    data = plain(exe)
    expected = build_receipt(root, exe)
    require(receipt == expected, "Build receipt or executable changed")
    files = {EXE: data, "LICENSE": plain(root / "LICENSE"),
             NOTICE.name: plain(root / NOTICE)}
    require({p.name for p in (root / "licenses").iterdir()} == set(LICENSE_FILES),
            "Unexpected or missing license files; check the distribution list")
    files.update({f"licenses/{name}": plain(root / "licenses" / name) for name in LICENSE_FILES})
    return expected["version"], files


def verify_zip(path, version, files):
    root = f"{PRODUCT}-{version}/"
    expected = {root + name: data for name, data in files.items()}
    with zipfile.ZipFile(path) as archive:
        infos = archive.infolist()
        require(len(infos) == len(expected) and set(archive.namelist()) == set(expected),
                "Unexpected, duplicate or missing ZIP entries")
        for info in infos:
            require(not info.is_dir() and not stat.S_ISLNK(info.external_attr >> 16)
                    and archive.read(info) == expected[info.filename],
                    f"ZIP entry differs from staged source: {info.filename}")


def package(root=ROOT):
    version, files = staged_payload(root)
    dest = root / RELEASE
    dest.mkdir(exist_ok=True)
    filename = f"{PRODUCT}-{version}-windows-x64.zip"
    path = dest / filename
    checksum = dest / "checksums.txt"
    require(not path.exists() and not checksum.exists(), "Release output already exists; move it before packaging")
    with tempfile.NamedTemporaryFile(prefix=filename + "-", suffix=".tmp", dir=dest, delete=False) as stream:
        temporary = Path(stream.name)
    try:
        with zipfile.ZipFile(temporary, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in files.items():
                archive.writestr(f"{PRODUCT}-{version}/{name}", data)
        verify_zip(temporary, version, files)
        temporary.rename(path)
        with checksum.open("x", encoding="utf-8", newline="\n") as stream:
            stream.write(f"{digest(plain(path))}  {filename}\n")
    finally:
        temporary.unlink(missing_ok=True)
    return path


def verify_candidate(root=ROOT):
    version, files = staged_payload(root)
    path = root / RELEASE / f"{PRODUCT}-{version}-windows-x64.zip"
    checksum = root / RELEASE / "checksums.txt"
    require(plain(checksum) == f"{digest(plain(path))}  {path.name}\n".encode(), "Release ZIP checksum mismatch")
    verify_zip(path, version, files)
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true", help="Verify the existing package without rebuilding")
    args = parser.parse_args()
    if sys.platform == "linux":
        from linux_package import release
        print(release(ROOT, args.verify))
    else:
        require(sys.platform == "win32", "Unsupported release host")
        print(verify_candidate() if args.verify else package())


if __name__ == "__main__":
    main()
