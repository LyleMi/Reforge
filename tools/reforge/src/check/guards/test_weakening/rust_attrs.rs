use std::collections::{BTreeMap, BTreeSet};

use reforge_engine::api::syntax::{
    AssertionHit, ParsedSource, RustTestItemKind, RustTestSpan, RustTestSummary,
};

use super::super::super::git_diff::{ChangedFile, RemovedLine, split_source_lines};
use super::super::super::output::CheckFinding;
use super::super::super::rules::TEST_WEAKENING_RULE;
use super::super::guard_finding;

struct RustTestSnapshot<'a> {
    parsed: &'a ParsedSource,
    summary: &'a RustTestSummary,
    items: &'a [RustTestSpan],
}

impl<'a> RustTestSnapshot<'a> {
    fn from_parsed(parsed: &'a ParsedSource) -> Self {
        let summary = parsed.rust_test_summary();
        Self {
            parsed,
            summary,
            items: &summary.items,
        }
    }

    fn with_items(&self, items: &'a [RustTestSpan]) -> Self {
        Self {
            parsed: self.parsed,
            summary: self.summary,
            items,
        }
    }

    fn helper_assertions(&self) -> &[AssertionHit] {
        if self
            .items
            .iter()
            .any(|i| i.kind == RustTestItemKind::CfgTestHelper)
        {
            self.parsed.collect_assertions()
        } else {
            &[]
        }
    }
}

struct SurvivingLineMapper<'a> {
    file: &'a ChangedFile,
    skip_lines: &'a BTreeSet<usize>,
    old_lines: Vec<&'a str>,
    removed_old_lines: BTreeSet<usize>,
    added_new_lines: BTreeSet<usize>,
    removed_by_hunk: BTreeMap<usize, Vec<&'a RemovedLine>>,
}

impl<'a> SurvivingLineMapper<'a> {
    fn new(old_stripped: &'a str, file: &'a ChangedFile, skip_lines: &'a BTreeSet<usize>) -> Self {
        let mut removed_by_hunk: BTreeMap<usize, Vec<&'a RemovedLine>> = BTreeMap::new();
        for rem in &file.removed_lines {
            removed_by_hunk.entry(rem.hunk_index).or_default().push(rem);
        }
        Self {
            file,
            skip_lines,
            old_lines: split_source_lines(old_stripped),
            removed_old_lines: file.removed_lines.iter().map(|r| r.old_line).collect(),
            added_new_lines: file.added_lines.iter().map(|(l, _)| *l).collect(),
            removed_by_hunk,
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

pub(super) fn test_module_count(items: &[RustTestSpan]) -> usize {
    items
        .iter()
        .filter(|i| i.kind == RustTestItemKind::TestModule)
        .count()
}

pub(super) fn check_rust_test_attribute_weakening(
    file: &ChangedFile,
    old_parsed: &ParsedSource,
    new_parsed: &ParsedSource,
    skip_lines: &BTreeSet<usize>,
    had_prior_findings: bool,
    flag_outer_deletions: bool,
    out: &mut Vec<CheckFinding>,
) {
    let local_before = out.len();
    let old = RustTestSnapshot::from_parsed(old_parsed);
    let new = RustTestSnapshot::from_parsed(new_parsed);
    let mapper = SurvivingLineMapper::new(old.parsed.strip_comments(), file, skip_lines);
    let old_outer: Vec<RustTestSpan> = old
        .items
        .iter()
        .copied()
        .filter(|i| i.kind != RustTestItemKind::TestFunction)
        .collect();
    let flagged_outer = mapper.check_removed_attributes(
        &old.with_items(&old_outer),
        &new,
        &[],
        flag_outer_deletions,
        out,
    );
    mapper.check_removed_attributes(
        &old.with_items(&old.summary.functions),
        &new.with_items(&new.summary.functions),
        &flagged_outer,
        !had_prior_findings
            && out.len() == local_before
            && test_module_count(new.items) <= test_module_count(old.items),
        out,
    );
    if !had_prior_findings && out.len() == local_before {
        for &fn_span in &old.summary.functions {
            let surviving = mapper.surviving_lines(fn_span);
            if !surviving.is_empty()
                && !surviving
                    .iter()
                    .any(|&l| in_test_items(l, &new.summary.functions))
            {
                push_attr_removed(&file.path, surviving[0], out);
                return;
            }
        }
    }
}

impl SurvivingLineMapper<'_> {
    fn check_removed_attributes(
        &self,
        old: &RustTestSnapshot<'_>,
        new: &RustTestSnapshot<'_>,
        skip_outer_spans: &[(usize, usize)],
        flag_complete_deletions: bool,
        out: &mut Vec<CheckFinding>,
    ) -> Vec<(usize, usize)> {
        let mut flagged = Vec::new();
        if old.items.is_empty() || self.file.removed_lines.is_empty() {
            return flagged;
        }
        let old_asserts = old.helper_assertions();
        let new_asserts = new.helper_assertions();
        let old_genuine = count_genuine_test_items(old.items, old_asserts);
        if old_genuine == 0 {
            return flagged;
        }
        let new_genuine = count_genuine_test_items(new.items, new_asserts);
        let deletion_counts = CompleteDeletionCounts {
            old_mods: test_module_count(old.items),
            new_mods: test_module_count(new.items),
            new_genuine,
        };
        let mut emitted_all_fns_deleted = false;

        for &item in old.items {
            if !is_genuine_test_item(item, old_asserts)
                || skip_outer_spans
                    .iter()
                    .any(|&(s, e)| item.start_line >= s && item.end_line <= e)
            {
                continue;
            }
            let Some(hunk_idx) =
                find_removed_test_attr_hunk(item, old.summary, &self.removed_by_hunk)
            else {
                continue;
            };
            if self
                .file
                .ranges
                .get(hunk_idx)
                .is_some_and(|r| self.skip_lines.range(r.start..=r.end).next().is_some())
            {
                continue;
            }

            let surviving = self.surviving_lines(item);
            if !surviving.is_empty() {
                if !surviving_item_still_tested(item, &surviving, new.items) {
                    flagged.push((item.start_line, item.end_line));
                    push_attr_removed(&self.file.path, surviving[0], out);
                }
                continue;
            }

            if new_genuine < old_genuine
                && let Some(start) = self.replaced_hunk_lost_test_attr(hunk_idx, new)
            {
                flagged.push((item.start_line, item.end_line));
                push_attr_removed(&self.file.path, start, out);
                continue;
            }

            if flag_complete_deletions
                && let Some(is_all_fns) = deletion_counts.classify(
                    item,
                    old.summary,
                    new.summary,
                    emitted_all_fns_deleted,
                )
            {
                emitted_all_fns_deleted |= is_all_fns;
                let line = self.file.ranges.get(hunk_idx).map_or(1, |r| r.start).max(1);
                flagged.push((item.start_line, item.end_line));
                out.push(guard_finding(
                    TEST_WEAKENING_RULE,
                    "test_module_deleted",
                    &self.file.path,
                    line,
                    format!("Diff deletes inline Rust tests in {}:{line}", self.file.path),
                    "Do not delete inline Rust test modules or remove all inline tests to bypass failing tests; fix the implementation or update assertions honestly.",
                ));
            }
        }
        flagged
    }

    fn replaced_hunk_lost_test_attr(
        &self,
        hunk_idx: usize,
        new: &RustTestSnapshot<'_>,
    ) -> Option<usize> {
        let range = self.file.ranges.get(hunk_idx)?;
        let hunk_added: Vec<usize> = self
            .file
            .added_lines
            .iter()
            .map(|(l, _)| *l)
            .filter(|&l| range.contains(l))
            .collect();
        (!hunk_added.is_empty()
            && hunk_added.iter().all(|&l| !in_test_items(l, new.items))
            && hunk_added
                .iter()
                .any(|&l| new.parsed.symbol_line_span(l).is_some()))
        .then_some(range.start)
    }
}

fn is_genuine_test_item(item: RustTestSpan, asserts: &[AssertionHit]) -> bool {
    item.kind != RustTestItemKind::CfgTestHelper
        || asserts.iter().any(|h| item.contains_line(h.line))
}

fn count_genuine_test_items(items: &[RustTestSpan], asserts: &[AssertionHit]) -> usize {
    items
        .iter()
        .filter(|&&item| is_genuine_test_item(item, asserts))
        .count()
}

fn surviving_item_still_tested(
    item: RustTestSpan,
    surviving: &[usize],
    new_items: &[RustTestSpan],
) -> bool {
    match item.kind {
        RustTestItemKind::TestModule => {
            surviving.iter().any(|&l| {
                new_items
                    .iter()
                    .any(|ni| ni.kind == RustTestItemKind::TestModule && ni.contains_line(l))
            }) || surviving.iter().all(|&l| in_test_items(l, new_items))
        }
        _ => surviving.iter().any(|&l| in_test_items(l, new_items)),
    }
}

struct CompleteDeletionCounts {
    old_mods: usize,
    new_mods: usize,
    new_genuine: usize,
}

impl CompleteDeletionCounts {
    fn classify(
        &self,
        item: RustTestSpan,
        old_summary: &RustTestSummary,
        new_summary: &RustTestSummary,
        emitted_all_fns_deleted: bool,
    ) -> Option<bool> {
        let mod_had_fns = item.kind == RustTestItemKind::TestModule
            && old_summary.functions.iter().any(|&f| item.contains_span(f));
        let deleted_mod = item.kind == RustTestItemKind::TestModule
            && self.new_mods < self.old_mods
            && (!mod_had_fns || new_summary.functions.len() < old_summary.functions.len());
        let deleted_all_fns = item.kind == RustTestItemKind::TestFunction
            && self.new_genuine == 0
            && !emitted_all_fns_deleted;
        (deleted_mod || deleted_all_fns).then_some(deleted_all_fns)
    }
}

fn find_removed_test_attr_hunk(
    item: RustTestSpan,
    old_summary: &RustTestSummary,
    by_hunk: &BTreeMap<usize, Vec<&RemovedLine>>,
) -> Option<usize> {
    for (&hunk_idx, lines) in by_hunk {
        if lines
            .iter()
            .any(|r| item.contains_line(r.old_line) && old_summary.is_test_attr_line(r.old_line))
        {
            return Some(hunk_idx);
        }
    }
    None
}

fn in_test_items(line: usize, items: &[RustTestSpan]) -> bool {
    items.iter().any(|i| i.contains_line(line))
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
