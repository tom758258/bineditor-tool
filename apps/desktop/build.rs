use std::{env, path::Path, process::Command};

fn output(command: &mut Command) -> Option<String> {
    let result = command.output().ok()?;
    if !result.status.success() {
        return None;
    }
    Some(String::from_utf8(result.stdout).ok()?.trim().to_owned())
}
fn version(lock: &str, name: &str) -> String {
    lock.split("[[package]]")
        .find_map(|p| {
            let matches = p.lines().any(|l| l == format!("name = \"{name}\""));
            matches
                .then(|| {
                    p.lines()
                        .find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))
                        .map(str::to_owned)
                })
                .flatten()
        })
        .unwrap_or_default()
}
#[cfg(windows)]
fn windows_resources() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/bineditor-icon.ico");
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo product version");
    let parts = [
        "CARGO_PKG_VERSION_MAJOR",
        "CARGO_PKG_VERSION_MINOR",
        "CARGO_PKG_VERSION_PATCH",
    ]
    .map(|key| {
        env::var(key)
            .expect("Cargo version component")
            .parse::<u16>()
            .expect("Windows version component must fit u16")
    });
    let [major, minor, patch] = parts;
    let icon = std::path::PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"),
    )
    .join("assets/bineditor-icon.ico");
    assert!(icon.is_file(), "Missing application icon");
    let icon = icon
        .to_str()
        .expect("Windows icon path must be Unicode")
        .replace('\\', "/");
    let resource = format!(
        r#"
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "BinEditor Tool\0"
   VALUE "FileVersion", "{version}\0"
   VALUE "InternalName", "bineditor-tool-desktop\0"
   VALUE "OriginalFilename", "BinEditor Tool.exe\0"
   VALUE "ProductName", "BinEditor Tool\0"
   VALUE "ProductVersion", "{version}\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 1200
 END
END
"#
    );
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"))
        .join("bineditor.rc");
    std::fs::write(&out, resource).expect("Write Windows resource definition");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_required()
        .expect("Embed Windows application icon and version");
}

fn main() {
    #[cfg(all(windows, target_env = "msvc"))]
    static_vcruntime::metabuild();
    #[cfg(windows)]
    windows_resources();
    let root = Path::new("../..");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    // Product version comes directly from Cargo. Do not read Git or
    // invalidate ordinary builds for unrelated repository state.
    println!("cargo:rerun-if-env-changed=RUSTC");
    let rust = env::var_os("RUSTC")
        .and_then(|rust| output(Command::new(rust).arg("--version")))
        .and_then(|line| line.split_whitespace().nth(1).map(str::to_owned))
        .filter(|v| {
            v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        });
    println!(
        "cargo:rustc-env=BINEDITOR_RUST={}",
        rust.unwrap_or_default()
    );
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap_or_default();
    for name in [
        "egui",
        "eframe",
        "image",
        "pulldown-cmark",
        "arboard",
        "rfd",
        "serde_json",
        "sys-locale",
        "async-io",
        "futures-lite",
        "zbus",
    ] {
        println!(
            "cargo:rustc-env=BINEDITOR_{}={}",
            name.replace('-', "_").to_ascii_uppercase(),
            version(&lock, name)
        );
    }
}
