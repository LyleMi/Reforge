use super::*;

fn removed(old_line: usize, new_anchor: usize, hunk_index: usize, text: &str) -> RemovedLine {
    RemovedLine {
        old_line,
        new_anchor,
        hunk_index,
        text: text.to_string(),
    }
}

fn edited_file(
    path: &str,
    ranges: Vec<LineRange>,
    added: Vec<(usize, &str)>,
    removed_lines: Vec<RemovedLine>,
) -> ChangedFile {
    let added_lines: Vec<(usize, String)> = added.into_iter().map(|(l, s)| (l, s.into())).collect();
    ChangedFile {
        path: path.into(),
        renamed_from: None,
        renamed_from_outside_scan: None,
        is_new: false,
        is_deleted: false,
        net_lines: added_lines.len() as isize - removed_lines.len() as isize,
        ranges,
        added_lines,
        removed_lines,
        has_hunk_data: true,
    }
}

fn changed_file_from_diff(path: &str, old: &str, new: &str) -> ChangedFile {
    let (ol, nl): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let (m, n) = (ol.len(), nl.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if ol[i] == nl[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut ops, mut i, mut j) = (Vec::new(), 0, 0);
    while i < m && j < n {
        if ol[i] == nl[j] {
            ops.push((0u8, 0, ""));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push((1, i + 1, ol[i]));
            i += 1;
        } else {
            ops.push((2, j + 1, nl[j]));
            j += 1;
        }
    }
    ops.extend((i..m).map(|k| (1, k + 1, ol[k])));
    ops.extend((j..n).map(|k| (2, k + 1, nl[k])));

    let (mut ranges, mut added_lines, mut removed_lines, mut cur_new, mut idx) =
        (Vec::new(), Vec::new(), Vec::new(), 0usize, 0);
    while idx < ops.len() {
        if ops[idx].0 == 0 {
            cur_new += 1;
            idx += 1;
            continue;
        }
        let hunk_idx = ranges.len();
        let (mut dels, mut adds) = (Vec::new(), Vec::new());
        while idx < ops.len() && ops[idx].0 != 0 {
            let (kind, line_no, text) = ops[idx];
            if kind == 1 {
                dels.push((line_no, text));
            } else {
                adds.push((line_no, text));
                cur_new = line_no;
            }
            idx += 1;
        }
        let start = adds.first().map_or(cur_new.max(1), |&(l, _)| l);
        let end = adds.last().map_or(start, |&(l, _)| l);
        ranges.push(LineRange { start, end });
        removed_lines.extend(
            dels.into_iter()
                .map(|(l, t)| removed(l, start, hunk_idx, t)),
        );
        added_lines.extend(adds.into_iter().map(|(l, t)| (l, t.to_string())));
    }
    ChangedFile {
        path: path.into(),
        renamed_from: None,
        renamed_from_outside_scan: None,
        is_new: false,
        is_deleted: false,
        net_lines: n as isize - m as isize,
        ranges,
        added_lines,
        removed_lines,
        has_hunk_data: true,
    }
}

fn inline_findings(old: &str, new: &str) -> Vec<CheckFinding> {
    let old_parsed = ParsedSource::parse(Path::new("src/lib.rs"), old);
    let new_parsed = ParsedSource::parse(Path::new("src/lib.rs"), new);
    let mut out = Vec::new();
    check_rust_inline_test_weakening(
        old_parsed.as_ref(),
        new_parsed.as_ref(),
        &changed_file_from_diff("src/lib.rs", old, new),
        &mut out,
    );
    out
}

fn test_findings(path: &str, old: &str, new: &str) -> Vec<CheckFinding> {
    let old_parsed = ParsedSource::parse(Path::new(path), old);
    let new_parsed = ParsedSource::parse(Path::new(path), new);
    let mut out = Vec::new();
    check_test_file_weakening(
        old_parsed.as_ref(),
        new_parsed.as_ref(),
        &changed_file_from_diff(path, old, new),
        &mut out,
    );
    out
}

#[test]
fn catches_deleted_test_file_and_net_or_vacuous_assertion_loss() {
    let mut deleted = edited_file(
        "tests/test_del.py",
        Vec::new(),
        Vec::new(),
        vec![
            removed(1, 1, 0, "def test_ok():"),
            removed(2, 1, 0, "    assert x == 1"),
        ],
    );
    deleted.is_deleted = true;
    let mut del_out = Vec::new();
    check_test_file_weakening(None, None, &deleted, &mut del_out);
    assert_eq!(del_out.len(), 1);
    assert!(del_out[0].issue_id.contains("test_file_deleted"));

    let vacuous = edited_file(
        "tests/test_ml.rs",
        vec![LineRange { start: 10, end: 12 }],
        vec![(10, "    assert!("), (11, "        true"), (12, "    );")],
        vec![removed(10, 10, 0, "    assert_eq!(actual, expected);")],
    );
    let mut vac_out = Vec::new();
    check_test_file_weakening(None, None, &vacuous, &mut vac_out);
    assert!(vac_out.iter().any(
        |f| f.issue_id.contains("vacuous_assertion") && f.changed_locations[0].line == Some(10)
    ));
    assert!(
        vac_out
            .iter()
            .any(|f| f.message.contains("replaces 1 real test assertion"))
    );

    let net_loss = edited_file(
        "tests/test_calc.py",
        vec![LineRange { start: 2, end: 2 }],
        vec![(2, "    assert result == 42")],
        vec![
            removed(2, 2, 0, "    assert a == 1"),
            removed(3, 2, 0, "    assert b == 2"),
            removed(4, 2, 0, "    assert c == 3"),
        ],
    );
    let mut loss_out = Vec::new();
    check_test_file_weakening(None, None, &net_loss, &mut loss_out);
    assert!(loss_out.iter().any(|f| f.message.contains("net loss: 2")));
}

#[test]
fn detects_single_and_multiline_skip_directives_with_exact_start_line() {
    for (path, lines, expected_line) in [
        (
            "tests/test_a.rs",
            vec![
                (10, "    let a = 1;"),
                (11, "#["),
                (12, "    ignore"),
                (13, "]"),
            ],
            11,
        ),
        (
            "tests/test_b.rs",
            vec![(5, "#[cfg("), (6, "    any()"), (7, ")]")],
            5,
        ),
        (
            "tests/Tests.cs",
            vec![(10, "[Fact("), (11, "    Skip = \"flaky\""), (12, ")]")],
            10,
        ),
        (
            "tests/app.test.ts",
            vec![(20, "test"), (21, "  .skip(\"broken\", () => {})")],
            20,
        ),
    ] {
        let range = LineRange {
            start: lines[0].0,
            end: lines.last().unwrap().0,
        };
        let mut out = Vec::new();
        check_test_file_weakening(
            None,
            None,
            &edited_file(path, vec![range], lines, Vec::new()),
            &mut out,
        );
        assert_eq!(out.len(), 1, "{path}: {out:?}");
        assert!(out[0].issue_id.contains("test_skip_added"));
        assert_eq!(out[0].changed_locations[0].line, Some(expected_line));
    }
}

#[test]
fn catches_stripped_test_attributes_and_cfg_disabling_bypasses() {
    let old_inline = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn works() {\n        assert_eq!(add(1, 2), 3);\n    }\n}\n";

    // Stripping #[test] or #[cfg(test)] on inline tests, helper with assertions, and dedicated test files.
    for (old, new) in [
        (
            "#[test]\nfn surviving() {\n    work();\n}\n",
            "fn surviving() {\n    work();\n}\n",
        ),
        ("#[cfg(test)]\nmod tests;\n", "mod tests;\n"),
        (
            "#[cfg(test)]\nfn check_inv(x: i32) {\n    assert_eq!(x, 1);\n}\n",
            "fn check_inv(x: i32) {\n    assert_eq!(x, 1);\n}\n",
        ),
        (old_inline, &old_inline.replace("    #[test]\n", "")),
        (old_inline, &old_inline.replace("#[cfg(test)]\n", "")),
    ] {
        let f = inline_findings(old, new);
        assert_eq!(
            f.iter()
                .filter(|x| x.issue_id.contains("test_attribute_removed"))
                .count(),
            1,
            "{f:?}"
        );
    }

    let dedicated = "#[tokio::test]\nasync fn ep() {\n    assert_eq!(1 + 1, 2);\n}\n";
    assert!(
        test_findings(
            "tests/int.rs",
            dedicated,
            dedicated.trim_start_matches("#[tokio::test]\n")
        )
        .iter()
        .any(|f| f.issue_id.contains("test_attribute_removed"))
    );

    // Replacing #[cfg(test)] with #[cfg(not(test))] / #[cfg(feature = ...)] / #[cfg(any())] or wrapping in #[cfg(false)].
    assert!(
        inline_findings(old_inline, &old_inline.replace("#[test]", "#[cfg(any())]"))
            .iter()
            .any(|f| f.issue_id.contains("test_skip_added"))
    );
    for repl in [
        "#[cfg(not(test))]\nmod disabled {",
        "#[cfg(feature = \"never\")]\nmod disabled {",
    ] {
        let mutated = old_inline.replace("#[cfg(test)]\nmod tests {", repl);
        assert!(!inline_findings(old_inline, &mutated).is_empty());
        assert!(!test_findings("tests/u.rs", old_inline, &mutated).is_empty());
    }
    let wrapped = format!(
        "pub fn add(a: i32, b: i32) -> i32 {{ a + b }}\n#[cfg(false)]\nmod d {{\n{}}}\n#[cfg(test)]\nmod dummy {{ #[test] fn ok() {{ let x = 1; assert_eq!(x, 1); }} }}\n",
        &old_inline[44..]
    );
    assert!(
        inline_findings(old_inline, &wrapped)
            .iter()
            .any(|f| f.issue_id.contains("test_attribute_removed"))
    );
}

#[test]
fn catches_deleted_inline_test_modules_and_renamed_away_tests() {
    let old_panic = "pub fn boom() { panic!(\"boom\"); }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    #[should_panic]\n    fn panics() { super::boom(); }\n}\n";
    let f1 = inline_findings(old_panic, "pub fn boom() { panic!(\"boom\"); }\n");
    assert_eq!(f1.len(), 1);
    assert!(f1[0].issue_id.contains("test_module_deleted"));

    // Deleting a module with 2+ assertions emits assertions_deleted once (no duplicate test_module_deleted).
    let old_two = "pub fn one() -> i32 { 1 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() { assert_eq!(super::one(), 1); assert_ne!(super::one(), 2); }\n}\n";
    let f2 = inline_findings(old_two, "pub fn one() -> i32 { 1 }\n");
    assert_eq!(f2.len(), 1);
    assert!(f2[0].issue_id.contains("assertions_deleted"));

    // Deleting entire .rs file with inline tests emits test_file_deleted; emptying dedicated test file emits test_module_deleted.
    let mut del_rs = changed_file_from_diff("src/lib.rs", old_panic, "");
    del_rs.is_deleted = true;
    let old_panic_parsed = ParsedSource::parse(Path::new("src/lib.rs"), old_panic);
    let mut f3 = Vec::new();
    check_rust_inline_test_weakening(old_panic_parsed.as_ref(), None, &del_rs, &mut f3);
    assert_eq!(f3.len(), 1);
    assert!(f3[0].issue_id.contains("test_file_deleted"));
    assert!(
        test_findings(
            "tests/p.rs",
            "#[test]\n#[should_panic]\nfn p() { panic!(); }\n",
            ""
        )[0]
        .issue_id
        .contains("test_module_deleted")
    );

    // Renamed-away test files and Rust files with inline tests.
    use crate::check::git_diff::{DiffScope, DiffSource};
    use crate::test_support::TestGitRepo;
    let repo = TestGitRepo::new("tw-renames");
    repo.write("tests/test_auth.py", "def test_ok():\n    assert 1 == 1\n");
    repo.write("src/with_tests.rs", "pub fn f() -> i32 { 1 }\n#[cfg(test)]\nmod t { #[test] fn ok() { assert_eq!(super::f(), 1); } }\n");
    repo.write("src/plain.rs", "pub fn g() -> i32 { 2 }\n");
    repo.commit_all("init");

    let cfg = reforge_engine::api::Config::parse_toml_with_default_profile(
        "version = 2\n[scope]\nignore-paths = [\"vendor/**\"]\n",
        "starter",
    )
    .unwrap();
    let ren = |p: &str, from: Option<&str>, out_from: Option<&str>| {
        let mut e = ChangedFile::empty(p.into(), false);
        e.renamed_from = from.map(Into::into);
        e.renamed_from_outside_scan = out_from.map(Into::into);
        (p.to_string(), e)
    };
    use std::collections::BTreeMap;
    let scope = DiffScope::for_test(
        "working-tree",
        DiffSource::WorkingTree {
            git_root: repo.dir.clone(),
            has_head: true,
        },
        Some(repo.dir.clone()),
        BTreeMap::from([
            ren("vendor/test_auth.py", Some("tests/test_auth.py"), None),
            ren("src/with_tests.rs.bak", Some("src/with_tests.rs"), None),
            ren("src/plain.rs.bak", Some("src/plain.rs"), None),
            ren("src/moved.rs", None, Some("other/tests/t.rs")),
        ]),
    );
    let ctx = CheckEvalContext::new(&repo.dir, None, &cfg, &scope, &[], false).unwrap();
    let mut findings = Vec::new();
    evaluate_test_weakening(&ctx, &mut findings).unwrap();
    for expected in [
        "vendor/test_auth.py",
        "src/with_tests.rs.bak",
        "other/tests/t.rs",
    ] {
        assert!(
            findings.iter().any(|f| f.message.contains(expected)),
            "{expected}: {findings:?}"
        );
    }
    assert!(
        !findings
            .iter()
            .any(|f| f.message.contains("src/plain.rs.bak"))
    );
}

#[test]
fn symmetric_multiline_assertion_counting_and_anchor_line() {
    // Editing surviving multiline assertions or inserting blank lines must NOT mask 2 deletions.
    let old = "#[test]\nfn checks() {\n    assert_eq!(\n        a(),\n        1\n    );\n    assert_eq!(b(), 2);\n    assert_eq!(c(), 3);\n}\n";
    let new_blank =
        "#[test]\nfn checks() {\n    assert_eq!(\n        a(),\n\n        1\n    );\n}\n";
    let f = test_findings("tests/sym.rs", old, new_blank);
    assert!(
        f.iter()
            .any(|x| x.issue_id.contains("assertions_deleted")
                && x.changed_locations[0].line == Some(7)),
        "{f:?}"
    );

    // Deleting lines inside surviving multiline assertions or inside block comments must NOT false-positive.
    let old_ml = "#[test]\nfn ok() {\n    /*\n    assert_eq!(dead_a(), 1);\n    assert_eq!(dead_b(), 2);\n    */\n    assert_eq!(\n        got,\n        vec![\n            1,\n            2,\n        ],\n    );\n}\n";
    let new_ml = old_ml
        .replace(
            "    assert_eq!(dead_a(), 1);\n    assert_eq!(dead_b(), 2);\n",
            "",
        )
        .replace("            2,\n", "");
    assert!(test_findings("tests/ml_ok.rs", old_ml, &new_ml).is_empty());

    // Disjoint removed hunks stay separate in snippet fallback.
    let groups = crate::check::git_diff::group_removed_hunks_with_start(&[
        removed(10, 10, 0, "assert_eq!(a, 1);"),
        removed(11, 10, 0, "assert_eq!(b, 2);"),
        removed(13, 11, 1, "assert_eq!(c, 3);"),
    ]);
    assert_eq!(groups.len(), 2);
}

#[test]
fn legitimate_rust_test_refactors_do_not_false_positive() {
    // 1. Attribute swap, move, #[tokio::test] migration, merging tests, unwrapping/consolidating #[cfg(test)] mods, helper promotion.
    assert!(
        inline_findings(
            "#[test]\n#[should_panic]\nfn p() { panic!(); }\n",
            "#[should_panic]\n#[test]\nfn p() { panic!(); }\n"
        )
        .is_empty()
    );
    assert!(inline_findings(
        "#[test]\nfn a() { assert_eq!(add(1, 2), 3); }\n#[test]\nfn b() { assert_eq!(add(2, 3), 5); }\n",
        "#[tokio::test(\n    flavor = \"multi_thread\"\n)]\nasync fn ab() { assert_eq!(add(1, 2), 3); assert_eq!(add(2, 3), 5); }\n"
    ).is_empty());
    assert!(inline_findings(
        "#[cfg(test)]\nmod a { #[test] fn x() {} }\n#[cfg(test)]\nmod b { #[test] fn y() {} }\n",
        "#[cfg(test)]\nmod tests { #[test] fn x() {} #[test] fn y() {} }\n"
    ).is_empty());
    assert!(
        inline_findings(
            "#[cfg(test)]\npub(super) fn helper(x: i32) -> i32 { x + 1 }\n",
            "pub(super) fn helper(x: i32) -> i32 { x + 1 }\n"
        )
        .is_empty()
    );
    assert!(inline_findings(
        "pub fn add(a: i32) -> i32 { a }\n#[test]\nfn t() {\n    // comment\n    assert_eq!(add(1), 1);\n}\n",
        "pub fn add(a: i32) -> i32 { a }\n    // comment\n"
    ).iter().all(|f| !f.issue_id.contains("test_attribute_removed")));
}
