use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use reforge_schema::{
    BaselineEntry, BaselineState, Evidence, Issue, IssueKind, Location, Report, RuleActivation,
};

fn percent_encode_uri_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            encoded.push(*byte as char);
        } else {
            let _ = write!(&mut encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn physical_location(path: &str, line: Option<usize>) -> serde_json::Value {
    serde_json::json!({
        "artifactLocation": { "uri": percent_encode_uri_path(path) },
        "region": { "startLine": line.unwrap_or(1).max(1) }
    })
}

fn sorted_evidence(issue: &Issue) -> Vec<&Evidence> {
    let mut ordered = issue.evidence.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|evidence| {
        let first_loc = evidence
            .locations
            .iter()
            .map(|loc| (loc.path.as_str(), loc.line.unwrap_or(0)))
            .min();
        (
            evidence.rule.as_str(),
            first_loc.map_or("", |(path, _)| path),
            first_loc.map_or(0, |(_, line)| line),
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
        .map(|evidence| format!("{}: {}", evidence.rule, evidence.message))
        .collect::<Vec<_>>()
        .join("; ");
    if evidence_summary.is_empty() {
        format!("{}. {}", issue.title, issue.guidance)
    } else {
        format!("{} - {}. {}", issue.title, evidence_summary, issue.guidance)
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

fn is_rule_disabled(report: &Report, rule: &str) -> bool {
    let mut found = false;
    for analysis in report.coverage.values() {
        if let Some(execution) = analysis.rules.get(rule) {
            found = true;
            if execution.enabled_source != RuleActivation::Disabled {
                return false;
            }
        }
    }
    found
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
        .filter(|(rule, _)| !is_rule_disabled(report, rule))
        .collect::<Vec<_>>();
    let mut candidate_counts = BTreeMap::<String, usize>::new();
    for (rule, _) in &active_rules {
        *candidate_counts.entry(pascal_rule_name(rule)).or_insert(0) += 1;
    }
    let mut used_names = BTreeSet::new();
    active_rules
        .into_iter()
        .map(|(rule, provenance)| {
            let candidate = pascal_rule_name(rule);
            let name = if candidate_counts.get(&candidate).copied() == Some(1)
                && used_names.insert(candidate.clone())
            {
                candidate
            } else {
                used_names.insert(rule.clone());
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

fn sarif_result(report: &Report, issue: &Issue) -> serde_json::Value {
    let ordered_evidence = sorted_evidence(issue);
    let all_locations = sorted_locations(issue);
    let primary_location = all_locations.first().map(|(_, loc)| *loc);
    let related_locations = sarif_related_locations(&all_locations);
    let primary_rule = ordered_evidence
        .first()
        .map(|evidence| evidence.rule.as_str())
        .unwrap_or(&issue.family);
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
        "locations": primary_location.map(|loc| vec![serde_json::json!({
            "physicalLocation": physical_location(&loc.path, loc.line)
        })]).unwrap_or_default()
    });
    if !related_locations.is_empty() {
        result["relatedLocations"] = serde_json::Value::Array(related_locations);
    }
    let code_flows = sarif_code_flows(&ordered_evidence);
    if !code_flows.is_empty() {
        result["codeFlows"] = serde_json::Value::Array(code_flows);
    }
    if let Some(state) = baseline.and_then(sarif_baseline_state) {
        result["baselineState"] = state.into();
    }
    result
}

fn sarif_related_locations(all_locations: &[(&Evidence, &Location)]) -> Vec<serde_json::Value> {
    all_locations
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, (evidence, loc))| {
            let text = match loc.symbol.as_deref() {
                Some(symbol) if !symbol.is_empty() => format!("{}: {symbol}", evidence.rule),
                _ => format!("{}: {}", evidence.rule, evidence.message),
            };
            serde_json::json!({
                "id": index + 1,
                "physicalLocation": physical_location(&loc.path, loc.line),
                "message": { "text": text }
            })
        })
        .collect()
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
        "kind": format!("{:?}", issue.kind).to_ascii_lowercase(),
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

fn sarif_code_flows(ordered_evidence: &[&Evidence]) -> Vec<serde_json::Value> {
    ordered_evidence
        .iter()
        .filter_map(|evidence| evidence.witness.as_ref())
        .filter(|witness| !witness.ordered_steps.is_empty())
        .map(|witness| {
            serde_json::json!({
                "threadFlows": [{
                    "locations": witness.ordered_steps.iter().map(|step| serde_json::json!({
                        "location": {
                            "physicalLocation": physical_location(&step.path, step.line),
                            "message": { "text": step.operation }
                        }
                    })).collect::<Vec<_>>()
                }]
            })
        })
        .collect()
}

fn sarif_baseline_state(entry: &BaselineEntry) -> Option<&'static str> {
    match entry.state {
        BaselineState::New => Some("new"),
        BaselineState::Unchanged => Some("unchanged"),
        BaselineState::Updated => Some("updated"),
        BaselineState::Absent => Some("absent"),
        BaselineState::Unknown => None,
    }
}
