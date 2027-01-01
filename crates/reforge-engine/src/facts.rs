use std::collections::BTreeMap;
use std::path::Path;

use crate::index::{ParsedSourceFile, ParsedSourceOverlay, SourceFile, is_test_path};
use crate::pathing::{parent_dir, relative_path};

mod capability_ast;
mod context;
mod gaming;

pub(crate) use capability_ast::{AstLiteralOccurrence, FileCapabilityAst};
pub(crate) use context::{AstSymbolOccurrence, FileContext, FileLayerFacts};
pub(crate) use gaming::GamingFinding;

/// Controls which AST fact families `extract_workspace_facts` computes so
/// disabled rules never pay for unnecessary AST walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FactExtractionPlan {
    pub(crate) architecture: bool,
    pub(crate) gaming: bool,
}

impl FactExtractionPlan {
    #[cfg(test)]
    pub(crate) const fn all() -> Self {
        Self {
            architecture: true,
            gaming: true,
        }
    }
}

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
    partial_parsed_sources: &[ParsedSourceFile],
    sources: &[SourceFile],
    plan: FactExtractionPlan,
) -> WorkspaceFacts {
    let mut facts = WorkspaceFacts::default();
    if !plan.architecture && !plan.gaming {
        return facts;
    }

    let overlay = ParsedSourceOverlay::build(
        parsed_sources,
        partial_parsed_sources,
        sources,
        |source| relative_path(root, &source.display_path),
        |_source, rel| plan.architecture || !is_test_path(Path::new(rel)),
    );

    let mut package_identifier_counts =
        BTreeMap::<(crate::lang::LanguageFamily, String), BTreeMap<String, usize>>::new();
    let mut file_identifier_counts = BTreeMap::<String, BTreeMap<String, usize>>::new();
    let mut gaming_paths: Vec<String> = Vec::new();

    for source in sources {
        let rel = relative_path(root, &source.display_path);
        let is_test = is_test_path(Path::new(&rel));
        if !plan.architecture && is_test {
            continue;
        }
        let parsed = overlay.get(&rel);

        if plan.architecture {
            match (parsed, is_test) {
                (Some(parsed), false) => {
                    let (layer_facts, cap_ast) =
                        capability_ast::extract_file_architecture_facts(&rel, parsed);
                    facts.layer_facts.insert(rel.clone(), layer_facts);
                    facts.capability_ast.push(cap_ast);
                }
                (parsed, _) => {
                    facts
                        .layer_facts
                        .insert(rel.clone(), context::extract_file_layer_facts(parsed));
                }
            }
        }

        if !plan.gaming || is_test {
            continue;
        }

        let Some(parsed_file) = parsed.filter(|p| {
            p.family
                .spec()
                .capabilities
                .contains(crate::lang::LanguageCapability::AntiGaming)
        }) else {
            continue;
        };

        let ctx = FileContext::new(&rel, source, Some(parsed_file));
        let mut per_file_counts = BTreeMap::new();
        for code_line in &ctx.code_lines {
            context::tokenize_identifiers(code_line, &mut per_file_counts);
        }
        if matches!(
            parsed_file.family,
            crate::lang::LanguageFamily::Go | crate::lang::LanguageFamily::Java
        ) {
            let dir = parent_dir(&rel).to_string();
            let pkg_counts = package_identifier_counts
                .entry((parsed_file.family, dir))
                .or_default();
            for (ident, count) in &per_file_counts {
                *pkg_counts.entry(ident.clone()).or_insert(0) += *count;
            }
        }
        file_identifier_counts.insert(rel.clone(), per_file_counts);

        gaming::extract_file_gaming(&ctx, &mut facts.gaming);
        gaming_paths.push(rel);
    }

    if plan.gaming {
        let gaming_files: Vec<(&str, &ParsedSourceFile)> = gaming_paths
            .iter()
            .filter_map(|rel| overlay.get(rel).map(|parsed| (rel.as_str(), parsed)))
            .collect();
        gaming::extract_trivial_wrappers(
            &gaming_files,
            &package_identifier_counts,
            &file_identifier_counts,
            &mut facts.gaming,
        );
    }

    facts
}

#[cfg(test)]
mod gaming_tests;
