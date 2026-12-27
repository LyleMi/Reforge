use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::{Args, ValueEnum};
use reforge_engine::api::{self, AnalyzeOptions};
use reforge_schema::Report;

use super::{
    AnalysisArg, CliError, ScopeArgs, apply_override, attach_loaded_baseline, load_config,
    validate_config, value_at, write_text_output,
};

mod filter;
mod git_diff;
mod guards;
mod hints;
mod ratchets;
mod rules;

pub(crate) use git_diff::{git_status_porcelain, try_resolve_git_root};
pub(crate) use hints::{CheckOutput, render_human};
pub(crate) use rules::check_local_rule_entries;
use rules::{
    CONFIG_TAMPERING_RULE, COVERAGE_REGRESSION_RULE, SURFACE_RATCHET_RULE, TEST_WEAKENING_RULE,
};

const CHECK_LOCAL_RULES: &[&str] = &[
    SURFACE_RATCHET_RULE,
    CONFIG_TAMPERING_RULE,
    TEST_WEAKENING_RULE,
    COVERAGE_REGRESSION_RULE,
];

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CheckFormat {
    Human,
    Json,
}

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
    #[arg(long, value_enum, default_value_t = CheckFormat::Human)]
    output: CheckFormat,
    #[arg(long)]
    output_file: Option<PathBuf>,
    #[arg(long)]
    reproducible: bool,
}

pub(super) fn run(command: CheckCommand) -> std::result::Result<(), CliError> {
    let output = execute_check(&command).map_err(CliError::Runtime)?;
    finalize_check_output(&command, &output)
}

/// Runs `reforge check` internally for `reforge hook stop` without spawning a subprocess.
pub(crate) fn run_for_hook(root: &Path) -> Result<CheckOutput> {
    let command = CheckCommand {
        scope: ScopeArgs {
            path: root.to_path_buf(),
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
        output: CheckFormat::Human,
        output_file: None,
        reproducible: false,
    };
    execute_check(&command)
}

fn execute_check(command: &CheckCommand) -> Result<CheckOutput> {
    let scope = git_diff::collect_diff_scope(
        &command.scope.path,
        command.diff.as_deref(),
        command.staged,
        &command.files,
    )?;
    let (config_path, config_value) = prepare_check_config(command)?;
    let loaded_baseline = command
        .baseline
        .as_deref()
        .map(reforge_output::load_report)
        .transpose()?;

    if scope.is_empty() && loaded_baseline.is_none() {
        Ok(run_empty_scope_check(
            command,
            config_path.as_deref(),
            &config_value,
            scope,
        ))
    } else {
        run_analyzed_check(
            command,
            config_path.as_deref(),
            &config_value,
            scope,
            loaded_baseline,
        )
    }
}

fn run_empty_scope_check(
    command: &CheckCommand,
    config_path: Option<&Path>,
    config_value: &toml::Value,
    scope: git_diff::DiffScope,
) -> CheckOutput {
    let config_findings = guards::evaluate_config_guard_only(&guards::GuardContext {
        root: &command.scope.path,
        config_path,
        config: config_value,
        scope: &scope,
        selected_rules: &command.rules,
        cli_ignore_paths: &command.scope.ignore_paths,
        allow_config_changes: command.allow_config_changes,
    });
    CheckOutput {
        status: if config_findings.is_empty() {
            "pass"
        } else {
            "fail"
        },
        scope: scope.source_label,
        changed_files: Vec::new(),
        finding_count: config_findings.len(),
        skipped_preexisting: 0,
        config_changes_allowed: command.allow_config_changes,
        unknown_baseline: Vec::new(),
        coverage: BTreeMap::new(),
        provenance: None,
        suppression: None,
        findings: config_findings,
    }
}

fn run_analyzed_check(
    command: &CheckCommand,
    config_path: Option<&Path>,
    config_value: &toml::Value,
    scope: git_diff::DiffScope,
    loaded_baseline: Option<Report>,
) -> Result<CheckOutput> {
    let mut report = execute_check_analysis(command, config_value)?;
    let baseline = attach_loaded_baseline(&mut report, loaded_baseline)?;
    let filtered = filter::filter_report(&report, &scope, baseline.as_ref(), &command.scope.path);
    let mut findings = hints::build_findings(&filtered.matched, &scope);
    findings.extend(ratchets::evaluate_surface_ratchets(
        config_value,
        &scope,
        &command.rules,
        &command.scope.ignore_paths,
    )?);
    findings.extend(guards::evaluate_diff_guards(&guards::GuardContext {
        root: &command.scope.path,
        config_path,
        config: config_value,
        scope: &scope,
        selected_rules: &command.rules,
        cli_ignore_paths: &command.scope.ignore_paths,
        allow_config_changes: command.allow_config_changes,
    })?);
    if let Some(base) = baseline.as_ref() {
        findings.extend(guards::evaluate_baseline_guards(
            &report,
            base,
            &command.rules,
        ));
    }
    let (coverage, provenance, suppression) = hints::summarize_report_metadata(&report);
    let finding_count = findings.len();
    let failed = finding_count > 0 || !filtered.unknown_baseline.is_empty();
    let changed_files = scope.changed_paths();
    Ok(CheckOutput {
        status: if failed { "fail" } else { "pass" },
        scope: scope.source_label,
        changed_files,
        finding_count,
        skipped_preexisting: filtered.skipped_preexisting,
        config_changes_allowed: command.allow_config_changes,
        unknown_baseline: filtered.unknown_baseline,
        coverage,
        provenance: Some(provenance),
        suppression: Some(suppression),
        findings,
    })
}

fn finalize_check_output(
    command: &CheckCommand,
    output: &CheckOutput,
) -> std::result::Result<(), CliError> {
    emit_output(command, output).map_err(CliError::Runtime)?;
    let finding_count = output.finding_count;
    let unknown_count = output.unknown_baseline.len();
    let failed = finding_count > 0 || unknown_count > 0;
    if failed && !command.advisory {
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

fn prepare_check_config(command: &CheckCommand) -> Result<(Option<PathBuf>, toml::Value)> {
    let (config_path, mut config_value) =
        load_config(command.scope.config.as_deref(), &command.scope.path)?;
    if command.rules.is_empty() {
        if config_path.is_none() {
            apply_default_check_rules(&mut config_value);
        } else if command.baseline.is_none() {
            maybe_enable_architecture_contract(&mut config_value);
        }
    }
    if !command.rules.is_empty() {
        apply_explicit_rules(&mut config_value, &command.rules);
    }
    let churn_overridden = command
        .overrides
        .iter()
        .any(|item| item.starts_with("codebase.churn="));
    let explicit_churn_on =
        value_at(&config_value, "codebase.churn").and_then(toml::Value::as_str) == Some("on");
    if command.baseline.is_none() && !churn_overridden && !explicit_churn_on {
        apply_override(&mut config_value, "codebase.churn=off")?;
    }
    for value in &command.overrides {
        apply_override(&mut config_value, value)?;
    }
    validate_config(&config_value)?;
    Ok((config_path, config_value))
}

fn maybe_enable_architecture_contract(config: &mut toml::Value) {
    const ARCH_RULE: &str = "reforge.codebase.architecture_contract";
    if !api::has_declared_architecture_contracts(config) {
        return;
    }
    let Some(rules_table) = config.get_mut("rules").and_then(toml::Value::as_table_mut) else {
        return;
    };
    if rule_array_contains(rules_table, "disable", ARCH_RULE)
        || rule_array_contains(rules_table, "enforce", ARCH_RULE)
        || rule_array_contains(rules_table, "enable", ARCH_RULE)
    {
        return;
    }
    let entry = rules_table
        .entry("enable".to_string())
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    if let Some(items) = entry.as_array_mut() {
        items.push(toml::Value::String(ARCH_RULE.to_string()));
    }
}

fn rule_array_contains(
    rules_table: &toml::map::Map<String, toml::Value>,
    key: &str,
    target: &str,
) -> bool {
    rules_table
        .get(key)
        .and_then(toml::Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(target)))
}

fn apply_default_check_rules(config: &mut toml::Value) {
    let default_rules = api::profile_rules("agent-guard")
        .expect("agent-guard profile must exist")
        .into_iter()
        .filter(|rule| rule != "reforge.codebase.architecture_contract");
    set_rule_array(config, "enable", default_rules);
}

fn apply_explicit_rules(config: &mut toml::Value, rules: &[String]) {
    let selected = rules
        .iter()
        .filter(|rule| !CHECK_LOCAL_RULES.contains(&rule.as_str()))
        .cloned()
        .collect::<BTreeSet<_>>();
    set_rule_array(config, "enable", selected.iter().cloned());
    if let Some(table) = config.get_mut("rules").and_then(toml::Value::as_table_mut) {
        table.insert("enforce".into(), toml::Value::Array(Vec::new()));
        if let Some(disable) = table.get_mut("disable").and_then(toml::Value::as_array_mut) {
            disable.retain(|item| item.as_str().is_none_or(|rule| !selected.contains(rule)));
        }
    }
}

fn set_rule_array(config: &mut toml::Value, field: &str, values: impl IntoIterator<Item = String>) {
    if let Some(table) = config.get_mut("rules").and_then(toml::Value::as_table_mut) {
        table.insert(
            field.into(),
            toml::Value::Array(values.into_iter().map(toml::Value::String).collect()),
        );
    }
}

fn execute_check_analysis(command: &CheckCommand, config_value: &toml::Value) -> Result<Report> {
    let config = command
        .scope
        .engine_config_with_analyses(config_value, &command.analysis)?;
    api::analyze(&AnalyzeOptions {
        root: command.scope.path.clone(),
        config,
        reproducible: command.reproducible,
        metrics_output: None,
        flow_ir_output: None,
        diagnostics_output: None,
    })
}

fn emit_output(command: &CheckCommand, output: &CheckOutput) -> Result<()> {
    let rendered = match command.output {
        CheckFormat::Human => format!("{}\n", hints::render_human(output)),
        CheckFormat::Json => format!("{}\n", serde_json::to_string_pretty(output)?),
    };
    write_text_output(command.output_file.as_deref(), &rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_check_config_preserves_explicit_churn_on() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "reforge-check-churn-on-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("reforge.toml"),
            "version = 2\n[codebase]\nchurn = \"on\"\n",
        )
        .unwrap();

        let cmd = CheckCommand {
            scope: ScopeArgs {
                path: dir.clone(),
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
            output: CheckFormat::Human,
            output_file: None,
            reproducible: false,
        };
        let (_, cfg) = prepare_check_config(&cmd).unwrap();
        assert_eq!(
            value_at(&cfg, "codebase.churn").and_then(toml::Value::as_str),
            Some("on"),
            "explicit codebase.churn = \"on\" must not be overridden"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
