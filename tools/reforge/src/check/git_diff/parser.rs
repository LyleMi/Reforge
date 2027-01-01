use std::collections::{BTreeMap, BTreeSet};

use super::paths::{normalize_rel_path, strip_scan_prefix};
use super::{ChangedFile, LineRange, RemovedLine};

pub(super) struct ParsedUnifiedDiff {
    pub(super) files: BTreeMap<String, ChangedFile>,
    pub(super) symlink_paths: BTreeSet<String>,
}

#[cfg(test)]
pub(super) fn parse_unified_diff(
    diff_text: &str,
    scan_relative: &str,
) -> BTreeMap<String, ChangedFile> {
    parse_unified_diff_with_symlinks(diff_text, scan_relative).files
}

pub(super) fn parse_unified_diff_with_symlinks(
    diff_text: &str,
    scan_relative: &str,
) -> ParsedUnifiedDiff {
    let mut files = BTreeMap::new();
    let mut symlink_paths = BTreeSet::new();
    let mut deleted_symlinks = BTreeSet::new();
    let mut state = DiffParseState {
        scan_relative: scan_relative.to_string(),
        ..Default::default()
    };

    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            state.start_file(rest, &mut files, &mut symlink_paths, &mut deleted_symlinks);
        } else {
            state.consume_file_line(line);
        }
    }
    state.flush_current(&mut files, &mut symlink_paths, &mut deleted_symlinks);
    ParsedUnifiedDiff {
        files,
        symlink_paths,
    }
}

#[derive(Default)]
struct DiffParseState {
    current_file: Option<ChangedFile>,
    pending_old_path: Option<String>,
    pending_rename_from: Option<String>,
    pending_rename_from_outside: Option<String>,
    renamed_out_of_scan: bool,
    new_mode_symlink: bool,
    deleted_mode_symlink: bool,
    is_submodule: bool,
    next_old_line: usize,
    next_new_line: usize,
    current_hunk_new_start: usize,
    current_hunk_index: usize,
    old_remaining: usize,
    new_remaining: usize,
    scan_relative: String,
}

impl DiffParseState {
    fn flush_current(
        &mut self,
        files: &mut BTreeMap<String, ChangedFile>,
        symlink_paths: &mut BTreeSet<String>,
        deleted_symlinks: &mut BTreeSet<String>,
    ) {
        let Some(entry) = self.current_file.take() else {
            return;
        };
        if self.is_submodule {
            return;
        }
        if self.new_mode_symlink {
            symlink_paths.insert(entry.path);
            return;
        }
        if self.deleted_mode_symlink && entry.is_deleted {
            deleted_symlinks.insert(entry.path);
            return;
        }
        if deleted_symlinks.remove(&entry.path) {
            symlink_paths.remove(&entry.path);
            files.insert(entry.path.clone(), entry);
            return;
        }
        if let Some(existing) = files.get_mut(&entry.path) {
            let hunk_offset = existing.ranges.len();
            existing.is_deleted = entry.is_deleted;
            existing.is_new = false;
            existing.net_lines += entry.net_lines;
            existing.has_hunk_data |= entry.has_hunk_data;
            existing.added_lines.extend(entry.added_lines);
            existing.ranges.extend(entry.ranges);
            existing
                .removed_lines
                .extend(entry.removed_lines.into_iter().map(|mut r| {
                    r.hunk_index += hunk_offset;
                    r
                }));
        } else {
            files.insert(entry.path.clone(), entry);
        }
    }

    fn start_file(
        &mut self,
        rest: &str,
        files: &mut BTreeMap<String, ChangedFile>,
        symlink_paths: &mut BTreeSet<String>,
        deleted_symlinks: &mut BTreeSet<String>,
    ) {
        self.flush_current(files, symlink_paths, deleted_symlinks);
        let scan_relative = std::mem::take(&mut self.scan_relative);
        *self = Self {
            current_file: parse_diff_git_b_path(rest)
                .and_then(|p| strip_scan_prefix(&p, &scan_relative))
                .map(|rel| ChangedFile::empty(rel, false)),
            current_hunk_new_start: 1,
            scan_relative,
            ..Default::default()
        };
    }

    fn set_current_path(&mut self, unquoted_path: &str, is_new: bool) {
        let Some(new_rel) = strip_scan_prefix(unquoted_path, &self.scan_relative) else {
            self.current_file = None;
            return;
        };
        if let Some(entry) = self.current_file.as_mut() {
            entry.path = new_rel;
            entry.is_new |= is_new;
        } else {
            self.current_file = Some(ChangedFile::empty(new_rel, is_new));
        }
    }

    fn consume_file_line(&mut self, line: &str) {
        if self.old_remaining > 0 || self.new_remaining > 0 {
            let mut entry = self.current_file.take();
            let consumed = self.consume_hunk_diff_line(line, entry.as_mut());
            self.current_file = entry;
            if consumed {
                return;
            }
            self.old_remaining = 0;
            self.new_remaining = 0;
        }
        if let Some(path) = line.strip_prefix("rename from ") {
            let unquoted = unquote_git_path(path);
            if let Some(in_scan) = strip_scan_prefix(&unquoted, &self.scan_relative) {
                self.pending_rename_from = Some(in_scan);
                self.pending_rename_from_outside = None;
            } else {
                self.pending_rename_from = None;
                self.pending_rename_from_outside = Some(normalize_rel_path(&unquoted));
            }
        } else if let Some(path) = line.strip_prefix("rename to ") {
            let unquoted = unquote_git_path(path);
            if strip_scan_prefix(&unquoted, &self.scan_relative).is_some() {
                self.set_current_path(&unquoted, false);
                if let Some(entry) = self.current_file.as_mut() {
                    entry.renamed_from = self.pending_rename_from.take();
                    entry.renamed_from_outside_scan = self.pending_rename_from_outside.take();
                } else {
                    self.pending_rename_from = None;
                    self.pending_rename_from_outside = None;
                }
            } else {
                self.pending_rename_from_outside = None;
                self.current_file = self.pending_rename_from.take().map(|old| {
                    self.renamed_out_of_scan = true;
                    let mut entry = ChangedFile::empty(old, false);
                    entry.is_deleted = true;
                    entry
                });
            }
        } else if let Some(path) = line.strip_prefix("copy to ") {
            self.set_current_path(&unquote_git_path(path), true);
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if !self.renamed_out_of_scan
                && let Some(stripped) = unquote_git_path(rest).strip_prefix("a/")
            {
                self.pending_old_path = Some(stripped.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            if !self.renamed_out_of_scan {
                let path = unquote_git_path(rest);
                if let Some(stripped) = path.strip_prefix("b/") {
                    self.set_current_path(stripped, false);
                } else if path == "/dev/null"
                    && let Some(old_path) = self.pending_old_path.clone()
                {
                    self.set_current_path(&old_path, false);
                    if let Some(entry) = self.current_file.as_mut() {
                        entry.is_deleted = true;
                    }
                }
            }
        } else if let Some(mode) = line.strip_prefix("new file mode ") {
            let trimmed = mode.trim();
            self.new_mode_symlink = trimmed == "120000";
            self.is_submodule |= trimmed == "160000";
            if let Some(entry) = self.current_file.as_mut() {
                entry.is_new = true;
            }
        } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
            let trimmed = mode.trim();
            self.deleted_mode_symlink = trimmed == "120000";
            self.is_submodule |= trimmed == "160000";
            if let Some(entry) = self.current_file.as_mut() {
                entry.is_deleted = true;
            }
        } else if let Some(mode) = line
            .strip_prefix("old mode ")
            .or_else(|| line.strip_prefix("new mode "))
        {
            self.is_submodule |= mode.trim() == "160000";
        } else if line.starts_with("index ") {
            let trimmed = line.trim_end();
            self.new_mode_symlink |= trimmed.ends_with(" 120000");
            self.is_submodule |= trimmed.ends_with(" 160000");
        } else if let Some(hunk) = parse_hunk_header(line) {
            if let Some(mut entry) = self.current_file.take() {
                self.apply_hunk(hunk, &mut entry);
                self.current_file = Some(entry);
            } else {
                self.old_remaining = hunk.old_count;
                self.new_remaining = hunk.new_count;
            }
        }
    }

    fn consume_hunk_diff_line(&mut self, line: &str, entry: Option<&mut ChangedFile>) -> bool {
        if line.starts_with('\\') {
            return true;
        }
        if self.new_remaining > 0
            && (entry.is_none() || self.next_new_line > 0)
            && let Some(added) = line.strip_prefix('+')
        {
            if let Some(entry) = entry {
                if !self.renamed_out_of_scan {
                    entry
                        .added_lines
                        .push((self.next_new_line, added.to_string()));
                }
                self.next_new_line += 1;
            }
            self.new_remaining -= 1;
            return true;
        }
        if self.old_remaining > 0
            && let Some(removed) = line.strip_prefix('-')
        {
            if let Some(entry) = entry {
                entry.removed_lines.push(RemovedLine {
                    old_line: self.next_old_line,
                    new_anchor: self.current_hunk_new_start,
                    hunk_index: self.current_hunk_index,
                    text: removed.to_string(),
                });
                self.next_old_line += 1;
            }
            self.old_remaining -= 1;
            return true;
        }
        if line.starts_with(' ') && self.old_remaining > 0 && self.new_remaining > 0 {
            if entry.is_some() {
                self.next_old_line += 1;
                self.next_new_line += 1;
            }
            self.old_remaining -= 1;
            self.new_remaining -= 1;
            return true;
        }
        false
    }

    fn apply_hunk(&mut self, hunk: HunkCounts, entry: &mut ChangedFile) {
        entry.has_hunk_data = true;
        entry.net_lines += if self.renamed_out_of_scan {
            -(hunk.old_count as isize)
        } else {
            hunk.new_count as isize - hunk.old_count as isize
        };
        let start = hunk.new_start.max(1);
        self.next_old_line = hunk.old_start.max(1);
        self.next_new_line = start;
        self.current_hunk_new_start = start;
        self.current_hunk_index = entry.ranges.len();
        self.old_remaining = hunk.old_count;
        self.new_remaining = hunk.new_count;
        let end = start + hunk.new_count.saturating_sub(1);
        entry.ranges.push(LineRange { start, end });
    }
}

fn unquote_git_path(raw: &str) -> String {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let Some(inner) = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map(str::as_bytes)
    else {
        return raw.to_string();
    };
    let (mut out, mut idx) = (Vec::with_capacity(inner.len()), 0);
    while idx < inner.len() {
        if inner[idx] != b'\\' {
            out.push(inner[idx]);
            idx += 1;
            continue;
        }
        idx += 1;
        if idx >= inner.len() {
            out.push(b'\\');
            break;
        }
        if idx + 2 < inner.len()
            && inner[idx..idx + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            out.push(
                ((inner[idx] - b'0') << 6)
                    | ((inner[idx + 1] - b'0') << 3)
                    | (inner[idx + 2] - b'0'),
            );
            idx += 3;
            continue;
        }
        let escaped = match inner[idx] {
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0C),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(0x0B),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(byte) = escaped {
            out.push(byte);
        } else {
            out.extend_from_slice(&[b'\\', inner[idx]]);
        }
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn find_closing_quote(bytes: &[u8]) -> Option<usize> {
    let mut idx = 1;
    while idx < bytes.len() {
        if bytes[idx] == b'\\' {
            idx += 2;
        } else if bytes[idx] == b'"' {
            return Some(idx);
        } else {
            idx += 1;
        }
    }
    None
}

fn parse_diff_git_b_path(rest: &str) -> Option<String> {
    let rest = rest.strip_suffix('\r').unwrap_or(rest);
    if rest.starts_with('"') {
        let close = find_closing_quote(rest.as_bytes())?;
        let b_raw = rest.get(close + 1..)?.strip_prefix(' ')?;
        return unquote_git_path(b_raw)
            .strip_prefix("b/")
            .map(ToOwned::to_owned);
    }
    if rest.ends_with('"') {
        let quote_start = rest.find(" \"")?;
        return unquote_git_path(&rest[quote_start + 1..])
            .strip_prefix("b/")
            .map(ToOwned::to_owned);
    }
    if let Some(after_a) = rest.strip_prefix("a/")
        && after_a.len() >= 3
        && (after_a.len() - 3).is_multiple_of(2)
    {
        let half = (after_a.len() - 3) / 2;
        if after_a.is_char_boundary(half)
            && after_a.is_char_boundary(half + 3)
            && &after_a[half..half + 3] == " b/"
            && after_a[..half] == after_a[half + 3..]
        {
            return Some(after_a[half + 3..].to_string());
        }
    }
    Some(rest[rest.rfind(" b/")? + 3..].to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HunkCounts {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
}

fn parse_hunk_header(line: &str) -> Option<HunkCounts> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_part, new_part) = rest[..rest.find(" @@")?].split_once(" +")?;
    let (old_start, old_count) = parse_range_spec(old_part)?;
    let (new_start, new_count) = parse_range_spec(new_part)?;
    Some(HunkCounts {
        old_start,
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
    fn parses_hunks_net_lines_new_deleted_and_pure_renames() {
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
diff --git a/tools/old.py b/tools/renamed.py
similarity index 100%
rename from tools/old.py
rename to tools/renamed.py
diff --git a/tools/gone.py b/tools/gone.py
deleted file mode 100644
--- a/tools/gone.py
+++ /dev/null
@@ -1,2 +0,0 @@
-def a():
-    assert x == 1
";
        let files = parse_unified_diff(diff, "tools");
        let app = files.get("app.py").unwrap();
        assert_eq!(app.net_lines, 2);
        assert_eq!(
            app.ranges,
            vec![
                LineRange { start: 10, end: 14 },
                LineRange { start: 33, end: 33 }
            ]
        );
        assert!(app.touches_span(8, 8, 3) && !app.touches_span(25, 25, 2));
        assert!(
            files
                .get("new_mod.py")
                .is_some_and(|f| f.is_new && f.net_lines == 12)
        );
        assert!(
            files
                .get("renamed.py")
                .is_some_and(|f| !f.has_hunk_data && f.renamed_from.as_deref() == Some("old.py"))
        );
        let gone = files.get("gone.py").unwrap();
        assert!(gone.is_deleted && gone.net_lines == -2 && gone.removed_lines.len() == 2);
    }

    #[test]
    fn parses_quoted_b_slash_literal_quotes_and_trailing_space_paths() {
        assert_eq!(
            parse_diff_git_b_path("a/dir b/file.py b/dir b/file.py").as_deref(),
            Some("dir b/file.py")
        );
        assert_eq!(
            parse_diff_git_b_path(r#"a/plain.py "b/caf\303\251.py""#).as_deref(),
            Some("café.py")
        );
        assert_eq!(
            parse_diff_git_b_path(r#""a/old\tname.py" b/my folder/new.py"#).as_deref(),
            Some("my folder/new.py")
        );

        let diff = "\
diff --git a/file.py b/file.py
--- a/file.py
+++ b/file.py
@@ -1 +1 @@
-a = 1
+a = 2
diff --git a/old.py b/dir b/file.py
rename from old.py
rename to dir b/file.py
diff --git \"a/\\\"quoted\\\".rs\" \"b/\\\"quoted\\\".rs\"
--- \"a/\\\"quoted\\\".rs\"
+++ \"b/\\\"quoted\\\".rs\"
@@ -1 +1 @@
-fn a() {}
+fn b() {}
diff --git a/src/trail .py b/src/trail .py
--- a/src/trail .py
+++ b/src/trail .py
@@ -1 +1 @@
-x = 1
+x = 2
diff --git \"a/old\\tname.py\" b/my folder/new.py
new file mode 100644
Binary files /dev/null and b/my folder/new.py differ
";
        let files = parse_unified_diff(diff, "");
        assert_eq!(files.len(), 5, "{files:?}");
        assert!(files.contains_key("file.py") && files.contains_key("dir b/file.py"));
        assert!(files.contains_key("\"quoted\".rs") && files.contains_key("src/trail .py"));
        assert!(files.get("my folder/new.py").is_some_and(|f| f.is_new));
    }

    #[test]
    fn hunk_lines_do_not_hijack_parser_and_handles_cross_scan_renames() {
        let diff = "\
diff --git a/other/doc.txt b/other/doc.txt
--- a/other/doc.txt
+++ b/other/doc.txt
@@ -0,0 +1,2 @@
+++ b/sub/hijacked.rs
+fn spoofed() {}
diff --git a/sub/doc.md b/sub/doc.md
--- a/sub/doc.md
+++ b/sub/doc.md
@@ -1 +1,2 @@
--- heading
+++ b/sub/spoofed.rs
+deleted file mode 100644
diff --git a/sub/tests/b.rs b/other/b.rs
rename from sub/tests/b.rs
rename to other/b.rs
--- a/sub/tests/b.rs
+++ b/other/b.rs
@@ -2,2 +2,1 @@
-    assert_eq!(x, 1);
-    assert_eq!(y, 2);
+    let _ = x;
diff --git a/other/legacy.rs b/sub/src/in.rs
rename from other/legacy.rs
rename to sub/src/in.rs
";
        let files = parse_unified_diff(diff, "sub");
        assert_eq!(files.len(), 3, "{files:?}");
        let doc = files.get("doc.md").unwrap();
        assert!(!doc.is_deleted && doc.added_lines[0].1 == "++ b/sub/spoofed.rs");
        let moved_out = files.get("tests/b.rs").unwrap();
        assert!(
            moved_out.is_deleted && moved_out.net_lines == -2 && moved_out.added_lines.is_empty()
        );
        let moved_in = files.get("src/in.rs").unwrap();
        assert_eq!(
            moved_in.renamed_from_outside_scan.as_deref(),
            Some("other/legacy.rs")
        );
    }

    #[test]
    fn handles_symlink_type_changes_pure_symlinks_and_submodules() {
        let diff = "\
diff --git a/tests/t.py b/tests/t.py
deleted file mode 100644
--- a/tests/t.py
+++ /dev/null
@@ -1,2 +0,0 @@
-def t():
-    assert a == 1
diff --git a/tests/t.py b/tests/t.py
new file mode 120000
--- /dev/null
+++ b/tests/t.py
@@ -0,0 +1 @@
+/dev/null
diff --git a/src/app.py b/src/app.py
deleted file mode 120000
--- a/src/app.py
+++ /dev/null
@@ -1 +0,0 @@
-old.py
diff --git a/src/app.py b/src/app.py
new file mode 100644
--- /dev/null
+++ b/src/app.py
@@ -0,0 +1 @@
+x = 1
diff --git a/src/pure_link.rs b/src/pure_link.rs
new file mode 120000
--- /dev/null
+++ b/src/pure_link.rs
@@ -0,0 +1 @@
+target.rs
diff --git a/vendor/sub b/vendor/sub
index 1111111..2222222 160000
--- a/vendor/sub
+++ b/vendor/sub
@@ -1 +1 @@
-Subproject commit 1111
+Subproject commit 2222
";
        let parsed = parse_unified_diff_with_symlinks(diff, "");
        assert!(
            parsed
                .files
                .get("tests/t.py")
                .is_some_and(|f| f.is_deleted && f.removed_lines.len() == 2)
        );
        assert!(
            parsed.symlink_paths.contains("tests/t.py")
                && parsed.symlink_paths.contains("src/pure_link.rs")
        );
        assert!(
            parsed
                .files
                .get("src/app.py")
                .is_some_and(|f| f.is_new && !f.is_deleted)
        );
        assert!(!parsed.symlink_paths.contains("src/app.py"));
        assert!(
            !parsed.files.contains_key("src/pure_link.rs")
                && !parsed.files.contains_key("vendor/sub")
        );
        assert_eq!(unquote_git_path(r#""caf\303\251.py""#), "café.py");
        assert_eq!(
            unquote_git_path(r#""b/dir\tname/\"quoted\"\\file.rs""#),
            "b/dir\tname/\"quoted\"\\file.rs"
        );
        assert_eq!(unquote_git_path("src/trail .py\r"), "src/trail .py");
    }
}
