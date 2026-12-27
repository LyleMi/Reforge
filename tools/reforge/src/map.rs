use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, ValueEnum};
use reforge_engine::api::map as engine_map;

use super::{ScopeArgs, apply_override, load_config, validate_config, write_text_output};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MapFormat {
    Markdown,
    Json,
}

#[derive(Debug, Args)]
pub(super) struct MapCommand {
    #[command(flatten)]
    scope: ScopeArgs,
    /// Override a nested configuration key. Repeat as needed.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    overrides: Vec<String>,
    #[arg(long, value_enum, default_value_t = MapFormat::Markdown)]
    output: MapFormat,
    #[arg(long)]
    output_file: Option<PathBuf>,
}

pub(super) fn run(command: MapCommand) -> Result<()> {
    let (_, mut value) = load_config(command.scope.config.as_deref(), &command.scope.path)?;
    for item in &command.overrides {
        apply_override(&mut value, item)?;
    }
    validate_config(&value)?;
    let config = command.scope.engine_config_from(&value)?;
    let workspace_map = engine_map::build_map(&engine_map::MapOptions {
        root: command.scope.path,
        config,
    })?;
    let rendered = match command.output {
        MapFormat::Markdown => engine_map::render_markdown(&workspace_map),
        MapFormat::Json => format!("{}\n", serde_json::to_string_pretty(&workspace_map)?),
    };
    write_text_output(command.output_file.as_deref(), &rendered)
}
