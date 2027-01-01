use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::{DetectedEvidence, Rule, SuppressionSummary, UnusedConfigSuppression};

use crate::config::ConfigSuppression;
use crate::pathing::{
    display_path, normalize_control_path, paths_equal_normalized, strip_root_prefix,
    strip_verbatim_prefix,
};

const DIRECTIVE_PREFIX: &str = "reforge:";

#[derive(Debug, Default)]
pub(super) struct DetectionControlTelemetry {
    pub suppression_summary: SuppressionSummary,
}

pub(super) fn apply_detection_controls(
    detections: &mut Vec<DetectedEvidence>,
    sources: &[SourceFile],
    parsed_sources: &[ParsedSourceFile],
    root: &Path,
    config_suppressions: &[ConfigSuppression],
) -> Result<DetectionControlTelemetry> {
    let mut suppressions = Suppressions::load(root, sources, parsed_sources, config_suppressions)?;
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
    root: PathBuf,
    rules: Vec<SuppressionRule>,
}

impl Suppressions {
    fn load(
        root: &Path,
        sources: &[SourceFile],
        parsed_sources: &[ParsedSourceFile],
        config_suppressions: &[ConfigSuppression],
    ) -> Result<Self> {
        let suppression_root = if root.is_file() {
            root.parent().unwrap_or(root)
        } else {
            root
        };
        let root = strip_verbatim_prefix(suppression_root);
        let mut rules = Vec::new();

        for suppression in config_suppressions {
            let normalized_path = normalize_control_path(&suppression.path);
            let match_path = strip_root_prefix(Path::new(&suppression.path), &root)
                .map(|rel| normalize_control_path(&display_path(&rel)))
                .unwrap_or_else(|| normalized_path.clone());
            let label = match suppression.line {
                Some(line) => format!("{} @ {normalized_path}:{line}", suppression.rule.rule_id()),
                None => format!("{} @ {normalized_path}", suppression.rule.rule_id()),
            };
            rules.push(SuppressionRule {
                path: match_path,
                kinds: Some(BTreeSet::from([suppression.rule])),
                line: suppression.line,
                scope: SuppressionScope::Config,
                label: Some(label),
                matched: false,
            });
        }

        // Validate and load inline directives across ALL scanned files (not only files
        // that happened to emit detections on this run).
        let parsed_by_path: BTreeMap<&str, &ParsedSourceFile> = parsed_sources
            .iter()
            .map(|parsed| (parsed.file.display_path.as_str(), parsed))
            .collect();
        for file in sources {
            if !file.source.contains(DIRECTIVE_PREFIX) {
                continue;
            }
            let path = strip_root_prefix(Path::new(&file.display_path), &root)
                .map(|rel| normalize_control_path(&display_path(&rel)))
                .unwrap_or_else(|| normalize_control_path(&file.display_path));
            let parsed = parsed_by_path.get(file.display_path.as_str()).copied();
            rules.extend(parse_inline_suppressions(file, parsed, &path)?);
        }

        Ok(Self { root, rules })
    }

    fn match_and_mark(&mut self, detection: &DetectedEvidence) -> bool {
        let detection_path = normalize_control_path(&detection.path);
        let detection_relative = strip_root_prefix(Path::new(&detection.path), &self.root)
            .map(|rel| normalize_control_path(&display_path(&rel)));
        let mut suppressed = false;
        for rule in &mut self.rules {
            if rule.matches(detection, &detection_path, detection_relative.as_deref()) {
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
    fn matches(
        &self,
        detection: &DetectedEvidence,
        detection_path: &str,
        detection_relative: Option<&str>,
    ) -> bool {
        if let Some(kinds) = &self.kinds
            && !kinds.contains(&detection.kind)
        {
            return false;
        }
        let path_matched = paths_equal_normalized(self.path.as_str(), detection_path)
            || detection_relative
                .is_some_and(|relative| paths_equal_normalized(self.path.as_str(), relative));
        if !path_matched {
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

fn parse_inline_suppressions(
    file: &SourceFile,
    parsed: Option<&ParsedSourceFile>,
    normalized_path: &str,
) -> Result<Vec<SuppressionRule>> {
    let mut rules = Vec::new();
    let fallback = if parsed.is_some() {
        None
    } else {
        crate::index::parse_source_file_lenient(file.clone())
    };
    let Some(parsed) = parsed.or(fallback.as_ref()) else {
        return Ok(rules);
    };
    for (line_number, comment) in
        crate::lang::extract_comment_lines_in_tree(&parsed.tree, parsed.file.source.as_ref())
    {
        for directive in parse_directives(&comment)? {
            rules.push(SuppressionRule {
                path: normalized_path.to_string(),
                kinds: directive.kinds,
                line: Some(line_number),
                scope: directive.scope,
                label: None,
                matched: false,
            });
        }
    }
    Ok(rules)
}

#[derive(Debug)]
struct InlineDirective {
    scope: SuppressionScope,
    kinds: Option<BTreeSet<Rule>>,
}

fn parse_directives(comment_text: &str) -> Result<Vec<InlineDirective>> {
    let mut directives = Vec::new();
    for segment in comment_text.split(';') {
        let trimmed = segment.trim();
        let Some(after_prefix) = trimmed.strip_prefix(DIRECTIVE_PREFIX) else {
            continue;
        };
        if after_prefix.is_empty() || after_prefix.starts_with(char::is_whitespace) {
            continue;
        }
        let mut matched = false;
        let mut terminates_with_reason = false;
        for (name, scope) in [
            ("ignore-next-line", SuppressionScope::NextLine),
            ("ignore-file", SuppressionScope::File),
            ("ignore", SuppressionScope::SameLine),
        ] {
            if let Some(body) = directive_body(after_prefix, name) {
                terminates_with_reason = has_reason_clause(body);
                directives.push(InlineDirective {
                    scope,
                    kinds: parse_optional_kind_list(body)?,
                });
                matched = true;
                break;
            }
        }
        if !matched {
            let unknown = after_prefix.split_whitespace().next().unwrap_or_default();
            bail!(
                "unknown reforge directive 'reforge:{unknown}'; expected one of: reforge:ignore, reforge:ignore-next-line, reforge:ignore-file"
            );
        }
        if terminates_with_reason {
            break;
        }
    }

    Ok(directives)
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
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed == "--"
        || (trimmed.starts_with("--") && trimmed[2..].starts_with(char::is_whitespace))
    {
        return Ok(None);
    }
    let before_reason = strip_reason_clause(trimmed);
    let mut kinds = BTreeSet::new();
    let mut rest = before_reason;
    loop {
        let token_end = rest
            .find(|ch: char| ch == ',' || ch.is_whitespace())
            .unwrap_or(rest.len());
        let token = &rest[..token_end];
        if token.is_empty() {
            bail!("empty detection kind in list '{before_reason}'");
        }
        kinds.insert(parse_detection_kind(token)?);
        let after_token = rest[token_end..].trim_start();
        if let Some(after_comma) = after_token.strip_prefix(',') {
            rest = after_comma.trim_start();
            if rest.is_empty() {
                bail!("empty detection kind in list '{before_reason}'");
            }
        } else if !after_token.is_empty() {
            bail!(
                "unexpected trailing token '{after_token}' in detection kind list '{before_reason}'; separate multiple kinds with ',' or start a reason with '--'"
            );
        } else {
            break;
        }
    }
    Ok(Some(kinds))
}

fn has_reason_clause(text: &str) -> bool {
    strip_reason_clause(text).len() < text.len()
}

fn strip_reason_clause(text: &str) -> &str {
    for (idx, _) in text.match_indices("--") {
        let before_ok = idx == 0 || text[..idx].ends_with(char::is_whitespace);
        let after = &text[idx + 2..];
        let after_ok = after.is_empty() || after.starts_with(char::is_whitespace);
        if before_ok && after_ok {
            return text[..idx].trim_end();
        }
    }
    text
}

fn parse_detection_kind(kind: &str) -> Result<Rule> {
    let normalized = kind.strip_prefix("reforge.codebase.").unwrap_or(kind);
    Rule::from_name(normalized).ok_or_else(|| {
        anyhow!(
            "unknown detection kind '{kind}'; expected one of: {}",
            known_detection_kinds().join(", ")
        )
    })
}

fn known_detection_kinds() -> Vec<&'static str> {
    Rule::ALL.iter().copied().map(Rule::as_str).collect()
}

#[cfg(test)]
#[path = "detection_control/tests.rs"]
mod tests;
