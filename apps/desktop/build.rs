use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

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
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=../../docs/desktop");
    println!("cargo:rerun-if-changed=../../licenses");
    println!("cargo:rerun-if-env-changed=RUSTC");
    let git_command = |args: &[&str]| output(Command::new("git").arg("-C").arg(root).args(args));
    let is_checkout = git_command(&["rev-parse", "--show-toplevel"])
        .and_then(|p| PathBuf::from(p).canonicalize().ok())
        .is_some_and(|p| root.canonicalize().ok() == Some(p));
    let git = |args: &[&str]| if is_checkout { git_command(args) } else { None };
    if let Some(files) = git(&["ls-files"]) {
        for path in files.lines() {
            if !path.starts_with('"') {
                println!("cargo:rerun-if-changed={}", root.join(path).display());
            }
        }
    }
    // Watch the true repository HEAD and its ref, including linked worktrees.
    // No Git paths become part of the displayed version.
    for name in ["HEAD", "index", "packed-refs"] {
        if let Some(path) = git(&["rev-parse", "--git-path", name]) {
            let path = PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                root.join(path)
            };
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &reference])
    {
        let path = PathBuf::from(path);
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let revision = git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|x| x.len() >= 7 && x.bytes().all(|b| b.is_ascii_hexdigit()));
    let dirty = git(&["status", "--porcelain", "--untracked-files=normal"]);
    let revision = match (revision, dirty) {
        (Some(rev), Some(status)) if !status.is_empty() => format!("{rev} (modified)"),
        (Some(rev), Some(_)) => rev,
        _ => String::new(),
    };
    println!("cargo:rustc-env=BINEDITOR_BUILD_REV={revision}");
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
