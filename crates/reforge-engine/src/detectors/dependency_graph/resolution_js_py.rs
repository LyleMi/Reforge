use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
enum JsToken {
    Ident(String),
    Str(String),
    Punct(char),
}

pub(super) fn javascript_import_specifiers(source: &str) -> Vec<String> {
    let tokens = tokenize_javascript(source);
    let mut specifiers = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        let preceded_by_dot = i > 0 && tokens[i - 1] == JsToken::Punct('.');
        if let Some((spec, next)) = match_js_import_at(&tokens, i, preceded_by_dot) {
            specifiers.push(spec);
            i = next;
        } else {
            i += 1;
        }
    }

    specifiers
}

fn match_js_import_at(
    tokens: &[JsToken],
    index: usize,
    preceded_by_dot: bool,
) -> Option<(String, usize)> {
    if preceded_by_dot {
        return None;
    }
    let JsToken::Ident(word) = &tokens[index] else {
        return None;
    };
    match word.as_str() {
        "import" => parse_js_import(tokens, index),
        "export" => parse_js_reexport(tokens, index),
        "require" => parse_js_require(tokens, index),
        _ => None,
    }
}

fn parse_js_require(tokens: &[JsToken], index: usize) -> Option<(String, usize)> {
    let preceded_by_function = matches!(
        index.checked_sub(1).and_then(|idx| tokens.get(idx)),
        Some(JsToken::Ident(prev)) if prev == "function"
    );
    if preceded_by_function {
        return None;
    }
    if tokens.get(index + 1) == Some(&JsToken::Punct('('))
        && let Some(JsToken::Str(spec)) = tokens.get(index + 2)
        && tokens.get(index + 3) == Some(&JsToken::Punct(')'))
    {
        return Some((spec.clone(), index + 4));
    }
    None
}

fn tokenize_javascript(source: &str) -> Vec<JsToken> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if let Some(next) = skip_js_comment_or_template(bytes, i) {
            i = next;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let (lit, next) = read_js_string(source, bytes, i);
            if let Some(spec) = lit {
                tokens.push(JsToken::Str(spec));
            }
            i = next;
            continue;
        }
        let (tok, next) = read_js_ident_or_punct(source, bytes, i);
        tokens.push(tok);
        i = next;
    }

    tokens
}

fn skip_js_comment_or_template(bytes: &[u8], start: usize) -> Option<usize> {
    let b = bytes[start];
    if b == b'/' && bytes.get(start + 1) == Some(&b'/') {
        let mut i = start + 2;
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
        return Some(i);
    }
    if b == b'/' && bytes.get(start + 1) == Some(&b'*') {
        let mut i = start + 2;
        while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
            i += 1;
        }
        return Some((i + 2).min(bytes.len()));
    }
    if b == b'`' {
        let mut i = start + 1;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'`' {
                return Some(i + 1);
            }
            i += 1;
        }
        return Some(bytes.len());
    }
    None
}

fn read_js_string(source: &str, bytes: &[u8], start: usize) -> (Option<String>, usize) {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'\n' {
            return (None, i);
        }
        if bytes[i] == quote {
            return (Some(source[start + 1..i].to_string()), i + 1);
        }
        i += 1;
    }
    (None, bytes.len())
}

fn read_js_ident_or_punct(source: &str, bytes: &[u8], start: usize) -> (JsToken, usize) {
    let b = bytes[start];
    if b == b'_' || b == b'$' || b.is_ascii_alphabetic() {
        let mut end = start + 1;
        while end < bytes.len()
            && (bytes[end] == b'_' || bytes[end] == b'$' || bytes[end].is_ascii_alphanumeric())
        {
            end += 1;
        }
        return (JsToken::Ident(source[start..end].to_string()), end);
    }
    (JsToken::Punct(b as char), start + 1)
}

fn parse_js_import(tokens: &[JsToken], start: usize) -> Option<(String, usize)> {
    match tokens.get(start + 1)? {
        JsToken::Str(spec) => Some((spec.clone(), start + 2)),
        JsToken::Punct('(') => {
            if let Some(JsToken::Str(spec)) = tokens.get(start + 2)
                && matches!(tokens.get(start + 3), Some(JsToken::Punct(')' | ',')))
            {
                return Some((spec.clone(), start + 4));
            }
            None
        }
        _ => scan_js_import_from(tokens, start + 1),
    }
}

fn scan_js_import_from(tokens: &[JsToken], mut cursor: usize) -> Option<(String, usize)> {
    let mut brace_depth = 0usize;
    while cursor < tokens.len() {
        match &tokens[cursor] {
            JsToken::Punct('{') => brace_depth += 1,
            JsToken::Punct('}') => brace_depth = brace_depth.saturating_sub(1),
            JsToken::Punct(';' | '=') if brace_depth == 0 => return None,
            JsToken::Ident(word) if word == "from" && brace_depth == 0 => {
                if let Some(JsToken::Str(spec)) = tokens.get(cursor + 1) {
                    return Some((spec.clone(), cursor + 2));
                }
                return None;
            }
            _ => {}
        }
        cursor += 1;
    }
    None
}

fn parse_js_reexport(tokens: &[JsToken], start: usize) -> Option<(String, usize)> {
    let mut cursor = start + 1;
    if matches!(tokens.get(cursor), Some(JsToken::Ident(word)) if word == "type") {
        cursor += 1;
    }
    match tokens.get(cursor)? {
        JsToken::Punct('*') => {
            cursor += 1;
            if matches!(tokens.get(cursor), Some(JsToken::Ident(word)) if word == "as") {
                cursor += 2;
            }
        }
        JsToken::Punct('{') => {
            cursor = skip_balanced_braces(tokens, cursor);
        }
        _ => return None,
    }
    if matches!(tokens.get(cursor), Some(JsToken::Ident(word)) if word == "from")
        && let Some(JsToken::Str(spec)) = tokens.get(cursor + 1)
    {
        return Some((spec.clone(), cursor + 2));
    }
    None
}

fn skip_balanced_braces(tokens: &[JsToken], start: usize) -> usize {
    let mut depth = 1usize;
    let mut cursor = start + 1;
    while cursor < tokens.len() && depth > 0 {
        match tokens[cursor] {
            JsToken::Punct('{') => depth += 1,
            JsToken::Punct('}') => depth -= 1,
            _ => {}
        }
        cursor += 1;
    }
    cursor
}

#[derive(Debug, Clone)]
pub(super) struct PythonImportStatement {
    pub(super) dots: usize,
    pub(super) module: Vec<String>,
    pub(super) names: Vec<String>,
}

pub(super) fn python_import_statements(source: &str) -> Vec<PythonImportStatement> {
    let mut imports = Vec::new();
    for line in python_logical_lines(source) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("from ") {
            if let Some(stmt) = parse_python_from_import(rest) {
                imports.push(stmt);
            }
        } else if let Some(rest) = trimmed.strip_prefix("import ") {
            collect_python_bare_imports(rest, &mut imports);
        }
    }
    imports
}

fn collect_python_bare_imports(rest: &str, imports: &mut Vec<PythonImportStatement>) {
    for item in rest.split(',') {
        let target = item.split_whitespace().next().unwrap_or("").trim();
        let segments = target
            .split('.')
            .filter(|seg| identifier_like(seg))
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !segments.is_empty() {
            imports.push(PythonImportStatement {
                dots: 0,
                module: segments,
                names: Vec::new(),
            });
        }
    }
}

fn parse_python_from_import(rest: &str) -> Option<PythonImportStatement> {
    let (module_part, imported_part) = rest.split_once(" import ")?;
    let module_trimmed = module_part.trim();
    let dots = module_trimmed.chars().take_while(|ch| *ch == '.').count();
    let module_rest = module_trimmed.trim_start_matches('.');
    let module = if module_rest.is_empty() {
        Vec::new()
    } else {
        let segments: Vec<&str> = module_rest.split('.').map(str::trim).collect();
        if !segments.iter().all(|seg| identifier_like(seg)) {
            return None;
        }
        segments.into_iter().map(str::to_string).collect()
    };

    let cleaned_names = imported_part
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    let names = cleaned_names
        .split(',')
        .filter_map(|part| {
            let ident = part.split_whitespace().next()?.trim();
            identifier_like(ident).then(|| ident.to_string())
        })
        .collect();

    Some(PythonImportStatement {
        dots,
        module,
        names,
    })
}

fn python_logical_lines(source: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut paren_depth: usize = 0;
    let mut triple_quote: Option<char> = None;

    for raw_line in source.lines() {
        let stripped = strip_python_comment_and_update_triple(raw_line, &mut triple_quote);
        let trimmed = stripped.trim();
        if trimmed.is_empty() && current.is_empty() {
            continue;
        }
        let continues_backslash = trimmed.ends_with('\\');
        let piece = trimmed.strip_suffix('\\').map_or(trimmed, str::trim_end);
        update_paren_depth(piece, &mut paren_depth);
        append_logical_piece(&mut current, piece);

        if paren_depth == 0 && !continues_backslash && !current.is_empty() {
            result.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

fn update_paren_depth(piece: &str, depth: &mut usize) {
    for ch in piece.chars() {
        match ch {
            '(' => *depth += 1,
            ')' => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
}

fn append_logical_piece(current: &mut String, piece: &str) {
    if !current.is_empty() && !piece.is_empty() {
        current.push(' ');
    }
    current.push_str(piece);
}

fn strip_python_comment_and_update_triple(line: &str, triple_quote: &mut Option<char>) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut i = 0;

    while i < chars.len() {
        if let Some(tq) = *triple_quote {
            i = advance_inside_python_triple(&chars, i, tq, triple_quote);
            continue;
        }
        if let Some(q) = quote {
            i = advance_inside_python_quote(&chars, i, q, &mut quote, &mut out);
            continue;
        }
        if chars[i] == '#' {
            break;
        }
        if is_triple_quote_at(&chars, i) {
            *triple_quote = Some(chars[i]);
            i += 3;
            continue;
        }
        if matches!(chars[i], '"' | '\'') {
            quote = Some(chars[i]);
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

fn advance_inside_python_triple(
    chars: &[char],
    index: usize,
    delim: char,
    triple_quote: &mut Option<char>,
) -> usize {
    if index + 2 < chars.len()
        && chars[index] == delim
        && chars[index + 1] == delim
        && chars[index + 2] == delim
    {
        *triple_quote = None;
        return index + 3;
    }
    if chars[index] == '\\' {
        index + 2
    } else {
        index + 1
    }
}

fn advance_inside_python_quote(
    chars: &[char],
    index: usize,
    delim: char,
    quote: &mut Option<char>,
    out: &mut String,
) -> usize {
    out.push(chars[index]);
    if chars[index] == '\\' && index + 1 < chars.len() {
        out.push(chars[index + 1]);
        return index + 2;
    }
    if chars[index] == delim {
        *quote = None;
    }
    index + 1
}

fn is_triple_quote_at(chars: &[char], i: usize) -> bool {
    matches!(chars[i], '"' | '\'')
        && i + 2 < chars.len()
        && chars[i + 1] == chars[i]
        && chars[i + 2] == chars[i]
}

fn identifier_like(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

pub(super) fn python_local_search_roots(
    base_dir: &Path,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
    normalize: fn(&Path) -> PathBuf,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        let norm = normalize(&candidate);
        if !roots.contains(&norm) {
            roots.push(norm);
        }
    };

    let mut dir = normalize(base_dir);
    while index.contains_key(&dir.join("__init__.py")) {
        if let Some(parent) = dir.parent() {
            let parent_buf = parent.to_path_buf();
            push_unique(parent_buf.clone());
            dir = parent_buf;
        } else {
            break;
        }
    }
    push_unique(root.to_path_buf());
    push_unique(root.join("src"));
    push_unique(base_dir.to_path_buf());
    roots
}

pub(super) fn ruby_import_specifier(line: &str) -> Option<String> {
    let rest = line.strip_prefix("require_relative")?;
    let first = rest.chars().next()?;
    if !first.is_ascii_whitespace() && first != '(' {
        return None;
    }
    quoted_after(rest)
}

pub(super) fn c_like_import_specifier(line: &str) -> Option<String> {
    let rest = line.strip_prefix('#')?.trim_start();
    let after_include = rest.strip_prefix("include")?;
    let next = after_include.chars().next()?;
    if !next.is_ascii_whitespace() && next != '"' {
        return None;
    }
    let target = after_include.trim_start().strip_prefix('"')?;
    let end = target.find('"')?;
    let specifier = target[..end].trim();
    (!specifier.is_empty()).then(|| specifier.to_string())
}

fn quoted_after(value: &str) -> Option<String> {
    let start = value.find(['"', '\''])?;
    let quote = value.as_bytes()[start] as char;
    let rest = &value[start + 1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

pub(super) fn resolve_ts_nodenext_extension(
    candidate: &Path,
    index: &BTreeMap<PathBuf, String>,
    normalize: fn(&Path) -> PathBuf,
) -> Option<String> {
    let ext = candidate.extension().and_then(|ext| ext.to_str())?;
    let fallbacks: &[&str] = match ext {
        "js" => &["ts", "tsx"],
        "jsx" => &["tsx", "ts"],
        "mjs" => &["mts"],
        "cjs" => &["cts"],
        _ => return None,
    };
    fallbacks.iter().find_map(|fallback_ext| {
        index
            .get(&normalize(&candidate.with_extension(fallback_ext)))
            .cloned()
    })
}
