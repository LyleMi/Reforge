use crate::config::ArchitectureConfig;
use crate::facts::WorkspaceFacts;
use crate::model::{DetectedEvidence, Rule};

mod anti_gaming;
mod contracts;

pub(crate) const RULES: &[Rule] = &[Rule::AntiGaming, Rule::ArchitectureContract];

pub(crate) fn scan_agent_signals(
    facts: &WorkspaceFacts,
    architecture: &ArchitectureConfig,
    wanted: impl Fn(Rule) -> bool,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    if wanted(Rule::AntiGaming) {
        detections.extend(anti_gaming::detect(facts));
    }
    if wanted(Rule::ArchitectureContract) && !architecture.is_empty() {
        detections.extend(contracts::detect(facts, architecture));
    }

    detections.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then(left.path.cmp(&right.path))
            .then(left.line.cmp(&right.line))
            .then(left.message.cmp(&right.message))
    });
    detections
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::LayerRuleConfig;
    use crate::facts::extract_workspace_facts;
    use crate::index::{SourceFile, parse_source_files};
    use crate::model::DetectedSubject;

    fn subject_signature(detection: &DetectedEvidence) -> String {
        match &detection.subject {
            DetectedSubject::Symbol {
                declaration_kind,
                name,
                signature,
            } => format!(
                "{declaration_kind}:{name}:{}",
                signature.as_deref().unwrap_or("")
            ),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn semantic_anchors_stay_invariant_when_lines_are_added_at_top_of_file() {
        let root = Path::new(".");
        let arch = ArchitectureConfig {
            layers: vec![LayerRuleConfig {
                name: "no-skills".into(),
                from: vec!["lib/**".into()],
                exempt: Vec::new(),
                forbid_import: vec!["skills".into()],
                forbid_call: vec!["banned_call".into()],
            }],
            capabilities: Vec::new(),
            ratchets: Default::default(),
        };

        let run_with_prefix = |prefix: &str| -> Vec<(Rule, String, Vec<Option<String>>)> {
            let sources = vec![SourceFile::new(
                "lib/sample.py",
                &format!(
                    "{prefix}from skills import helper\ndef run():\n    a = 1; b = 2  # noqa\n    return banned_call()\n"
                ),
            )];
            let parsed = parse_source_files(&sources).unwrap();
            let facts = extract_workspace_facts(root, &parsed, &sources);
            let detections = scan_agent_signals(&facts, &arch, |_| true);
            detections
                .into_iter()
                .map(|det| {
                    let keys = det
                        .related_locations
                        .iter()
                        .map(|loc| loc.entity_key.clone())
                        .collect();
                    (det.kind, subject_signature(&det), keys)
                })
                .collect()
        };

        let before = run_with_prefix("");
        let after = run_with_prefix("# shift\n# lines\n\n");
        assert!(!before.is_empty());
        assert_eq!(before, after);
    }

    #[test]
    fn layer_contracts_catch_grouped_rust_and_python_from_imports_without_alias_false_positives() {
        let root = Path::new(".");
        let arch = ArchitectureConfig {
            layers: vec![
                LayerRuleConfig {
                    name: "rust-isolation".into(),
                    from: vec!["src/**".into()],
                    exempt: Vec::new(),
                    forbid_import: vec!["crate::api".into()],
                    forbid_call: Vec::new(),
                },
                LayerRuleConfig {
                    name: "py-isolation".into(),
                    from: vec!["app/**".into()],
                    exempt: Vec::new(),
                    forbid_import: vec!["MyPkg.Ui".into()],
                    forbid_call: Vec::new(),
                },
            ],
            capabilities: Vec::new(),
            ratchets: Default::default(),
        };

        let sources = vec![
            SourceFile::new(
                "src/grouped.rs",
                "use crate::{api, model};\nuse crate :: api :: Config;\n",
            ),
            SourceFile::new(
                "src/clean.rs",
                "use crate::model as api;\nuse crate::{\n    // crate::api\n    model,\n};\n",
            ),
            SourceFile::new("app/view.py", "from MyPkg import Ui, Helpers\n"),
            SourceFile::new("app/clean.py", "from OtherPkg import Thing as Ui\n"),
        ];
        let parsed = parse_source_files(&sources).unwrap();
        let facts = extract_workspace_facts(root, &parsed, &sources);
        let detections = scan_agent_signals(&facts, &arch, |r| r == Rule::ArchitectureContract);

        let paths: Vec<&str> = detections.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["app/view.py", "src/grouped.rs", "src/grouped.rs"]
        );
    }
}
