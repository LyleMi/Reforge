use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ignore::Match;
use ignore::gitignore::Gitignore;
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(super) struct IgnorePolicy {
    files: BTreeMap<PathBuf, Vec<u8>>,
    git_root: Option<PathBuf>,
    git_info_exclude: Option<PathBuf>,
    git_global_exclude: Option<PathBuf>,
}

impl IgnorePolicy {
    pub(super) fn for_root(root: &Path, git_ignore: bool) -> Result<Self> {
        let mut policy = Self::default();
        let directory = crate::pathing::dir_of_path(root);
        policy.observe_directory(directory, git_ignore, false)?;
        for parent in directory.ancestors().skip(1) {
            policy.observe_directory(parent, git_ignore, true)?;
        }
        let cleaned = crate::pathing::strip_verbatim_prefix(directory);
        policy.git_root = cleaned
            .ancestors()
            .find(|dir| !dir.as_os_str().is_empty() && dir.join(".git").exists())
            .map(Path::to_path_buf);
        if git_ignore {
            policy.observe_git_excludes(&cleaned)?;
        }
        Ok(policy)
    }

    pub(super) fn override_ignore_cache(&self, no_gitignore: bool) -> OverrideIgnoreCache {
        OverrideIgnoreCache::new(
            self.git_root.as_deref(),
            self.git_info_exclude.as_deref(),
            self.git_global_exclude.as_deref(),
            no_gitignore,
        )
    }

    pub(super) fn observe_directory(
        &mut self,
        directory: &Path,
        git_ignore: bool,
        allow_permission_denied: bool,
    ) -> Result<()> {
        self.observe_file(directory.join(".ignore"), allow_permission_denied)?;
        if git_ignore {
            self.observe_file(directory.join(".gitignore"), allow_permission_denied)?;
        }
        Ok(())
    }

    fn observe_git_excludes(&mut self, directory: &Path) -> Result<()> {
        if self.git_root.is_some()
            && let Some(path) =
                crate::pathing::git_path(directory, &["rev-parse", "--git-path", "info/exclude"])
        {
            self.observe_file(path.clone(), true)?;
            self.git_info_exclude = Some(path);
        }
        if let Some(path) = crate::pathing::git_path(
            directory,
            &["config", "--path", "--get", "core.excludesFile"],
        ) {
            self.observe_file(path.clone(), true)?;
            self.git_global_exclude = Some(path);
        } else if let Some(config) = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .or_else(|| {
                std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".config"))
            })
        {
            let global_ignore = config.join("git/ignore");
            self.observe_file(global_ignore.clone(), true)?;
            self.git_global_exclude = Some(global_ignore);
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
            let is_drive = parent.len() == 2 && reforge_schema::is_windows_drive_prefix(parent);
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

pub(super) struct OverrideIgnoreCache {
    no_gitignore: bool,
    git_root: Option<PathBuf>,
    exclude_matcher: Option<Gitignore>,
    global_matcher: Option<Gitignore>,
    file_matchers: BTreeMap<PathBuf, Option<Gitignore>>,
}

impl OverrideIgnoreCache {
    fn new(
        git_root: Option<&Path>,
        git_info_exclude: Option<&Path>,
        git_global_exclude: Option<&Path>,
        no_gitignore: bool,
    ) -> Self {
        let exclude_matcher = (!no_gitignore)
            .then(|| git_info_exclude.and_then(load_gitignore_file))
            .flatten();
        let global_matcher = (!no_gitignore)
            .then(|| {
                git_global_exclude
                    .and_then(load_gitignore_file)
                    .or_else(|| Some(Gitignore::global().0))
            })
            .flatten();
        Self {
            no_gitignore,
            git_root: git_root.map(Path::to_path_buf),
            exclude_matcher,
            global_matcher,
            file_matchers: BTreeMap::new(),
        }
    }

    pub(super) fn is_ignored(&mut self, path: &Path, rel: &Path, root: &Path) -> bool {
        let mut cursor = root.to_path_buf();
        let mut components = rel.components().peekable();
        while let Some(component) = components.next() {
            cursor.push(component.as_os_str());
            if components.peek().is_some() && self.target_is_ignored(&cursor, true) {
                return true;
            }
        }
        self.target_is_ignored(path, false)
    }

    fn target_is_ignored(&mut self, target: &Path, is_dir: bool) -> bool {
        if let Some(parent) = target.parent() {
            let mut crossed_git_root = false;
            for dir in parent.ancestors().take_while(|d| !d.as_os_str().is_empty()) {
                if let Some(ignored) = self.check_file(&dir.join(".ignore"), target, is_dir) {
                    return ignored;
                }
                if !self.no_gitignore
                    && !crossed_git_root
                    && let Some(ignored) = self.check_file(&dir.join(".gitignore"), target, is_dir)
                {
                    return ignored;
                }
                if self.git_root.as_deref() == Some(dir) || dir.join(".git").exists() {
                    crossed_git_root = true;
                }
            }
        }
        !self.no_gitignore
            && self
                .exclude_matcher
                .as_ref()
                .and_then(|m| match_gitignore(m, target, is_dir))
                .or_else(|| {
                    self.global_matcher
                        .as_ref()
                        .and_then(|m| match_gitignore(m, target, is_dir))
                })
                .unwrap_or(false)
    }

    fn check_file(&mut self, ignore_file: &Path, target: &Path, is_dir: bool) -> Option<bool> {
        let matcher = self
            .file_matchers
            .entry(ignore_file.to_path_buf())
            .or_insert_with(|| load_gitignore_file(ignore_file));
        matcher
            .as_ref()
            .and_then(|m| match_gitignore(m, target, is_dir))
    }
}

fn load_gitignore_file(ignore_file: &Path) -> Option<Gitignore> {
    ignore_file.is_file().then(|| Gitignore::new(ignore_file).0)
}

fn match_gitignore(gi: &Gitignore, target: &Path, is_dir: bool) -> Option<bool> {
    match gi.matched_path_or_any_parents(target, is_dir) {
        Match::Ignore(_) => Some(true),
        Match::Whitelist(_) => Some(false),
        Match::None => None,
    }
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
            ..Default::default()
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
