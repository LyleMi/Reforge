use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::execution::{
    DEFAULT_MIN_DUPLICATE_FILE_LINES, EffectiveConfig, ScopeConfig, ThresholdField,
    ThresholdPreset, ThresholdSettings,
};
use crate::model::Rule;

mod architecture;
pub(crate) mod diff;
pub use architecture::SurfaceRatchets;
pub(crate) use architecture::{
    ArchitectureConfig, CapabilityAstPatternConfig, CapabilityRuleConfig, LayerRuleConfig,
};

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
    pub(crate) enforce: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct RawCodebaseConfig {
    pub(crate) preset: Option<ThresholdPreset>,
    pub(crate) max_file_lines: Option<i64>,
    pub(crate) min_duplicate_file_lines: Option<i64>,
    pub(crate) max_function_lines: Option<i64>,
    pub(crate) max_function_complexity: Option<i64>,
    pub(crate) max_nesting_depth: Option<i64>,
    pub(crate) max_type_lines: Option<i64>,
    pub(crate) max_type_members: Option<i64>,
}

impl RawCodebaseConfig {
    fn threshold(&self, field: ThresholdField) -> Option<i64> {
        match field {
            ThresholdField::FileLines => self.max_file_lines,
            ThresholdField::FunctionLines => self.max_function_lines,
            ThresholdField::FunctionComplexity => self.max_function_complexity,
            ThresholdField::NestingDepth => self.max_nesting_depth,
            ThresholdField::TypeLines => self.max_type_lines,
            ThresholdField::TypeMembers => self.max_type_members,
        }
    }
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
    pub(crate) suppressions: Vec<ConfigSuppression>,
    pub(crate) architecture: ArchitectureConfig,
}

impl ConfigFile {
    pub(crate) fn explicit_threshold(&self, field: ThresholdField) -> Option<usize> {
        match field {
            ThresholdField::FileLines => self.max_file_lines,
            ThresholdField::FunctionLines => self.max_function_lines,
            ThresholdField::FunctionComplexity => self.max_function_complexity,
            ThresholdField::NestingDepth => self.max_nesting_depth,
            ThresholdField::TypeLines => self.max_type_lines,
            ThresholdField::TypeMembers => self.max_type_members,
        }
    }

    fn set_explicit_threshold(&mut self, field: ThresholdField, value: usize) {
        match field {
            ThresholdField::FileLines => self.max_file_lines = Some(value),
            ThresholdField::FunctionLines => self.max_function_lines = Some(value),
            ThresholdField::FunctionComplexity => self.max_function_complexity = Some(value),
            ThresholdField::NestingDepth => self.max_nesting_depth = Some(value),
            ThresholdField::TypeLines => self.max_type_lines = Some(value),
            ThresholdField::TypeMembers => self.max_type_members = Some(value),
        }
    }

    pub(crate) fn effective_thresholds(&self) -> ThresholdSettings {
        let mut settings = self.preset.unwrap_or_default().thresholds();
        for field in ThresholdField::ALL {
            if let Some(value) = self.explicit_threshold(field) {
                field.set(&mut settings, value);
            }
        }
        settings
    }

    pub(crate) fn effective_min_duplicate_file_lines(&self) -> usize {
        self.min_duplicate_file_lines
            .unwrap_or(DEFAULT_MIN_DUPLICATE_FILE_LINES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigSuppression {
    pub rule: Rule,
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

    let suppressions = build_suppressions(raw_suppressions)?;
    architecture::validate_architecture_config(&architecture)?;

    let mut config = ConfigFile {
        preset: codebase.preset,
        min_duplicate_file_lines,
        suppressions,
        architecture,
        ..ConfigFile::default()
    };
    for field in ThresholdField::ALL {
        if let Some(value) = parse_positive_opt(codebase.threshold(field), field.toml_key())? {
            config.set_explicit_threshold(field, value);
        }
    }
    Ok(config)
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
        .map(|entry| (entry.rule.as_str(), entry.kind))
        .collect::<BTreeMap<_, _>>();
    raw_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let Some(&rule) = registered.get(item.rule.as_str()) else {
                bail!(
                    "unknown suppression rule `{}` at suppressions[{index}].rule",
                    item.rule
                );
            };
            if item.path.trim().is_empty() {
                bail!("suppressions[{index}].path must be a non-empty string");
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
                    usize::try_from(number).with_context(|| {
                        format!("suppressions[{index}].line exceeds supported range")
                    })
                })
                .transpose()?;
            Ok(ConfigSuppression {
                rule,
                path: item.path,
                line,
                reason: item.reason,
            })
        })
        .collect()
}
