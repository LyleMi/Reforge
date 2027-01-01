use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};

use crate::execution::{ThresholdField, ThresholdPreset};

use super::Config;
use super::rules::RULE_DECLARATION_KEYS;

/// Input options for resolving a layered Reforge configuration (built-in defaults,
/// optional repository `reforge.toml`, and CLI `--set KEY=VALUE` overrides).
#[derive(Debug, Clone, Default)]
pub struct LayeredConfigOptions<'a> {
    /// Default `rules.profile` applied when neither `configured_toml` nor `overrides`
    /// declare `rules.profile`, `rules.enable`, or `rules.enforce`.
    pub default_profile: Option<&'a str>,
    /// Optional raw repository `reforge.toml` text.
    pub configured_toml: Option<&'a str>,
    /// Human-readable source label for keys coming from `configured_toml` (e.g. `config <path>`).
    pub config_source_label: Option<&'a str>,
    /// CLI `--set KEY=VALUE` overrides applied on top of defaults and `configured_toml`.
    pub overrides: &'a [String],
    /// Clear `rules.{profile,enable,enforce}` from defaults and `configured_toml` before
    /// applying `overrides` (used by `check --rule` and `check` without a config file).
    pub clear_base_rule_declarations: bool,
    /// Materialize preset-derived integer thresholds into the effective view and `sources`.
    pub materialize_preset_thresholds: bool,
}

/// Result of resolving layered Reforge configuration with per-key provenance.
#[derive(Debug, Clone)]
pub struct LayeredConfig {
    pub config: Config,
    effective_toml: toml::Value,
    pub sources: BTreeMap<String, String>,
    pub rules_overridden: bool,
}

impl LayeredConfig {
    pub fn effective_json(&self) -> Result<serde_json::Value> {
        serde_json::to_value(&self.effective_toml)
            .context("failed to serialize effective configuration as JSON")
    }

    pub fn effective_toml_pretty(&self) -> Result<String> {
        toml::to_string_pretty(&self.effective_toml)
            .context("failed to render effective configuration as TOML")
    }
}

impl Config {
    /// Render a starter `reforge.toml` for the named built-in profile (`"agent-guard"`,
    /// `"starter"`, or `"full"`).
    pub fn render_init_toml(profile: &str) -> Result<String> {
        let selected = super::profile_rules(profile)
            .with_context(|| format!("unknown built-in profile `{profile}`"))?;
        let mut value: toml::Value =
            toml::from_str(Self::DEFAULT_TOML).expect("built-in engine defaults must be valid");
        set_nested_toml_value(
            &mut value,
            "rules.enable",
            toml::Value::Array(selected.into_iter().map(toml::Value::String).collect()),
        )?;
        toml::to_string_pretty(&value).context("failed to render init configuration as TOML")
    }

    /// Resolve layered configuration from built-in defaults, an optional repository
    /// `reforge.toml`, and CLI `--set KEY=VALUE` overrides, tracking per-key provenance.
    pub fn resolve_layered(options: LayeredConfigOptions<'_>) -> Result<LayeredConfig> {
        let mut effective: toml::Value = toml::from_str(Self::DEFAULT_TOML)
            .expect("built-in engine configuration must be valid");
        let configured_label = options.config_source_label.unwrap_or("config");
        let mut configured_keys = BTreeSet::<String>::new();
        let mut has_explicit_rule_decl = false;

        if let Some(raw_text) = options.configured_toml {
            let configured: toml::Value = toml::from_str(raw_text)
                .with_context(|| format!("failed to parse configuration ({configured_label})"))?;
            // Validate the raw repository config before merging so missing `version = 2`
            // or unknown keys fail immediately rather than inheriting defaults.
            let configured_has_rules = Self::validate_raw_value(&configured)?;
            if !options.clear_base_rule_declarations && configured_has_rules {
                has_explicit_rule_decl = true;
            }
            visit_leaf_paths(&configured, "", &mut |key| {
                configured_keys.insert(key.to_owned());
            });
            merge_toml_values(&mut effective, configured);
        }

        if options.clear_base_rule_declarations {
            for key in RULE_DECLARATION_KEYS {
                remove_toml_rule_key(&mut effective, key);
            }
        }

        let mut sources = BTreeMap::new();
        visit_leaf_paths(&effective, "", &mut |key| {
            let source = if configured_keys.contains(key) {
                configured_label
            } else {
                "built-in default"
            };
            sources.insert(key.to_owned(), source.to_owned());
        });

        let mut rules_overridden = false;
        for item in options.overrides {
            let (key, parsed_value) = parse_set_override(item)?;
            if key
                .strip_prefix("rules.")
                .is_some_and(|sub| RULE_DECLARATION_KEYS.contains(&sub))
            {
                rules_overridden = true;
                has_explicit_rule_decl = true;
            }
            set_nested_toml_value(&mut effective, key, parsed_value)?;
            sources.insert(key.to_owned(), "cli --set".into());
        }

        if let Some(profile) = options.default_profile
            && !options.clear_base_rule_declarations
            && !has_explicit_rule_decl
        {
            set_nested_toml_value(
                &mut effective,
                "rules.profile",
                toml::Value::String(profile.to_owned()),
            )?;
            sources.insert("rules.profile".into(), "built-in default".into());
        }

        let config = Self::from_toml_value(&effective)?;

        if options.materialize_preset_thresholds {
            materialize_preset_thresholds(
                config.preset.unwrap_or_default(),
                &mut effective,
                &mut sources,
            )?;
        }

        Ok(LayeredConfig {
            config,
            effective_toml: effective,
            sources,
            rules_overridden,
        })
    }
}

fn remove_toml_rule_key(value: &mut toml::Value, key: &str) {
    if let Some(rules) = value.get_mut("rules").and_then(toml::Value::as_table_mut) {
        rules.remove(key);
    }
}

fn merge_toml_values(target: &mut toml::Value, configured: toml::Value) {
    match (target, configured) {
        (toml::Value::Table(target), toml::Value::Table(configured)) => {
            for (key, value) in configured {
                if let Some(existing) = target.get_mut(&key) {
                    merge_toml_values(existing, value);
                } else {
                    target.insert(key, value);
                }
            }
        }
        (target, configured) => *target = configured,
    }
}

fn parse_set_override(input: &str) -> Result<(&str, toml::Value)> {
    let (key, raw_value) = input.split_once('=').context("--set expects key=value")?;
    let key = key.trim();
    if key.is_empty() {
        bail!("--set key must not be empty");
    }
    let trimmed = raw_value.trim();
    if trimmed.is_empty() {
        bail!("--set value for `{key}` must not be empty");
    }
    let parsed = match toml::from_str::<toml::Value>(&format!("value = {trimmed}")) {
        Ok(document) => document
            .get("value")
            .cloned()
            .with_context(|| format!("invalid TOML value `{trimmed}` for --set `{key}`"))?,
        Err(err) => {
            if is_plain_bare_identifier(trimmed) {
                toml::Value::String(trimmed.to_owned())
            } else {
                bail!("invalid TOML value `{trimmed}` for --set `{key}`: {err}");
            }
        }
    };
    Ok((key, parsed))
}

fn is_plain_bare_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

fn set_nested_toml_value(root: &mut toml::Value, key: &str, parsed: toml::Value) -> Result<()> {
    let mut current = root;
    let segments = key.split('.').collect::<Vec<_>>();
    for segment in &segments[..segments.len() - 1] {
        let table = current
            .as_table_mut()
            .with_context(|| format!("cannot set `{key}` because `{segment}` is not a table"))?;
        current = table
            .entry((*segment).to_owned())
            .or_insert_with(|| toml::Value::Table(Default::default()));
    }
    let table = current
        .as_table_mut()
        .with_context(|| format!("cannot set nested key `{key}`"))?;
    table.insert(segments[segments.len() - 1].to_owned(), parsed);
    Ok(())
}

fn toml_value_at<'a>(root: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(root, |value, key| value.get(key))
}

fn visit_leaf_paths(value: &toml::Value, prefix: &str, visitor: &mut impl FnMut(&str)) {
    if let Some(table) = value.as_table() {
        for (key, child) in table {
            let path = if prefix.is_empty() {
                key.into()
            } else {
                format!("{prefix}.{key}")
            };
            visit_leaf_paths(child, &path, visitor);
        }
    } else {
        visitor(prefix);
    }
}

fn materialize_preset_thresholds(
    preset: ThresholdPreset,
    value: &mut toml::Value,
    sources: &mut BTreeMap<String, String>,
) -> Result<()> {
    let thresholds = preset.thresholds();
    let preset_source = sources
        .get("codebase.preset")
        .map(String::as_str)
        .unwrap_or("built-in default");
    let source = format!("{} preset ({preset_source})", preset.as_str());
    for field in ThresholdField::ALL {
        let key = field.toml_key();
        if toml_value_at(value, key).is_none() {
            set_nested_toml_value(
                value,
                key,
                toml::Value::Integer(field.get(&thresholds) as i64),
            )?;
            sources.insert(key.into(), source.clone());
        }
    }
    Ok(())
}
