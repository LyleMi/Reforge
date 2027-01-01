use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use reforge_engine::api::{
    AGENT_GUARD_RULE_PROFILE, Config, DEFAULT_RULE_PROFILE, FULL_RULE_PROFILE, LayeredConfig,
    LayeredConfigOptions,
};
use serde::Serialize;

use crate::fs_util::{
    ancestor_config_candidates, dir_of_path, is_regular_non_symlink_file, strip_utf8_bom,
    write_text_output,
};
use crate::{CONFIG_NAME, InitProfile, TextFormatArg};

#[derive(Debug, Args)]
pub(crate) struct ConfigCommand {
    #[command(subcommand)]
    command: ConfigSubcommand,
}

#[derive(Debug, Subcommand)]
enum ConfigSubcommand {
    /// Validate a discovered or explicit configuration.
    Validate(ConfigPath),
    /// Show final effective values and their sources.
    Show(ConfigShow),
}

#[derive(Debug, Args)]
struct ConfigPath {
    #[arg(default_value = ".")]
    path: PathBuf,
    #[arg(long)]
    config: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ConfigShow {
    #[command(flatten)]
    source: ConfigPath,
    #[arg(long = "set", value_name = "KEY=VALUE")]
    overrides: Vec<String>,
    #[arg(long, value_enum, default_value_t = TextFormatArg::Human)]
    output: TextFormatArg,
}

#[derive(Debug, Serialize)]
struct EffectiveConfigView {
    config_file: Option<String>,
    values: serde_json::Value,
    sources: BTreeMap<String, String>,
    #[serde(skip)]
    pretty_toml: String,
}

pub(crate) fn run(command: ConfigCommand) -> Result<()> {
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
            let values = layered.effective_json()?;
            let pretty_toml = layered.effective_toml_pretty()?;
            render_config_view(
                &EffectiveConfigView {
                    config_file: path.map(|path| path.display().to_string()),
                    values,
                    sources: layered.sources,
                    pretty_toml,
                },
                show.output,
            )
        }
    }
}

pub(crate) fn validate_discovered_config(
    explicit: Option<&Path>,
    target: &Path,
) -> Result<Option<PathBuf>> {
    let (path, _) = resolve_analyze_config(explicit, target, &[], false)?;
    Ok(path)
}

pub(crate) fn resolve_analyze_config(
    explicit: Option<&Path>,
    target: &Path,
    overrides: &[String],
    materialize_preset_thresholds: bool,
) -> Result<(Option<PathBuf>, LayeredConfig)> {
    let (path, text) = load_config_text(explicit, target)?;
    resolve_layered_config(
        path,
        text.as_deref(),
        overrides,
        false,
        materialize_preset_thresholds,
    )
}

pub(crate) fn resolve_check_config(
    path: Option<PathBuf>,
    raw_text: Option<&str>,
    overrides: &[String],
    clear_base_rule_declarations: bool,
) -> Result<(Option<PathBuf>, LayeredConfig)> {
    resolve_layered_config(
        path,
        raw_text,
        overrides,
        clear_base_rule_declarations,
        false,
    )
}

fn resolve_layered_config(
    path: Option<PathBuf>,
    raw_text: Option<&str>,
    overrides: &[String],
    clear_base_rule_declarations: bool,
    materialize_preset_thresholds: bool,
) -> Result<(Option<PathBuf>, LayeredConfig)> {
    let source_label = path.as_ref().map(|p| format!("config {}", p.display()));
    let default_profile = (!clear_base_rule_declarations).then_some(DEFAULT_RULE_PROFILE);
    let layered = Config::resolve_layered(LayeredConfigOptions {
        default_profile,
        configured_toml: path.as_ref().and(raw_text),
        config_source_label: source_label.as_deref(),
        overrides,
        clear_base_rule_declarations,
        materialize_preset_thresholds,
    })?;
    Ok((path, layered))
}

pub(crate) fn load_config_text(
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
            Some(strip_utf8_bom(&raw).to_owned())
        }
        None => None,
    };
    Ok((path, text))
}

pub(crate) fn init_config(profile: InitProfile) -> Result<String> {
    let profile_name = match profile {
        InitProfile::AgentGuard => AGENT_GUARD_RULE_PROFILE,
        InitProfile::Starter => DEFAULT_RULE_PROFILE,
        InitProfile::Full => FULL_RULE_PROFILE,
    };
    Config::render_init_toml(profile_name)
}

pub(crate) fn discover_config(target: &Path) -> Option<PathBuf> {
    ancestor_config_candidates(dir_of_path(target), None)
        .into_iter()
        .find(|candidate| is_regular_non_symlink_file(candidate))
}

fn render_config_view(view: &EffectiveConfigView, format: TextFormatArg) -> Result<()> {
    let rendered = match format {
        TextFormatArg::Json => serde_json::to_string_pretty(view)?,
        TextFormatArg::Human => {
            use std::fmt::Write as _;
            let mut out = String::new();
            let _ = writeln!(out, "{}", view.pretty_toml);
            let _ = writeln!(out, "Sources:");
            for (key, source) in &view.sources {
                let _ = writeln!(out, "  {key}: {source}");
            }
            out
        }
    };
    write_text_output(None, &rendered)
}

pub(crate) fn config_destination(path: &Path) -> PathBuf {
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
    use crate::test_support::TestGitRepo;

    #[test]
    fn discover_config_stops_at_git_root_normalizes_dotdot_and_strips_bom() {
        let outer = TestGitRepo::temp_dir("discover-cfg");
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
        let _ = std::fs::remove_dir_all(&outer);
    }
}
