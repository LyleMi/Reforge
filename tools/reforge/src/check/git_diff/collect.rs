use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use reforge_engine::api::{resolve_scan_root, strip_verbatim_prefix};

use crate::fs_util::{
    dir_of_path, is_regular_non_symlink_file, resolve_best_effort, strip_base_prefix,
};

use super::git_cmd::{
    git_blob_exists, git_has_head, git_object_type, list_git_untracked_files, resolve_git_root,
    run_git_scoped, run_git_with_paths, try_resolve_git_root,
};
use super::parser::parse_unified_diff_with_symlinks;
use super::paths::{
    join_scan_relative, map_remove_platform, path_is_under_dir, paths_equal_platform,
    read_text_file, relative_to_base, strip_scan_prefix,
};
use super::{ChangedFile, DiffScope, DiffSource, LineRange};

const GIT_DIFF_BASE_ARGS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=all",
    "--unified=0",
    "--no-color",
    "--diff-filter=ACMRDT",
];

struct GitDiffPlan<'a> {
    label: String,
    diff_source: DiffSource,
    args: Vec<&'a str>,
    include_untracked: bool,
    include_unborn_unstaged: bool,
}

fn select_git_diff_plan<'a>(
    git_root: PathBuf,
    has_head: bool,
    diff_ref: Option<&'a str>,
    staged: bool,
) -> Result<GitDiffPlan<'a>> {
    let mut args = GIT_DIFF_BASE_ARGS.to_vec();
    if staged {
        args.insert(1, "--cached");
        return Ok(GitDiffPlan {
            label: "staged".into(),
            diff_source: DiffSource::Staged { git_root, has_head },
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if let Some(reference) = diff_ref {
        let trimmed = reference.trim();
        if trimmed.is_empty() {
            bail!("--diff reference must not be empty");
        }
        if trimmed.starts_with('-') {
            bail!(
                "invalid --diff reference `{reference}`: revision references cannot start with `-`"
            );
        }
        args.extend(["--end-of-options", reference]);
        return Ok(GitDiffPlan {
            label: format!("diff:{reference}"),
            diff_source: DiffSource::DiffRef {
                git_root,
                reference: reference.to_string(),
            },
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if has_head {
        args.extend(["--end-of-options", "HEAD"]);
    } else {
        args.insert(1, "--cached");
    }
    Ok(GitDiffPlan {
        label: "working-tree".into(),
        diff_source: DiffSource::WorkingTree { git_root, has_head },
        args,
        include_untracked: true,
        include_unborn_unstaged: !has_head,
    })
}

pub(in crate::check) fn collect_diff_scope(
    root: &Path,
    diff_ref: Option<&str>,
    staged: bool,
    explicit_files: &[PathBuf],
) -> Result<DiffScope> {
    if !explicit_files.is_empty() {
        return collect_explicit_files(root, explicit_files);
    }
    let canonical_root = resolve_scan_root(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = dir_of_path(&canonical_root).to_path_buf();
    let git_root = resolve_git_root(&canonical_root)?;
    let scan_relative = relative_to_base(&canonical_root, &git_root);
    let has_head = git_has_head(&git_root)?;
    let plan = select_git_diff_plan(git_root.clone(), has_head, diff_ref, staged)?;

    let diff_text = run_git_scoped(&git_root, &plan.args, &scan_relative)?;
    let parsed = parse_unified_diff_with_symlinks(&diff_text, &scan_relative);
    let (mut files, mut symlink_paths) = (parsed.files, parsed.symlink_paths);
    if plan.include_unborn_unstaged {
        let unstaged = parse_unified_diff_with_symlinks(
            &run_git_scoped(&git_root, GIT_DIFF_BASE_ARGS, &scan_relative)?,
            &scan_relative,
        );
        symlink_paths.extend(unstaged.symlink_paths);
        for (rel, unstaged_file) in unstaged.files {
            if unstaged_file.is_deleted {
                files.remove(&rel);
            } else {
                insert_regular_untracked(&scan_base, rel, &mut files)?;
            }
        }
    }
    if plan.include_untracked {
        for entry in list_git_untracked_files(&git_root, &scan_relative)? {
            if let Some(rel) = strip_scan_prefix(&entry, &scan_relative)
                && !files.contains_key(&rel)
            {
                insert_regular_untracked(&scan_base, rel, &mut files)?;
            }
        }
    }

    Ok(DiffScope {
        source_label: plan.label,
        diff_source: plan.diff_source,
        scan_root: Some(scan_base),
        scan_relative,
        files,
        symlink_paths,
        ..Default::default()
    })
}

fn collect_explicit_files(root: &Path, explicit_files: &[PathBuf]) -> Result<DiffScope> {
    let canonical_root = resolve_scan_root(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = dir_of_path(&canonical_root).to_path_buf();
    let git_root = try_resolve_git_root(&scan_base)?;
    let has_head = git_root
        .as_deref()
        .map(git_has_head)
        .transpose()?
        .unwrap_or(false);
    let scan_relative = git_root
        .as_deref()
        .map(|gr| relative_to_base(&scan_base, gr))
        .unwrap_or_default();
    let git_context = git_root
        .as_deref()
        .map(|gr| (gr, scan_relative.as_str(), has_head));

    let mut rels = Vec::new();
    for raw in explicit_files {
        let rel = normalize_explicit_path(&scan_base, raw, git_context)?;
        if !rels.contains(&rel) {
            rels.push(rel);
        }
    }

    let (mut diff_files, symlink_paths) = if let Some(gr) = git_root.as_deref().filter(|_| has_head)
    {
        let git_rels: Vec<String> = rels
            .iter()
            .map(|r| join_scan_relative(&scan_relative, r))
            .collect();
        let mut args = GIT_DIFF_BASE_ARGS.to_vec();
        args.extend(["--end-of-options", "HEAD"]);
        let diff_text = if git_rels.iter().any(String::is_empty) {
            run_git_scoped(gr, &args, "")?
        } else {
            let refs: Vec<&str> = git_rels.iter().map(String::as_str).collect();
            run_git_with_paths(gr, &args, &refs)?
        };
        let parsed = parse_unified_diff_with_symlinks(&diff_text, &scan_relative);
        (parsed.files, parsed.symlink_paths)
    } else {
        (BTreeMap::new(), BTreeSet::new())
    };

    let mut files = BTreeMap::new();
    let explicit_git = git_root.as_deref().map(|git_root| ExplicitGitContext {
        git_root,
        canonical_root: &scan_base,
        scan_relative: &scan_relative,
        has_head,
    });
    for rel in &rels {
        match explicit_git.as_ref() {
            None => collect_non_git_explicit_entry(&scan_base, rel, &mut files)?,
            Some(ctx) => ctx.collect_entry(rel, &mut diff_files, &mut files)?,
        }
    }

    Ok(DiffScope {
        source_label: "explicit-files".into(),
        diff_source: DiffSource::ExplicitFiles { git_root, has_head },
        scan_root: Some(scan_base),
        scan_relative,
        files,
        symlink_paths,
        ..Default::default()
    })
}

fn collect_non_git_explicit_entry(
    canonical_root: &Path,
    rel: &str,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    if rel.is_empty() {
        return walk_explicit_dir_files(canonical_root, canonical_root, files);
    }
    let abs_path = canonical_root.join(rel);
    let meta = match std::fs::symlink_metadata(&abs_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bail!("explicit --files path `{rel}` does not exist");
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to inspect {}", abs_path.display()));
        }
    };
    if meta.file_type().is_dir() {
        walk_explicit_dir_files(canonical_root, &abs_path, files)?;
    } else if meta.file_type().is_file() {
        files.insert(rel.to_string(), ChangedFile::empty(rel.to_string(), false));
    }
    Ok(())
}

struct ExplicitGitContext<'a> {
    git_root: &'a Path,
    canonical_root: &'a Path,
    scan_relative: &'a str,
    has_head: bool,
}

impl ExplicitGitContext<'_> {
    fn collect_entry(
        &self,
        rel: &str,
        diff_files: &mut BTreeMap<String, ChangedFile>,
        files: &mut BTreeMap<String, ChangedFile>,
    ) -> Result<()> {
        let abs_path = if rel.is_empty() {
            self.canonical_root.to_path_buf()
        } else {
            self.canonical_root.join(rel)
        };
        let git_rel = join_scan_relative(self.scan_relative, rel);
        let is_dir = rel.is_empty()
            || abs_path.is_dir()
            || (self.has_head
                && !abs_path.exists()
                && git_object_type(self.git_root, &format!("HEAD:{git_rel}"))?.as_deref()
                    == Some("tree"));
        if is_dir {
            self.collect_dir(rel, &git_rel, diff_files, files)
        } else {
            self.collect_file(&abs_path, rel, &git_rel, diff_files, files)
        }
    }

    fn collect_dir(
        &self,
        rel: &str,
        git_rel: &str,
        diff_files: &mut BTreeMap<String, ChangedFile>,
        files: &mut BTreeMap<String, ChangedFile>,
    ) -> Result<()> {
        let matching: Vec<String> = diff_files
            .keys()
            .filter(|k| path_is_under_dir(k, rel))
            .cloned()
            .collect();
        for key in matching {
            if let Some(changed) = diff_files.remove(&key) {
                files.insert(key, changed);
            }
        }
        let listings: &[(&[&str], bool)] = if self.has_head {
            &[
                (&["ls-files", "-z"], false),
                (&["ls-files", "-z", "--others", "--exclude-standard"], true),
            ]
        } else {
            &[(
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ],
                true,
            )]
        };
        for &(ls_args, as_untracked) in listings {
            self.insert_listed_files(ls_args, git_rel, as_untracked, files)?;
        }
        Ok(())
    }

    fn insert_listed_files(
        &self,
        ls_args: &[&str],
        git_rel: &str,
        as_untracked: bool,
        files: &mut BTreeMap<String, ChangedFile>,
    ) -> Result<()> {
        let listed = run_git_scoped(self.git_root, ls_args, git_rel)?;
        for entry in listed.split('\0').filter(|e| !e.is_empty()) {
            if let Some(child_rel) = strip_scan_prefix(entry, self.scan_relative)
                && !files.contains_key(&child_rel)
            {
                if as_untracked {
                    insert_regular_untracked(self.canonical_root, child_rel, files)?;
                } else if is_regular_non_symlink_file(&self.canonical_root.join(&child_rel)) {
                    files.insert(child_rel.clone(), ChangedFile::empty(child_rel, false));
                }
            }
        }
        Ok(())
    }

    fn collect_file(
        &self,
        abs_path: &Path,
        rel: &str,
        git_rel: &str,
        diff_files: &mut BTreeMap<String, ChangedFile>,
        files: &mut BTreeMap<String, ChangedFile>,
    ) -> Result<()> {
        if self.has_head
            && let Some(changed) = map_remove_platform(diff_files, rel)
        {
            files.insert(changed.path.clone(), changed);
            return Ok(());
        }
        if abs_path.is_file() {
            let entry =
                if self.has_head && git_blob_exists(self.git_root, &format!("HEAD:{git_rel}"))? {
                    ChangedFile::empty(rel.to_string(), false)
                } else {
                    new_untracked_changed_file(rel.to_string(), abs_path)?
                };
            files.insert(rel.to_string(), entry);
            return Ok(());
        }
        if self.has_head
            && diff_files
                .values()
                .chain(files.values())
                .filter_map(|f| f.renamed_from.as_deref())
                .any(|old| paths_equal_platform(old, rel))
        {
            return Ok(());
        }
        let in_git = (self.has_head && git_blob_exists(self.git_root, &format!("HEAD:{git_rel}"))?)
            || git_blob_exists(self.git_root, &format!(":{git_rel}"))?;
        if in_git {
            let mut entry = ChangedFile::empty(rel.to_string(), false);
            entry.is_deleted = true;
            files.insert(rel.to_string(), entry);
            return Ok(());
        }
        bail!("explicit --files path `{rel}` does not exist on disk or in git HEAD/index")
    }
}

fn walk_explicit_dir_files(
    canonical_root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?
    {
        let entry = entry.with_context(|| format!("failed to read entry in {}", dir.display()))?;
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to inspect {}", entry.path().display()))?;
        entries.push((entry.path(), file_type));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, file_type) in entries {
        if path.file_name().is_some_and(|n| n == ".git") || file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_explicit_dir_files(canonical_root, &path, files)?;
        } else if file_type.is_file()
            && let Some(rel) = strip_base_prefix(&path, canonical_root).filter(|r| !r.is_empty())
        {
            files
                .entry(rel.clone())
                .or_insert_with(|| ChangedFile::empty(rel, false));
        }
    }
    Ok(())
}

fn insert_regular_untracked(
    scan_base: &Path,
    rel: String,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let abs = scan_base.join(&rel);
    if is_regular_non_symlink_file(&abs) {
        files.insert(rel.clone(), new_untracked_changed_file(rel, &abs)?);
    }
    Ok(())
}

fn new_untracked_changed_file(rel: String, abs_path: &Path) -> Result<ChangedFile> {
    let added_lines: Vec<(usize, String)> = read_text_file(abs_path)?
        .map(|t| {
            t.lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let line_count = added_lines.len() as isize;
    Ok(ChangedFile {
        path: rel,
        renamed_from: None,
        renamed_from_outside_scan: None,
        is_new: true,
        is_deleted: false,
        net_lines: line_count,
        ranges: vec![LineRange {
            start: 1,
            end: line_count.max(1) as usize,
        }],
        added_lines,
        removed_lines: Vec::new(),
        has_hunk_data: true,
    })
}

fn normalize_explicit_path(
    canonical_root: &Path,
    raw: &Path,
    git_context: Option<(&Path, &str, bool)>,
) -> Result<String> {
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let cwd = resolve_best_effort(&cwd);
    normalize_explicit_path_from(canonical_root, &cwd, raw, git_context)
}

fn normalize_explicit_path_from(
    canonical_root: &Path,
    cwd: &Path,
    raw: &Path,
    git_context: Option<(&Path, &str, bool)>,
) -> Result<String> {
    let (root, cwd) = (
        strip_verbatim_prefix(canonical_root),
        strip_verbatim_prefix(cwd),
    );
    let candidates = if raw.is_absolute() {
        vec![raw.to_path_buf()]
    } else {
        vec![cwd.join(raw), root.join(raw)]
    };
    let in_root: Vec<(PathBuf, String)> = candidates
        .iter()
        .filter_map(|c| {
            let resolved = resolve_best_effort(c);
            strip_base_prefix(&resolved, &root).map(|rel| (resolved, rel))
        })
        .collect();
    if in_root.is_empty() {
        bail!(
            "explicit path {} is outside target root {}; pass a path under the checked root",
            raw.display(),
            root.display()
        );
    }
    if let Some((_, rel)) = in_root.iter().find(|(resolved, _)| resolved.exists()) {
        return Ok(rel.clone());
    }
    if let Some((git_root, scan_relative, has_head)) = git_context {
        for (_, rel) in &in_root {
            let git_rel = join_scan_relative(scan_relative, rel);
            if (has_head && git_object_type(git_root, &format!("HEAD:{git_rel}"))?.is_some())
                || git_object_type(git_root, &format!(":{git_rel}"))?.is_some()
            {
                return Ok(rel.clone());
            }
        }
    }
    Ok(in_root[0].1.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestGitRepo;

    #[test]
    fn normalize_explicit_path_resolves_root_relative_and_deleted_git_blobs_from_subdir() {
        let repo = TestGitRepo::new("norm-subdir");
        let subpkg = repo.dir.join("subpkg");
        std::fs::create_dir_all(&subpkg).unwrap();
        repo.write("src/target.py", "x = 1\n");
        repo.write("src/deleted.py", "y = 2\n");
        repo.commit_all("init");
        std::fs::remove_file(repo.dir.join("src/deleted.py")).unwrap();

        let root = reforge_engine::api::resolve_scan_root(&repo.dir).unwrap();
        let sub = reforge_engine::api::resolve_scan_root(&subpkg).unwrap();
        for p in ["src/target.py", "src/deleted.py"] {
            assert_eq!(
                normalize_explicit_path_from(&root, &sub, Path::new(p), Some((&root, "", true)))
                    .unwrap(),
                p
            );
        }
    }
}
