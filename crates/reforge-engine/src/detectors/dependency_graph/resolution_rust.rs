use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::detectors::similarity::SourceFile;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RustModuleSpecifier {
    Standard(String),
    PathOverride(String, String),
}

pub(super) fn rust_module_contexts(
    sources: &[SourceFile],
    index: &BTreeMap<PathBuf, String>,
    normalize_index_path: fn(&Path) -> PathBuf,
) -> BTreeMap<PathBuf, PathBuf> {
    let mut contexts = BTreeMap::new();
    for source in sources.iter().filter(|source| is_rust_path(&source.path)) {
        let Some(parent) = source.path.parent() else {
            continue;
        };
        let context = rust_module_directory(&source.path);
        for included in rust_include_specifiers(&source.source) {
            let included = normalize_index_path(&parent.join(included));
            if index.contains_key(&included) {
                contexts.insert(included, context.clone());
            }
        }
        for module in rust_module_specifiers(&source.source) {
            if let RustModuleSpecifier::PathOverride(name, override_path) = module {
                let target = normalize_index_path(&parent.join(override_path));
                if index.contains_key(&target) {
                    contexts.insert(target, context.join(name));
                }
            }
        }
    }
    contexts
}

fn is_rust_path(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("rs")
}

pub(super) fn rust_module_directory(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    match path.file_stem().and_then(|stem| stem.to_str()) {
        Some("main" | "lib" | "mod") | None => parent.to_path_buf(),
        Some(stem) => parent.join(stem),
    }
}

pub(super) fn rust_crate_root(
    source_path: &Path,
    index: &BTreeMap<PathBuf, String>,
    root: &Path,
    normalize_index_path: fn(&Path) -> PathBuf,
) -> PathBuf {
    let normalized = normalize_index_path(source_path);
    let mut src_fallback = None;
    for ancestor in normalized.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if index.contains_key(&ancestor.join("lib.rs"))
            || index.contains_key(&ancestor.join("main.rs"))
        {
            return ancestor.to_path_buf();
        }
        if src_fallback.is_none()
            && ancestor.file_name().and_then(|name| name.to_str()) == Some("src")
        {
            src_fallback = Some(ancestor.to_path_buf());
        }
    }
    src_fallback.unwrap_or_else(|| normalize_index_path(root))
}

pub(super) fn rust_include_specifiers(source: &str) -> Vec<String> {
    source
        .lines()
        .filter_map(|line| {
            let include = line.trim().strip_prefix("include!(")?;
            quoted_after(include)
        })
        .collect()
}

pub(super) fn rust_module_specifiers(source: &str) -> Vec<RustModuleSpecifier> {
    let mut modules = Vec::new();
    let mut path_override = None;

    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[") {
            if trimmed.starts_with("#[path") {
                path_override = quoted_after(trimmed);
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if let Some(module) = rust_external_module(trimmed) {
            modules.push(match path_override.take() {
                Some(override_path) => RustModuleSpecifier::PathOverride(module, override_path),
                None => RustModuleSpecifier::Standard(module),
            });
        } else {
            path_override = None;
        }
    }

    modules
}

fn rust_external_module(line: &str) -> Option<String> {
    let declaration = line.split_once("//").map_or(line, |(code, _)| code).trim();
    let declaration = declaration.strip_suffix(';')?.trim();
    let declaration = if let Some(rest) = declaration.strip_prefix("pub ") {
        rest
    } else if let Some(rest) = declaration.strip_prefix("pub(") {
        rest.split_once(')')?.1.trim()
    } else {
        declaration
    };
    let module = declaration.strip_prefix("mod ")?.trim();
    identifier_like(module).then(|| module.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RustToken {
    Ident(String),
    ColonColon,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Star,
    Other(char),
}

pub(super) fn rust_use_paths(source: &str) -> Vec<(usize, Vec<String>)> {
    let tokens = tokenize_rust(source);
    let mut results = Vec::new();
    let mut brace_stack: Vec<(bool, bool)> = Vec::new();
    let mut inline_mod_depth = 0usize;
    let mut cfg_test_depth = 0usize;
    let mut pending_cfg_test = false;
    let mut i = 0;

    while i < tokens.len() {
        if let Some((is_cfg_test, next)) = parse_rust_attribute(&tokens, i) {
            pending_cfg_test |= is_cfg_test;
            i = next;
            continue;
        }
        match &tokens[i] {
            RustToken::Ident(word) if word == "mod" && is_inline_mod_header(&tokens, i) => {
                let is_test = std::mem::take(&mut pending_cfg_test);
                brace_stack.push((true, is_test));
                inline_mod_depth += 1;
                if is_test {
                    cfg_test_depth += 1;
                }
                i += 3;
            }
            RustToken::LBrace => {
                let is_test = std::mem::take(&mut pending_cfg_test);
                brace_stack.push((false, is_test));
                if is_test {
                    cfg_test_depth += 1;
                }
                i += 1;
            }
            RustToken::RBrace => {
                pending_cfg_test = false;
                if let Some((is_mod, is_test)) = brace_stack.pop() {
                    if is_mod {
                        inline_mod_depth = inline_mod_depth.saturating_sub(1);
                    }
                    if is_test {
                        cfg_test_depth = cfg_test_depth.saturating_sub(1);
                    }
                }
                i += 1;
            }
            RustToken::Ident(word) if word == "use" && is_rust_use_keyword_position(&tokens, i) => {
                let skip_use = std::mem::take(&mut pending_cfg_test) || cfg_test_depth > 0;
                i += 1;
                if !skip_use {
                    let mut parser = RustUseParser {
                        tokens: &tokens,
                        cursor: &mut i,
                        prefix: Vec::new(),
                        inline_mod_depth,
                        out: &mut results,
                    };
                    parser.parse_tree();
                }
                advance_past_semicolon(&tokens, &mut i);
            }
            RustToken::Semi => {
                pending_cfg_test = false;
                i += 1;
            }
            _ => i += 1,
        }
    }

    results
}

fn parse_rust_attribute(tokens: &[RustToken], start: usize) -> Option<(bool, usize)> {
    if tokens.get(start) != Some(&RustToken::Other('#')) {
        return None;
    }
    let mut cursor = start + 1;
    if tokens.get(cursor) == Some(&RustToken::Other('!')) {
        cursor += 1;
    }
    if tokens.get(cursor) != Some(&RustToken::Other('[')) {
        return None;
    }
    let content_start = cursor + 1;
    let mut depth = 1usize;
    cursor = content_start;
    while cursor < tokens.len() && depth > 0 {
        match tokens[cursor] {
            RustToken::Other('[') => depth += 1,
            RustToken::Other(']') => depth -= 1,
            _ => {}
        }
        cursor += 1;
    }
    let content_end = cursor.saturating_sub(1);
    let is_cfg_test = is_cfg_test_attr_tokens(&tokens[content_start..content_end]);
    Some((is_cfg_test, cursor))
}

fn is_cfg_test_attr_tokens(tokens: &[RustToken]) -> bool {
    let [
        RustToken::Ident(cfg),
        RustToken::Other('('),
        rest @ ..,
        RustToken::Other(')'),
    ] = tokens
    else {
        return false;
    };
    cfg == "cfg" && contains_positive_test_predicate(rest)
}

fn contains_positive_test_predicate(tokens: &[RustToken]) -> bool {
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            RustToken::Ident(name)
                if name == "not" && tokens.get(i + 1) == Some(&RustToken::Other('(')) =>
            {
                i = skip_paren_group(tokens, i + 1);
            }
            RustToken::Ident(name) if name == "test" => {
                let prev_ident = i > 0 && matches!(tokens[i - 1], RustToken::Other('='));
                let next_assign = matches!(tokens.get(i + 1), Some(RustToken::Other('=' | '(')));
                if !prev_ident && !next_assign {
                    return true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

fn skip_paren_group(tokens: &[RustToken], open: usize) -> usize {
    let mut depth = 1usize;
    let mut i = open + 1;
    while i < tokens.len() && depth > 0 {
        match tokens[i] {
            RustToken::Other('(') => depth += 1,
            RustToken::Other(')') => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

fn is_inline_mod_header(tokens: &[RustToken], index: usize) -> bool {
    matches!(tokens.get(index + 1), Some(RustToken::Ident(_)))
        && matches!(tokens.get(index + 2), Some(RustToken::LBrace))
}

fn advance_past_semicolon(tokens: &[RustToken], cursor: &mut usize) {
    while *cursor < tokens.len() && tokens[*cursor] != RustToken::Semi {
        *cursor += 1;
    }
    if *cursor < tokens.len() {
        *cursor += 1;
    }
}

fn tokenize_rust(source: &str) -> Vec<RustToken> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if let Some(next) = skip_rust_comment_or_literal(bytes, i) {
            i = next;
            continue;
        }
        let (tok, next) = read_rust_code_token(source, bytes, i);
        tokens.push(tok);
        i = next;
    }

    tokens
}

fn skip_rust_comment_or_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let b = bytes[start];
    if b == b'/' && bytes.get(start + 1) == Some(&b'/') {
        return Some(skip_line_comment(bytes, start + 2));
    }
    if b == b'/' && bytes.get(start + 1) == Some(&b'*') {
        return Some(skip_nested_block_comment(bytes, start + 2));
    }
    if let Some(after_raw) = skip_rust_raw_string(bytes, start) {
        return Some(after_raw);
    }
    if b == b'"' {
        return Some(skip_rust_quoted_string(bytes, start));
    }
    if matches!(b, b'b' | b'c') && bytes.get(start + 1) == Some(&b'"') {
        return Some(skip_rust_quoted_string(bytes, start + 1));
    }
    if b == b'\'' {
        return Some(skip_rust_char_or_lifetime(bytes, start));
    }
    None
}

fn skip_line_comment(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_nested_block_comment(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i + 1 < bytes.len() && depth > 0 {
        if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    if depth > 0 { bytes.len() } else { i }
}

fn read_rust_code_token(source: &str, bytes: &[u8], start: usize) -> (RustToken, usize) {
    let b = bytes[start];
    if b == b':' && bytes.get(start + 1) == Some(&b':') {
        return (RustToken::ColonColon, start + 2);
    }
    if b == b'_' || b.is_ascii_alphabetic() {
        let mut end = start + 1;
        while end < bytes.len() && (bytes[end] == b'_' || bytes[end].is_ascii_alphanumeric()) {
            end += 1;
        }
        return (RustToken::Ident(source[start..end].to_string()), end);
    }
    let tok = match b {
        b'{' => RustToken::LBrace,
        b'}' => RustToken::RBrace,
        b',' => RustToken::Comma,
        b';' => RustToken::Semi,
        b'*' => RustToken::Star,
        other => RustToken::Other(other as char),
    };
    (tok, start + 1)
}

fn skip_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if matches!(bytes.get(i), Some(b'b' | b'c')) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' && raw_string_closes_here(bytes, i, hashes) {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(bytes.len())
}

fn raw_string_closes_here(bytes: &[u8], quote_pos: usize, hashes: usize) -> bool {
    (0..hashes).all(|offset| bytes.get(quote_pos + 1 + offset) == Some(&b'#'))
}

fn skip_rust_quoted_string(bytes: &[u8], quote_pos: usize) -> usize {
    let mut i = quote_pos + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_rust_char_or_lifetime(bytes: &[u8], start: usize) -> usize {
    if let Some(after_char) = skip_rust_char_literal(bytes, start) {
        return after_char;
    }
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

fn skip_rust_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    if start + 2 >= len {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        let mut i = start + 2;
        while i < len && i <= start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        return None;
    }
    let rest = std::str::from_utf8(&bytes[start + 1..]).ok()?;
    let ch = rest.chars().next()?;
    let after = start + 1 + ch.len_utf8();
    (bytes.get(after) == Some(&b'\'')).then_some(after + 1)
}

fn is_rust_use_keyword_position(tokens: &[RustToken], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    match &tokens[index - 1] {
        RustToken::Semi | RustToken::LBrace | RustToken::RBrace | RustToken::Other(']' | ')') => {
            true
        }
        RustToken::Ident(prev) => prev == "pub",
        _ => false,
    }
}

struct RustUseParser<'a> {
    tokens: &'a [RustToken],
    cursor: &'a mut usize,
    prefix: Vec<String>,
    inline_mod_depth: usize,
    out: &'a mut Vec<(usize, Vec<String>)>,
}

impl RustUseParser<'_> {
    fn parse_tree(&mut self) {
        let saved_len = self.prefix.len();
        if matches!(self.tokens.get(*self.cursor), Some(RustToken::ColonColon)) {
            *self.cursor += 1;
        }

        loop {
            match self.tokens.get(*self.cursor) {
                Some(RustToken::LBrace) => {
                    self.parse_group();
                    break;
                }
                Some(RustToken::Star) => {
                    *self.cursor += 1;
                    if !self.prefix.is_empty() {
                        self.out.push((self.inline_mod_depth, self.prefix.clone()));
                    }
                    break;
                }
                Some(RustToken::Ident(ident)) => {
                    let ident = ident.clone();
                    if !self.consume_ident(&ident) {
                        break;
                    }
                }
                _ => break,
            }
        }

        self.prefix.truncate(saved_len);
    }

    fn parse_group(&mut self) {
        *self.cursor += 1;
        while *self.cursor < self.tokens.len() && self.tokens[*self.cursor] != RustToken::RBrace {
            self.parse_tree();
            if matches!(self.tokens.get(*self.cursor), Some(RustToken::Comma)) {
                *self.cursor += 1;
            } else {
                break;
            }
        }
        if matches!(self.tokens.get(*self.cursor), Some(RustToken::RBrace)) {
            *self.cursor += 1;
        }
    }

    fn consume_ident(&mut self, ident: &str) -> bool {
        *self.cursor += 1;
        if ident == "self" && !self.prefix.is_empty() {
            self.skip_alias();
            self.out.push((self.inline_mod_depth, self.prefix.clone()));
            return false;
        }
        self.prefix.push(ident.to_string());
        if matches!(self.tokens.get(*self.cursor), Some(RustToken::ColonColon)) {
            *self.cursor += 1;
            return true;
        }
        self.skip_alias();
        self.out.push((self.inline_mod_depth, self.prefix.clone()));
        false
    }

    fn skip_alias(&mut self) {
        if matches!(self.tokens.get(*self.cursor), Some(RustToken::Ident(word)) if word == "as") {
            *self.cursor += 1;
            if matches!(self.tokens.get(*self.cursor), Some(RustToken::Ident(_))) {
                *self.cursor += 1;
            }
        }
    }
}

fn quoted_after(value: &str) -> Option<String> {
    let start = value.find(['"', '\''])?;
    let quote = value.as_bytes()[start] as char;
    let rest = &value[start + 1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

fn identifier_like(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}
