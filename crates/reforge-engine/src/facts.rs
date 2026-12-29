use std::collections::BTreeMap;
use std::path::Path;

use crate::index::{ParsedSourceFile, SourceFile, is_test_path, parse_source_file_lenient};
use crate::pathing::relative_path;

mod capability_ast;
mod context;
mod gaming;

pub(crate) use capability_ast::{AstLiteralOccurrence, FileCapabilityAst};
pub(crate) use context::{FileContext, FileLayerFacts};
pub(crate) use gaming::GamingFinding;

#[derive(Debug, Default)]
pub(crate) struct WorkspaceFacts {
    pub(crate) gaming: Vec<GamingFinding>,
    /// Tree-sitter AST facts per non-test file for `[[architecture.capabilities]]`.
    pub(crate) capability_ast: Vec<FileCapabilityAst>,
    /// AST-extracted imports and calls per file for `[[architecture.layers]]`.
    pub(crate) layer_facts: BTreeMap<String, FileLayerFacts>,
}

pub(crate) fn extract_workspace_facts(
    root: &Path,
    parsed_sources: &[ParsedSourceFile],
    sources: &[SourceFile],
) -> WorkspaceFacts {
    let mut facts = WorkspaceFacts::default();
    let mut wrapper_identifier_counts = BTreeMap::<String, usize>::new();

    let parsed_by_path: BTreeMap<String, &ParsedSourceFile> = parsed_sources
        .iter()
        .map(|parsed| (relative_path(root, &parsed.file.display_path), parsed))
        .collect();

    for source in sources {
        let rel = relative_path(root, &source.display_path);
        let fallback = if parsed_by_path.contains_key(&rel) {
            None
        } else {
            parse_source_file_lenient(source.clone())
        };
        let parsed = parsed_by_path.get(&rel).copied().or(fallback.as_ref());

        facts
            .layer_facts
            .insert(rel.clone(), context::extract_file_layer_facts(parsed));

        collect_all_identifiers(source, parsed, &mut wrapper_identifier_counts);

        if is_test_path(Path::new(&rel)) {
            continue;
        }

        let needs_gaming = parsed
            .map(|p| p.family.spec())
            .is_some_and(|spec| {
                spec.capabilities
                    .contains(crate::lang::LanguageCapability::AntiGaming)
            });
        if needs_gaming {
            let ctx = FileContext::new(&rel, source, parsed);
            gaming::extract_file_gaming(&ctx, &mut facts.gaming);
        }
    }

    for parsed in parsed_sources {
        let rel = relative_path(root, &parsed.file.display_path);
        if is_test_path(Path::new(&rel)) {
            continue;
        }
        facts
            .capability_ast
            .push(capability_ast::extract_file_capability_ast(&rel, parsed));
    }

    gaming::extract_trivial_wrappers(
        root,
        parsed_sources,
        &wrapper_identifier_counts,
        &mut facts.gaming,
    );

    facts
}

fn collect_all_identifiers(
    source: &SourceFile,
    parsed: Option<&ParsedSourceFile>,
    all_counts: &mut BTreeMap<String, usize>,
) {
    if let Some(parsed) = parsed {
        context::collect_ast_identifiers(parsed, all_counts);
    } else {
        context::tokenize_identifiers(&source.source, all_counts);
    }
}

#[cfg(test)]
mod gaming_tests;
