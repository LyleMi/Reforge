use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::{Args, ValueEnum};
use reforge_engine::api::{self, AnalyzeOptions, ChurnMode, Config};
use reforge_schema::Report;

use super::{
    AnalysisArg, CONFIG_NAME, CliError, RawConfigValue, ScopeArgs, apply_override,
    attach_loaded_baseline, default_config_value, load_config, load_config_from_text, override_key,
    write_text_output,
};

mod diff_lines;
mod filter;
mod git_diff;
mod guards;
mod hints;
mod ratchets;
mod rules;

pub(crate) use git_diff::{git_status_porcelain, try_resolve_git_root};
pub(crate) use hints::{
    CheckCoverageSummary, CheckFinding, CheckOutput, UnknownBaselineEntry, render_human,
};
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
    let (config_path, config) = prepare_check_config(command, &scope)?;
    let loaded_baseline = command
        .baseline
        .as_deref()
        .map(reforge_output::load_report)
        .transpose()?;

    if scope.is_empty() && loaded_baseline.is_none() {
        Ok(run_empty_scope_check(
            command,
            config_path.as_deref(),
            &config,
            scope,
        ))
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
) -> CheckOutput {
    let config_findings = guards::evaluate_config_guard_only(&guards::GuardContext {
        root: &command.scope.path,
        config_path,
        config,
        scope: &scope,
        selected_rules: &command.rules,
        allow_config_changes: command.allow_config_changes,
    });
    CheckOutput {
        status: if config_findings.is_empty() {
            "pass".into()
        } else {
            "fail".into()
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
    config: Config,
    scope: git_diff::DiffScope,
    loaded_baseline: Option<Report>,
) -> Result<CheckOutput> {
    let mut report = execute_check_analysis(command, config.clone(), &scope)?;
    let baseline = attach_loaded_baseline(&mut report, loaded_baseline)?;
    let filtered = filter::filter_report(&report, &scope, baseline.as_ref(), &command.scope.path);
    let mut findings = hints::build_findings(&filtered.matched, &scope);
    findings.extend(ratchets::evaluate_surface_ratchets(
        &config,
        &scope,
        &command.rules,
    )?);
    findings.extend(guards::evaluate_diff_guards(&guards::GuardContext {
        root: &command.scope.path,
        config_path,
        config: &config,
        scope: &scope,
        selected_rules: &command.rules,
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
        status: if failed { "fail".into() } else { "pass".into() },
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

fn load_check_config(
    command: &CheckCommand,
    scope: &git_diff::DiffScope,
) -> Result<(Option<PathBuf>, RawConfigValue)> {
    if command.scope.config.is_none()
        && scope.uses_git_target_tree()
        && let Some(git_root) = scope.diff_source.git_root()
    {
        let git_root = git_diff::strip_verbatim_prefix(git_root.to_path_buf());
        let mut dir = scope.scan_root.clone().unwrap_or_else(|| {
            let resolved = git_diff::resolve_best_effort(&command.scope.path);
            if resolved.is_file() {
                resolved.parent().unwrap_or(&resolved).to_path_buf()
            } else {
                resolved
            }
        });
        loop {
            let candidate = dir.join(CONFIG_NAME);
            if let Some(revisions) = git_diff::read_config_revisions(&scope.diff_source, &candidate)
                && let Some(text) = revisions.new_text
            {
                return load_config_from_text(candidate, &text);
            }
            if dir == git_root || !dir.starts_with(&git_root) || !dir.pop() {
                break;
            }
        }
        return Ok((None, default_config_value()));
    }
    load_config(command.scope.config.as_deref(), &command.scope.path)
}

fn prepare_check_config(
    command: &CheckCommand,
    scope: &git_diff::DiffScope,
) -> Result<(Option<PathBuf>, Config)> {
    let (config_path, mut raw_value) = load_check_config(command, scope)?;
    let rules_overridden = command
        .overrides
        .iter()
        .any(|item| override_key(item).is_some_and(Config::is_rule_selection_override_key));
    let churn_overridden = command
        .overrides
        .iter()
        .any(|item| override_key(item) == Some("codebase.churn"));

    if !command.rules.is_empty() || config_path.is_none() {
        Config::clear_toml_rule_declarations(&mut raw_value);
    }
    for value in &command.overrides {
        apply_override(&mut raw_value, value)?;
    }
    let mut config = command
        .scope
        .engine_config_with_analyses(&raw_value, &command.analysis)?;

    if !command.rules.is_empty() {
        let engine_rules: Vec<String> = command
            .rules
            .iter()
            .filter(|rule| !CHECK_LOCAL_RULES.contains(&rule.as_str()))
            .cloned()
            .collect();
        config.select_explicit_rules(&engine_rules)?;
    } else if config_path.is_none() && !rules_overridden {
        config.enable_default_check_rules();
    } else if config_path.is_some() && command.baseline.is_none() && !rules_overridden {
        config.enable_architecture_contract_if_declared();
    }

    if !churn_overridden && config.churn_mode().is_none() {
        config.set_churn_mode(ChurnMode::Off);
    }

    Ok((config_path, config))
}

fn execute_check_analysis(
    command: &CheckCommand,
    config: Config,
    scope: &git_diff::DiffScope,
) -> Result<Report> {
    let overrides = scope.target_source_overrides();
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
        CheckFormat::Human => format!("{}\n", hints::render_human(output)),
        CheckFormat::Json => format!("{}\n", serde_json::to_string_pretty(output)?),
    };
    write_text_output(command.output_file.as_deref(), &rendered)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let suffix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "reforge-check-cfg-{label}-{}-{suffix}",
                std::process::id()
            ));
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) {
            std::fs::write(self.0.join(rel), content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn base_command(path: PathBuf) -> CheckCommand {
        CheckCommand {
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
            output: CheckFormat::Human,
            output_file: None,
            reproducible: false,
        }
    }

    #[test]
    fn prepare_check_config_preserves_explicit_churn_on() {
        let dir = TempDir::new("churn-on");
        dir.write("reforge.toml", "version = 2\n[codebase]\nchurn = \"on\"\n");
        let cmd = base_command(dir.0.clone());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(
            cfg.churn_mode(),
            Some(ChurnMode::On),
            "explicit codebase.churn = \"on\" must not be overridden"
        );
    }

    #[test]
    fn prepare_check_config_defaults_without_reforge_toml() {
        let dir = TempDir::new("no-toml-defaults");
        let cmd = base_command(dir.0.clone());
        let (path, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert!(path.is_none());
        assert_eq!(cfg.rule_profile(), None);
        assert_eq!(cfg.churn_mode(), Some(ChurnMode::Off));
        let enabled = cfg.effective_enabled_rules();
        assert_eq!(enabled.len(), 10);
        assert!(enabled.contains(api::ANTI_GAMING_RULE));
        assert!(enabled.contains("reforge.codebase.redefined_name"));
        assert!(!enabled.contains(api::ARCHITECTURE_CONTRACT_RULE));
        let maturities: std::collections::BTreeMap<String, api::RuleMaturity> =
            api::rules(&BTreeSet::from([api::Analysis::Codebase]))
                .into_iter()
                .map(|entry| (entry.rule, entry.maturity))
                .collect();
        for rule in &enabled {
            assert_eq!(
                maturities.get(rule).copied(),
                Some(api::RuleMaturity::Stable),
                "default check rule `{rule}` must be stable"
            );
        }
    }

    #[test]
    fn prepare_check_config_honors_set_rules_enable_with_spaces_without_reforge_toml() {
        let dir = TempDir::new("set-rules-spaces");
        let mut cmd = base_command(dir.0.clone());
        cmd.overrides
            .push("rules.enable = [\"reforge.codebase.large_file\"]".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(
            cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.large_file".to_owned()])
        );
    }

    #[test]
    fn prepare_check_config_does_not_reinject_architecture_contract_when_rules_overridden() {
        let dir = TempDir::new("arch-no-reinject");
        dir.write(
            "reforge.toml",
            r#"version = 2
[rules]
enable = ["reforge.codebase.long_function"]
[[architecture.layers]]
name = "core"
from = ["src/core/**"]
forbid-import = ["src/cli"]
"#,
        );

        let default_cmd = base_command(dir.0.clone());
        let (_, default_cfg) =
            prepare_check_config(&default_cmd, &git_diff::DiffScope::default()).unwrap();
        assert!(
            default_cfg
                .effective_enabled_rules()
                .contains(api::ARCHITECTURE_CONTRACT_RULE)
        );

        let mut overridden = base_command(dir.0.clone());
        overridden
            .overrides
            .push("rules.enable=[\"reforge.codebase.large_file\"]".into());
        let (_, cfg) = prepare_check_config(&overridden, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(
            cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.large_file".to_owned()])
        );
        assert!(
            !cfg.effective_enabled_rules()
                .contains(api::ARCHITECTURE_CONTRACT_RULE)
        );
    }

    #[test]
    fn prepare_check_config_allows_explicit_rule_with_set_rules_disable() {
        let dir = TempDir::new("rule-plus-disable");
        let mut cmd = base_command(dir.0.clone());
        cmd.rules.push("reforge.codebase.complex_function".into());
        cmd.overrides
            .push("rules.disable=[\"reforge.codebase.large_file\"]".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(
            cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.complex_function".to_owned()])
        );
        assert!(cfg.disabled_rules().contains("reforge.codebase.large_file"));
    }

    #[test]
    fn prepare_check_config_explicit_rule_clears_profile_and_enforce() {
        let dir = TempDir::new("rule-clears-profile-enforce");
        dir.write(
            "reforge.toml",
            "version = 2\n[rules]\nprofile = \"full\"\nenforce = [\"reforge.codebase.large_file\"]\n",
        );
        let mut cmd = base_command(dir.0.clone());
        cmd.rules.push("reforge.codebase.complex_function".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(cfg.rule_profile(), None);
        assert!(cfg.enforced_rules().is_empty());
        assert_eq!(
            cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.complex_function".to_owned()])
        );
    }

    #[test]
    fn prepare_check_config_preserves_set_churn_with_spaces() {
        let dir = TempDir::new("set-churn-auto");
        let mut cmd = base_command(dir.0.clone());
        cmd.overrides.push("codebase.churn = auto".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(cfg.churn_mode(), Some(ChurnMode::Auto));
    }

    #[test]
    fn prepare_check_config_appends_cli_ignore_paths_to_config_entries() {
        let dir = TempDir::new("ignore-paths-append");
        dir.write(
            "reforge.toml",
            "version = 2\n[scope]\nignore-paths = [\"vendor/**\"]\n",
        );
        let mut cmd = base_command(dir.0.clone());
        cmd.scope.ignore_paths.push("generated/**".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(cfg.scope_ignore_paths(), &["vendor/**", "generated/**"]);
    }
}
