use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args, ValueEnum};
use reforge_engine::api::{self, AnalyzeOptions, Config};
use reforge_schema::Report;

use super::{AnalysisArg, apply_override, attach_baseline, load_config, validate_config};

mod filter;
mod git_diff;
mod hints;
mod ratchets;

pub(super) const SURFACE_RATCHET_RULE: &str = "reforge.architecture.surface_ratchet";

pub(super) const SHARED_REUSE_RULES: &[&str] = &[
    "reforge.codebase.shadowed_abstraction",
    "reforge.codebase.parallel_implementation",
    "reforge.codebase.similar_functions",
    "reforge.codebase.duplicate_type_shape",
    "reforge.codebase.duplicate_file",
    "reforge.codebase.config_key_drift",
    "reforge.codebase.fixture_factory_drift",
    "reforge.codebase.adapter_boundary_bypass",
    "reforge.codebase.vocabulary_drift",
    "reforge.codebase.split_resource_ownership",
    "reforge.dataflow.adapter_flow_bypass",
];

const DEFAULT_CHECK_RULES: &[&str] = &[
    "reforge.codebase.large_file",
    "reforge.codebase.long_function",
    "reforge.codebase.dependency_cycle",
    "reforge.codebase.similar_functions",
    "reforge.codebase.shadowed_abstraction",
    "reforge.codebase.parallel_implementation",
    "reforge.codebase.duplicate_type_shape",
    "reforge.codebase.duplicate_file",
    "reforge.codebase.redefined_name",
    "reforge.codebase.adapter_boundary_bypass",
    "reforge.codebase.vocabulary_drift",
    "reforge.codebase.split_resource_ownership",
    "reforge.codebase.ignored_boundary_input",
    "reforge.codebase.deviant_entry_guard",
    "reforge.codebase.anti_gaming",
];

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CheckFormat {
    Human,
    Json,
}

#[derive(Debug, Args)]
pub(super) struct CheckCommand {
    #[arg(default_value = ".")]
    path: PathBuf,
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
    #[arg(long)]
    config: Option<PathBuf>,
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
    #[arg(long, value_enum, default_value_t = CheckFormat::Human)]
    output: CheckFormat,
    #[arg(long)]
    output_file: Option<PathBuf>,
    #[arg(long)]
    reproducible: bool,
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

pub(super) fn run(command: CheckCommand) -> Result<()> {
    let scope = git_diff::collect_diff_scope(
        &command.path,
        command.diff.as_deref(),
        command.staged,
        &command.files,
    )?;
    let config_value = prepare_check_config(&command)?;

    if scope.is_empty() {
        if let Some(path) = command.baseline.as_deref() {
            reforge_output::load_report(path)?;
        }
        let output = hints::CheckOutput {
            status: "pass",
            scope: scope.source_label,
            changed_files: Vec::new(),
            finding_count: 0,
            skipped_preexisting: 0,
            unknown_baseline: Vec::new(),
            findings: Vec::new(),
        };
        return emit_output(&command, &output);
    }

    let mut report = execute_check_analysis(&command, &config_value)?;
    let baseline = attach_baseline(&mut report, command.baseline.as_deref())?;
    let filtered = filter::filter_report(&report, &scope, baseline.as_ref());
    let mut findings = hints::build_findings(&filtered.matched, &scope);
    findings.extend(ratchets::evaluate_surface_ratchets(
        &config_value,
        &scope,
        &command.rules,
        &command.ignore_paths,
    )?);
    let finding_count = findings.len();
    let unknown_count = filtered.unknown_baseline.len();
    let failed = finding_count > 0 || unknown_count > 0;

    let changed_files = scope.changed_paths();
    let output = hints::CheckOutput {
        status: if failed { "fail" } else { "pass" },
        scope: scope.source_label,
        changed_files,
        finding_count,
        skipped_preexisting: filtered.skipped_preexisting,
        unknown_baseline: filtered.unknown_baseline,
        findings,
    };
    emit_output(&command, &output)?;

    if failed && !command.advisory {
        if unknown_count > 0 {
            bail!(
                "check failed with {finding_count} finding(s) and {unknown_count} unknown baseline state(s)"
            );
        }
        bail!("check failed with {finding_count} finding(s)");
    }
    Ok(())
}

fn prepare_check_config(command: &CheckCommand) -> Result<toml::Value> {
    let (config_path, mut config_value) = load_config(command.config.as_deref(), &command.path)?;
    if command.baseline.is_none() && command.rules.is_empty() {
        if config_path.is_none() {
            apply_default_check_rules(&mut config_value);
        } else {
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
    if command.baseline.is_none() && !churn_overridden {
        apply_override(&mut config_value, "codebase.churn=off")?;
    }
    for value in &command.overrides {
        apply_override(&mut config_value, value)?;
    }
    validate_config(&config_value)?;
    Ok(config_value)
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
    set_rule_array(
        config,
        "enable",
        DEFAULT_CHECK_RULES.iter().map(|rule| (*rule).to_string()),
    );
}

fn apply_explicit_rules(config: &mut toml::Value, rules: &[String]) {
    let selected = rules
        .iter()
        .filter(|rule| rule.as_str() != SURFACE_RATCHET_RULE)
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
    let mut config = Config::parse_toml(&toml::to_string(config_value)?)?;
    if !command.analysis.is_empty() {
        config.set_enabled(command.analysis.iter().copied().map(Into::into).collect())?;
    }
    config.apply_scope_overrides(
        command.include_hidden,
        command.include_generated,
        command.no_gitignore,
        command.exclude_tests,
        &command.ignore_paths,
    );
    api::analyze(&AnalyzeOptions {
        root: command.path.clone(),
        config,
        reproducible: command.reproducible,
        metrics_output: None,
        flow_ir_output: None,
        diagnostics_output: None,
    })
}

fn emit_output(command: &CheckCommand, output: &hints::CheckOutput) -> Result<()> {
    let rendered = match command.output {
        CheckFormat::Human => format!("{}\n", hints::render_human(output)),
        CheckFormat::Json => format!("{}\n", serde_json::to_string_pretty(output)?),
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
