use std::collections::{BTreeMap, BTreeSet};

use crate::detectors::facts::boundaries::dominant_write_guards;
use crate::detectors::facts::resources::TENANT_SCOPE_COLUMNS;
use crate::detectors::facts::{
    BoundaryEntry, HttpMethod, ResourceAccess, ResourceKind, WorkspaceFacts,
};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};

struct DeviantEmission<'a> {
    path: &'a str,
    line: usize,
    message: String,
    span_lines: Option<usize>,
    related: Vec<RelatedLocation>,
    subject_kind: &'a str,
    subject_name: &'a str,
    discriminator: String,
}

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    detect_get_with_write_outliers(&facts.boundaries, &mut detections);
    detect_missing_majority_guards(&facts.boundaries, &mut detections);
    detect_missing_sql_scope_filters(&facts.resources, &mut detections);
    detections
}

fn detect_get_with_write_outliers(entries: &[BoundaryEntry], out: &mut Vec<DetectedEvidence>) {
    let gets = entries
        .iter()
        .filter(|entry| entry.method == HttpMethod::Get)
        .collect::<Vec<_>>();
    if gets.len() < 3 {
        return;
    }
    let clean_count = gets.iter().filter(|entry| !entry.has_any_write()).count();
    if clean_count * 4 < gets.len() * 3 {
        return;
    }
    let mut ordinals = BTreeMap::<(&str, &str, &str), usize>::new();
    for entry in gets.into_iter().filter(|entry| entry.has_any_write()) {
        let write_kind = if entry.has_db_write {
            "database write"
        } else {
            "file write"
        };
        let ord = ordinals
            .entry((
                entry.path.as_str(),
                entry.handler_name.as_str(),
                entry.route_path.as_str(),
            ))
            .or_insert(0);
        *ord += 1;
        let ordinal = *ord;
        let discriminator = if ordinal == 1 {
            format!("GET:{}", entry.route_path)
        } else {
            format!("GET:{}#{ordinal}", entry.route_path)
        };
        let mut related = vec![RelatedLocation {
            path: entry.path.clone(),
            line: entry.line,
            name: Some(entry.handler_name.clone()),
            entity_key: Some(format!(
                "deviant_get_write:{}:{}:{}",
                entry.path, entry.route_path, entry.handler_name
            )),
        }];
        for (write_idx, write_line) in entry.write_lines.iter().enumerate() {
            related.push(RelatedLocation {
                path: entry.path.clone(),
                line: *write_line,
                name: Some(write_kind.to_string()),
                entity_key: Some(format!(
                    "deviant_write_site:{}:{}:#{}",
                    entry.path,
                    entry.handler_name,
                    write_idx + 1
                )),
            });
        }
        out.push(deviant_detection(DeviantEmission {
            path: &entry.path,
            line: entry.line,
            message: format!(
                "GET route `{}` (`{}`) performs a {write_kind}, deviating from {clean_count} read-only GET sibling routes",
                entry.route_path, entry.handler_name
            ),
            span_lines: Some(entry.span_lines()),
            related,
            subject_kind: "route",
            subject_name: &entry.handler_name,
            discriminator,
        }));
    }
}

fn detect_missing_majority_guards(entries: &[BoundaryEntry], out: &mut Vec<DetectedEvidence>) {
    let (write_routes, dominant_guards) = dominant_write_guards(entries);
    let total = write_routes.len();
    let mut ordinals = BTreeMap::<(&str, &str, &str, &str), usize>::new();
    for (guard, present_count) in &dominant_guards {
        for entry in write_routes
            .iter()
            .filter(|entry| !entry.guards.contains(guard))
        {
            let ord = ordinals
                .entry((
                    entry.path.as_str(),
                    entry.handler_name.as_str(),
                    entry.route_path.as_str(),
                    guard.as_str(),
                ))
                .or_insert(0);
            *ord += 1;
            let ordinal = *ord;
            let discriminator = if ordinal == 1 {
                format!("{}:{}:{guard}", entry.method.as_str(), entry.route_path)
            } else {
                format!(
                    "{}:{}:{guard}#{ordinal}",
                    entry.method.as_str(),
                    entry.route_path
                )
            };
            out.push(deviant_detection(DeviantEmission {
                path: &entry.path,
                line: entry.line,
                message: format!(
                    "{} route `{}` (`{}`) omits majority guard `{guard}` used by {present_count}/{total} sibling write routes",
                    entry.method.as_str(),
                    entry.route_path,
                    entry.handler_name
                ),
                span_lines: Some(entry.span_lines()),
                related: vec![RelatedLocation {
                    path: entry.path.clone(),
                    line: entry.line,
                    name: Some(entry.handler_name.clone()),
                    entity_key: Some(format!(
                        "deviant_guard:{}:{}:{}:{guard}",
                        entry.path, entry.route_path, entry.handler_name
                    )),
                }],
                subject_kind: "route",
                subject_name: &entry.handler_name,
                discriminator,
            }));
        }
    }
}

fn detect_missing_sql_scope_filters(resources: &[ResourceAccess], out: &mut Vec<DetectedEvidence>) {
    let mut by_table = BTreeMap::<&str, Vec<&ResourceAccess>>::new();
    for access in resources
        .iter()
        .filter(|access| access.kind == ResourceKind::SqlTable)
    {
        by_table
            .entry(access.name.as_str())
            .or_default()
            .push(access);
    }

    for (table, accesses) in by_table {
        let mut seen = BTreeSet::new();
        let unique = accesses
            .into_iter()
            .filter(|access| seen.insert((access.path.as_str(), access.line)))
            .collect::<Vec<_>>();
        if unique.len() < 4 {
            continue;
        }
        let total = unique.len();
        for scope_col in TENANT_SCOPE_COLUMNS {
            let with_col = unique
                .iter()
                .filter(|access| access.filter_columns.contains(*scope_col))
                .count();
            if with_col < 3 || with_col == total || with_col * 4 < total * 3 {
                continue;
            }
            let mut ordinals = BTreeMap::<&str, usize>::new();
            for outlier in unique
                .iter()
                .filter(|access| !access.filter_columns.contains(*scope_col))
            {
                let ord = ordinals.entry(outlier.path.as_str()).or_insert(0);
                *ord += 1;
                let ordinal = *ord;
                let discriminator = if ordinal == 1 {
                    (*scope_col).to_string()
                } else {
                    format!("{scope_col}#{ordinal}")
                };
                out.push(deviant_detection(DeviantEmission {
                    path: &outlier.path,
                    line: outlier.line,
                    message: format!(
                        "SQL query on `{table}` omits majority scope column `{scope_col}` present in {with_col}/{total} sibling queries"
                    ),
                    span_lines: None,
                    related: vec![RelatedLocation {
                        path: outlier.path.clone(),
                        line: outlier.line,
                        name: Some(format!("sql_table:{table}")),
                        entity_key: Some(format!(
                            "deviant_sql_scope:{table}:{}:{scope_col}#{ordinal}",
                            outlier.path
                        )),
                    }],
                    subject_kind: "sql_query",
                    subject_name: table,
                    discriminator,
                }));
            }
        }
    }
}

fn deviant_detection(item: DeviantEmission<'_>) -> DetectedEvidence {
    let metrics = item
        .span_lines
        .map(|span| {
            vec![DetectedMeasurement::measurement(
                MetricId::FunctionLoc,
                span,
                "lines",
            )]
        })
        .unwrap_or_default();
    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::DeviantEntryGuard,
            item.path,
            Some(item.line),
            item.message,
            metrics,
        )
        .with_related_locations(item.related)
        .with_symbol_subject(
            item.subject_kind,
            item.subject_name,
            Some(item.discriminator),
        ),
    )
}
