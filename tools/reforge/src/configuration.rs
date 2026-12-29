use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use reforge_engine::api::{self, Config};
use reforge_schema::ANALYSIS_CODEBASE;

use super::{
    CONFIG_NAME, ConfigCommand, ConfigSubcommand, EffectiveConfigView, InitProfile, TextFormatArg,
    write_text_output,
};

pub(crate) fn validate_config(value: &toml::Value) -> Result<()> {
    Config::from_toml_value(value)?;
    Ok(())
}

pub(super) fn config(command: ConfigCommand) -> Result<()> {
    match command.command {
        ConfigSubcommand::Validate(source) => {
            let (path, value) = load_config(source.config.as_deref(), &source.path)?;
            validate_config(&value)?;
            println!(
                "Config valid: {}",
                path.map_or_else(
                    || "built-in defaults".into(),
                    |path| path.display().to_string()
                )
            );
            Ok(())
        }
        ConfigSubcommand::Show(show) => {
            let (path, configured, mut value) =
                load_config_parts(show.source.config.as_deref(), &show.source.path)?;
            let mut sources = effective_sources(&value, path.as_deref(), configured.as_ref());
            let mut explicit_profile = configured
                .as_ref()
                .is_some_and(Config::toml_declares_profile);
            for item in &show.overrides {
                let key = override_key(item).context("--set expects key=value")?;
                if Config::is_rules_profile_override_key(key) {
                    explicit_profile = true;
                } else if Config::is_rules_enable_override_key(key) && !explicit_profile {
                    Config::clear_toml_profile(&mut value);
                    sources.remove("rules.profile");
                }
                apply_override(&mut value, item)?;
                sources.insert(key.into(), "cli --set".into());
            }
            validate_config(&value)?;
            materialize_preset_thresholds(&mut value, &mut sources)?;
            render_config_view(
                &EffectiveConfigView {
                    config_file: path.map(|path| path.display().to_string()),
                    values: value,
                    sources,
                },
                show.output,
            )
        }
    }
}

pub(super) fn preset_thresholds(preset: &str) -> api::PresetDefaults {
    api::preset_defaults(preset)
        .unwrap_or_else(|| api::preset_defaults("balanced").expect("balanced preset must exist"))
}

#[cfg(test)]
pub(super) fn effective_config_with_preset(raw: &toml::Value) -> Result<toml::Value> {
    let mut effective: toml::Value =
        toml::from_str(default_config()).expect("built-in configuration must be valid");
    Config::prepare_toml_for_merge(&mut effective, raw);
    merge_config(&mut effective, raw.clone());
    let mut sources = BTreeMap::new();
    materialize_preset_thresholds(&mut effective, &mut sources)?;
    Ok(effective)
}

pub(super) fn materialize_preset_thresholds(
    value: &mut toml::Value,
    sources: &mut BTreeMap<String, String>,
) -> Result<()> {
    let preset = value
        .get(ANALYSIS_CODEBASE)
        .and_then(|value| value.get("preset"))
        .and_then(toml::Value::as_str)
        .unwrap_or("balanced")
        .to_owned();
    let thresholds = preset_thresholds(&preset);
    let preset_source = sources
        .get("codebase.preset")
        .map(String::as_str)
        .unwrap_or("built-in default");
    let source = format!("{preset} preset ({preset_source})");
    for &(key, threshold) in thresholds.integers {
        if value_at(value, key).is_none() {
            set_nested_value(value, key, toml::Value::Integer(threshold))?;
            sources.insert(key.into(), source.clone());
        }
    }
    Ok(())
}

fn set_nested_value(root: &mut toml::Value, key: &str, parsed: toml::Value) -> Result<()> {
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

pub(super) fn value_at<'a>(root: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(root, |value, key| value.get(key))
}

pub(crate) fn profile_rules_for(profile: &str) -> Option<Vec<String>> {
    api::profile_rules(profile)
}

pub(super) fn init_config(profile: InitProfile) -> String {
    let profile_name = match profile {
        InitProfile::AgentGuard => "agent-guard",
        InitProfile::Starter => "starter",
        InitProfile::Full => "full",
    };
    let mut value: toml::Value =
        toml::from_str(Config::DEFAULT_TOML).expect("engine defaults must be valid TOML");
    let selected = profile_rules_for(profile_name).expect("built-in init profile must exist");
    value["rules"]["enable"] =
        toml::Value::Array(selected.into_iter().map(toml::Value::String).collect());
    toml::to_string_pretty(&value).expect("init config must serialize as TOML")
}

static CLI_DEFAULT_CONFIG: LazyLock<String> = LazyLock::new(|| {
    let mut value: toml::Value =
        toml::from_str(Config::DEFAULT_TOML).expect("engine defaults must be valid TOML");
    value
        .get_mut("rules")
        .and_then(toml::Value::as_table_mut)
        .expect("engine defaults must have [rules] table")
        .insert("profile".into(), toml::Value::String("starter".into()));
    toml::to_string_pretty(&value).expect("CLI defaults must serialize as TOML")
});

pub(super) type RawConfigValue = toml::Value;

pub(super) fn default_config() -> &'static str {
    &CLI_DEFAULT_CONFIG
}

pub(super) fn default_config_value() -> RawConfigValue {
    toml::from_str(default_config()).expect("built-in configuration must be valid")
}

pub(super) fn load_config_from_text(
    path: PathBuf,
    text: &str,
) -> Result<(Option<PathBuf>, RawConfigValue)> {
    let mut defaults = default_config_value();
    let raw: toml::Value = toml::from_str(text)
        .with_context(|| format!("failed to parse configuration {}", path.display()))?;
    validate_config(&raw)?;
    Config::prepare_toml_for_merge(&mut defaults, &raw);
    merge_config(&mut defaults, raw);
    Ok((Some(path), defaults))
}

pub(super) fn load_config(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<(Option<PathBuf>, toml::Value)> {
    let (path, _, value) = load_config_parts(explicit, target)?;
    Ok((path, value))
}

pub(super) fn load_config_parts(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<(Option<PathBuf>, Option<toml::Value>, toml::Value)> {
    let path = explicit
        .map(Path::to_owned)
        .or_else(|| discover_config(target));
    let mut defaults: toml::Value =
        toml::from_str(default_config()).expect("built-in configuration must be valid");
    let configured = match &path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read configuration {}", path.display()))?;
            let raw: toml::Value = toml::from_str(&text)
                .with_context(|| format!("failed to parse configuration {}", path.display()))?;
            validate_config(&raw)?;
            Config::prepare_toml_for_merge(&mut defaults, &raw);
            merge_config(&mut defaults, raw.clone());
            Some(raw)
        }
        None => None,
    };
    Ok((path, configured, defaults))
}

pub(super) fn merge_config(target: &mut toml::Value, configured: toml::Value) {
    match (target, configured) {
        (toml::Value::Table(target), toml::Value::Table(configured)) => {
            for (key, value) in configured {
                if let Some(existing) = target.get_mut(&key) {
                    merge_config(existing, value);
                } else {
                    target.insert(key, value);
                }
            }
        }
        (target, configured) => *target = configured,
    }
}

pub(super) fn discover_config(target: &Path) -> Option<PathBuf> {
    let mut directory = if target.is_file() {
        target.parent()?.to_path_buf()
    } else {
        target.to_path_buf()
    };
    if !directory.is_absolute() {
        directory = std::env::current_dir().ok()?.join(directory);
    }
    if let Ok(canonical) = std::fs::canonicalize(&directory) {
        directory = api::strip_verbatim_prefix(&canonical);
    }
    loop {
        let candidate = directory.join(CONFIG_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        // Never escape above the repository `.git` root into unrelated parent configs.
        if directory.join(".git").exists() {
            return None;
        }
        if !directory.pop() {
            return None;
        }
    }
}

pub(super) fn override_key(item: &str) -> Option<&str> {
    item.split_once('=').map(|(key, _)| key.trim())
}

pub(super) fn apply_override(root: &mut toml::Value, input: &str) -> Result<()> {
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
    set_nested_value(root, key, parsed)
}

fn is_plain_bare_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

pub(super) fn effective_sources(
    config: &toml::Value,
    path: Option<&Path>,
    raw_configured: Option<&toml::Value>,
) -> BTreeMap<String, String> {
    let configured_label = path
        .map(|path| format!("config {}", path.display()))
        .unwrap_or_else(|| "built-in default".into());
    let mut configured = BTreeSet::<String>::new();
    if let Some(raw) = raw_configured {
        visit_leaf_paths(raw, "", &mut |key| {
            configured.insert(key.into());
        });
    }
    let mut output = BTreeMap::new();
    visit_leaf_paths(config, "", &mut |key| {
        let source = if configured.contains(key) {
            configured_label.as_str()
        } else {
            "built-in default"
        };
        output.insert(key.into(), source.into());
    });
    output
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

pub(super) fn render_rules(entries: &[api::RuleMetadata], format: TextFormatArg) -> Result<()> {
    let rendered = match format {
        TextFormatArg::Json => serde_json::to_string_pretty(entries)?,
        TextFormatArg::Human => {
            let mut out = String::new();
            for entry in entries {
                let subjects = entry.subjects.join(", ");
                let languages = entry
                    .languages
                    .iter()
                    .map(|(language, capability)| {
                        let maturity = rule_maturity_label(capability.maturity);
                        let capabilities = capability.capabilities.join("+");
                        format!("{language}={maturity}[{capabilities}]")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                use std::fmt::Write as _;
                let _ = writeln!(
                    out,
                    "{}\n  analysis: {}\n  family: {}\n  subjects: {}\n  maturity: {}\n  semantic version: {}\n  validation basis: {}\n  default enabled: {}\n  enforceable: {}\n  observation: {} ({})\n  description: {}\n  guidance: {}\n  languages: {}\n  measurements: {}\n",
                    entry.rule,
                    entry.analysis,
                    entry.family,
                    subjects,
                    rule_maturity_label(entry.maturity),
                    entry.semantic_version,
                    entry.validation_basis,
                    entry.default_enabled,
                    entry.enforceable,
                    entry.observation.source,
                    entry.observation.unit,
                    entry.description,
                    entry.guidance,
                    languages,
                    entry.measurements.join(", "),
                );
            }
            out
        }
    };
    write_text_output(None, &rendered)
}

fn rule_maturity_label(maturity: api::RuleMaturity) -> &'static str {
    match maturity {
        api::RuleMaturity::Preview => "preview",
        api::RuleMaturity::Stable => "stable",
    }
}

pub(super) fn render_config_view(view: &EffectiveConfigView, format: TextFormatArg) -> Result<()> {
    let rendered = match format {
        TextFormatArg::Json => serde_json::to_string_pretty(view)?,
        TextFormatArg::Human => {
            use std::fmt::Write as _;
            let mut out = String::new();
            let _ = writeln!(out, "{}", toml::to_string_pretty(&view.values)?);
            let _ = writeln!(out, "Sources:");
            for (key, source) in &view.sources {
                let _ = writeln!(out, "  {key}: {source}");
            }
            out
        }
    };
    write_text_output(None, &rendered)
}

pub(super) fn config_destination(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        path.to_path_buf()
    } else {
        path.join(CONFIG_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_config_stops_at_git_root() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let outer = std::env::temp_dir().join(format!(
            "reforge-discover-git-{}-{suffix}",
            std::process::id()
        ));
        let repo = outer.join("repo");
        let sub = repo.join("src/nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(outer.join("reforge.toml"), "version = 2\n").unwrap();

        assert_eq!(
            discover_config(&sub),
            None,
            "discover_config must stop at .git root and ignore outer reforge.toml"
        );

        let repo_cfg = repo.join("reforge.toml");
        std::fs::write(&repo_cfg, "version = 2\n").unwrap();
        assert_eq!(
            discover_config(&sub).and_then(|p| std::fs::canonicalize(p).ok()),
            std::fs::canonicalize(&repo_cfg).ok()
        );

        let _ = std::fs::remove_dir_all(&outer);
    }
}
