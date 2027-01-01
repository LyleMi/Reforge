use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use reforge_schema::{
    BaselineEntry, BaselineState, CoverageStatus, Evidence, Issue, IssueKind, Location, Report,
    Subject, is_unc_path, is_windows_drive_absolute, normalize_slashes,
};

use crate::sorted_evidence;

fn percent_encode_uri_path(path: &str) -> String {
    let normalized = normalize_slashes(path);
    let mut encoded = String::with_capacity(normalized.len() + 8);
    let tail = if is_windows_drive_absolute(&normalized) {
        encoded.push_str("file:///");
        encoded.push_str(&normalized[..2]);
        &normalized[2..]
    } else if is_unc_path(&normalized) {
        encoded.push_str("file://");
        &normalized[2..]
    } else if normalized.starts_with('/') {
        encoded.push_str("file://");
        normalized.as_ref()
    } else {
        normalized.as_ref()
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

fn sarif_location(path: &str, line: Option<usize>) -> serde_json::Value {
    serde_json::json!({ "physicalLocation": physical_location(path, line) })
}

fn sorted_locations(issue: &Issue) -> Vec<(&Evidence, &Location)> {
    let mut locations = issue
        .evidence
        .iter()
        .flat_map(|evidence| evidence.locations.iter().map(move |loc| (evidence, loc)))
        .collect::<Vec<_>>();
    locations.sort_by_key(|&(evidence, loc)| (evidence.rule.as_str(), loc, evidence.id.as_str()));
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
    issues.sort_by_key(|issue| issue.id.as_str());
    let results = issues
        .into_iter()
        .map(|issue| sarif_result(report, issue))
        .collect::<Vec<_>>();
    let (absent_baseline_issues, missing_unknown) = report.non_present_baseline_entries();
    let unknown_baseline_issues = missing_unknown
        .into_iter()
        .map(|(id, entry)| {
            serde_json::json!({
                "id": id,
                "reason": entry.unknown_reason()
            })
        })
        .collect::<Vec<_>>();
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

fn pascal_rule_name(rule: &str) -> String {
    let mut out = String::with_capacity(rule.len());
    for (idx, segment) in rule.split('.').enumerate() {
        if idx > 0 {
            out.push('.');
        }
        for word in segment.split(['_', '-']) {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

fn sarif_rules(report: &Report) -> Vec<serde_json::Value> {
    let active_coverage_rules: BTreeSet<&str> = report
        .coverage
        .values()
        .flat_map(|analysis| analysis.rules.iter())
        .filter(|(_, exec)| exec.is_active())
        .map(|(rule, _)| rule.as_str())
        .collect();
    let active_rules = report
        .provenance
        .rules
        .iter()
        .filter(|(rule, _)| active_coverage_rules.contains(rule.as_str()))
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
    subject
        .entities()
        .iter()
        .map(|entity| entity.path.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|path| sarif_location(path, None))
        .collect()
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
        |loc| vec![sarif_location(&loc.path, loc.line)],
    );
    let baseline = report.baseline_entry(&issue.id);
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
            properties["baselineReason"] = entry.unknown_reason().into();
        } else if let Some(reason) = entry.reason.as_deref() {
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
            entry["limitations"] = serde_json::json!(limitations);
        }
        disclosed.insert(analysis.clone(), entry);
    }
    (!disclosed.is_empty()).then_some(serde_json::Value::Object(disclosed))
}

fn sarif_suppression_disclosure(report: &Report) -> Option<serde_json::Value> {
    let suppression = &report.suppression;
    if suppression.is_empty() {
        return None;
    }
    let mut obj = serde_json::json!({
        "evidenceCount": suppression.evidence_count,
    });
    if !suppression.by_rule.is_empty() {
        obj["byRule"] = serde_json::json!(suppression.by_rule);
    }
    let unused = report.suppression.sorted_unused_config_suppressions();
    if !unused.is_empty() {
        obj["unusedConfigSuppressions"] = serde_json::json!(unused);
    }
    Some(obj)
}
