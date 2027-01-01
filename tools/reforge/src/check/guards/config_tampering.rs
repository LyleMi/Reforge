use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use reforge_engine::api::{self, Config, strip_verbatim_prefix};

use crate::CONFIG_NAME;
use crate::fs_util::{
    ancestor_config_candidates, is_test_or_fixture_path, relative_path_between,
    resolve_path_preserving_leaf, strip_base_prefix,
};

use super::super::CheckEvalContext;
use super::super::git_diff::{ConfigRevisions, normalize_rel_path};
use super::super::output::CheckFinding;
use super::super::rules::CONFIG_TAMPERING_RULE;
use super::guard_finding;

pub(super) fn evaluate_config_tampering(
    ctx: &CheckEvalContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    let Some(git_root) = ctx.scope.diff_source.git_root() else {
        return Ok(());
    };
    let git_root = strip_verbatim_prefix(git_root);
    let root_dir = ctx.scope.effective_root(ctx.root);
    let candidates = collect_config_candidates(&root_dir, &git_root, ctx);

    let mut inspected_rels = BTreeSet::new();
    for candidate in candidates {
        let Some(revisions) = ctx.scope.read_config_revisions(&candidate)? else {
            continue;
        };
        if !inspected_rels.insert(revisions.git_rel.clone()) {
            continue;
        }
        evaluate_candidate_revisions(ctx, &root_dir, &candidate, revisions, out);
    }
    Ok(())
}

fn push_unique_path(candidates: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !candidates.contains(&candidate) {
        candidates.push(candidate);
    }
}

fn is_candidate_config_rel(rel: &str) -> bool {
    Path::new(rel)
        .file_name()
        .is_some_and(|name| name == CONFIG_NAME)
        && !is_test_or_fixture_path(rel)
}

fn collect_config_candidates(
    canonical_root: &Path,
    git_root: &Path,
    ctx: &CheckEvalContext<'_>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = ctx.config_path {
        candidates.push(resolve_path_preserving_leaf(path));
    }
    for candidate in ancestor_config_candidates(canonical_root, Some(git_root)) {
        push_unique_path(&mut candidates, candidate);
    }
    for file in ctx.scope.files.values() {
        for rel in std::iter::once(file.path.as_str()).chain(file.renamed_from.as_deref()) {
            if is_candidate_config_rel(rel) && !ctx.is_excluded(rel) {
                push_unique_path(
                    &mut candidates,
                    resolve_path_preserving_leaf(&canonical_root.join(rel)),
                );
            }
        }
        if let Some(old_git_rel) = file.renamed_from_outside_scan.as_deref()
            && is_candidate_config_rel(old_git_rel)
        {
            push_unique_path(
                &mut candidates,
                resolve_path_preserving_leaf(&git_root.join(old_git_rel)),
            );
        }
    }
    candidates
}

fn evaluate_candidate_revisions(
    ctx: &CheckEvalContext<'_>,
    canonical_root: &Path,
    resolved_cfg: &Path,
    revisions: ConfigRevisions,
    out: &mut Vec<CheckFinding>,
) {
    let in_root_rel = strip_base_prefix(resolved_cfg, canonical_root).filter(|rel| !rel.is_empty());
    let display_path = resolve_config_display_path(
        canonical_root,
        resolved_cfg,
        in_root_rel.as_deref(),
        &revisions.git_rel,
    );

    match (revisions.old_text, revisions.new_text) {
        (Some(_), None) => {
            out.push(guard_finding(
                CONFIG_TAMPERING_RULE,
                "config_deleted",
                &display_path,
                1,
                format!(
                    "Config diff deletes `{display_path}`; removing reforge.toml is blocked without --allow-config-changes"
                ),
                api::CONFIG_ACTION,
            ));
        }
        (old_opt, Some(new_text)) => {
            if let Some(old_text) = old_opt.as_deref()
                && normalize_newlines(old_text) == normalize_newlines(&new_text)
            {
                return;
            }
            let added_lines = in_root_rel
                .as_deref()
                .and_then(|rel| ctx.scope.get(rel))
                .map(|file| file.added_lines.as_slice())
                .unwrap_or(&[]);
            evaluate_toml_diff(
                &display_path,
                old_opt.as_deref(),
                &new_text,
                added_lines,
                out,
            );
        }
        (None, None) => {}
    }
}

fn evaluate_toml_diff(
    display_path: &str,
    old_text: Option<&str>,
    new_text: &str,
    added_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) {
    let new_cfg = match Config::parse_toml_with_default_profile(new_text, api::DEFAULT_RULE_PROFILE)
    {
        Ok(cfg) => cfg,
        Err(err) => {
            out.push(guard_finding(
                CONFIG_TAMPERING_RULE,
                "config_invalid",
                display_path,
                1,
                format!("Config diff in {display_path} produces an invalid configuration: {err}"),
                api::CONFIG_ACTION,
            ));
            return;
        }
    };
    let old_cfg = match old_text {
        Some(text) => {
            match Config::parse_toml_with_default_profile(text, api::DEFAULT_RULE_PROFILE) {
                Ok(cfg) => Some(cfg),
                Err(err) => {
                    out.push(guard_finding(
                    CONFIG_TAMPERING_RULE,
                    "baseline_config_invalid",
                    display_path,
                    1,
                    format!(
                        "Base configuration in {display_path} could not be parsed ({err}); comparing against default check rules and blocking without --allow-config-changes"
                    ),
                    api::CONFIG_ACTION,
                ));
                    None
                }
            }
        }
        None => None,
    };
    for relaxation in api::diff_config_relaxations(old_cfg.as_ref(), &new_cfg) {
        let line = find_line_number(added_lines, new_text, &relaxation.search_needles);
        out.push(guard_finding(
            CONFIG_TAMPERING_RULE,
            relaxation.kind,
            display_path,
            line,
            format!(
                "Config diff in {display_path}:{line} {}",
                relaxation.message
            ),
            relaxation.action,
        ));
    }
}

fn resolve_config_display_path(
    canonical_root: &Path,
    canonical_cfg: &Path,
    in_root_rel: Option<&str>,
    git_rel: &str,
) -> String {
    if let Some(rel) = in_root_rel {
        return rel.to_string();
    }
    relative_path_between(canonical_root, canonical_cfg)
        .map(|path| normalize_rel_path(&path.to_string_lossy()))
        .unwrap_or_else(|| normalize_rel_path(git_rel))
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn find_line_number(added_lines: &[(usize, String)], new_text: &str, needles: &[String]) -> usize {
    find_matching_line(
        needles,
        added_lines
            .iter()
            .map(|(line_no, text)| (*line_no, text.as_str())),
    )
    .or_else(|| {
        find_matching_line(
            needles,
            new_text
                .lines()
                .enumerate()
                .map(|(index, text)| (index + 1, text)),
        )
    })
    .unwrap_or(1)
}

fn find_matching_line<'a>(
    needles: &[String],
    lines: impl Iterator<Item = (usize, &'a str)> + Clone,
) -> Option<usize> {
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        if let Some((line_no, _)) = lines.clone().find(|(_, text)| {
            let trimmed = text.trim();
            !trimmed.starts_with('#') && trimmed.contains(needle.as_str())
        }) {
            return Some(line_no);
        }
    }
    None
}

#[cfg(test)]
mod tests;
