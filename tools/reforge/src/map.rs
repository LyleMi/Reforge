use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, ValueEnum};
use reforge_engine::api::map as engine_map;

use super::{ScopeArgs, write_text_output};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MapFormat {
    Markdown,
    Json,
}

#[derive(Debug, Args)]
pub(super) struct MapCommand {
    #[command(flatten)]
    scope: ScopeArgs,
    #[arg(long, value_enum, default_value_t = MapFormat::Markdown)]
    output: MapFormat,
    #[arg(long)]
    output_file: Option<PathBuf>,
}

pub(super) fn run(command: MapCommand) -> Result<()> {
    let config = command.scope.load_engine_config()?;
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
