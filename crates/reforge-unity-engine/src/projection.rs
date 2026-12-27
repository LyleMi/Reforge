use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use reforge_schema::{ANALYSIS_UNITY, EntityRef, Evidence, Issue, Location, Measurement, Subject};
use sha2::{Digest, Sha256};

use crate::{Detection, RULES, SubjectKind};

pub(crate) fn project_issues(mut detections: Vec<Detection>) -> Vec<Issue> {
    detections.sort_by(|left, right| {
        left.rule
            .cmp(right.rule)
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.message.cmp(&right.message))
            .then_with(|| left.value.cmp(&right.value))
            .then_with(|| left.threshold.cmp(&right.threshold))
            .then_with(|| left.related.cmp(&right.related))
    });
    let mut seen_anchors = BTreeMap::<String, usize>::new();
    let mut groups = BTreeMap::<(String, Subject), Vec<Evidence>>::new();
    for detection in detections {
        let definition = RULES
            .iter()
            .find(|rule| rule.name == detection.rule)
            .expect("Unity rule is registered");
        let subject = detection_subject(definition.subject, &detection);
        let evidence = project_evidence(detection, &mut seen_anchors);
        groups
            .entry((unity_id(definition.family), subject.canonicalized()))
            .or_default()
            .push(evidence);
    }
    groups
        .into_iter()
        .map(|((family, subject), evidence)| project_issue(family, subject, evidence))
        .collect()
}

fn detection_subject(kind: SubjectKind, detection: &Detection) -> Subject {
    match kind {
        SubjectKind::File => Subject::File {
            entity: EntityRef::new("unity:file", detection.path.clone(), None),
        },
        SubjectKind::Symbol => Subject::Symbol {
            entity: {
                let symbol = detection
                    .related
                    .first()
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| "Unity type".into());
                EntityRef::new(
                    format!("unity:symbol:{symbol}"),
                    detection.path.clone(),
                    Some(symbol),
                )
            },
        },
        SubjectKind::Group => Subject::Group {
            members: related_members(&detection.related),
        },
    }
}

fn related_members(related: &[(String, String)]) -> Vec<EntityRef> {
    related
        .iter()
        .map(|(path, name)| {
            EntityRef::new(
                format!("unity:symbol:{name}"),
                path.clone(),
                Some(name.clone()),
            )
        })
        .collect()
}

fn project_evidence(
    detection: Detection,
    seen_anchors: &mut BTreeMap<String, usize>,
) -> Evidence {
    let base_anchor = if detection.related.is_empty() {
        format!("{}:{}", detection.rule, detection.path)
    } else {
        format!(
            "{}:{}",
            detection.rule,
            related_members(&detection.related)
                .iter()
                .map(|member| format!("{}:{}", member.path, member.key))
                .collect::<Vec<_>>()
                .join("|")
        )
    };
    let count = seen_anchors.entry(base_anchor.clone()).or_insert(0);
    *count += 1;
    let anchor = if *count == 1 {
        base_anchor
    } else {
        format!("{base_anchor}:L{}:{}", detection.line, *count)
    };
    let mut evidence = Evidence::new(unity_id(detection.rule), &anchor, detection.message);
    evidence.measurements.push(Measurement {
        name: "group.size".into(),
        value: detection.value as f64,
        threshold: Some(detection.threshold as f64),
        unit: "items".into(),
    });
    evidence.locations.push(Location {
        path: detection.path,
        line: Some(detection.line),
        symbol: None,
    });
    evidence.locations.extend(
        detection
            .related
            .into_iter()
            .map(|(path, symbol)| Location {
                path,
                line: Some(1),
                symbol: Some(symbol),
            }),
    );
    evidence
}

fn project_issue(family: String, subject: Subject, evidence: Vec<Evidence>) -> Issue {
    let family_name = family.rsplit('.').next().unwrap_or("Unity issue");
    Issue::new(reforge_schema::IssueInput {
        kind: reforge_schema::IssueKind::Advisory,
        analysis: ANALYSIS_UNITY.into(),
        family: family.clone(),
        subject: subject.clone(),
        title: format!(
            "{}: {}",
            family_name.replace('_', " "),
            subject.display_name()
        ),
        guidance: guidance(family_name).into(),
        evidence,
    })
}

pub(crate) fn unity_id(name: &str) -> String {
    format!("reforge.unity.{name}")
}

pub(crate) fn guidance(family: &str) -> &'static str {
    match family {
        "dependency_topology" => {
            "Reshape Unity assembly dependencies around stable, acyclic ownership boundaries."
        }
        "reference_integrity" => {
            "Repair the Unity reference and keep serialized metadata consistent."
        }
        "runtime_editor_boundary" => {
            "Keep editor-only APIs and dependencies outside runtime assemblies."
        }
        "project_configuration" => {
            "Align project settings and serialized assets with the declared build contract."
        }
        "runtime_performance" => "Move repeated expensive work out of frame-loop paths.",
        "lifecycle_correctness" => {
            "Pair lifecycle responsibilities and subscriptions deterministically."
        }
        _ => "Split the Unity subject around cohesive responsibilities.",
    }
}

pub(crate) fn normalize_path_text(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    normalized
        .strip_prefix("//?/UNC/")
        .map(|rest| format!("//{rest}"))
        .or_else(|| normalized.strip_prefix("//?/").map(ToString::to_string))
        .unwrap_or(normalized)
}

pub(crate) fn workspace_identity(root: &Path) -> String {
    let identity = git(root, &["config", "--get", "remote.origin.url"])
        .or_else(|| {
            git(root, &["rev-parse", "--show-toplevel"]).and_then(|top| {
                Path::new(&top)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| {
            root.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let digest = Sha256::digest(
        identity
            .trim_end_matches(".git")
            .replace('\\', "/")
            .as_bytes(),
    );
    format!("rw5-{}", &hex::encode(digest)[..20])
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
