"""Direct package boundary checks with small synthetic PE, ZIP and ELF fixtures."""
import json
import os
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


class WindowsRuntimeTests(unittest.TestCase):
    def test_system_runtime_and_external_dependencies(self):
        import build_desktop as build
        system = (b"  Image has the following dependencies:\r\n\r\n    KERNEL32.dll\r\n"
                  b"    ucrtbase.dll\r\n    api-ms-win-crt-runtime-l1-1-0.dll\r\n")
        exe = Path("build folder/editor.exe")
        with patch.object(build.subprocess, "check_output", return_value=system) as inspect:
            build.check_windows_runtime(exe)
            inspect.assert_called_once_with(["dumpbin", "/NOLOGO", "/DEPENDENTS", str(exe)])
        for name in ("VCRUNTIME140.dll", "vCrUnTiMe140_1.DLL", "MSVCP140_ATOMIC_WAIT.dll",
                     "msvcp140.dll", "CONCRT140.dll"):
            with self.subTest(name=name), patch.object(
                    build.subprocess, "check_output", return_value=system + b"    " + name.encode()):
                with self.assertRaises(ValueError) as error:
                    build.check_windows_runtime(exe)
                self.assertIn(name, str(error.exception))

    def test_unavailable_dependencies_stop_before_staging(self):
        import build_desktop as build
        for result in (FileNotFoundError(), build.subprocess.CalledProcessError(1, "dumpbin"),
                       b"", b"Dump of file editor.exe\n  Summary", b"  VCRUNTIME140.dll"):
            with self.subTest(result=result), tempfile.TemporaryDirectory() as folder, \
                    patch.object(build, "ROOT", Path(folder)), patch.object(build, "os") as host, \
                    patch.object(build.sys, "platform", "win32"), patch.object(build.platform, "machine", return_value="AMD64"), \
                    patch.object(build, "workspace_version"), patch.object(build, "source_commit"), \
                    patch.object(build.subprocess, "run"), patch.object(build, "build_receipt") as receipt, \
                    patch.object(build.subprocess, "check_output", side_effect=[f"host: {build.TARGET}", result]):
                host.name = "nt"
                host.path.lexists.return_value = False
                with self.assertRaisesRegex(ValueError, "dumpbin|Visual C"):
                    build.main()
                receipt.assert_not_called()
                self.assertFalse((build.ROOT / build.STAGED).exists())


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


class DesktopBuildTests(unittest.TestCase):
    def setUp(self):
        import release_acceptance as acceptance
        self.flow = acceptance
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.root = self.work / "repo"
        self.root.mkdir()
        for name in ("Cargo.lock", "Cargo.toml"):
            (self.root / name).write_bytes((release.ROOT / name).read_bytes())
        self.sha = "a" * 40
        self.calls = []
        self.host = "windows-x64"
        self.fail_at = None
        self.environment = dict(BUILD_MODE="release-acceptance", BUILD_PLATFORM=self.host,
                                GITHUB_RUN_ID="101", GITHUB_RUN_ATTEMPT="1", GITHUB_SHA=self.sha,
                                GITHUB_STEP_SUMMARY=str(self.work / "summary"),
                                GITHUB_OUTPUT=str(self.work / "outputs"), RUNNER_TEMP=str(self.work))
        self.report = self.work / "acceptance-101-1/report.json"
        for context in (patch.object(acceptance, "ROOT", self.root),
                        patch.object(acceptance, "source_commit", return_value=self.sha),
                        patch.object(acceptance, "tool_versions", return_value={}),
                        patch.object(acceptance, "execute", side_effect=self.command),
                        patch.object(acceptance.release_smoke, "desktop_available", return_value=False)):
            context.start()
            self.addCleanup(context.stop)

    def command(self, cmd, root, env):
        self.calls.append(" ".join(cmd))
        if cmd[1] == self.fail_at:
            raise ValueError("private failure detail")
        if cmd[1:] != ["scripts/release_package.py"]:
            return
        dest = root / release.RELEASE
        dest.mkdir()
        prefix = "bineditor-tool-" + release.workspace_version(root)
        if self.environment["BUILD_PLATFORM"] == self.host:
            self.package = dest / (prefix + "-windows-x64.zip")
            with zipfile.ZipFile(self.package, "w") as z:
                z.writestr(prefix + "/" + release.EXE, b"synthetic")
        else:
            self.package = dest / (prefix + "-linux-x86_64.AppImage")
            self.package.write_bytes(b"synthetic")
        self.checksum(self.package)

    def checksum(self, path):
        sha = release.digest(path.read_bytes())
        (path.parent / "checksums.txt").write_bytes(f"{sha}  {path.name}\n".encode())
        return sha

    def invoke(self, *args):
        host = "win32" if self.environment["BUILD_PLATFORM"] == self.host else "linux"
        with patch.dict(os.environ, self.environment), patch.object(sys, "platform", host), \
                patch.object(sys, "argv", ["release_acceptance.py", *args]):
            self.flow.main()

    def load_outputs(self):
        values = dict(line.split("=", 1) for line in (self.work / "outputs").read_text().splitlines())
        self.environment.update(REPORT_SHA=values["report_sha"], PRODUCT_SHA=values.get("sha256", ""))
        return values

    def test_build_only(self):
        self.environment["BUILD_MODE"] = "build"
        self.invoke()
        self.assertEqual(self.calls, ["python scripts/build_desktop.py", "python scripts/release_package.py",
                                      "python scripts/release_package.py --verify"])
        self.assertFalse(self.report.exists())
        self.environment["PRODUCT_SHA"] = self.checksum(self.package)
        self.invoke("--check-upload")
        self.package.write_bytes(b"swapped")
        self.checksum(self.package)
        with self.assertRaises(ValueError):
            self.invoke("--check-upload")

    def test_acceptance_identity_and_no_desktop(self):
        self.invoke()
        self.assertEqual([cmd.split()[1] for cmd in self.calls],
                         ["scripts/check_help.py", "-m", "fmt", "clippy", "test", "build",
                          "scripts/build_desktop.py", "scripts/release_package.py", "scripts/release_package.py"])
        report = json.loads(self.report.read_bytes())
        self.assertEqual(report["windows"]["desktop"], "BLOCKED: no desktop")
        self.assertEqual(report["manual"], "NOT RUN")
        self.load_outputs()
        self.invoke("--check-upload")
        report["commit"] = "b" * 40
        self.report.write_text(json.dumps(report))
        with self.assertRaises(ValueError):
            self.invoke("--check-upload")

    def test_incomplete_or_changed_evidence(self):
        self.invoke()
        self.load_outputs()
        self.invoke("--check-report")
        self.environment["GITHUB_SHA"] = "c" * 40
        with self.assertRaises(ValueError):
            self.invoke("--check-report")
        self.environment["GITHUB_SHA"] = self.sha
        summary = self.report.with_name("summary.md")
        summary.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.invoke("--check-report")
        with self.assertRaises(ValueError):
            self.invoke("--check-upload")
        summary.unlink()
        with self.assertRaises(ValueError):
            self.invoke("--check-report")

    def test_late_package_change_is_a_failed_report(self):
        record = self.flow.record

        def replace_after_write(folder, contents):
            record(folder, contents)
            self.package.write_bytes(b"late")
            self.checksum(self.package)

        with patch.object(self.flow, "record", side_effect=replace_after_write):
            with self.assertRaises(ValueError):
                self.invoke()
        self.assertNotIn("product", self.load_outputs())
        self.invoke("--check-report")
        saved = json.loads(self.report.read_bytes())
        self.assertEqual(saved["status"], "FAIL")
        self.assertNotEqual(saved["stage"], "verified")
        self.assertNotIn("可下載", (self.work / "summary").read_text(encoding="utf-8"))

    def test_report_replaced_before_output(self):
        record = self.flow.record

        def change_summary(folder, contents):
            record(folder, contents)
            (folder / "summary.md").write_bytes(b"other")

        with patch.object(self.flow, "record", side_effect=change_summary):
            with self.assertRaises(ValueError):
                self.invoke()
        self.assertFalse((self.work / "outputs").exists())

    def test_failed_command_and_unwritable_summary(self):
        self.fail_at = "test"
        (self.work / "summary").mkdir()
        with self.assertRaises(ValueError):
            self.invoke()
        self.assertNotIn("product", self.load_outputs())
        self.invoke("--check-report")
        saved = json.loads(self.report.read_bytes())
        self.assertEqual(saved["failure"], "ValueError")
        self.assertIn("summary_failure", saved)
        self.assertEqual(saved["status"], "FAIL")

    def test_unconfirmed_window_survives_process_cleanup_failure(self):
        smoke = self.flow.release_smoke
        with patch.object(smoke, "desktop_available", return_value=True), \
                patch.object(smoke.subprocess, "Popen") as start, \
                patch.object(smoke, "time") as clock:
            clock.monotonic.side_effect = [0, 31]
            start.return_value.poll.return_value = None
            start.return_value.kill.side_effect = PermissionError()
            with self.assertRaises(PermissionError):
                self.invoke()
        saved = json.loads(self.report.read_bytes())
        self.assertEqual(saved["windows"]["desktop"], "FAIL: window unconfirmed")
        self.assertEqual(saved["cleanup_errors"], ["PermissionError"])
        self.assertNotIn("product", self.load_outputs())

    def test_observation_and_cleanup_errors(self):
        smoke = self.flow.release_smoke

        class LockedDirectory(tempfile.TemporaryDirectory):
            def __exit__(self, *args):
                super().__exit__(*args)
                raise OSError("private directory")

        with patch.object(tempfile, "TemporaryDirectory", LockedDirectory), \
                patch.object(smoke, "desktop_available", return_value=True), \
                patch.object(smoke.subprocess, "Popen") as start, \
                patch.object(smoke, "request_close", side_effect=TimeoutError("private")):
            process = start.return_value
            process.poll.return_value = None
            process.kill.side_effect = PermissionError("private")
            with self.assertRaises(TimeoutError):
                self.invoke()
            self.assertGreater(process.wait.call_args.kwargs["timeout"], 0)
        saved = json.loads(self.report.read_bytes())
        self.assertEqual(saved["failure"], "TimeoutError")
        self.assertEqual(saved["cleanup_errors"], ["PermissionError", "OSError"])
        self.assertNotIn("private", self.report.read_text())
        self.assertNotIn("product", self.load_outputs())

    def test_linux_build_only(self):
        self.environment.update(BUILD_PLATFORM="linux-x64", BUILD_MODE="build")
        self.invoke()
        self.assertEqual(self.calls, ["python3 scripts/build_desktop.py",
                                     "python3 scripts/release_package.py",
                                     "python3 scripts/release_package.py --verify"])
        self.assertFalse(self.report.exists())
        self.assertIn("本次不提供 AppImage", (self.work / "summary").read_text(encoding="utf-8"))

    def test_linux_routes(self):
        self.environment["BUILD_PLATFORM"] = "linux-x64"
        self.invoke()
        self.assertEqual(len(self.calls), 9)
        self.assertEqual(set(json.loads(self.report.read_bytes())["windows"]), {"mount", "extract"})
        self.assertIn("本次不提供 AppImage", self.report.with_name("summary.md").read_text(encoding="utf-8"))

    def test_candidate_changed_during_observation(self):
        def swap(copy, sha, states):
            self.assertNotIn(self.root, copy.parents)
            copy.write_bytes(b"other")
            self.checksum(copy)
            states["desktop"] = "PASS"
        with patch.object(self.flow.release_smoke, "check", side_effect=swap):
            with self.assertRaises(ValueError):
                self.invoke()
        self.assertEqual(json.loads(self.report.read_bytes())["status"], "FAIL")

    def test_failures_stop_without_product_output(self):
        for i, (step, count) in enumerate([("test", 5), ("scripts/release_package.py", 8)]):
            self.calls.clear()
            self.environment["GITHUB_RUN_ATTEMPT"] = str(i + 1)
            self.fail_at = step
            with self.assertRaises(ValueError):
                self.invoke()
            self.assertEqual(len(self.calls), count)
            report = self.work / f"acceptance-101-{i+1}/report.json"
            self.assertNotIn("private failure detail", report.read_text())
            self.assertEqual(json.loads(report.read_bytes())["status"], "FAIL")
            self.assertNotIn("product=", (self.work / "outputs").read_text())

    def test_unknown_mode_and_wrong_source(self):
        self.environment["BUILD_MODE"] = "other"
        with self.assertRaises(ValueError):
            self.invoke()
        self.environment.update(BUILD_MODE="build", GITHUB_SHA="b" * 40)
        with self.assertRaises(ValueError):
            self.invoke()
        self.environment.update(GITHUB_SHA=self.sha)
        (self.root / "release").mkdir()
        with self.assertRaises(ValueError):
            self.invoke()
        self.assertFalse(self.calls)

    def test_observation_needs_window_and_normal_exit(self):
        smoke = self.flow.release_smoke
        for i, (early, code, expected) in enumerate([(None, 0, "PASS"), (None, 1, "FAIL"), (0, 0, "FAIL")]):
            folder = self.work / f"測試 {i}"
            with patch.object(smoke.subprocess, "Popen") as start, \
                    patch.object(smoke, "request_close", return_value=True):
                start.return_value.poll.return_value = early
                start.return_value.wait.return_value = code
                results = {}
                smoke.observe(self.work / "editor", folder, "desktop", results)
                self.assertTrue(results["desktop"].startswith(expected))
                options = start.call_args.kwargs
                self.assertEqual(options["cwd"].parent, folder)
                self.assertEqual(Path(options["env"]["APPDATA"]).parent, folder)

if __name__ == "__main__":
    unittest.main()
