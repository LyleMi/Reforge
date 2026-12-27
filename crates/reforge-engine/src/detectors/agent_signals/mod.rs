use std::path::Path;

use crate::detectors::facts::WorkspaceFacts;
use crate::detectors::similarity::SourceFile;
use crate::model::{DetectedEvidence, Rule};
use crate::scan::config::ArchitectureConfig;

mod anti_gaming;
mod contracts;
mod deviant_guard;
mod ignored_input;
mod resource_ownership;
mod vocabulary_drift;

pub(crate) const RULES: &[Rule] = &[
    Rule::VocabularyDrift,
    Rule::SplitResourceOwnership,
    Rule::IgnoredBoundaryInput,
    Rule::DeviantEntryGuard,
    Rule::AntiGaming,
    Rule::ArchitectureContract,
];

pub(crate) fn scan_agent_signals(
    root: &Path,
    sources: &[SourceFile],
    facts: &WorkspaceFacts,
    architecture: &ArchitectureConfig,
    wanted: impl Fn(Rule) -> bool,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    if wanted(Rule::VocabularyDrift) {
        detections.extend(vocabulary_drift::detect(facts));
    }
    if wanted(Rule::SplitResourceOwnership) {
        detections.extend(resource_ownership::detect(facts));
    }
    if wanted(Rule::IgnoredBoundaryInput) {
        detections.extend(ignored_input::detect(root, sources, facts));
    }
    if wanted(Rule::DeviantEntryGuard) {
        detections.extend(deviant_guard::detect(facts));
    }
    if wanted(Rule::AntiGaming) {
        detections.extend(anti_gaming::detect(facts));
    }
    if wanted(Rule::ArchitectureContract) && !architecture.is_empty() {
        detections.extend(contracts::detect(root, sources, facts, architecture));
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
    use super::*;
    use crate::detectors::facts::extract_workspace_facts;
    use crate::detectors::similarity::parse_source_files;
    use crate::model::DetectedSubject;
    use crate::scan::config::LayerRuleConfig;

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
            owners: Vec::new(),
            effects: Vec::new(),
            ratchets: Default::default(),
        };

        let run_with_prefix = |prefix: &str| -> Vec<(Rule, String, Vec<Option<String>>)> {
            let sources = vec![
                SourceFile::new(
                    "lib/sample.py",
                    &format!(
                        "{prefix}import argparse\nfrom skills import helper\ndef run():\n    p = argparse.ArgumentParser()\n    p.add_argument('--orphan-knob')\n    a = 1; b = 2  # noqa\n    return banned_call()\n"
                    ),
                ),
                SourceFile::new(
                    "routes.py",
                    &format!(
                        "{prefix}@router.post('/a')\ndef a(u=Depends(require_auth)): return 1\n@router.post('/b')\ndef b(u=Depends(require_auth)): return 2\n@router.post('/c')\ndef c(u=Depends(require_auth)): return 3\n@router.post('/d')\ndef d(): return 4\n"
                    ),
                ),
            ];
            let parsed = parse_source_files(&sources).unwrap();
            let facts = extract_workspace_facts(root, &parsed, &sources);
            let detections = scan_agent_signals(root, &sources, &facts, &arch, |_| true);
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

        let baseline = run_with_prefix("");
        let shifted = run_with_prefix("# line 1\n# line 2\n# line 3\n# line 4\n# line 5\n");

        assert!(!baseline.is_empty());
        assert_eq!(baseline, shifted);
        for (_, sig, keys) in &baseline {
            assert!(
                !sig.contains(":L"),
                "semantic anchor signature must not contain line numbers: {sig}"
            );
            for key in keys.iter().flatten() {
                assert!(
                    !key.contains(":L"),
                    "entity_key must not contain line numbers: {key}"
                );
            }
        }
    }

    #[test]
    fn contracts_support_multiline_multilang_imports_and_match_only_call_expressions() {
        let root = Path::new(".");
        let arch = ArchitectureConfig {
            layers: vec![LayerRuleConfig {
                name: "core-isolation".into(),
                from: vec!["core/**".into()],
                exempt: Vec::new(),
                forbid_import: vec!["skills".into()],
                forbid_call: vec!["secret_exec".into()],
            }],
            owners: Vec::new(),
            effects: Vec::new(),
            ratchets: Default::default(),
        };

        let sources = vec![
            SourceFile::new(
                "core/a.ts",
                "import {\n  run,\n} from '../skills/runner';\nconst refOnly = secret_exec;\nexport function ok() { return refOnly; }\n",
            ),
            SourceFile::new(
                "core/b.go",
                "package core\nimport (\n  \"fmt\"\n  \"myapp/skills\"\n)\nfunc f() { secret_exec() }\n",
            ),
            SourceFile::new(
                "core/c.rs",
                "pub(crate) use crate::skills::{\n    helper,\n};\nmod skills;\nfn run() { secret_exec::<u32>(); }\n",
            ),
            SourceFile::new(
                "core/d.cs",
                "using App.Skills;\nclass D { void M() { using (var x = open()) {} } }\n",
            ),
            SourceFile::new(
                "core/e.cpp",
                "#include \"skills/engine.hpp\"\nint f() { int secret_exec = 1; return secret_exec; }\n",
            ),
        ];

        let facts = extract_workspace_facts(root, &[], &sources);
        let detections = scan_agent_signals(root, &sources, &facts, &arch, |rule| {
            rule == Rule::ArchitectureContract
        });

        let msgs: Vec<&str> = detections.iter().map(|d| d.message.as_str()).collect();
        for file in [
            "core/a.ts",
            "core/b.go",
            "core/c.rs",
            "core/d.cs",
            "core/e.cpp",
        ] {
            assert!(
                msgs.iter()
                    .any(|m| m.contains("forbids importing `skills`") && m.contains(file)),
                "expected import violation for {file}, got: {msgs:#?}"
            );
        }
        assert!(
            msgs.iter()
                .any(|m| m.contains("forbids calling `secret_exec`") && m.contains("core/b.go")),
            "{msgs:#?}"
        );
        assert!(
            msgs.iter()
                .any(|m| m.contains("forbids calling `secret_exec`") && m.contains("core/c.rs")),
            "{msgs:#?}"
        );
        assert!(
            !msgs
                .iter()
                .any(|m| m.contains("forbids calling `secret_exec`") && m.contains("core/a.ts")),
            "bare identifier reference in core/a.ts must not trigger forbid_call: {msgs:#?}"
        );
        assert!(
            !msgs
                .iter()
                .any(|m| m.contains("forbids calling `secret_exec`") && m.contains("core/e.cpp")),
            "local variable named secret_exec in core/e.cpp must not trigger forbid_call: {msgs:#?}"
        );
    }

    #[test]
    fn ignored_input_handles_ts_destructuring_aliases_and_if_null_checks_without_function_loc() {
        let root = Path::new(".");
        let sources = vec![
            SourceFile::new(
                "routes/orders.ts",
                r#"
export interface CreateOrderRequest {
  item_id: string;
  quantity: number;
  note: string;
}
router.post('/orders/destructured', async (req: Request, payload: CreateOrderRequest) => {
  const { item_id, quantity } = payload;
  return saveOrder(item_id, quantity);
});
router.post('/orders/rest', async (req: Request, payload: CreateOrderRequest) => {
  const { item_id, ...rest } = payload;
  return saveOrder(item_id, rest);
});
router.post('/orders/aliased', async (req: Request, payload: CreateOrderRequest) => {
  const data = payload;
  return saveOrder(data.item_id, data.quantity, data.note);
});
"#,
            ),
            SourceFile::new(
                "routes/orders.py",
                r#"
class ProfileRequest(BaseModel):
  email: str
  nickname: str

@router.post('/profile')
def update_profile(payload: ProfileRequest):
  if (payload == None):
    return {}
  return {'email': payload.email}
"#,
            ),
        ];
        let facts = extract_workspace_facts(root, &[], &sources);
        let detections = scan_agent_signals(
            root,
            &sources,
            &facts,
            &ArchitectureConfig::default(),
            |rule| rule == Rule::IgnoredBoundaryInput,
        );

        let msgs: Vec<&str> = detections.iter().map(|d| d.message.as_str()).collect();
        assert!(
            msgs.iter()
                .any(|m| m.contains("/orders/destructured") && m.contains("ignores `note`")),
            "TS destructuring should mark item_id/quantity used and only flag note: {msgs:#?}"
        );
        assert!(
            !msgs.iter().any(|m| m.contains("/orders/rest")),
            "TS rest destructuring (...rest) consumes whole payload: {msgs:#?}"
        );
        assert!(
            !msgs.iter().any(|m| m.contains("/orders/aliased")),
            "aliased variable should count field reads on alias: {msgs:#?}"
        );
        assert!(
            msgs.iter()
                .any(|m| m.contains("update_profile") && m.contains("nickname")),
            "if (payload == None) must not be misread as forwarding call arg: {msgs:#?}"
        );
        for det in &detections {
            assert!(
                det.metrics.is_empty(),
                "IgnoredBoundaryInput must not emit undeclared metrics: {det:#?}"
            );
        }
    }
}
