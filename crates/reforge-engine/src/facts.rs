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
    sources: &[SourceFile],
    plan: FactExtractionPlan,
) -> WorkspaceFacts {
    let mut facts = WorkspaceFacts::default();
    if !plan.architecture && !plan.gaming {
        return facts;
    }

    let mut package_identifier_counts =
        BTreeMap::<(crate::lang::LanguageFamily, String), BTreeMap<String, usize>>::new();
    let mut file_identifier_counts = BTreeMap::<String, BTreeMap<String, usize>>::new();
    let mut lenient_parsed: Vec<ParsedSourceFile> = Vec::new();

    let parsed_by_path: BTreeMap<String, &ParsedSourceFile> = parsed_sources
        .iter()
        .map(|parsed| (relative_path(root, &parsed.file.display_path), parsed))
        .collect();

    for source in sources {
        let rel = relative_path(root, &source.display_path);
        let is_test = is_test_path(Path::new(&rel));
        if !plan.architecture && is_test {
            continue;
        }
        let lenient = if parsed_by_path.contains_key(&rel) {
            None
        } else {
            parse_source_file_lenient(source.clone())
        };
        let parsed = parsed_by_path.get(&rel).copied().or(lenient.as_ref());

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

        let mut per_file_counts = BTreeMap::new();
        collect_file_identifiers(source, parsed, &mut per_file_counts);
        if let Some(family) = parsed
            .map(|p| p.family)
            .or_else(|| crate::lang::spec_for_path(&source.path).map(|spec| spec.family))
            && matches!(
                family,
                crate::lang::LanguageFamily::Go | crate::lang::LanguageFamily::Java
            )
        {
            let dir = rel
                .rsplit_once('/')
                .map_or(".", |(parent, _)| parent)
                .to_string();
            let pkg_counts = package_identifier_counts.entry((family, dir)).or_default();
            for (ident, count) in &per_file_counts {
                *pkg_counts.entry(ident.clone()).or_insert(0) += *count;
            }
        }
        file_identifier_counts.insert(rel.clone(), per_file_counts);

        let needs_gaming = parsed.map(|p| p.family.spec()).is_some_and(|spec| {
            spec.capabilities
                .contains(crate::lang::LanguageCapability::AntiGaming)
        });
        if needs_gaming {
            let ctx = FileContext::new(&rel, source, parsed);
            gaming::extract_file_gaming(&ctx, &mut facts.gaming);
        }

        lenient_parsed.extend(lenient);
    }

    if plan.gaming {
        let all_parsed: Vec<&ParsedSourceFile> =
            parsed_sources.iter().chain(lenient_parsed.iter()).collect();
        gaming::extract_trivial_wrappers(
            root,
            &all_parsed,
            &package_identifier_counts,
            &file_identifier_counts,
            &mut facts.gaming,
        );
    }

    facts
}

fn collect_file_identifiers(
    source: &SourceFile,
    parsed: Option<&ParsedSourceFile>,
    counts: &mut BTreeMap<String, usize>,
) {
    if let Some(parsed) = parsed {
        context::collect_ast_identifiers(parsed, counts);
    } else {
        context::tokenize_identifiers(&source.source, counts);
    }
}

#[cfg(test)]
mod gaming_tests;
