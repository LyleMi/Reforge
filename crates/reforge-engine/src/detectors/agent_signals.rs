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
    use crate::config::{CapabilityRuleConfig, LayerRuleConfig};
    use crate::facts::{FactExtractionPlan, extract_workspace_facts};
    use crate::index::{SourceFile, parse_source_files};
    use crate::model::DetectedSubject;

    fn anchor_key(det: &DetectedEvidence) -> (Rule, String, Vec<Option<String>>) {
        let sig = match &det.subject {
            DetectedSubject::Symbol {
                declaration_kind,
                name,
                signature,
            } => {
                format!(
                    "{declaration_kind}:{name}:{}",
                    signature.as_deref().unwrap_or("")
                )
            }
            other => format!("{other:?}"),
        };
        let keys = det
            .related_locations
            .iter()
            .map(|l| l.entity_key.clone())
            .collect();
        (det.kind, sig, keys)
    }

    #[test]
    fn semantic_anchors_stay_line_invariant_and_layers_respect_aliases_and_globs() {
        let root = Path::new(".");
        let arch = ArchitectureConfig {
            layers: vec![LayerRuleConfig {
                name: "no-skills".into(),
                from: vec![r"./lib/app/**/".into(), "[malformed".into()],
                exempt: vec![r"./lib/app\exempt.ts".into()],
                forbid_import: vec!["skills".into(), "crate::api".into()],
                forbid_call: vec!["banned_call".into(), "ForbiddenClient".into()],
            }],
            capabilities: vec![CapabilityRuleConfig {
                name: "cap-client".into(),
                owner_paths: vec!["lib/owner/**".into()],
                scope: vec!["lib/app/**".into()],
                exempt: vec!["lib/app/exempt.ts".into()],
                forbid_imports: Vec::new(),
                forbid_calls: vec!["ForbiddenClient".into()],
                forbid_ast_patterns: Vec::new(),
            }],
            ratchets: Default::default(),
        };

        let run_py = |prefix: &str| {
            let sources = vec![SourceFile::new(
                "lib/app/sample.py",
                &format!(
                    "{prefix}from skills import helper\ndef run():\n    a = 1; b = 2  # noqa\n    return banned_call()\n"
                ),
            )];
            let parsed = parse_source_files(&sources).unwrap();
            let facts = extract_workspace_facts(root, &parsed, &sources, FactExtractionPlan::all());
            scan_agent_signals(&facts, &arch, |_| true)
                .iter()
                .map(anchor_key)
                .collect::<Vec<_>>()
        };
        let before = run_py("");
        assert!(!before.is_empty() && before == run_py("# shift\n# lines\n\n"));

        let sources = vec![
            SourceFile::new(
                "lib/app/grouped.rs",
                "use crate::{api, model};\nuse crate::model as api;\n",
            ),
            SourceFile::new(
                "lib/app/clean.ts",
                "import skills from './utils';\nimport { h as skills } from './utils';\n",
            ),
            SourceFile::new(
                "lib/app/bad.ts",
                "import { ok } from './skills/h';\nexport const mk = () => new ForbiddenClient();\n",
            ),
            SourceFile::new(
                "lib/app/exempt.ts",
                "export const mk = () => new ForbiddenClient();\n",
            ),
            SourceFile::new(
                "lib/owner/ok.ts",
                "export const mk = () => new ForbiddenClient();\n",
            ),
            SourceFile::new(
                "lib/app/clean.go",
                "package p\nimport skills \"other/pkg\"\n",
            ),
            SourceFile::new(
                "lib/app/bad.go",
                "package p\nimport ok \"example.com/skills/v2\"\n",
            ),
            SourceFile::new("lib/app/Clean.cs", "using skills = Other.Ns;\nclass C {}\n"),
            SourceFile::new(
                "lib/app/Bad.cs",
                "using alias = Company.Skills.Core;\nclass B {}\n",
            ),
        ];
        let parsed = parse_source_files(&sources).unwrap();
        let facts = extract_workspace_facts(
            root,
            &parsed,
            &sources,
            FactExtractionPlan {
                architecture: true,
                gaming: false,
            },
        );
        let dets = scan_agent_signals(&facts, &arch, |r| r == Rule::ArchitectureContract);
        let paths: Vec<&str> = dets.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "lib/app/Bad.cs",
                "lib/app/bad.go",
                "lib/app/bad.ts",
                "lib/app/bad.ts",
                "lib/app/bad.ts",
                "lib/app/grouped.rs"
            ],
            "{dets:#?}"
        );
    }
}
