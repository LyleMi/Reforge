use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::detectors::similarity::{ParsedSourceFile, SourceFile};
use crate::index::is_test_path;
use crate::lang::{LanguageFamily, adapter_for_path};
use crate::scan::paths::relative_path;

pub(crate) mod boundaries;
pub(crate) mod context;
pub(crate) mod gaming;
pub(crate) mod resources;
mod resources_sql;
mod rust_braces;
pub(crate) mod vocabulary;

pub(crate) use boundaries::{BoundaryEntry, BoundarySchema, CliFlagDecl, HttpMethod};
pub(crate) use context::{
    AccessMode, FileContext, ResourceAccess, ResourceKind, advance_triple_quote_line,
    contains_bounded_token, is_upper_snake_ident, strip_code_line_literals_and_comments,
    strip_code_line_literals_and_comments_for_family, strip_trailing_comment_outside_quotes,
};
pub(crate) use gaming::GamingFinding;
pub(crate) use vocabulary::{NamedConstant, VocabularySet};

#[derive(Debug, Default)]
pub(crate) struct WorkspaceFacts {
    pub(crate) vocabularies: Vec<VocabularySet>,
    pub(crate) constants: Vec<NamedConstant>,
    pub(crate) resources: Vec<ResourceAccess>,
    pub(crate) boundaries: Vec<BoundaryEntry>,
    pub(crate) cli_flags: Vec<CliFlagDecl>,
    pub(crate) schemas: Vec<BoundarySchema>,
    pub(crate) gaming: Vec<GamingFinding>,
    /// Production code-only identifier counts (string literals and comments stripped).
    pub(crate) identifier_counts: BTreeMap<String, usize>,
}

pub(crate) fn extract_workspace_facts(
    root: &Path,
    parsed_sources: &[ParsedSourceFile],
    sources: &[SourceFile],
) -> WorkspaceFacts {
    let mut facts = WorkspaceFacts::default();
    let mut wrapper_identifier_counts = BTreeMap::<String, usize>::new();

    for source in sources {
        let family = adapter_for_path(&source.path).map(|adapter| adapter.family);
        if is_test_path(&source.path) {
            let raw_lines: Vec<&str> = source.source.lines().collect();
            collect_code_identifiers_from_lines(&raw_lines, family, &mut wrapper_identifier_counts);
            continue;
        }
        let rel = relative_path(root, &source.display_path);
        let ctx = FileContext::new(&rel, source);
        collect_code_identifiers(&ctx, &mut facts.identifier_counts);
        // Include inline Rust `#[cfg(test)]` callers when counting wrapper call sites.
        let raw_lines: Vec<&str> = source.source.lines().collect();
        collect_code_identifiers_from_lines(&raw_lines, family, &mut wrapper_identifier_counts);
        resources::extract_file_resources(&ctx, &mut facts.resources);
        boundaries::extract_file_boundaries(
            &ctx,
            &mut facts.boundaries,
            &mut facts.cli_flags,
            &mut facts.schemas,
        );
        gaming::extract_file_gaming(&ctx, &mut facts.gaming);
        vocabulary::extract_file_constants(&ctx, &mut facts.constants);
    }

    let parsed_paths = parsed_sources
        .iter()
        .map(|parsed| relative_path(root, &parsed.file.display_path))
        .collect::<BTreeSet<_>>();

    for parsed in parsed_sources {
        if is_test_path(&parsed.file.path) || !supports_vocabulary_family(parsed.family) {
            continue;
        }
        let rel = relative_path(root, &parsed.file.display_path);
        vocabulary::extract_parsed_vocabularies(&rel, parsed, &mut facts.vocabularies);
    }

    for source in sources {
        let rel = relative_path(root, &source.display_path);
        let supported = adapter_for_path(&source.path)
            .is_some_and(|adapter| supports_vocabulary_family(adapter.family));
        if is_test_path(&source.path) || parsed_paths.contains(rel.as_str()) || !supported {
            continue;
        }
        let ctx = FileContext::new(&rel, source);
        vocabulary::extract_text_vocabularies(&ctx, &mut facts.vocabularies);
    }

    boundaries::enrich_boundary_effects(&mut facts.boundaries, &facts.resources);
    gaming::extract_trivial_wrappers(
        root,
        parsed_sources,
        &wrapper_identifier_counts,
        &mut facts.gaming,
    );

    facts
}

fn supports_vocabulary_family(family: LanguageFamily) -> bool {
    !matches!(family, LanguageFamily::Bash | LanguageFamily::PowerShell)
}

fn collect_code_identifiers(ctx: &FileContext<'_>, counts: &mut BTreeMap<String, usize>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    collect_code_identifiers_from_lines(&ctx.lines, family, counts);
}

fn collect_code_identifiers_from_lines(
    lines: &[&str],
    family: Option<LanguageFamily>,
    counts: &mut BTreeMap<String, usize>,
) {
    let mut in_triple_quote: Option<char> = None;
    for line in lines {
        if advance_triple_quote_line(line.trim(), family, &mut in_triple_quote) {
            continue;
        }
        let code = strip_code_line_literals_and_comments_for_family(line, family);
        tokenize_identifiers(&code, counts);
    }
}

fn tokenize_identifiers(code: &str, counts: &mut BTreeMap<String, usize>) {
    let mut token = String::new();
    for ch in code.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            token.push(ch);
        } else if !token.is_empty() {
            record_identifier(&token, counts);
            token.clear();
        }
    }
    if !token.is_empty() {
        record_identifier(&token, counts);
    }
}

fn record_identifier(token: &str, counts: &mut BTreeMap<String, usize>) {
    if token.len() < 2 || token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return;
    }
    *counts.entry(token.to_string()).or_insert(0) += 1;
}

pub(crate) fn is_cli_flag_unused(flag: &CliFlagDecl, counts: &BTreeMap<String, usize>) -> bool {
    let ident = &flag.canonical_ident;
    let camel = to_camel_case(ident);
    let pascal = to_pascal_case(ident);
    let mut total_hits = counts.get(ident).copied().unwrap_or(0);
    if camel != *ident {
        total_hits += counts.get(&camel).copied().unwrap_or(0);
    }
    if pascal != *ident && pascal != camel {
        total_hits += counts.get(&pascal).copied().unwrap_or(0);
    }
    total_hits <= flag.declaration_hits
}

fn to_camel_case(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    let mut upper_next = false;
    for ch in snake.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn to_pascal_case(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    let mut upper_next = true;
    for ch in snake.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn module_bucket(display_path: &str) -> String {
    let normalized = display_path.replace('\\', "/");
    let parts = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    match parts.len() {
        0 => ".".to_string(),
        1 | 2 => parts[0].to_string(),
        _ => format!("{}/{}", parts[0], parts[1]),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod gaming_tests;
