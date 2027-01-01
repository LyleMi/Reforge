use std::collections::BTreeSet;

use super::*;
use crate::test_support::TestGitRepo;

fn base_command(path: PathBuf) -> CheckCommand {
    CheckCommand::for_root(path)
}

#[test]
fn prepare_check_config_defaults_overrides_rules_wildcards_and_ignore_paths() {
    let dir = TestGitRepo::temp_dir("check-cfg");
    std::fs::create_dir_all(dir.join(".git")).unwrap();

    // No reforge.toml -> 10 stable default check rules, no profile.
    let (path, cfg) =
        prepare_check_config(&base_command(dir.clone()), &git_diff::DiffScope::default()).unwrap();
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
    )
    .unwrap();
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
    let (_, exp_cfg) = prepare_check_config(&exp_rule, &git_diff::DiffScope::default()).unwrap();
    assert!(exp_cfg.rule_profile().is_none() && exp_cfg.enforced_rules().is_empty());

    std::fs::write(
        dir.join("reforge.toml"),
        "version = 2\n[codebase]\npreset = \"balanced\"\n[[architecture.layers]]\nname = \"core\"\nfrom = [\"src/core/**\"]\nforbid-import = [\"src/cli\"]\n",
    )
    .unwrap();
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
    let repo = TestGitRepo::new("explicit-cfg-staged");
    let outside_dir = TestGitRepo::temp_dir("explicit-cfg-outside");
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
