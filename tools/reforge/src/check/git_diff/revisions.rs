use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use reforge_engine::api::strip_verbatim_prefix;

use crate::fs_util::{resolve_path_preserving_leaf, strip_base_prefix, strip_utf8_bom};

use super::git_cmd::{
    git_cat_file_batch_blobs, git_entry_is_symlink, git_merge_base, git_show_single_blob,
    list_git_drifted_entries, list_git_untracked_files,
};
use super::paths::{
    decode_text_bytes, join_scan_relative, normalize_rel_path, read_regular_file_bytes,
    relative_to_base, strip_scan_prefix,
};
use super::{ChangedFile, DiffScope, DiffSource};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffRefSpec<'a> {
    TripleDot { left: &'a str, right: &'a str },
    DoubleDot { left: &'a str, right: &'a str },
    Single(&'a str),
}

pub(super) fn parse_diff_ref_spec(reference: &str) -> DiffRefSpec<'_> {
    fn default_head(s: &str) -> &str {
        if s.is_empty() { "HEAD" } else { s }
    }
    if let Some((left, right)) = reference.split_once("...") {
        DiffRefSpec::TripleDot {
            left: default_head(left),
            right: default_head(right),
        }
    } else if let Some((left, right)) = reference.split_once("..") {
        DiffRefSpec::DoubleDot {
            left: default_head(left),
            right: default_head(right),
        }
    } else {
        DiffRefSpec::Single(reference)
    }
}

pub(in crate::check) struct ConfigRevisions {
    pub(in crate::check) old_text: Option<String>,
    pub(in crate::check) new_text: Option<String>,
    pub(in crate::check) git_rel: String,
}

struct PendingBlob {
    cache_key: Option<String>,
    abs_path: PathBuf,
    git_spec: String,
}

impl DiffScope {
    fn git_target_tree_rev(&self) -> Option<(&Path, &str)> {
        match &self.diff_source {
            DiffSource::Staged { git_root, .. } => Some((git_root.as_path(), "")),
            DiffSource::DiffRef {
                git_root,
                reference,
            } => match parse_diff_ref_spec(reference) {
                DiffRefSpec::TripleDot { right, .. } | DiffRefSpec::DoubleDot { right, .. } => {
                    Some((git_root.as_path(), right))
                }
                DiffRefSpec::Single(_) => None,
            },
            _ => None,
        }
    }

    pub(in crate::check) fn uses_git_target_tree(&self) -> bool {
        self.git_target_tree_rev().is_some()
    }

    fn scan_relative_for(&self, git_root: &Path) -> String {
        if !self.scan_relative.is_empty() {
            return self.scan_relative.clone();
        }
        self.scan_root
            .as_deref()
            .map(|root| relative_to_base(root, git_root))
            .unwrap_or_default()
    }

    fn git_rel_for(&self, git_root: &Path, normalized_rel: &str) -> String {
        let scan_relative = self.scan_relative_for(git_root);
        join_scan_relative(&scan_relative, normalized_rel)
    }

    pub(in crate::check) fn target_source_overrides(
        &self,
    ) -> Result<BTreeMap<PathBuf, Option<Vec<u8>>>> {
        let (Some((git_root, rev)), Some(scan_root)) =
            (self.git_target_tree_rev(), self.scan_root.as_deref())
        else {
            return Ok(BTreeMap::new());
        };
        let scan_relative = self.scan_relative_for(git_root);
        let mut overrides = BTreeMap::new();
        let mut pending: Vec<PendingBlob> = Vec::new();
        let mut queued = BTreeSet::new();

        for (rel, changed) in &self.files {
            if let Some(old_rel) = changed
                .renamed_from
                .as_deref()
                .filter(|r| !self.files.contains_key(*r))
            {
                overrides.insert(scan_root.join(old_rel), None);
            }
            let norm = normalize_rel_path(rel);
            let abs_path = scan_root.join(rel);
            let git_rel = join_scan_relative(&scan_relative, &norm);
            let renamed_sym = changed.rename_source_path().is_some()
                && !changed.has_hunk_data
                && git_entry_is_symlink(git_root, rev, &git_rel)?;
            if changed.is_deleted || self.is_symlink_path(&norm) || renamed_sym {
                overrides.insert(abs_path, None);
                self.target_text_cache.borrow_mut().insert(norm, None);
            } else if queued.insert(abs_path.clone()) {
                pending.push(PendingBlob {
                    cache_key: Some(norm),
                    abs_path,
                    git_spec: format!("{rev}:{git_rel}"),
                });
            }
        }
        for sym in &self.symlink_paths {
            overrides.entry(scan_root.join(sym)).or_insert(None);
            self.target_text_cache
                .borrow_mut()
                .entry(normalize_rel_path(sym))
                .or_insert(None);
        }

        collect_workspace_isolation_pending(
            git_root,
            scan_root,
            &scan_relative,
            rev,
            &mut overrides,
            &mut queued,
            &mut pending,
        )?;

        if !pending.is_empty() {
            let specs: Vec<String> = pending.iter().map(|item| item.git_spec.clone()).collect();
            let mut cache = self.target_text_cache.borrow_mut();
            for (item, bytes) in pending
                .into_iter()
                .zip(git_cat_file_batch_blobs(git_root, &specs)?)
            {
                if let Some(norm) = item.cache_key {
                    cache.insert(norm, bytes.as_deref().and_then(decode_text_bytes));
                }
                overrides.insert(item.abs_path, bytes);
            }
        }
        Ok(overrides)
    }

    pub(in crate::check) fn read_target_file_or_disk(
        &self,
        root: &Path,
        rel_path: &str,
    ) -> Result<Option<String>> {
        if self.scan_root.is_some() {
            self.read_target_file(rel_path)
        } else {
            super::paths::read_text_file(&crate::fs_util::dir_of_path(root).join(rel_path))
        }
    }

    pub(in crate::check) fn read_target_file(&self, rel_path: &str) -> Result<Option<String>> {
        let norm = normalize_rel_path(rel_path);
        cached_text_read(&self.target_text_cache, &norm, || {
            if self.is_symlink_path(&norm) {
                return Ok(None);
            }
            let disk_path = self.scan_root.as_deref().map(|root| root.join(&norm));
            let (bytes, _) = self.read_target_tree_bytes(
                |git_root| self.git_rel_for(git_root, &norm),
                disk_path.as_deref(),
                false,
            )?;
            Ok(bytes.and_then(|raw| decode_text_bytes(&raw)))
        })
    }

    pub(in crate::check) fn read_base_file(&self, rel_path: &str) -> Result<Option<String>> {
        let Some(git_root) = self.diff_source.git_root() else {
            return Ok(None);
        };
        let git_rel = self.git_rel_for(git_root, &normalize_rel_path(rel_path));
        self.read_base_text_for_git_rel(&git_rel)
    }

    pub(in crate::check) fn read_base_file_for(
        &self,
        file: &ChangedFile,
    ) -> Result<Option<String>> {
        if let Some(outside) = file.renamed_from_outside_scan.as_deref() {
            return self.read_base_text_for_git_rel(outside);
        }
        self.read_base_file(file.renamed_from.as_deref().unwrap_or(&file.path))
    }

    fn read_base_text_for_git_rel(&self, git_rel: &str) -> Result<Option<String>> {
        let key = normalize_rel_path(git_rel);
        cached_text_read(&self.base_text_cache, &key, || {
            Ok(self
                .read_base_bytes_for_git_rel(&key)?
                .and_then(|bytes| decode_text_bytes(&bytes)))
        })
    }

    fn read_target_tree_bytes(
        &self,
        git_rel: impl FnOnce(&Path) -> String,
        disk_path: Option<&Path>,
        check_git_symlink: bool,
    ) -> Result<(Option<Vec<u8>>, String)> {
        if let Some((git_root, rev)) = self.git_target_tree_rev() {
            let git_rel = git_rel(git_root);
            let spec = format!("{rev}:{git_rel}");
            let bytes = if check_git_symlink && git_entry_is_symlink(git_root, rev, &git_rel)? {
                None
            } else {
                git_show_single_blob(git_root, &spec)?
            };
            return Ok((bytes, spec));
        }
        let Some(path) = disk_path else {
            return Ok((None, String::new()));
        };
        Ok((read_regular_file_bytes(path)?, path.display().to_string()))
    }

    fn git_base_tree_rev(&self) -> Result<Option<(&Path, String)>> {
        match &self.diff_source {
            DiffSource::WorkingTree { git_root, has_head }
            | DiffSource::Staged { git_root, has_head }
            | DiffSource::ExplicitFiles {
                git_root: Some(git_root),
                has_head,
            } => Ok(has_head.then(|| (git_root.as_path(), "HEAD".to_string()))),
            DiffSource::DiffRef {
                git_root,
                reference,
            } => {
                let rev = match parse_diff_ref_spec(reference) {
                    DiffRefSpec::TripleDot { left, right } => {
                        if self.merge_base_cache.borrow().is_none() {
                            *self.merge_base_cache.borrow_mut() =
                                Some(git_merge_base(git_root, left, right)?);
                        }
                        self.merge_base_cache
                            .borrow()
                            .as_ref()
                            .and_then(Clone::clone)
                            .unwrap_or_else(|| left.to_string())
                    }
                    DiffRefSpec::DoubleDot { left, .. } | DiffRefSpec::Single(left) => {
                        left.to_string()
                    }
                };
                Ok(Some((git_root.as_path(), rev)))
            }
            DiffSource::ExplicitFiles { git_root: None, .. } | DiffSource::None => Ok(None),
        }
    }

    fn read_base_bytes_for_git_rel(&self, git_rel: &str) -> Result<Option<Vec<u8>>> {
        let Some((git_root, rev)) = self.git_base_tree_rev()? else {
            return Ok(None);
        };
        if git_entry_is_symlink(git_root, &rev, git_rel)? {
            return Ok(None);
        }
        git_show_single_blob(git_root, &format!("{rev}:{git_rel}"))
    }

    fn resolve_git_config_path(&self, config_path: &Path) -> Option<(PathBuf, String)> {
        let git_root = strip_verbatim_prefix(self.diff_source.git_root()?);
        let resolved_cfg = resolve_path_preserving_leaf(config_path);
        let git_rel = strip_base_prefix(&resolved_cfg, &git_root)?;
        Some((resolved_cfg, git_rel))
    }

    fn read_target_config_cached(
        &self,
        resolved_cfg: &Path,
        git_rel: &str,
    ) -> Result<Option<String>> {
        cached_text_read(&self.config_target_cache, git_rel, || {
            let (bytes, label) =
                self.read_target_tree_bytes(|_| git_rel.to_string(), Some(resolved_cfg), true)?;
            bytes
                .map(|raw| decode_config_bytes(raw, &label))
                .transpose()
        })
    }

    pub(in crate::check) fn read_target_config_text(
        &self,
        config_path: &Path,
    ) -> Result<Option<Option<String>>> {
        let Some((resolved_cfg, git_rel)) = self.resolve_git_config_path(config_path) else {
            return Ok(None);
        };
        Ok(Some(
            self.read_target_config_cached(&resolved_cfg, &git_rel)?,
        ))
    }

    pub(in crate::check) fn read_config_revisions(
        &self,
        config_path: &Path,
    ) -> Result<Option<ConfigRevisions>> {
        let Some((resolved_cfg, git_rel)) = self.resolve_git_config_path(config_path) else {
            return Ok(None);
        };
        let old_text = self
            .read_base_bytes_for_git_rel(&git_rel)?
            .map(|raw| decode_config_bytes(raw, &git_rel))
            .transpose()?;
        let new_text = self.read_target_config_cached(&resolved_cfg, &git_rel)?;
        Ok(Some(ConfigRevisions {
            old_text,
            new_text,
            git_rel,
        }))
    }
}

fn collect_workspace_isolation_pending(
    git_root: &Path,
    scan_root: &Path,
    scan_relative: &str,
    rev: &str,
    overrides: &mut BTreeMap<PathBuf, Option<Vec<u8>>>,
    queued: &mut BTreeSet<PathBuf>,
    pending: &mut Vec<PendingBlob>,
) -> Result<()> {
    for entry in list_git_drifted_entries(git_root, scan_relative, rev)? {
        if let Some(rel) = strip_scan_prefix(&entry.target_path, scan_relative) {
            let abs_path = scan_root.join(rel);
            if !overrides.contains_key(&abs_path) && queued.insert(abs_path.clone()) {
                if entry.is_regular_blob {
                    pending.push(PendingBlob {
                        cache_key: None,
                        abs_path,
                        git_spec: format!("{rev}:{}", entry.target_path),
                    });
                } else {
                    overrides.insert(abs_path, None);
                }
            }
        }
    }

    for entry in list_git_untracked_files(git_root, scan_relative)? {
        if let Some(rel) = strip_scan_prefix(&entry, scan_relative) {
            let abs_path = scan_root.join(rel);
            if overrides.contains_key(&abs_path) || !queued.insert(abs_path.clone()) {
                continue;
            }
            if rev.is_empty() || git_entry_is_symlink(git_root, rev, &entry)? {
                overrides.insert(abs_path, None);
            } else {
                pending.push(PendingBlob {
                    cache_key: None,
                    abs_path,
                    git_spec: format!("{rev}:{entry}"),
                });
            }
        }
    }
    Ok(())
}

fn cached_text_read(
    cache: &RefCell<BTreeMap<String, Option<String>>>,
    key: &str,
    compute: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<String>> {
    if let Some(cached) = cache.borrow().get(key) {
        return Ok(cached.clone());
    }
    let text = compute()?;
    cache.borrow_mut().insert(key.to_owned(), text.clone());
    Ok(text)
}

fn decode_config_bytes(bytes: Vec<u8>, label: &str) -> Result<String> {
    let text = String::from_utf8(bytes)
        .map_err(|err| anyhow::anyhow!("configuration file `{label}` is not valid UTF-8: {err}"))?;
    Ok(strip_utf8_bom(&text).to_owned())
}
