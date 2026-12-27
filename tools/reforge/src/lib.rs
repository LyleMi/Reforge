use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use reforge_engine::api::{self, Analysis, AnalyzeOptions, Config};
use reforge_output::{OutputFormat, load_report, write_report};
use reforge_schema::Report;
use serde::Serialize;

mod check;
mod comments;
mod configuration;
mod gate;
mod hook;
mod map;
mod summary;
use configuration::*;

const CONFIG_NAME: &str = "reforge.toml";

#[derive(Debug, Parser)]
#[command(
    name = "reforge",
    version,
    about = "Analyze code through complementary Codebase and Dataflow analyses"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check changed files against repository structure and emit actionable hints.
    Check(check::CheckCommand),
    /// Export deterministic architectural truth tables (resources, routes, vocabularies, topology).
    Map(map::MapCommand),
    /// Pick comments or preview and apply explicitly selected comment cleanup.
    Comments(comments::CommentsCommand),
    /// Analyze a source tree and emit one combined report.
    Analyze(AnalyzeCommand),
    /// List rules and their analysis ownership.
    Rules(RulesCommand),
    /// Write a default versioned reforge.toml.
    Init(InitCommand),
    /// Inspect or validate configuration.
    Config(ConfigCommand),
    /// Run built-in cross-platform coding-agent lifecycle hooks.
    Hook(hook::HookCommand),
    /// Render Markdown step summaries from Reforge JSON reports.
    Summary(summary::SummaryCommand),
}

#[derive(Debug, Args)]
pub(crate) struct ScopeArgs {
    #[arg(default_value = ".")]
    pub(crate) path: PathBuf,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    #[arg(long)]
    pub(crate) include_hidden: bool,
    #[arg(long)]
    pub(crate) include_generated: bool,
    #[arg(long)]
    pub(crate) no_gitignore: bool,
    #[arg(long)]
    pub(crate) exclude_tests: bool,
    /// Exclude a root-relative path or glob. Repeat as needed; quote shell patterns.
    #[arg(long = "ignore-path")]
    pub(crate) ignore_paths: Vec<String>,
}

impl ScopeArgs {
    pub(crate) fn engine_config_from(&self, value: &toml::Value) -> Result<Config> {
        let mut config = Config::parse_toml(&toml::to_string(value)?)?;
        config.apply_scope_overrides(
            self.include_hidden,
            self.include_generated,
            self.no_gitignore,
            self.exclude_tests,
            &self.ignore_paths,
        );
        Ok(config)
    }

    pub(crate) fn engine_config_with_analyses(
        &self,
        value: &toml::Value,
        analyses: &[AnalysisArg],
    ) -> Result<Config> {
        let mut config = self.engine_config_from(value)?;
        if !analyses.is_empty() {
            config.set_enabled(analyses.iter().copied().map(Into::into).collect())?;
        }
        Ok(config)
    }

    pub(crate) fn load_engine_config(&self) -> Result<Config> {
        let (_, value) = load_config(self.config.as_deref(), &self.path)?;
        validate_config(&value)?;
        self.engine_config_from(&value)
    }
}

#[derive(Debug, Args)]
struct AnalyzeCommand {
    #[command(flatten)]
    scope: ScopeArgs,
    /// Select a core analysis. Repeat to combine analyses.
    #[arg(long, value_enum)]
    analysis: Vec<AnalysisArg>,
    /// Override a nested configuration key. Repeat as needed.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    overrides: Vec<String>,
    #[arg(long, value_enum)]
    output: Option<FormatArg>,
    #[arg(long)]
    output_file: Option<PathBuf>,
    /// Write the JSON report to an additional file from the same scan.
    #[arg(long)]
    json_output: Option<PathBuf>,
    /// Write the SARIF 2.1.0 report to an additional file from the same scan.
    #[arg(long)]
    sarif_output: Option<PathBuf>,
    /// Write the standalone HTML report to an additional file from the same scan.
    #[arg(long)]
    html_output: Option<PathBuf>,
    #[arg(long)]
    baseline: Option<PathBuf>,
    #[arg(long, value_enum, requires_if("new", "baseline"))]
    gate: Option<GateArg>,
    /// Explicit repository acceptance rule, including preview advisories. Repeat
    /// to select multiple rules; incomplete coverage also fails the gate.
    #[arg(long = "gate-rule", requires = "gate")]
    gate_rules: Vec<String>,
    #[arg(long)]
    reproducible: bool,
    /// Write Codebase raw metrics to a separate JSON sidecar.
    #[arg(long)]
    metrics_output: Option<PathBuf>,
    /// Write the complete Dataflow IR to a separate JSON sidecar.
    #[arg(long)]
    flow_ir_output: Option<PathBuf>,
    /// Write every source-read and syntax failure with its path to a JSON sidecar.
    #[arg(long)]
    diagnostics_output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RulesCommand {
    #[arg(long, value_enum)]
    analysis: Vec<AnalysisArg>,
    #[arg(long, value_enum, default_value_t = TextFormatArg::Human)]
    output: TextFormatArg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum InitProfile {
    AgentGuard,
    Starter,
    Full,
}

#[derive(Debug, Args)]
struct InitCommand {
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Rule profile to write into reforge.toml (default: agent-guard).
    #[arg(long, value_enum, default_value_t = InitProfile::AgentGuard)]
    profile: InitProfile,
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct ConfigCommand {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
enum AnalysisArg {
    Codebase,
    Dataflow,
}

impl From<AnalysisArg> for Analysis {
    fn from(value: AnalysisArg) -> Self {
        match value {
            AnalysisArg::Codebase => Analysis::Codebase,
            AnalysisArg::Dataflow => Analysis::Dataflow,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FormatArg {
    Human,
    Html,
    Json,
    Sarif,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TextFormatArg {
    Human,
    Json,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum GateArg {
    New,
    All,
}

#[derive(Debug, Serialize)]
struct EffectiveConfigView {
    config_file: Option<String>,
    values: toml::Value,
    sources: BTreeMap<String, String>,
}

#[derive(Debug)]
pub enum CliError {
    /// CLI usage/argument error (exit code 2).
    Clap(clap::Error),
    /// Findings or gate failure after a valid check/analysis (exit code 1).
    GateFailure(anyhow::Error),
    /// Invalid configuration, missing file, git, IO, or runtime error (exit code 2).
    Runtime(anyhow::Error),
}

impl CliError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Clap(error) => ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2)),
            Self::GateFailure(_) => ExitCode::from(1),
            Self::Runtime(_) => ExitCode::from(2),
        }
    }

    pub fn report_and_exit_code(self) -> ExitCode {
        match self {
            Self::Clap(error) => {
                let code = ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
                if let Err(io_err) = error.print()
                    && io_err.kind() != ErrorKind::BrokenPipe
                {
                    let _ = writeln!(std::io::stderr(), "{io_err}");
                }
                code
            }
            Self::GateFailure(error) => {
                let _ = writeln!(std::io::stderr(), "Error: {error:?}");
                ExitCode::from(1)
            }
            Self::Runtime(error) => {
                let _ = writeln!(std::io::stderr(), "Error: {error:?}");
                ExitCode::from(2)
            }
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clap(error) => write!(f, "{error}"),
            Self::GateFailure(error) | Self::Runtime(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Clap(error) => Some(error),
            Self::GateFailure(error) | Self::Runtime(error) => Some(error.as_ref()),
        }
    }
}

pub fn run_from<I, T>(args: I) -> std::result::Result<(), CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            if let Err(io_err) = error.print()
                && io_err.kind() != ErrorKind::BrokenPipe
            {
                return Err(CliError::Runtime(io_err.into()));
            }
            return Ok(());
        }
        Err(error) => return Err(CliError::Clap(error)),
    };
    dispatch(cli)
}

fn dispatch(cli: Cli) -> std::result::Result<(), CliError> {
    match cli.command {
        Command::Check(command) => check::run(command),
        Command::Map(command) => map::run(command).map_err(CliError::Runtime),
        Command::Comments(command) => comments::run(command).map_err(CliError::Runtime),
        Command::Analyze(command) => analyze(command),
        Command::Rules(command) => rules(command).map_err(CliError::Runtime),
        Command::Init(command) => init(command).map_err(CliError::Runtime),
        Command::Config(command) => config(command).map_err(CliError::Runtime),
        Command::Hook(command) => hook::run(command).map_err(CliError::Runtime),
        Command::Summary(command) => summary::run(command).map_err(CliError::Runtime),
    }
}

fn validate_analyze_args(command: &AnalyzeCommand) -> Result<()> {
    if !command.gate_rules.is_empty() && command.gate.is_none() {
        bail!("--gate-rule requires --gate");
    }
    if matches!(command.gate, Some(GateArg::New)) && command.baseline.is_none() {
        bail!("--gate new requires --baseline");
    }
    Ok(())
}

fn analyze(command: AnalyzeCommand) -> std::result::Result<(), CliError> {
    let (report, baseline) = execute_analyze(&command).map_err(CliError::Runtime)?;
    let failures = gate_failures(&report, command.gate).map_err(CliError::Runtime)?;
    let selected_failures = gate::selected_rule_failures(
        &report,
        baseline.as_ref(),
        &command.gate_rules,
        command.gate,
    );
    let format = OutputFormat::infer(
        command.output.map(Into::into),
        command.output_file.as_deref(),
    );
    write_destination(command.output_file.as_deref(), &report, format).map_err(CliError::Runtime)?;
    write_sidecar_outputs(&command, &report).map_err(CliError::Runtime)?;
    if !selected_failures.is_empty() {
        return Err(CliError::GateFailure(anyhow!(
            "repository gate failed:\n{}",
            selected_failures.join("\n")
        )));
    }
    if failures > 0 {
        return Err(CliError::GateFailure(anyhow!(
            "analysis gate failed with {failures} issue(s)"
        )));
    }
    Ok(())
}

fn execute_analyze(command: &AnalyzeCommand) -> Result<(Report, Option<Report>)> {
    validate_analyze_args(command)?;
    let (_config_path, mut config) =
        load_config(command.scope.config.as_deref(), &command.scope.path)?;
    for value in &command.overrides {
        apply_override(&mut config, value)?;
    }
    validate_config(&config)?;
    if command.gate.is_some() && command.gate_rules.is_empty() {
        let enforced_empty = value_at(&config, "rules.enforce")
            .and_then(toml::Value::as_array)
            .is_none_or(Vec::is_empty);
        if enforced_empty {
            bail!(
                "--gate invoked with zero enforceable rules; configure `rules.enforce` in reforge.toml or pass at least one `--gate-rule <RULE_ID>`"
            );
        }
    }
    let engine_config = command
        .scope
        .engine_config_with_analyses(&config, &command.analysis)?;
    if command.flow_ir_output.is_some() && !engine_config.enabled().contains(&Analysis::Dataflow) {
        bail!("--flow-ir-output requires the dataflow analysis");
    }
    let loaded_baseline = command.baseline.as_deref().map(load_report).transpose()?;
    let mut report = run_analysis(command, engine_config)?;
    let baseline = attach_loaded_baseline(&mut report, loaded_baseline)?;
    Ok((report, baseline))
}

fn write_sidecar_outputs(command: &AnalyzeCommand, report: &Report) -> Result<()> {
    for (destination, format) in [
        (command.json_output.as_deref(), OutputFormat::Json),
        (command.sarif_output.as_deref(), OutputFormat::Sarif),
        (command.html_output.as_deref(), OutputFormat::Html),
    ] {
        if let Some(path) = destination {
            write_destination(Some(path), report, format)?;
        }
    }
    Ok(())
}

fn run_analysis(command: &AnalyzeCommand, config: Config) -> Result<Report> {
    api::analyze(&AnalyzeOptions {
        root: command.scope.path.clone(),
        config,
        reproducible: command.reproducible,
        metrics_output: command.metrics_output.clone(),
        flow_ir_output: command.flow_ir_output.clone(),
        diagnostics_output: command.diagnostics_output.clone(),
    })
}

pub(crate) fn compare_reports(
    report: &Report,
    baseline: &Report,
) -> Result<reforge_schema::BaselineComparison> {
    report.compare_to(baseline)
}

fn attach_loaded_baseline(
    report: &mut Report,
    baseline: Option<Report>,
) -> Result<Option<Report>> {
    if let Some(baseline) = baseline {
        report.baseline_comparison = Some(compare_reports(report, &baseline)?);
        return Ok(Some(baseline));
    }
    Ok(None)
}

fn gate_failures(report: &Report, gate: Option<GateArg>) -> Result<usize> {
    Ok(match gate {
        None => 0,
        Some(GateArg::All) => report
            .issues
            .iter()
            .filter(|issue| issue.kind == reforge_schema::IssueKind::Policy)
            .count(),
        Some(GateArg::New) => {
            let comparison = report
                .baseline_comparison
                .as_ref()
                .context("--gate new requires --baseline")?;
            let current_policy_failures = report
                .issues
                .iter()
                .filter(|issue| issue.kind == reforge_schema::IssueKind::Policy)
                .filter(|issue| {
                    comparison.issues.get(&issue.id).is_some_and(|entry| {
                        matches!(
                            entry.state,
                            reforge_schema::BaselineState::New
                                | reforge_schema::BaselineState::Updated
                                | reforge_schema::BaselineState::Unknown
                        )
                    })
                })
                .map(|issue| issue.id.as_str())
                .collect::<BTreeSet<_>>();
            let absent_unknown_policy = comparison
                .issues
                .iter()
                .filter(|(id, entry)| {
                    entry.state == reforge_schema::BaselineState::Unknown
                        && entry
                            .reason
                            .as_deref()
                            .is_some_and(|reason| reason.starts_with("policy_issue:"))
                        && !current_policy_failures.contains(id.as_str())
                })
                .count();
            current_policy_failures.len() + absent_unknown_policy
        }
    })
}

fn rules(command: RulesCommand) -> Result<()> {
    let analyses = if command.analysis.is_empty() {
        BTreeSet::from([Analysis::Codebase, Analysis::Dataflow])
    } else {
        command.analysis.iter().copied().map(Into::into).collect()
    };
    let mut entries = api::rules(&analyses);
    if command.analysis.is_empty() {
        entries.extend(check::check_local_rule_entries());
        entries.sort_by(|left, right| left["rule"].as_str().cmp(&right["rule"].as_str()));
    }
    render_values(&entries, command.output)
}

fn init(command: InitCommand) -> Result<()> {
    let path = config_destination(&command.path);
    if path.exists() && !command.force {
        bail!(
            "{} already exists; use --force to replace it",
            path.display()
        );
    }
    ensure_parent_dir(&path)?;
    std::fs::write(&path, init_config(command.profile))?;
    println!("Wrote {}", path.display());
    Ok(())
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

pub(crate) fn write_stdout_bytes(bytes: &[u8]) -> Result<()> {
    match std::io::stdout().lock().write_all(bytes) {
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

pub(crate) fn write_text_output(path: Option<&Path>, rendered: &str) -> Result<()> {
    if let Some(path) = path {
        ensure_parent_dir(path)?;
        std::fs::write(path, rendered)?;
    } else {
        write_stdout_bytes(rendered.as_bytes())?;
    }
    Ok(())
}

fn write_destination(path: Option<&Path>, report: &Report, format: OutputFormat) -> Result<()> {
    let result = if let Some(path) = path {
        ensure_parent_dir(path)?;
        write_report(File::create(path)?, report, format)
    } else {
        write_report(std::io::stdout().lock(), report, format)
    };
    match result {
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        result => result,
    }
}

impl From<FormatArg> for OutputFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Human => Self::Human,
            FormatArg::Html => Self::Html,
            FormatArg::Json => Self::Json,
            FormatArg::Sarif => Self::Sarif,
        }
    }
}

#[cfg(test)]
#[path = "unit_tests.rs"]
mod tests;
