"""Build the Windows x64 desktop once, then stage the exact validated executable."""
from pathlib import Path
import json
import os
import platform
import shutil
import subprocess
import tempfile
from release_package import ROOT, TARGET, STAGED, EXE, require, workspace_version, source_commit, build_receipt


def main():
    require(os.name == "nt" and platform.machine().lower() in {"amd64", "x86_64"},
            "Windows x64 native build environment required")
    workspace_version(ROOT)
    commit = source_commit(ROOT)
    rust = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    require(f"host: {TARGET}" in rust.splitlines(), "Rust x64 MSVC host required")
    stage = ROOT / STAGED
    require(not stage.exists(), "Build staging directory already exists; move it before building")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="windows-desktop-", dir=target) as directory:
        subprocess.run(["cargo", "build", "--locked", "--release", "--target", TARGET,
                        "-p", "bineditor-tool-desktop", "--target-dir", directory],
                       cwd=ROOT, check=True)
        result = Path(directory) / TARGET / "release" / "bineditor-tool-desktop.exe"
        receipt = build_receipt(ROOT, result)
        require(receipt["commit"] == commit, "Source changed during build")
        stage.mkdir(parents=True)
        shutil.copyfile(result, stage / EXE)
        require(build_receipt(ROOT, stage / EXE) == receipt, "Staged executable differs from built executable")
        (stage / "build.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        print(f"Staged {EXE}: {receipt['exe_sha256']}")


if __name__ == "__main__":
    main()
