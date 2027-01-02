# BinEditor Tool

[繁體中文](README.zh-TW.md)

A native Windows and Linux binary/Intel HEX editor under development. The
current version (0.1.0) opens real BIN and Intel HEX files into a
workspace with independent tabs, sparse data display, exact byte navigation,
and selection. Display grouping is 1, 2, or 4 bytes/address. Editable contiguous
BIN supports new unnamed documents, single-Byte HEX overwrite/insertion,
pattern writes, repetition, filling a selection, range deletion, expansion and
cropping (including clearing). Editable Intel HEX supports sparse overwrite,
insertion, repetition, selection fill and absolute range deletion (including
clearing), but not expansion/cropping. Import BIN or Intel HEX from disk into
either format, relocate data and preserve or fill source gaps. The grid supports
HEX copy and previewed paste up to 4 MiB of raw bytes. Undo/Redo is per document
with global limits. Use Ctrl+S to save changes in the original format. See the [Desktop user guide](docs/desktop/USER_GUIDE.md).

## Saving and changes on disk

Right-click a HEX or ASCII cell and choose **Edit bits…** to change one address unit with a single Undo. Save As supports direct saving or an optional preview. Click two tabs then press Ctrl+M to prefill A and B. Confirmed differences have a red background.

Use **Ctrl+Shift+S** to save a copy and make it the current file. Choose BIN or Intel HEX explicitly, review gap filling or a new HEX start address, then confirm. Conversion or relocation resets this tab’s position and history. **File → Save options for this file** offers one backup generation and verification. When closing, choose Save, Discard or Cancel for each unsaved file.

Returning to the window, a file tab or a comparison checks the named sources
in the background, including both sides of a comparison. When file identity
or metadata changes, the status area shows the path and unsaved state.
You can keep editing the in-memory copy. Save checks the original again before replacing it.

## Option Table editor

Use **Tools → Option Table…** to create or edit a `.bopt.json` definition without opening a BIN file. Extract a new definition from XLSX or ODS ranges using optional reusable JSON templates. Define bit mappings, named options and custom fields. Review saved source evidence, adopt proposals, and manually try feature or address values without a binary file. The editor has separate undo history, saving and recovery. Use **View → Option panel** to load a saved Table and confirm its binary layout, or choose **View in current BIN** in the editor. The read-only panel interprets current BIN bytes without modifying the file or saving the Table. See [Create and recover tables](docs/desktop/USER_GUIDE.md#option-table).

## Whole-file and selection checksums

Open **Tools → CRC / Checksum** on a source tab, including a read-only or untitled document. Each tab starts with **Whole file** and CRC-32/ISO-HDLC. Choose a method and press **Calculate**. **Fixed selection** captures both endpoints in byte addresses. Moving the cursor leaves the range unchanged. Use **Capture again** to replace it. Changing the range or method clears the result and withdraws a waiting calculation. Calculate again after changes. After editing, undo or redo, capture a fixed range again.

BIN starts at offset zero. Intel HEX spans the lowest through highest defined address. The calculation includes unsaved edits and visits each defined byte once in ascending address order. It skips gaps, including those at the ends of a fixed range, and excludes record text and metadata. The counted and skipped byte totals add up to the span. Empty files and ranges containing only gaps have no result. A single defined 00 gives a valid Checksum8 of `0x00`.

| Method | Bits | Poly | Init | RefIn / RefOut | XorOut | ASCII `123456789` |
|---|---:|---|---|---|---|---|
| CRC-16/MODBUS | 16 | 0x8005 | 0xFFFF | true / true | 0x0000 | `0x4B37` |
| CRC-32/ISO-HDLC | 32 | 0x04C11DB7 | 0xFFFFFFFF | true / true | 0xFFFFFFFF | `0xCBF43926` |

The example uses nine bytes without a newline. MODBUS displays the numeric value in normal order. Checksum8, Checksum16 and Checksum32 sum unsigned bytes and keep the low 8, 16 or 32 bits. For `FF 02`, the results are `0x01`, `0x0101` and `0x00000101`. **Copy result** sends just the displayed hexadecimal value, including leading zeros. Calculation leaves the document and clipboard unchanged.

Esc or closing the window hides it. Use the status bar to withdraw a waiting calculation or cancel a running one. Wait for it to stop before changing parameters. Return to the source tab to review its result. A memory document uses the current tab contents even if the disk file changed. If a paged source fails verification, check it again or reload it.

## Standard and local settings modes

**Help → About BinEditor Tool → Settings mode** shows the mode selected at startup. **Standard mode** is the default and uses the system user directory. To use **Local settings mode**, place an empty `local-config.flag` file beside the executable before launch. On Linux AppImage, place it beside the external image identified by `$APPIMAGE`. Remove the new flag and restart to return to Standard mode. Changing the working directory has no effect.

Local settings mode displays **Local settings** at the right of the main menu bar when space permits. Hover for a description; it is not a mode switch. Both modes can always be checked in About.

Only the new flag enables this mode. The old `portable.flag` and an existing `config/` directory do not enable Local settings mode by themselves. Existing files are not moved or deleted; when using the same `config/` directory, its settings are read as before. If the flag is a directory or cannot be verified, the application reports the setting location problem, displays Session only in About and does not silently switch elsewhere.

The two locations keep separate `settings.json`, `state.json` and `bookmarks.json` files and backups. Multiple instances using the same location still share those files.

| Mode | State file |
| --- | --- |
| Windows — Standard mode | `%APPDATA%\bineditor-tool\state.json` |
| Linux — Standard mode | `$XDG_CONFIG_HOME/bineditor-tool/state.json`, or `$HOME/.config/bineditor-tool/state.json` if XDG_CONFIG_HOME is missing, empty or relative |
| Local settings mode | `config/state.json` beside the executable or external image |

**View → Reset window layout** restores the normal window (1920 × 1080 logical points, space permitting), closes the inspector, resets its width to 230 and restores the automatic difference list height. It keeps the four folders, current byte order, open documents and edits. Startup restores the normal size, outer position in physical pixels where supported, maximization, inspector visibility and both panel sizes. A missing monitor or changed scaling can adjust placement. On Wayland the compositor may choose the position.

Open, Save As (including first save), file import and selection export each remember the last successful folder. Pickers prefer an explicit choice in the current draft, then that operation’s available folder, then the original default. Native dialogs may override the starting location. Saving in place or cancelling does not change it. No files reopen. Document data, tabs, clipboard, language, theme and tool choices stay out of the state file.

Window changes are combined after about one second; deliberate recent-list changes are saved promptly. All pending state is flushed on exit. A valid previous state can be recovered from `state.json.bak`, independent of document backup options. A damaged original is kept as `state.json.damaged-…` before rebuilding. A newer version, external replacement or unsafe location can block saving for this session. Check the warning and folder permissions. The editor never switches folders automatically.

If another instance has already updated the primary or backup state file, the editor protects that version and will not overwrite it. Automatic updates continue in this session with a one-time status message about the affected recent files or window state. Opening a document is not blocked by this state conflict. If an explicit recent-file removal or confirmed clear cannot be saved, you are warned that the change applies only to the current list and old entries may reappear after restart.

At exit, any remaining unsaved state still requires a decision. Retry a failed write when retry is available, or leave without saving the affected window state and recent files. Neither choice repeats a document save.

## Data inspector and C arrays

Choose **View → Data inspector** in an editable, read-only or comparison tab. The right panel shows unsigned 8-, 16- and 32-bit values at the cursor in decimal and hexadecimal. It starts closed on first use and resets to Little Endian at every launch. Byte order affects interpretation only. Tabs share these settings for the session.

Choose **Tools → Copy as C array** or use the grid context menu. Check the source, range and total, then press **Copy** to send the entire selection. Gaps or more than 1 MiB of raw data prevent copying. Use export (Ctrl+E) instead. Ctrl+C still copies HEX. HEX copy and paste each allow 4 MiB.

```c
const unsigned char data[] = {0x00, 0x35, 0x46, 0xF7};
```

## Interface language

The editor samples the system language at startup. Windows uses the preferred
UI language. Linux checks `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` in that
order. Chinese locales use Traditional Chinese. Other or unavailable locales
use English. A missing translation falls back to the complete English message.

Choose **View → Settings** and select Appearance, Editor, Comparison or File defaults.
`Ctrl+,` opens the last category. Language and theme are in Appearance; display options
continue to use the same settings window. System uses the language detected at launch;
explicit language/theme choices remain after restart when saved. Interface, data and manual font sizes are independent. In View → Settings → Appearance, the manual font size offers 14/16/18/20 (default 16). **Apply** saves the complete
set of preferences, **OK** saves and closes, and **Cancel** (or Escape)
restores the last applied values. Reset page and Reset all change the draft
only. New documents and new comparisons use the applied defaults; existing
documents and the current comparison keep their own unit and arrangement.

The toolbar uses line icons with localized hover names and shortcut hints.
Use **View → Toolbar** to hide or show it; the selection is remembered.
The main menu and shortcuts remain available when the toolbar is hidden,
including **View → Address unit** for the active document. Settings and
window layout are stored separately in `settings.json` and `state.json`
in the active standard or local settings directory. If settings
cannot be saved, the window reports the error; where safe, **Use for this
session** applies values without claiming a persistent save. Native picker
controls and OS details may still use the operating system language.

Use Help → User manual (F1), Keyboard shortcuts or About. Offline Help is embedded. About reports the Cargo product version and effective language preference, without Git revision or working-tree status.

## Manual desktop builds

In GitHub Actions, choose **Build Windows Desktop** or **Build Linux Desktop**, select **Run workflow**, then select the branch. Both workflows use its exact commit. Ordinary CI does not create downloads.

| Mode | What runs |
| --- | --- |
| `build` (default) | One native Release build, packaging and verification. |
| `release-acceptance` | Help, packaging tests, formatting, Clippy, tests and a development build, then one Release build and package. The workflow verifies that very file before and after an isolated window check. Select this mode directly. |

On a successful Windows run, download `bineditor-tool-windows-x64-<short-sha>` or `bineditor-tool-release-acceptance-windows-x64-<short-sha>`. Extract GitHub's outer archive. In PowerShell, verify the **inner** product ZIP against the adjacent checksum before extracting it.

```powershell
$zip = 'bineditor-tool-0.1.0-windows-x64.zip'
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
if ((Get-Content -Raw checksums.txt) -cne "$hash  $zip`n") { throw 'Checksum mismatch' }
```

Use the actual version in the filename. Open `BinEditor Tool.exe` in the extracted product folder. Keep this ZIP, the full commit, run ID and SHA-256 together for manual testing. A missing desktop can leave the window check blocked even with a verified ZIP. A launch failure or unexplained exit stops delivery. Check the final run result before using any download.

Linux is optional. Both modes verify the AppImage on the runner. **No AppImage is uploaded.** The default mode leaves a summary only. For personal use, follow the local instructions below.

On either platform, acceptance records are separate under `bineditor-tool-acceptance-evidence-<platform>-<short-sha>-<run>-<attempt>` (`report.json` and `summary.md`). Signed-in readers of this public repository can download uploaded artifacts for 30 days. A green job does not establish native editing, file dialog, settings or graphics compatibility. Record manual results against the same file without rebuilding.

## Linux x86_64 AppImage

Keep the AppImage and its matching `checksums.txt` together, separate from the Windows ZIP checksum. Check SHA-256 in that folder before allowing execution. You can also grant execute permission and open the file in your file manager.

```sh
sha256sum -c checksums.txt
chmod +x ./bineditor-tool-0.1.0-linux-x86_64.AppImage
./bineditor-tool-0.1.0-linux-x86_64.AppImage
```

Use a compatible glibc and libgcc, X11 or Wayland session and graphics drivers. The host supplies Fontconfig and a desktop portal or Zenity for file selection. Normal mounting needs FUSE. If unavailable, run a temporary extraction with
`APPIMAGE_EXTRACT_AND_RUN=1 ./bineditor-tool-0.1.0-linux-x86_64.AppImage`.
No Python or Rust is needed. The application installs no menu entries or file associations. Icon display depends on the desktop. Both launch methods use the downloaded image's folder for `local-config.flag` and local `config/`.

### Building on Linux

Use a clean committed revision on x86_64 Linux with Rust stable, the native build dependencies below, Python 3.11+, binutils, ImageMagick (convert) and linuxdeploy (07333c6 with AppImage plugin) on PATH. The plugin downloads the Type 2 runtime, checked against revision fedfad5. Prefix the packaging command with `APPIMAGE_EXTRACT_AND_RUN=1` on build hosts without FUSE. Minimum glibc depends on the build host.

```sh
python3 scripts/build_desktop.py
python3 scripts/release_package.py
python3 scripts/release_package.py --verify
```

Keep `dist/linux-x86_64/` and `dist/linux-appimage.json` for local verification. Distribute only the image and checksum from `release/`. Move prior output and receipts aside before building again.

## Windows portable ZIP

On Windows 10 or 11 x64 with a working desktop and compatible graphics driver, extract the entire ZIP and double-click `bineditor-tool-<version>/BinEditor Tool.exe`. Keep LICENSE, THIRD_PARTY_NOTICES.txt and licenses/ beside it. You do not need to install the Visual C++ runtime, WebView2 or development tools.

The Release app opens without a console. If the app receives an icon, window, graphics or editor initialization error, a Windows dialog identifies the stage and suggests what to try. There may be no dialog if Windows blocks loading or the process crashes.

**Building from source** requires Windows x64, MSVC, the Windows SDK, Rust stable and Python 3.11 or newer. Run these commands from an x64 developer prompt in a clean committed checkout. The build links VCRuntime statically and uses the system UCRT. It stops if `dumpbin /DEPENDENTS` cannot list the EXE dependencies or still lists an external VC runtime. Debug retains its console.

```powershell
python scripts/build_desktop.py
python scripts/release_package.py
python scripts/release_package.py --verify
```

Build output is staged in `dist/windows-x64/`. The resulting package `release/bineditor-tool-<version>-windows-x64.zip` and adjacent `checksums.txt` provide the installer-free ZIP and its SHA-256.

Standard mode is the default. Add an empty `local-config.flag` next to the EXE and restart to use Local settings mode. The installer-free ZIP does not include either flag or a user configuration. Move existing build/package output before another build. Ordinary CI does not establish native Windows desktop acceptance.

## Development

| Component | Responsibility |
| --- | --- |
| [Core](crates/bineditor-tool-core) | Standalone Rust address arithmetic, BIN/Intel HEX loading, memory edits, history and read-only comparison; no GUI dependencies. |
| [Option Table](crates/bineditor-tool-option-table) | Suggests XLSX and ODS ranges, checks column mappings and extracts reviewable definitions. Validates manual edits and uses Core to save and recover table and parse template JSON. |
| [Desktop](apps/desktop) | Native egui/eframe window using the WGPU renderer, Core and the Option Table library. |

All three packages use one Cargo workspace, version and root lockfile.

### Requirements

- Rust stable with Cargo, rustfmt and Clippy (Edition 2024). eframe 0.38.1
  requires Rust 1.95 or newer; use the current stable toolchain.
- Build on Windows x64: MSVC C++ build tools and Windows SDK. Build on Linux
  x86_64 (Ubuntu 24.04): `build-essential`, `pkg-config` and `libfontconfig1-dev`.
- Native execution requires an available Windows desktop or Linux X11/Wayland
  session and a compatible WGPU graphics driver. A headless build does not
  verify the GUI. On Ubuntu 24.04, ensure the runtime libraries for the active
  display backend are installed (distinct from the build tools):
  - X11: `libx11-6`, `libx11-xcb1`, `libxcb1`, `libxcursor1`, `libxi6`,
    `libxkbcommon0`, `libxkbcommon-x11-0` (the last is required even if the
    application has already built successfully).
  - Wayland: `libwayland-client0`, `libwayland-cursor0`, `libxkbcommon0`.
  - Vulkan: `libvulkan1` plus a compatible driver, for example
    `mesa-vulkan-drivers` for Mesa/software Vulkan. For an EGL/OpenGL driver
    use the corresponding `libegl1` and `libgl1` runtime libraries; for
    Wayland with EGL also install `libwayland-egl1`.
- Linux system font lookup requires `libfontconfig1` at runtime.
- Linux System theme reads the desktop's XDG Settings portal over the session
  D-Bus (`xdg-desktop-portal` with the desktop's appropriate backend). It
  refreshes while System is selected; absent/no preference, unsupported
  values or a failed/slow query fall back to dark. Manual Light/Dark do not
  depend on the portal. The native file picker uses the XDG FileChooser portal
  with the desktop backend, or Zenity when the portal is unavailable. Install
  `zenity` if using that fallback. Some dialog backends cannot distinguish
  cancellation from service failure; a neutral retry message is shown. System
  font fallback uses installed fonts for filename characters outside the
  embedded UI subset (e.g. install `fonts-noto-cjk` on Ubuntu for CJK names).
  No Node.js, Python runtime, browser, WebView, or
  application-specific background service is needed.

From the root:

```sh
cargo build --workspace --locked
cargo run --locked -p bineditor-tool-desktop
```

The binary is `target/debug/bineditor-tool-desktop` (with `.exe` on Windows).
It can also be started from an unrelated working directory. Launch from a
terminal to see display/WGPU initialization errors and the selected GPU backend.
The bundled fonts need no runtime file installation.

### Validation

```sh
cargo test --locked -p bineditor-tool-core
cargo test --locked -p bineditor-tool-option-table
cargo test --locked -p bineditor-tool-desktop
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

The two daily CI jobs run on Ubuntu 24.04 and Windows 2025; formatting is checked
on Linux only. Native desktop, font legibility, graphics backend, DPI, and
normal closure require separate real platform checks. CI alone does not
prove them.

### Core document opening

`Document::open` and `open_with_control` open regular files read-only at the OS
level. Automatic format detection recognizes `.bin` and `.hex` case-insensitively;
an explicit format overrides the suffix. An unknown suffix requires an explicit
selection. Core never alters the source. It records the original path, canonical
path, OS file identity, length and modification time; memory-loaded documents
also record the SHA-256 of the raw source bytes (including HEX text/line endings).
`Permission` describes editing eligibility, not a disk write operation.

- BIN at or below 256 MiB uses contiguous memory; larger BIN stays read-only with
  1 MiB pages and a true eight-page LRU cache. Contiguous loads confirm EOF
  even for a declared zero-byte source. Sequential reads bypass the page cache.
  Each paged read verifies the opened handle and both named source paths before
  and after (identical native path strings need only one named check);
  detected modification or failed verification invalidates the document.
- Intel HEX preserves sparse byte addresses, merges adjacent defined data and
  represents gaps by length, not synthesized data. Record types 00–05 are
  supported; type 02 wraps the 16-bit offset within its segment, whereas type
  04 extends linearly within the 32-bit address range. Start-address records
  are separate metadata. Format errors return a physical line and
  `HexErrorKind`. Identical overlaps count once, conflicting bytes are rejected.
  More than 256 MiB of unique data is read-only if successfully loaded; a 1 GiB internal working-allocation
  ceiling (including provenance/index/temporary allocations) rejects input
  that cannot be safely organized within it.
- `ByteRange` is checked, half-open and byte-based. Display grouping remains
  1/2/4 bytes per address, with no padding at the final partial group. A request
  can return at most 8 MiB of defined bytes and has a separate 32 MiB result
  allocation ceiling. Large scans use bounded requests. The synchronous control
  callback reports progress and supports cancellation between reads and
  organizing batches; it cannot interrupt a pending OS read.

Routine tests cover small files and injected resource limits. Explicit large-file
acceptance creates disposable synthetic files (including sparse files above
4 GiB and up to roughly 738 MB of HEX text per short-record threshold case).
Run on 64-bit Linux or Windows, not as daily CI. Confirm the actual temporary
volume, available disk space and RAM, including build and system headroom.
On Windows the 4 GiB case must confirm the sparse-file attribute before
extending; on Linux it first tests hole allocation. The test stops if sparse
setup or capacity checks fail; it never falls back to a dense 4 GiB file.
Run one case at a time for process peak measurements (Linux VmRSS/VmHWM in
KiB, Windows working-set/peak working-set in bytes, logical and allocated file
sizes in bytes). A failed measurement fails the test; missing platform evidence
is not a pass. The full ignored group runs serially in one process, so peaks
may include earlier cases and subcases:

```sh
cargo test --release --locked -p bineditor-tool-core --test large_files -- --ignored --test-threads=1 --nocapture
# Or run an individual case, e.g. the sparse BIN above 4 GiB:
cargo test --release --locked -p bineditor-tool-core --test large_files -- --ignored --exact actual_sparse_bin_32 --test-threads=1 --nocapture
```

The ignored `actual_short_record_capacity_34` additionally verifies 16-byte
records at 128/192/256 MiB and 128-byte records at 192/256 MiB without raising
the working-allocation ceiling.

### Memory BIN and Intel HEX editing

- Editable contiguous BIN documents and new unnamed BIN documents are limited
  to 256 MiB. Intel HEX editing is limited to 256 MiB of defined data,
  independent of address span. Requested read-only and capacity-read-only
  files remain protected.
- Core validates whole operations before committing them. Overwrite cannot
  extend a document; insertion and expansion can grow it up to the limit.
  Range deletion shifts the surviving tail forward; cropping removes the tail.
  Clearing requires an explicit confirmation; an empty BIN remains editable.
  Expansion repeats one fill Byte (default FF). A new document's
  initial fill is its comparison baseline. Opened BIN documents use their
  opened snapshot. Original values are retained lazily in 4 KiB blocks for
  differences at the **same Byte address**, not the identity of shifted data.
  Baseline bytes removed by shortening are retained until restored, independently
  of history eviction. Intel HEX uses the immutable parsed baseline shared
  with current sparse spans, comparing values and definition state at the same
  absolute address. Explicit FF differs from a gap. Overwrite may define holes
  inside existing bounds; insertion/deletion shift absolute addresses (including
  holes). Preview shows affected ranges, defined count and shift. Clearing
  retains the previous start for explicit append (EOF-only input starts at 0).
  Edits cannot cross the 32-bit address boundary. HEX expand/crop are unavailable.
- Undo and Redo jointly retain at most 200 entries and 512 MiB of history
  across all documents. A single entry that exceeds the limit is rejected;
  older reachable entries can be evicted only after preparation succeeds.
  Document data and original-value blocks have their own memory costs.
  Large edits can temporarily require substantial memory; history is never
  spilled to disk.

## Find HEX

Press **Ctrl+F** or use **Search → Find HEX**, the toolbar or the grid context menu.
Enter complete HEX bytes such as `35 46 F7` or `3546f7`. Spaces, tabs and newlines can
separate bytes. **F3** searches forward and **Shift+F3** backward, starting at the
cursor without wrapping. Choose **Use current selection** to require a complete
match inside that range. Choose **List all** and click a row to go to a match.

Search includes unsaved edits and works on read-only documents. Gaps never match
FF. Searching leaves data, history, files and the clipboard unchanged. Closing
the movable search window leaves a running search cancellable from the status bar.

### Read-only document comparison

Core compares two distinct current documents (including unsaved edits). BIN
bases are independent byte offsets; Intel HEX uses absolute addresses.
Undefined bytes and actual `FF` differ. The first scan counts every contiguous
difference range and retains at most 200; subsequent pages rescan from full
range boundaries in either direction. Independent bounded reads preserve the
visible cache and verify both paged sources before returning results. Failed
or cancelled work returns no partial page. Results do not hold editable data
snapshots. Metadata checks cannot guarantee atomic snapshots of external files.
The Desktop comparison page selects two open documents, supports synchronized side-by-side or stacked views, a 200-range difference list, previous/next difference navigation, and independent per-side HEX search and copy. It remains read-only; returning to editing preserves the documents. See the [Desktop guide](docs/desktop/USER_GUIDE.md#read-only-comparison).

Use **File → Export selection** (Ctrl+E) on regular, read-only or comparison tabs to export the current bytes as BIN or Intel HEX. In a comparison, confirm which side to export. Preview the mapping and gaps before confirming. This keeps unsaved edits and history intact. See [Export and recovery](docs/desktop/USER_GUIDE.md#export-and-recovery).

## Limitations

Grid cut is unavailable. Tabs do not persist between sessions. Native dialog behavior depends on the
platform. Some labels and path characters require matching system fonts. Background cancellation cannot
interrupt pending OS I/O.

One large job can run alongside a visible read. One additional request can wait. A waiting save needs confirmation before writing.
Use **Cancel queued request** to remove that request. Other tabs still allow small, independent
edits. Review and resubmit any blocked edit after the job finishes.

## License

[MIT](LICENSE). Embedded fonts have separate [licenses and source details](licenses/README.md).

Editable BIN and Intel HEX support equal-length HEX replacement with Ctrl+H. Preview all replacements in the selected search scope and confirm once; each completed batch is one Undo/Redo operation.

### File and grid defaults

View → Settings includes four categories. File defaults set new BIN fill (20), gap fill (FF), backup and verification (both initially off). Enter exactly two HEX digits for fill values. Save options apply to this operation only. Save As never backs up the original; accepting the switch back to normal Save restores the original backup choice for that operation. Editor preferences select 16 or 32 bytes per ordinary row, grid line interval (address unit or one byte), data size and spacing. Comparison keeps 16 bytes per side. Dark data values use white text. The sequence panel floats when space is insufficient.


## Recent files and drag-and-drop

**File → Recent files** and the empty workspace show the same ten most recent successfully opened paths, newest first. Restarting does not reopen documents. Reopening an entry uses its last successful explicit format and requested read-only choice. Capacity is evaluated again. If a remembered format cannot parse the file, choose whether to select another format or return. Other errors retain the list and the current document.

**View → Settings → File defaults → Record recent files** is enabled initially. Turning it off retains and pauses updates to the list; re-enabling does not backfill. Manage recent files removes individual items immediately or clears the whole list after confirmation. Full paths live in the active `state.json`; clear is not secure erasure of backups or previous picker directories. Recovering from a backup restores window state with an empty recent list. If automatic recording cannot save because the state file has changed on disk, a one-time status message appears; the opened document is unaffected. If removing an entry or clearing the list cannot be saved, a warning explains that old entries may reappear on restart.

Drop one file onto the main window to open it without changing the current edits or comparison. `.bin` and `.hex` (case-insensitive) open automatically; other extensions or no extension ask for the format. Use the existing Open or Open read-only menu when an explicit format or access mode is needed. Directories and identifiable multiple-file drops are rejected. Windows and Linux X11 provide file drop events; native Wayland support is not established. If dropping is unavailable, use Open or Recent files. The original-file backup, when selected, is one `.bak` beside the original.

Fixed Byte bookmarks are available under Search → Bookmarks. Ctrl+F2 toggles the current mark; F2/Shift+F2 cycle across valid marks. Bookmarks are stored separately from firmware by the accepted file path. Manage bookmarks shows both the selected display unit and exact Byte address; the grid and status summary identify the mark.

Validate the bilingual embedded guides with `python3 scripts/check_help.py`.
