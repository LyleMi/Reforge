use std::collections::BTreeMap;

use crate::config::{CapabilityAstPatternConfig, CapabilityRuleConfig};
use crate::evidence_analysis::{
    format_ordinal_key, format_ordinal_suffix, next_ordinal, related_location,
};
use crate::facts::{AstLiteralOccurrence, FileCapabilityAst, FileLayerFacts};
use crate::model::DetectedEvidence;

use super::{
    CompiledRuleMatchers, CompiledScopeGlobs, compile_globs, compile_scope_globs,
    contract_detection,
};

pub(super) fn evaluate_capability_rule(
    capability_ast: &[FileCapabilityAst],
    layer_facts: &BTreeMap<String, FileLayerFacts>,
    rule: &CapabilityRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let Some(owner_set) = compile_globs(&rule.owner_paths) else {
        return;
    };
    let scope_set = match compile_scope_globs(&rule.scope) {
        CompiledScopeGlobs::Unscoped => None,
        CompiledScopeGlobs::Matched(set) => Some(set),
        CompiledScopeGlobs::Invalid => return,
    };
    let exempt_set = compile_globs(&rule.exempt);
    let matchers = CompiledRuleMatchers::new(
        &rule.name,
        &rule.forbid_imports,
        &rule.forbid_calls,
        Some(&rule.owner_paths),
    );

    for file in capability_ast {
        if scope_set
            .as_ref()
            .is_some_and(|set| !set.is_match(&file.path))
            || owner_set.is_match(&file.path)
            || exempt_set
                .as_ref()
                .is_some_and(|set| set.is_match(&file.path))
        {
            continue;
        }
        if let Some(file_facts) = layer_facts.get(&file.path) {
            matchers.emit_file_violations(&file.path, file_facts, true, out);
        }
        evaluate_file_capability_patterns(file, rule, out);
    }
}

fn evaluate_file_capability_patterns(
    file: &FileCapabilityAst,
    rule: &CapabilityRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let mut kind_totals = BTreeMap::<&str, usize>::new();
    for pattern in &rule.forbid_ast_patterns {
        *kind_totals.entry(pattern.kind_name()).or_insert(0) += 1;
    }
    let mut ordinals = BTreeMap::<String, usize>::new();
    for (pattern_idx, pattern) in rule.forbid_ast_patterns.iter().enumerate() {
        let kind_label = pattern.kind_name();
        let pattern_key = if kind_totals.get(kind_label).copied().unwrap_or(0) > 1 {
            format!("{kind_label}:p{}", pattern_idx + 1)
        } else {
            kind_label.to_string()
        };
        let configured = pattern.items();
        let min_required = pattern.min_required();
        let (noun, _) = pattern.schema_field_names();
        for scope in &file.scopes {
            let (gate_ok, observed) = match pattern {
                CapabilityAstPatternConfig::DelimiterScannerLoop { .. } => {
                    (scope.has_loop, scope.pattern_literals.as_slice())
                }
                CapabilityAstPatternConfig::LinePrefixParser { .. } => {
                    (scope.has_line_iteration, scope.prefix_literals.as_slice())
                }
                CapabilityAstPatternConfig::UntypedKeyAccess { .. } => {
                    (scope.has_untyped_lookup, scope.key_literals.as_slice())
                }
            };
            if !gate_ok || min_required == 0 {
                continue;
            }
            let matched = matched_distinct_literals(configured, observed);
            if matched.len() < min_required {
                continue;
            }
            let primary_line = matched.values().copied().min().unwrap_or(1);
            let ord = next_ordinal(&mut ordinals, pattern_key.clone());
            let sample = matched
                .keys()
                .take(6)
                .map(|v| format!("{v:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            let seg = format_ordinal_suffix(&pattern_key, ord);
            let related = matched
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, (lit, line))| {
                    related_location(
                        &file.path,
                        *line,
                        Some(format!("{lit:?}")),
                        Some(format!(
                            "capability:{}:{seg}:{}:#{}",
                            rule.name,
                            file.path,
                            i + 1
                        )),
                    )
                })
                .collect();
            out.push(contract_detection(
                &file.path,
                primary_line,
                &rule.name,
                format_ordinal_key("capability:ast_pattern", &pattern_key, ord),
                format!(
                    "architecture capability `{}` forbids `{kind_label}` in {} ({} matched {noun}: [{sample}]) outside [{}]",
                    rule.name,
                    file.path,
                    matched.len(),
                    rule.owner_paths.join(", ")
                ),
                related,
            ));
        }
    }
}

fn matched_distinct_literals<'a>(
    configured: &'a [String],
    observed: &[AstLiteralOccurrence],
) -> BTreeMap<&'a str, usize> {
    let mut matched = BTreeMap::<&'a str, usize>::new();
    for item in observed {
        for expected in configured {
            if item.value == *expected {
                matched
                    .entry(expected.as_str())
                    .and_modify(|line| *line = (*line).min(item.line))
                    .or_insert(item.line);
            }
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{ArchitectureConfig, CapabilityAstPatternConfig, CapabilityRuleConfig};
    use crate::detectors::agent_signals::scan_agent_signals;
    use crate::facts::{FactExtractionPlan, extract_workspace_facts};
    use crate::index::{SourceFile, parse_source_files};
    use crate::model::{DetectedSubject, Rule};

    #[test]
    fn capability_contract_flags_non_owner_keeps_line_invariant_anchors_and_handles_multi_patterns()
    {
        let arch = ArchitectureConfig {
            capabilities: vec![CapabilityRuleConfig {
                name: "syntax-parsing".into(),
                owner_paths: vec!["src/lang/**".into()],
                scope: vec!["/".into()],
                exempt: vec!["src/legacy/**".into()],
                forbid_imports: vec!["tree_sitter".into()],
                forbid_calls: vec!["raw_lex".into(), "println!".into()],
                forbid_ast_patterns: vec![
                    CapabilityAstPatternConfig::DelimiterScannerLoop {
                        literals: vec!["\"".into()],
                        min_literals: 0,
                    },
                    CapabilityAstPatternConfig::DelimiterScannerLoop {
                        literals: vec!["\"".into(), "'".into()],
                        min_literals: 2,
                    },
                    CapabilityAstPatternConfig::DelimiterScannerLoop {
                        literals: vec!["{".into(), "}".into()],
                        min_literals: 2,
                    },
                    CapabilityAstPatternConfig::LinePrefixParser {
                        prefixes: vec!["use ".into(), "mod ".into(), "fn ".into()],
                        min_prefixes: 3,
                    },
                ],
            }],
            ..ArchitectureConfig::default()
        };

        let run = |prefix: &str| {
            let sources = vec![
                SourceFile::new(
                    "src/lang/ok.rs",
                    &format!("{prefix}use tree_sitter::Parser;\nfn ok() {{ raw_lex(); }}\n"),
                ),
                SourceFile::new(
                    "src/legacy/ok.rs",
                    &format!("{prefix}use tree_sitter::Parser;\nfn ok() {{ raw_lex(); }}\n"),
                ),
                SourceFile::new(
                    "src/feature/bypass.rs",
                    &format!(
                        "{prefix}use tree_sitter::Parser;\nfn bad(s: &str) {{\n  std::/* c */println!(\"x\");\n  for l in s.lines() {{\n    if l.starts_with(\"use \") || l.starts_with(\"mod \") || l.starts_with(\"fn \") {{\n      for ch in l.chars() {{ if matches!(ch, '\"' | '\\'' | '{{' | '}}') {{ raw_lex(); }} }}\n    }}\n  }}\n}}\n"
                    ),
                ),
            ];
            let parsed = parse_source_files(&sources).unwrap();
            let facts = extract_workspace_facts(
                Path::new("."),
                &parsed,
                &[],
                &sources,
                FactExtractionPlan::all(),
            );
            scan_agent_signals(&facts, &arch, |r| r == Rule::ArchitectureContract)
        };

        let base = run("");
        let shifted = run("// shift 1\n// shift 2\n");
        assert_eq!(base.len(), 6, "{base:#?}");
        assert!(base.iter().all(|d| d.path == "src/feature/bypass.rs"));

        fn sigs(
            dets: &[crate::model::DetectedEvidence],
        ) -> Vec<(Option<&str>, Vec<Option<String>>)> {
            dets.iter()
                .map(|d| {
                    let s = match &d.subject {
                        DetectedSubject::Symbol { signature, .. } => signature.as_deref(),
                        _ => None,
                    };
                    (
                        s,
                        d.related_locations
                            .iter()
                            .map(|l| l.entity_key.clone())
                            .collect(),
                    )
                })
                .collect()
        }
        assert_eq!(sigs(&base), sigs(&shifted));
        let keys: Vec<Option<&str>> = sigs(&base).into_iter().map(|(s, _)| s).collect();
        assert!(keys.contains(&Some("capability:call:println!")));
        assert!(keys.contains(&Some("capability:ast_pattern:delimiter-scanner-loop:p2")));
        assert!(keys.contains(&Some("capability:ast_pattern:delimiter-scanner-loop:p3")));
    }
}
