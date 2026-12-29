use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use reforge_schema::{
    BaselineEntry, BaselineState, Evidence, Issue, IssueKind, Location, Report, RuleActivation,
    Subject,
};

fn percent_encode_uri_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let is_windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let mut encoded = String::with_capacity(normalized.len() + 8);
    let tail = if is_windows_drive {
        encoded.push_str("file:///");
        encoded.push(bytes[0] as char);
        encoded.push(':');
        &normalized[2..]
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

fn sorted_evidence(issue: &Issue) -> Vec<&Evidence> {
    let mut ordered = issue.evidence.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|evidence| {
        let first_loc = evidence
            .locations
            .iter()
            .map(|loc| {
                (
                    loc.path.as_str(),
                    loc.line.unwrap_or(0),
                    loc.symbol.as_deref().unwrap_or_default(),
                )
            })
            .min();
        (
            evidence.rule.as_str(),
            first_loc.map_or("", |(path, _, _)| path),
            first_loc.map_or(0, |(_, line, _)| line),
            first_loc.map_or("", |(_, _, sym)| sym),
            evidence.id.as_str(),
        )
    });
    ordered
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
    let results = report
        .issues
        .iter()
        .map(|issue| sarif_result(report, issue))
        .collect::<Vec<_>>();
    serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": { "driver": {
                "name": report.producer.name,
                "version": report.producer.version,
                "rules": rules
            } },
            "results": results
        }]
    })
}

fn is_active_sarif_rule(report: &Report, rule: &str) -> bool {
    let mut in_coverage = false;
    for analysis in report.coverage.values() {
        if let Some(execution) = analysis.rules.get(rule) {
            in_coverage = true;
            if execution.enabled_source != RuleActivation::Disabled {
                return true;
            }
        }
    }
    if in_coverage {
        return false;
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
                .filter(|word| !word.is_empty())
                .map(|word| {
                    let mut chars = word.chars();
                    match chars.next() {
                        Some(first) => {
                            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                        }
                        None => String::new(),
                    }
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
        .collect::<Vec<_>>();
    let mut candidate_counts = BTreeMap::<String, usize>::new();
    for (rule, _) in &active_rules {
        *candidate_counts.entry(pascal_rule_name(rule)).or_insert(0) += 1;
    }
    active_rules
        .into_iter()
        .map(|(rule, provenance)| {
            let candidate = pascal_rule_name(rule);
            let name = if candidate_counts.get(&candidate).copied() == Some(1) {
                candidate
            } else {
                rule.clone()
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
            .first()
            .map(|member| {
                vec![serde_json::json!({
                    "physicalLocation": physical_location(&member.path, None)
                })]
            })
            .unwrap_or_default(),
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
    let related_locations = sarif_related_locations(&all_locations, primary_rule, primary_location);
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
    if let Some(state) = baseline.and_then(sarif_baseline_state) {
        result["baselineState"] = state.into();
    }
    result
}

fn sarif_related_locations(
    all_locations: &[(&Evidence, &Location)],
    primary_rule: &str,
    primary_location: Option<&Location>,
) -> Vec<serde_json::Value> {
    let mut seen = BTreeSet::new();
    if let Some(primary) = primary_location {
        seen.insert((primary_rule, primary.path.as_str(), primary.line));
    }
    let mut related = Vec::new();
    for &(evidence, loc) in all_locations.iter().skip(1) {
        if !seen.insert((evidence.rule.as_str(), loc.path.as_str(), loc.line)) {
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
    let secondary_rules = issue
        .evidence
        .iter()
        .map(|evidence| evidence.rule.as_str())
        .filter(|candidate| *candidate != primary_rule)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut properties = serde_json::json!({
        "kind": issue.kind.as_str(),
        "family": issue.family
    });
    if !secondary_rules.is_empty() {
        properties["secondaryRules"] = serde_json::json!(secondary_rules);
    }
    if let Some(reason) = baseline.and_then(|entry| entry.reason.as_deref()) {
        properties["baselineReason"] = reason.into();
    }
    properties
}

fn sarif_baseline_state(entry: &BaselineEntry) -> Option<&'static str> {
    match entry.state {
        BaselineState::New | BaselineState::Unchanged | BaselineState::Updated => {
            Some(entry.state.as_str())
        }
        BaselineState::Unknown | BaselineState::Absent => None,
    }
}
