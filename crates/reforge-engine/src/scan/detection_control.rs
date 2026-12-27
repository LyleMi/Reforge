use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, anyhow, bail};

use crate::detectors::similarity::SourceFile;
use crate::model::{DetectedEvidence, Rule, SuppressionSummary, serialized_rule};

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
    let suppressions = Suppressions::load(root, detections, sources, config_suppressions)?;
    let mut telemetry = DetectionControlTelemetry::default();
    let mut retained = Vec::with_capacity(detections.len());

    for detection in detections.drain(..) {
        if suppressions.matches(&detection) {
            telemetry.suppression_summary.record(&detection);
        } else {
            retained.push(detection);
        }
    }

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
        detections: &[DetectedEvidence],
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
            rules.push(SuppressionRule {
                path: normalize_control_path(&suppression.path),
                kinds,
                line: suppression.line,
                scope: SuppressionScope::Config,
            });
        }

        let mut inline_rules = InlineRuleLoader::new(root.clone(), sources);
        rules.extend(inline_rules.load(detections)?);

        Ok(Self { root, rules })
    }

    fn matches(&self, detection: &DetectedEvidence) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.matches(detection, self.root.as_str()))
    }
}

#[derive(Debug)]
struct InlineRuleLoader<'a> {
    root: String,
    sources: BTreeMap<String, &'a str>,
    by_path: BTreeMap<String, Vec<SuppressionRule>>,
}

impl<'a> InlineRuleLoader<'a> {
    fn new(root: String, source_files: &'a [SourceFile]) -> Self {
        let mut sources = BTreeMap::new();
        for file in source_files {
            sources.insert(
                normalize_control_path(&file.display_path),
                file.source.as_ref(),
            );
            sources.insert(
                normalize_control_path(&display_path(&file.path)),
                file.source.as_ref(),
            );
        }
        Self {
            root,
            sources,
            by_path: BTreeMap::new(),
        }
    }

    fn load(&mut self, detections: &[DetectedEvidence]) -> Result<Vec<SuppressionRule>> {
        for detection in detections {
            let path = normalize_control_path(&detection.path);
            if self.by_path.contains_key(&path) {
                continue;
            }
            let relative = relative_to_root(&path, &self.root);
            let source = self
                .sources
                .get(&path)
                .or_else(|| self.sources.get(relative))
                .copied();
            let Some(source) = source else {
                self.by_path.insert(path, Vec::new());
                continue;
            };
            let path_rules = parse_inline_suppressions(&path, source)?;
            self.by_path.insert(path, path_rules);
        }

        Ok(std::mem::take(&mut self.by_path)
            .into_values()
            .flatten()
            .collect())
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

#[derive(Clone, Copy)]
struct CommentStyle {
    slash_slash: bool,
    hash: bool,
    c_block: bool,
    ps_block: bool,
    html_block: bool,
    rust_lifetimes: bool,
}

impl CommentStyle {
    fn for_path(path: &str) -> Self {
        match crate::lang::language_name_for_path(Path::new(path)) {
            Some("python" | "ruby" | "bash") => Self {
                slash_slash: false,
                hash: true,
                c_block: false,
                ps_block: false,
                html_block: false,
                rust_lifetimes: false,
            },
            Some("powershell") => Self {
                slash_slash: false,
                hash: true,
                c_block: false,
                ps_block: true,
                html_block: false,
                rust_lifetimes: false,
            },
            Some("php") => Self {
                slash_slash: true,
                hash: true,
                c_block: true,
                ps_block: false,
                html_block: true,
                rust_lifetimes: false,
            },
            Some("rust") => Self {
                slash_slash: true,
                hash: false,
                c_block: true,
                ps_block: false,
                html_block: false,
                rust_lifetimes: true,
            },
            Some("tsx") if path.ends_with(".vue") => Self {
                slash_slash: true,
                hash: false,
                c_block: true,
                ps_block: false,
                html_block: true,
                rust_lifetimes: false,
            },
            _ => Self {
                slash_slash: true,
                hash: false,
                c_block: true,
                ps_block: false,
                html_block: false,
                rust_lifetimes: false,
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
                });
            }
        }
    }
    Ok(rules)
}

fn extract_line_comment_segments(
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
        if let Some(offset) = rest.windows(needle.len()).position(|window| window == needle) {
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
            && !(self.style.rust_lifetimes && byte == b'\'' && is_rust_lifetime(self.bytes, self.pos))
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
    serde_json::from_value::<Rule>(serde_json::Value::String(normalized.to_string())).map_err(
        |_| {
            anyhow!(
                "unknown detection kind '{kind}'; expected one of: {}",
                known_detection_kinds().join(", ")
            )
        },
    )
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
mod tests {
    use super::*;
    use crate::evidence_analysis::DetectedEvidenceInput;
    use crate::model::{DetectedMeasurement, MetricId};

    fn large_file_detection(path: &str, line: usize) -> DetectedEvidence {
        DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LargeFile,
                path,
                Some(line),
                "large file",
                vec![DetectedMeasurement::threshold(
                    MetricId::FileLoc,
                    900,
                    800,
                    "lines",
                )],
            )
            .with_file_subject(),
        )
    }

    #[test]
    fn reads_in_memory_sources_ignores_strings_and_matches_comments() {
        let sources = vec![
            SourceFile::new(
                "src/string_only.rs",
                "const S: &str = \"// reforge:ignore-file\";\nfn f() {}\n",
            ),
            SourceFile::new(
                "src/commented.rs",
                "/* reforge:ignore-file large_file */\nfn f() {}\n",
            ),
            SourceFile::new(
                "src/python.py",
                "s = '# reforge:ignore-file'\n# reforge:ignore-next-line large_file\nx = 1\n",
            ),
        ];

        let mut detections = vec![
            large_file_detection("src/string_only.rs", 1),
            large_file_detection("src/commented.rs", 1),
            large_file_detection("src/python.py", 3),
        ];

        let telemetry =
            apply_detection_controls(&mut detections, &sources, Path::new("/nonexistent"), &[])
                .unwrap();
        assert_eq!(telemetry.suppression_summary.suppressed_count, 2);
        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].path, "src/string_only.rs");
    }

    #[test]
    fn rejects_unknown_inline_rule_names_instead_of_file_wide_ignore() {
        let sources = vec![SourceFile::new(
            "src/typo.rs",
            "// reforge:ignore-file largefile\nfn f() {}\n",
        )];
        let mut detections = vec![large_file_detection("src/typo.rs", 1)];
        let err =
            apply_detection_controls(&mut detections, &sources, Path::new("/nonexistent"), &[])
                .unwrap_err()
                .to_string();
        assert!(err.contains("unknown detection kind 'largefile'"), "{err}");
    }
}
