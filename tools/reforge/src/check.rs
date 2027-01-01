use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::{Args, ValueEnum};
use reforge_engine::api::{self, AnalyzeOptions, Config};
use reforge_schema::Report;

use super::{
    AnalysisArg, CliError, ScopeArgs, attach_loaded_baseline, dir_of_path, load_config_text,
    resolve_check_config, write_text_output,
};

mod diff_lines;
mod filter;
mod git_diff;
mod guards;
mod hints;
mod ratchets;
mod rules;

#[cfg(test)]
pub(crate) use git_diff::TestGitRepo;
pub(crate) use git_diff::{git_status_porcelain, resolve_best_effort, try_resolve_git_root};
pub(crate) use hints::{
    CheckCoverageSummary, CheckFinding, CheckOutput, CheckStatus, UnknownBaselineEntry,
    render_human,
};
pub(crate) use rules::check_local_rule_entries;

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
    let config_findings = guards::evaluate_config_guard_only(&guards::GuardContext {
        root: &command.scope.path,
        config_path,
        config,
        scope: &scope,
        selected_rules: &command.rules,
        allow_config_changes: command.allow_config_changes,
    })?;
    Ok(CheckOutput {
        status: if config_findings.is_empty() {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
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
    })
}

fn run_analyzed_check(
    command: &CheckCommand,
    config_path: Option<&Path>,
    config: Config,
    scope: git_diff::DiffScope,
    loaded_baseline: Option<Report>,
) -> Result<CheckOutput> {
    let mut findings = Vec::new();
    let mut skipped_preexisting = 0;
    let mut unknown_baseline = Vec::new();
    let mut coverage = BTreeMap::new();
    let mut provenance = None;
    let mut suppression = None;

    let run_engine = !config.effective_enabled_rules().is_empty() || loaded_baseline.is_some();
    let report_and_baseline = if run_engine {
        let mut report = execute_check_analysis(command, config.clone(), &scope)?;
        let baseline = attach_loaded_baseline(&mut report, loaded_baseline)?;
        let filtered =
            filter::filter_report(&report, &scope, baseline.as_ref(), &command.scope.path)?;
        findings.extend(hints::build_findings(&filtered.matched, &scope));
        skipped_preexisting = filtered.skipped_preexisting;
        unknown_baseline = filtered.unknown_baseline;
        let (cov, prov, supp) = hints::summarize_report_metadata(&report);
        coverage = cov;
        provenance = Some(prov);
        suppression = Some(supp);
        Some((report, baseline))
    } else {
        None
    };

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
    if let Some((report, Some(base))) = report_and_baseline.as_ref() {
        findings.extend(guards::evaluate_baseline_guards(
            report,
            base,
            &command.rules,
        ));
    }

    let finding_count = findings.len();
    let failed = finding_count > 0 || !unknown_baseline.is_empty();
    let changed_files = scope.changed_paths();
    Ok(CheckOutput {
        status: if failed {
            CheckStatus::Fail
        } else {
            CheckStatus::Pass
        },
        scope: scope.source_label,
        changed_files,
        finding_count,
        skipped_preexisting,
        config_changes_allowed: command.allow_config_changes,
        unknown_baseline,
        coverage,
        provenance,
        suppression,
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
            let start_dir = scope.scan_root.clone().unwrap_or_else(|| {
                let resolved = git_diff::resolve_best_effort(&command.scope.path);
                dir_of_path(&resolved).to_path_buf()
            });
            for candidate in git_diff::ancestor_config_paths(&start_dir, git_root) {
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

    if !command.rules.is_empty() {
        let engine_rules: Vec<String> = command
            .rules
            .iter()
            .filter(|rule| !rules::is_check_local_only_selector(rule))
            .cloned()
            .collect();
        config.select_explicit_rules(&engine_rules)?;
    } else if config_path.is_none() && !layered.rules_overridden {
        config.enable_default_check_rules();
    } else if config_path.is_some() && command.baseline.is_none() && !layered.rules_overridden {
        config.enable_architecture_contract_if_declared();
    }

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
        CheckFormat::Human => format!("{}\n", hints::render_human(output)),
        CheckFormat::Json => format!("{}\n", serde_json::to_string_pretty(output)?),
    };
    write_text_output(command.output_file.as_deref(), &rendered)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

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
    fn prepare_check_config_defaults_overrides_rules_wildcards_and_ignore_paths() {
        let dir = git_diff::TestGitRepo::temp_dir("check-cfg");
        std::fs::create_dir_all(dir.join(".git")).unwrap();

        // No reforge.toml -> 10 stable default check rules, no profile.
        let (path, cfg) =
            prepare_check_config(&base_command(dir.clone()), &git_diff::DiffScope::default())
                .unwrap();
        assert!(path.is_none() && cfg.rule_profile().is_none());
        let enabled = cfg.effective_enabled_rules();
        assert_eq!(enabled.len(), 10);
        assert!(
            enabled.contains(api::ANTI_GAMING_RULE)
                && !enabled.contains(api::ARCHITECTURE_CONTRACT_RULE)
        );

        // --set rules.enable with spaces without reforge.toml.
        let mut cmd = base_command(dir.clone());
        cmd.overrides
            .push("rules.enable = [\"reforge.codebase.large_file\"]".into());
        assert_eq!(
            prepare_check_config(&cmd, &git_diff::DiffScope::default())
                .unwrap()
                .1
                .effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.large_file".to_owned()])
        );

        // --rule + --set rules.disable + wildcards + check-local rules non-enforceable.
        let mut cmd = base_command(dir.clone());
        cmd.rules.push("reforge.codebase.complex_function".into());
        cmd.overrides
            .push("rules.disable=[\"reforge.codebase.large_file\"]".into());
        let (_, cfg) = prepare_check_config(&cmd, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(
            cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.complex_function".to_owned()])
        );
        assert!(cfg.disabled_rules().contains("reforge.codebase.large_file"));

        let mut all_cmd = base_command(dir.clone());
        all_cmd.rules.push("reforge.*".into());
        assert!(
            !prepare_check_config(&all_cmd, &git_diff::DiffScope::default())
                .unwrap()
                .1
                .effective_enabled_rules()
                .is_empty()
        );

        let mut local_cmd = base_command(dir.clone());
        local_cmd.rules.push("reforge.check.*".into());
        assert!(
            prepare_check_config(&local_cmd, &git_diff::DiffScope::default())
                .unwrap()
                .1
                .effective_enabled_rules()
                .is_empty()
        );
        assert!(check_local_rule_entries().iter().all(|e| !e.enforceable));

        // With reforge.toml: auto-enables architecture_contract unless overridden, clears profile/enforce on --rule, appends --ignore-path.
        std::fs::write(
            dir.join("reforge.toml"),
            "version = 2\n[scope]\nignore-paths = [\"vendor/**\"]\n[rules]\nprofile = \"full\"\nenforce = [\"reforge.codebase.large_file\"]\n[[architecture.layers]]\nname = \"core\"\nfrom = [\"src/core/**\"]\nforbid-import = [\"src/cli\"]\n",
        ).unwrap();
        let mut with_cfg = base_command(dir.clone());
        with_cfg.scope.ignore_paths.push("generated/**".into());
        let (_, cfg) = prepare_check_config(&with_cfg, &git_diff::DiffScope::default()).unwrap();
        assert!(
            cfg.effective_enabled_rules()
                .contains(api::ARCHITECTURE_CONTRACT_RULE)
        );
        assert_eq!(cfg.scope_ignore_paths(), &["vendor/**", "generated/**"]);

        let mut exp_rule = base_command(dir.clone());
        exp_rule
            .rules
            .push("reforge.codebase.complex_function".into());
        let (_, exp_cfg) =
            prepare_check_config(&exp_rule, &git_diff::DiffScope::default()).unwrap();
        assert!(exp_cfg.rule_profile().is_none() && exp_cfg.enforced_rules().is_empty());

        std::fs::write(
            dir.join("reforge.toml"),
            "version = 2\n[codebase]\npreset = \"balanced\"\n[[architecture.layers]]\nname = \"core\"\nfrom = [\"src/core/**\"]\nforbid-import = [\"src/cli\"]\n",
        ).unwrap();
        let mut over = base_command(dir.clone());
        over.overrides
            .push("rules.enable=[\"reforge.codebase.redefined_name\"]".into());
        let (_, over_cfg) = prepare_check_config(&over, &git_diff::DiffScope::default()).unwrap();
        assert_eq!(over_cfg.rule_profile(), None);
        assert_eq!(
            over_cfg.effective_enabled_rules(),
            BTreeSet::from(["reforge.codebase.redefined_name".to_owned()])
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn staged_explicit_config_isolation_and_local_only_skips_engine_scan() {
        let repo = git_diff::TestGitRepo::new("explicit-cfg-staged");
        let outside_dir = git_diff::TestGitRepo::temp_dir("explicit-cfg-outside");
        let outside = outside_dir.join("outside.toml");
        repo.write(
            "custom.toml",
            "version = 2\n[codebase]\nmax-file-lines = 250\n",
        );
        repo.commit_all("init");
        repo.write(
            "custom.toml",
            "version = 2\n[codebase]\nmax-file-lines = 300\n",
        );
        repo.git(&["add", "custom.toml"]);
        repo.write(
            "custom.toml",
            "version = 2\n[codebase]\nmax-file-lines = 999\n",
        );

        let scope = git_diff::collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
        let mut cmd = base_command(repo.dir.clone());
        cmd.staged = true;
        cmd.scope.config = Some(repo.dir.join("custom.toml"));
        assert!(
            load_check_config_source(&cmd, &scope)
                .unwrap()
                .1
                .unwrap()
                .contains("max-file-lines = 300")
        );

        std::fs::write(&outside, "version = 2\n[codebase]\nmax-file-lines = 123\n").unwrap();
        cmd.scope.config = Some(outside);
        assert!(
            load_check_config_source(&cmd, &scope)
                .unwrap()
                .1
                .unwrap()
                .contains("max-file-lines = 123")
        );

        // Local-only --rule without baseline skips full engine scan.
        std::fs::create_dir_all(outside_dir.join("tests")).unwrap();
        std::fs::write(
            outside_dir.join("tests/test_s.py"),
            "def test_ok():\n    assert True\n",
        )
        .unwrap();
        let mut local_cmd = base_command(outside_dir.clone());
        local_cmd.files.push(outside_dir.join("tests/test_s.py"));
        local_cmd
            .rules
            .push("reforge.anti_gaming.test_weakening".into());
        let output = execute_check(&local_cmd).unwrap();
        assert!(output.coverage.is_empty() && output.provenance.is_none());

        let _ = std::fs::remove_dir_all(&outside_dir);
    }
}
