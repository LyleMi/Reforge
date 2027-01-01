use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{
    COLLECTION_NODE_KINDS, IDENTIFIER_KIND, LOOP_NODE_KINDS, LanguageSpec, PATTERN_MATCH_KINDS,
    SUBSCRIPT_KINDS, call_arguments_node, child_by_kind, decode_ast_string_or_char_literal,
    is_char_literal_kind, is_comment_node_kind, is_static_string_node_kind, terminal_callee_name,
    unwrap_argument_wrapper,
};

use super::context::{AstImportCallVisitor, FileLayerFacts, walk_ast_imports_and_calls};

const COMPARISON_KINDS: &[&str] = &[
    "binary_expression",
    "comparison_operator",
    "equality_expression",
];

const LINE_ITER_CALLEES: &[&str] = &[
    "lines",
    "splitlines",
    "split_lines",
    "read_lines",
    "readlines",
    "each_line",
];

const PREFIX_CALLEES: &[&str] = &[
    "starts_with",
    "strip_prefix",
    "startsWith",
    "StartsWith",
    "startswith",
    "HasPrefix",
    "trim_start_matches",
];

const EXTRA_PATTERN_CALLEES: &[&str] = &[
    "ends_with",
    "strip_suffix",
    "endsWith",
    "EndsWith",
    "endswith",
    "HasSuffix",
    "contains",
    "Contains",
];

const LOOKUP_CALLEES: &[&str] = &[
    "get",
    "get_mut",
    "contains_key",
    "ContainsKey",
    "TryGetValue",
    "GetProperty",
    "GetString",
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

const AMBIGUOUS_LOOKUPS: &[&str] = &["get", "get_mut", "remove", "fetch"];

fn is_collection_kind(kind: &str) -> bool {
    COLLECTION_NODE_KINDS.contains(&kind) || kind == "initializer_expression"
}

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

/// Capability AST facts scoped to a single top-level callable (or file root)
/// so unrelated functions in the same file never cross-pollinate.
#[derive(Debug, Clone, Default)]
pub(crate) struct CapabilityScopeFacts {
    pub(crate) has_loop: bool,
    pub(crate) has_line_iteration: bool,
    pub(crate) has_untyped_lookup: bool,
    pub(crate) pattern_literals: Vec<AstLiteralOccurrence>,
    pub(crate) prefix_literals: Vec<AstLiteralOccurrence>,
    pub(crate) key_literals: Vec<AstLiteralOccurrence>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FileCapabilityAst {
    pub(crate) path: String,
    pub(crate) imports: Vec<AstSymbolOccurrence>,
    pub(crate) calls: Vec<AstSymbolOccurrence>,
    pub(crate) scopes: Vec<CapabilityScopeFacts>,
}

/// Extract architecture layer facts (including inline tests) and capability AST
/// facts (skipping inline tests) in a single Tree-sitter walk.
pub(crate) fn extract_file_architecture_facts(
    rel_path: &str,
    parsed: &ParsedSourceFile,
) -> (FileLayerFacts, FileCapabilityAst) {
    let mut state = ExtractorState {
        source: parsed.file.source.as_ref(),
        spec: parsed.family.spec(),
        layer_facts: FileLayerFacts::default(),
        out: FileCapabilityAst {
            path: rel_path.to_string(),
            ..FileCapabilityAst::default()
        },
        root_scope: ScopeAcc::default(),
        active_callable: None,
        active_binding: None,
        completed: Vec::new(),
        top_level_collections: BTreeMap::new(),
    };
    walk_ast_imports_and_calls(parsed, &mut state);
    state.finalize()
}

#[derive(Default)]
struct ScopeAcc<'a> {
    facts: CapabilityScopeFacts,
    has_prefix_call: bool,
    collection_lits: Vec<AstLiteralOccurrence>,
    comparison_lits: Vec<AstLiteralOccurrence>,
    referenced_idents: BTreeSet<&'a str>,
}

impl<'a> ScopeAcc<'a> {
    fn finalize(
        mut self,
        top_level: &BTreeMap<&'a str, Vec<AstLiteralOccurrence>>,
    ) -> Option<CapabilityScopeFacts> {
        if !(self.facts.has_loop || self.facts.has_line_iteration || self.facts.has_untyped_lookup)
        {
            return None;
        }
        for ident in &self.referenced_idents {
            if let Some(lits) = top_level.get(ident) {
                self.collection_lits.extend(lits.iter().cloned());
            }
        }
        if self.facts.has_loop {
            self.facts
                .pattern_literals
                .extend(self.collection_lits.iter().cloned());
        }
        if self.has_prefix_call {
            self.facts
                .prefix_literals
                .extend(self.collection_lits.iter().cloned());
            self.facts
                .prefix_literals
                .extend(self.comparison_lits.iter().cloned());
        }
        if self.facts.has_untyped_lookup {
            self.facts.key_literals.extend(self.collection_lits);
            self.facts.key_literals.extend(self.comparison_lits);
        }
        Some(self.facts)
    }
}

struct ExtractorState<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    layer_facts: FileLayerFacts,
    out: FileCapabilityAst,
    root_scope: ScopeAcc<'a>,
    active_callable: Option<(usize, ScopeAcc<'a>)>,
    active_binding: Option<usize>,
    completed: Vec<ScopeAcc<'a>>,
    top_level_collections: BTreeMap<&'a str, Vec<AstLiteralOccurrence>>,
}

impl<'a> ExtractorState<'a> {
    fn scope_mut(&mut self) -> &mut ScopeAcc<'a> {
        match &mut self.active_callable {
            Some((_, scope)) => scope,
            None => &mut self.root_scope,
        }
    }
}

impl AstImportCallVisitor for ExtractorState<'_> {
    fn on_import(&mut self, line: usize, text: String, in_inline_test: bool) {
        if !in_inline_test {
            self.out.imports.push(AstSymbolOccurrence {
                text: text.clone(),
                line,
            });
        }
        self.layer_facts.imports.push((line, text));
    }

    fn on_call(&mut self, node: Node<'_>, line: usize, callee: String, in_inline_test: bool) {
        self.layer_facts.calls.push((line, callee.clone()));
        if in_inline_test {
            return;
        }
        let terminal = terminal_callee_name(&callee).to_string();
        self.out
            .calls
            .push(AstSymbolOccurrence { text: callee, line });
        if node.kind() == "macro_invocation" {
            if terminal == "matches" {
                let mut found = Vec::new();
                self.collect_lits(node, usize::MAX, &mut found);
                self.push_pattern_and_comparison(found);
            }
            return;
        }
        if LINE_ITER_CALLEES.contains(&terminal.as_str())
            || (matches!(terminal.as_str(), "split" | "Split") && self.args_have_newline(node))
        {
            self.scope_mut().facts.has_line_iteration = true;
        }
        self.record_call_literals(node, &terminal);
    }

    fn on_node(&mut self, node: Node<'_>, in_inline_test: bool) {
        if in_inline_test {
            return;
        }
        let kind = node.kind();
        if self.active_callable.is_none() && self.spec.callable_kinds.contains(&kind) {
            self.active_callable = Some((node.id(), ScopeAcc::default()));
        }
        if self.active_callable.is_none()
            && self.active_binding.is_none()
            && self.record_top_level_binding(node, kind)
        {
            self.active_binding = Some(node.id());
        }
        if self.active_binding.is_none() || self.active_callable.is_some() {
            if kind == IDENTIFIER_KIND
                && let Some(ident) = node_text(node, self.source)
            {
                self.scope_mut().referenced_idents.insert(ident);
            }
            if is_collection_kind(kind) {
                let mut lits = Vec::new();
                self.collect_collection_lits(node, &mut lits);
                self.scope_mut().collection_lits.extend(lits);
            }
        }
        if LOOP_NODE_KINDS.contains(&kind) {
            self.scope_mut().facts.has_loop = true;
        }
        if PATTERN_MATCH_KINDS.contains(&kind) {
            let mut lits = Vec::new();
            self.collect_pattern_lits(node, &mut lits);
            self.push_pattern_and_comparison(lits);
        } else if COMPARISON_KINDS.contains(&kind) && is_equality_comparison(node, self.source) {
            let mut lits = Vec::new();
            let mut c = node.walk();
            for child in node.named_children(&mut c) {
                self.collect_lits(child, 3, &mut lits);
            }
            self.push_pattern_and_comparison(lits);
        }
        if SUBSCRIPT_KINDS.contains(&kind)
            && let Some(idx) = node
                .child_by_field_name("index")
                .or_else(|| node.child_by_field_name("subscript"))
                .or_else(|| node.named_child(1))
        {
            let mut lits = Vec::new();
            self.collect_lits(idx, 2, &mut lits);
            if !lits.is_empty() {
                let scope = self.scope_mut();
                scope.facts.has_untyped_lookup = true;
                scope.facts.key_literals.extend(lits);
            }
        }
    }

    fn on_node_exit(&mut self, node: Node<'_>, in_inline_test: bool) {
        if in_inline_test {
            return;
        }
        if self.active_binding == Some(node.id()) {
            self.active_binding = None;
        }
        if self
            .active_callable
            .as_ref()
            .is_some_and(|(id, _)| *id == node.id())
            && let Some((_, scope)) = self.active_callable.take()
        {
            self.completed.push(scope);
        }
    }
}

impl ExtractorState<'_> {
    fn finalize(mut self) -> (FileLayerFacts, FileCapabilityAst) {
        if let Some((_, scope)) = self.active_callable.take() {
            self.completed.push(scope);
        }
        for scope in std::iter::once(self.root_scope).chain(self.completed) {
            if let Some(facts) = scope.finalize(&self.top_level_collections) {
                self.out.scopes.push(facts);
            }
        }
        (self.layer_facts, self.out)
    }

    fn push_pattern_and_comparison(&mut self, lits: Vec<AstLiteralOccurrence>) {
        let scope = self.scope_mut();
        scope.facts.pattern_literals.extend(lits.iter().cloned());
        scope.comparison_lits.extend(lits);
    }

    fn record_top_level_binding(&mut self, node: Node<'_>, kind: &str) -> bool {
        if !matches!(
            kind,
            "const_item"
                | "static_item"
                | "variable_declarator"
                | "const_spec"
                | "var_spec"
                | "assignment"
        ) {
            return false;
        }
        let Some(name_node) = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("left"))
            .or_else(|| child_by_kind(node, IDENTIFIER_KIND))
            .filter(|n| n.kind() == IDENTIFIER_KIND)
        else {
            return false;
        };
        let Some(name) = node_text(name_node, self.source) else {
            return false;
        };
        let Some(value_node) = node
            .child_by_field_name("value")
            .or_else(|| node.child_by_field_name("right"))
            .or_else(|| child_by_kind(node, "equals_value_clause"))
            .or_else(|| {
                let mut c = node.walk();
                node.named_children(&mut c)
                    .find(|ch| ch.id() != name_node.id() && !is_comment_node_kind(ch.kind()))
            })
        else {
            return false;
        };
        let mut lits = Vec::new();
        self.collect_direct_collection_lits(value_node, 3, &mut lits);
        if lits.is_empty() {
            return false;
        }
        self.top_level_collections
            .entry(name)
            .or_default()
            .extend(lits);
        true
    }

    fn collect_direct_collection_lits(
        &self,
        node: Node<'_>,
        depth: usize,
        out: &mut Vec<AstLiteralOccurrence>,
    ) {
        let kind = node.kind();
        if self.spec.callable_kinds.contains(&kind)
            || matches!(
                kind,
                "closure_expression" | "lambda" | "lambda_expression" | "func_literal"
            )
        {
            return;
        }
        if is_collection_kind(kind) {
            self.collect_collection_lits(node, out);
        } else if depth > 0 {
            let mut c = node.walk();
            for child in node.named_children(&mut c) {
                self.collect_direct_collection_lits(child, depth - 1, out);
            }
        }
    }

    fn collect_collection_lits(&self, node: Node<'_>, out: &mut Vec<AstLiteralOccurrence>) {
        let mut c = node.walk();
        for child in node.named_children(&mut c) {
            if let Some(value) = self.extract_literal(child) {
                out.push(AstLiteralOccurrence {
                    value,
                    line: child.start_position().row + 1,
                });
            } else if matches!(
                child.kind(),
                "literal_element" | "collection_element" | "expression_element"
            ) {
                self.collect_collection_lits(child, out);
            }
        }
    }

    fn record_call_literals(&mut self, node: Node<'_>, terminal: &str) {
        let is_prefix = PREFIX_CALLEES.contains(&terminal);
        let is_pattern = (is_prefix && terminal != "trim_start_matches")
            || EXTRA_PATTERN_CALLEES.contains(&terminal);
        let is_lookup = LOOKUP_CALLEES.contains(&terminal);
        if is_prefix {
            self.scope_mut().has_prefix_call = true;
        }
        if !(is_prefix || is_pattern || is_lookup) {
            return;
        }
        let args_node = call_arguments_node(node);
        let mut lits = Vec::new();
        if let Some(args) = args_node {
            self.collect_lits(args, 3, &mut lits);
        }
        let untyped = is_lookup && self.is_untyped_lookup(terminal, args_node, &lits);
        let scope = self.scope_mut();
        scope.facts.has_untyped_lookup |= untyped;
        if is_pattern {
            scope.facts.pattern_literals.extend(lits.iter().cloned());
        }
        if is_prefix {
            scope.facts.prefix_literals.extend(lits.iter().cloned());
        }
        if untyped {
            scope.facts.key_literals.extend(lits);
        }
    }

    fn is_untyped_lookup(
        &self,
        terminal: &str,
        args_node: Option<Node<'_>>,
        lits: &[AstLiteralOccurrence],
    ) -> bool {
        if !lits.is_empty() {
            return true;
        }
        let Some(args) = args_node else {
            return !AMBIGUOUS_LOOKUPS.contains(&terminal);
        };
        let mut c = args.walk();
        let arg_nodes: Vec<_> = args
            .named_children(&mut c)
            .filter(|ch| !is_comment_node_kind(ch.kind()))
            .collect();
        if arg_nodes.is_empty() {
            return !AMBIGUOUS_LOOKUPS.contains(&terminal);
        }
        !arg_nodes
            .iter()
            .all(|arg| is_numeric_or_range(*arg, self.source))
    }

    fn args_have_newline(&self, node: Node<'_>) -> bool {
        let Some(args) = call_arguments_node(node) else {
            return false;
        };
        let mut lits = Vec::new();
        self.collect_lits(args, 2, &mut lits);
        lits.iter().any(|l| l.value == "\n" || l.value == "\r\n")
    }

    fn collect_pattern_lits(&self, node: Node<'_>, out: &mut Vec<AstLiteralOccurrence>) {
        let mut c = node.walk();
        match node.kind() {
            "switch_block_statement_group" => {
                for ch in node.named_children(&mut c) {
                    if ch.kind() == "switch_label" {
                        self.collect_lits(ch, usize::MAX, out);
                    }
                }
            }
            "switch_section" => {
                let mut in_case = false;
                for ch in node.children(&mut c) {
                    if !ch.is_named() {
                        if ch.kind() == "case" {
                            in_case = true;
                        } else if ch.kind() == ":" {
                            in_case = false;
                        }
                    } else if in_case || ch.kind().ends_with("switch_label") {
                        self.collect_lits(ch, usize::MAX, out);
                    }
                }
            }
            _ => {
                for ch in node.children(&mut c) {
                    if !ch.is_named() && matches!(ch.kind(), ":" | "->" | "=>") {
                        break;
                    }
                    if ch.is_named() {
                        self.collect_lits(ch, usize::MAX, out);
                    }
                }
            }
        }
    }

    fn collect_lits(&self, node: Node<'_>, depth: usize, out: &mut Vec<AstLiteralOccurrence>) {
        if is_comment_node_kind(node.kind()) {
            return;
        }
        if let Some(value) = self.extract_literal(node) {
            out.push(AstLiteralOccurrence {
                value,
                line: node.start_position().row + 1,
            });
        } else if depth > 0 {
            let mut c = node.walk();
            for ch in node.named_children(&mut c) {
                self.collect_lits(ch, depth - 1, out);
            }
        }
    }

    fn extract_literal(&self, node: Node<'_>) -> Option<String> {
        let kind = node.kind();
        if (!is_static_string_node_kind(kind) && !is_char_literal_kind(kind))
            || self.spec.has_interpolation_child(node)
        {
            return None;
        }
        decode_ast_string_or_char_literal(node, self.source)
    }
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn is_numeric_or_range(mut node: Node<'_>, source: &str) -> bool {
    for _ in 0..4 {
        node = unwrap_argument_wrapper(node);
        if matches!(node.kind(), "reference_expression" | "unary_expression")
            && let Some(inner) = node
                .child_by_field_name("value")
                .or_else(|| node.child_by_field_name("argument"))
                .or_else(|| {
                    let mut c = node.walk();
                    node.named_children(&mut c)
                        .find(|ch| !is_comment_node_kind(ch.kind()))
                })
        {
            node = inner;
            continue;
        }
        break;
    }
    let kind = node.kind();
    if kind.contains("number")
        || kind.contains("integer")
        || kind.contains("float")
        || kind.contains("range")
        || matches!(kind, "int_literal" | "num_lit" | "decimal_integer_literal")
    {
        return true;
    }
    if matches!(kind, "binary_expression" | "binary_operator")
        && node_text(node, source).is_some_and(|t| t.contains(['+', '-', '*', '/', '%']))
    {
        let mut c = node.walk();
        let kids: Vec<_> = node.named_children(&mut c).collect();
        return !kids.is_empty() && kids.iter().all(|ch| is_numeric_or_range(*ch, source));
    }
    false
}

fn is_equality_comparison(node: Node<'_>, source: &str) -> bool {
    let mut c = node.walk();
    node.children(&mut c).any(|ch| {
        !ch.is_named() && matches!(node_text(ch, source), Some("==" | "!=" | "===" | "!=="))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{SourceFile, parse_source_files};

    fn lits<'a>(
        ast: &'a FileCapabilityAst,
        pick: impl Fn(&'a CapabilityScopeFacts) -> &'a [AstLiteralOccurrence],
    ) -> Vec<&'a str> {
        ast.scopes
            .iter()
            .flat_map(|s| pick(s).iter().map(|l| l.value.as_str()))
            .collect()
    }

    #[test]
    fn extracts_rust_and_multi_lang_capabilities_and_skips_tests() {
        let sources = [
            SourceFile::new(
                "src/sample.rs",
                concat!(
                    "use crate::other::helper;\nmod /* c */ ok;\n",
                    "fn parse(src: &str, entry: &Val) {\n",
                    "  let _ = entry[\"default_enabled\"]; let _ = value_at(entry, \"rules.disable\");\n",
                    "  for l in src.lines() { if l.starts_with(\"use \") || l.starts_with(\"mod \") {\n",
                    "    if matches!(l.as_bytes()[0], b'\"' | b'\\'' | b'`' | b'\\\\') { helper(); }\n",
                    "  }}\n}\n",
                    "#[test] fn t() { use crate::forbidden::dep; let _ = entry[\"test_key\"]; }\n",
                    "#[cfg(test)] mod tests { fn m() { let _ = entry[\"mod_key\"]; } }\n",
                ),
            ),
            SourceFile::new(
                "app/p.py",
                "PREFIXES = {\"use \", \"mod \"}\ndef scan(t, cfg):\n    a = cfg[\"rules.enable\"]\n    for l in t.splitlines():\n        for p in PREFIXES:\n            if l.startswith(p):\n                if l == '\\\\': util(a)\n",
            ),
            SourceFile::new(
                "src/Scan.cs",
                "class S { static readonly string[] K = { \"k1\", \"k2\" }; static readonly string[] D = [\"\\\"\", \"'\"]; int R(Dict map, string t) { foreach (var k in K) { map.ContainsKey(k); } foreach (var l in t.Split(\"\\n\")) { foreach (var d in D) { l.Contains(d); } } return 0; } }\n",
            ),
        ];
        let parsed = parse_source_files(&sources).unwrap();
        let (layers, rs) = extract_file_architecture_facts("src/sample.rs", &parsed[0]);
        assert!(layers.imports.iter().any(|(_, i)| i == "ok"));
        assert!(
            layers
                .imports
                .iter()
                .any(|(_, i)| i == "crate::forbidden::dep")
        );
        assert!(!rs.imports.iter().any(|i| i.text == "crate::forbidden::dep"));
        assert_eq!(rs.scopes.len(), 1);
        assert!(lits(&rs, |s| &s.pattern_literals).contains(&"\\"));
        assert!(lits(&rs, |s| &s.prefix_literals).contains(&"use "));
        let rs_keys = lits(&rs, |s| &s.key_literals);
        assert!(
            rs_keys.contains(&"default_enabled")
                && !rs_keys.contains(&"test_key")
                && !rs_keys.contains(&"mod_key")
        );

        let py = extract_file_architecture_facts("app/p.py", &parsed[1]).1;
        assert!(lits(&py, |s| &s.key_literals).contains(&"rules.enable"));
        assert!(lits(&py, |s| &s.prefix_literals).contains(&"use "));

        let cs = extract_file_architecture_facts("src/Scan.cs", &parsed[2]).1;
        assert!(lits(&cs, |s| &s.key_literals).contains(&"k1"));
        assert!(lits(&cs, |s| &s.pattern_literals).contains(&"'"));
    }

    #[test]
    fn switch_bodies_do_not_leak_and_scopes_isolate_consts_and_numeric_lookups() {
        let sources = [
            SourceFile::new(
                "src/Switch.cs",
                "class S { string R(string k, string[] xs) { foreach (var x in xs) { switch (k) { case \"pat_s\": return \"body_s\"; } var v = k switch { \"pat_a\" => \"body_a\", _ => \"d\" }; } return \"\"; } }\n",
            ),
            SourceFile::new(
                "src/Switch.java",
                "class S { String r(String k, String[] xs) { for (String x : xs) { switch (k) { case \"j_pat\" -> \"j_body\"; } } return \"\"; } }\n",
            ),
            SourceFile::new(
                "src/iso.rs",
                concat!(
                    "const UNUSED: &[&str] = &[\"default_enabled\", \"rules.disable\"];\n",
                    "const DELIMS: &[char] = &['\"', '\\'', '`', '\\\\'];\n",
                    "fn lookup(m: &Map<&str, i32>) { let _ = m.get(\"normal_key\"); }\n",
                    "fn loop_const(s: &str) { for ch in s.chars() { if DELIMS.contains(&ch) {} } }\n",
                    "fn numeric(xs: &[&str], v: &mut Vec<String>) { let _ = xs.get(0); let _ = v.remove(1 + 0); let _ = xs.get(0..1); let _ = [\"default_enabled\"]; }\n",
                ),
            ),
        ];
        let parsed = parse_source_files(&sources).unwrap();
        let cs = extract_file_architecture_facts("src/Switch.cs", &parsed[0]).1;
        let cs_pats = lits(&cs, |s| &s.pattern_literals);
        assert!(cs_pats.contains(&"pat_s") && cs_pats.contains(&"pat_a"));
        assert!(!cs_pats.contains(&"body_s") && !cs_pats.contains(&"body_a"));

        let java = extract_file_architecture_facts("src/Switch.java", &parsed[1]).1;
        let j_pats = lits(&java, |s| &s.pattern_literals);
        assert!(j_pats.contains(&"j_pat") && !j_pats.contains(&"j_body"));

        let rs = extract_file_architecture_facts("src/iso.rs", &parsed[2]).1;
        assert_eq!(rs.scopes.len(), 2, "{:#?}", rs.scopes);
        assert_eq!(lits(&rs, |s| &s.key_literals), vec!["normal_key"]);
        assert!(lits(&rs, |s| &s.pattern_literals).contains(&"\\"));
    }
}
