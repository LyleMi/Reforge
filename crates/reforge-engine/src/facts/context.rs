use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use tree_sitter::Node;

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::{
    LanguageFamily, LanguageSpec, blank_byte_ranges, collect_comment_nodes,
    collect_rust_inline_test_spans, comment_body, extract_call_or_creation_callee_text,
    extract_js_call_import_target, extract_normalized_import_target, is_call_node_kind,
    is_comment_node_kind, node_trimmed_text, spec_for_path, strip_comments_and_strings_in_tree,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AstSymbolOccurrence {
    pub(crate) text: String,
    pub(crate) line: usize,
    pub(crate) in_inline_test: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FileLayerFacts {
    pub(crate) imports: Vec<AstSymbolOccurrence>,
    pub(crate) calls: Vec<AstSymbolOccurrence>,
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
    pub(crate) inline_test_byte_ranges: Vec<Range<usize>>,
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
        let (lines, code_lines, inline_test_byte_ranges) =
            build_production_views(raw_text, parsed, spec);
        Self {
            path,
            parsed,
            spec,
            lines,
            code_lines,
            inline_test_byte_ranges,
        }
    }
}

pub(super) fn build_production_views<'a>(
    raw_text: &'a str,
    parsed: Option<&ParsedSourceFile>,
    spec: Option<&'static LanguageSpec>,
) -> (Vec<&'a str>, Vec<String>, Vec<Range<usize>>) {
    let mut lines: Vec<&'a str> = raw_text.lines().collect();
    let Some(parsed) = parsed else {
        let owned = lines.iter().map(|line| (*line).to_string()).collect();
        return (lines, owned, Vec::new());
    };
    let spec = spec.unwrap_or_else(|| parsed.family.spec());
    let (test_ranges, test_byte_ranges) = if parsed.family == LanguageFamily::Rust {
        collect_rust_inline_test_spans(parsed.tree.root_node(), raw_text)
    } else {
        (Vec::new(), Vec::new())
    };

    let code_text = strip_comments_and_strings_in_tree(&parsed.tree, spec, raw_text);
    let mut code_lines: Vec<String> = code_text.lines().map(str::to_string).collect();
    for range in &test_ranges {
        let end = range.end.min(lines.len());
        lines[range.start.min(end)..end].fill("");
        let code_end = range.end.min(code_lines.len());
        for line in &mut code_lines[range.start.min(code_end)..code_end] {
            line.clear();
        }
    }
    (lines, code_lines, test_byte_ranges)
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
                for child in node.named_children(&mut c) {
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
        for child in node.named_children(&mut cursor) {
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
        let text = extract_normalized_import_target(self.family, node, self.source)
            .or_else(|| node_trimmed_text(node, self.source).map(str::to_string));
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            visitor.on_import(line, text, in_inline_test);
        }
    }
}

struct LayerFactsVisitor(FileLayerFacts);

impl AstImportCallVisitor for LayerFactsVisitor {
    fn on_import(&mut self, line: usize, text: String, in_inline_test: bool) {
        self.0.imports.push(AstSymbolOccurrence {
            text,
            line,
            in_inline_test,
        });
    }

    fn on_call(&mut self, _: Node<'_>, line: usize, callee: String, in_inline_test: bool) {
        self.0.calls.push(AstSymbolOccurrence {
            text: callee,
            line,
            in_inline_test,
        });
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
    test_byte_ranges: &[Range<usize>],
) -> FileCommentMap {
    let source = parsed.file.source.as_ref();
    let mut line_comments = BTreeMap::<usize, Vec<Arc<str>>>::new();
    let mut comment_ranges = Vec::new();
    for node in collect_comment_nodes(&parsed.tree) {
        let byte_range = node.byte_range();
        comment_ranges.push(byte_range.clone());
        if test_byte_ranges
            .iter()
            .any(|range| byte_range.start >= range.start && byte_range.end <= range.end)
        {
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
