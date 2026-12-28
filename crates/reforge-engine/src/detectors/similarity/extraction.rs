use std::collections::{BTreeMap, HashMap};

use tree_sitter::Node;

use crate::lang::lean::{is_lean_callable_kind, lean_callable_body, lean_callable_name};
use crate::lang::{
    ARROW_FUNCTION, BODY_FIELD, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    GENERATOR_FUNCTION_DECLARATION, IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, NAME_FIELD, PROPERTY_IDENTIFIER_KIND, child_by_kind, has_ancestor_kind,
    has_rust_cfg_test_attribute, is_identifier_like_kind,
};

use super::{
    CandidateExtraction, FunctionCandidate, FunctionCategory, ParsedSourceFile, TokenId,
    TokenInterner,
};

pub(super) fn extract_candidates_from_parsed(
    file: &ParsedSourceFile,
    min_tokens: usize,
    include_test_similarity: bool,
    interner: &mut TokenInterner,
) -> Vec<FunctionCandidate> {
    let extraction = CandidateExtraction {
        source: &file.file.source,
        file: &file.file,
        family: file.family,
        min_tokens,
        include_test_similarity,
    };
    let mut candidates = Vec::new();
    collect_named_functions(file.tree.root_node(), extraction, interner, &mut candidates);
    candidates
}

fn collect_named_functions(
    node: Node<'_>,
    extraction: CandidateExtraction<'_>,
    interner: &mut TokenInterner,
    candidates: &mut Vec<FunctionCandidate>,
) {
    if should_skip_rust_test_module(node, extraction) {
        return;
    }

    if let Some((name, category, body)) = extract_function_parts(node, extraction) {
        let tokens = normalize_tokens(body, extraction.source.as_bytes(), &name, interner);
        if tokens.len() >= extraction.min_tokens {
            let token_counts = token_counts(&tokens);
            candidates.push(FunctionCandidate {
                family: extraction.family,
                category,
                name,
                path: extraction.file.display_path.clone(),
                line: node.start_position().row + 1,
                tokens,
                token_counts,
            });
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_named_functions(child, extraction, interner, candidates);
    }
}

fn extract_function_parts<'tree>(
    node: Node<'tree>,
    extraction: CandidateExtraction<'_>,
) -> Option<(String, FunctionCategory, Node<'tree>)> {
    let source = extraction.source;
    match extraction.family {
        LanguageFamily::JavaScriptTypeScript
            if matches!(node.kind(), ARROW_FUNCTION | "function_expression") =>
        {
            let (name, category) = js_expression_callable_identity(node, source)?;
            Some((name, category, node.child_by_field_name(BODY_FIELD)?))
        }
        LanguageFamily::Kotlin if node.kind() == FUNCTION_DECLARATION => {
            let name = node_name_text(node, source)?;
            let body = child_by_kind(node, "function_body")?;
            let category = if has_ancestor_kind(node, "class_declaration")
                || has_ancestor_kind(node, "object_declaration")
            {
                FunctionCategory::Method
            } else {
                FunctionCategory::Function
            };
            Some((name, category, body))
        }
        LanguageFamily::PowerShell if node.kind() == "function_statement" => {
            let name = child_by_kind(node, "function_name")?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string();
            Some((
                name,
                FunctionCategory::Function,
                child_by_kind(node, "script_block")?,
            ))
        }
        LanguageFamily::Lean if is_lean_callable_kind(node.kind()) => Some((
            lean_callable_name(node, source)?,
            FunctionCategory::Function,
            lean_callable_body(node)?,
        )),
        family => {
            let category = standard_function_category(node, family)?;
            Some((
                node_name_text(node, source)?,
                category,
                node.child_by_field_name(BODY_FIELD)?,
            ))
        }
    }
}

/// Extract named or bound JS/TS `arrow_function` and `function_expression`
/// definitions (e.g. `const fn = (...) => ...`, `const fn = function(...) {}`,
/// class field arrow methods, or object property functions), while ignoring
/// anonymous inline callbacks such as `items.map((x) => ...)`.
fn js_expression_callable_identity(
    node: Node<'_>,
    source: &str,
) -> Option<(String, FunctionCategory)> {
    if let Some(explicit) = node_name_text(node, source) {
        return Some((explicit, FunctionCategory::Function));
    }
    let parent = node.parent()?;
    match parent.kind() {
        "variable_declarator" => {
            if parent.child_by_field_name("value")?.id() != node.id() {
                return None;
            }
            let name = parent.child_by_field_name(NAME_FIELD)?;
            (name.kind() == IDENTIFIER_KIND)
                .then(|| name.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()
                .map(|ident| (ident, FunctionCategory::Function))
        }
        "public_field_definition" | "field_definition" => {
            if parent.child_by_field_name("value")?.id() != node.id() {
                return None;
            }
            let name = parent.child_by_field_name(NAME_FIELD)?;
            name.utf8_text(source.as_bytes())
                .ok()
                .map(|ident| (ident.to_string(), FunctionCategory::Method))
        }
        "pair" => {
            if parent.child_by_field_name("value")?.id() != node.id() {
                return None;
            }
            let key = parent.child_by_field_name("key")?;
            matches!(key.kind(), PROPERTY_IDENTIFIER_KIND | IDENTIFIER_KIND)
                .then(|| key.utf8_text(source.as_bytes()).ok().map(str::to_string))
                .flatten()
                .map(|ident| (ident, FunctionCategory::Function))
        }
        _ => None,
    }
}

fn standard_function_category(node: Node<'_>, family: LanguageFamily) -> Option<FunctionCategory> {
    let kind = node.kind();
    match (family, kind) {
        (LanguageFamily::Rust, FUNCTION_ITEM) => Some(if has_ancestor_kind(node, "impl_item") {
            FunctionCategory::Method
        } else {
            FunctionCategory::Function
        }),
        (LanguageFamily::JavaScriptTypeScript, METHOD_DEFINITION)
        | (LanguageFamily::Go | LanguageFamily::Php | LanguageFamily::Java, METHOD_DECLARATION)
        | (
            LanguageFamily::CSharp,
            METHOD_DECLARATION | "constructor_declaration" | "local_function_statement",
        )
        | (LanguageFamily::Ruby, "method" | "singleton_method") => Some(FunctionCategory::Method),
        (LanguageFamily::Python, FUNCTION_DEFINITION) => Some(if is_python_class_method(node) {
            FunctionCategory::Method
        } else {
            FunctionCategory::Function
        }),
        (
            LanguageFamily::JavaScriptTypeScript,
            FUNCTION_DECLARATION | GENERATOR_FUNCTION_DECLARATION,
        )
        | (LanguageFamily::Php | LanguageFamily::Bash, FUNCTION_DEFINITION)
        | (LanguageFamily::Go, FUNCTION_DECLARATION) => Some(FunctionCategory::Function),
        _ => None,
    }
}

fn is_python_class_method(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let owner = if parent.kind() == "decorated_definition" {
        parent.parent()
    } else {
        Some(parent)
    };
    owner
        .filter(|container| container.kind() == "block")
        .and_then(|block| block.parent())
        .is_some_and(|grandparent| grandparent.kind() == "class_definition")
}

fn node_name_text(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(NAME_FIELD)?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::to_string)
}

fn should_skip_rust_test_module(node: Node<'_>, extraction: CandidateExtraction<'_>) -> bool {
    extraction.family == LanguageFamily::Rust
        && !extraction.include_test_similarity
        && node.kind() == "mod_item"
        && has_rust_cfg_test_attribute(node, extraction.source)
}

struct AlphaNormalizer<'a> {
    source: &'a [u8],
    self_name: &'a str,
    interner: &'a mut TokenInterner,
    var_slots: HashMap<String, TokenId>,
    next_slot: usize,
}

impl<'a> AlphaNormalizer<'a> {
    fn intern_var(&mut self, ident: &str) -> TokenId {
        if let Some(&token_id) = self.var_slots.get(ident) {
            return token_id;
        }
        let label = format!("$v{}", self.next_slot);
        self.next_slot += 1;
        let token_id = self.interner.intern(&label);
        self.var_slots.insert(ident.to_string(), token_id);
        token_id
    }

    fn intern_callee(&mut self, ident: &str) -> TokenId {
        if ident == self.self_name {
            self.interner.intern("$self")
        } else {
            let label = format!("CALL:{ident}");
            self.interner.intern(&label)
        }
    }
}

fn normalize_tokens(
    node: Node<'_>,
    source: &[u8],
    self_name: &str,
    interner: &mut TokenInterner,
) -> Vec<TokenId> {
    let mut tokens = Vec::new();
    let mut normalizer = AlphaNormalizer {
        source,
        self_name,
        interner,
        var_slots: HashMap::new(),
        next_slot: 0,
    };
    normalize_node(node, &mut normalizer, &mut tokens);
    tokens
}

fn normalize_node(node: Node<'_>, normalizer: &mut AlphaNormalizer<'_>, tokens: &mut Vec<TokenId>) {
    let kind = node.kind();

    if is_comment_kind(kind) {
        return;
    }

    if is_string_kind(kind) {
        tokens.push(normalizer.interner.intern("STR"));
        return;
    }
    if is_number_kind(kind) {
        tokens.push(normalizer.interner.intern("NUM"));
        return;
    }
    if is_identifier_like_kind(kind) && node.child_count() == 0 {
        if let Ok(text) = node.utf8_text(normalizer.source) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let tok = if is_callee_identifier_node(node) {
                    normalizer.intern_callee(trimmed)
                } else {
                    normalizer.intern_var(trimmed)
                };
                tokens.push(tok);
                return;
            }
        }
        tokens.push(normalizer.interner.intern("ID"));
        return;
    }

    if node.child_count() == 0 {
        if node.is_named() {
            tokens.push(normalizer.interner.intern(kind));
        } else if let Ok(text) = node.utf8_text(normalizer.source)
            && !text.trim().is_empty()
        {
            tokens.push(normalizer.interner.intern(text));
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        normalize_node(child, normalizer, tokens);
    }
}

/// Returns true when `node` is the direct or member/scoped callee target of a
/// function/method/command call. Preserving callee names prevents unrelated
/// functions that share only a control-flow skeleton from scoring `1.00`.
fn is_callee_identifier_node(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "call_expression" | "call" | "function_call_expression" | "invocation_expression" => parent
            .child_by_field_name("function")
            .or_else(|| parent.child_by_field_name("method"))
            .is_some_and(|callee| callee.id() == node.id()),
        "app" => parent
            .child_by_field_name("fn")
            .is_some_and(|callee| callee.id() == node.id()),
        "method_invocation" | "member_call_expression" => parent
            .child_by_field_name("name")
            .is_some_and(|name| name.id() == node.id()),
        "command_name" => true,
        "member_expression"
        | "field_expression"
        | "attribute"
        | "selector_expression"
        | "scoped_identifier"
        | "member_access_expression"
        | "navigation_expression"
        | "proj" => {
            let is_member_leaf = parent
                .child_by_field_name("property")
                .or_else(|| parent.child_by_field_name("field"))
                .or_else(|| parent.child_by_field_name("attribute"))
                .or_else(|| parent.child_by_field_name("name"))
                .is_some_and(|leaf| leaf.id() == node.id());
            is_member_leaf && is_callee_identifier_node(parent)
        }
        _ => false,
    }
}

pub(super) fn token_counts(tokens: &[TokenId]) -> Vec<(TokenId, usize)> {
    let mut counts = BTreeMap::new();
    for token in tokens {
        *counts.entry(*token).or_insert(0) += 1;
    }
    counts.into_iter().collect()
}

fn is_comment_kind(kind: &str) -> bool {
    kind.contains("comment")
}

fn is_string_kind(kind: &str) -> bool {
    kind.contains("string")
        || matches!(
            kind,
            "raw_string_literal" | "interpreted_string_literal" | "str_lit" | "interpolated_str"
        )
}

fn is_number_kind(kind: &str) -> bool {
    kind.contains("number")
        || kind.contains("integer")
        || kind.contains("float")
        || matches!(kind, "imaginary_literal" | "num_lit" | "scientific_lit")
}
