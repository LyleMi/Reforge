use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, anyhow, bail};

use crate::index::SourceFile;
use crate::model::{
    DetectedEvidence, Rule, SuppressionSummary, UnusedConfigSuppression, serialized_rule,
};

use super::config::ConfigSuppression;

const DIRECTIVE_PREFIX: &str = "reforge:";

#[derive(Debug, Default)]
pub(super) struct DetectionControlTelemetry {
    pub suppression_summary: SuppressionSummary,
}

pub(super) fn apply_detection_controls(
    detections: &mut Vec<DetectedEvidence>,
    sources: &[SourceFile],
    root: &Path,
    config_suppressions: &[ConfigSuppression],
) -> Result<DetectionControlTelemetry> {
    let mut suppressions = Suppressions::load(root, sources, config_suppressions)?;
    let mut telemetry = DetectionControlTelemetry::default();
    let mut retained = Vec::with_capacity(detections.len());

    for detection in detections.drain(..) {
        if suppressions.match_and_mark(&detection) {
            telemetry.suppression_summary.record(&detection);
        } else {
            retained.push(detection);
        }
    }

    telemetry.suppression_summary.unused_config_suppressions =
        suppressions.unused_config_suppressions();
    *detections = retained;
    Ok(telemetry)
}

#[derive(Debug, Default)]
struct Suppressions {
    root: String,
    rules: Vec<SuppressionRule>,
}

impl Suppressions {
    fn load(
        root: &Path,
        sources: &[SourceFile],
        config_suppressions: &[ConfigSuppression],
    ) -> Result<Self> {
        let suppression_root = if root.is_file() {
            root.parent().unwrap_or(root)
        } else {
            root
        };
        let root = normalize_control_path(&display_path(suppression_root));
        let mut rules = Vec::new();

        for suppression in config_suppressions {
            let kinds = suppression
                .kind
                .as_deref()
                .map(parse_required_kind_list)
                .transpose()?;
            let reason = suppression.reason.trim();
            if reason.is_empty() {
                bail!(
                    "suppression for {} must include a non-empty reason",
                    suppression.path
                );
            }
            let normalized_path = normalize_control_path(&suppression.path);
            let label = format_config_suppression_label(
                suppression.rule.as_deref(),
                kinds.as_ref(),
                &normalized_path,
                suppression.line,
            );
            rules.push(SuppressionRule {
                path: normalized_path,
                kinds,
                line: suppression.line,
                scope: SuppressionScope::Config,
                label: Some(label),
                matched: false,
            });
        }

        // Validate and load inline directives across ALL scanned files (not only files
        // that happened to emit detections on this run).
        for file in sources {
            if !file.source.contains(DIRECTIVE_PREFIX) {
                continue;
            }
            let path = normalize_control_path(&file.display_path);
            rules.extend(parse_inline_suppressions(&path, file.source.as_ref())?);
        }

        Ok(Self { root, rules })
    }

    fn match_and_mark(&mut self, detection: &DetectedEvidence) -> bool {
        let mut suppressed = false;
        for rule in &mut self.rules {
            if rule.matches(detection, self.root.as_str()) {
                rule.matched = true;
                suppressed = true;
            }
        }
        suppressed
    }

    fn unused_config_suppressions(&self) -> Vec<UnusedConfigSuppression> {
        self.rules
            .iter()
            .filter(|rule| rule.scope == SuppressionScope::Config && !rule.matched)
            .filter_map(|rule| {
                let label = rule.label.clone()?;
                let single_rule = rule
                    .kinds
                    .as_ref()
                    .and_then(|kinds| (kinds.len() == 1).then(|| *kinds.iter().next().unwrap()));
                Some(UnusedConfigSuppression {
                    rule: single_rule,
                    label,
                })
            })
            .collect()
    }
}

fn format_config_suppression_label(
    explicit_rule: Option<&str>,
    kinds: Option<&BTreeSet<Rule>>,
    normalized_path: &str,
    line: Option<usize>,
) -> String {
    let rule_name = explicit_rule.map(str::to_owned).unwrap_or_else(|| {
        kinds
            .map(|kinds| {
                kinds
                    .iter()
                    .map(|kind| kind.rule_id())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_else(|| "*".into())
    });
    match line {
        Some(line) => format!("{rule_name} @ {normalized_path}:{line}"),
        None => format!("{rule_name} @ {normalized_path}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuppressionScope {
    SameLine,
    NextLine,
    File,
    Config,
}

#[derive(Debug)]
struct SuppressionRule {
    path: String,
    kinds: Option<BTreeSet<Rule>>,
    line: Option<usize>,
    scope: SuppressionScope,
    label: Option<String>,
    matched: bool,
}

impl SuppressionRule {
    fn matches(&self, detection: &DetectedEvidence, root: &str) -> bool {
        if let Some(kinds) = &self.kinds
            && !kinds.contains(&detection.kind)
        {
            return false;
        }
        if !path_matches(self.path.as_str(), detection.path.as_str(), root) {
            return false;
        }

        match self.scope {
            SuppressionScope::File => true,
            SuppressionScope::Config => self.line.is_none() || self.line == detection.line,
            SuppressionScope::SameLine => self.line == detection.line,
            SuppressionScope::NextLine => self
                .line
                .and_then(|line| line.checked_add(1))
                .is_some_and(|line| Some(line) == detection.line),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct CommentStyle {
    slash_slash: bool,
    dash_dash: bool,
    hash: bool,
    c_block: bool,
    lean_block: bool,
    ps_block: bool,
    html_block: bool,
    rust_lifetimes: bool,
    lean_primes: bool,
}

impl CommentStyle {
    pub(super) fn for_path(path: &str) -> Self {
        match crate::lang::language_name_for_path(Path::new(path)) {
            Some("python" | "ruby" | "bash") => Self {
                hash: true,
                ..Self::default()
            },
            Some("powershell") => Self {
                hash: true,
                ps_block: true,
                ..Self::default()
            },
            Some("lean") => Self {
                dash_dash: true,
                lean_block: true,
                lean_primes: true,
                ..Self::default()
            },
            Some("php") => Self {
                slash_slash: true,
                hash: true,
                c_block: true,
                html_block: true,
                ..Self::default()
            },
            Some("rust") => Self {
                slash_slash: true,
                c_block: true,
                rust_lifetimes: true,
                ..Self::default()
            },
            Some("tsx") if path.ends_with(".vue") => Self {
                slash_slash: true,
                c_block: true,
                html_block: true,
                ..Self::default()
            },
            _ => Self {
                slash_slash: true,
                c_block: true,
                ..Self::default()
            },
        }
    }
}

fn parse_inline_suppressions(path: &str, source: &str) -> Result<Vec<SuppressionRule>> {
    let style = CommentStyle::for_path(path);
    let mut rules = Vec::new();
    let mut block_closer: Option<&'static str> = None;

    for (index, line) in source.lines().enumerate() {
        let comments = extract_line_comment_segments(line, style, &mut block_closer);
        for comment in comments {
            if let Some(directive) = parse_directive(&comment)? {
                rules.push(SuppressionRule {
                    path: path.to_string(),
                    kinds: directive.kinds,
                    line: Some(index + 1),
                    scope: directive.scope,
                    label: None,
                    matched: false,
                });
            }
        }
    }
    Ok(rules)
}

pub(super) fn extract_line_comment_segments(
    line: &str,
    style: CommentStyle,
    block_closer: &mut Option<&'static str>,
) -> Vec<String> {
    LineCommentScanner {
        line,
        bytes: line.as_bytes(),
        style,
        pos: 0,
        quote: None,
        block_closer,
        segments: Vec::new(),
    }
    .scan()
}

struct LineCommentScanner<'a> {
    line: &'a str,
    bytes: &'a [u8],
    style: CommentStyle,
    pos: usize,
    quote: Option<u8>,
    block_closer: &'a mut Option<&'static str>,
    segments: Vec<String>,
}

impl LineCommentScanner<'_> {
    fn scan(mut self) -> Vec<String> {
        while self.pos < self.bytes.len() {
            if self.block_closer.is_some() {
                if !self.consume_block_comment() {
                    break;
                }
                continue;
            }
            if self.quote.is_some() {
                self.consume_quoted();
                continue;
            }
            if !self.consume_code_step() {
                break;
            }
        }
        self.segments
    }

    fn consume_block_comment(&mut self) -> bool {
        let Some(closer) = *self.block_closer else {
            return true;
        };
        let rest = &self.bytes[self.pos..];
        let needle = closer.as_bytes();
        if let Some(offset) = rest
            .windows(needle.len())
            .position(|window| window == needle)
        {
            self.segments
                .push(self.line[self.pos..self.pos + offset].to_string());
            self.pos += offset + needle.len();
            *self.block_closer = None;
            true
        } else {
            self.segments.push(self.line[self.pos..].to_string());
            false
        }
    }

    fn consume_quoted(&mut self) {
        let Some(active_quote) = self.quote else {
            return;
        };
        if self.bytes[self.pos] == b'\\' {
            self.pos += 2;
            return;
        }
        if self.bytes[self.pos] == active_quote {
            self.quote = None;
        }
        self.pos += 1;
    }

    fn consume_code_step(&mut self) -> bool {
        if self.try_start_line_comment() {
            return false;
        }
        if self.try_start_block_comment() {
            return true;
        }
        let byte = self.bytes[self.pos];
        if matches!(byte, b'"' | b'\'' | b'`')
            && !(self.style.rust_lifetimes
                && byte == b'\''
                && is_rust_lifetime(self.bytes, self.pos))
            && !(self.style.lean_primes
                && matches!(byte, b'\'' | b'`')
                && (byte == b'`' || !is_lean_char_literal(self.bytes, self.pos)))
        {
            self.quote = Some(byte);
        }
        self.pos += 1;
        true
    }

    fn try_start_line_comment(&mut self) -> bool {
        let rest = &self.bytes[self.pos..];
        if self.style.slash_slash && rest.starts_with(b"//") {
            self.segments.push(self.line[self.pos + 2..].to_string());
            return true;
        }
        if self.style.dash_dash && rest.starts_with(b"--") {
            self.segments.push(self.line[self.pos + 2..].to_string());
            return true;
        }
        if self.style.hash && rest[0] == b'#' {
            self.segments.push(self.line[self.pos + 1..].to_string());
            return true;
        }
        false
    }

    fn try_start_block_comment(&mut self) -> bool {
        let rest = &self.bytes[self.pos..];
        let starter: Option<(&[u8], &'static str)> =
            if self.style.c_block && rest.starts_with(b"/*") {
                Some((b"/*", "*/"))
            } else if self.style.lean_block && rest.starts_with(b"/-") {
                Some((b"/-", "-/"))
            } else if self.style.ps_block && rest.starts_with(b"<#") {
                Some((b"<#", "#>"))
            } else if self.style.html_block && rest.starts_with(b"<!--") {
                Some((b"<!--", "-->"))
            } else {
                None
            };
        let Some((open, close)) = starter else {
            return false;
        };
        *self.block_closer = Some(close);
        self.pos += open.len();
        true
    }
}

fn is_rust_lifetime(bytes: &[u8], pos: usize) -> bool {
    let mut probe = pos + 1;
    if bytes.get(probe) == Some(&b'\\') {
        probe += 1;
    }
    if bytes.get(probe).is_none_or(u8::is_ascii_whitespace) {
        return false;
    }
    bytes.get(probe + 1) != Some(&b'\'')
}

fn is_lean_char_literal(bytes: &[u8], pos: usize) -> bool {
    let preceded_by_ident = pos > 0
        && (bytes[pos - 1].is_ascii_alphanumeric() || matches!(bytes[pos - 1], b'_' | b'\''));
    if preceded_by_ident {
        return false;
    }
    let mut probe = pos + 1;
    if bytes.get(probe) == Some(&b'\\') {
        probe += 1;
    }
    bytes.get(probe).is_some_and(|&b| b != b'\'') && bytes.get(probe + 1) == Some(&b'\'')
}

#[derive(Debug)]
struct InlineDirective {
    scope: SuppressionScope,
    kinds: Option<BTreeSet<Rule>>,
}

fn parse_directive(comment_text: &str) -> Result<Option<InlineDirective>> {
    let Some(start) = comment_text.find(DIRECTIVE_PREFIX) else {
        return Ok(None);
    };
    let after_prefix = &comment_text[start + DIRECTIVE_PREFIX.len()..];

    for (name, scope) in [
        ("ignore-next-line", SuppressionScope::NextLine),
        ("ignore-file", SuppressionScope::File),
        ("ignore", SuppressionScope::SameLine),
    ] {
        if let Some(body) = directive_body(after_prefix, name) {
            return Ok(Some(InlineDirective {
                scope,
                kinds: parse_optional_kind_list(body)?,
            }));
        }
    }

    Ok(None)
}

fn directive_body<'a>(text: &'a str, directive: &str) -> Option<&'a str> {
    let body = text.strip_prefix(directive)?;
    if body.is_empty() || body.starts_with(char::is_whitespace) {
        Some(body.trim())
    } else {
        None
    }
}

fn parse_optional_kind_list(text: &str) -> Result<Option<BTreeSet<Rule>>> {
    let Some(first_token) = text.split_whitespace().next() else {
        return Ok(None);
    };
    if first_token == "--" {
        return Ok(None);
    }
    parse_kind_list(first_token).map(Some)
}

fn parse_required_kind_list(text: &str) -> Result<BTreeSet<Rule>> {
    parse_kind_list(text.trim())
}

fn parse_kind_list(text: &str) -> Result<BTreeSet<Rule>> {
    let mut kinds = BTreeSet::new();
    for raw_kind in text.split(',') {
        let kind = raw_kind.trim();
        if kind.is_empty() {
            bail!("empty detection kind in list '{text}'");
        }
        kinds.insert(parse_detection_kind(kind)?);
    }
    if kinds.is_empty() {
        bail!("detection kind list cannot be empty");
    }
    Ok(kinds)
}

fn parse_detection_kind(kind: &str) -> Result<Rule> {
    let normalized = kind
        .strip_prefix("reforge.codebase.")
        .or_else(|| kind.strip_prefix("reforge.dataflow."))
        .unwrap_or(kind);
    Rule::from_name(normalized).ok_or_else(|| {
        anyhow!(
            "unknown detection kind '{kind}'; expected one of: {}",
            known_detection_kinds().join(", ")
        )
    })
}

fn path_matches(rule_path: &str, detection_path: &str, root: &str) -> bool {
    let rule_path = normalize_control_path(rule_path);
    let detection_path = normalize_control_path(detection_path);
    let detection_relative = relative_to_root(detection_path.as_str(), root);

    rule_path == detection_path || rule_path == detection_relative
}

fn relative_to_root<'a>(path: &'a str, root: &str) -> &'a str {
    path.strip_prefix(root)
        .and_then(|suffix| suffix.strip_prefix('/'))
        .unwrap_or(path)
}

fn normalize_control_path(path: &str) -> String {
    crate::pathing::normalize_path_text(path)
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

fn display_path(path: &Path) -> String {
    crate::pathing::display_path(path)
}

fn known_detection_kinds() -> Vec<String> {
    Rule::ALL.iter().copied().map(serialized_rule).collect()
}

#[cfg(test)]
#[path = "detection_control/tests.rs"]
mod tests;
