use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, anyhow, bail};

use crate::index::{ParsedSourceFile, SourceFile};
use crate::model::{
    DetectedEvidence, Rule, SuppressionSummary, UnusedConfigSuppression, serialized_rule,
};

use crate::config::ConfigSuppression;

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
    root: String,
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
        let parsed_by_path: BTreeMap<&str, &ParsedSourceFile> = parsed_sources
            .iter()
            .map(|parsed| (parsed.file.display_path.as_str(), parsed))
            .collect();
        for file in sources {
            if !file.source.contains(DIRECTIVE_PREFIX) {
                continue;
            }
            let path = normalize_control_path(&file.display_path);
            let parsed = parsed_by_path.get(file.display_path.as_str()).copied();
            rules.extend(parse_inline_suppressions(file, parsed, &path)?);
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
        if let Some(directive) = parse_directive(&comment)? {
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

fn parse_directive(comment_text: &str) -> Result<Option<InlineDirective>> {
    let mut search_from = 0;
    while let Some(offset) = comment_text[search_from..].find(DIRECTIVE_PREFIX) {
        let start = search_from + offset;
        let prefix_text = comment_text[..start].trim();
        let at_directive_boundary = prefix_text.is_empty() || prefix_text.ends_with(';');
        let after_prefix = &comment_text[start + DIRECTIVE_PREFIX.len()..];
        if at_directive_boundary {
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
        }
        search_from = start + DIRECTIVE_PREFIX.len();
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
    let normalized = kind.strip_prefix("reforge.codebase.").unwrap_or(kind);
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
