use std::collections::BTreeSet;
use std::path::Path;

use crate::detectors::facts::contains_bounded_token;
use crate::lang::LanguageFamily;

const JS_NON_REEXPORT_PREFIXES: &[&str] = &[
    "export function ",
    "export async ",
    "export class ",
    "export const ",
    "export let ",
    "export var ",
    "export interface ",
    "export default ",
];

const DEFINITION_PREFIXES: &[&str] = &[
    "fn ",
    "pub fn ",
    "pub(crate) fn ",
    "pub(super) fn ",
    "async fn ",
    "pub async fn ",
    "def ",
    "async def ",
    "function ",
    "export function ",
    "async function ",
    "export async function ",
    "func ",
    "fun ",
    "private fun ",
    "public void ",
    "private void ",
];

pub(super) fn is_c_like_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx")
    )
}

pub(super) fn is_comment_line(
    trimmed: &str,
    family: Option<LanguageFamily>,
    is_c_like: bool,
) -> bool {
    if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
        return true;
    }
    if family == Some(LanguageFamily::Lean)
        && (trimmed.starts_with("--") || trimmed.starts_with("/-"))
    {
        return true;
    }
    if trimmed.starts_with('#') {
        return !(is_c_like
            || matches!(
                family,
                Some(LanguageFamily::Rust | LanguageFamily::CSharp | LanguageFamily::Lean)
            ));
    }
    false
}

/// Extract single-line and multi-line import statements across JS/TS, Python,
/// Go (`import (...)`), Rust (`use` / `mod`), C# (`using`), C/C++ (`#include`),
/// Java/Kotlin/PHP/Ruby, returning `(start_line_no, statement_text)` pairs plus
/// the set of line numbers belonging to import statements.
pub(super) fn extract_file_import_statements(
    source: &str,
    family: Option<LanguageFamily>,
    is_c_like: bool,
) -> (Vec<(usize, String)>, BTreeSet<usize>) {
    let lines: Vec<&str> = source.lines().collect();
    let mut stmts = Vec::new();
    let mut import_lines = BTreeSet::new();
    let mut idx = 0;

    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if trimmed.is_empty() || is_comment_line(trimmed, family, is_c_like) {
            idx += 1;
            continue;
        }
        let mut acc = ImportAcc {
            lines: &lines,
            idx,
            trimmed,
            stmts: &mut stmts,
            import_lines: &mut import_lines,
        };
        if let Some(next_idx) = try_parse_language_import(&mut acc, family, is_c_like) {
            idx = next_idx;
            continue;
        }
        if is_single_line_import(trimmed, family) {
            let hash_comment = matches!(
                family,
                None | Some(LanguageFamily::Python | LanguageFamily::Ruby)
            );
            stmts.push((idx + 1, strip_import_comment(trimmed, hash_comment)));
            import_lines.insert(idx + 1);
        }
        idx += 1;
    }

    (stmts, import_lines)
}

struct ImportAcc<'a> {
    lines: &'a [&'a str],
    idx: usize,
    trimmed: &'a str,
    stmts: &'a mut Vec<(usize, String)>,
    import_lines: &'a mut BTreeSet<usize>,
}

fn try_parse_language_import(
    acc: &mut ImportAcc<'_>,
    family: Option<LanguageFamily>,
    is_c_like: bool,
) -> Option<usize> {
    if let Some(next) = try_parse_c_include(acc, is_c_like) {
        return Some(next);
    }
    match family {
        Some(LanguageFamily::Go) => try_parse_go_import_block(acc),
        Some(LanguageFamily::Rust) => try_parse_rust_import(acc),
        Some(LanguageFamily::CSharp) => try_parse_csharp_using(acc),
        Some(LanguageFamily::Python) => try_parse_python_import(acc),
        Some(LanguageFamily::Lean) => try_parse_lean_import(acc),
        None | Some(LanguageFamily::JavaScriptTypeScript) => try_parse_js_multiline_import(acc),
        _ => None,
    }
}

fn try_parse_c_include(acc: &mut ImportAcc<'_>, is_c_like: bool) -> Option<usize> {
    if !(is_c_like || acc.trimmed.starts_with("#include") || acc.trimmed.starts_with("# ")) {
        return None;
    }
    let after_hash = acc.trimmed.strip_prefix('#')?;
    if !after_hash.trim_start().starts_with("include") {
        return None;
    }
    let line_no = acc.idx + 1;
    acc.stmts
        .push((line_no, strip_import_comment(acc.trimmed, true)));
    acc.import_lines.insert(line_no);
    Some(acc.idx + 1)
}

fn try_parse_go_import_block(acc: &mut ImportAcc<'_>) -> Option<usize> {
    if !(acc.trimmed.starts_with("import")
        && acc.trimmed.contains('(')
        && !acc.trimmed.contains(')'))
    {
        return None;
    }
    acc.import_lines.insert(acc.idx + 1);
    let mut cur = acc.idx + 1;
    while cur < acc.lines.len() {
        let inner_no = cur + 1;
        let inner = acc.lines[cur].trim();
        acc.import_lines.insert(inner_no);
        if inner.starts_with(')') {
            return Some(cur + 1);
        }
        if !inner.is_empty() && !inner.starts_with("//") && !inner.starts_with("/*") {
            acc.stmts
                .push((inner_no, strip_import_comment(inner, false)));
        }
        cur += 1;
    }
    Some(cur)
}

fn try_parse_rust_import(acc: &mut ImportAcc<'_>) -> Option<usize> {
    let after_vis = strip_rust_vis_prefix(acc.trimmed);
    let line_no = acc.idx + 1;
    if after_vis.starts_with("use ") {
        let (combined, end_idx) = collect_until_terminator(acc.lines, acc.idx, ';', false);
        for ln in line_no..=(end_idx + 1) {
            acc.import_lines.insert(ln);
        }
        acc.stmts.push((line_no, combined));
        return Some(end_idx + 1);
    }
    if after_vis.starts_with("mod ") && after_vis.ends_with(';') {
        acc.stmts
            .push((line_no, strip_import_comment(acc.trimmed, false)));
        acc.import_lines.insert(line_no);
        return Some(acc.idx + 1);
    }
    None
}

fn try_parse_csharp_using(acc: &mut ImportAcc<'_>) -> Option<usize> {
    let after_global = acc.trimmed.strip_prefix("global ").unwrap_or(acc.trimmed);
    let after_using = after_global.strip_prefix("using ")?;
    if after_using.trim_start().starts_with('(') {
        return None;
    }
    let line_no = acc.idx + 1;
    acc.stmts
        .push((line_no, strip_import_comment(acc.trimmed, false)));
    acc.import_lines.insert(line_no);
    Some(acc.idx + 1)
}

fn try_parse_python_import(acc: &mut ImportAcc<'_>) -> Option<usize> {
    if !(acc.trimmed.starts_with("from ") || acc.trimmed.starts_with("import ")) {
        return None;
    }
    let line_no = acc.idx + 1;
    if acc.trimmed.contains('(') && !acc.trimmed.contains(')') {
        let (combined, end_idx) = collect_until_terminator(acc.lines, acc.idx, ')', true);
        for ln in line_no..=(end_idx + 1) {
            acc.import_lines.insert(ln);
        }
        acc.stmts.push((line_no, combined));
        return Some(end_idx + 1);
    }
    acc.stmts
        .push((line_no, strip_import_comment(acc.trimmed, true)));
    acc.import_lines.insert(line_no);
    Some(acc.idx + 1)
}

fn try_parse_lean_import(acc: &mut ImportAcc<'_>) -> Option<usize> {
    let rest = acc
        .trimmed
        .strip_prefix("public ")
        .unwrap_or(acc.trimmed)
        .trim_start();
    let rest = rest.strip_prefix("meta ").unwrap_or(rest).trim_start();
    if !rest.starts_with("import ") {
        return None;
    }
    let line_no = acc.idx + 1;
    let stripped = acc
        .trimmed
        .split_once("--")
        .map_or(acc.trimmed, |(before, _)| before)
        .trim();
    acc.stmts.push((line_no, stripped.to_string()));
    acc.import_lines.insert(line_no);
    Some(acc.idx + 1)
}

fn try_parse_js_multiline_import(acc: &mut ImportAcc<'_>) -> Option<usize> {
    if !is_js_multiline_import_start(acc.trimmed) {
        return None;
    }
    let line_no = acc.idx + 1;
    let (combined, end_idx) = collect_js_import_statement(acc.lines, acc.idx);
    for ln in line_no..=(end_idx + 1) {
        acc.import_lines.insert(ln);
    }
    if combined.starts_with("import") || combined.contains(" from ") {
        acc.stmts.push((line_no, combined));
    }
    Some(end_idx + 1)
}

fn strip_rust_vis_prefix(trimmed: &str) -> &str {
    if let Some(rest) = trimmed.strip_prefix("pub(")
        && let Some((_, after)) = rest.split_once(')')
    {
        return after.trim_start();
    }
    trimmed
        .strip_prefix("pub ")
        .map_or(trimmed, str::trim_start)
}

fn collect_until_terminator(
    lines: &[&str],
    start_idx: usize,
    terminator: char,
    hash_comments: bool,
) -> (String, usize) {
    let mut combined = String::new();
    for (offset, line) in lines[start_idx..].iter().enumerate().take(40) {
        let piece = strip_import_comment(line.trim(), hash_comments);
        if !combined.is_empty() && !piece.is_empty() {
            combined.push(' ');
        }
        combined.push_str(&piece);
        if piece.contains(terminator) {
            return (combined, start_idx + offset);
        }
    }
    (combined, start_idx)
}

fn is_js_multiline_import_start(trimmed: &str) -> bool {
    if trimmed.contains(" from ") || !trimmed.contains('{') {
        return false;
    }
    if trimmed.starts_with("import ") {
        return !trimmed.starts_with("import \"") && !trimmed.starts_with("import '");
    }
    trimmed.starts_with("export ")
        && !JS_NON_REEXPORT_PREFIXES
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
}

fn collect_js_import_statement(lines: &[&str], start_idx: usize) -> (String, usize) {
    let mut combined = String::new();
    let mut brace_depth: isize = 0;
    for (offset, line) in lines[start_idx..].iter().enumerate().take(40) {
        let piece = strip_import_comment(line.trim(), false);
        if !combined.is_empty() && !piece.is_empty() {
            combined.push(' ');
        }
        combined.push_str(&piece);
        for ch in piece.chars() {
            match ch {
                '{' => brace_depth += 1,
                '}' => brace_depth -= 1,
                _ => {}
            }
        }
        if brace_depth <= 0 && (combined.contains(" from ") || piece.ends_with(';')) {
            return (combined, start_idx + offset);
        }
    }
    (combined, start_idx)
}

fn strip_import_comment(trimmed: &str, hash_comments: bool) -> String {
    let bytes = trimmed.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => {
                i += 2;
                continue;
            }
            Some(q) if b == q => quote = None,
            None if b == b'/' && bytes.get(i + 1) == Some(&b'/') => {
                return trimmed[..i].trim().to_string();
            }
            None if hash_comments && b == b'#' && i > 0 => {
                return trimmed[..i].trim().to_string();
            }
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            _ => {}
        }
        i += 1;
    }
    trimmed.to_string()
}

fn is_single_line_import(trimmed: &str, family: Option<LanguageFamily>) -> bool {
    const SIMPLE_PREFIXES: &[&str] = &[
        "import ",
        "from ",
        "use ",
        "require ",
        "require(",
        "require_relative",
    ];
    if SIMPLE_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
        return true;
    }
    let is_cjs_require = matches!(
        trimmed.split_whitespace().next(),
        Some("const" | "let" | "var")
    ) && trimmed.contains("require(");
    let is_reexport = trimmed.starts_with("export ") && trimmed.contains(" from ");
    let is_rust_mod = family == Some(LanguageFamily::Rust)
        && strip_rust_vis_prefix(trimmed).starts_with("mod ")
        && trimmed.ends_with(';');
    is_cjs_require || is_reexport || is_rust_mod
}

pub(super) fn single_line_definition_body(code: &str) -> Option<&str> {
    let close_paren = code.find(')')?;
    let after_params = &code[close_paren + 1..];
    if let Some((_, body)) = after_params.split_once('{') {
        let trimmed = body.trim();
        return (!trimmed.is_empty()).then_some(trimmed);
    }
    if let Some((_, body)) = after_params.split_once(':') {
        let trimmed = body.trim();
        return (!trimmed.is_empty()).then_some(trimmed);
    }
    None
}

pub(super) fn is_definition_line(trimmed: &str) -> bool {
    DEFINITION_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

/// Match `callee` only when invoked as a call expression (`callee(...)`,
/// `callee::<T>(...)`, `callee<T>(...)`), not bare identifier references,
/// assignments, or type names.
pub(super) fn contains_call_expression(code: &str, callee: &str) -> bool {
    if callee.is_empty() {
        return false;
    }
    let bytes = code.as_bytes();
    code.match_indices(callee)
        .any(|(idx, _)| is_call_occurrence(code, bytes, idx, callee.len()))
}

fn is_call_occurrence(code: &str, bytes: &[u8], idx: usize, callee_len: usize) -> bool {
    let before_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
    let after_idx = idx + callee_len;
    let after_ok = !bytes.get(after_idx).is_some_and(|&b| is_ident_byte(b));
    if !before_ok || !after_ok {
        return false;
    }
    let rest = skip_optional_call_generics(code[after_idx..].trim_start());
    rest.is_some_and(|tail| tail.starts_with('('))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_optional_call_generics(rest: &str) -> Option<&str> {
    if let Some(after_turbo) = rest.strip_prefix("::<") {
        return skip_angle_generics(after_turbo).map(str::trim_start);
    }
    if let Some(after_open) = rest.strip_prefix('<')
        && let Some(after_generics) = skip_angle_generics(after_open)
    {
        return Some(after_generics.trim_start());
    }
    Some(rest)
}

fn skip_angle_generics(after_open_angle: &str) -> Option<&str> {
    let mut depth = 1usize;
    for (idx, ch) in after_open_angle.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&after_open_angle[idx + 1..]);
                }
            }
            ';' | '{' | '}' => return None,
            _ => {}
        }
    }
    None
}

pub(super) fn import_matches(stmt: &str, forbidden: &str) -> bool {
    let normalized = forbidden
        .trim_matches('*')
        .trim_matches('/')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    let stmt_lower = stmt.to_ascii_lowercase();
    let dotted = normalized.replace('/', ".");
    let rust_path = normalized.replace('/', "::");
    let php_path = normalized.replace('/', "\\");
    contains_bounded_token(&stmt_lower, &normalized, false)
        || contains_bounded_token(&stmt_lower, &dotted, false)
        || contains_bounded_token(&stmt_lower, &rust_path, false)
        || contains_bounded_token(&stmt_lower, &php_path, false)
}
