use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

mod paths;
use paths::{normalize_explicit_path, split_quoted_tokens, unquote_git_path};

pub(super) fn normalize_rel_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_string();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineRange {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl LineRange {
    pub(super) fn overlaps_span(&self, start: usize, end: usize, margin: usize) -> bool {
        let low = start.saturating_sub(margin);
        let high = end.saturating_add(margin);
        self.start <= high && self.end >= low
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) is_new: bool,
    pub(super) net_lines: isize,
    pub(super) ranges: Vec<LineRange>,
    pub(super) added_lines: Vec<(usize, String)>,
    pub(super) has_hunk_data: bool,
}

impl ChangedFile {
    pub(super) fn touches_span(&self, start: usize, end: usize, margin: usize) -> bool {
        if self.is_new || !self.has_hunk_data {
            return true;
        }
        self.ranges
            .iter()
            .any(|range| range.overlaps_span(start, end, margin))
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct DiffScope {
    pub(super) source_label: String,
    pub(super) files: BTreeMap<String, ChangedFile>,
}

impl DiffScope {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(super) fn contains_path(&self, path: &str) -> bool {
        self.files.contains_key(&normalize_rel_path(path))
    }

    pub(super) fn get(&self, path: &str) -> Option<&ChangedFile> {
        self.files.get(&normalize_rel_path(path))
    }

    pub(super) fn changed_paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    pub(super) fn has_new_file_in_dir(&self, dir_path: &str) -> bool {
        let dir = normalize_rel_path(dir_path);
        self.files.values().any(|file| {
            file.is_new
                && (dir == "."
                    || dir.is_empty()
                    || file.path.starts_with(&format!("{dir}/"))
                    || file.path == dir)
        })
    }
}

struct GitDiffPlan<'a> {
    label: String,
    args: Vec<&'a str>,
    include_untracked: bool,
}

fn select_git_diff_plan<'a>(
    git_root: &Path,
    diff_ref: Option<&'a str>,
    staged: bool,
) -> GitDiffPlan<'a> {
    if staged {
        return GitDiffPlan {
            label: "staged".to_string(),
            args: vec![
                "diff",
                "--cached",
                "--unified=0",
                "--no-color",
                "--diff-filter=ACMR",
            ],
            include_untracked: false,
        };
    }
    if let Some(reference) = diff_ref {
        return GitDiffPlan {
            label: format!("diff:{reference}"),
            args: vec![
                "diff",
                "--unified=0",
                "--no-color",
                "--diff-filter=ACMR",
                reference,
            ],
            include_untracked: false,
        };
    }
    let mut args = vec!["diff", "--unified=0", "--no-color", "--diff-filter=ACMR"];
    args.push(if git_has_head(git_root) {
        "HEAD"
    } else {
        "--cached"
    });
    GitDiffPlan {
        label: "working-tree".to_string(),
        args,
        include_untracked: true,
    }
}

pub(super) fn collect_diff_scope(
    root: &Path,
    diff_ref: Option<&str>,
    staged: bool,
    explicit_files: &[PathBuf],
) -> Result<DiffScope> {
    if !explicit_files.is_empty() {
        return collect_explicit_files(root, explicit_files);
    }
    let canonical_root = std::fs::canonicalize(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let git_root = resolve_git_root(&canonical_root)?;
    let scan_relative = relative_to_base(&canonical_root, &git_root);
    let plan = select_git_diff_plan(&git_root, diff_ref, staged);

    let diff_text = run_git_scoped(&git_root, &plan.args, &scan_relative)?;
    let mut files = parse_unified_diff(&diff_text, &scan_relative);
    if plan.include_untracked {
        append_untracked_files(&git_root, &canonical_root, &scan_relative, &mut files)?;
    }

    Ok(DiffScope {
        source_label: plan.label,
        files,
    })
}

fn append_untracked_files(
    git_root: &Path,
    canonical_root: &Path,
    scan_relative: &str,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let untracked_text = run_git_scoped(
        git_root,
        &["ls-files", "--others", "--exclude-standard"],
        scan_relative,
    )?;
    for trimmed in untracked_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some(rel) = strip_scan_prefix(trimmed, scan_relative) {
            let content = std::fs::read_to_string(canonical_root.join(&rel)).unwrap_or_default();
            let added_lines = content
                .lines()
                .enumerate()
                .map(|(idx, line)| (idx + 1, line.to_string()))
                .collect::<Vec<_>>();
            let line_count = added_lines.len() as isize;
            files.entry(rel.clone()).or_insert(ChangedFile {
                path: rel,
                is_new: true,
                net_lines: line_count,
                ranges: vec![LineRange {
                    start: 1,
                    end: (line_count.max(1)) as usize,
                }],
                added_lines,
                has_hunk_data: true,
            });
        }
    }
    Ok(())
}

fn collect_explicit_files(root: &Path, explicit_files: &[PathBuf]) -> Result<DiffScope> {
    let canonical_root = std::fs::canonicalize(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let mut files = BTreeMap::new();
    for raw in explicit_files {
        let rel = normalize_explicit_path(&canonical_root, raw)?;
        if rel.is_empty() {
            continue;
        }
        let mut added_lines = Vec::new();
        if let Ok(content) = std::fs::read_to_string(canonical_root.join(&rel)) {
            added_lines = content
                .lines()
                .enumerate()
                .map(|(idx, line)| (idx + 1, line.to_string()))
                .collect();
        }
        files.insert(
            rel.clone(),
            ChangedFile {
                path: rel,
                is_new: false,
                net_lines: 0,
                ranges: Vec::new(),
                added_lines,
                has_hunk_data: false,
            },
        );
    }
    Ok(DiffScope {
        source_label: "explicit-files".to_string(),
        files,
    })
}

fn resolve_git_root(target: &Path) -> Result<PathBuf> {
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

fn git_has_head(git_root: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn run_git_scoped(git_root: &Path, args: &[&str], scan_relative: &str) -> Result<String> {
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
    if !scan_relative.is_empty() {
        command.arg("--").arg(scan_relative);
    }
    let output = command.output().context("failed to run git")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn relative_to_base(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn strip_scan_prefix(git_relative: &str, scan_relative: &str) -> Option<String> {
    let normalized = normalize_rel_path(git_relative);
    if scan_relative.is_empty() {
        return Some(normalized);
    }
    let scan_norm = normalize_rel_path(scan_relative);
    let prefix = format!("{scan_norm}/");
    if let Some(rest) = normalized.strip_prefix(&prefix) {
        return Some(normalize_rel_path(rest));
    }
    if normalized == scan_norm {
        return Some(
            Path::new(&normalized)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or(normalized),
        );
    }
    None
}

pub(super) fn parse_unified_diff(
    diff_text: &str,
    scan_relative: &str,
) -> BTreeMap<String, ChangedFile> {
    let mut files = BTreeMap::<String, ChangedFile>::new();
    let mut state = DiffParseState {
        current_key: None,
        next_new_line: 0,
        scan_relative: scan_relative.to_string(),
    };

    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            state.start_file(rest, &mut files);
            continue;
        }
        state.consume_file_line(line, &mut files);
    }
    files
}

struct DiffParseState {
    current_key: Option<String>,
    next_new_line: usize,
    scan_relative: String,
}

impl DiffParseState {
    fn start_file(&mut self, rest: &str, files: &mut BTreeMap<String, ChangedFile>) {
        self.current_key = parse_diff_git_b_path(rest)
            .and_then(|path| strip_scan_prefix(&path, &self.scan_relative));
        self.next_new_line = 0;
        if let Some(key) = &self.current_key {
            files.entry(key.clone()).or_insert_with(|| ChangedFile {
                path: key.clone(),
                is_new: false,
                net_lines: 0,
                ranges: Vec::new(),
                added_lines: Vec::new(),
                has_hunk_data: false,
            });
        }
    }

    fn set_current_path(
        &mut self,
        path: &str,
        is_new: bool,
        files: &mut BTreeMap<String, ChangedFile>,
    ) {
        let Some(new_rel) = strip_scan_prefix(&unquote_git_path(path), &self.scan_relative) else {
            return;
        };
        if let Some(old_key) = self.current_key.take()
            && let Some(mut entry) = files.remove(&old_key)
        {
            entry.path = new_rel.clone();
            if is_new {
                entry.is_new = true;
            }
            files.insert(new_rel.clone(), entry);
        } else {
            files.entry(new_rel.clone()).or_insert_with(|| ChangedFile {
                path: new_rel.clone(),
                is_new,
                net_lines: 0,
                ranges: Vec::new(),
                added_lines: Vec::new(),
                has_hunk_data: false,
            });
        }
        self.current_key = Some(new_rel);
    }

    fn consume_file_line(&mut self, line: &str, files: &mut BTreeMap<String, ChangedFile>) {
        if let Some(path) = line.strip_prefix("rename to ") {
            self.set_current_path(path, false, files);
            return;
        }
        if let Some(path) = line.strip_prefix("copy to ") {
            self.set_current_path(path, true, files);
            return;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let path = unquote_git_path(rest);
            if let Some(path) = path.strip_prefix("b/") {
                self.set_current_path(path, false, files);
            }
        }
        let Some(key) = self.current_key.as_deref() else {
            return;
        };
        let Some(entry) = files.get_mut(key) else {
            return;
        };
        if line.starts_with("new file mode ") {
            entry.is_new = true;
            return;
        }
        if let Some(hunk) = parse_hunk_header(line) {
            self.apply_hunk(hunk, entry);
            return;
        }
        if self.next_new_line > 0
            && let Some(added) = line.strip_prefix('+')
            && !line.starts_with("+++ ")
        {
            entry
                .added_lines
                .push((self.next_new_line, added.to_string()));
            self.next_new_line += 1;
        }
    }

    fn apply_hunk(&mut self, hunk: HunkCounts, entry: &mut ChangedFile) {
        entry.has_hunk_data = true;
        entry.net_lines += hunk.new_count as isize - hunk.old_count as isize;
        let start = hunk.new_start.max(1);
        self.next_new_line = start;
        let end = if hunk.new_count == 0 {
            start
        } else {
            start + hunk.new_count - 1
        };
        entry.ranges.push(LineRange { start, end });
    }
}

fn parse_diff_git_b_path(rest: &str) -> Option<String> {
    if rest.starts_with('"') {
        let tokens = split_quoted_tokens(rest);
        if tokens.len() >= 2 {
            let token = unquote_git_path(&tokens[1]);
            if let Some(path) = token.strip_prefix("b/") {
                return Some(path.to_string());
            }
        }
        return None;
    }
    let marker = " b/";
    let index = rest.rfind(marker)?;
    Some(unquote_git_path(&rest[index + marker.len()..]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HunkCounts {
    old_count: usize,
    new_start: usize,
    new_count: usize,
}

fn parse_hunk_header(line: &str) -> Option<HunkCounts> {
    let rest = line.strip_prefix("@@ -")?;
    let end = rest.find(" @@")?;
    let body = &rest[..end];
    let (old_part, new_part) = body.split_once(" +")?;
    let (_, old_count) = parse_range_spec(old_part)?;
    let (new_start, new_count) = parse_range_spec(new_part)?;
    Some(HunkCounts {
        old_count,
        new_start,
        new_count,
    })
}

fn parse_range_spec(spec: &str) -> Option<(usize, usize)> {
    match spec.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((spec.parse().ok()?, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_zero_diff_hunks_and_net_lines() {
        let diff = "\
diff --git a/tools/app.py b/tools/app.py
index 1111111..2222222 100644
--- a/tools/app.py
+++ b/tools/app.py
@@ -10,2 +10,5 @@
@@ -30 +33,0 @@
diff --git a/tools/new_mod.py b/tools/new_mod.py
new file mode 100644
--- /dev/null
+++ b/tools/new_mod.py
@@ -0,0 +1,12 @@
";
        let files = parse_unified_diff(diff, "tools");
        assert_eq!(files.len(), 2);

        let app = files.get("app.py").unwrap();
        assert!(!app.is_new);
        assert_eq!(app.net_lines, 2); // +3 then -1
        assert_eq!(
            app.ranges,
            vec![
                LineRange { start: 10, end: 14 },
                LineRange { start: 33, end: 33 },
            ]
        );
        assert!(app.touches_span(12, 12, 0));
        assert!(app.touches_span(8, 8, 3));
        assert!(!app.touches_span(25, 25, 2));

        let new_mod = files.get("new_mod.py").unwrap();
        assert!(new_mod.is_new);
        assert_eq!(new_mod.net_lines, 12);
        assert!(new_mod.touches_span(99, 99, 0));
    }

    #[test]
    fn tracks_pure_renames_as_changed_files() {
        let diff = "\
diff --git a/src/old.py b/src/new.py
similarity index 100%
rename from src/old.py
rename to src/new.py
";
        let files = parse_unified_diff(diff, "");
        assert_eq!(files.len(), 1);
        let renamed = files
            .get("src/new.py")
            .expect("renamed path should be tracked");
        assert!(!renamed.is_new);
        assert!(!renamed.has_hunk_data);
        assert!(renamed.touches_span(10, 20, 0));
    }
}
