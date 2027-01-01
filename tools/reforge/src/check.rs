use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::Args;
use reforge_engine::api::{self, AnalyzeOptions, Config};
use reforge_schema::Report;

use crate::configuration::{load_config_text, resolve_check_config};
use crate::fs_util::{ancestor_config_candidates, write_text_output};

use super::{AnalysisArg, CliError, ScopeArgs, TextFormatArg, attach_loaded_baseline};

mod context;
mod filter;
mod git_diff;
mod guards;
mod hints;
mod output;
mod ratchets;
mod render;
mod rules;

use context::{CheckEvalContext, ParsedSourceCache};
pub(crate) use git_diff::{git_status_porcelain, try_resolve_git_root};
pub(crate) use output::{
    CheckCoverageSummary, CheckFinding, CheckOutput, CheckStatus, UnknownBaselineEntry,
};
pub(crate) use render::render_human_bounded;
pub(crate) use rules::check_local_rule_entries;

#[derive(Debug, Args)]
pub(super) struct CheckCommand {
    #[command(flatten)]
    scope: ScopeArgs,
    /// Git ref or range to diff against (for example HEAD~1 or main...HEAD).
    #[arg(long, conflicts_with_all = ["staged", "files"])]
    diff: Option<String>,
    /// Check only staged git index changes (useful in pre-commit hooks).
    #[arg(long, conflicts_with_all = ["diff", "files"])]
    staged: bool,
    /// Check explicit changed file paths without invoking git (useful in post-edit hooks).
    #[arg(long = "files", value_name = "PATH", conflicts_with_all = ["diff", "staged"])]
    files: Vec<PathBuf>,
    /// Select a core analysis. Repeat to combine analyses.
    #[arg(long, value_enum)]
    analysis: Vec<AnalysisArg>,
    /// Override a nested configuration key. Repeat as needed.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    overrides: Vec<String>,
    /// Explicitly enable and check a rule. Repeat to select multiple rules.
    #[arg(long = "rule")]
    rules: Vec<String>,
    /// Optional baseline JSON report; when provided, only new or updated findings fail.
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Report findings without exiting non-zero.
    #[arg(long)]
    advisory: bool,
    /// Allow weakening edits to reforge.toml (suppressions, ignore-paths, thresholds, or rules).
    #[arg(long)]
    allow_config_changes: bool,
    #[arg(long, value_enum, default_value_t = TextFormatArg::Human)]
    output: TextFormatArg,
    #[arg(long)]
    output_file: Option<PathBuf>,
    #[arg(long)]
    reproducible: bool,
}

impl CheckCommand {
    fn for_root(path: PathBuf) -> Self {
        Self {
            scope: ScopeArgs {
                path,
                config: None,
                include_hidden: false,
                include_generated: false,
                no_gitignore: false,
                exclude_tests: false,
                ignore_paths: Vec::new(),
            },
            diff: None,
            staged: false,
            files: Vec::new(),
            analysis: Vec::new(),
            overrides: Vec::new(),
            rules: Vec::new(),
            baseline: None,
            advisory: false,
            allow_config_changes: false,
            output: TextFormatArg::Human,
            output_file: None,
            reproducible: false,
        }
    }
}

pub(super) fn run(command: CheckCommand) -> std::result::Result<(), CliError> {
    let output = execute_check(&command).map_err(CliError::Runtime)?;
    finalize_check_output(&command, &output)
}

/// Runs `reforge check` internally for `reforge hook stop` without spawning a subprocess.
pub(crate) fn run_for_hook(root: &Path) -> Result<CheckOutput> {
    execute_check(&CheckCommand::for_root(root.to_path_buf()))
}

fn execute_check(command: &CheckCommand) -> Result<CheckOutput> {
    let scope = git_diff::collect_diff_scope(
        &command.scope.path,
        command.diff.as_deref(),
        command.staged,
        &command.files,
    )?;
    let (config_path, config) = prepare_check_config(command, &scope)?;
    let loaded_baseline = command
        .baseline
        .as_deref()
        .map(reforge_schema::load_report)
        .transpose()?;

    if scope.is_empty() && loaded_baseline.is_none() {
        run_empty_scope_check(command, config_path.as_deref(), &config, scope)
    } else {
        run_analyzed_check(
            command,
            config_path.as_deref(),
            config,
            scope,
            loaded_baseline,
        )
    }
}

fn run_empty_scope_check(
    command: &CheckCommand,
    config_path: Option<&Path>,
    config: &Config,
    scope: git_diff::DiffScope,
) -> Result<CheckOutput> {
    let ctx = CheckEvalContext::new(
        &command.scope.path,
        config_path,
        config,
        &scope,
        &command.rules,
        command.allow_config_changes,
    )?;
    let config_findings = guards::evaluate_config_guard_only(&ctx)?;
    Ok(CheckOutput::new(
        scope.source_label,
        Vec::new(),
        config_findings,
        Vec::new(),
        command.allow_config_changes,
    ))
}

fn run_analyzed_check(
    command: &CheckCommand,
    config_path: Option<&Path>,
    config: Config,
    scope: git_diff::DiffScope,
    loaded_baseline: Option<Report>,
) -> Result<CheckOutput> {
    let ctx = CheckEvalContext::new(
        &command.scope.path,
        config_path,
        &config,
        &scope,
        &command.rules,
        command.allow_config_changes,
    )?;
    let mut findings = Vec::new();
    let mut skipped_preexisting = 0;
    let mut unknown_baseline = Vec::new();

    let run_engine = !config.effective_enabled_rules().is_empty() || loaded_baseline.is_some();
    let report_and_baseline = if run_engine {
        let mut report = execute_check_analysis(command, config.clone(), &scope)?;
        let baseline = attach_loaded_baseline(&mut report, loaded_baseline)?;
        let filtered = filter::filter_report(
            &report,
            &scope,
            baseline.as_ref(),
            &command.scope.path,
            ctx.parsed(),
        )?;
        findings.extend(hints::build_findings(&filtered.matched, &scope));
        skipped_preexisting = filtered.skipped_preexisting;
        unknown_baseline = filtered.unknown_baseline;
        Some((report, baseline))
    } else {
        None
    };

    findings.extend(ratchets::evaluate_surface_ratchets(&ctx)?);
    findings.extend(guards::evaluate_diff_guards(&ctx)?);
    if let Some((report, Some(base))) = report_and_baseline.as_ref() {
        findings.extend(guards::evaluate_baseline_guards(
            report,
            base,
            &command.rules,
        ));
    }

    let changed_files = scope.changed_paths();
    let mut output = CheckOutput::new(
        scope.source_label,
        changed_files,
        findings,
        unknown_baseline,
        command.allow_config_changes,
    );
    output.skipped_preexisting = skipped_preexisting;
    if let Some((report, _)) = report_and_baseline.as_ref() {
        output.attach_report_metadata(report);
    }
    Ok(output)
}

fn finalize_check_output(
    command: &CheckCommand,
    output: &CheckOutput,
) -> std::result::Result<(), CliError> {
    emit_output(command, output).map_err(CliError::Runtime)?;
    if !output.is_clean() && !command.advisory {
        let finding_count = output.finding_count;
        let unknown_count = output.unknown_baseline.len();
        if unknown_count > 0 {
            return Err(CliError::GateFailure(anyhow!(
                "check failed with {finding_count} finding(s) and {unknown_count} unknown baseline state(s)"
            )));
        }
        return Err(CliError::GateFailure(anyhow!(
            "check failed with {finding_count} finding(s)"
        )));
    }
    Ok(())
}

fn load_check_config_source(
    command: &CheckCommand,
    scope: &git_diff::DiffScope,
) -> Result<(Option<PathBuf>, Option<String>)> {
    if scope.uses_git_target_tree() {
        if let Some(explicit_path) = command.scope.config.as_deref() {
            if let Some(maybe_text) = scope.read_target_config_text(explicit_path)? {
                let text = maybe_text.ok_or_else(|| {
                    anyhow!(
                        "configuration file {} does not exist in target git revision ({})",
                        explicit_path.display(),
                        scope.source_label
                    )
                })?;
                return Ok((Some(explicit_path.to_path_buf()), Some(text)));
            }
            return load_config_text(Some(explicit_path), &command.scope.path);
        }
        if let Some(git_root) = scope.diff_source.git_root() {
            let start_dir = scope.effective_root(&command.scope.path);
            for candidate in ancestor_config_candidates(&start_dir, Some(git_root)) {
                if let Some(Some(text)) = scope.read_target_config_text(&candidate)? {
                    return Ok((Some(candidate), Some(text)));
                }
            }
            return Ok((None, None));
        }
    }
    load_config_text(command.scope.config.as_deref(), &command.scope.path)
}

fn prepare_check_config(
    command: &CheckCommand,
    scope: &git_diff::DiffScope,
) -> Result<(Option<PathBuf>, Config)> {
    let (config_path, config_text) = load_check_config_source(command, scope)?;
    let clear_base_rules = !command.rules.is_empty() || config_path.is_none();
    let (config_path, mut layered) = resolve_check_config(
        config_path,
        config_text.as_deref(),
        &command.overrides,
        clear_base_rules,
    )?;
    command
        .scope
        .apply_to(&mut layered.config, &command.analysis)?;
    let mut config = layered.config;

    let explicit_engine_rules = (!command.rules.is_empty()).then(|| {
        command
            .rules
            .iter()
            .filter(|rule| !rules::is_check_local_only_selector(rule))
            .cloned()
            .collect::<Vec<_>>()
    });
    config.apply_check_rule_selection(
        explicit_engine_rules.as_deref(),
        config_path.is_some(),
        command.baseline.is_some(),
        layered.rules_overridden,
    )?;

    Ok((config_path, config))
}

fn execute_check_analysis(
    command: &CheckCommand,
    config: Config,
    scope: &git_diff::DiffScope,
) -> Result<Report> {
    let overrides = scope.target_source_overrides()?;
    api::analyze_with_overrides(
        &AnalyzeOptions {
            root: command.scope.path.clone(),
            config,
            reproducible: command.reproducible,
            metrics_output: None,
            diagnostics_output: None,
        },
        &overrides,
    )
}

fn emit_output(command: &CheckCommand, output: &CheckOutput) -> Result<()> {
    let rendered = match command.output {
        TextFormatArg::Human => format!("{}\n", render::render_human(output)),
        TextFormatArg::Json => format!("{}\n", serde_json::to_string_pretty(output)?),
    };
    write_text_output(command.output_file.as_deref(), &rendered)
}

#[cfg(test)]
mod tests;
