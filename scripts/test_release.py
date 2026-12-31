"""Direct package boundary checks with small synthetic PE, ZIP and ELF fixtures."""
import json
from pathlib import Path
import sys
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import release_package as release


def synthetic_ico():
    header = bytearray(struct.pack("<HHH", 0, 1, 15))
    pixels = b"DIB synthetic"
    start = 6 + 16 * 15
    for i in range(15):
        n = 16 + i
        header += struct.pack("<BBBBHHII", n, n, 0, 0, 1, 32, len(pixels), start + i * len(pixels))
    return bytes(header) + pixels * 15


def synthetic_pe(ico, version=(0, 1, 0), machine=0x8664, subsystem=2):
    # Valid shape of the Windows resource tree, using deliberately non-image fixture bytes.
    entries = release.icon_entries(ico)
    group = struct.pack("<HHH", 0, 1, len(entries))
    images = {}
    for i, (header, pixels) in enumerate(entries, 1):
        group += struct.pack("<BBBBHHIH", *header, i)
        images[i] = pixels
    a, b, c = version
    fixed = struct.pack("<13I", 0xFEEF04BD, 0x10000, a << 16 | b, c << 16,
                        a << 16 | b, c << 16, 0, 0, 0x40004, 1, 0, 0, 0)
    def block(name, value=b"", children=b"", binary=False):
        typ = 0 if binary else 1
        key = (name + "\0").encode("utf-16le")
        content = b"\0" * 6 + key
        content += b"\0" * (-len(content) % 4) + value
        if children:
            content += b"\0" * (-len(content) % 4) + children
        result = struct.pack("<HHH", len(content), len(value) if binary else len(value)//2, typ) + content[6:]
        return result
    version_text = ".".join(map(str, version))
    fields = b""
    for name, value in [("ProductName","BinEditor Tool"),("FileDescription","BinEditor Tool"),("FileVersion",version_text),("ProductVersion",version_text)]:
        fields += b"\0" * (-len(fields) % 4) + block(name, (value+"\0").encode("utf-16le"))
    raw = block("VS_VERSION_INFO", fixed, block("StringFileInfo", children=block("040904B0",children=fields)), binary=True)
    rsrc = bytearray()
    def reserve(size):
        offset = len(rsrc)
        rsrc.extend(b"\0" * size)
        return offset
    def directory(mapping, depth=0):
        here = reserve(16 + 8 * len(mapping))
        struct.pack_into("<HH", rsrc, here + 12, 0, len(mapping))
        for i, (name, value) in enumerate(sorted(mapping.items())):
            if isinstance(value, dict):
                entry = directory(value, depth + 1) | 0x80000000
            else:
                leaf = reserve(16)
                data = reserve(len(value))
                rsrc[data:data+len(value)] = value
                struct.pack_into("<IIII", rsrc, leaf, 0x1000 + data, len(value), 0, 0)
                entry = leaf
            struct.pack_into("<II", rsrc, here+16+8*i, name, entry)
        return here
    directory({3:{i:{1033:pixels} for i,pixels in images.items()},14:{1:{1033:group}},16:{1:{1033:raw}}})
    data = bytearray(0x200)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3c, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", data, 0x84, machine, 1, 0, 0, 0, 0xf0, 2)
    optional = 0x98
    struct.pack_into("<H", data, optional, 0x20b)
    struct.pack_into("<H", data, optional+68, subsystem)
    struct.pack_into("<I", data, optional+108, 16)
    struct.pack_into("<II", data, optional+128, 0x1000, len(rsrc))
    section = optional+0xf0
    data[section:section+5] = b".rsrc"
    struct.pack_into("<IIII", data, section+8, len(rsrc), 0x1000, len(rsrc), 0x200)
    return bytes(data + rsrc)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.root = Path(self.folder.name)
        self.ico = synthetic_ico()
        (self.root / release.ICON).parent.mkdir(parents=True)
        (self.root / release.ICON).write_bytes(self.ico)
        (self.root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.1.0"\n')
        (self.root / "Cargo.lock").write_text('[[package]]\nname = "bineditor-tool-core"\nversion = "0.1.0"\n[[package]]\nname = "bineditor-tool-desktop"\nversion = "0.1.0"\n')
        (self.root / "LICENSE").write_text("license")
        (self.root / release.NOTICE).write_text("notices")
        (self.root / "licenses").mkdir()
        for name in release.LICENSE_FILES:
            (self.root / "licenses" / name).write_text(name)
        self.stage = self.root / release.STAGED
        self.stage.mkdir(parents=True)
        self.exe = self.stage / release.EXE
        self.exe.write_bytes(synthetic_pe(self.ico))
        source = patch.object(release, "source_commit", return_value="a" * 40)
        source.start()
        self.addCleanup(source.stop)
        self.receipt = release.build_receipt(self.root, self.exe)
        (self.stage / "build.json").write_text(json.dumps(self.receipt))

    def test_exact_archive_and_checksum(self):
        self.root.joinpath("config").mkdir()
        local_files = {
            "local-config.flag": b"",
            "portable.flag": b"",
            "config/settings.json": b"{}",
            "config/state.json": b"{}",
            "config/bookmarks.json": b"{}",
        }
        for name, data in local_files.items():
            self.root.joinpath(name).write_bytes(data)
        path = release.package(self.root)
        self.assertEqual(path.name, "bineditor-tool-0.1.0-windows-x64.zip")
        self.assertEqual(path, release.verify_candidate(self.root))
        with zipfile.ZipFile(path) as z:
            prefix = "bineditor-tool-0.1.0/"
            expected = {prefix + name for name in (release.EXE, "LICENSE", release.NOTICE.name)}
            expected.update(prefix + "licenses/" + name for name in release.LICENSE_FILES)
            self.assertEqual(set(z.namelist()), expected)
            self.assertEqual(len(z.namelist()), len(expected))
        for name, data in local_files.items():
            self.assertEqual(self.root.joinpath(name).read_bytes(), data)

    def test_wrong_platform_version_or_icon(self):
        for data in [synthetic_pe(self.ico, machine=0x14c),
                     synthetic_pe(self.ico, version=(0, 2, 0)),
                     synthetic_pe(self.ico).replace(b"DIB synthetic", b"BAD synthetic", 1),
                     b"MZ"]:
            with self.subTest(data=data[:2]), self.assertRaises(ValueError):
                release.validate_exe(data, "0.1.0", self.ico)

    def test_console_executable_refused(self):
        with self.assertRaisesRegex(ValueError, "GUI subsystem"):
            release.validate_exe(synthetic_pe(self.ico, subsystem=3), "0.1.0", self.ico)

    def test_missing_license_and_extra_settings_refused(self):
        path = self.root / "licenses" / release.LICENSE_FILES[0]
        data = path.read_bytes()
        path.unlink()
        with self.assertRaises(ValueError):
            release.package(self.root)
        path.write_bytes(data)
        (self.stage / "settings.json").write_text("{}")
        with self.assertRaises(ValueError):
            release.package(self.root)

    def test_changed_executable_or_source_receipt_refused(self):
        self.exe.write_bytes(self.exe.read_bytes() + b"extra")
        with self.assertRaisesRegex(ValueError, "receipt"):
            release.package(self.root)

    def test_changed_zip_even_with_recomputed_checksum_refused(self):
        path = release.package(self.root)
        with zipfile.ZipFile(path, "a") as z:
            z.writestr("bineditor-tool-0.1.0/config/settings.json", "{}")
        (path.parent / "checksums.txt").write_text(f"{release.digest(path.read_bytes())}  {path.name}\n")
        with self.assertRaises(ValueError):
            release.verify_candidate(self.root)

    def test_lockfile_version_mismatch(self):
        (self.root/"Cargo.toml").write_text('[workspace.package]\nversion = "0.2.0"\n')
        with self.assertRaisesRegex(ValueError, "versions differ"):
            release.package(self.root)


@unittest.skipUnless(sys.platform == "linux", "Linux file modes and links")
class AppImageTests(unittest.TestCase):
    def setUp(self):
        import linux_package as linux
        self.linux = linux
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.exe = self.root / linux.BIN
        self.exe.parent.mkdir(parents=True)
        header = bytearray(64)
        header[:7] = b"\x7fELF\x02\x01\x01"
        header[16:20] = b"\x03\0\x3e\0"
        self.exe.write_bytes(header)
        self.exe.chmod(0o755)
        self.files = {linux.DOC / "LICENSE": b"license",
                      Path(linux.LINKS[linux.DESKTOP]): b"entry",
                      Path(linux.LINKS[linux.ICON]): b"icon"}
        for path, data in self.files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_bytes(data)
        for link, target in linux.LINKS.items():
            (self.root / link).symlink_to(target)

    def test_manifest_and_links(self):
        check = self.linux.check_dir
        self.assertEqual(check(self.root, self.files), release.digest(self.exe.read_bytes()))
        for name in self.files:
            path = self.root / name
            path.unlink()
            with self.assertRaises(ValueError):
                check(self.root, self.files)
            path.write_bytes(self.files[name])
        for name in ["portable.flag", "local-config.flag", "settings.json", "input.bin"]:
            (self.root / name).touch()
            with self.assertRaises(ValueError):
                check(self.root, self.files)
            (self.root / name).unlink()
        (self.root / "AppRun").unlink()
        (self.root / "AppRun").symlink_to("/usr/bin/false")
        with self.assertRaises(ValueError):
            check(self.root, self.files)

    def test_platform_and_permissions(self):
        data = self.exe.read_bytes()
        for wrong in [data[:10], data.replace(b"\x3e\0", b"\xb7\0")]:
            with self.assertRaises(ValueError):
                self.linux.validate_elf(self.exe, wrong)
        self.exe.chmod(0o644)
        with self.assertRaises(ValueError):
            self.linux.validate_elf(self.exe, data)

    def test_changed_image_with_new_checksum_and_existing_output(self):
        linux = self.linux
        folder = self.root / release.RELEASE
        folder.mkdir()
        (self.root / linux.STAGED).mkdir(parents=True)
        (self.root / linux.STAGED / "build.json").write_bytes(b"{}")
        (self.root / "dist/linux-appimage.json").write_text('{"build":"old","sha256":"old"}')
        image = folder / "bineditor-tool-0.1.0-linux-x86_64.AppImage"
        image.write_bytes(b"changed")
        checksum = folder / "checksums.txt"
        checksum.write_text(f"{release.digest(image.read_bytes())}  {image.name}\n")
        with patch.object(linux, "staged", return_value=("0.1.0", self.exe)), \
                patch.object(linux, "resources", return_value=self.files):
            with self.assertRaisesRegex(ValueError, "checksum"):
                linux.release(self.root, True)
            with self.assertRaisesRegex(ValueError, "Existing"):
                linux.release(self.root, False)
        self.assertEqual(image.read_bytes(), b"changed")

if __name__ == "__main__":
    unittest.main()
