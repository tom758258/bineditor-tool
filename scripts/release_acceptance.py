"""Run exactly one native build, optionally with release checks, on Actions."""
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

import release_smoke
from release_package import ROOT, PRODUCT, RELEASE, STAGED, TARGET, digest, plain, require, source_commit, workspace_version
import linux_package


def commands(python, formal):
    if formal:
        yield [python, "scripts/check_help.py"]
        yield [python, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_release.py"]
        yield ["cargo", "fmt", "--all", "--check"]
        yield ["cargo", "clippy", "--workspace", "--all-targets", "--all-features", "--locked", "--", "-D", "warnings"]
        yield ["cargo", "test", "--workspace", "--locked"]
        yield ["cargo", "build", "--workspace", "--locked"]
    yield [python, "scripts/build_desktop.py"]
    yield [python, "scripts/release_package.py"]
    yield [python, "scripts/release_package.py", "--verify"]


def check_source(root, report):
    require(source_commit(root) == report["commit"], "Unexpected commit")
    require(workspace_version(root) == report["version"], "Version changed")
    require(digest(plain(root / "Cargo.lock")) == report["lock_sha256"], "Lockfile changed")


def tool_versions(windows):
    def version(*command):
        output = subprocess.check_output(command, text=True, stderr=subprocess.STDOUT)
        return re.search(r"\d+(?:\.\d+)+", output)[0]

    target = TARGET if windows else linux_package.TARGET
    require(f"host: {target}" in subprocess.check_output(["rustc", "-vV"], text=True).splitlines(),
            "Wrong Rust host")
    require(sys.version_info >= (3, 11), "Python 3.11 or newer required")
    tools = {"rustc": version("rustc", "-V"), "cargo": version("cargo", "-V"),
             "python": platform.python_version(), "target": target}
    if windows:
        for name in ("link.exe", "rc.exe"):
            tools[name] = version("pwsh", "-NoProfile", "-Command",
                                  f"(Get-Item (Get-Command {name}).Source).VersionInfo.FileVersion")
    else:
        tools.update(binutils=version("objcopy", "--version"), imagemagick=version("convert", "-version"),
                     linuxdeploy="07333c6", runtime_required="fedfad5")
        require(digest(plain(Path(shutil.which("linuxdeploy")))) ==
                "36afdc02a991409fc418c110ecc23b1d0e89b792b437551d64a165c585efb0a1",
                "Unexpected linuxdeploy")
    return tools


def verify_pair(path, expected):
    require(digest(plain(path)) == expected, "Product changed")
    require(plain(path.parent / "checksums.txt") == f"{expected}  {path.name}\n".encode(),
            "Checksum changed")


def execute(cmd, root, env):
    subprocess.run(cmd, cwd=root, env=env, check=True)


def run(root, report):
    windows = report["platform"] == "windows-x64"
    formal = report["mode"] == "release-acceptance"
    report["stage"] = "source and tools"
    report.update(version=workspace_version(root), lock_sha256=digest(plain(root / "Cargo.lock")))
    check_source(root, report)
    stage = STAGED if windows else linux_package.STAGED
    if not windows:
        require(not os.path.lexists(root / "dist/linux-appimage.json"), "Old image receipt")
    require(not os.path.lexists(root / stage) and not os.path.lexists(root / RELEASE),
            "Old build output")
    report["tools"] = tool_versions(windows)
    suffix = "windows-x64.zip" if windows else "linux-x86_64.AppImage"
    path = root / RELEASE / f"{PRODUCT}-{report['version']}-{suffix}"
    for cmd in commands("python" if windows else "python3", formal):
        report["stage"] = " ".join(cmd)
        report["commands"][report["stage"]] = "FAIL"
        env = os.environ.copy()
        env.pop("APPIMAGE_EXTRACT_AND_RUN", None)
        packaging = cmd[1:] == ["scripts/release_package.py"]
        if not windows and packaging:
            env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
        execute(cmd, root, env)
        if packaging:
            sha = digest(plain(path))
            report["product"] = {"name": path.name, "bytes": path.stat().st_size, "sha256": sha}
            verify_pair(path, sha)
        report["commands"][report["stage"]] = "PASS"

    report["stage"] = "package identity"
    sha = report["product"]["sha256"]
    verify_pair(path, sha)
    check_source(root, report)
    if formal:
        report["stage"] = "isolated window check"
        with tempfile.TemporaryDirectory(prefix="桌面 測試 ") as tmp:
            require(not Path(tmp).resolve().is_relative_to(root.resolve()), "Temporary path in project")
            copy = Path(tmp) / path.name
            shutil.copyfile(path, copy)
            shutil.copyfile(path.parent / "checksums.txt", copy.parent / "checksums.txt")
            verify_pair(copy, sha)
            release_smoke.check(copy, sha, report["windows"])
            require(all(s == "PASS" or s.startswith("BLOCKED:") for s in report["windows"].values()),
                    "Window check failed or unresolved")
            report["stage"] = "post-launch identity"
            verify_pair(copy, sha)
    verify_pair(path, sha)
    check_source(root, report)
    report["stage"] = "verified"
    return path


def summary(report):
    if report["status"] != "PASS":
        result = f"失敗 · {report['stage']}"
    elif report["platform"] == "linux-x64":
        result = "只保留報告" if report["mode"] == "release-acceptance" else "只保留摘要"
    else:
        result = "可下載試用 · 封裝已驗、實機待驗"
    if report["platform"] == "linux-x64":
        result += " · 本次不提供 AppImage"
    lines = [f"## {result}", "", report["commit"], report["platform"], report["mode"]]
    if "product" in report:
        item = report["product"]
        lines.extend([item["name"], f"{item['bytes']} bytes", f"SHA-256 {item['sha256']}"])
    lines.extend(f"{route}: {state}" for route, state in report["windows"].items())
    lines.append("Manual desktop acceptance: NOT RUN")
    return "\n\n".join(lines) + "\n"


def record(folder, report):
    folder.mkdir()
    data = folder / "report.json"
    note = folder / "summary.md"
    data.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    note.write_text(summary(report), encoding="utf-8")
    require(json.loads(plain(data)) == report and plain(note).decode().splitlines() ==
            summary(report).splitlines(), "Report mismatch")


def report_digest(folder):
    return digest(plain(folder / "report.json") + b"\0" + plain(folder / "summary.md"))


def main():
    env = os.environ
    mode, sha = env["BUILD_MODE"], env["GITHUB_SHA"]
    require(mode in ("build", "release-acceptance"), "Unsupported mode")
    require(re.fullmatch("[0-9a-f]{40}", sha), "Invalid commit")
    windows = sys.platform == "win32"
    host = "windows-x64" if windows else "linux-x64"
    require(sys.platform in ("win32", "linux") and env["BUILD_PLATFORM"] == host, "Unexpected host")
    run_id, attempt = env["GITHUB_RUN_ID"], env["GITHUB_RUN_ATTEMPT"]
    require(run_id.isdecimal() and attempt.isdecimal(), "Invalid run identity")
    folder = Path(env["RUNNER_TEMP"]) / f"acceptance-{run_id}-{attempt}"
    report = dict(commit=sha, mode=mode, platform=host, run=run_id, attempt=attempt,
                  commands={}, status="FAIL", stage="preflight", manual="NOT RUN",
                  windows=dict.fromkeys(["desktop"] if windows else ["mount", "extract"], "NOT RUN"))
    if sys.argv[1:] == ["--check-report"]:
        require(mode == "release-acceptance", "Unexpected evidence mode")
        require(report_digest(folder) == env["REPORT_SHA"], "Acceptance evidence changed")
        return
    if sys.argv[1:] == ["--check-upload"]:
        require(windows and source_commit(ROOT) == sha, "Unexpected checkout")
        path = ROOT / RELEASE / f"{PRODUCT}-{workspace_version(ROOT)}-windows-x64.zip"
        expected = env["PRODUCT_SHA"]
        verify_pair(path, expected)
        if mode == "release-acceptance":
            saved = json.loads(plain(folder / "report.json"))
            check_source(ROOT, saved)
            require(saved["status"] == "PASS" and saved["product"]["sha256"] == expected
                    and saved["product"]["name"] == path.name and saved["platform"] == host
                    and saved["run"] == run_id and saved["attempt"] == attempt
                    and saved["mode"] == mode, "Wrong acceptance report")
        return
    require(len(sys.argv) == 1, "Unsupported arguments")
    try:
        path = run(ROOT, report)
        report["status"] = "PASS"
    except Exception as exc:
        report["failure"] = type(exc).__name__
        if isinstance(exc, subprocess.CalledProcessError):
            report["exit_code"] = exc.returncode
        raise
    finally:
        with open(env["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
            stream.write(summary(report))
        if mode == "release-acceptance":
            record(folder, report)
            with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
                print("report_sha=" + report_digest(folder), file=stream)
                print(f"evidence={folder}", file=stream)
    verify_pair(path, report["product"]["sha256"])
    with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
        print("sha256=" + report["product"]["sha256"], file=stream)
        print(f"product={RELEASE.as_posix()}/{path.name}", file=stream)


if __name__ == "__main__":
    main()
