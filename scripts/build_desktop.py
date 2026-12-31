"""Build the native x64 desktop once, then stage the exact validated executable."""
from pathlib import Path
import json
import os
import platform
import re
import shutil
import sys
import subprocess
import tempfile
from release_package import ROOT, TARGET, STAGED, EXE, require, workspace_version, source_commit, build_receipt


def check_windows_runtime(exe):
    try:
        listing = subprocess.check_output(["dumpbin", "/NOLOGO", "/DEPENDENTS", str(exe)])
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError("Cannot inspect EXE dependencies with dumpbin. Use an x64 MSVC developer prompt.") from error

    # Headers are localized. Read standalone DLL names, including delay imports.
    names = [line.strip().decode("ascii") for line in listing.splitlines()
             if re.fullmatch(rb"[\w.+-]+\.dll", line.strip(), re.I)]
    require(names, "dumpbin returned no readable DLL dependencies")
    print("Windows dependencies:", ", ".join(names))
    external = [name for name in names if re.fullmatch(
        r"(?:vcruntime|msvcp|msvcr|concrt|vcomp|vcamp|vccorlib|mfcm?)\d+[\w-]*\.dll", name, re.I)]
    require(not external, "External Visual C++ runtime required: " + ", ".join(external))


def main():
    linux = sys.platform == "linux"
    require((linux or os.name == "nt") and platform.machine().lower() in {"amd64", "x86_64"},
            "Linux x86_64 or Windows x64 native build environment required")
    if linux:
        from linux_package import TARGET as target_name, STAGED as folder, EXE as name
    else:
        target_name, folder, name = TARGET, STAGED, EXE
    workspace_version(ROOT)
    commit = source_commit(ROOT)
    rust = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    require(f"host: {target_name}" in rust.splitlines(), f"Expected native Rust host {target_name}")
    stage = ROOT / folder
    require(not os.path.lexists(stage), "Build staging directory already exists; move it before building")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="native-desktop-", dir=target) as directory:
        subprocess.run(["cargo", "build", "--locked", "--release", "--target", target_name,
                        "-p", "bineditor-tool-desktop", "--target-dir", directory],
                       cwd=ROOT, check=True)
        result = Path(directory) / target_name / "release" / ("bineditor-tool-desktop" if linux else "bineditor-tool-desktop.exe")
        if not linux:
            check_windows_runtime(result)
        receipt = build_receipt(ROOT, result, target_name)
        require(receipt["commit"] == commit, "Source changed during build")
        stage.mkdir(parents=True)
        shutil.copy(result, stage / name)
        require(build_receipt(ROOT, stage / name, target_name) == receipt, "Staged executable differs from built executable")
        (stage / "build.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        print(f"Staged {name}: {receipt['exe_sha256']}")


if __name__ == "__main__":
    main()
