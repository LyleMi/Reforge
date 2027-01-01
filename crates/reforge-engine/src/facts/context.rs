use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::syntax_queries::strip_comments_and_strings_in_tree;
use crate::lang::{
    LanguageFamily, LanguageSpec, blank_byte_ranges, call_arguments_node, child_by_kind,
    collect_comment_nodes, comment_body, decode_ast_string_literal, expand_rust_use_argument,
    extract_call_or_creation_callee_text, is_call_node_kind, is_char_literal_kind,
    is_comment_node_kind, is_string_literal_kind, preceding_rust_attributes, spec_for_path,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct FileLayerFacts {
    pub(crate) imports: Vec<(usize, String)>,
    pub(crate) calls: Vec<(usize, String)>,
}

/// Precomputed per-file comment lookup shared across anti-gaming extractors.
pub(crate) struct FileCommentMap {
    pub(crate) line_comments: BTreeMap<usize, Vec<Arc<str>>>,
    pub(crate) comment_only_lines: BTreeSet<usize>,
}

pub(crate) struct FileContext<'a> {
    pub(crate) path: &'a str,
    pub(crate) parsed: Option<&'a ParsedSourceFile>,
    pub(crate) spec: Option<&'static LanguageSpec>,
    pub(crate) lines: Vec<&'a str>,
    pub(crate) code_lines: Vec<String>,
}

impl<'a> FileContext<'a> {
    pub(super) fn new(
        path: &'a str,
        source: &'a SourceFile,
        parsed: Option<&'a ParsedSourceFile>,
    ) -> Self {
        let spec = parsed
            .map(|p| p.family.spec())
            .or_else(|| spec_for_path(&source.path));
        let raw_text = parsed
            .map(|p| p.file.source.as_ref())
            .unwrap_or(source.source.as_ref());
        let (lines, code_lines) = build_production_views(raw_text, parsed, spec);
        Self {
            path,
            parsed,
            spec,
            lines,
            code_lines,
        }
    }
}

pub(super) fn build_production_views<'a>(
    raw_text: &'a str,
    parsed: Option<&ParsedSourceFile>,
    spec: Option<&'static LanguageSpec>,
) -> (Vec<&'a str>, Vec<String>) {
    let mut lines: Vec<&'a str> = raw_text.lines().collect();
    let Some(parsed) = parsed else {
        let owned = lines.iter().map(|line| (*line).to_string()).collect();
        return (lines, owned);
    };
    let spec = spec.unwrap_or_else(|| parsed.family.spec());
    let mut test_ranges = Vec::new();
    if parsed.family == LanguageFamily::Rust {
        collect_inline_test_ranges(parsed.tree.root_node(), raw_text, spec, &mut test_ranges);
    }

    let code_text = strip_comments_and_strings_in_tree(&parsed.tree, raw_text);
    let mut code_lines: Vec<String> = code_text.lines().map(str::to_string).collect();
    for range in &test_ranges {
        let end = range.end.min(lines.len());
        lines[range.start.min(end)..end].fill("");
        let code_end = range.end.min(code_lines.len());
        for line in &mut code_lines[range.start.min(code_end)..code_end] {
            line.clear();
        }
    }
    (lines, code_lines)
}

fn collect_inline_test_ranges(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    ranges: &mut Vec<Range<usize>>,
) {
    if spec.is_inline_test_item(node, source) {
        let start = preceding_rust_attributes(node).fold(node.start_position().row, |acc, attr| {
            acc.min(attr.start_position().row)
        });
        ranges.push(start..(node.end_position().row + 1));
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_inline_test_ranges(child, source, spec, ranges);
    }
}

/// Walk a parsed AST to record non-test code-only identifiers into `counts`.
pub(crate) fn collect_ast_identifiers(
    parsed: &ParsedSourceFile,
    counts: &mut BTreeMap<String, usize>,
) {
    walk_ast_identifiers(
        parsed.tree.root_node(),
        parsed.file.source.as_ref(),
        parsed.family.spec(),
        counts,
    );
}

fn walk_ast_identifiers(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    counts: &mut BTreeMap<String, usize>,
) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || spec.is_inline_test_item(node, source) {
        return;
    }
    if is_string_literal_kind(kind) || is_char_literal_kind(kind) {
        if spec.can_contain_interpolation(kind) {
            walk_interpolations(node, source, spec, counts);
        }
        return;
    }
    if node.child_count() == 0 {
        if let Ok(text) = node.utf8_text(source.as_bytes()) {
            tokenize_identifiers(text, counts);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_ast_identifiers(child, source, spec, counts);
    }
}

fn walk_interpolations(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    counts: &mut BTreeMap<String, usize>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if spec.is_interpolation_node_kind(child.kind()) {
            walk_ast_identifiers(child, source, spec, counts);
        } else {
            walk_interpolations(child, source, spec, counts);
        }
    }
}

pub(crate) fn tokenize_identifiers(code: &str, counts: &mut BTreeMap<String, usize>) {
    for tok in code.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
        if !tok.is_empty() && tok != "_" && !tok.as_bytes()[0].is_ascii_digit() {
            *counts.entry(tok.to_string()).or_insert(0) += 1;
        }
    }
}

/// Visitor invoked during `walk_ast_imports_and_calls`.
pub(super) trait AstImportCallVisitor {
    fn on_import(&mut self, line: usize, text: String, in_inline_test: bool);
    fn on_call(&mut self, node: Node<'_>, line: usize, callee: String, in_inline_test: bool);
    fn on_node(&mut self, _node: Node<'_>, _in_inline_test: bool) {}
    fn on_node_exit(&mut self, _node: Node<'_>, _in_inline_test: bool) {}
}

/// Single shared Tree-sitter AST walker for imports and calls used by
/// architecture layer checks and capability AST extraction.
pub(super) fn walk_ast_imports_and_calls(
    parsed: &ParsedSourceFile,
    visitor: &mut impl AstImportCallVisitor,
) {
    ImportCallWalkContext {
        source: parsed.file.source.as_ref(),
        family: parsed.family,
        spec: parsed.family.spec(),
    }
    .walk(parsed.tree.root_node(), false, visitor);
}

struct ImportCallWalkContext<'a> {
    source: &'a str,
    family: LanguageFamily,
    spec: &'static LanguageSpec,
}

impl ImportCallWalkContext<'_> {
    fn walk(&self, node: Node<'_>, in_inline_test: bool, visitor: &mut impl AstImportCallVisitor) {
        let kind = node.kind();
        if is_comment_node_kind(kind) {
            return;
        }
        let in_inline_test = in_inline_test || self.spec.is_inline_test_item(node, self.source);
        if kind == "import_spec" || self.spec.is_ast_import_node(node) {
            // For Go grouped `import (...)`, descend so each `import_spec` keeps its own line.
            let has_specs = kind == "import_declaration" && {
                let mut c = node.walk();
                node.named_children(&mut c)
                    .any(|ch| matches!(ch.kind(), "import_spec" | "import_spec_list"))
            };
            if has_specs {
                let mut c = node.walk();
                for child in node.children(&mut c) {
                    self.walk(child, in_inline_test, visitor);
                }
            } else {
                self.emit_normalized_import(node, in_inline_test, visitor);
            }
            return;
        }

        if let Some(callee) = extract_call_or_creation_callee_text(node, self.source) {
            let line = node.start_position().row + 1;
            if self.family == LanguageFamily::JavaScriptTypeScript
                && kind != "macro_invocation"
                && is_call_node_kind(kind)
                && matches!(callee.as_str(), "require" | "import")
                && let Some(target) = extract_js_call_import_target(node, self.source)
            {
                visitor.on_import(line, target, in_inline_test);
            }
            visitor.on_call(node, line, callee, in_inline_test);
        }
        visitor.on_node(node, in_inline_test);

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.walk(child, in_inline_test, visitor);
        }
        visitor.on_node_exit(node, in_inline_test);
    }

    fn emit_normalized_import(
        &self,
        node: Node<'_>,
        in_inline_test: bool,
        visitor: &mut impl AstImportCallVisitor,
    ) {
        let line = node.start_position().row + 1;
        let text = extract_normalized_import_target(self.family, node, self.source).or_else(|| {
            node.utf8_text(self.source.as_bytes())
                .ok()
                .map(|s| s.trim().to_string())
        });
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            visitor.on_import(line, text, in_inline_test);
        }
    }
}

fn extract_normalized_import_target(
    family: LanguageFamily,
    node: Node<'_>,
    source: &str,
) -> Option<String> {
    match family {
        LanguageFamily::Rust => match node.kind() {
            "use_declaration" => {
                let entries: Vec<String> =
                    expand_rust_use_argument(node.child_by_field_name("argument")?, source)
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.join("::"))
                        .collect();
                (!entries.is_empty()).then(|| entries.join("; "))
            }
            "extern_crate_declaration" | "mod_item" => node
                .child_by_field_name("name")?
                .utf8_text(source.as_bytes())
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        },
        LanguageFamily::Python => expand_python_import(node, source),
        LanguageFamily::JavaScriptTypeScript => {
            let src = node.child_by_field_name("source").or_else(|| {
                child_by_kind(node, "import_require_clause")
                    .and_then(|c| c.child_by_field_name("source"))
            })?;
            decode_import_string(src, source)
        }
        LanguageFamily::Go => decode_import_string(node.child_by_field_name("path")?, source),
        LanguageFamily::Java => extract_java_import_target(node, source),
        LanguageFamily::CSharp => extract_csharp_using_target(node, source),
        LanguageFamily::Lean => None,
    }
}

fn decode_import_string(node: Node<'_>, source: &str) -> Option<String> {
    decode_ast_string_literal(node, source)
        .or_else(|| {
            node.utf8_text(source.as_bytes())
                .ok()
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
}

fn extract_js_call_import_target(node: Node<'_>, source: &str) -> Option<String> {
    let args = call_arguments_node(node)?;
    let mut c = args.walk();
    let first = args
        .named_children(&mut c)
        .find(|ch| !is_comment_node_kind(ch.kind()))?;
    decode_ast_string_literal(first, source).filter(|s| !s.is_empty())
}

fn extract_java_import_target(node: Node<'_>, source: &str) -> Option<String> {
    let (mut target, mut wildcard) = (None, false);
    let mut c = node.walk();
    for ch in node.named_children(&mut c) {
        if is_comment_node_kind(ch.kind()) {
            continue;
        }
        if ch.kind() == "asterisk" {
            wildcard = true;
        } else {
            let compact = compact_non_comment_text(ch, source);
            if !compact.is_empty() {
                target = Some(compact);
            }
        }
    }
    let mut path = target?;
    if wildcard {
        path.push_str(".*");
    }
    Some(path)
}

fn extract_csharp_using_target(node: Node<'_>, source: &str) -> Option<String> {
    let mut has_eq = false;
    let mut items = Vec::new();
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        if !ch.is_named() {
            has_eq |= ch.kind() == "=";
        } else if !is_comment_node_kind(ch.kind()) {
            let compact = compact_non_comment_text(ch, source);
            if !compact.is_empty() {
                items.push(compact);
            }
        }
    }
    items.into_iter().nth(usize::from(has_eq))
}

fn compact_non_comment_text(node: Node<'_>, source: &str) -> String {
    let mut out = String::new();
    collect_compact_non_comment_text(node, source, &mut out);
    out
}

fn collect_compact_non_comment_text(node: Node<'_>, source: &str, out: &mut String) {
    if is_comment_node_kind(node.kind()) {
        return;
    }
    if node.child_count() == 0 {
        if let Ok(text) = node.utf8_text(source.as_bytes()) {
            out.extend(text.chars().filter(|ch| !ch.is_whitespace()));
        }
        return;
    }
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        collect_compact_non_comment_text(ch, source, out);
    }
}

fn expand_python_import(node: Node<'_>, source: &str) -> Option<String> {
    let extract_name = |ch: Node<'_>| {
        let target = if ch.kind() == "aliased_import" {
            ch.child_by_field_name("name")?
        } else {
            ch
        };
        let compact: String = target
            .utf8_text(source.as_bytes())
            .ok()?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        (!compact.is_empty()).then_some(compact)
    };
    match node.kind() {
        "import_statement" => {
            let mut c = node.walk();
            let entries: Vec<String> = node
                .named_children(&mut c)
                .filter_map(extract_name)
                .collect();
            (!entries.is_empty()).then(|| format!("import {}", entries.join(", ")))
        }
        "import_from_statement" => {
            let module = extract_name(node.child_by_field_name("module_name")?)?;
            let sep = if module.ends_with('.') { "" } else { "." };
            let mut c = node.walk();
            let mut entries: Vec<String> = node
                .children_by_field_name("name", &mut c)
                .filter_map(extract_name)
                .map(|name| format!("{module}{sep}{name}"))
                .collect();
            if entries.is_empty() {
                entries.push(format!("{module}{sep}*"));
            }
            Some(format!("import {}", entries.join("; ")))
        }
        _ => None,
    }
}

struct LayerFactsVisitor(FileLayerFacts);

impl AstImportCallVisitor for LayerFactsVisitor {
    fn on_import(&mut self, line: usize, text: String, _: bool) {
        self.0.imports.push((line, text));
    }

    fn on_call(&mut self, _: Node<'_>, line: usize, callee: String, _: bool) {
        self.0.calls.push((line, callee));
    }
}

/// Extract AST-backed imports and call expressions for architecture layer checks.
pub(crate) fn extract_file_layer_facts(parsed: Option<&ParsedSourceFile>) -> FileLayerFacts {
    let Some(parsed) = parsed else {
        return FileLayerFacts::default();
    };
    let mut visitor = LayerFactsVisitor(FileLayerFacts::default());
    walk_ast_imports_and_calls(parsed, &mut visitor);
    visitor.0
}

/// Precompute per-line comment texts (sharing an `Arc<str>` across multiline
/// comments) and comment-only lines in a single pass.
pub(crate) fn collect_file_comments(
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
) -> FileCommentMap {
    let source = parsed.file.source.as_ref();
    let mut line_comments = BTreeMap::<usize, Vec<Arc<str>>>::new();
    let mut comment_ranges = Vec::new();
    for node in collect_comment_nodes(&parsed.tree) {
        comment_ranges.push(node.byte_range());
        if spec.is_inside_inline_test_item(node, source) {
            continue;
        }
        if let Ok(raw) = node.utf8_text(source.as_bytes()) {
            let cleaned: Arc<str> = Arc::from(comment_body(raw));
            for line in (node.start_position().row + 1)..=(node.end_position().row + 1) {
                line_comments
                    .entry(line)
                    .or_default()
                    .push(Arc::clone(&cleaned));
            }
        }
    }
    let stripped = blank_byte_ranges(source, &comment_ranges);
    let comment_only_lines = source
        .lines()
        .zip(stripped.lines())
        .enumerate()
        .filter_map(|(i, (raw, code))| {
            (!raw.trim().is_empty() && code.trim().is_empty()).then_some(i + 1)
        })
        .collect();
    FileCommentMap {
        line_comments,
        comment_only_lines,
    }
}
