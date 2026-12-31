"""Observe only the verified candidate, never an existing editor window."""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import time
import zipfile

from release_package import EXE, digest, plain, require


def desktop_available(windows):
    if windows:
        result = subprocess.check_output([
            "pwsh", "-NoProfile", "-Command", "[Environment]::UserInteractive"
        ], text=True).strip()
        require(result in ("True", "False"), "Desktop availability unknown")
        return result == "True"
    return bool(os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"))


def request_close(process, windows):
    if windows:
        script = (f"$p = Get-Process -Id {process.pid} -ErrorAction Stop; "
                  "if ($p.MainWindowHandle -ne 0 -and $p.MainWindowTitle -like '*BinEditor Tool*') "
                  "{ $p.CloseMainWindow() }")
        return subprocess.check_output(["pwsh", "-NoProfile", "-Command", script],
                                       text=True, timeout=10).strip() == "True"
    # AppImage can launch a child. Match the private session as well as the title.
    listing = subprocess.check_output(["wmctrl", "-lp"], text=True, timeout=5)
    for line in listing.splitlines():
        fields = line.split(None, 4)
        if len(fields) == 5 and "BinEditor Tool" in fields[4] and fields[2].isdigit():
            try:
                if os.getsid(int(fields[2])) == process.pid:
                    subprocess.run(["wmctrl", "-ic", fields[0]], check=True, timeout=5)
                    return True
            except ProcessLookupError:
                continue
    return False


def raise_cleanup(primary, errors):
    """Append cleanup failures in order without replacing an earlier cause."""
    failure = primary if primary is not None else errors[0]
    failure.cleanup_errors = getattr(failure, "cleanup_errors", []) + [type(e).__name__ for e in errors]
    raise failure


def window_result(process, windows):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if process.poll() is not None:
            return "FAIL: exited before window"
        if request_close(process, windows):
            return "PASS" if process.wait(timeout=20) == 0 else "FAIL: abnormal exit"
        time.sleep(0.5)
    return "FAIL: window unconfirmed"


def observe(exe, folder, route, results):
    windows = route == "desktop"
    cwd = folder / "working"
    cwd.mkdir(parents=True)
    env = os.environ.copy()
    for key in ("APPIMAGE", "APPDIR", "APPIMAGE_EXTRACT_AND_RUN"):
        env.pop(key, None)
    for key in ("APPDATA", "LOCALAPPDATA", "HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
        path = folder / key
        path.mkdir()
        env[key] = str(path)
    if route == "extract":
        env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    process = subprocess.Popen([exe], cwd=cwd, env=env, start_new_session=not windows,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    primary = None
    try:
        results[route] = window_result(process, windows)
    except Exception as exc:
        primary = exc
        raise
    finally:
        cleanup = []
        try:
            if windows:
                if process.poll() is None:
                    process.kill()
            else:
                os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        except OSError as exc:
            cleanup.append(exc)
        try:
            process.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired) as exc:
            cleanup.append(exc)
        if cleanup:
            raise_cleanup(primary, cleanup)


def check(package, expected, results):
    require(digest(plain(package)) == expected, "Unverified smoke input")
    windows = package.suffix == ".zip"
    if windows:
        with zipfile.ZipFile(package) as archive:
            archive.extractall(package.parent / "unpacked")
        exe, = (package.parent / "unpacked").glob(f"*/{EXE}")
    else:
        exe = package
        exe.chmod(0o755)
    require(exe.is_file(), "Missing smoke executable")
    desktop = desktop_available(windows)
    for route in results:
        if route == "mount" and not os.access("/dev/fuse", os.R_OK | os.W_OK):
            results[route] = "BLOCKED: FUSE unavailable"
        elif not desktop:
            results[route] = "BLOCKED: no desktop"
        elif not windows and (not os.environ.get("DISPLAY") or not shutil.which("wmctrl")):
            results[route] = "NOT RUN: X11 observation unavailable"
        else:
            results[route] = "FAIL: launch or observation error"
            observe(exe, package.parent / route, route, results)
