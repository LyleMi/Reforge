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
    if let Some(relative) = crate::pathing::strip_root_prefix(path, root) {
        return format!("root/{}", crate::pathing::display_path(&relative));
    }
    let normalized = crate::pathing::display_path(path);
    let trimmed = normalized.trim_end_matches('/');
    let (parent_opt, file_name) = match trimmed.rsplit_once('/') {
        Some(("", name)) => (Some("/".to_string()), name),
        Some((parent, name)) => {
            let bytes = parent.as_bytes();
            let is_drive = bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
            let parent_path = if is_drive {
                format!("{parent}/")
            } else {
                parent.to_string()
            };
            (Some(parent_path), name)
        }
        None => (None, trimmed),
    };
    if let Some(parent) = parent_opt
        && let Some(relative_root) = crate::pathing::strip_root_prefix(root, Path::new(&parent))
    {
        return format!(
            "ancestor/{}/{file_name}",
            relative_root.components().count()
        );
    }
    format!("external/{file_name}")
}

fn is_ignorable_policy_error(kind: std::io::ErrorKind, allow_permission_denied: bool) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::NotFound | std::io::ErrorKind::IsADirectory
    ) || (allow_permission_denied && kind == std::io::ErrorKind::PermissionDenied)
}

fn git_path(directory: &Path, args: &[&str]) -> Option<PathBuf> {
    let path = PathBuf::from(crate::pathing::git_stdout(directory, args)?);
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

    #[test]
    fn stable_policy_path_handles_windows_verbatim_and_case_variant_roots() {
        assert_eq!(
            stable_policy_path(
                Path::new(r"\\?\C:\Work\Repo"),
                Path::new(r"c:\work\repo\crates\a\.gitignore")
            ),
            "root/crates/a/.gitignore"
        );
        assert_eq!(
            stable_policy_path(
                Path::new(r"c:\work\repo\crates\app"),
                Path::new(r"\\?\C:\Work\Repo\.gitignore")
            ),
            "ancestor/2/.gitignore"
        );
        assert_eq!(
            stable_policy_path(
                Path::new(r"\\?\UNC\Server\Share\Repo"),
                Path::new(r"\\server\share\repo\sub\.ignore")
            ),
            "root/sub/.ignore"
        );
        assert_eq!(
            stable_policy_path(Path::new(r"C:\repo\sub"), Path::new(r"c:\.gitignore")),
            "ancestor/2/.gitignore"
        );
        assert_eq!(
            stable_policy_path(Path::new("/repo/sub"), Path::new("/.gitignore")),
            "ancestor/2/.gitignore"
        );
    }
}
