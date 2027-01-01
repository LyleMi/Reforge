use super::revisions::{DiffRefSpec, parse_diff_ref_spec};
use super::*;
use crate::test_support::TestGitRepo;

#[test]
fn parse_diff_ref_spec_and_error_propagation() {
    assert_eq!(
        parse_diff_ref_spec("...feature"),
        DiffRefSpec::TripleDot {
            left: "HEAD",
            right: "feature"
        }
    );
    assert_eq!(
        parse_diff_ref_spec("HEAD~2.."),
        DiffRefSpec::DoubleDot {
            left: "HEAD~2",
            right: "HEAD"
        }
    );
    assert_eq!(parse_diff_ref_spec("HEAD~1"), DiffRefSpec::Single("HEAD~1"));

    let non_git = TestGitRepo::temp_dir("overrides-err");
    let scope = DiffScope {
        source_label: "staged".into(),
        diff_source: DiffSource::Staged {
            git_root: non_git.clone(),
            has_head: true,
        },
        scan_root: Some(non_git.clone()),
        files: BTreeMap::from([("a.rs".into(), ChangedFile::empty("a.rs".into(), false))]),
        ..Default::default()
    };
    assert!(scope.target_source_overrides().is_err());
    let _ = std::fs::remove_dir_all(&non_git);
}

#[test]
fn staged_and_range_overrides_isolate_worktree_binary_and_trees() {
    let repo = TestGitRepo::new("tree-iso");
    repo.write("src/a.rs", "pub fn a() -> i32 { 1 }\n");
    repo.write("src/b.rs", "pub fn b() -> i32 { 1 }\n");
    repo.write("pkg/mod.rs", "pub fn p() {}\n");
    repo.commit_all("A");
    repo.write("src/a.rs", "pub fn a() -> i32 { 2 }\n");
    repo.commit_all("B");

    repo.write("src/a.rs", [0x00, 0xff, 0xfe]);
    repo.git(&["add", "src/a.rs"]);
    repo.write("src/a.rs", "pub fn unstaged_leak() {}\n");
    repo.write("src/b.rs", "pub fn b() -> i32 { 999 }\n");
    repo.write("src/c.rs", "pub fn c() {}\n");
    std::fs::remove_dir_all(repo.dir.join("pkg")).unwrap();
    repo.write("pkg", "file colliding with tree\n");

    let staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
    let root = staged.scan_root.as_deref().unwrap();
    let s_ov = staged.target_source_overrides().unwrap();
    assert_eq!(
        s_ov.get(&root.join("src/a.rs")),
        Some(&Some(vec![0x00, 0xff, 0xfe]))
    );
    assert_eq!(
        s_ov.get(&root.join("src/b.rs")),
        Some(&Some(b"pub fn b() -> i32 { 1 }\n".to_vec()))
    );
    assert_eq!(s_ov.get(&root.join("src/c.rs")), Some(&None));
    assert_eq!(s_ov.get(&root.join("pkg")), Some(&None));
    assert_eq!(
        s_ov.get(&root.join("pkg/mod.rs")),
        Some(&Some(b"pub fn p() {}\n".to_vec()))
    );

    let range = collect_diff_scope(&repo.dir, Some("HEAD~1..HEAD"), false, &[]).unwrap();
    let r_ov = range.target_source_overrides().unwrap();
    assert_eq!(
        r_ov.get(&root.join("src/a.rs")),
        Some(&Some(b"pub fn a() -> i32 { 2 }\n".to_vec()))
    );
    assert_eq!(r_ov.get(&root.join("src/c.rs")), Some(&None));
    assert_eq!(r_ov.get(&root.join("pkg")), Some(&None));
}

#[test]
fn explicit_files_expands_dirs_renames_deleted_blobs_and_rejects_typos() {
    let repo = TestGitRepo::new("explicit-all");
    repo.write("src/mod.rs", "pub fn a() -> i32 { 1 }\n");
    repo.write("src/clean.rs", "pub fn c() {}\n");
    repo.write("src/deleted.rs", "pub fn gone() {}\n");
    repo.write("removed_dir/old.rs", "pub fn old() {}\n");
    repo.write("src/old_name.rs", "pub fn stable() {}\n");
    repo.commit_all("init");

    repo.write("src/mod.rs", "pub fn a() -> i32 { 2 }\n");
    repo.write("src/new.rs", "pub fn added() {}\n");
    std::fs::remove_file(repo.dir.join("src/deleted.rs")).unwrap();
    std::fs::remove_dir_all(repo.dir.join("removed_dir")).unwrap();
    repo.git(&["mv", "src/old_name.rs", "src/new_name.rs"]);

    let dir_scope = collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("src")]).unwrap();
    assert!(!dir_scope.contains_path("src"));
    assert!(
        dir_scope
            .get("src/clean.rs")
            .is_some_and(|f| !f.has_hunk_data && !f.is_new)
    );
    assert!(dir_scope.contains_path("src/new.rs"));
    assert!(
        dir_scope
            .get("src/deleted.rs")
            .is_some_and(|f| f.is_deleted)
    );

    let tree_scope =
        collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("removed_dir")]).unwrap();
    assert!(
        tree_scope
            .get("removed_dir/old.rs")
            .is_some_and(|f| f.is_deleted)
    );
    assert!(collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("src/typo.rs")]).is_err());

    for pair in [
        vec![
            PathBuf::from("src/old_name.rs"),
            PathBuf::from("src/new_name.rs"),
        ],
        vec![
            PathBuf::from("src/new_name.rs"),
            PathBuf::from("src/old_name.rs"),
        ],
    ] {
        let scope = collect_diff_scope(&repo.dir, None, false, &pair).unwrap();
        assert_eq!(scope.changed_paths(), vec!["src/new_name.rs".to_string()]);
        assert_eq!(
            scope
                .get("src/new_name.rs")
                .unwrap()
                .renamed_from
                .as_deref(),
            Some("src/old_name.rs")
        );
    }
}

#[test]
fn config_reads_enforce_utf8_strip_bom_skip_corrupt_base_and_ignore_symlinks() {
    let repo = TestGitRepo::new("cfg-sym");
    repo.write("reforge.toml", [0xff, 0xfe, 0x80]);
    repo.write("src/app.rs", "pub fn ok() {}\n");
    repo.write("pkg/mod.rs", "pub fn p() {}\n");
    repo.commit_all("corrupt head");

    repo.write("reforge.toml", "\u{feff}version = 2\n");
    repo.git(&["add", "reforge.toml"]);
    let staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
    assert_eq!(
        staged
            .read_target_config_text(&repo.dir.join("reforge.toml"))
            .unwrap(),
        Some(Some("version = 2\n".into()))
    );
    assert!(
        staged
            .read_config_revisions(&repo.dir.join("reforge.toml"))
            .is_err()
    );
    assert_eq!(staged.read_base_file("pkg").unwrap(), None);

    repo.write("reforge.toml", [0xff, 0xfe]);
    repo.git(&["add", "reforge.toml"]);
    assert!(
        collect_diff_scope(&repo.dir, None, true, &[])
            .unwrap()
            .read_target_config_text(&repo.dir.join("reforge.toml"))
            .is_err()
    );

    repo.write("reforge.toml", "version = 2\n");
    repo.commit_all("valid");
    repo.write("link_target.txt", "target");
    let sha = repo.git(&["hash-object", "-w", "link_target.txt"]);
    std::fs::remove_file(repo.dir.join("link_target.txt")).unwrap();
    for p in ["reforge.toml", "src/app.rs"] {
        repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{sha},{p}"),
        ]);
    }
    let sym_staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
    assert_eq!(
        sym_staged
            .read_target_config_text(&repo.dir.join("reforge.toml"))
            .unwrap(),
        Some(None)
    );
    assert_eq!(sym_staged.read_target_file("src/app.rs").unwrap(), None);
    repo.git(&["commit", "-q", "-m", "symlinks"]);
    let sym_range = collect_diff_scope(&repo.dir, Some("HEAD~1..HEAD"), false, &[]).unwrap();
    assert_eq!(
        sym_range
            .read_target_config_text(&repo.dir.join("reforge.toml"))
            .unwrap(),
        Some(None)
    );
    assert_eq!(sym_range.read_target_file("src/app.rs").unwrap(), None);
}
