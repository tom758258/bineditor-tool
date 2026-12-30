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
fn main() {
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
