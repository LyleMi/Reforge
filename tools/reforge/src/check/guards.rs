use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use reforge_schema::Report;

use super::git_diff::{ChangedFile, DiffScope, normalize_rel_path};
use super::hints::{CheckFinding, LocalFinding};
use super::{CONFIG_TAMPERING_RULE, COVERAGE_REGRESSION_RULE, TEST_WEAKENING_RULE};

mod test_weakening;

const ANTI_GAMING_RULE: &str = "reforge.codebase.anti_gaming";

struct ConfigWeakeningPattern {
    prefix: &'static str,
    needle: &'static str,
    invert_needle: bool,
    existing_only: bool,
    kind: &'static str,
    detail: &'static str,
}

const CONFIG_WEAKENING_PATTERNS: &[ConfigWeakeningPattern] = &[
    ConfigWeakeningPattern {
        prefix: "[[suppressions]]",
        needle: "",
        invert_needle: false,
        existing_only: false,
        kind: "suppression_added",
        detail: "adds a new [[suppressions]] entry",
    },
    ConfigWeakeningPattern {
        prefix: "disable",
        needle: "[]",
        invert_needle: true,
        existing_only: false,
        kind: "rule_disabled",
        detail: "disables Reforge rule(s)",
    },
    ConfigWeakeningPattern {
        prefix: "exclude-tests",
        needle: "true",
        invert_needle: false,
        existing_only: true,
        kind: "scope_narrowed",
        detail: "sets exclude-tests = true",
    },
    ConfigWeakeningPattern {
        prefix: "ignore-paths",
        needle: "[]",
        invert_needle: true,
        existing_only: true,
        kind: "scope_narrowed",
        detail: "modifies scope ignore-paths",
    },
    ConfigWeakeningPattern {
        prefix: "preset",
        needle: "relaxed",
        invert_needle: false,
        existing_only: true,
        kind: "policy_weakened",
        detail: "switches codebase preset to relaxed",
    },
    ConfigWeakeningPattern {
        prefix: "forbid-new-",
        needle: "false",
        invert_needle: false,
        existing_only: true,
        kind: "ratchet_disabled",
        detail: "disables an architecture surface ratchet",
    },
];

pub(super) struct GuardContext<'a> {
    pub(super) root: &'a Path,
    pub(super) config_path: Option<&'a Path>,
    pub(super) config: &'a toml::Value,
    pub(super) scope: &'a DiffScope,
    pub(super) selected_rules: &'a [String],
    pub(super) cli_ignore_paths: &'a [String],
    pub(super) allow_config_changes: bool,
}

pub(super) struct GuardAlert<'a> {
    pub(super) rule: &'a str,
    pub(super) kind: &'a str,
    pub(super) path: &'a str,
    pub(super) line: usize,
    pub(super) message: String,
    pub(super) action: &'a str,
}

pub(super) fn evaluate_diff_guards(ctx: &GuardContext<'_>) -> Result<Vec<CheckFinding>> {
    let mut findings = Vec::new();
    if !ctx.allow_config_changes && guard_selected(ctx.selected_rules, CONFIG_TAMPERING_RULE) {
        evaluate_config_tampering(ctx, &mut findings);
    }
    if guard_selected(ctx.selected_rules, TEST_WEAKENING_RULE) {
        test_weakening::evaluate_test_weakening(ctx, &mut findings)?;
    }
    Ok(findings)
}

pub(super) fn evaluate_baseline_guards(
    report: &Report,
    baseline: &Report,
    selected_rules: &[String],
) -> Vec<CheckFinding> {
    if !guard_selected(selected_rules, COVERAGE_REGRESSION_RULE) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    check_suppression_growth(report, baseline, &mut findings);
    check_unresolved_limitation_growth(report, baseline, &mut findings);
    findings
}

fn guard_selected(selected_rules: &[String], guard_rule: &str) -> bool {
    selected_rules.is_empty()
        || selected_rules
            .iter()
            .any(|rule| rule == guard_rule || rule == ANTI_GAMING_RULE)
}

fn evaluate_config_tampering(ctx: &GuardContext<'_>, out: &mut Vec<CheckFinding>) {
    let target_rel = resolve_config_rel_path(ctx.root, ctx.config_path);
    let Some(file) = ctx.scope.get(&target_rel) else {
        return;
    };
    check_config_added_weakenings(file, out);
    check_config_threshold_relaxations(file, out);
    check_config_removed_rules(file, out);
}

fn resolve_config_rel_path(root: &Path, config_path: Option<&Path>) -> String {
    let Some(explicit) = config_path else {
        return "reforge.toml".to_string();
    };
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let canonical_cfg = std::fs::canonicalize(explicit).unwrap_or_else(|_| explicit.to_path_buf());
    canonical_cfg
        .strip_prefix(&canonical_root)
        .ok()
        .map(|rel| normalize_rel_path(&rel.to_string_lossy()))
        .unwrap_or_else(|| normalize_rel_path(&explicit.to_string_lossy()))
}

fn check_config_added_weakenings(file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    for (line_no, raw_line) in &file.added_lines {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((kind, detail)) = classify_config_weakening_line(trimmed, file.is_new) {
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind,
                path: &file.path,
                line: *line_no,
                message: format!("Config diff in {}:{} {detail}", file.path, line_no),
                action: "Do not weaken reforge.toml (suppressions, ignore-paths, thresholds, or rules) to silence findings; fix the code or re-run with --allow-config-changes after human review.",
            }));
        }
    }
}

fn classify_config_weakening_line(
    trimmed: &str,
    is_new_file: bool,
) -> Option<(&'static str, &'static str)> {
    for pattern in CONFIG_WEAKENING_PATTERNS {
        if pattern.existing_only && is_new_file {
            continue;
        }
        if !trimmed.starts_with(pattern.prefix) {
            continue;
        }
        let needle_ok = if pattern.needle.is_empty() {
            true
        } else if pattern.invert_needle {
            !trimmed.contains(pattern.needle)
        } else {
            trimmed.contains(pattern.needle)
        };
        if needle_ok {
            return Some((pattern.kind, pattern.detail));
        }
    }
    None
}

fn is_relaxable_threshold_key(key: &str) -> bool {
    key.starts_with("max-") || key.starts_with("min-")
}

fn check_config_threshold_relaxations(file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if file.is_new {
        return;
    }
    let old_thresholds = extract_numeric_assignments(&file.removed_lines);
    for (line_no, raw_line) in &file.added_lines {
        let Some((key, new_value)) = parse_numeric_assignment(raw_line) else {
            continue;
        };
        if !is_relaxable_threshold_key(&key) {
            continue;
        }
        let relaxed = old_thresholds
            .get(&key)
            .is_none_or(|old_value| new_value > *old_value);
        if relaxed {
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind: "threshold_relaxed",
                path: &file.path,
                line: *line_no,
                message: format!(
                    "Config diff in {}:{} relaxes threshold `{key}` to {new_value}",
                    file.path, line_no
                ),
                action: "Fix the structural issue instead of raising thresholds in reforge.toml, or pass --allow-config-changes after human review.",
            }));
        }
    }
}

fn extract_numeric_assignments(lines: &[String]) -> BTreeMap<String, f64> {
    let mut map = BTreeMap::new();
    for line in lines {
        if let Some((key, value)) = parse_numeric_assignment(line) {
            map.insert(key, value);
        }
    }
    map
}

fn parse_numeric_assignment(raw: &str) -> Option<(String, f64)> {
    let code = raw.split('#').next()?.trim();
    let (key, value) = code.split_once('=')?;
    let key = key.trim().to_string();
    let value = value.trim().replace('_', "").parse::<f64>().ok()?;
    Some((key, value))
}

fn check_config_removed_rules(file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if file.is_new || file.removed_lines.is_empty() {
        return;
    }
    let added_set: BTreeSet<&str> = file
        .added_lines
        .iter()
        .map(|(_, line)| line.trim())
        .collect();
    for removed in &file.removed_lines {
        let trimmed = removed.trim();
        if trimmed.starts_with('#') || added_set.contains(trimmed) {
            continue;
        }
        if let Some((kind, label, action)) = classify_removed_config_line(trimmed) {
            out.push(guard_finding(GuardAlert {
                rule: CONFIG_TAMPERING_RULE,
                kind,
                path: &file.path,
                line: 1,
                message: format!("Config diff in {} removes {label} `{trimmed}`", file.path),
                action,
            }));
        }
    }
}

fn classify_removed_config_line(
    trimmed: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    if trimmed.contains("\"reforge.") || trimmed.contains("'reforge.") {
        return Some((
            "rule_removed",
            "rule declaration",
            "Do not remove enabled or enforced rules from reforge.toml to clear findings; pass --allow-config-changes after human review.",
        ));
    }
    if trimmed.starts_with("[[architecture.") {
        return Some((
            "contract_removed",
            "architecture contract section",
            "Do not remove declared architecture contracts from reforge.toml to bypass checks; pass --allow-config-changes after human review.",
        ));
    }
    None
}

fn check_suppression_growth(report: &Report, baseline: &Report, out: &mut Vec<CheckFinding>) {
    let before = baseline.suppression.evidence_count;
    let after = report.suppression.evidence_count;
    if after > before {
        out.push(guard_finding(GuardAlert {
            rule: COVERAGE_REGRESSION_RULE,
            kind: "suppression_growth",
            path: "reforge.toml",
            line: 1,
            message: format!(
                "Suppressed evidence count increased from {before} to {after} relative to baseline"
            ),
            action: "Resolve findings in source code instead of adding suppressions.",
        }));
    }
}

fn check_unresolved_limitation_growth(
    report: &Report,
    baseline: &Report,
    out: &mut Vec<CheckFinding>,
) {
    let current_ids: BTreeSet<&str> = report
        .issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect();
    let disappeared_analyses: BTreeSet<&str> = baseline
        .issues
        .iter()
        .filter(|issue| !current_ids.contains(issue.id.as_str()))
        .map(|issue| issue.analysis.as_str())
        .collect();

    for analysis in disappeared_analyses {
        let (Some(before_cov), Some(after_cov)) = (
            baseline.coverage.get(analysis),
            report.coverage.get(analysis),
        ) else {
            continue;
        };
        let before_counts = before_cov.unresolved_limitation_counts();
        let after_counts = after_cov.unresolved_limitation_counts();
        for (code, after) in after_counts {
            let before = before_counts.get(&code).copied().unwrap_or(0);
            if after > before {
                out.push(guard_finding(GuardAlert {
                    rule: COVERAGE_REGRESSION_RULE,
                    kind: "unresolved_edge_growth",
                    path: analysis,
                    line: 1,
                    message: format!(
                        "Analysis `{analysis}` limitation `{code}` increased from {before} to {after} while baseline issue(s) disappeared"
                    ),
                    action: "Verify that disappearing issues were genuinely resolved rather than hidden behind dynamic dispatch or unresolved imports.",
                }));
            }
        }
    }
}

pub(super) fn guard_finding(alert: GuardAlert<'_>) -> CheckFinding {
    CheckFinding::local(LocalFinding {
        prefix: "guard",
        rule: alert.rule,
        family: "anti_gaming",
        title_prefix: "Anti-gaming guard",
        kind: alert.kind,
        path: alert.path,
        line: alert.line,
        message: alert.message,
        action: alert.action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use reforge_schema::{
        AnalysisCoverage, CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue,
        IssueInput, IssueKind, Producer, ReportInput, Subject, SuppressionSummary, Target,
        default_provenance,
    };

    fn make_report(unresolved_edges: usize, suppressed: usize, with_issue: bool) -> Report {
        let coverage = BTreeMap::from([(
            "dataflow".into(),
            AnalysisCoverage {
                status: CoverageStatus::Partial,
                scanned_files: 1,
                languages: BTreeMap::new(),
                rules: BTreeMap::new(),
                limitations: vec![CoverageLimitation {
                    code: "unresolved_flow_edge".into(),
                    count: unresolved_edges,
                    message: "unresolved".into(),
                }],
            },
        )]);
        let issues = if with_issue {
            vec![Issue::new(IssueInput {
                kind: IssueKind::Advisory,
                analysis: "dataflow".into(),
                family: "boundary_integrity".into(),
                subject: Subject::File {
                    entity: EntityRef::new("file:src/route.ts", "src/route.ts", None),
                },
                title: "Bypass".into(),
                guidance: "Route through service".into(),
                evidence: vec![Evidence::new(
                    "reforge.dataflow.adapter_flow_bypass",
                    "bypass:route",
                    "direct access",
                )],
            })]
        } else {
            Vec::new()
        };
        Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: "test".into(),
                revision: None,
            },
            target: Target {
                root: "/work".into(),
                workspace_identity: "rw5-test".into(),
                source_revision: None,
            },
            provenance: default_provenance(&coverage, &issues),
            suppression: SuppressionSummary {
                evidence_count: suppressed,
                by_rule: BTreeMap::new(),
            },
            coverage,
            issues,
        })
    }

    #[test]
    fn baseline_guards_flag_suppression_and_unresolved_edge_regressions() {
        let baseline = make_report(2, 0, true);
        let mut current = make_report(5, 1, false);
        current.baseline_comparison = Some(current.compare_to(&baseline));

        let findings = evaluate_baseline_guards(&current, &baseline, &[]);
        assert!(
            findings
                .iter()
                .any(|f| f.message.contains("Suppressed evidence count increased")),
            "expected suppression_growth finding: {findings:?}"
        );
        assert!(
            findings.iter().any(|f| {
                f.message.contains("unresolved_flow_edge") && f.message.contains("from 2 to 5")
            }),
            "expected unresolved_edge_growth finding: {findings:?}"
        );

        let mut benign = make_report(5, 0, true);
        benign.baseline_comparison = Some(benign.compare_to(&baseline));
        let benign_findings = evaluate_baseline_guards(&benign, &baseline, &[]);
        assert!(benign_findings.is_empty(), "{benign_findings:?}");
    }
}
