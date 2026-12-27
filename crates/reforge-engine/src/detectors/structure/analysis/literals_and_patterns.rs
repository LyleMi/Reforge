use tree_sitter::Node;

use crate::detectors::similarity::SourceFile;
use crate::lang::LanguageFamily;

use super::aggregation::normalize_pattern;
use super::{FileSignals, Occurrence, StructureSignalCollector, StructureTraversal};

impl StructureSignalCollector<'_, '_> {
    pub(in crate::detectors::structure) fn collect_literal_occurrence(&mut self, node: Node<'_>) {
        if is_literal_node(node)
            && !has_literal_ancestor(node)
            && !is_interpolated_shell_string(node, self.traversal.family)
            && !has_repeated_literal_noise_ancestor(node, self.traversal)
            && let Ok(text) = node.utf8_text(self.traversal.source.as_bytes())
            && let Some(literal) = normalize_literal(text)
        {
            self.signals
                .literals
                .push((literal, occurrence(self.file, node, None)));
        }
    }

    pub(in crate::detectors::structure) fn collect_error_occurrence(&mut self, node: Node<'_>) {
        if is_error_pattern_node(node, self.traversal)
            && let Ok(text) = node.utf8_text(self.traversal.source.as_bytes())
        {
            self.signals
                .error_patterns
                .push((normalize_pattern(text), occurrence(self.file, node, None)));
        }
    }
}

pub(in crate::detectors::structure) fn is_literal_node(node: Node<'_>) -> bool {
    let kind = node.kind();
    kind.contains("string")
        || kind.contains("number")
        || kind.contains("integer")
        || kind.contains("float")
        || matches!(kind, "raw_string_literal" | "interpreted_string_literal")
}

pub(in crate::detectors::structure) fn has_literal_ancestor(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        if is_literal_node(parent) {
            return true;
        }
        node = parent;
    }

    false
}

/// Skip shell double-quoted strings containing variable or command expansions
/// (e.g. `"$json_file"` in Bash or `"$Path"` in PowerShell), which are
/// idiomatic variable references rather than repeated static string literals.
fn is_interpolated_shell_string(node: Node<'_>, family: LanguageFamily) -> bool {
    if !matches!(family, LanguageFamily::Bash | LanguageFamily::PowerShell) {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        matches!(
            child.kind(),
            "simple_expansion"
                | "expansion"
                | "command_substitution"
                | "variable"
                | "sub_expression"
        )
    })
}

/// Filter out AST positions where repeated string tokens are structural syntax,
/// metadata, property/index keys, or pattern-match tags rather than duplicated
/// domain magic literals.
pub(in crate::detectors::structure) fn has_repeated_literal_noise_ancestor(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        let kind = parent.kind();
        if is_import_or_export_node(kind)
            || is_attribute_or_annotation_node(kind)
            || is_pattern_match_node(kind)
            || is_subscript_or_key_position(current, parent)
        {
            return true;
        }
        if traversal.family == LanguageFamily::Rust
            && kind == "macro_invocation"
            && parent
                .child_by_field_name("macro")
                .and_then(|mac| mac.utf8_text(traversal.source.as_bytes()).ok())
                .is_some_and(|name| matches!(name, "matches" | "format" | "write" | "writeln"))
        {
            return true;
        }
        current = parent;
    }

    false
}

fn is_import_or_export_node(kind: &str) -> bool {
    matches!(
        kind,
        "import_statement"
            | "import_declaration"
            | "export_statement"
            | "export_declaration"
            | "use_declaration"
    )
}

fn is_attribute_or_annotation_node(kind: &str) -> bool {
    matches!(
        kind,
        "attribute_item"
            | "inner_attribute_item"
            | "decorator"
            | "annotation"
            | "marker_annotation"
            | "attribute"
            | "attribute_list"
    )
}

fn is_pattern_match_node(kind: &str) -> bool {
    matches!(
        kind,
        "match_pattern" | "switch_case" | "case_clause" | "case_item"
    )
}

fn is_subscript_or_key_position(child: Node<'_>, parent: Node<'_>) -> bool {
    let kind = parent.kind();
    if matches!(
        kind,
        "index_expression"
            | "subscript_expression"
            | "subscript"
            | "element_access_expression"
            | "array_access"
    ) {
        return true;
    }
    if kind == "pair"
        && let Some(key) = parent.child_by_field_name("key")
        && key.id() == child.id()
    {
        return true;
    }
    false
}

pub(in crate::detectors::structure) fn normalize_literal(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(digits) = normalize_numeric_literal(trimmed) {
        return (digits.len() >= 3).then_some(digits);
    }

    let unquoted = trimmed
        .trim_start_matches(['r', 'b', 'f', 'u'])
        .trim_matches(['"', '\'', '`']);
    if unquoted.len() < 5
        || is_structural_token_literal(unquoted)
        || is_module_specifier_literal(unquoted)
    {
        None
    } else {
        Some(unquoted.to_string())
    }
}

fn normalize_numeric_literal(trimmed: &str) -> Option<String> {
    if !trimmed.as_bytes().first()?.is_ascii_digit() {
        return None;
    }
    let digits: String = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '_')
        .filter(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    let rest = trimmed
        .trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '_')
        .to_ascii_lowercase();
    let is_numeric_suffix = rest.is_empty()
        || matches!(
            rest.as_str(),
            "u8" | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "u"
                | "l"
                | "ul"
                | "ll"
                | "ull"
                | "n"
        );
    is_numeric_suffix.then_some(digits)
}

/// Principled, language-agnostic filtering of non-domain literals:
/// - Standard character-encoding / primitive type-name tokens (`utf-8`, `utf-16`, `ascii`)
/// - Plain lowercase / `snake_case` identifier tags (single token without whitespace,
///   slashes, colons, dots, dashes, or uppercase — typically JSON keys, AST node kinds,
///   enum discriminants, or unit labels).
fn is_structural_token_literal(literal: &str) -> bool {
    let trimmed = literal.trim();
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "utf-8" | "utf-16" | "utf-32" | "ascii" | "latin-1" | "iso-8859-1"
    ) {
        return true;
    }
    // Single lowercase or snake_case identifier token (e.g. `mod_item`, `schema_version`, `lines`).
    trimmed.len() <= 32
        && trimmed
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

fn is_module_specifier_literal(literal: &str) -> bool {
    let trimmed = literal.trim();
    if trimmed.contains(char::is_whitespace) {
        return false;
    }

    let looks_relative = trimmed.starts_with("./") || trimmed.starts_with("../");
    let looks_scoped_package = trimmed.starts_with('@') && trimmed.contains('/');
    let has_source_extension = [
        ".c", ".cc", ".cpp", ".cs", ".go", ".java", ".js", ".jsx", ".kt", ".py", ".rb", ".rs",
        ".ts", ".tsx",
    ]
    .iter()
    .any(|extension| trimmed.ends_with(extension));

    looks_relative || looks_scoped_package || has_source_extension
}

pub(in crate::detectors::structure) fn is_error_pattern_node(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> bool {
    let kind = node.kind();
    match traversal.family {
        LanguageFamily::JavaScriptTypeScript => kind == "catch_clause",
        LanguageFamily::Python => kind == "except_clause",
        LanguageFamily::Go if kind == "if_statement" => node
            .utf8_text(traversal.source.as_bytes())
            .ok()
            .is_some_and(|text| {
                text.contains("err") && text.contains("!=") && text.contains("nil")
            }),
        LanguageFamily::Rust => {
            kind == "match_arm"
                && node
                    .utf8_text(traversal.source.as_bytes())
                    .ok()
                    .is_some_and(|text| text.contains("Err"))
        }
        _ => false,
    }
}

pub(in crate::detectors::structure) fn collect_test_setup_patterns(
    file: &SourceFile,
    node: Node<'_>,
    signals: &mut FileSignals,
) {
    walk_file_nodes(file, node, signals, collect_test_setup_occurrence);
}

fn collect_test_setup_occurrence(
    file: &SourceFile,
    node: Node<'_>,
    signals: &mut FileSignals,
) {
    if matches!(node.kind(), "call_expression" | "call")
        && let Ok(text) = node.utf8_text(file.source.as_bytes())
    {
        let normalized = normalize_pattern(text);
        if is_setup_pattern(&normalized) {
            signals
                .test_setups
                .push((normalized, occurrence(file, node, None)));
        }
    }
}

fn walk_file_nodes(
    file: &SourceFile,
    node: Node<'_>,
    signals: &mut FileSignals,
    visit: fn(&SourceFile, Node<'_>, &mut FileSignals),
) {
    visit(file, node, signals);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_file_nodes(file, child, signals, visit);
    }
}

fn occurrence(file: &SourceFile, node: Node<'_>, name: Option<String>) -> Occurrence {
    Occurrence {
        path: file.display_path.clone(),
        line: node.start_position().row + 1,
        name,
        entity_key: None,
    }
}

fn is_setup_pattern(pattern: &str) -> bool {
    pattern.contains("setup")
        || pattern.contains("fixture")
        || pattern.contains("mock")
        || pattern.contains("fake")
        || pattern.contains("before_each")
        || pattern.contains("beforeeach")
        || pattern.contains("beforeall")
}
