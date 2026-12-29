use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    COLLECTION_NODE_KINDS, LOOP_NODE_KINDS, LanguageSpec, PATTERN_MATCH_KINDS, SUBSCRIPT_KINDS,
    call_arguments_node, decode_ast_string_or_char_literal, is_case_clause_kind,
    is_char_literal_kind, is_comment_node_kind, is_static_string_node_kind, terminal_callee_name,
};

use super::context::{AstImportCallVisitor, AstImportCallWalkOptions, walk_ast_imports_and_calls};

const COMPARISON_NODE_KINDS: &[&str] = &[
    "binary_expression",
    "comparison_operator",
    "equality_expression",
];

const LINE_ITERATION_CALLEES: &[&str] = &[
    "lines",
    "splitlines",
    "split_lines",
    "read_lines",
    "readlines",
    "each_line",
];

const PREFIX_CHECK_CALLEES: &[&str] = &[
    "starts_with",
    "strip_prefix",
    "startsWith",
    "startswith",
    "HasPrefix",
    "trim_start_matches",
];

const PATTERN_CHECK_CALLEES: &[&str] = &[
    "starts_with",
    "strip_prefix",
    "ends_with",
    "strip_suffix",
    "startsWith",
    "endsWith",
    "startswith",
    "endswith",
    "HasPrefix",
    "HasSuffix",
    "contains",
];

const LOOKUP_CALLEES: &[&str] = &[
    "get",
    "get_mut",
    "contains_key",
    "remove",
    "fetch",
    "lookup",
    "value_at",
    "str_at",
    "bool_at",
    "numeric_at",
    "string_set",
    "table_keys",
    "get_str",
    "get_bool",
    "get_int",
    "get_key",
    "getString",
    "getBoolean",
    "getInt",
    "hasOwnProperty",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AstLiteralOccurrence {
    pub(crate) value: String,
    pub(crate) line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AstSymbolOccurrence {
    pub(crate) text: String,
    pub(crate) line: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FileCapabilityAst {
    pub(crate) path: String,
    pub(crate) imports: Vec<AstSymbolOccurrence>,
    pub(crate) calls: Vec<AstSymbolOccurrence>,
    pub(crate) has_loop: bool,
    pub(crate) has_line_iteration: bool,
    pub(crate) has_untyped_lookup: bool,
    pub(crate) pattern_literals: Vec<AstLiteralOccurrence>,
    pub(crate) prefix_literals: Vec<AstLiteralOccurrence>,
    pub(crate) key_literals: Vec<AstLiteralOccurrence>,
}

pub(crate) fn extract_file_capability_ast(
    rel_path: &str,
    parsed: &ParsedSourceFile,
) -> FileCapabilityAst {
    let mut state = ExtractorState {
        source: parsed.file.source.as_ref(),
        spec: parsed.family.spec(),
        out: FileCapabilityAst {
            path: rel_path.to_string(),
            ..FileCapabilityAst::default()
        },
        has_prefix_call: false,
        collection_literals: Vec::new(),
        comparison_literals: Vec::new(),
    };

    walk_ast_imports_and_calls(
        parsed,
        AstImportCallWalkOptions {
            skip_rust_cfg_test: true,
            include_creations: true,
        },
        &mut state,
    );
    state.finalize()
}

struct ExtractorState<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    out: FileCapabilityAst,
    has_prefix_call: bool,
    collection_literals: Vec<AstLiteralOccurrence>,
    comparison_literals: Vec<AstLiteralOccurrence>,
}

impl AstImportCallVisitor for ExtractorState<'_> {
    fn on_import(&mut self, line: usize, text: String) {
        self.out.imports.push(AstSymbolOccurrence { text, line });
    }

    fn on_call(&mut self, node: Node<'_>, line: usize, callee: String) {
        let terminal = terminal_callee_name(&callee).to_string();
        self.out
            .calls
            .push(AstSymbolOccurrence { text: callee, line });
        if node.kind() == "macro_invocation" {
            if terminal == "matches" {
                let mut found = Vec::new();
                self.collect_all_literals_in_subtree(node, &mut found);
                self.out.pattern_literals.extend(found.iter().cloned());
                self.comparison_literals.extend(found);
            }
            return;
        }
        if LINE_ITERATION_CALLEES.contains(&terminal.as_str())
            || (terminal == "split" && self.call_args_contain_newline(node))
        {
            self.out.has_line_iteration = true;
        }
        self.record_call_literals(node, &terminal);
    }

    fn on_node(&mut self, node: Node<'_>) {
        let kind = node.kind();
        if LOOP_NODE_KINDS.contains(&kind) {
            self.out.has_loop = true;
        }
        self.record_pattern_or_comparison(node, kind);
        self.record_subscript_if_applicable(node, kind);
        self.record_collection_literals(node, kind);
    }
}

impl ExtractorState<'_> {
    fn finalize(mut self) -> FileCapabilityAst {
        if self.has_prefix_call {
            self.out
                .prefix_literals
                .extend(self.collection_literals.iter().cloned());
            self.out
                .prefix_literals
                .extend(self.comparison_literals.iter().cloned());
        }
        if self.out.has_untyped_lookup {
            self.out.key_literals.extend(self.collection_literals);
            self.out.key_literals.extend(self.comparison_literals);
        }
        self.out
    }

    fn record_call_literals(&mut self, node: Node<'_>, terminal: &str) {
        let is_prefix = PREFIX_CHECK_CALLEES.contains(&terminal);
        let is_pattern = PATTERN_CHECK_CALLEES.contains(&terminal);
        let is_lookup = is_lookup_callee(terminal);
        if is_prefix {
            self.has_prefix_call = true;
        }
        if is_lookup {
            self.out.has_untyped_lookup = true;
        }
        if !(is_prefix || is_pattern || is_lookup) {
            return;
        }
        let Some(args_node) = call_arguments_node(node) else {
            return;
        };
        let mut literals = Vec::new();
        self.collect_shallow_literals(args_node, 3, &mut literals);
        if is_pattern {
            self.out.pattern_literals.extend(literals.iter().cloned());
        }
        if is_prefix {
            self.out.prefix_literals.extend(literals.iter().cloned());
        }
        if is_lookup {
            self.out.key_literals.extend(literals);
        }
    }

    fn record_pattern_or_comparison(&mut self, node: Node<'_>, kind: &str) {
        if PATTERN_MATCH_KINDS.contains(&kind) {
            let mut literals = Vec::new();
            self.collect_pattern_literals(node, &mut literals);
            self.out.pattern_literals.extend(literals.iter().cloned());
            self.comparison_literals.extend(literals);
            return;
        }
        if COMPARISON_NODE_KINDS.contains(&kind) && is_equality_comparison(node, self.source) {
            let mut literals = Vec::new();
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.collect_shallow_literals(child, 3, &mut literals);
            }
            self.out.pattern_literals.extend(literals.iter().cloned());
            self.comparison_literals.extend(literals);
        }
    }

    fn record_subscript_if_applicable(&mut self, node: Node<'_>, kind: &str) {
        if !SUBSCRIPT_KINDS.contains(&kind) {
            return;
        }
        let index_node = node
            .child_by_field_name("index")
            .or_else(|| node.child_by_field_name("subscript"))
            .or_else(|| node.named_child(1));
        let Some(index_node) = index_node else {
            return;
        };
        let mut literals = Vec::new();
        self.collect_shallow_literals(index_node, 2, &mut literals);
        if !literals.is_empty() {
            self.out.has_untyped_lookup = true;
            self.out.key_literals.extend(literals);
        }
    }

    fn record_collection_literals(&mut self, node: Node<'_>, kind: &str) {
        if !COLLECTION_NODE_KINDS.contains(&kind) {
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if let Some(value) = self.extract_literal_value(child) {
                self.collection_literals.push(AstLiteralOccurrence {
                    value,
                    line: start_line(child),
                });
            }
        }
    }

    fn call_args_contain_newline(&self, node: Node<'_>) -> bool {
        let Some(args) = call_arguments_node(node) else {
            return false;
        };
        let mut literals = Vec::new();
        self.collect_shallow_literals(args, 2, &mut literals);
        literals
            .iter()
            .any(|lit| lit.value == "\n" || lit.value == "\r\n")
    }

    fn collect_pattern_literals(&self, node: Node<'_>, out: &mut Vec<AstLiteralOccurrence>) {
        if is_case_clause_kind(node.kind()) {
            if let Some(value) = node.child_by_field_name("value") {
                self.collect_all_literals_in_subtree(value, out);
                return;
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                let kind = child.kind();
                if kind != "block" && !kind.ends_with("_block") && !kind.ends_with("_statement") {
                    self.collect_shallow_literals(child, 3, out);
                }
            }
        } else {
            self.collect_all_literals_in_subtree(node, out);
        }
    }

    fn collect_all_literals_in_subtree(&self, node: Node<'_>, out: &mut Vec<AstLiteralOccurrence>) {
        if is_comment_node_kind(node.kind()) {
            return;
        }
        if let Some(value) = self.extract_literal_value(node) {
            out.push(AstLiteralOccurrence {
                value,
                line: start_line(node),
            });
            return;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.collect_all_literals_in_subtree(child, out);
        }
    }

    fn collect_shallow_literals(
        &self,
        node: Node<'_>,
        max_depth: usize,
        out: &mut Vec<AstLiteralOccurrence>,
    ) {
        if is_comment_node_kind(node.kind()) {
            return;
        }
        if let Some(value) = self.extract_literal_value(node) {
            out.push(AstLiteralOccurrence {
                value,
                line: start_line(node),
            });
            return;
        }
        if max_depth == 0 {
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.collect_shallow_literals(child, max_depth - 1, out);
        }
    }

    fn extract_literal_value(&self, node: Node<'_>) -> Option<String> {
        let kind = node.kind();
        if !is_static_string_node_kind(kind) && !is_char_literal_kind(kind) {
            return None;
        }
        if self.spec.has_interpolation_child(node) {
            return None;
        }
        decode_ast_string_or_char_literal(node, self.source)
    }
}

fn is_lookup_callee(terminal: &str) -> bool {
    LOOKUP_CALLEES.contains(&terminal) || terminal.ends_with("_at")
}

fn start_line(node: Node<'_>) -> usize {
    node.start_position().row + 1
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn is_equality_comparison(node: Node<'_>, source: &str) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named()
            && let Some(op) = node_text(child, source)
            && matches!(op, "==" | "!=" | "===" | "!==")
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{SourceFile, parse_source_files};

    #[test]
    fn extracts_rust_ast_delimiters_prefixes_keys_and_skips_cfg_test() {
        let source = SourceFile::new(
            "src/sample.rs",
            r#"
use crate::other::helper;

fn parse_it(src: &str, entry: &serde_json::Value) {
    let _a = entry["default_enabled"];
    let _b = value_at(entry, "rules.disable");
    for line in src.lines() {
        if line.starts_with("use ") || line.starts_with("mod ") || line.starts_with("fn ") {
            let b = line.as_bytes();
            if matches!(b[0], b'"' | b'\'' | b'`') || b[0] == b'\\' || line.starts_with(b"//") {
                helper();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    fn test_only() {
        let _x = entry["test_only_key"];
        let _y = "ignored_in_tests";
    }
}
"#,
        );
        let parsed = parse_source_files(&[source]).unwrap();
        let ast = extract_file_capability_ast("src/sample.rs", &parsed[0]);

        assert!(ast.has_loop);
        assert!(ast.has_line_iteration);
        assert!(ast.has_untyped_lookup);
        assert!(
            ast.imports
                .iter()
                .any(|imp| imp.text.contains("crate::other::helper"))
        );
        assert!(ast.calls.iter().any(|call| call.text == "helper"));

        let pattern_vals: Vec<&str> = ast
            .pattern_literals
            .iter()
            .map(|l| l.value.as_str())
            .collect();
        for expected in ["\"", "'", "`", "\\", "//"] {
            assert!(
                pattern_vals.contains(&expected),
                "expected pattern literal {expected:?} in {pattern_vals:?}"
            );
        }

        let prefix_vals: Vec<&str> = ast
            .prefix_literals
            .iter()
            .map(|l| l.value.as_str())
            .collect();
        for expected in ["use ", "mod ", "fn "] {
            assert!(
                prefix_vals.contains(&expected),
                "expected prefix literal {expected:?} in {prefix_vals:?}"
            );
        }

        let key_vals: Vec<&str> = ast.key_literals.iter().map(|l| l.value.as_str()).collect();
        assert!(key_vals.contains(&"default_enabled"), "{key_vals:?}");
        assert!(key_vals.contains(&"rules.disable"), "{key_vals:?}");
        assert!(
            !key_vals.contains(&"test_only_key"),
            "#[cfg(test)] mod items must be skipped: {key_vals:?}"
        );
    }

    #[test]
    fn extracts_python_and_typescript_ast_capabilities() {
        let py = SourceFile::new(
            "app/parser.py",
            r#"
import os
from pkg import util

def scan(text, cfg):
    a = cfg["rules.enable"]
    b = cfg.get("rules.disable")
    for line in text.splitlines():
        if line.startswith("import ") or line.startswith("from ") or line.startswith("def "):
            for ch in line:
                if ch == '"' or ch == "'" or ch == '\\' or ch == '{':
                    util(a, b)
"#,
        );
        let ts = SourceFile::new(
            "app/reader.ts",
            r#"
import { parse } from "./legacy";
export function scan(src: string, map: Record<string, unknown>) {
  const x = map["codebase.preset"];
  for (const line of src.split("\n")) {
    if (line.startsWith("import ") || line.startsWith("export ") || line.startsWith("class ")) {
      parse(x);
    }
  }
}
"#,
        );
        let parsed = parse_source_files(&[py, ts]).unwrap();
        let py_ast = extract_file_capability_ast("app/parser.py", &parsed[0]);
        assert!(py_ast.has_loop);
        assert!(py_ast.has_line_iteration);
        assert!(py_ast.has_untyped_lookup);
        assert!(py_ast.imports.iter().any(|i| i.text.contains("import os")));
        assert!(
            py_ast
                .key_literals
                .iter()
                .any(|k| k.value == "rules.enable")
        );
        assert!(
            py_ast
                .key_literals
                .iter()
                .any(|k| k.value == "rules.disable")
        );
        assert!(py_ast.prefix_literals.iter().any(|p| p.value == "import "));
        assert!(py_ast.pattern_literals.iter().any(|p| p.value == "\\"));

        let ts_ast = extract_file_capability_ast("app/reader.ts", &parsed[1]);
        assert!(ts_ast.has_loop);
        assert!(ts_ast.has_line_iteration);
        assert!(ts_ast.has_untyped_lookup);
        assert!(ts_ast.imports.iter().any(|i| i.text.contains("./legacy")));
        assert!(ts_ast.calls.iter().any(|c| c.text == "parse"));
        assert!(
            ts_ast
                .key_literals
                .iter()
                .any(|k| k.value == "codebase.preset")
        );
        assert!(ts_ast.prefix_literals.iter().any(|p| p.value == "export "));
    }
}
