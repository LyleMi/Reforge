use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::detectors::similarity::SourceFile;

#[derive(Default)]
pub(super) struct CSharpTypeIndex {
    by_namespace: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    by_qualified_name: BTreeMap<String, Vec<String>>,
}

pub(super) fn is_csharp_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("cs" | "csx")
    )
}

pub(super) fn csharp_type_index(sources: &[SourceFile]) -> CSharpTypeIndex {
    let mut index = CSharpTypeIndex::default();
    for source in sources
        .iter()
        .filter(|source| is_csharp_path(&source.path))
    {
        let code = csharp_code_only(&source.source);
        let namespaces = csharp_declared_namespaces(&code);
        let namespace = namespaces.first().cloned().unwrap_or_default();
        for type_name in csharp_declared_types(&code) {
            let paths = index
                .by_namespace
                .entry(namespace.clone())
                .or_default()
                .entry(type_name.clone())
                .or_default();
            if !paths.contains(&source.display_path) {
                paths.push(source.display_path.clone());
            }
            if !namespace.is_empty() {
                let qualified = format!("{namespace}.{type_name}");
                let paths = index.by_qualified_name.entry(qualified).or_default();
                if !paths.contains(&source.display_path) {
                    paths.push(source.display_path.clone());
                }
            }
        }
    }
    index
}

fn csharp_declared_types(source: &str) -> Vec<String> {
    let tokens = csharp_identifiers(source);
    tokens
        .windows(2)
        .filter(|window| {
            matches!(
                window[0].as_str(),
                "class" | "struct" | "interface" | "enum" | "record"
            )
        })
        .map(|window| window[1].clone())
        .collect()
}

fn csharp_identifiers(source: &str) -> Vec<String> {
    source
        .split(|character: char| !(character == '_' || character.is_ascii_alphanumeric()))
        .filter(|value| is_csharp_identifier(value))
        .map(str::to_string)
        .collect()
}

fn is_csharp_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && value
            .chars()
            .all(|c| c == '_' || c.is_ascii_alphanumeric())
}

pub(super) fn resolve_csharp_dependencies(
    source: &SourceFile,
    index: &CSharpTypeIndex,
) -> Vec<String> {
    let code = csharp_code_only(&source.source);
    let declared_namespaces = csharp_declared_namespaces(&code);
    let identifiers = csharp_identifiers(&code)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let (imported_namespaces, static_imports, aliases) = csharp_imports(&code);
    let mut targets = BTreeSet::new();

    add_namespace_targets(
        declared_namespaces
            .iter()
            .map(String::as_str)
            .chain(imported_namespaces.iter().map(String::as_str))
            .chain(std::iter::once("")),
        &identifiers,
        index,
        &mut targets,
    );
    add_static_targets(&static_imports, index, &mut targets);
    add_alias_targets(aliases, &identifiers, index, &mut targets);
    add_qualified_reference_targets(&code, index, &mut targets);
    targets.into_iter().collect()
}

fn csharp_imports(code: &str) -> (Vec<String>, Vec<String>, Vec<(String, String)>) {
    let mut namespaces = Vec::new();
    let mut static_imports = Vec::new();
    let mut aliases = Vec::new();
    for line in code.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("global using ")
            .or_else(|| trimmed.strip_prefix("using "))
        else {
            continue;
        };
        let is_static = rest.starts_with("static ");
        let body = rest.strip_prefix("static ").unwrap_or(rest);
        let Some(specifier) = csharp_import_specifier(trimmed) else {
            continue;
        };
        if let Some((left, _)) = body.split_once('=') {
            aliases.push((left.trim().to_string(), specifier));
        } else if is_static {
            static_imports.push(specifier);
        } else {
            namespaces.push(specifier);
        }
    }
    (namespaces, static_imports, aliases)
}

fn csharp_import_specifier(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("global using ")
        .or_else(|| line.strip_prefix("using "))?;
    let rest = rest.strip_prefix("static ").unwrap_or(rest);
    let imported = rest.split_once('=').map_or(rest, |(_, target)| target);
    let imported = imported
        .split_once("//")
        .map_or(imported, |(target, _)| target)
        .trim()
        .trim_end_matches(';')
        .trim();
    namespace_like(imported).then(|| imported.to_string())
}

fn namespace_like(value: &str) -> bool {
    !value.is_empty()
        && value.split('.').all(is_csharp_identifier)
        && !value.starts_with('.')
        && !value.ends_with('.')
}

fn add_namespace_targets<'a>(
    namespaces: impl Iterator<Item = &'a str>,
    identifiers: &BTreeSet<String>,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    let mut seen_namespaces = BTreeSet::new();
    for namespace in namespaces {
        if !seen_namespaces.insert(namespace) {
            continue;
        }
        let Some(types) = index.by_namespace.get(namespace) else {
            continue;
        };
        if identifiers.len() < types.len() {
            for ident in identifiers {
                if let Some(paths) = types.get(ident) {
                    targets.extend(paths.iter().cloned());
                }
            }
        } else {
            for (type_name, paths) in types {
                if identifiers.contains(type_name) {
                    targets.extend(paths.iter().cloned());
                }
            }
        }
    }
}

fn add_static_targets(
    static_imports: &[String],
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    for qualified in static_imports {
        if let Some(paths) = index.by_qualified_name.get(qualified) {
            targets.extend(paths.iter().cloned());
        }
    }
}

fn add_alias_targets(
    aliases: Vec<(String, String)>,
    identifiers: &BTreeSet<String>,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    for (alias, qualified) in aliases {
        if !identifiers.contains(&alias) {
            continue;
        }
        if let Some(paths) = index.by_qualified_name.get(&qualified) {
            targets.extend(paths.iter().cloned());
        }
    }
}

/// Extract dotted identifier chains (`A.B.C`) in a single O(FileLen) scan and
/// probe exact qualified prefixes in `index.by_qualified_name` in O(log Types)
/// instead of scanning the entire source string per type with `code.contains`.
fn add_qualified_reference_targets(
    code: &str,
    index: &CSharpTypeIndex,
    targets: &mut BTreeSet<String>,
) {
    if index.by_qualified_name.is_empty() {
        return;
    }

    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut cursor = 0;

    while cursor < len {
        if !is_ident_start(bytes[cursor]) {
            cursor += 1;
            continue;
        }

        let mut chain_end = scan_ident(bytes, cursor);
        let mut dot_positions = Vec::new();
        while chain_end < len && bytes[chain_end] == b'.' {
            let next_start = chain_end + 1;
            if next_start < len && is_ident_start(bytes[next_start]) {
                dot_positions.push(chain_end);
                chain_end = scan_ident(bytes, next_start);
            } else {
                break;
            }
        }

        if !dot_positions.is_empty() {
            let chain = &code[cursor..chain_end];
            // Probe every dotted prefix of length >= 2 segments (e.g. `A.B`, `A.B.C`).
            for &dot_pos in dot_positions.iter().skip(1) {
                let prefix = &code[cursor..dot_pos];
                if let Some(paths) = index.by_qualified_name.get(prefix) {
                    targets.extend(paths.iter().cloned());
                }
            }
            if let Some(paths) = index.by_qualified_name.get(chain) {
                targets.extend(paths.iter().cloned());
            }
        }

        cursor = chain_end;
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_ident_continue(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

fn scan_ident(bytes: &[u8], start: usize) -> usize {
    let mut end = start + 1;
    while end < bytes.len() && is_ident_continue(bytes[end]) {
        end += 1;
    }
    end
}

#[derive(Clone, Copy)]
enum CSharpLexState {
    Code,
    LineComment,
    BlockComment,
    String,
    VerbatimString,
    RawString(usize),
    Character,
}

fn csharp_code_only(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut state = CSharpLexState::Code;
    while let Some(character) = chars.next() {
        state = mask_csharp_character(state, character, &mut chars, &mut output);
    }
    output
}

fn mask_csharp_character(
    state: CSharpLexState,
    character: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    match state {
        CSharpLexState::Code => mask_csharp_code(character, chars, output),
        CSharpLexState::LineComment => mask_csharp_line_comment(character, output),
        CSharpLexState::BlockComment => mask_csharp_block_comment(character, chars, output),
        CSharpLexState::String => mask_csharp_quoted(character, '"', chars, output),
        CSharpLexState::VerbatimString => mask_csharp_verbatim_string(character, chars, output),
        CSharpLexState::RawString(delimiter_len) => {
            mask_csharp_raw_string(character, delimiter_len, chars, output)
        }
        CSharpLexState::Character => mask_csharp_quoted(character, '\'', chars, output),
    }
}

fn mask_csharp_code(
    character: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    match (character, chars.peek().copied()) {
        ('/', Some('/')) => {
            output.push_str("  ");
            chars.next();
            CSharpLexState::LineComment
        }
        ('/', Some('*')) => {
            output.push_str("  ");
            chars.next();
            CSharpLexState::BlockComment
        }
        ('@', Some('"')) => {
            output.push_str("  ");
            chars.next();
            CSharpLexState::VerbatimString
        }
        ('@', Some('$')) => {
            // Handle `@$"..."` interpolated verbatim strings.
            chars.next();
            if chars.peek() == Some(&'"') {
                chars.next();
                output.push_str("   ");
                CSharpLexState::VerbatimString
            } else {
                output.push_str("@$");
                CSharpLexState::Code
            }
        }
        ('"', _) => mask_csharp_double_quote_start(chars, output),
        ('\'', _) => {
            output.push(' ');
            CSharpLexState::Character
        }
        _ => {
            output.push(character);
            CSharpLexState::Code
        }
    }
}

fn mask_csharp_double_quote_start(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    let mut quote_count = 1usize;
    while chars.peek() == Some(&'"') {
        chars.next();
        quote_count += 1;
    }
    for _ in 0..quote_count {
        output.push(' ');
    }
    match quote_count {
        1 => CSharpLexState::String,
        2 => CSharpLexState::Code,
        n => CSharpLexState::RawString(n),
    }
}

fn mask_csharp_line_comment(character: char, output: &mut String) -> CSharpLexState {
    if character == '\n' {
        output.push('\n');
        CSharpLexState::Code
    } else {
        output.push(' ');
        CSharpLexState::LineComment
    }
}

fn mask_csharp_block_comment(
    character: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    if character == '*' && chars.peek() == Some(&'/') {
        output.push_str("  ");
        chars.next();
        CSharpLexState::Code
    } else {
        output.push(if character == '\n' { '\n' } else { ' ' });
        CSharpLexState::BlockComment
    }
}

fn mask_csharp_verbatim_string(
    character: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    if character == '"' {
        output.push(' ');
        if chars.peek() == Some(&'"') {
            chars.next();
            output.push(' ');
            return CSharpLexState::VerbatimString;
        }
        return CSharpLexState::Code;
    }
    output.push(if character == '\n' { '\n' } else { ' ' });
    CSharpLexState::VerbatimString
}

fn mask_csharp_raw_string(
    character: char,
    delimiter_len: usize,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    if character == '"' {
        let mut run = 1usize;
        output.push(' ');
        while chars.peek() == Some(&'"') {
            chars.next();
            output.push(' ');
            run += 1;
        }
        if run >= delimiter_len {
            return CSharpLexState::Code;
        }
        return CSharpLexState::RawString(delimiter_len);
    }
    output.push(if character == '\n' { '\n' } else { ' ' });
    CSharpLexState::RawString(delimiter_len)
}

fn mask_csharp_quoted(
    character: char,
    quote: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    output: &mut String,
) -> CSharpLexState {
    if character == '\\' {
        output.push(' ');
        if let Some(escaped) = chars.next() {
            output.push(if escaped == '\n' { '\n' } else { ' ' });
        }
    } else {
        output.push(if character == '\n' { '\n' } else { ' ' });
    }
    if character == quote || character == '\n' {
        CSharpLexState::Code
    } else if quote == '"' {
        CSharpLexState::String
    } else {
        CSharpLexState::Character
    }
}

fn csharp_declared_namespaces(source: &str) -> Vec<String> {
    source
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("namespace ")?;
            let namespace = rest
                .chars()
                .take_while(|character| {
                    *character == '.' || *character == '_' || character.is_ascii_alphanumeric()
                })
                .collect::<String>();
            namespace_like(&namespace).then_some(namespace)
        })
        .collect()
}
