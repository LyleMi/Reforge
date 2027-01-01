use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use reforge_schema::{
    BaselineEntry, BaselineState, CoverageStatus, Evidence, Issue, IssueKind, Location, Report,
    RuleActivation, Subject,
};

use crate::sorted_evidence;

fn percent_encode_uri_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let is_windows_drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/';
    let mut encoded = String::with_capacity(normalized.len() + 8);
    let tail = if is_windows_drive {
        encoded.push_str("file:///");
        encoded.push(bytes[0] as char);
        encoded.push(':');
        &normalized[2..]
    } else if let Some(after_unc) = normalized.strip_prefix("//").filter(|rest| {
        let host = rest.split('/').next().unwrap_or("");
        !host.is_empty() && host != "?" && host != "."
    }) {
        encoded.push_str("file://");
        after_unc
    } else if normalized.starts_with('/') {
        encoded.push_str("file://");
        normalized.as_str()
    } else {
        normalized.as_str()
    };
    for byte in tail.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            encoded.push(*byte as char);
        } else {
            let _ = write!(&mut encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn physical_location(path: &str, line: Option<usize>) -> serde_json::Value {
    let mut obj = serde_json::json!({
        "artifactLocation": { "uri": percent_encode_uri_path(path) }
    });
    if let Some(line) = line {
        obj["region"] = serde_json::json!({ "startLine": line.max(1) });
    }
    obj
}

fn sorted_locations(issue: &Issue) -> Vec<(&Evidence, &Location)> {
    let mut locations = issue
        .evidence
        .iter()
        .flat_map(|evidence| evidence.locations.iter().map(move |loc| (evidence, loc)))
        .collect::<Vec<_>>();
    locations.sort_by_key(|(evidence, loc)| {
        (
            evidence.rule.as_str(),
            loc.path.as_str(),
            loc.line.unwrap_or(0),
            loc.symbol.as_deref().unwrap_or_default(),
            evidence.id.as_str(),
        )
    });
    locations
}

fn result_message(ordered_evidence: &[&Evidence], issue: &Issue) -> String {
    let evidence_summary = ordered_evidence
        .iter()
        .map(|evidence| {
            format!(
                "{}: {}",
                evidence.rule,
                evidence.message.trim_end_matches('.')
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    if evidence_summary.is_empty() {
        format!("{}. {}", issue.title.trim_end_matches('.'), issue.guidance)
    } else {
        format!(
            "{} - {}. {}",
            issue.title.trim_end_matches('.'),
            evidence_summary,
            issue.guidance
        )
    }
}

pub(super) fn sarif(report: &Report) -> serde_json::Value {
    let rules = sarif_rules(report);
    let mut issues = report.issues.iter().collect::<Vec<_>>();
    issues.sort_by_key(|issue| {
        (
            issue.id.as_str(),
            issue.analysis.as_str(),
            issue.family.as_str(),
            issue.content_fingerprint.as_str(),
        )
    });
    let present_ids = issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect::<BTreeSet<_>>();
    let results = issues
        .into_iter()
        .map(|issue| sarif_result(report, issue))
        .collect::<Vec<_>>();
    let mut absent_baseline_issues = Vec::new();
    let mut unknown_baseline_issues = Vec::new();
    if let Some(comparison) = &report.baseline_comparison {
        for (id, entry) in &comparison.issues {
            if present_ids.contains(id.as_str()) {
                continue;
            }
            match entry.state {
                BaselineState::Absent => absent_baseline_issues.push(id.as_str()),
                BaselineState::Unknown => unknown_baseline_issues.push(serde_json::json!({
                    "id": id,
                    "reason": entry.reason.as_deref().unwrap_or_default()
                })),
                _ => {}
            }
        }
    }
    let mut run = serde_json::json!({
        "tool": { "driver": {
            "name": report.producer.name,
            "version": report.producer.version,
            "rules": rules
        } },
        "results": results
    });
    let mut properties = serde_json::Map::new();
    if !absent_baseline_issues.is_empty() {
        properties.insert(
            "absentBaselineIssues".into(),
            serde_json::json!(absent_baseline_issues),
        );
    }
    if !unknown_baseline_issues.is_empty() {
        properties.insert(
            "unknownBaselineIssues".into(),
            serde_json::Value::Array(unknown_baseline_issues),
        );
    }
    if let Some(coverage) = sarif_coverage_disclosure(report) {
        properties.insert("coverage".into(), coverage);
    }
    if let Some(suppression) = sarif_suppression_disclosure(report) {
        properties.insert("suppression".into(), suppression);
    }
    if !properties.is_empty() {
        run["properties"] = serde_json::Value::Object(properties);
    }
    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [run]
    })
}

fn is_active_sarif_rule(report: &Report, rule: &str) -> bool {
    let mut executions = report
        .coverage
        .values()
        .filter_map(|analysis| analysis.rules.get(rule))
        .peekable();
    if executions.peek().is_some() {
        return executions.any(|exec| exec.enabled_source != RuleActivation::Disabled);
    }
    report
        .issues
        .iter()
        .any(|issue| issue.evidence.iter().any(|ev| ev.rule == rule))
}

fn pascal_rule_name(rule: &str) -> String {
    rule.split('.')
        .map(|segment| {
            segment
                .split(['_', '-'])
                .filter_map(|word| {
                    let mut chars = word.chars();
                    chars
                        .next()
                        .map(|first| format!("{}{}", first.to_ascii_uppercase(), chars.as_str()))
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn sarif_rules(report: &Report) -> Vec<serde_json::Value> {
    let active_rules = report
        .provenance
        .rules
        .iter()
        .filter(|(rule, _)| is_active_sarif_rule(report, rule))
        .map(|(rule, provenance)| (rule, provenance, pascal_rule_name(rule)))
        .collect::<Vec<_>>();
    let mut candidate_counts = BTreeMap::<&str, usize>::new();
    for (_, _, candidate) in &active_rules {
        *candidate_counts.entry(candidate.as_str()).or_insert(0) += 1;
    }
    active_rules
        .iter()
        .map(|(rule, provenance, candidate)| {
            let name = if candidate_counts.get(candidate.as_str()).copied() == Some(1) {
                candidate.as_str()
            } else {
                rule.as_str()
            };
            serde_json::json!({
                "id": rule,
                "name": name,
                "properties": {
                    "semanticVersion": provenance.semantic_version,
                    "evaluationDigest": provenance.evaluation_digest
                }
            })
        })
        .collect()
}

fn subject_locations(subject: &Subject) -> Vec<serde_json::Value> {
    match subject {
        Subject::Repository => Vec::new(),
        Subject::Directory { entity } | Subject::File { entity } | Subject::Symbol { entity } => {
            vec![serde_json::json!({
                "physicalLocation": physical_location(&entity.path, None)
            })]
        }
        Subject::Group { members } => members
            .iter()
            .map(|member| member.path.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|path| {
                serde_json::json!({
                    "physicalLocation": physical_location(path, None)
                })
            })
            .collect(),
    }
}

fn sarif_result(report: &Report, issue: &Issue) -> serde_json::Value {
    let ordered_evidence = sorted_evidence(issue);
    let all_locations = sorted_locations(issue);
    let primary_location = all_locations.first().map(|(_, loc)| *loc);
    let primary_rule = ordered_evidence
        .first()
        .map(|evidence| evidence.rule.as_str())
        .unwrap_or(&issue.family);
    let related_locations = sarif_related_locations(&all_locations);
    let locations = primary_location.map_or_else(
        || subject_locations(&issue.subject),
        |loc| {
            vec![serde_json::json!({
                "physicalLocation": physical_location(&loc.path, loc.line)
            })]
        },
    );
    let baseline = report
        .baseline_comparison
        .as_ref()
        .and_then(|comparison| comparison.issues.get(&issue.id));
    let mut result = serde_json::json!({
        "ruleId": primary_rule,
        "level": match issue.kind {
            IssueKind::Advisory => "note",
            IssueKind::Policy => "warning",
        },
        "message": { "text": result_message(&ordered_evidence, issue) },
        "partialFingerprints": {
            "reforgeIssueId/v7": issue.id,
            "reforgeContent/v7": issue.content_fingerprint
        },
        "properties": sarif_properties(issue, primary_rule, baseline),
        "locations": locations
    });
    if !related_locations.is_empty() {
        result["relatedLocations"] = serde_json::Value::Array(related_locations);
    }
    if let Some(entry) = baseline
        && matches!(
            entry.state,
            BaselineState::New | BaselineState::Unchanged | BaselineState::Updated
        )
    {
        result["baselineState"] = entry.state.as_str().into();
    }
    result
}

fn sarif_related_locations(all_locations: &[(&Evidence, &Location)]) -> Vec<serde_json::Value> {
    let mut seen = BTreeSet::new();
    let mut related = Vec::new();
    for (idx, &(evidence, loc)) in all_locations.iter().enumerate() {
        if !seen.insert((
            evidence.rule.as_str(),
            loc.path.as_str(),
            loc.line,
            loc.symbol.as_deref(),
        )) || idx == 0
        {
            continue;
        }
        let text = match loc.symbol.as_deref() {
            Some(symbol) if !symbol.is_empty() => format!("{}: {symbol}", evidence.rule),
            _ => format!("{}: {}", evidence.rule, evidence.message),
        };
        let id = related.len() + 1;
        related.push(serde_json::json!({
            "id": id,
            "physicalLocation": physical_location(&loc.path, loc.line),
            "message": { "text": text }
        }));
    }
    related
}

fn sarif_properties(
    issue: &Issue,
    primary_rule: &str,
    baseline: Option<&BaselineEntry>,
) -> serde_json::Value {
    let secondary_rules: BTreeSet<&str> = issue
        .evidence
        .iter()
        .map(|ev| ev.rule.as_str())
        .filter(|rule| *rule != primary_rule)
        .collect();
    let mut properties = serde_json::json!({
        "kind": issue.kind.as_str(),
        "family": issue.family
    });
    if !secondary_rules.is_empty() {
        properties["secondaryRules"] = serde_json::json!(secondary_rules);
    }
    if let Some(entry) = baseline {
        if entry.state == BaselineState::Unknown {
            properties["baselineState"] = "unknown".into();
        }
        if let Some(reason) = entry.reason.as_deref() {
            properties["baselineReason"] = reason.into();
        }
    }
    properties
}

fn sarif_coverage_disclosure(report: &Report) -> Option<serde_json::Value> {
    let mut disclosed = serde_json::Map::new();
    for (analysis, coverage) in &report.coverage {
        let limitations = coverage.aggregate_limitations();
        if coverage.status == CoverageStatus::Observed && limitations.is_empty() {
            continue;
        }
        let mut entry = serde_json::json!({
            "status": coverage.status.as_str(),
            "scannedFiles": coverage.scanned_files,
        });
        if !limitations.is_empty() {
            entry["limitations"] = serde_json::Value::Array(
                limitations
                    .into_iter()
                    .map(|lim| {
                        serde_json::json!({
                            "code": lim.code,
                            "count": lim.count,
                            "message": lim.message,
                        })
                    })
                    .collect(),
            );
        }
        disclosed.insert(analysis.clone(), entry);
    }
    (!disclosed.is_empty()).then_some(serde_json::Value::Object(disclosed))
}

fn sarif_suppression_disclosure(report: &Report) -> Option<serde_json::Value> {
    let suppression = &report.suppression;
    if suppression.evidence_count == 0 && suppression.unused_config_suppressions.is_empty() {
        return None;
    }
    let mut obj = serde_json::json!({
        "evidenceCount": suppression.evidence_count,
    });
    if !suppression.by_rule.is_empty() {
        obj["byRule"] = serde_json::json!(suppression.by_rule);
    }
    if !suppression.unused_config_suppressions.is_empty() {
        let mut unused = suppression.unused_config_suppressions.clone();
        unused.sort();
        obj["unusedConfigSuppressions"] = serde_json::json!(unused);
    }
    Some(obj)
}
