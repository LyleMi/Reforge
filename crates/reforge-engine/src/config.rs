use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::execution::{
    CODEBASE_INT_THRESHOLD_KEYS, ChurnMode, DEFAULT_MIN_DUPLICATE_FILE_LINES, EffectiveConfig,
    ThresholdPreset, ThresholdSettings,
};

mod architecture;
pub(crate) mod diff;
pub(crate) use architecture::{
    ArchitectureConfig, CapabilityAstPatternConfig, CapabilityRuleConfig, LayerRuleConfig,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct ScopeConfig {
    pub(crate) include_hidden: bool,
    pub(crate) include_generated: bool,
    pub(crate) no_gitignore: bool,
    pub(crate) exclude_tests: bool,
    pub(crate) ignore_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawAnalysisConfig {
    pub(crate) enabled: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawRulesConfig {
    pub(crate) profile: Option<String>,
    pub(crate) enable: Option<Vec<String>>,
    pub(crate) disable: Vec<String>,
    pub(crate) enforce: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawCodebaseConfig {
    pub(crate) preset: Option<String>,
    pub(crate) max_file_lines: Option<i64>,
    pub(crate) min_duplicate_file_lines: Option<i64>,
    pub(crate) max_function_lines: Option<i64>,
    pub(crate) max_function_complexity: Option<i64>,
    pub(crate) max_nesting_depth: Option<i64>,
    pub(crate) max_type_lines: Option<i64>,
    pub(crate) max_type_members: Option<i64>,
    pub(crate) churn: Option<String>,
    pub(crate) churn_window_days: Option<i64>,
    pub(crate) churn_max_commit_lines: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawSuppressionConfig {
    pub(crate) rule: String,
    pub(crate) path: String,
    pub(crate) line: Option<i64>,
    pub(crate) reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawReforgeToml {
    pub(crate) version: Option<i64>,
    #[serde(default)]
    pub(crate) analysis: RawAnalysisConfig,
    #[serde(default)]
    pub(crate) scope: ScopeConfig,
    #[serde(default)]
    pub(crate) rules: RawRulesConfig,
    #[serde(default)]
    pub(crate) codebase: RawCodebaseConfig,
    #[serde(default)]
    pub(crate) architecture: ArchitectureConfig,
    #[serde(default)]
    pub(crate) suppressions: Vec<RawSuppressionConfig>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ConfigFile {
    pub(crate) preset: Option<ThresholdPreset>,
    pub(crate) max_file_lines: Option<usize>,
    pub(crate) min_duplicate_file_lines: Option<usize>,
    pub(crate) max_function_lines: Option<usize>,
    pub(crate) max_function_complexity: Option<usize>,
    pub(crate) max_nesting_depth: Option<usize>,
    pub(crate) max_type_lines: Option<usize>,
    pub(crate) max_type_members: Option<usize>,
    pub(crate) churn: Option<ChurnMode>,
    pub(crate) churn_window_days: Option<usize>,
    pub(crate) churn_max_commit_lines: Option<usize>,
    pub(crate) suppressions: Vec<ConfigSuppression>,
    pub(crate) architecture: ArchitectureConfig,
}

impl ConfigFile {
    pub(crate) fn explicit_integer_thresholds(&self) -> [Option<usize>; 6] {
        [
            self.max_file_lines,
            self.max_function_lines,
            self.max_function_complexity,
            self.max_nesting_depth,
            self.max_type_lines,
            self.max_type_members,
        ]
    }

    pub(crate) fn effective_thresholds(&self) -> ThresholdSettings {
        let mut settings = self.preset.unwrap_or_default().thresholds();
        apply_opt(&mut settings.max_file_lines, self.max_file_lines);
        apply_opt(&mut settings.max_function_lines, self.max_function_lines);
        apply_opt(
            &mut settings.max_function_complexity,
            self.max_function_complexity,
        );
        apply_opt(&mut settings.max_nesting_depth, self.max_nesting_depth);
        apply_opt(&mut settings.max_type_lines, self.max_type_lines);
        apply_opt(&mut settings.max_type_members, self.max_type_members);
        settings
    }

    pub(crate) fn effective_min_duplicate_file_lines(&self) -> usize {
        self.min_duplicate_file_lines
            .unwrap_or(DEFAULT_MIN_DUPLICATE_FILE_LINES)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct ConfigSuppression {
    #[serde(default)]
    pub rule: Option<String>,
    pub kind: Option<String>,
    pub path: String,
    pub line: Option<usize>,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedConfig {
    pub(crate) args: EffectiveConfig,
    pub(crate) suppressions: Vec<ConfigSuppression>,
    pub(crate) architecture: ArchitectureConfig,
}

pub(crate) fn parse_raw_toml(value: &toml::Value) -> Result<RawReforgeToml> {
    let table = value
        .as_table()
        .context("reforge.toml root must be a table")?;
    let version = table
        .get("version")
        .and_then(toml::Value::as_integer)
        .context("reforge.toml must declare `version = 2`")?;
    if version != 2 {
        bail!("unsupported reforge.toml version {version}; expected version 2");
    }
    if table
        .get("analysis")
        .and_then(toml::Value::as_table)
        .is_some_and(|analysis| analysis.contains_key("lenses"))
    {
        bail!("`analysis.lenses` was removed; use `analysis.enabled`");
    }
    let raw = value
        .clone()
        .try_into::<RawReforgeToml>()
        .map_err(format_toml_de_error)?;
    let _ = raw.version;
    Ok(raw)
}

fn format_toml_de_error(err: toml::de::Error) -> anyhow::Error {
    let message = err.to_string();
    if let Some(after_unknown) = message.strip_prefix("unknown field `")
        && let Some((field, rest)) = after_unknown.split_once('`')
    {
        let full_key = rest
            .split_once("\nin `")
            .and_then(|(_, tail)| tail.split_once('`'))
            .map(|(prefix, _)| format!("{prefix}.{field}"))
            .unwrap_or_else(|| field.to_owned());
        return anyhow::anyhow!("unknown configuration key `{full_key}`: {message}");
    }
    anyhow::anyhow!("invalid reforge.toml configuration: {message}")
}

pub(crate) fn build_config_file(
    codebase: RawCodebaseConfig,
    architecture: ArchitectureConfig,
    raw_suppressions: Vec<RawSuppressionConfig>,
) -> Result<ConfigFile> {
    let preset = match codebase.preset.as_deref() {
        None => None,
        Some("strict") => Some(ThresholdPreset::Strict),
        Some("balanced") => Some(ThresholdPreset::Balanced),
        Some("relaxed") => Some(ThresholdPreset::Relaxed),
        Some(_) => bail!("codebase.preset must be one of strict, balanced, relaxed"),
    };
    let churn = match codebase.churn.as_deref() {
        None => None,
        Some("auto") => Some(ChurnMode::Auto),
        Some("on") => Some(ChurnMode::On),
        Some("off") => Some(ChurnMode::Off),
        Some(_) => bail!("codebase.churn must be one of auto, on, off"),
    };

    let min_duplicate_file_lines = codebase
        .min_duplicate_file_lines
        .map(|value| {
            if value <= 0 {
                bail!("codebase.min-duplicate-file-lines must be greater than zero");
            }
            usize::try_from(value)
                .context("codebase.min-duplicate-file-lines exceeds supported range")
        })
        .transpose()?;

    let mut parsed_ints = [None; 6];
    let raw_ints = [
        codebase.max_file_lines,
        codebase.max_function_lines,
        codebase.max_function_complexity,
        codebase.max_nesting_depth,
        codebase.max_type_lines,
        codebase.max_type_members,
    ];
    for (index, raw) in raw_ints.into_iter().enumerate() {
        if let Some(value) = raw {
            if value <= 0 {
                bail!(
                    "{} must be a positive integer",
                    CODEBASE_INT_THRESHOLD_KEYS[index]
                );
            }
            parsed_ints[index] = Some(
                usize::try_from(value)
                    .with_context(|| format!("{} exceeds supported range", CODEBASE_INT_THRESHOLD_KEYS[index]))?,
            );
        }
    }

    let churn_window_days =
        parse_positive_opt(codebase.churn_window_days, "codebase.churn-window-days")?;
    let churn_max_commit_lines = parse_positive_opt(
        codebase.churn_max_commit_lines,
        "codebase.churn-max-commit-lines",
    )?;

    let suppressions = build_suppressions(raw_suppressions)?;
    architecture::validate_architecture_config(&architecture)?;

    Ok(ConfigFile {
        preset,
        max_file_lines: parsed_ints[0],
        min_duplicate_file_lines,
        max_function_lines: parsed_ints[1],
        max_function_complexity: parsed_ints[2],
        max_nesting_depth: parsed_ints[3],
        max_type_lines: parsed_ints[4],
        max_type_members: parsed_ints[5],
        churn,
        churn_window_days,
        churn_max_commit_lines,
        suppressions,
        architecture,
    })
}

fn parse_positive_opt(value: Option<i64>, key: &str) -> Result<Option<usize>> {
    value
        .map(|number| {
            if number <= 0 {
                bail!("{key} must be a positive integer");
            }
            usize::try_from(number).with_context(|| format!("{key} exceeds supported range"))
        })
        .transpose()
}

fn build_suppressions(raw_items: Vec<RawSuppressionConfig>) -> Result<Vec<ConfigSuppression>> {
    if raw_items.is_empty() {
        return Ok(Vec::new());
    }
    let registered = crate::manifest::rule_registry()
        .iter()
        .map(|entry| entry.rule.as_str())
        .collect::<BTreeSet<_>>();
    raw_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            if !registered.contains(item.rule.as_str()) {
                bail!(
                    "unknown suppression rule `{}` at suppressions[{index}].rule",
                    item.rule
                );
            }
            if item.reason.trim().is_empty() {
                bail!("suppressions[{index}].reason must be a non-empty string");
            }
            let line = item
                .line
                .map(|number| {
                    if number <= 0 {
                        bail!("suppressions[{index}].line must be a positive integer");
                    }
                    usize::try_from(number)
                        .with_context(|| format!("suppressions[{index}].line exceeds supported range"))
                })
                .transpose()?;
            let kind = item
                .rule
                .rsplit('.')
                .next()
                .unwrap_or(item.rule.as_str())
                .to_owned();
            Ok(ConfigSuppression {
                rule: Some(item.rule),
                kind: Some(kind),
                path: item.path,
                line,
                reason: item.reason,
            })
        })
        .collect()
}

fn apply_opt<T>(target: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *target = value;
    }
}
