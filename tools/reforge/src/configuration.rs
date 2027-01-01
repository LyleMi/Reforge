use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use reforge_engine::api::{self, Config, LayeredConfig, LayeredConfigOptions};

use super::{
    CONFIG_NAME, ConfigCommand, ConfigSubcommand, EffectiveConfigView, InitProfile, TextFormatArg,
    dir_of_path, write_text_output,
};

#[cfg(test)]
pub(crate) fn validate_config(value: &toml::Value) -> Result<()> {
    Config::from_toml_value(value)?;
    Ok(())
}

pub(super) fn config(command: ConfigCommand) -> Result<()> {
    match command.command {
        ConfigSubcommand::Validate(source) => {
            let path = validate_discovered_config(source.config.as_deref(), &source.path)?;
            let label = path.map_or_else(
                || "built-in defaults".into(),
                |path| path.display().to_string(),
            );
            write_text_output(None, &format!("Config valid: {label}\n"))?;
            Ok(())
        }
        ConfigSubcommand::Show(show) => {
            let (path, layered) = resolve_analyze_config(
                show.source.config.as_deref(),
                &show.source.path,
                &show.overrides,
                true,
            )?;
            render_config_view(
                &EffectiveConfigView {
                    config_file: path.map(|path| path.display().to_string()),
                    values: layered.effective_toml,
                    sources: layered.sources,
                },
                show.output,
            )
        }
    }
}

pub(super) fn validate_discovered_config(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<Option<PathBuf>> {
    let (path, _) = resolve_analyze_config(explicit, target, &[], false)?;
    Ok(path)
}

pub(super) fn resolve_analyze_config(
    explicit: Option<&Path>,
    target: &Path,
    overrides: &[String],
    materialize_preset_thresholds: bool,
) -> Result<(Option<PathBuf>, LayeredConfig)> {
    let (path, configured) = load_raw_config(explicit, target)?;
    let source_label = path.as_ref().map(|p| format!("config {}", p.display()));
    let layered = Config::resolve_layered(LayeredConfigOptions {
        default_profile: Some("starter"),
        configured: configured.as_ref(),
        config_source_label: source_label.as_deref(),
        overrides,
        clear_base_rule_declarations: false,
        materialize_preset_thresholds,
    })?;
    Ok((path, layered))
}

pub(super) fn resolve_check_config(
    path: Option<PathBuf>,
    raw_text: Option<&str>,
    overrides: &[String],
    clear_base_rule_declarations: bool,
) -> Result<(Option<PathBuf>, LayeredConfig)> {
    let configured = match (&path, raw_text) {
        (Some(path), Some(text)) => {
            let raw: toml::Value = toml::from_str(text)
                .with_context(|| format!("failed to parse configuration {}", path.display()))?;
            Some(raw)
        }
        _ => None,
    };
    let source_label = path.as_ref().map(|p| format!("config {}", p.display()));
    let default_profile = if clear_base_rule_declarations {
        None
    } else {
        Some("starter")
    };
    let layered = Config::resolve_layered(LayeredConfigOptions {
        default_profile,
        configured: configured.as_ref(),
        config_source_label: source_label.as_deref(),
        overrides,
        clear_base_rule_declarations,
        materialize_preset_thresholds: false,
    })?;
    Ok((path, layered))
}

pub(super) fn load_config_text(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<(Option<PathBuf>, Option<String>)> {
    let path = explicit
        .map(Path::to_owned)
        .or_else(|| discover_config(target));
    let text = match &path {
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read configuration {}", path.display()))?;
            Some(
                raw.strip_prefix('\u{feff}')
                    .map(str::to_owned)
                    .unwrap_or(raw),
            )
        }
        None => None,
    };
    Ok((path, text))
}

fn load_raw_config(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<(Option<PathBuf>, Option<toml::Value>)> {
    let (path, text) = load_config_text(explicit, target)?;
    let configured = match (&path, text) {
        (Some(path), Some(text)) => {
            let raw: toml::Value = toml::from_str(&text)
                .with_context(|| format!("failed to parse configuration {}", path.display()))?;
            Some(raw)
        }
        _ => None,
    };
    Ok((path, configured))
}

#[cfg(test)]
pub(super) fn value_at<'a>(root: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(root, |value, key| value.get(key))
}

pub(super) fn init_config(profile: InitProfile) -> String {
    let profile_name = match profile {
        InitProfile::AgentGuard => "agent-guard",
        InitProfile::Starter => "starter",
        InitProfile::Full => "full",
    };
    let mut value: toml::Value =
        toml::from_str(Config::DEFAULT_TOML).expect("engine defaults must be valid TOML");
    let selected = api::profile_rules(profile_name).expect("built-in init profile must exist");
    value["rules"]["enable"] =
        toml::Value::Array(selected.into_iter().map(toml::Value::String).collect());
    toml::to_string_pretty(&value).expect("init config must serialize as TOML")
}

pub(super) fn discover_config(target: &Path) -> Option<PathBuf> {
    let mut directory = crate::check::resolve_best_effort(dir_of_path(target));
    loop {
        let candidate = directory.join(CONFIG_NAME);
        if candidate
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_file())
        {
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
                        let capabilities = capability.capabilities.join("+");
                        format!("{language}={}[{capabilities}]", capability.maturity)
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
                    entry.maturity,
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
    fn discover_config_stops_at_git_root_normalizes_dotdot_and_strips_bom() {
        let outer = crate::check::TestGitRepo::temp_dir("discover-cfg");
        let (repo, sub) = (outer.join("repo"), outer.join("repo/sub"));
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(outer.join("reforge.toml"), "version = 2\n").unwrap();
        assert_eq!(discover_config(&sub), None);

        let repo_cfg = repo.join("reforge.toml");
        std::fs::write(&repo_cfg, "\u{feff}version = 2\n").unwrap();
        std::fs::write(sub.join("reforge.toml"), "version = 2\n").unwrap();
        let target = sub.join("..").join("nonexistent_dir").join("missing.rs");
        assert_eq!(
            discover_config(&target).and_then(|p| std::fs::canonicalize(p).ok()),
            std::fs::canonicalize(&repo_cfg).ok()
        );
        assert_eq!(
            load_config_text(Some(&repo_cfg), &repo)
                .unwrap()
                .1
                .as_deref(),
            Some("version = 2\n")
        );
        assert!(load_raw_config(Some(&repo_cfg), &repo).unwrap().1.is_some());
        let _ = std::fs::remove_dir_all(&outer);
    }
}
