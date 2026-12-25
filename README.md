# BinEditor Tool

[繁體中文](README.zh-TW.md)

A native Windows and Linux binary/Intel HEX editor under development. The
current version (0.1.0) only provides the phase-0 address-conversion demonstration,
not file editing. The 10 synthetic bytes are held in memory; switching the
display unit (1, 2, or 4 bytes/address) changes only grouping and address display.
The window also demonstrates Traditional Chinese, fixed-width hexadecimal data,
and system/light/dark themes. Nothing is saved on exit.

## Development

| Component | Responsibility |
| --- | --- |
| [Core](crates/bineditor-tool-core) | Standalone Rust address arithmetic; no GUI dependencies. |
| [Desktop](apps/desktop) | Native egui/eframe window using the WGPU renderer and calling Core. |

Both packages use one Cargo workspace, version and root lockfile.

### Requirements

- Rust stable with Cargo, rustfmt and Clippy (Edition 2024). eframe 0.38.1
  requires Rust 1.95 or newer; use the current stable toolchain.
- Windows x64: MSVC C++ build tools and Windows SDK; Linux x86_64: a C
  compiler/linker and standard development environment (e.g. Ubuntu 24.04
  `build-essential` and `pkg-config`).
- For native execution: an available Windows desktop or Linux X11/Wayland
  session and a compatible WGPU graphics driver (including suitable software
  Vulkan implementations). On Linux ensure X11/Wayland client and composition
  libraries and XKB runtime are installed; a headless build does not verify a GUI.
- No Node.js, Python runtime, browser, WebView, or background service is
  needed to run the built application.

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
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

The two daily CI jobs run on Ubuntu 24.04 and Windows 2025; formatting is checked
on Linux only. Native desktop, font legibility, graphics backend, DPI, and
normal closure require separate real platform checks. CI alone does not
prove them.

## Limitations

BIN/Intel HEX loading, editing, undo/redo, comparisons, settings, Help, packaging
and release acceptance are later phases. No real files are read or written here.
The embedded Traditional Chinese font is a limited demonstration subset; full
future UI and arbitrary filename coverage is not yet implemented.

## License

[MIT](LICENSE). Embedded fonts have separate [licenses and source details](licenses/README.md).
