use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct IgnorePolicy {
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl IgnorePolicy {
    pub(super) fn for_root(root: &Path, git_ignore: bool) -> Result<Self> {
        let mut policy = Self::default();
        let directory = if root.is_file() {
            root.parent().unwrap_or(root)
        } else {
            root
        };
        policy.observe_directory(directory, git_ignore)?;
        for parent in directory.ancestors().skip(1) {
            policy.observe_ancestor_directory(parent, git_ignore)?;
        }
        if git_ignore {
            policy.observe_git_excludes(directory)?;
        }
        Ok(policy)
    }

    pub(super) fn observe_directory(&mut self, directory: &Path, git_ignore: bool) -> Result<()> {
        self.observe_file(directory.join(".ignore"), false)?;
        if git_ignore {
            self.observe_file(directory.join(".gitignore"), false)?;
        }
        Ok(())
    }

    fn observe_ancestor_directory(&mut self, directory: &Path, git_ignore: bool) -> Result<()> {
        self.observe_file(directory.join(".ignore"), true)?;
        if git_ignore {
            self.observe_file(directory.join(".gitignore"), true)?;
        }
        Ok(())
    }

    fn observe_git_excludes(&mut self, directory: &Path) -> Result<()> {
        let directory = crate::pathing::strip_verbatim_prefix(directory);
        let in_git_repo = directory.ancestors().any(|dir| dir.join(".git").exists());
        if in_git_repo
            && let Some(path) = git_path(&directory, &["rev-parse", "--git-path", "info/exclude"])
        {
            self.observe_file(path, true)?;
        }
        if let Some(path) = git_path(
            &directory,
            &["config", "--path", "--get", "core.excludesFile"],
        ) {
            self.observe_file(path, true)?;
        } else if let Some(config) = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .or_else(|| {
                std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".config"))
            })
        {
            self.observe_file(config.join("git/ignore"), true)?;
        }
        Ok(())
    }

    fn observe_file(&mut self, path: PathBuf, allow_permission_denied: bool) -> Result<()> {
        if self.files.contains_key(&path) || path.is_dir() {
            return Ok(());
        }
        match fs::read(&path) {
            Ok(contents) => {
                self.files.insert(path, Sha256::digest(contents).to_vec());
            }
            Err(error) if is_ignorable_policy_error(error.kind(), allow_permission_denied) => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("failed to fingerprint ignore policy {}", path.display())
                });
            }
        }
        Ok(())
    }

    pub(super) fn digest(&self, root: &Path) -> String {
        let mut hash = Sha256::new();
        let mut entries = self
            .files
            .iter()
            .map(|(path, contents)| (stable_policy_path(root, path), contents))
            .collect::<Vec<_>>();
        entries.sort();
        for (path, contents) in entries {
            hash.update(path.as_bytes());
            hash.update([0]);
            hash.update(contents);
        }
        hex::encode(hash.finalize())
    }
}

fn stable_policy_path(root: &Path, path: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        return format!("root/{}", crate::pathing::display_path(relative));
    }
    if let Some(parent) = path.parent()
        && let Ok(relative_root) = root.strip_prefix(parent)
    {
        return format!(
            "ancestor/{}/{}",
            relative_root.components().count(),
            path.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    format!(
        "external/{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    )
}

fn is_ignorable_policy_error(kind: std::io::ErrorKind, allow_permission_denied: bool) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::NotFound | std::io::ErrorKind::IsADirectory
    ) || (allow_permission_denied && kind == std::io::ErrorKind::PermissionDenied)
}

fn git_path(directory: &Path, args: &[&str]) -> Option<PathBuf> {
    let output = std::process::Command::new("git")
        .current_dir(directory)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(text.trim());
    if path.as_os_str().is_empty() {
        return None;
    }
    Some(if path.is_absolute() {
        path
    } else {
        directory.join(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_does_not_depend_on_checkout_or_external_config_paths() {
        let contents = Sha256::digest(b"target/\n").to_vec();
        let policy = |base: &str| IgnorePolicy {
            files: BTreeMap::from([
                (
                    PathBuf::from(format!("/{base}/project/.gitignore")),
                    contents.clone(),
                ),
                (
                    PathBuf::from(format!("/{base}/global/ignore")),
                    contents.clone(),
                ),
            ]),
        };
        assert_eq!(
            policy("first").digest(Path::new("/first/project")),
            policy("second").digest(Path::new("/second/project"))
        );
        assert_eq!(
            stable_policy_path(
                Path::new(r"C:\repo"),
                Path::new(r"C:\repo\crates\a\.gitignore")
            ),
            "root/crates/a/.gitignore"
        );
    }
}
