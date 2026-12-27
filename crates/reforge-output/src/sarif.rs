use std::collections::BTreeSet;

use reforge_schema::{BaselineEntry, BaselineState, Evidence, Issue, IssueKind, Location, Report};

fn physical_location(path: &str, line: Option<usize>) -> serde_json::Value {
    serde_json::json!({
        "artifactLocation": { "uri": path },
        "region": { "startLine": line.unwrap_or(1).max(1) }
    })
}

fn result_message(issue: &Issue) -> String {
    let evidence_summary = issue
        .evidence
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

fn sarif_rules(report: &Report) -> Vec<serde_json::Value> {
    report
        .provenance
        .rules
        .iter()
        .map(|(rule, provenance)| {
            serde_json::json!({
                "id": rule,
                "name": rule.rsplit('.').next().unwrap_or(rule),
                "properties": {
                    "semanticVersion": provenance.semantic_version,
                    "evaluationDigest": provenance.evaluation_digest
                }
            })
        })
        .collect()
}

fn sarif_result(report: &Report, issue: &Issue) -> serde_json::Value {
    let all_locations = issue
        .evidence
        .iter()
        .flat_map(|evidence| evidence.locations.iter().map(move |loc| (evidence, loc)))
        .collect::<Vec<_>>();
    let primary_location = all_locations.first().map(|(_, loc)| *loc);
    let related_locations = sarif_related_locations(&all_locations);
    let primary_rule = issue
        .evidence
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
        "message": { "text": result_message(issue) },
        "partialFingerprints": {
            "reforgeIssueId/v7": issue.id,
            "reforgeContent/v7": issue.content_fingerprint
        },
        "properties": sarif_properties(issue, primary_rule, baseline),
        "locations": primary_location.map(|loc| vec![serde_json::json!({
            "physicalLocation": physical_location(&loc.path, loc.line)
        })]).unwrap_or_default(),
        "codeFlows": sarif_code_flows(issue)
    });
    if !related_locations.is_empty() {
        result["relatedLocations"] = serde_json::Value::Array(related_locations);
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

fn sarif_code_flows(issue: &Issue) -> Vec<serde_json::Value> {
    issue
        .evidence
        .iter()
        .filter_map(|evidence| evidence.witness.as_ref())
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
