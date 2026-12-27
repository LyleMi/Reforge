use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::scan_support::{class_name, display, extension, is_editor_path, serialized_field_count};
use crate::{Config, LIFECYCLE_METHODS, Scan};

mod events;
mod frame_calls;
mod preprocessor;
mod sanitize;

pub(crate) fn scan_csharp(
    root: &Path,
    paths: &[PathBuf],
    config: &Config,
    scan: &mut Scan,
) -> Result<()> {
    for path in paths.iter().filter(|path| extension(path) == Some("cs")) {
        scan_csharp_file(root, config, scan, path)?;
    }
    Ok(())
}

fn scan_csharp_file(root: &Path, config: &Config, scan: &mut Scan, path: &Path) -> Result<()> {
    let source = fs::read_to_string(path)?;
    let sanitized = sanitize::strip_comments_and_strings(&source);
    let display_path = display(root, path);
    if !is_editor_path(&display_path) {
        preprocessor::record_editor_api_usage(scan, &display_path, &sanitized);
    }
    if sanitized.contains("MonoBehaviour") || sanitized.contains("ScriptableObject") {
        record_unity_type_signals(scan, config, &display_path, &source, &sanitized);
        frame_calls::record_expensive_frame_calls(scan, &display_path, &sanitized);
    }
    Ok(())
}

fn record_unity_type_signals(
    scan: &mut Scan,
    config: &Config,
    path: &str,
    source: &str,
    sanitized: &str,
) {
    let symbol = class_name(source).unwrap_or("Unity type");
    let fields = serialized_field_count(source);
    if fields > config.max_serialized_fields {
        scan.push_metric(
            "serialized_field_bloat",
            path,
            format!("Unity type {symbol} has {fields} serialized fields"),
            (fields, config.max_serialized_fields),
        );
    }
    let lifecycle = LIFECYCLE_METHODS
        .iter()
        .filter(|pattern| sanitized.contains(*pattern))
        .count();
    if lifecycle > config.max_lifecycle_methods {
        scan.push_metric(
            "lifecycle_overload",
            path,
            format!("Unity type {symbol} implements {lifecycle} lifecycle methods"),
            (lifecycle, config.max_lifecycle_methods),
        );
    }
    events::record_subscription_balance(scan, path, sanitized);
}

pub(self) fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

pub(self) fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

pub(self) fn is_control_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "if" | "else"
            | "for"
            | "foreach"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "return"
            | "throw"
            | "yield"
            | "await"
            | "new"
            | "catch"
            | "finally"
            | "try"
            | "lock"
            | "using"
            | "fixed"
            | "typeof"
            | "nameof"
            | "sizeof"
            | "default"
            | "class"
            | "struct"
            | "interface"
            | "enum"
            | "namespace"
    )
}

pub(self) fn is_return_type_token(ident: &str) -> bool {
    !is_control_keyword(ident)
}

pub(self) fn skip_ws(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

pub(self) fn skip_balanced(chars: &[char], start: usize, open: char, close: char) -> usize {
    if chars.get(start) != Some(&open) {
        return start;
    }
    let mut depth: usize = 0;
    for (offset, &ch) in chars[start..].iter().enumerate() {
        depth = match ch {
            c if c == open => depth + 1,
            c if c == close => depth.saturating_sub(1),
            _ => depth,
        };
        if depth == 0 {
            return start + offset + 1;
        }
    }
    chars.len()
}
