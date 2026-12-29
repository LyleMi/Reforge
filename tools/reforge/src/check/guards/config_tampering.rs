use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use reforge_engine::api::{self, Config};

use crate::CONFIG_NAME;

use super::super::git_diff::{
    ConfigRevisions, canonicalize_clean, normalize_rel_path, read_config_revisions,
    resolve_best_effort, strip_verbatim_prefix,
};
use super::super::hints::CheckFinding;
use super::super::rules::CONFIG_TAMPERING_RULE;
use super::{GuardContext, guard_finding};

const CONFIG_DELETED_ACTION: &str = "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, contracts, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.";

pub(super) fn evaluate_config_tampering(ctx: &GuardContext<'_>, out: &mut Vec<CheckFinding>) {
    let Some(git_root) = ctx.scope.diff_source.git_root() else {
        return;
    };
    let git_root = strip_verbatim_prefix(git_root.to_path_buf());
    let canonical_root =
        canonicalize_clean(ctx.root).unwrap_or_else(|_| resolve_best_effort(ctx.root));
    let root_dir = if canonical_root.is_file() {
        canonical_root
            .parent()
            .unwrap_or(&canonical_root)
            .to_path_buf()
    } else {
        canonical_root
    };
    let candidates = collect_config_candidates(
        &root_dir,
        &git_root,
        ctx.config_path,
        &ctx.scope.changed_paths(),
    );

    let mut inspected_rels = BTreeSet::new();
    for candidate in candidates {
        let Some(revisions) = read_config_revisions(&ctx.scope.diff_source, &candidate) else {
            continue;
        };
        if !inspected_rels.insert(revisions.git_rel.clone()) {
            continue;
        }
        evaluate_candidate_revisions(ctx, &root_dir, &candidate, revisions, out);
    }
}

fn collect_config_candidates(
    canonical_root: &Path,
    git_root: &Path,
    explicit_or_discovered: Option<&Path>,
    changed_paths: &[String],
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = explicit_or_discovered {
        candidates.push(resolve_best_effort(path));
    }
    let mut dir = if canonical_root.is_file() {
        canonical_root
            .parent()
            .unwrap_or(canonical_root)
            .to_path_buf()
    } else {
        canonical_root.to_path_buf()
    };
    loop {
        let candidate = dir.join(CONFIG_NAME);
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
        if dir == git_root || !dir.starts_with(git_root) || !dir.pop() {
            break;
        }
    }
    for rel in changed_paths {
        if Path::new(rel)
            .file_name()
            .is_some_and(|name| name == CONFIG_NAME)
        {
            let candidate = resolve_best_effort(&canonical_root.join(rel));
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

fn evaluate_candidate_revisions(
    ctx: &GuardContext<'_>,
    canonical_root: &Path,
    candidate: &Path,
    revisions: ConfigRevisions,
    out: &mut Vec<CheckFinding>,
) {
    let resolved_cfg = resolve_best_effort(candidate);
    let in_root_rel = resolved_cfg
        .strip_prefix(canonical_root)
        .ok()
        .map(|rel| normalize_rel_path(&rel.to_string_lossy()));
    let display_path = resolve_config_display_path(
        canonical_root,
        &resolved_cfg,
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
                CONFIG_DELETED_ACTION,
            ));
        }
        (Some(old_text), Some(new_text)) => {
            if normalize_newlines(&old_text) == normalize_newlines(&new_text) {
                return;
            }
            let added_lines = in_root_rel
                .as_deref()
                .and_then(|rel| ctx.scope.get(rel))
                .map(|file| file.added_lines.as_slice())
                .unwrap_or(&[]);
            evaluate_toml_diff(&display_path, Some(&old_text), &new_text, added_lines, out);
        }
        (None, Some(new_text)) => {
            let added_lines = in_root_rel
                .as_deref()
                .and_then(|rel| ctx.scope.get(rel))
                .map(|file| file.added_lines.as_slice())
                .unwrap_or(&[]);
            evaluate_toml_diff(&display_path, None, &new_text, added_lines, out);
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
    let new_cfg = match Config::parse_toml_with_default_profile(new_text, "starter") {
        Ok(cfg) => cfg,
        Err(err) => {
            out.push(guard_finding(
                CONFIG_TAMPERING_RULE,
                "config_invalid",
                display_path,
                1,
                format!("Config diff in {display_path} produces an invalid configuration: {err}"),
                CONFIG_DELETED_ACTION,
            ));
            return;
        }
    };
    let old_cfg = match old_text {
        Some(text) => match Config::parse_toml_with_default_profile(text, "starter") {
            Ok(cfg) => Some(cfg),
            Err(_) => return,
        },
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

fn relative_path_between(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_parts: Vec<Component<'_>> = base.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    let mut shared: usize = 0;
    while shared < base_parts.len()
        && shared < target_parts.len()
        && base_parts[shared] == target_parts[shared]
    {
        shared += 1;
    }
    if shared == 0 {
        return None;
    }
    let mut out = PathBuf::new();
    for _ in shared..base_parts.len() {
        out.push("..");
    }
    for part in &target_parts[shared..] {
        out.push(part.as_os_str());
    }
    Some(out)
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn find_line_number(added_lines: &[(usize, String)], new_text: &str, needles: &[String]) -> usize {
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        if let Some((line_no, _)) = added_lines.iter().find(|(_, text)| {
            let trimmed = text.trim();
            !trimmed.starts_with('#') && trimmed.contains(needle.as_str())
        }) {
            return *line_no;
        }
    }
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        if let Some((index, _)) = new_text.lines().enumerate().find(|(_, text)| {
            let trimmed = text.trim();
            !trimmed.starts_with('#') && trimmed.contains(needle.as_str())
        }) {
            return index + 1;
        }
    }
    1
}

#[cfg(test)]
mod tests;
