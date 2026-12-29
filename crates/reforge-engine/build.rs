use std::path::{Path, PathBuf};
use std::process::Command;

fn git_stdout(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn git_path(path: &str) -> Option<PathBuf> {
    git_stdout(&["rev-parse", "--git-path", path]).map(PathBuf::from)
}

fn emit_rerun_if_file(path: &Path) {
    if path.is_file() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=REFORGE_BUILD_REVISION");
    if let Some(git_head) = git_path("HEAD")
        && git_head.is_file()
    {
        emit_rerun_if_file(&git_head);
        if let Ok(head) = std::fs::read_to_string(&git_head)
            && let Some(reference) = head.trim().strip_prefix("ref: ")
            && let Some(ref_path) = git_path(reference)
        {
            emit_rerun_if_file(&ref_path);
        }
        if let Some(packed_refs) = git_path("packed-refs") {
            emit_rerun_if_file(&packed_refs);
        }
    }

    let revision = std::env::var("REFORGE_BUILD_REVISION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| git_stdout(&["rev-parse", "HEAD"]));

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    if let Some(revision) = revision {
        println!("cargo:rustc-env=REFORGE_BUILD_REVISION={revision}");
        println!("cargo:rustc-env=REFORGE_LONG_VERSION={version} ({revision})");
    } else {
        println!("cargo:rustc-env=REFORGE_LONG_VERSION={version}");
    }
}
