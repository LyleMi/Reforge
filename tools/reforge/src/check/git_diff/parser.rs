use std::collections::BTreeMap;

use super::paths::{
    normalize_rel_path, split_quoted_tokens, strip_scan_prefix, unquote_git_path,
};
use super::{ChangedFile, LineRange};

pub(super) fn parse_unified_diff(
    diff_text: &str,
    scan_relative: &str,
) -> BTreeMap<String, ChangedFile> {
    let mut files = BTreeMap::<String, ChangedFile>::new();
    let mut state = DiffParseState {
        current_key: None,
        pending_old_path: None,
        pending_rename_from: None,
        next_new_line: 0,
        current_hunk_new_start: 1,
        old_remaining: 0,
        new_remaining: 0,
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
    pending_old_path: Option<String>,
    pending_rename_from: Option<String>,
    next_new_line: usize,
    current_hunk_new_start: usize,
    old_remaining: usize,
    new_remaining: usize,
    scan_relative: String,
}

impl DiffParseState {
    fn in_hunk(&self) -> bool {
        self.old_remaining > 0 || self.new_remaining > 0
    }

    fn start_file(&mut self, rest: &str, files: &mut BTreeMap<String, ChangedFile>) {
        self.current_key = parse_diff_git_b_path(rest)
            .and_then(|path| strip_scan_prefix(&path, &self.scan_relative));
        self.pending_old_path = None;
        self.pending_rename_from = None;
        self.next_new_line = 0;
        self.current_hunk_new_start = 1;
        self.old_remaining = 0;
        self.new_remaining = 0;
        if let Some(key) = &self.current_key {
            files
                .entry(key.clone())
                .or_insert_with(|| ChangedFile::empty(key.clone(), false));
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
            files
                .entry(new_rel.clone())
                .or_insert_with(|| ChangedFile::empty(new_rel.clone(), is_new));
        }
        self.current_key = Some(new_rel);
    }

    fn consume_file_line(&mut self, line: &str, files: &mut BTreeMap<String, ChangedFile>) {
        if self.in_hunk() {
            if let Some(key) = self.current_key.as_deref()
                && let Some(entry) = files.get_mut(key)
                && self.consume_hunk_diff_line(line, entry)
            {
                return;
            }
            self.old_remaining = 0;
            self.new_remaining = 0;
        }
        if let Some(path) = line.strip_prefix("rename from ") {
            let unquoted = unquote_git_path(path);
            self.pending_rename_from = Some(
                strip_scan_prefix(&unquoted, &self.scan_relative)
                    .unwrap_or_else(|| normalize_rel_path(&unquoted)),
            );
            return;
        }
        if let Some(path) = line.strip_prefix("rename to ") {
            self.set_current_path(path, false, files);
            if let Some(old_path) = self.pending_rename_from.take()
                && let Some(key) = self.current_key.as_deref()
                && let Some(entry) = files.get_mut(key)
            {
                entry.renamed_from = Some(old_path);
            }
            return;
        }
        if let Some(path) = line.strip_prefix("copy to ") {
            self.set_current_path(path, true, files);
            return;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            let path = unquote_git_path(rest);
            if let Some(stripped) = path.strip_prefix("a/") {
                self.pending_old_path = Some(stripped.to_string());
            }
            return;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let path = unquote_git_path(rest);
            if let Some(stripped) = path.strip_prefix("b/") {
                self.set_current_path(stripped, false, files);
            } else if path == "/dev/null"
                && let Some(old_path) = self.pending_old_path.clone()
            {
                self.set_current_path(&old_path, false, files);
                if let Some(key) = self.current_key.as_deref()
                    && let Some(entry) = files.get_mut(key)
                {
                    entry.is_deleted = true;
                }
            }
            return;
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
        if line.starts_with("deleted file mode ") {
            entry.is_deleted = true;
            return;
        }
        if let Some(hunk) = parse_hunk_header(line) {
            self.apply_hunk(hunk, entry);
        }
    }

    fn consume_hunk_diff_line(&mut self, line: &str, entry: &mut ChangedFile) -> bool {
        if line.starts_with('\\') {
            return true;
        }
        if self.new_remaining > 0
            && self.next_new_line > 0
            && let Some(added) = line.strip_prefix('+')
        {
            entry
                .added_lines
                .push((self.next_new_line, added.to_string()));
            self.next_new_line += 1;
            self.new_remaining -= 1;
            return true;
        }
        if self.old_remaining > 0
            && let Some(removed) = line.strip_prefix('-')
        {
            entry
                .removed_lines
                .push((self.current_hunk_new_start, removed.to_string()));
            self.old_remaining -= 1;
            return true;
        }
        if line.starts_with(' ') && self.old_remaining > 0 && self.new_remaining > 0 {
            self.next_new_line += 1;
            self.old_remaining -= 1;
            self.new_remaining -= 1;
            return true;
        }
        false
    }

    fn apply_hunk(&mut self, hunk: HunkCounts, entry: &mut ChangedFile) {
        entry.has_hunk_data = true;
        entry.net_lines += hunk.new_count as isize - hunk.old_count as isize;
        let start = hunk.new_start.max(1);
        self.next_new_line = start;
        self.current_hunk_new_start = start;
        self.old_remaining = hunk.old_count;
        self.new_remaining = hunk.new_count;
        let end = if hunk.new_count == 0 {
            start
        } else {
            start + hunk.new_count - 1
        };
        entry.ranges.push(LineRange { start, end });
    }
}

fn parse_diff_git_b_path(rest: &str) -> Option<String> {
    if rest.starts_with('"') || rest.ends_with('"') {
        let tokens = split_quoted_tokens(rest);
        if tokens.len() >= 2 {
            let token = unquote_git_path(&tokens[tokens.len() - 1]);
            if let Some(path) = token.strip_prefix("b/") {
                return Some(path.to_string());
            }
        }
        if rest.starts_with('"') {
            return None;
        }
    }

    // In the common non-rename case (`a/<p> b/<p>`), split symmetrically so
    // paths containing `" b/"` (e.g. `dir b/file.py`) are parsed unambiguously.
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
            return Some(unquote_git_path(&after_a[half + 3..]));
        }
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
        assert!(!app.is_deleted);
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
        assert!(!new_mod.is_deleted);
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
        assert!(!renamed.is_deleted);
        assert!(!renamed.has_hunk_data);
        assert!(renamed.touches_span(10, 20, 0));
    }

    #[test]
    fn tracks_deleted_files_and_removed_lines() {
        let diff = "\
diff --git a/tests/test_foo.py b/tests/test_foo.py
deleted file mode 100644
index 1111111..0000000
--- a/tests/test_foo.py
+++ /dev/null
@@ -1,3 +0,0 @@
-def test_foo():
-    assert a == 1
-    assert b == 2
";
        let files = parse_unified_diff(diff, "");
        let deleted = files
            .get("tests/test_foo.py")
            .expect("deleted test file must be tracked");
        assert!(deleted.is_deleted);
        assert!(deleted.has_hunk_data);
        assert_eq!(deleted.net_lines, -3);
        assert_eq!(deleted.removed_lines.len(), 3);
    }

    #[test]
    fn parses_paths_containing_b_slash_and_c_quoted_paths() {
        assert_eq!(
            parse_diff_git_b_path("a/dir b/file.py b/dir b/file.py").as_deref(),
            Some("dir b/file.py")
        );
        assert_eq!(
            parse_diff_git_b_path(r#"a/plain.py "b/caf\303\251.py""#).as_deref(),
            Some("café.py")
        );
        assert_eq!(
            parse_diff_git_b_path(r#""a/old\tname.py" "b/new\tname.py""#).as_deref(),
            Some("new\tname.py")
        );
    }

    #[test]
    fn hunk_lines_resembling_headers_do_not_hijack_parser_and_renames_preserve_old_path() {
        let diff = "\
diff --git a/src/doc.md b/src/doc.md
index 1111111..2222222 100644
--- a/src/doc.md
+++ b/src/doc.md
@@ -1,2 +1,3 @@
--- heading
-old
+++ b/spoofed.rs
+rename to spoofed2.rs
+deleted file mode 100644
diff --git a/tests/test_auth.py b/notes/auth.py
similarity index 100%
rename from tests/test_auth.py
rename to notes/auth.py
";
        let files = parse_unified_diff(diff, "");
        assert_eq!(files.len(), 2, "{files:?}");
        let doc = files.get("src/doc.md").expect("doc.md must not be hijacked");
        assert!(!doc.is_deleted);
        assert_eq!(doc.removed_lines.len(), 2);
        assert_eq!(doc.removed_lines[0].1, "-- heading");
        assert_eq!(doc.added_lines.len(), 3);
        assert_eq!(doc.added_lines[0].1, "++ b/spoofed.rs");
        assert_eq!(doc.added_lines[1].1, "rename to spoofed2.rs");
        assert_eq!(doc.added_lines[2].1, "deleted file mode 100644");

        let renamed = files.get("notes/auth.py").expect("renamed file tracked");
        assert_eq!(renamed.renamed_from.as_deref(), Some("tests/test_auth.py"));
    }
}
