use std::collections::BTreeMap;
use std::ops::Range;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::{
    LanguageFamily, LanguageSpec, blank_non_newlines, collect_comment_nodes, comment_body,
    extract_call_or_creation_callee_text, extract_callee_text, has_rust_cfg_test_attribute,
    is_call_node_kind, is_comment_node_kind, is_string_literal_kind, spec_for_path,
    terminal_callee_name,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct FileLayerFacts {
    pub(crate) imports: Vec<(usize, String)>,
    pub(crate) calls: Vec<(usize, String)>,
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
        let owned: Vec<String> = lines.iter().map(|line| (*line).to_string()).collect();
        return (lines, owned);
    };
    let spec = spec.unwrap_or_else(|| parsed.family.spec());
    let mut test_line_ranges = Vec::new();
    let mut comment_ranges = Vec::new();
    let mut string_ranges = Vec::new();
    collect_mask_ranges(
        parsed.tree.root_node(),
        raw_text,
        spec,
        &mut test_line_ranges,
        &mut comment_ranges,
        &mut string_ranges,
    );

    for range in &test_line_ranges {
        let end = range.end.min(lines.len());
        for line in &mut lines[range.start.min(end)..end] {
            *line = "";
        }
    }

    let mut code_bytes = raw_text.as_bytes().to_vec();
    for range in comment_ranges.iter().chain(string_ranges.iter()) {
        blank_non_newlines(&mut code_bytes, range.clone());
    }

    let code_text = String::from_utf8(code_bytes).unwrap_or_else(|_| raw_text.into());
    let mut code_lines: Vec<String> = code_text.lines().map(str::to_string).collect();

    for range in &test_line_ranges {
        blank_string_lines(&mut code_lines, range.clone());
    }

    (lines, code_lines)
}

fn blank_string_lines(lines: &mut [String], range: Range<usize>) {
    let end = range.end.min(lines.len());
    for line in &mut lines[range.start.min(end)..end] {
        line.clear();
    }
}

fn collect_mask_ranges(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    test_line_ranges: &mut Vec<Range<usize>>,
    comment_ranges: &mut Vec<Range<usize>>,
    string_ranges: &mut Vec<Range<usize>>,
) {
    if (spec.is_inline_test_module)(node, source) {
        let start_row = inline_test_start_row(node);
        let end_row = node.end_position().row + 1;
        test_line_ranges.push(start_row..end_row);
        return;
    }
    let kind = node.kind();
    if is_comment_node_kind(kind) {
        comment_ranges.push(node.byte_range());
        return;
    }
    if is_maskable_literal_kind(kind) {
        string_ranges.push(node.byte_range());
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_mask_ranges(
            child,
            source,
            spec,
            test_line_ranges,
            comment_ranges,
            string_ranges,
        );
    }
}

fn inline_test_start_row(node: Node<'_>) -> usize {
    let mut start_row = node.start_position().row;
    let mut prev = node.prev_sibling();
    while let Some(sibling) = prev {
        match sibling.kind() {
            "attribute_item" => start_row = sibling.start_position().row,
            kind if is_comment_node_kind(kind) => {}
            _ => break,
        }
        prev = sibling.prev_sibling();
    }
    start_row
}

fn is_maskable_literal_kind(kind: &str) -> bool {
    is_string_literal_kind(kind) || crate::lang::is_char_literal_kind(kind)
}

/// Walk a parsed AST to record code-only identifiers into `all_counts`.
pub(crate) fn collect_ast_identifiers(
    parsed: &ParsedSourceFile,
    all_counts: &mut BTreeMap<String, usize>,
) {
    let source = parsed.file.source.as_ref();
    walk_ast_identifiers(parsed.tree.root_node(), source, all_counts);
}

fn walk_ast_identifiers(node: Node<'_>, source: &str, all_counts: &mut BTreeMap<String, usize>) {
    let kind = node.kind();
    if is_comment_node_kind(kind) || is_maskable_literal_kind(kind) {
        return;
    }
    if node.child_count() == 0 {
        if let Ok(text) = node.utf8_text(source.as_bytes()) {
            tokenize_identifiers(text, all_counts);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_ast_identifiers(child, source, all_counts);
    }
}

pub(crate) fn tokenize_identifiers(code: &str, all_counts: &mut BTreeMap<String, usize>) {
    let mut token = String::new();
    for ch in code.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            token.push(ch);
        } else if !token.is_empty() {
            record_identifier(&token, all_counts);
            token.clear();
        }
    }
    if !token.is_empty() {
        record_identifier(&token, all_counts);
    }
}

fn record_identifier(token: &str, all_counts: &mut BTreeMap<String, usize>) {
    if token.len() < 2 || token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return;
    }
    *all_counts.entry(token.to_string()).or_insert(0) += 1;
}

/// Options controlling shared AST import+call traversal across `facts/`.
#[derive(Clone, Copy)]
pub(super) struct AstImportCallWalkOptions {
    pub(super) skip_rust_cfg_test: bool,
    pub(super) include_creations: bool,
}

/// Visitor invoked during `walk_ast_imports_and_calls`.
pub(super) trait AstImportCallVisitor {
    fn on_import(&mut self, line: usize, text: String);
    fn on_call(&mut self, node: Node<'_>, line: usize, callee: String);
    fn on_node(&mut self, _node: Node<'_>) {}
}

/// Single shared Tree-sitter AST walker for imports and calls used by both
/// `extract_file_layer_facts` and `extract_file_capability_ast`.
pub(super) fn walk_ast_imports_and_calls(
    parsed: &ParsedSourceFile,
    options: AstImportCallWalkOptions,
    visitor: &mut impl AstImportCallVisitor,
) {
    let ctx = ImportCallWalkContext {
        source: parsed.file.source.as_ref(),
        family: parsed.family,
        spec: parsed.family.spec(),
        options,
    };
    ctx.walk(parsed.tree.root_node(), visitor);
}

struct ImportCallWalkContext<'a> {
    source: &'a str,
    family: LanguageFamily,
    spec: &'static LanguageSpec,
    options: AstImportCallWalkOptions,
}

impl ImportCallWalkContext<'_> {
    fn walk(&self, node: Node<'_>, visitor: &mut impl AstImportCallVisitor) {
        let kind = node.kind();
        if is_comment_node_kind(kind) {
            return;
        }
        if self.options.skip_rust_cfg_test
            && self.family == LanguageFamily::Rust
            && self.is_rust_cfg_test_item(node, kind)
        {
            return;
        }
        if kind == "import_spec" {
            self.emit_trimmed_import(node, visitor);
            return;
        }
        if self.spec.is_ast_import_node(node) {
            // For Go grouped `import (...)`, descend so each `import_spec` keeps its own line.
            if kind == "import_declaration" && has_import_spec_descendant(node) {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    self.walk(child, visitor);
                }
                return;
            }
            self.emit_trimmed_import(node, visitor);
            return;
        }

        self.record_ast_call(node, visitor);
        visitor.on_node(node);

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.walk(child, visitor);
        }
    }

    fn is_rust_cfg_test_item(&self, node: Node<'_>, kind: &str) -> bool {
        let is_item = self.spec.is_callable_or_type_kind(kind)
            || self.spec.import_kinds.contains(&kind)
            || self.spec.rust_public_extra_kinds.contains(&kind);
        is_item && has_rust_cfg_test_attribute(node, self.source)
    }

    fn emit_trimmed_import(&self, node: Node<'_>, visitor: &mut impl AstImportCallVisitor) {
        if let Ok(text) = node.utf8_text(self.source.as_bytes()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                visitor.on_import(node.start_position().row + 1, trimmed.to_string());
            }
        }
    }

    fn record_ast_call(&self, node: Node<'_>, visitor: &mut impl AstImportCallVisitor) {
        let callee = if self.options.include_creations {
            extract_call_or_creation_callee_text(node, self.source)
        } else {
            extract_callee_text(node, self.source)
        };
        let Some(callee_text) = callee else {
            return;
        };
        let line = node.start_position().row + 1;
        let kind = node.kind();
        if kind != "macro_invocation" && is_call_node_kind(kind) {
            let terminal = terminal_callee_name(&callee_text);
            if matches!(terminal, "require" | "import")
                && let Ok(full) = node.utf8_text(self.source.as_bytes())
            {
                let trimmed = full.trim();
                if !trimmed.is_empty() {
                    visitor.on_import(line, trimmed.to_string());
                }
            }
        }
        visitor.on_call(node, line, callee_text);
    }
}

fn has_import_spec_descendant(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| matches!(child.kind(), "import_spec" | "import_spec_list"))
}

struct LayerFactsVisitor {
    out: FileLayerFacts,
}

impl AstImportCallVisitor for LayerFactsVisitor {
    fn on_import(&mut self, line: usize, text: String) {
        self.out.imports.push((line, text));
    }

    fn on_call(&mut self, _node: Node<'_>, line: usize, callee: String) {
        self.out.calls.push((line, callee));
    }
}

/// Extract AST-backed imports and call expressions for architecture layer checks.
pub(crate) fn extract_file_layer_facts(parsed: Option<&ParsedSourceFile>) -> FileLayerFacts {
    let Some(parsed) = parsed else {
        return FileLayerFacts::default();
    };
    let mut visitor = LayerFactsVisitor {
        out: FileLayerFacts::default(),
    };
    walk_ast_imports_and_calls(
        parsed,
        AstImportCallWalkOptions {
            skip_rust_cfg_test: false,
            include_creations: false,
        },
        &mut visitor,
    );
    visitor.out
}

/// Collect comment node texts keyed by 1-based start line (excluding inline Rust test modules).
pub(crate) fn collect_line_comments(
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
) -> BTreeMap<usize, Vec<String>> {
    let source = parsed.file.source.as_ref();
    let mut by_line = BTreeMap::<usize, Vec<String>>::new();
    for node in collect_comment_nodes(&parsed.tree) {
        if spec.is_inside_inline_test_module(node, source) {
            continue;
        }
        if let Ok(raw) = node.utf8_text(source.as_bytes()) {
            let start = node.start_position().row + 1;
            let end = node.end_position().row + 1;
            let cleaned = comment_body(raw);
            for line in start..=end {
                by_line.entry(line).or_default().push(cleaned.clone());
            }
        }
    }
    by_line
}
