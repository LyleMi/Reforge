use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::{DiffSource, normalize_rel_path};

pub(crate) struct ConfigRevisions {
    pub(crate) old_text: Option<String>,
    pub(crate) new_text: Option<String>,
    pub(crate) git_rel: String,
}

pub(super) fn resolve_git_root(target: &Path) -> Result<PathBuf> {
    let dir = if target.is_file() {
        target.parent().unwrap_or(target)
    } else {
        target
    };
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("failed to run git rev-parse")?;
    if !output.status.success() {
        bail!(
            "target {} is not inside a git repository; pass --files <PATH> to check explicit files without git",
            target.display()
        );
    }
    let raw = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(std::fs::canonicalize(&raw).unwrap_or(raw))
}

pub(super) fn git_has_head(git_root: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .is_ok_and(|output| output.status.success())
}

pub(super) fn git_object_exists(git_root: &Path, spec: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["cat-file", "-e", spec])
        .output()
        .is_ok_and(|output| output.status.success())
}

pub(super) fn git_show(git_root: &Path, spec: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["show", spec])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_merge_base(git_root: &Path, left: &str, right: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["merge-base", left, right])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(super) fn run_git_scoped(git_root: &Path, args: &[&str], scan_relative: &str) -> Result<String> {
    let paths: Vec<&str> = if scan_relative.is_empty() {
        Vec::new()
    } else {
        vec![scan_relative]
    };
    run_git_with_paths(git_root, args, &paths)
}

pub(super) fn run_git_with_paths(
    git_root: &Path,
    args: &[&str],
    paths: &[&str],
) -> Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.quotepath=false")
        .arg("-c")
        .arg("diff.noprefix=false")
        .arg("-c")
        .arg("diff.mnemonicPrefix=false")
        .arg("-C")
        .arg(git_root)
        .args(args);
    if !paths.is_empty() {
        command.arg("--").args(paths);
    }
    let output = command.output().context("failed to run git")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn read_config_revisions(
    source: &DiffSource,
    config_path: &Path,
) -> Option<ConfigRevisions> {
    let git_root = source.git_root()?;
    let canonical_cfg =
        std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    let git_rel = normalize_rel_path(&canonical_cfg.strip_prefix(git_root).ok()?.to_string_lossy());
    let (old_text, new_text) = match source {
        DiffSource::WorkingTree { has_head, .. }
        | DiffSource::ExplicitFiles { has_head, .. } => (
            has_head.then(|| git_show(git_root, &format!("HEAD:{git_rel}"))).flatten(),
            std::fs::read_to_string(&canonical_cfg).ok(),
        ),
        DiffSource::Staged { has_head, .. } => (
            has_head.then(|| git_show(git_root, &format!("HEAD:{git_rel}"))).flatten(),
            git_show(git_root, &format!(":{git_rel}")),
        ),
        DiffSource::DiffRef { reference, .. } => {
            read_diff_ref_revisions(git_root, reference, &git_rel, &canonical_cfg)
        }
        DiffSource::None => return None,
    };
    Some(ConfigRevisions {
        old_text,
        new_text,
        git_rel,
    })
}

fn read_diff_ref_revisions(
    git_root: &Path,
    reference: &str,
    git_rel: &str,
    canonical_cfg: &Path,
) -> (Option<String>, Option<String>) {
    if let Some((left, right)) = reference.split_once("...") {
        let left = if left.is_empty() { "HEAD" } else { left };
        let right = if right.is_empty() { "HEAD" } else { right };
        let base = git_merge_base(git_root, left, right).unwrap_or_else(|| left.to_string());
        return (
            git_show(git_root, &format!("{base}:{git_rel}")),
            git_show(git_root, &format!("{right}:{git_rel}")),
        );
    }
    if let Some((left, right)) = reference.split_once("..") {
        let left = if left.is_empty() { "HEAD" } else { left };
        let right = if right.is_empty() { "HEAD" } else { right };
        return (
            git_show(git_root, &format!("{left}:{git_rel}")),
            git_show(git_root, &format!("{right}:{git_rel}")),
        );
    }
    (
        git_show(git_root, &format!("{reference}:{git_rel}")),
        std::fs::read_to_string(canonical_cfg).ok(),
    )
}
