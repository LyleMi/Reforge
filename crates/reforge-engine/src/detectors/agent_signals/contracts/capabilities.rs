use std::collections::BTreeMap;

use crate::config::{CapabilityAstPatternConfig, CapabilityRuleConfig};
use crate::facts::{AstLiteralOccurrence, FileCapabilityAst};
use crate::model::{DetectedEvidence, RelatedLocation};

use super::{MatchTarget, compile_globs, contract_detection, format_ordinal_key, next_ordinal};

pub(super) fn evaluate_capability_rule(
    capability_ast: &[FileCapabilityAst],
    rule: &CapabilityRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let Some(owner_set) = compile_globs(&rule.owner_paths) else {
        return;
    };
    let scope_set = compile_globs(&rule.scope);
    let exempt_set = compile_globs(&rule.exempt);

    for file in capability_ast {
        if scope_set
            .as_ref()
            .is_some_and(|set| !set.is_match(&file.path))
        {
            continue;
        }
        if owner_set.is_match(&file.path)
            || exempt_set
                .as_ref()
                .is_some_and(|set| set.is_match(&file.path))
        {
            continue;
        }
        evaluate_file_capability_matches(file, rule, MatchTarget::Import, out);
        evaluate_file_capability_matches(file, rule, MatchTarget::Call, out);
        evaluate_file_capability_patterns(file, rule, out);
    }
}

fn evaluate_file_capability_matches(
    file: &FileCapabilityAst,
    rule: &CapabilityRuleConfig,
    target: MatchTarget,
    out: &mut Vec<DetectedEvidence>,
) {
    let (items, forbidden_list) = match target {
        MatchTarget::Import => (&file.imports, &rule.forbid_imports),
        MatchTarget::Call => (&file.calls, &rule.forbid_calls),
    };
    if forbidden_list.is_empty() {
        return;
    }
    let key_prefix = format!("capability:{}", target.key_segment());
    let mut ordinals = BTreeMap::<&str, usize>::new();
    for item in items {
        for forbidden in forbidden_list {
            if !target.matches(&item.text, forbidden) {
                continue;
            }
            let ord = next_ordinal(&mut ordinals, forbidden.as_str());
            out.push(contract_detection(
                &file.path,
                item.line,
                &rule.name,
                format_ordinal_key(&key_prefix, forbidden, ord),
                format!(
                    "architecture capability `{}` forbids {} `{forbidden}` in {} outside [{}]",
                    rule.name,
                    target.verb(),
                    file.path,
                    rule.owner_paths.join(", ")
                ),
                Vec::new(),
            ));
        }
    }
}

fn evaluate_file_capability_patterns(
    file: &FileCapabilityAst,
    rule: &CapabilityRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let mut ordinals = BTreeMap::<&str, usize>::new();
    for pattern in &rule.forbid_ast_patterns {
        let (kind_label, gate_ok, configured, observed, min_required, noun) = match pattern {
            CapabilityAstPatternConfig::DelimiterScannerLoop {
                literals,
                min_literals,
            } => (
                "delimiter-scanner-loop",
                file.has_loop,
                literals.as_slice(),
                file.pattern_literals.as_slice(),
                *min_literals,
                "literals",
            ),
            CapabilityAstPatternConfig::LinePrefixParser {
                prefixes,
                min_prefixes,
            } => (
                "line-prefix-parser",
                file.has_line_iteration,
                prefixes.as_slice(),
                file.prefix_literals.as_slice(),
                *min_prefixes,
                "prefixes",
            ),
            CapabilityAstPatternConfig::UntypedKeyAccess { keys, min_keys } => (
                "untyped-key-access",
                file.has_untyped_lookup,
                keys.as_slice(),
                file.key_literals.as_slice(),
                *min_keys,
                "keys",
            ),
        };
        if !gate_ok {
            continue;
        }
        let matched = matched_distinct_literals(configured, observed);
        if matched.len() < min_required {
            continue;
        }
        let primary_line = matched.values().copied().min().unwrap_or(1);
        let ord = next_ordinal(&mut ordinals, kind_label);
        let sample = matched
            .keys()
            .take(6)
            .map(|value| format!("{value:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let related = matched
            .iter()
            .take(6)
            .enumerate()
            .map(|(index, (literal, line))| RelatedLocation {
                path: file.path.clone(),
                line: *line,
                name: Some(format!("{literal:?}")),
                entity_key: Some(format!(
                    "capability:{}:{kind_label}:{}:#{}",
                    rule.name,
                    file.path,
                    index + 1
                )),
            })
            .collect();
        out.push(contract_detection(
            &file.path,
            primary_line,
            &rule.name,
            format_ordinal_key("capability:ast_pattern", kind_label, ord),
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
    use crate::facts::extract_workspace_facts;
    use crate::index::{SourceFile, parse_source_files};
    use crate::model::{DetectedSubject, Rule};

    #[test]
    fn capability_contract_flags_non_owner_and_exempts_owner_and_keeps_anchors_line_invariant() {
        let arch = ArchitectureConfig {
            capabilities: vec![CapabilityRuleConfig {
                name: "syntax-parsing".into(),
                owner_paths: vec!["src/lang/**".into()],
                scope: Vec::new(),
                exempt: vec!["src/legacy/**".into()],
                forbid_imports: vec!["tree_sitter".into()],
                forbid_calls: vec!["raw_lex".into()],
                forbid_ast_patterns: vec![
                    CapabilityAstPatternConfig::DelimiterScannerLoop {
                        literals: vec!["\"".into(), "'".into(), "`".into(), "\\".into()],
                        min_literals: 4,
                    },
                    CapabilityAstPatternConfig::LinePrefixParser {
                        prefixes: vec!["use ".into(), "mod ".into(), "fn ".into()],
                        min_prefixes: 3,
                    },
                ],
            }],
            ..ArchitectureConfig::default()
        };

        let make_sources = |prefix: &str| {
            vec![
                SourceFile::new(
                    "src/lang/parser.rs",
                    &format!(
                        "{prefix}use tree_sitter::Parser;\nfn ok(s: &str) {{ for l in s.lines() {{ if l.starts_with(\"use \") || l.starts_with(\"mod \") || l.starts_with(\"fn \") {{ raw_lex(); }} }} }}\n"
                    ),
                ),
                SourceFile::new(
                    "src/legacy/compat.rs",
                    &format!("{prefix}use tree_sitter::Parser;\nfn skip() {{ raw_lex(); }}\n"),
                ),
                SourceFile::new(
                    "src/feature/bypass.rs",
                    &format!(
                        "{prefix}use tree_sitter::Parser;\nfn bad(s: &str) {{\n  for l in s.lines() {{\n    if l.starts_with(\"use \") || l.starts_with(\"mod \") || l.starts_with(\"fn \") {{\n      for ch in l.chars() {{\n        if matches!(ch, '\"' | '\\'' | '`' | '\\\\') {{ raw_lex(); }}\n      }}\n    }}\n  }}\n}}\n"
                    ),
                ),
            ]
        };

        let run = |prefix: &str| {
            let sources = make_sources(prefix);
            let parsed = parse_source_files(&sources).unwrap();
            let facts = extract_workspace_facts(Path::new("."), &parsed, &sources);
            scan_agent_signals(&facts, &arch, |rule| rule == Rule::ArchitectureContract)
        };

        let base = run("");
        let shifted = run("// comment 1\n// comment 2\n// comment 3\n");

        assert_eq!(
            base.len(),
            4,
            "expected import+call+2 ast patterns: {base:#?}"
        );
        assert!(base.iter().all(|d| d.path == "src/feature/bypass.rs"));

        let sigs = |dets: &[crate::model::DetectedEvidence]| -> Vec<(String, Vec<Option<String>>)> {
            dets.iter()
                .map(|d| {
                    let sig = match &d.subject {
                        DetectedSubject::Symbol {
                            declaration_kind,
                            name,
                            signature,
                        } => format!(
                            "{declaration_kind}:{name}:{}",
                            signature.as_deref().unwrap_or("")
                        ),
                        other => format!("{other:?}"),
                    };
                    let keys = d
                        .related_locations
                        .iter()
                        .map(|loc| loc.entity_key.clone())
                        .collect();
                    (sig, keys)
                })
                .collect()
        };

        assert_eq!(sigs(&base), sigs(&shifted));
    }
}
