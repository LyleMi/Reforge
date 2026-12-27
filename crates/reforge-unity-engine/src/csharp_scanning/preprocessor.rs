use crate::Scan;

use super::{is_ident_continue, is_ident_start};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeTruth {
    AlwaysFalse,
    AlwaysTrue,
    Unknown,
}

struct PreprocessorFrame {
    prior_always_true: bool,
    current_reachable: bool,
}

pub(super) fn record_editor_api_usage(scan: &mut Scan, path: &str, sanitized: &str) {
    let mut stack: Vec<PreprocessorFrame> = Vec::new();
    for (line, text) in sanitized.lines().enumerate() {
        let trimmed = text.trim();
        if let Some(directive) = trimmed.strip_prefix('#') {
            handle_preprocessor_directive(directive.trim_start(), &mut stack);
            continue;
        }
        if !stack.iter().all(|frame| frame.current_reachable) {
            continue;
        }
        if text.contains("UnityEditor.") || trimmed.starts_with("using UnityEditor") {
            scan.push_at(
                "editor_api_in_runtime",
                path,
                line + 1,
                "UnityEditor API is reachable from runtime code",
            );
        }
    }
}

fn handle_preprocessor_directive(directive: &str, stack: &mut Vec<PreprocessorFrame>) {
    if let Some(expr) = strip_directive_keyword(directive, "if") {
        let truth = eval_runtime_truth(expr);
        stack.push(PreprocessorFrame {
            prior_always_true: truth == RuntimeTruth::AlwaysTrue,
            current_reachable: truth != RuntimeTruth::AlwaysFalse,
        });
        return;
    }
    if let Some(expr) = strip_directive_keyword(directive, "elif") {
        apply_elif(expr, stack);
        return;
    }
    if strip_directive_keyword(directive, "else").is_some() {
        if let Some(frame) = stack.last_mut() {
            frame.current_reachable = !frame.prior_always_true;
        }
        return;
    }
    if strip_directive_keyword(directive, "endif").is_some() {
        stack.pop();
    }
}

fn apply_elif(expr: &str, stack: &mut [PreprocessorFrame]) {
    let Some(frame) = stack.last_mut() else {
        return;
    };
    if frame.prior_always_true {
        frame.current_reachable = false;
        return;
    }
    let truth = eval_runtime_truth(expr);
    frame.current_reachable = truth != RuntimeTruth::AlwaysFalse;
    if truth == RuntimeTruth::AlwaysTrue {
        frame.prior_always_true = true;
    }
}

fn strip_directive_keyword<'a>(directive: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = directive.strip_prefix(keyword)?;
    match rest.chars().next() {
        None => Some(""),
        Some(c) if c.is_whitespace() || c == '(' => Some(rest.trim()),
        _ => None,
    }
}

fn eval_runtime_truth(expr: &str) -> RuntimeTruth {
    let tokens = tokenize_preprocessor(expr);
    let mut cursor = 0;
    parse_or(&tokens, &mut cursor)
}

#[derive(Debug, PartialEq, Eq)]
enum PpToken {
    LParen,
    RParen,
    Not,
    And,
    Or,
    Eq,
    Neq,
    Ident(String),
}

fn tokenize_preprocessor(expr: &str) -> Vec<PpToken> {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some((token, step)) = next_pp_token(&chars, i) {
            out.push(token);
            i += step;
        } else {
            i += 1;
        }
    }
    out
}

fn next_pp_token(chars: &[char], i: usize) -> Option<(PpToken, usize)> {
    match (chars[i], chars.get(i + 1)) {
        (c, _) if c.is_whitespace() => None,
        ('(', _) => Some((PpToken::LParen, 1)),
        (')', _) => Some((PpToken::RParen, 1)),
        ('!', Some('=')) => Some((PpToken::Neq, 2)),
        ('!', _) => Some((PpToken::Not, 1)),
        ('&', Some('&')) => Some((PpToken::And, 2)),
        ('|', Some('|')) => Some((PpToken::Or, 2)),
        ('=', Some('=')) => Some((PpToken::Eq, 2)),
        (c, _) if is_ident_start(c) => {
            let mut end = i;
            while end < chars.len() && is_ident_continue(chars[end]) {
                end += 1;
            }
            Some((PpToken::Ident(chars[i..end].iter().collect()), end - i))
        }
        _ => None,
    }
}

fn parse_or(tokens: &[PpToken], cursor: &mut usize) -> RuntimeTruth {
    let mut value = parse_and(tokens, cursor);
    while matches!(tokens.get(*cursor), Some(PpToken::Or)) {
        *cursor += 1;
        let rhs = parse_and(tokens, cursor);
        value = match (value, rhs) {
            (RuntimeTruth::AlwaysTrue, _) | (_, RuntimeTruth::AlwaysTrue) => {
                RuntimeTruth::AlwaysTrue
            }
            (RuntimeTruth::AlwaysFalse, RuntimeTruth::AlwaysFalse) => RuntimeTruth::AlwaysFalse,
            _ => RuntimeTruth::Unknown,
        };
    }
    value
}

fn parse_and(tokens: &[PpToken], cursor: &mut usize) -> RuntimeTruth {
    let mut value = parse_equality(tokens, cursor);
    while matches!(tokens.get(*cursor), Some(PpToken::And)) {
        *cursor += 1;
        let rhs = parse_equality(tokens, cursor);
        value = match (value, rhs) {
            (RuntimeTruth::AlwaysFalse, _) | (_, RuntimeTruth::AlwaysFalse) => {
                RuntimeTruth::AlwaysFalse
            }
            (RuntimeTruth::AlwaysTrue, RuntimeTruth::AlwaysTrue) => RuntimeTruth::AlwaysTrue,
            _ => RuntimeTruth::Unknown,
        };
    }
    value
}

fn parse_equality(tokens: &[PpToken], cursor: &mut usize) -> RuntimeTruth {
    let mut value = parse_unary(tokens, cursor);
    while matches!(tokens.get(*cursor), Some(PpToken::Eq | PpToken::Neq)) {
        let is_eq = tokens[*cursor] == PpToken::Eq;
        *cursor += 1;
        let rhs = parse_unary(tokens, cursor);
        value = match (value, rhs) {
            (RuntimeTruth::Unknown, _) | (_, RuntimeTruth::Unknown) => RuntimeTruth::Unknown,
            (left, right) if (left == right) == is_eq => RuntimeTruth::AlwaysTrue,
            _ => RuntimeTruth::AlwaysFalse,
        };
    }
    value
}

fn parse_unary(tokens: &[PpToken], cursor: &mut usize) -> RuntimeTruth {
    if matches!(tokens.get(*cursor), Some(PpToken::Not)) {
        *cursor += 1;
        return match parse_unary(tokens, cursor) {
            RuntimeTruth::AlwaysTrue => RuntimeTruth::AlwaysFalse,
            RuntimeTruth::AlwaysFalse => RuntimeTruth::AlwaysTrue,
            RuntimeTruth::Unknown => RuntimeTruth::Unknown,
        };
    }
    parse_primary(tokens, cursor)
}

fn parse_primary(tokens: &[PpToken], cursor: &mut usize) -> RuntimeTruth {
    match tokens.get(*cursor) {
        Some(PpToken::LParen) => {
            *cursor += 1;
            let inner = parse_or(tokens, cursor);
            if matches!(tokens.get(*cursor), Some(PpToken::RParen)) {
                *cursor += 1;
            }
            inner
        }
        Some(PpToken::Ident(name)) => {
            *cursor += 1;
            match name.as_str() {
                "UNITY_EDITOR" | "false" => RuntimeTruth::AlwaysFalse,
                "true" => RuntimeTruth::AlwaysTrue,
                _ => RuntimeTruth::Unknown,
            }
        }
        _ => RuntimeTruth::Unknown,
    }
}
