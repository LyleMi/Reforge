use super::*;

use std::sync::LazyLock;

pub(crate) fn validate_config(value: &toml::Value) -> Result<()> {
    Config::parse_toml(&toml::to_string(value)?)?;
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
            for item in &show.overrides {
                let key = item.split_once('=').context("--set expects key=value")?.0;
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

pub(super) struct PresetThresholds {
    pub(super) integers: &'static [(&'static str, i64)],
    pub(super) function_similarity: f64,
}

const STRICT_INT_THRESHOLDS: &[(&str, i64)] = &[
    ("codebase.max-file-lines", 600),
    ("codebase.max-dir-files", 30),
    ("codebase.min-similar-functions", 2),
    ("codebase.min-function-tokens", 60),
    ("codebase.max-function-lines", 60),
    ("codebase.max-function-complexity", 12),
    ("codebase.max-nesting-depth", 3),
    ("codebase.max-function-parameters", 4),
    ("codebase.max-type-lines", 200),
    ("codebase.max-type-members", 25),
    ("codebase.max-imports", 25),
    ("codebase.max-public-items", 20),
    ("codebase.max-functions-per-file", 35),
    ("codebase.max-functions-per-100-lines", 10),
    ("codebase.max-small-function-ratio", 65),
    ("codebase.min-module-functions", 16),
    ("codebase.min-clustered-function-percent", 40),
    ("codebase.min-repeated-literal-occurrences", 8),
    ("codebase.min-data-clump-occurrences", 3),
];

const BALANCED_INT_THRESHOLDS: &[(&str, i64)] = &[
    ("codebase.max-file-lines", 800),
    ("codebase.max-dir-files", 40),
    ("codebase.min-similar-functions", 3),
    ("codebase.min-function-tokens", 80),
    ("codebase.max-function-lines", 80),
    ("codebase.max-function-complexity", 15),
    ("codebase.max-nesting-depth", 4),
    ("codebase.max-function-parameters", 5),
    ("codebase.max-type-lines", 250),
    ("codebase.max-type-members", 30),
    ("codebase.max-imports", 35),
    ("codebase.max-public-items", 30),
    ("codebase.max-functions-per-file", 40),
    ("codebase.max-functions-per-100-lines", 12),
    ("codebase.max-small-function-ratio", 70),
    ("codebase.min-module-functions", 20),
    ("codebase.min-clustered-function-percent", 50),
    ("codebase.min-repeated-literal-occurrences", 12),
    ("codebase.min-data-clump-occurrences", 4),
];

const RELAXED_INT_THRESHOLDS: &[(&str, i64)] = &[
    ("codebase.max-file-lines", 1_200),
    ("codebase.max-dir-files", 60),
    ("codebase.min-similar-functions", 4),
    ("codebase.min-function-tokens", 120),
    ("codebase.max-function-lines", 120),
    ("codebase.max-function-complexity", 20),
    ("codebase.max-nesting-depth", 5),
    ("codebase.max-function-parameters", 6),
    ("codebase.max-type-lines", 400),
    ("codebase.max-type-members", 45),
    ("codebase.max-imports", 50),
    ("codebase.max-public-items", 45),
    ("codebase.max-functions-per-file", 60),
    ("codebase.max-functions-per-100-lines", 18),
    ("codebase.max-small-function-ratio", 80),
    ("codebase.min-module-functions", 30),
    ("codebase.min-clustered-function-percent", 60),
    ("codebase.min-repeated-literal-occurrences", 20),
    ("codebase.min-data-clump-occurrences", 6),
];

pub(super) fn preset_thresholds(preset: &str) -> PresetThresholds {
    match preset {
        "strict" => PresetThresholds {
            integers: STRICT_INT_THRESHOLDS,
            function_similarity: 0.88,
        },
        "relaxed" => PresetThresholds {
            integers: RELAXED_INT_THRESHOLDS,
            function_similarity: 0.90,
        },
        _ => PresetThresholds {
            integers: BALANCED_INT_THRESHOLDS,
            function_similarity: 0.85,
        },
    }
}

pub(super) fn effective_config_with_preset(raw: &toml::Value) -> Result<toml::Value> {
    let mut effective: toml::Value =
        toml::from_str(default_config()).expect("built-in configuration must be valid");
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
        .get("codebase")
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
    let sim_key = "codebase.function-similarity";
    if value_at(value, sim_key).is_none() {
        set_nested_value(
            value,
            sim_key,
            toml::Value::Float(thresholds.function_similarity),
        )?;
        sources.insert(sim_key.into(), source);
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

const STARTER_RULES: &[&str] = &[
    "reforge.codebase.large_file",
    "reforge.codebase.long_function",
    "reforge.codebase.dependency_cycle",
    "reforge.codebase.similar_functions",
];

static CLI_DEFAULT_CONFIG: LazyLock<String> = LazyLock::new(|| {
    let mut value: toml::Value =
        toml::from_str(Config::DEFAULT_TOML).expect("engine defaults must be valid TOML");
    value["rules"]["enable"] = toml::Value::Array(
        STARTER_RULES
            .iter()
            .map(|rule| toml::Value::String((*rule).into()))
            .collect(),
    );
    toml::to_string_pretty(&value).expect("CLI defaults must serialize as TOML")
});

pub(super) fn default_config() -> &'static str {
    &CLI_DEFAULT_CONFIG
}

pub(super) fn load_config(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<(Option<PathBuf>, toml::Value)> {
    let (path, _, value) = load_config_parts(explicit, target)?;
    Ok((path, value))
}

fn load_config_parts(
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
    loop {
        let candidate = directory.join(CONFIG_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !directory.pop() {
            return None;
        }
    }
}

pub(super) fn apply_override(root: &mut toml::Value, input: &str) -> Result<()> {
    let (key, raw_value) = input.split_once('=').context("--set expects key=value")?;
    if key.trim().is_empty() {
        bail!("--set key must not be empty");
    }
    let parsed = toml::from_str::<toml::Value>(&format!("value = {raw_value}"))
        .ok()
        .and_then(|document| document.get("value").cloned())
        .unwrap_or_else(|| toml::Value::String(raw_value.to_owned()));
    set_nested_value(root, key, parsed)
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

pub(super) fn render_values(values: &[serde_json::Value], format: TextFormatArg) -> Result<()> {
    let rendered = match format {
        TextFormatArg::Json => serde_json::to_string_pretty(values)?,
        TextFormatArg::Yaml => serde_yaml::to_string(values)?,
        TextFormatArg::Human => {
            let mut out = String::new();
            for entry in values {
                let subjects = entry["subjects"]
                    .as_array()
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| value.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let languages = entry["languages"]
                    .as_object()
                    .map(|values| {
                        values
                            .iter()
                            .map(|(language, capability)| {
                                let maturity = capability["maturity"].as_str().unwrap_or("unknown");
                                let capabilities = capability["capabilities"]
                                    .as_array()
                                    .map(|values| {
                                        values
                                            .iter()
                                            .filter_map(|value| value.as_str())
                                            .collect::<Vec<_>>()
                                            .join("+")
                                    })
                                    .unwrap_or_default();
                                format!("{language}={maturity}[{capabilities}]")
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                use std::fmt::Write as _;
                let _ = writeln!(
                    out,
                    "{}\n  analysis: {}\n  family: {}\n  subjects: {}\n  maturity: {}\n  semantic version: {}\n  validation basis: {}\n  default enabled: {}\n  enforceable: {}\n  observation: {} ({})\n  description: {}\n  guidance: {}\n  languages: {}\n  measurements: {}\n",
                    entry["rule"].as_str().unwrap_or_default(),
                    entry["analysis"].as_str().unwrap_or_default(),
                    entry["family"].as_str().unwrap_or_default(),
                    subjects,
                    entry["maturity"].as_str().unwrap_or_default(),
                    entry["semantic_version"].as_str().unwrap_or_default(),
                    entry["validation_basis"].as_str().unwrap_or_default(),
                    entry["default_enabled"].as_bool().unwrap_or_default(),
                    entry["enforceable"].as_bool().unwrap_or_default(),
                    entry["observation"]["source"].as_str().unwrap_or_default(),
                    entry["observation"]["unit"].as_str().unwrap_or_default(),
                    entry["description"].as_str().unwrap_or_default(),
                    entry["guidance"].as_str().unwrap_or_default(),
                    languages,
                    entry["measurements"]
                        .as_array()
                        .map(|values| values
                            .iter()
                            .filter_map(|value| value.as_str())
                            .collect::<Vec<_>>()
                            .join(", "))
                        .unwrap_or_default(),
                );
            }
            out
        }
    };
    write_text_output(None, &rendered)
}

pub(super) fn render_config_view(view: &EffectiveConfigView, format: TextFormatArg) -> Result<()> {
    let rendered = match format {
        TextFormatArg::Json => serde_json::to_string_pretty(view)?,
        TextFormatArg::Yaml => serde_yaml::to_string(view)?,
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
