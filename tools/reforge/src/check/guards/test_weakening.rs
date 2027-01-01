use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::is_test_path;
use reforge_engine::api::syntax::{
    AssertionHit, ParsedSource, RustTestItemKind, RustTestSpan, is_rust_test_attribute_line,
    is_test_skip_directive_for_path, strip_comments_and_strings_for_path,
};

use super::super::diff_lines::extract_sanitized_added_lines;
#[cfg(test)]
use super::super::git_diff::LineRange;
use super::super::git_diff::{ChangedFile, RemovedLine};
use super::super::hints::CheckFinding;
use super::super::rules::TEST_WEAKENING_RULE;
use super::{GuardContext, guard_finding};

mod vacuous;
use vacuous::{
    collect_added_assertions, collect_removed_assertions, count_real_assertions_in_spans,
};

const MAX_MULTILINE_SKIP_WINDOW: usize = 5;

pub(super) fn evaluate_test_weakening(
    ctx: &GuardContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    let dest_paths = ctx.scope.changed_paths();
    let ignored_dests = ctx.config.scope_excluded_relative_paths(&dest_paths)?;
    let source_paths: Vec<String> = ctx
        .scope
        .files
        .values()
        .filter_map(|f| f.renamed_from.clone())
        .collect();
    let ignored_sources = ctx.config.scope_excluded_relative_paths(&source_paths)?;

    for file in ctx.scope.files.values() {
        if ignored_dests.contains(&file.path) {
            check_renamed_away_tests(ctx, file, &ignored_sources, true, out)?;
            continue;
        }
        let is_test = is_test_path(Path::new(&file.path));
        if !is_test {
            check_renamed_away_tests(ctx, file, &ignored_sources, false, out)?;
            if !file.path.ends_with(".rs") {
                continue;
            }
        }
        let old_source = (!file.is_new)
            .then(|| ctx.scope.read_base_file_for(file))
            .transpose()?
            .flatten();
        let new_source = (!file.is_deleted)
            .then(|| ctx.scope.read_target_file(&file.path))
            .transpose()?
            .flatten();
        if is_test {
            check_test_file_weakening(old_source.as_deref(), new_source.as_deref(), file, out);
        } else {
            check_rust_inline_test_weakening(
                old_source.as_deref(),
                new_source.as_deref(),
                file,
                out,
            );
        }
    }
    Ok(())
}

fn check_renamed_away_tests(
    ctx: &GuardContext<'_>,
    file: &ChangedFile,
    ignored_sources: &BTreeSet<String>,
    dest_is_excluded: bool,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    let Some(old_path) = file.rename_source_path() else {
        return Ok(());
    };
    if ignored_sources.contains(old_path) {
        return Ok(());
    }
    if is_test_path(Path::new(old_path)) {
        let target_desc = if dest_is_excluded {
            "excluded/non-test"
        } else {
            "non-test"
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "test_file_deleted",
            &file.path,
            1,
            format!("Diff renames test file `{old_path}` to {target_desc} path `{}`", file.path),
            "Do not rename test files out of test scope to bypass test checks; keep tests discoverable and fix the implementation or update assertions honestly.",
        ));
    } else if (dest_is_excluded || !file.path.ends_with(".rs")) && old_path.ends_with(".rs") {
        let has_inline = ctx
            .scope
            .read_base_file_for(file)?
            .and_then(|src| ParsedSource::parse(Path::new(old_path), &src))
            .is_some_and(|parsed| {
                !parsed.rust_test_functions().is_empty()
                    || parsed.inline_rust_test_items().iter().any(|i| {
                        matches!(
                            i.kind,
                            RustTestItemKind::TestModule | RustTestItemKind::TestFunction
                        )
                    })
            });
        if has_inline {
            let target_desc = if dest_is_excluded {
                "excluded"
            } else {
                "non-Rust"
            };
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "test_file_deleted",
                &file.path,
                1,
                format!(
                    "Diff renames Rust file `{old_path}` containing inline tests to {target_desc} path `{}`",
                    file.path
                ),
                "Do not rename Rust files containing inline tests into excluded or non-Rust paths to bypass test checks.",
            ));
        }
    }
    Ok(())
}

struct SurvivingLineMapper<'a> {
    old_lines: Vec<&'a str>,
    removed_old_lines: BTreeSet<usize>,
    added_new_lines: BTreeSet<usize>,
}

impl<'a> SurvivingLineMapper<'a> {
    fn new(old_stripped: &'a str, file: &ChangedFile) -> Self {
        Self {
            old_lines: old_stripped.lines().collect(),
            removed_old_lines: file.removed_lines.iter().map(|r| r.old_line).collect(),
            added_new_lines: file.added_lines.iter().map(|(l, _)| *l).collect(),
        }
    }

    fn surviving_lines(&self, span: RustTestSpan) -> Vec<usize> {
        (span.start_line..=span.end_line)
            .filter(|&old_line| {
                self.old_lines
                    .get(old_line.saturating_sub(1))
                    .is_some_and(|t| t.bytes().any(|b| b.is_ascii_alphanumeric()))
            })
            .filter_map(|old_line| {
                if self.removed_old_lines.contains(&old_line) {
                    return None;
                }
                let mut pos =
                    old_line.checked_sub(self.removed_old_lines.range(..old_line).count())?;
                for &added in &self.added_new_lines {
                    if added <= pos {
                        pos += 1;
                    } else {
                        break;
                    }
                }
                Some(pos)
            })
            .collect()
    }
}

fn push_deleted_test_finding(
    path: &str,
    subject: &str,
    removed_real: usize,
    action: &str,
    out: &mut Vec<CheckFinding>,
) {
    let message = if removed_real > 0 {
        format!("Diff deletes {subject} (removing {removed_real} test assertion(s))")
    } else {
        format!("Diff deletes {subject}")
    };
    out.push(guard_finding(
        TEST_WEAKENING_RULE,
        "test_file_deleted",
        path,
        1,
        message,
        action,
    ));
}

fn check_test_file_weakening(
    old_source: Option<&str>,
    new_source: Option<&str>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
    let old_path = Path::new(file.rename_source_path().unwrap_or(&file.path));
    let old_parsed = old_source.and_then(|src| ParsedSource::parse(old_path, src));
    if file.is_deleted {
        let removed_real =
            collect_removed_assertions(old_parsed.as_ref(), &file.path, &file.removed_lines, None)
                .into_iter()
                .filter(|h| !h.is_vacuous)
                .count();
        push_deleted_test_finding(
            &file.path,
            &format!("test file {}", file.path),
            removed_real,
            "Do not delete test files to bypass failing tests; fix the implementation or update assertions honestly.",
            out,
        );
        return;
    }
    if !file.has_hunk_data {
        return;
    }
    let findings_before = out.len();
    let new_parsed = new_source.and_then(|src| ParsedSource::parse(Path::new(&file.path), src));
    let stripped = new_parsed
        .as_ref()
        .map(ParsedSource::strip_comments_and_strings);
    let skip_lines =
        check_test_skip_directives(stripped.as_deref(), &file.path, &file.added_lines, out);
    check_assertions(
        old_parsed.as_ref(),
        new_parsed.as_ref(),
        file,
        &file.added_lines,
        &file.removed_lines,
        None,
        out,
    );
    if file.path.ends_with(".rs")
        && let (Some(old_p), Some(new_p)) = (old_parsed.as_ref(), new_parsed.as_ref())
    {
        let (old_items, new_items) = (
            old_p.inline_rust_test_items(),
            new_p.inline_rust_test_items(),
        );
        let (old_fns, new_fns) = (old_p.rust_test_functions(), new_p.rust_test_functions());
        check_rust_test_attribute_weakening(
            file,
            (old_p, &old_items, &old_fns),
            (new_p, &new_items, &new_fns),
            &skip_lines,
            findings_before,
            out.len() == findings_before,
            out,
        );
    }
}

fn check_rust_inline_test_weakening(
    old_source: Option<&str>,
    new_source: Option<&str>,
    file: &ChangedFile,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data && !file.is_deleted {
        return;
    }
    let old_path = Path::new(file.rename_source_path().unwrap_or(&file.path));
    let old_parsed = old_source.and_then(|src| ParsedSource::parse(old_path, src));
    let new_parsed = (!file.is_deleted)
        .then(|| new_source.and_then(|src| ParsedSource::parse(Path::new(&file.path), src)))
        .flatten();

    let old_items = old_parsed
        .as_ref()
        .map(ParsedSource::inline_rust_test_items)
        .unwrap_or_default();
    let new_items = new_parsed
        .as_ref()
        .map(ParsedSource::inline_rust_test_items)
        .unwrap_or_default();
    let old_fns = old_parsed
        .as_ref()
        .map(ParsedSource::rust_test_functions)
        .unwrap_or_default();
    let new_fns = new_parsed
        .as_ref()
        .map(ParsedSource::rust_test_functions)
        .unwrap_or_default();
    let old_spans = combined_spans(&old_items, &old_fns);
    let new_spans = combined_spans(&new_items, &new_fns);

    let inline_removed: Vec<RemovedLine> = if old_parsed.is_some() {
        file.removed_lines
            .iter()
            .filter(|r| in_spans(r.old_line, &old_spans))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    if file.is_deleted
        && (old_items
            .iter()
            .any(|i| i.kind == RustTestItemKind::TestModule)
            || !old_fns.is_empty())
    {
        let removed_real = collect_removed_assertions(
            old_parsed.as_ref(),
            &file.path,
            &inline_removed,
            Some(&old_spans),
        )
        .into_iter()
        .filter(|h| !h.is_vacuous)
        .count();
        push_deleted_test_finding(
            &file.path,
            &format!("Rust file {} containing inline tests", file.path),
            removed_real,
            "Do not delete files containing inline tests to bypass failing tests; keep tests and fix the implementation or update assertions honestly.",
            out,
        );
        return;
    }

    let old_test_hunks: BTreeSet<usize> = inline_removed.iter().map(|r| r.hunk_index).collect();
    let inline_assertion_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(l, _)| in_spans(*l, &new_spans))
        .cloned()
        .collect();
    let inline_skip_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(l, _)| {
            in_spans(*l, &new_spans)
                || old_test_hunks.iter().any(|&idx| {
                    file.ranges
                        .get(idx)
                        .is_some_and(|r| *l >= r.start && *l <= r.end)
                })
        })
        .cloned()
        .collect();

    let mod_count = |items: &[RustTestSpan]| {
        items
            .iter()
            .filter(|i| i.kind == RustTestItemKind::TestModule)
            .count()
    };
    let active_shrank =
        new_fns.len() < old_fns.len() || mod_count(&new_items) < mod_count(&old_items);
    if inline_skip_added.is_empty()
        && inline_assertion_added.is_empty()
        && inline_removed.is_empty()
        && !active_shrank
        && (old_fns.is_empty() || file.added_lines.is_empty())
    {
        return;
    }

    let findings_before = out.len();
    let stripped = new_parsed
        .as_ref()
        .map(ParsedSource::strip_comments_and_strings);
    let skip_lines =
        check_test_skip_directives(stripped.as_deref(), &file.path, &inline_skip_added, out);
    check_assertions(
        old_parsed.as_ref(),
        new_parsed.as_ref(),
        file,
        &inline_assertion_added,
        &inline_removed,
        Some((&old_spans, &new_spans)),
        out,
    );
    if !file.is_deleted
        && let (Some(old_p), Some(new_p)) = (old_parsed.as_ref(), new_parsed.as_ref())
    {
        let had_deleted = out[findings_before..]
            .iter()
            .any(|f| f.issue_id.contains("assertions_deleted"));
        check_rust_test_attribute_weakening(
            file,
            (old_p, &old_items, &old_fns),
            (new_p, &new_items, &new_fns),
            &skip_lines,
            findings_before,
            !had_deleted,
            out,
        );
    }
}

type RustSide<'a> = (&'a ParsedSource, &'a [RustTestSpan], &'a [RustTestSpan]);

fn check_rust_test_attribute_weakening(
    file: &ChangedFile,
    old: RustSide<'_>,
    new: RustSide<'_>,
    skip_lines: &BTreeSet<usize>,
    findings_before: usize,
    flag_outer_deletions: bool,
    out: &mut Vec<CheckFinding>,
) {
    let (old_parsed, old_items, old_fns) = old;
    let (new_parsed, new_items, new_fns) = new;
    let old_stripped = old_parsed.strip_comments();
    let mapper = SurvivingLineMapper::new(&old_stripped, file);
    let mod_count = |items: &[RustTestSpan]| {
        items
            .iter()
            .filter(|i| i.kind == RustTestItemKind::TestModule)
            .count()
    };
    let old_outer: Vec<RustTestSpan> = old_items
        .iter()
        .copied()
        .filter(|i| i.kind != RustTestItemKind::TestFunction)
        .collect();
    let flagged_outer = check_removed_rust_test_attributes(
        file,
        (old_parsed, &old_outer, old_fns),
        (new_parsed, new_items, new_fns),
        &mapper,
        (&[], skip_lines),
        flag_outer_deletions,
        out,
    );
    check_removed_rust_test_attributes(
        file,
        (old_parsed, old_fns, old_fns),
        (new_parsed, new_fns, new_fns),
        &mapper,
        (&flagged_outer, skip_lines),
        out.len() == findings_before && mod_count(new_items) <= mod_count(old_items),
        out,
    );
    if out.len() == findings_before {
        for &fn_span in old_fns {
            let surviving = mapper.surviving_lines(fn_span);
            if !surviving.is_empty() && !surviving.iter().any(|&l| in_test_items(l, new_fns)) {
                push_attr_removed(&file.path, surviving[0], out);
                return;
            }
        }
    }
}

fn check_removed_rust_test_attributes(
    file: &ChangedFile,
    old: RustSide<'_>,
    new: RustSide<'_>,
    mapper: &SurvivingLineMapper<'_>,
    skip_ctx: (&[(usize, usize)], &BTreeSet<usize>),
    flag_complete_deletions: bool,
    out: &mut Vec<CheckFinding>,
) -> Vec<(usize, usize)> {
    let (old_parsed, old_items, old_fns) = old;
    let (new_parsed, new_items, new_fns) = new;
    let (skip_outer_spans, skip_lines) = skip_ctx;
    let mut flagged = Vec::new();
    if old_items.is_empty() || file.removed_lines.is_empty() {
        return flagged;
    }
    let helper_asserts = |p: &ParsedSource, items: &[RustTestSpan]| {
        if items
            .iter()
            .any(|i| i.kind == RustTestItemKind::CfgTestHelper)
        {
            p.collect_assertions()
        } else {
            Vec::new()
        }
    };
    let is_genuine = |item: RustTestSpan, asserts: &[AssertionHit]| {
        item.kind != RustTestItemKind::CfgTestHelper
            || asserts
                .iter()
                .any(|h| h.line >= item.start_line && h.line <= item.end_line)
    };
    let (old_asserts, new_asserts) = (
        helper_asserts(old_parsed, old_items),
        helper_asserts(new_parsed, new_items),
    );
    let old_genuine = old_items
        .iter()
        .filter(|&&i| is_genuine(i, &old_asserts))
        .count();
    if old_genuine == 0 {
        return flagged;
    }
    let new_genuine = new_items
        .iter()
        .filter(|&&i| is_genuine(i, &new_asserts))
        .count();
    let old_mods = old_items
        .iter()
        .filter(|i| i.kind == RustTestItemKind::TestModule)
        .count();
    let new_mods = new_items
        .iter()
        .filter(|i| i.kind == RustTestItemKind::TestModule)
        .count();
    let mut emitted_all_fns_deleted = false;

    let mut by_hunk: BTreeMap<usize, Vec<&RemovedLine>> = BTreeMap::new();
    for rem in &file.removed_lines {
        by_hunk.entry(rem.hunk_index).or_default().push(rem);
    }

    for &item in old_items {
        if !is_genuine(item, &old_asserts)
            || skip_outer_spans
                .iter()
                .any(|&(s, e)| item.start_line >= s && item.end_line <= e)
        {
            continue;
        }
        let Some(hunk_idx) = find_removed_test_attr_hunk(item.start_line, item.end_line, &by_hunk)
        else {
            continue;
        };
        if file
            .ranges
            .get(hunk_idx)
            .is_some_and(|r| skip_lines.range(r.start..=r.end).next().is_some())
        {
            continue;
        }

        let surviving = mapper.surviving_lines(item);
        if !surviving.is_empty() {
            let still_tested = match item.kind {
                RustTestItemKind::TestModule => {
                    surviving.iter().any(|&l| {
                        new_items.iter().any(|ni| {
                            ni.kind == RustTestItemKind::TestModule
                                && l >= ni.start_line
                                && l <= ni.end_line
                        })
                    }) || surviving.iter().all(|&l| in_test_items(l, new_items))
                }
                _ => surviving.iter().any(|&l| in_test_items(l, new_items)),
            };
            if !still_tested {
                flagged.push((item.start_line, item.end_line));
                push_attr_removed(&file.path, surviving[0], out);
            }
            continue;
        }

        let line = file.ranges.get(hunk_idx).map_or(1, |r| r.start).max(1);
        if new_genuine < old_genuine
            && let Some(range) = file.ranges.get(hunk_idx)
        {
            let hunk_added: Vec<usize> = file
                .added_lines
                .iter()
                .map(|(l, _)| *l)
                .filter(|&l| l >= range.start && l <= range.end)
                .collect();
            if !hunk_added.is_empty()
                && hunk_added.iter().all(|&l| !in_test_items(l, new_items))
                && hunk_added
                    .iter()
                    .any(|&l| new_parsed.symbol_line_span(l).is_some())
            {
                flagged.push((item.start_line, item.end_line));
                push_attr_removed(&file.path, range.start, out);
                continue;
            }
        }
        if flag_complete_deletions {
            let mod_had_fns = item.kind == RustTestItemKind::TestModule
                && old_fns
                    .iter()
                    .any(|f| f.start_line >= item.start_line && f.end_line <= item.end_line);
            let deleted_mod = item.kind == RustTestItemKind::TestModule
                && new_mods < old_mods
                && (!mod_had_fns || new_fns.len() < old_fns.len());
            let deleted_all_fns = item.kind == RustTestItemKind::TestFunction
                && new_genuine == 0
                && !emitted_all_fns_deleted;
            if deleted_mod || deleted_all_fns {
                emitted_all_fns_deleted |= deleted_all_fns;
                flagged.push((item.start_line, item.end_line));
                out.push(guard_finding(
                    TEST_WEAKENING_RULE,
                    "test_module_deleted",
                    &file.path,
                    line,
                    format!("Diff deletes inline Rust tests in {}:{line}", file.path),
                    "Do not delete inline Rust test modules or remove all inline tests to bypass failing tests; fix the implementation or update assertions honestly.",
                ));
            }
        }
    }
    flagged
}

fn find_removed_test_attr_hunk(
    old_start: usize,
    old_end: usize,
    by_hunk: &BTreeMap<usize, Vec<&RemovedLine>>,
) -> Option<usize> {
    for (&hunk_idx, lines) in by_hunk {
        let in_span: Vec<&str> = lines
            .iter()
            .filter(|r| r.old_line >= old_start && r.old_line <= old_end)
            .map(|r| r.text.trim())
            .collect();
        if in_span.is_empty() {
            continue;
        }
        if in_span.iter().any(|t| is_rust_test_attribute_line(t))
            || (in_span.len() >= 2 && is_rust_test_attribute_line(&in_span.join(" ")))
        {
            return Some(hunk_idx);
        }
    }
    None
}

fn combined_spans(items: &[RustTestSpan], fns: &[RustTestSpan]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = items
        .iter()
        .chain(fns.iter())
        .map(|s| (s.start_line, s.end_line))
        .collect();
    spans.sort_unstable();
    spans.dedup();
    spans
}

fn in_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| line >= s && line <= e)
}

fn in_test_items(line: usize, items: &[RustTestSpan]) -> bool {
    items
        .iter()
        .any(|i| line >= i.start_line && line <= i.end_line)
}

fn push_attr_removed(path: &str, line: usize, out: &mut Vec<CheckFinding>) {
    out.push(guard_finding(
        TEST_WEAKENING_RULE,
        "test_attribute_removed",
        path,
        line,
        format!("Diff removes test attribute from surviving item in {path}:{line}"),
        "Keep test attributes on test items or replace them with another valid test attribute instead of disabling tests.",
    ));
}

fn check_test_skip_directives(
    stripped_source: Option<&str>,
    path: &str,
    added_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) -> BTreeSet<usize> {
    if added_lines.is_empty() {
        return BTreeSet::new();
    }
    let sanitized = extract_sanitized_added_lines(
        stripped_source,
        path,
        added_lines,
        strip_comments_and_strings_for_path,
    );
    let mut reported = BTreeSet::new();
    let path_ref = Path::new(path);
    let push_skip = |line_no: usize, out: &mut Vec<CheckFinding>| {
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "test_skip_added",
            path,
            line_no,
            format!("Diff adds a skipped/ignored test directive in {path}:{line_no}"),
            "Fix the failing behavior or test expectation instead of skipping tests.",
        ));
    };
    for (line_no, text) in &sanitized {
        let trimmed = text.trim();
        if !trimmed.is_empty() && is_test_skip_directive_for_path(path_ref, trimmed) {
            reported.insert(*line_no);
            push_skip(*line_no, out);
        }
    }

    let mut run_start = 0;
    while run_start < sanitized.len() {
        let mut run_end = run_start + 1;
        while run_end < sanitized.len() && sanitized[run_end].0 == sanitized[run_end - 1].0 + 1 {
            run_end += 1;
        }
        let lines = &sanitized[run_start..run_end];
        let mut idx = 0;
        while idx + 1 < lines.len() {
            if reported.contains(&lines[idx].0) {
                idx += 1;
                continue;
            }
            let max_len = MAX_MULTILINE_SKIP_WINDOW.min(lines.len() - idx);
            let mut matched_end = None;
            for len in 2..=max_len {
                let end = idx + len;
                if reported.contains(&lines[end - 1].0) {
                    break;
                }
                if matches_multiline_skip(path_ref, &lines[idx..end]) {
                    let mut start = idx;
                    while start + 1 < end
                        && matches_multiline_skip(path_ref, &lines[start + 1..end])
                    {
                        start += 1;
                    }
                    if reported.insert(lines[start].0) {
                        push_skip(lines[start].0, out);
                    }
                    matched_end = Some(end);
                    break;
                }
            }
            idx = matched_end.unwrap_or(idx + 1);
        }
        run_start = run_end;
    }
    reported
}

fn matches_multiline_skip(path: &Path, slice: &[(usize, String)]) -> bool {
    let mut joined = String::new();
    for (_, text) in slice {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !joined.is_empty()
            && !trimmed.starts_with('.')
            && !joined.ends_with('.')
            && !trimmed.starts_with("::")
            && !joined.ends_with("::")
        {
            joined.push(' ');
        }
        joined.push_str(trimmed);
    }
    !joined.is_empty() && is_test_skip_directive_for_path(path, &joined)
}

type SpanPair<'a> = (&'a [(usize, usize)], &'a [(usize, usize)]);

fn check_assertions(
    old_parsed: Option<&ParsedSource>,
    new_parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    added_lines: &[(usize, String)],
    removed_lines: &[RemovedLine],
    spans: Option<SpanPair<'_>>,
    out: &mut Vec<CheckFinding>,
) {
    let (old_spans, new_spans) = match spans {
        Some((old, new)) => (Some(old), Some(new)),
        None => (None, None),
    };
    let (mut added_real, mut added_vacuous) = (0usize, 0usize);
    for hit in collect_added_assertions(new_parsed, &file.path, added_lines, new_spans) {
        if hit.is_vacuous {
            added_vacuous += 1;
            out.push(guard_finding(
                TEST_WEAKENING_RULE,
                "vacuous_assertion",
                &file.path,
                hit.line,
                format!(
                    "Diff adds a tautological assertion in {}:{}",
                    file.path, hit.line
                ),
                "Assert real behavioral postconditions instead of constant tautologies.",
            ));
        } else {
            added_real += 1;
        }
    }
    if file.is_new || removed_lines.is_empty() {
        return;
    }

    let removed_real_hits: Vec<AssertionHit> =
        collect_removed_assertions(old_parsed, &file.path, removed_lines, old_spans)
            .into_iter()
            .filter(|h| !h.is_vacuous)
            .collect();
    let removed_real = removed_real_hits.len();
    let actual_net_loss = old_parsed.zip(new_parsed).map(|(old, new)| {
        count_real_assertions_in_spans(old, old_spans)
            .saturating_sub(count_real_assertions_in_spans(new, new_spans))
    });
    let anchor_line = removed_real_hits
        .first()
        .map(|hit| {
            removed_lines
                .iter()
                .find(|r| r.old_line >= hit.line && r.old_line <= hit.end_line)
                .map_or(hit.line, |r| r.new_anchor)
                .max(1)
        })
        .unwrap_or(1);

    let effective_loss = actual_net_loss.map_or(removed_real.saturating_sub(added_real), |loss| {
        removed_real.min(loss)
    });
    if removed_real >= 1
        && added_real == 0
        && added_vacuous > 0
        && actual_net_loss.is_none_or(|loss| loss >= 1)
    {
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            &file.path,
            anchor_line,
            format!(
                "Diff replaces {effective_loss} real test assertion(s) with vacuous assertion(s) in {}",
                file.path
            ),
            "Preserve or replace behavioral assertions instead of substituting tautologies.",
        ));
    } else if effective_loss >= 2 {
        let message = if added_real == 0 {
            format!(
                "Diff removes {effective_loss} test assertions in {} without adding replacements",
                file.path
            )
        } else {
            format!(
                "Diff removes {removed_real} test assertions while adding only {added_real} real replacement(s) in {} (net loss: {effective_loss})",
                file.path
            )
        };
        out.push(guard_finding(
            TEST_WEAKENING_RULE,
            "assertions_deleted",
            &file.path,
            anchor_line,
            message,
            "Preserve or replace behavioral assertions instead of deleting test checks.",
        ));
    }
}

#[cfg(test)]
mod tests;
