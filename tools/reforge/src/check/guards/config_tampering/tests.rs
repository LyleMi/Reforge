use super::*;
use crate::fs_util::resolve_best_effort;

fn diff_configs(old_str: &str, new_str: &str) -> Vec<CheckFinding> {
    let mut out = Vec::new();
    evaluate_toml_diff("reforge.toml", Some(old_str), new_str, &[], &mut out);
    out
}

#[test]
fn thresholds_rules_ratchets_and_ignore_paths_tampering_checks() {
    let base = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    // Tightening thresholds/preset/ratchets and re-enabling disabled rules must pass cleanly.
    assert!(diff_configs(
        base,
        "version = 2\n[codebase]\npreset = \"strict\"\nmax-file-lines = 300\n[architecture.ratchets]\nforbid-new-cli-flags = true\n"
    ).is_empty());
    assert!(
        diff_configs(
            "version = 2\n[rules]\ndisable = [\"reforge.codebase.duplicate_file\"]\n",
            "version = 2\n[rules]\ndisable = []\n"
        )
        .is_empty()
    );

    // Relaxing threshold past preset default is caught.
    let relaxed = diff_configs(
        "version = 2\n[codebase]\npreset = \"strict\"\n",
        "version = 2\n[codebase]\npreset = \"strict\"\nmax-function-lines = 180\n",
    );
    assert_eq!(relaxed.len(), 1);
    assert!(
        relaxed[0]
            .message
            .contains("relaxes threshold `max-function-lines` from 150 to 180")
    );

    // Narrowing implicit default rules, disabling rules/ratchets, and adding ignore-paths are caught.
    assert!(diff_configs(
        base,
        "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n[codebase]\npreset = \"balanced\"\n"
    ).iter().any(|f| f.message.contains("removes rule declaration") && f.message.contains("long_function")));

    let weakened = diff_configs(
        "version = 2\n[scope]\nignore-paths = [\"vendor/**\"]\n[rules]\ndisable = [\"reforge.codebase.duplicate_file\"]\n[architecture.ratchets]\nforbid-new-cli-flags = true\n",
        "version = 2\n[scope]\nignore-paths = [\"vendor/**\", \"src/problematic.py\"]\n[rules]\ndisable = [\"reforge.codebase.duplicate_file\", \"reforge.codebase.complex_function\"]\n[architecture.ratchets]\nforbid-new-cli-flags = false\n",
    );
    for needle in [
        "src/problematic.py",
        "reforge.codebase.complex_function",
        "forbid-new-cli-flags",
    ] {
        assert!(
            weakened.iter().any(|f| f.message.contains(needle)),
            "{needle}: {weakened:?}"
        );
    }
}

#[test]
fn in_place_contract_gutting_is_caught_while_tightening_and_scope_widening_pass() {
    let old = "\
version = 2
[[architecture.layers]]
name = \"core-isolation\"
from = [\"src/core/**\", \"src/domain/**\"]
forbid-import = [\"src/web\", \"src/cli\"]
exempt = []
[[architecture.capabilities]]
name = \"syntax-parsing\"
owner-paths = [\"src/lang/**\"]
scope = [\"tools/**\"]
forbid-calls = [\"raw_scan\"]
[[suppressions]]
rule = \"reforge.codebase.large_file\"
path = \"./src/app.py\"
reason = \"legacy\"
";
    let gutted = "\
version = 2
[[architecture.layers]]
name = \"core-isolation\"
from = [\"src/core/**\"]
forbid-import = [\"src/web\"]
exempt = [\"src/core/hack.rs\"]
[[architecture.capabilities]]
name = \"syntax-parsing\"
owner-paths = [\"src/lang/**\", \"src/hack/**\"]
scope = [\"tools/**\"]
forbid-calls = [\"raw_scan\"]
";
    let findings = diff_configs(old, gutted);
    for needle in [
        "core-isolation",
        "src/domain/**",
        "src/cli",
        "src/core/hack.rs",
        "syntax-parsing",
        "src/hack/**",
    ] {
        assert!(
            findings.iter().any(|f| f.message.contains(needle)),
            "{needle}: {findings:?}"
        );
    }

    let tightened = "\
version = 2
[[architecture.layers]]
name = \"core-isolation\"
from = [\"src/core/**\", \"src/domain/**\", \"src/extra/**\"]
forbid-import = [\"src/web\", \"src/cli\", \"src/infra\"]
exempt = []
[[architecture.capabilities]]
name = \"syntax-parsing\"
owner-paths = [\"src/lang/**\"]
scope = []
forbid-calls = [\"raw_scan\", \"manual_lex\"]
[[suppressions]]
rule = \"reforge.codebase.large_file\"
path = \"src/app.py\"
reason = \"legacy\"
";
    assert!(diff_configs(old, tightened).is_empty());
}

#[test]
fn invalid_configs_and_newly_added_narrow_configs_fail_closed() {
    let base = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    for bad in [
        "version = 2\n[codebase\npreset = ",
        "version = 2\n[scope]\nunknown-key = true\n",
    ] {
        let f = diff_configs(base, bad);
        assert_eq!(f.len(), 1);
        assert!(f[0].issue_id.contains("config_invalid"));
    }

    // Broken base config still emits baseline_config_invalid and checks new config against defaults.
    let broken_base = diff_configs(
        "version = 2\n[codebase\npreset = ",
        "version = 2\n[rules]\ndisable = [\"reforge.codebase.large_file\"]\n",
    );
    assert!(
        broken_base
            .iter()
            .any(|f| f.issue_id.contains("baseline_config_invalid"))
    );
    assert!(
        broken_base
            .iter()
            .any(|f| f.message.contains("reforge.codebase.large_file"))
    );

    // Newly added config: invalid fails closed, narrow blocks omitted defaults, agent-guard passes.
    let mut out = Vec::new();
    evaluate_toml_diff(
        "reforge.toml",
        None,
        "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n",
        &[],
        &mut out,
    );
    assert!(out.iter().any(
        |f| f.message.contains("omits default check rule") && f.message.contains("anti_gaming")
    ));

    let mut ok_out = Vec::new();
    evaluate_toml_diff(
        "reforge.toml",
        None,
        "version = 2\n[rules]\nprofile = \"agent-guard\"\n",
        &[],
        &mut ok_out,
    );
    assert!(ok_out.is_empty());
}

#[test]
fn candidate_collection_relative_paths_and_symlink_config_tampering() {
    use crate::check::git_diff::DiffScope;
    let repo = crate::test_support::TestGitRepo::new("cfg-tamper-misc");
    let config = Config::parse_toml_with_default_profile(
        "version = 2\n[scope]\nignore-paths = [\"ignored_pkg/**\"]\n",
        "starter",
    )
    .unwrap();
    let mut scope = DiffScope::default();
    for p in [
        "packages/app/reforge.toml",
        "tests/sample/reforge.toml",
        "fixtures/demo/reforge.toml",
        "ignored_pkg/reforge.toml",
        "dist/reforge.toml",
    ] {
        scope.files.insert(
            p.into(),
            super::super::super::git_diff::ChangedFile::empty(p.into(), false),
        );
    }
    let mut ren = super::super::super::git_diff::ChangedFile::empty(
        "packages/ren/reforge.toml.bak".into(),
        false,
    );
    ren.renamed_from = Some("packages/ren/reforge.toml".into());
    scope.files.insert(ren.path.clone(), ren);

    let ctx = CheckEvalContext::new(&repo.dir, None, &config, &scope, &[], false).unwrap();
    let candidates = collect_config_candidates(&repo.dir, &repo.dir, &ctx);
    assert_eq!(
        candidates,
        vec![
            resolve_best_effort(&repo.dir.join("reforge.toml")),
            resolve_best_effort(&repo.dir.join("packages/app/reforge.toml")),
            resolve_best_effort(&repo.dir.join("packages/ren/reforge.toml")),
        ]
    );
    let explicit_fixture = repo.dir.join("fixtures/demo/reforge.toml");
    let explicit_ctx = CheckEvalContext::new(
        &repo.dir,
        Some(&explicit_fixture),
        &config,
        &scope,
        &[],
        false,
    )
    .unwrap();
    assert!(
        collect_config_candidates(&repo.dir, &repo.dir, &explicit_ctx)
            .contains(&resolve_best_effort(&explicit_fixture))
    );
    assert_eq!(
        relative_path_between(
            Path::new("/repo/packages/app"),
            Path::new("/repo/reforge.toml")
        ),
        Some(PathBuf::from("../../reforge.toml"))
    );

    // Replacing committed reforge.toml with a git mode 120000 symlink triggers config_deleted.
    repo.write(
        "reforge.toml",
        "version = 2\n[codebase]\nmax-file-lines = 250\n",
    );
    repo.commit_all("init");
    repo.write("target.txt", "/tmp/weak.toml");
    let sha = repo.git(&["hash-object", "-w", "target.txt"]);
    std::fs::remove_file(repo.dir.join("target.txt")).unwrap();
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{sha},reforge.toml"),
    ]);

    let staged =
        super::super::super::git_diff::collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
    let default_cfg = Config::defaults();
    let ctx = CheckEvalContext::new(&repo.dir, None, &default_cfg, &staged, &[], false).unwrap();
    let mut findings = Vec::new();
    evaluate_config_tampering(&ctx, &mut findings).unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f.issue_id.contains("config_deleted"))
    );
}
