use super::tests::TestWorkspace;
use super::*;
use std::fs;

fn assert_common_language_cleanup(cases: &[(&str, &str, &str)]) {
    for &(path, source, literal) in cases {
        let workspace = TestWorkspace::new();
        workspace.write(path, source);
        let inventory = workspace.pick();
        assert!(
            inventory.skipped.is_empty(),
            "{path}: {:?}",
            inventory.skipped
        );
        assert_eq!(inventory.comments.len(), 1, "{path}");
        assert_eq!(
            extract::body(&inventory.comments[0].text),
            "remove",
            "{path}"
        );
        let plan = prepare_all(&workspace.0, &Config::defaults())
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        assert_eq!(plan.files.len(), 1, "{path}");
        let saved: CleanPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        apply(&saved).unwrap_or_else(|error| panic!("{path}: {error}"));
        let cleaned = fs::read_to_string(workspace.0.join(path)).unwrap();
        assert!(cleaned.contains(literal), "{path}: {cleaned}");
        assert!(!cleaned.contains("remove"), "{path}: {cleaned}");
        assert!(workspace.pick().comments.is_empty(), "{path}");
    }
}

#[test]
fn core_languages_remove_comments_and_preserve_literal_delimiters() {
    assert_common_language_cleanup(&[
        ("a.py", "# remove\nx = '# literal'\n", "# literal"),
        (
            "a.go",
            "package main\n// remove\nvar x = `// literal`\n",
            "// literal",
        ),
        (
            "A.java",
            "// remove\nclass A { String x = \"// literal\"; }\n",
            "// literal",
        ),
        (
            "a.cs",
            "// remove\nclass A { string x = @\"// literal\"; }\n",
            "// literal",
        ),
        ("a.kt", "// remove\nval x = \"// literal\"\n", "// literal"),
        (
            "a.lean",
            "-- remove\ndef x := \"-- literal\"\n",
            "-- literal",
        ),
        (
            "a.php",
            "<?php\n# remove\n$x = '// literal';\n",
            "// literal",
        ),
        ("a.rb", "# remove\nx = '# literal'\n", "# literal"),
        ("a.sh", "# remove\nx='# literal'\n", "# literal"),
        ("a.ps1", "# remove\n$x = '# literal'\n", "# literal"),
    ]);
}

#[cfg(feature = "extended-comments")]
#[test]
fn extended_languages_remove_comments_and_preserve_literal_delimiters() {
    assert_common_language_cleanup(&[
        ("a.dart", "// remove\nvar x = '// literal';\n", "// literal"),
        (
            "a.c",
            "// remove\nconst char *x = \"// literal\";\n",
            "// literal",
        ),
        (
            "a.cpp",
            "/* remove */\nauto x = R\"(// literal)\";\n",
            "// literal",
        ),
        (
            "a.swift",
            "// remove\nlet x = \"// literal\"\n",
            "// literal",
        ),
        ("a.lua", "-- remove\nx = [=[-- literal]=]\n", "-- literal"),
        (
            "a.scala",
            "// remove\nval x = \"// literal\"\n",
            "// literal",
        ),
        ("a.R", "# remove\nx <- '# literal'\n", "# literal"),
        (
            "a.html",
            "<!-- remove -->\n<div title=\"<!-- literal -->\">x</div>\n",
            "<!-- literal -->",
        ),
        (
            "a.css",
            "/* remove */\na { content: '/* literal */'; }\n",
            "/* literal */",
        ),
        (
            "a.jsonc",
            "// remove\n{\"x\": \"// literal\"}\n",
            "// literal",
        ),
        ("a.yaml", "# remove\nx: '# literal'\n", "# literal"),
        ("a.toml", "# remove\nx = '# literal'\n", "# literal"),
        ("a.sql", "-- remove\nSELECT '-- literal';\n", "-- literal"),
    ]);
}

#[test]
fn recognizes_block_bodies_and_exact_selectors_across_languages() {
    let cases: &[(&str, &str)] = &[
        ("a.rb", "=begin\nremove\n=end\nx = 1\n"),
        ("a.ps1", "<# remove #>\n$x = 1\n"),
        ("a.lean", "/- remove -/\ndef x := 1\n"),
        #[cfg(feature = "extended-comments")]
        ("a.lua", "--[==[remove]==]\nx = 1\n"),
        #[cfg(feature = "extended-comments")]
        ("a.sql", "/* remove */\nSELECT 1;\n"),
    ];
    for &(path, source) in cases {
        let workspace = TestWorkspace::new();
        workspace.write(path, source);
        let selection = Selection {
            text: vec!["remove".into()],
            kind: Some(CommentKind::Block),
            ..Default::default()
        };
        let plan = prepare(&workspace.0, &Config::defaults(), &selection).unwrap();
        assert_eq!(plan.selected_comments, 1, "{path}");
        apply(&plan).unwrap();
        assert!(workspace.pick().comments.is_empty(), "{path}");
    }
}

#[test]
fn preserves_docstrings_heredocs_and_sql_comment_statements() {
    let cases: &[(&str, &str)] = &[
        (
            "a.py",
            "\"\"\"# module documentation\"\"\"\n# remove\nx = 1\n",
        ),
        ("a.sh", "cat <<'EOF'\n# literal\nEOF\n# remove\n"),
        ("a.rb", "x = <<~TEXT\n# literal\nTEXT\n# remove\n"),
        #[cfg(feature = "extended-comments")]
        (
            "a.sql",
            "COMMENT ON TABLE users IS 'description';\n-- remove\n",
        ),
        #[cfg(feature = "extended-comments")]
        ("a.yaml", "x: |\n  # literal\n# remove\n"),
        #[cfg(feature = "extended-comments")]
        (
            "a.html",
            "<script>const x = '// literal'; // retained</script>\n<!-- remove -->\n",
        ),
    ];
    for &(path, source) in cases {
        let workspace = TestWorkspace::new();
        workspace.write(path, source);
        let inventory = workspace.pick();
        assert!(
            inventory.skipped.is_empty(),
            "{path}: {:?}",
            inventory.skipped
        );
        assert_eq!(
            inventory.comments.len(),
            1,
            "{path}: {:?}",
            inventory.comments
        );
        let plan = prepare_all(&workspace.0, &Config::defaults()).unwrap();
        apply(&plan).unwrap();
        assert_eq!(
            fs::read_to_string(workspace.0.join(path)).unwrap(),
            source
                .replace("# remove\n", "")
                .replace("-- remove\n", "")
                .replace("<!-- remove -->\n", ""),
            "{path}"
        );
    }
}

#[test]
fn selected_cleanup_protects_cross_language_tool_directives() {
    let cases: &[(&str, &str)] = &[
        ("a.py", "# coding: utf-8\nx = 1 # noqa\n"),
        ("a.go", "//go:build linux\n\npackage main\n"),
        (
            "a.sh",
            "#!/bin/bash\n# shellcheck disable=SC2086\necho hi\n",
        ),
        ("a.rb", "# frozen_string_literal: true\nx = 1\n"),
        ("a.ps1", "#requires -Version 7\n$x = 1\n"),
        #[cfg(feature = "extended-comments")]
        ("a.cpp", "// clang-format off\nint x;\n"),
    ];
    for &(path, source) in cases {
        let workspace = TestWorkspace::new();
        workspace.write(path, source);
        let inventory = workspace.pick();
        assert!(
            inventory.skipped.is_empty(),
            "{path}: {:?}",
            inventory.skipped
        );
        assert!(!inventory.comments.is_empty(), "{path}");
        assert!(
            inventory.comments.iter().all(|comment| comment.protected),
            "{path}: {:?}",
            inventory.comments
        );
        let plan = prepare(
            &workspace.0,
            &Config::defaults(),
            &Selection {
                ids: inventory
                    .comments
                    .iter()
                    .map(|comment| comment.id.clone())
                    .collect(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(plan.files.is_empty(), "{path}");
    }
}

#[test]
fn removes_comment_only_files_across_grammars() {
    let cases: &[(&str, &str)] = &[
        ("a.py", "# remove\n"),
        #[cfg(feature = "extended-comments")]
        ("a.yaml", "# remove\n"),
        #[cfg(feature = "extended-comments")]
        ("a.toml", "# remove\n"),
        #[cfg(feature = "extended-comments")]
        ("a.html", "<!-- remove -->\n"),
        #[cfg(feature = "extended-comments")]
        ("a.lua", "-- remove\n"),
        #[cfg(feature = "extended-comments")]
        ("a.sql", "-- remove\n"),
    ];
    for &(path, source) in cases {
        let workspace = TestWorkspace::new();
        workspace.write(path, source);
        let plan = prepare_all(&workspace.0, &Config::defaults())
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        assert_eq!(plan.files.len(), 1, "{path}");
        apply(&plan).unwrap();
        assert_eq!(
            fs::read_to_string(workspace.0.join(path)).unwrap(),
            "",
            "{path}"
        );
    }
}

#[test]
fn lean_doc_comments_are_protected_while_plain_comments_clean() {
    let workspace = TestWorkspace::new();
    workspace.write(
        "Demo.lean",
        "/-! Module doc -/\n/-- Function doc -/\n-- remove\ndef add (a b : Nat) : Nat := a + b\n",
    );
    let inventory = workspace.pick();
    assert!(inventory.skipped.is_empty(), "{:?}", inventory.skipped);
    assert_eq!(inventory.comments.len(), 3, "{:?}", inventory.comments);
    assert_eq!(inventory.comments[0].kind, CommentKind::Documentation);
    assert!(inventory.comments[0].protected);
    assert_eq!(inventory.comments[1].kind, CommentKind::Documentation);
    assert!(inventory.comments[1].protected);
    assert_eq!(inventory.comments[2].kind, CommentKind::Line);
    assert!(!inventory.comments[2].protected);

    let plan = prepare(
        &workspace.0,
        &Config::defaults(),
        &Selection {
            text: vec!["remove".into()],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plan.selected_comments, 1);
    apply(&plan).unwrap();
    let cleaned = fs::read_to_string(workspace.0.join("Demo.lean")).unwrap();
    assert!(cleaned.contains("/-! Module doc -/"), "{cleaned}");
    assert!(cleaned.contains("/-- Function doc -/"), "{cleaned}");
    assert!(!cleaned.contains("-- remove"), "{cleaned}");
}
