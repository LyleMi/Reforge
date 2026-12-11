use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, ValueEnum};
use reforge_engine::api::{Config, map as engine_map};

use super::{load_config, validate_config};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MapFormat {
    Markdown,
    Json,
}

#[derive(Debug, Args)]
pub(super) struct MapCommand {
    #[arg(default_value = ".")]
    path: PathBuf,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = MapFormat::Markdown)]
    output: MapFormat,
    #[arg(long)]
    output_file: Option<PathBuf>,
    #[arg(long)]
    include_hidden: bool,
    #[arg(long)]
    include_generated: bool,
    #[arg(long)]
    no_gitignore: bool,
    #[arg(long)]
    exclude_tests: bool,
    /// Exclude a root-relative path or glob. Repeat as needed; quote shell patterns.
    #[arg(long = "ignore-path")]
    ignore_paths: Vec<String>,
}

pub(super) fn run(command: MapCommand) -> Result<()> {
    let (_, config_value) = load_config(command.config.as_deref(), &command.path)?;
    validate_config(&config_value)?;
    let mut config = Config::parse_toml(&toml::to_string(&config_value)?)?;
    config.apply_scope_overrides(
        command.include_hidden,
        command.include_generated,
        command.no_gitignore,
        command.exclude_tests,
        &command.ignore_paths,
    );

    let workspace_map = engine_map::build_map(&engine_map::MapOptions {
        root: command.path,
        config,
    })?;
    let rendered = match command.output {
        MapFormat::Markdown => engine_map::render_markdown(&workspace_map),
        MapFormat::Json => format!("{}\n", serde_json::to_string_pretty(&workspace_map)?),
    };

    if let Some(path) = &command.output_file {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, rendered)?;
    } else {
        print!("{rendered}");
    }
    Ok(())
}
