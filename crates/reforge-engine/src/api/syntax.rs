//! Public Tree-sitter syntax helpers for CLI checks and diff-scoped guards.
//!
//! All helpers delegate to `crate::index::parse_source_lenient` and `crate::lang`
//! specifications rather than hand-rolled delimiter or line-prefix scanners.

use std::path::Path;

use crate::index::parse_source_lenient;
use crate::lang::{
    LanguageFamily, assertions, diff_syntax, inline_rust_test_spans_in_tree,
    is_rust_test_attribute_in_tree, syntax_queries,
};

pub use crate::lang::AssertionHit;

/// 1-based inclusive line count of the callable or type declaration starting at
/// `start_line` (accounting for leading attributes/decorators), backed by Tree-sitter.
pub fn symbol_line_span(path: &Path, source: &str, start_line: usize) -> Option<usize> {
    let parsed = parse_source_lenient(path, source)?;
    syntax_queries::symbol_line_span_in_tree(&parsed.tree, parsed.family.spec(), start_line)
}

/// 1-based inclusive `(start_line, end_line)` spans of inline Rust test items
/// (`#[cfg(test)]`, `#[cfg(all(test, ...))]`, `#[test]`, `*::test` on `mod_item` / `function_item`).
pub fn inline_rust_test_spans(source: &str) -> Vec<(usize, usize)> {
    let Some(parsed) = parse_source_lenient(Path::new("inline.rs"), source) else {
        return Vec::new();
    };
    inline_rust_test_spans_in_tree(&parsed.tree, source)
}

/// Check if a Rust snippet line declares a test attribute (used for deleted-hunk fallback).
pub fn is_rust_test_attribute_line(line: &str) -> bool {
    let snippet = format!("{line}\nfn __reforge_stub__() {{}}");
    let Some(parsed) = parse_source_lenient(Path::new("inline.rs"), &snippet) else {
        return false;
    };
    is_rust_test_attribute_in_tree(&parsed.tree, &snippet)
}

/// Replace all Tree-sitter comment nodes with spaces while preserving line endings
/// (1:1 line alignment). Returns `source` unchanged for unsupported extensions.
pub fn strip_comments_for_path(path: &Path, source: &str) -> String {
    let Some(parsed) = parse_source_lenient(path, source) else {
        return source.to_string();
    };
    syntax_queries::strip_comments_in_tree(&parsed.tree, &parsed.file.source)
}

/// Replace all Tree-sitter comment and string-literal nodes with spaces while preserving
/// line endings (1:1 line alignment). Returns `source` unchanged for unsupported extensions.
pub fn strip_comments_and_strings_for_path(path: &Path, source: &str) -> String {
    let Some(parsed) = parse_source_lenient(path, source) else {
        return source.to_string();
    };
    syntax_queries::strip_comments_and_strings_in_tree(&parsed.tree, &parsed.file.source)
}

/// Classify whether a comment-stripped source line opens a control-flow branch or
/// function declaration.
pub fn is_branch_or_fn_opener(line: &str) -> bool {
    diff_syntax::is_branch_or_fn_opener(line)
}

/// Classify whether a comment- and string-stripped line contains a test-skip or ignore directive.
pub fn is_test_skip_directive(sanitized: &str) -> bool {
    diff_syntax::is_test_skip_directive(sanitized)
}

/// Extract all assertion statements/expressions from a complete source file.
pub fn collect_assertions(path: &Path, source: &str) -> Vec<AssertionHit> {
    let Some(parsed) = parse_source_lenient(path, source) else {
        return Vec::new();
    };
    assertions::collect_assertions_in_tree(&parsed.tree, parsed.family.spec(), &parsed.file.source)
}

/// Extract assertions from a partial diff hunk snippet (dedenting Python blocks and
/// wrapping bare statements for languages that disallow top-level statements).
pub fn collect_snippet_assertions(path: &Path, snippet: &str) -> Vec<AssertionHit> {
    let Some(adapter) = crate::lang::adapter_for_source(path, snippet) else {
        return Vec::new();
    };
    let prepared = if adapter.family == LanguageFamily::Python {
        assertions::dedent_snippet(snippet)
    } else {
        snippet.to_string()
    };

    let raw_parsed = parse_source_lenient(path, &prepared);
    let raw_has_error = raw_parsed
        .as_ref()
        .is_none_or(|parsed| parsed.tree.root_node().has_error());
    let raw_hits = raw_parsed
        .as_ref()
        .map(|parsed| {
            assertions::collect_assertions_in_tree(
                &parsed.tree,
                parsed.family.spec(),
                &parsed.file.source,
            )
        })
        .unwrap_or_default();

    if !raw_has_error {
        return raw_hits;
    }

    let Some((wrapped, line_offset)) = adapter.family.wrap_snippet(&prepared) else {
        return raw_hits;
    };
    let Some(wrapped_parsed) = parse_source_lenient(path, &wrapped) else {
        return raw_hits;
    };
    let wrapped_hits: Vec<AssertionHit> = assertions::collect_assertions_in_tree(
        &wrapped_parsed.tree,
        wrapped_parsed.family.spec(),
        &wrapped_parsed.file.source,
    )
    .into_iter()
    .map(|hit| AssertionHit {
        line: hit.line.saturating_sub(line_offset).max(1),
        end_line: hit.end_line.saturating_sub(line_offset).max(1),
        is_vacuous: hit.is_vacuous,
    })
    .collect();
    if wrapped_hits.len() > raw_hits.len() || !wrapped_parsed.tree.root_node().has_error() {
        wrapped_hits
    } else {
        raw_hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_symbol_line_spans_across_languages_and_decorators() {
        let rs = "pub fn process(x: i32) -> i32 {\n    let a = x + 1;\n    a\n}\n\n#[derive(Debug)]\npub struct Config {\n    pub port: u16,\n}\n\npub fn other() -> i32 { 1 }\n";
        assert_eq!(symbol_line_span(Path::new("lib.rs"), rs, 1), Some(4));
        assert_eq!(symbol_line_span(Path::new("lib.rs"), rs, 6), Some(4));
        assert_eq!(symbol_line_span(Path::new("lib.rs"), rs, 7), Some(3));
        assert_eq!(symbol_line_span(Path::new("lib.rs"), rs, 11), Some(1));

        let py = "@decorator\ndef compute(x):\n    y = x + 1\n    return y\n\ndef next_fn():\n    return 0\n";
        assert_eq!(symbol_line_span(Path::new("app.py"), py, 1), Some(4));
        assert_eq!(symbol_line_span(Path::new("app.py"), py, 2), Some(3));

        let ts = "export function run(x: number): number {\n  return x + 1;\n}\n";
        assert_eq!(symbol_line_span(Path::new("app.ts"), ts, 1), Some(3));
    }

    #[test]
    fn finds_inline_rust_test_spans_with_raw_strings_char_braces_and_cfg_not() {
        let src = r####"pub fn prod() -> char {
    '{'
}

#[cfg(test)]
mod tests {
    #[test]
    fn checks() {
        let raw = r#"} not a closing brace {"#;
        let ch = '}';
        assert_eq!(raw.len(), 23);
        assert_eq!(ch, '}');
    }
}

#[cfg(not(test))]
mod prod_only {
    pub fn keep() {}
}

#[tokio::test]
async fn standalone_async() {
    assert!(true);
}
"####;
        assert_eq!(inline_rust_test_spans(src), vec![(5, 14), (21, 24)]);
        assert!(is_rust_test_attribute_line("#[cfg(test)]"));
        assert!(is_rust_test_attribute_line(
            "#[tokio::test(flavor = \"multi_thread\")]"
        ));
        assert!(!is_rust_test_attribute_line("#[cfg(not(test))]"));
        assert!(!is_rust_test_attribute_line("// #[cfg(test)]"));
        assert!(!is_rust_test_attribute_line("#[attr = foo::test]"));
    }

    #[test]
    fn strips_comments_preserving_line_alignment_and_string_literals() {
        let rs =
            "/*\nlet _ = env::var_os(\"IGNORED\");\n*/\n/* note */ let s = \"// keep\"; // drop\n";
        let stripped = strip_comments_for_path(Path::new("src/app.rs"), rs);
        let lines: Vec<&str> = stripped.split('\n').collect();
        assert_eq!(lines[0].trim(), "");
        assert_eq!(lines[1].trim(), "");
        assert_eq!(lines[2].trim(), "");
        assert_eq!(lines[3].trim(), "let s = \"// keep\";");

        let no_strings = strip_comments_and_strings_for_path(
            Path::new("src/app.rs"),
            "let _: &'static str = \"test.skip(\"; let ch = '{'; #[ignore]\n",
        );
        assert!(!no_strings.contains("test.skip("));
        assert!(!no_strings.contains("'{'"));
        assert!(no_strings.contains("#[ignore]"));
    }

    #[test]
    fn classifies_vacuous_and_real_assertions_via_tree_sitter_ast() {
        for (path, snippet) in [
            ("Test.java", "assertTrue(true);"),
            ("Test.java", "assertTrue(true, \"always\");"),
            ("test.rs", "assert!(true)"),
            ("test.rs", "assert!(true, \"msg\");"),
            ("test.rs", "assert!(1 == 1, \"ok\");"),
            ("test.rs", "assert_eq!(1, 1);"),
            ("test.rs", "assert_eq!(true, true, \"msg\");"),
            ("test.ts", "expect(true).toBe(true);"),
            ("test.ts", "expect(true).toBeTruthy();"),
            ("test.ts", "expect(1).toEqual(1)"),
            ("test.py", "assert 1 == 1"),
            ("test.py", "assert True"),
            ("test.py", "assert True, \"always\""),
            ("test.py", "self.assertTrue(True)"),
            ("test.py", "self.assertEqual(1, 1)"),
            ("foo_test.go", "assert.True(t, true)"),
            ("foo_test.go", "assert.Equal(t, 1, 1)"),
            ("Test.java", "class T { void t() { assertTrue(true); } }"),
            ("test.rs", "#[test] fn ok() { assert!(true, \"msg\"); }"),
            ("test.py", "def test_t(): assert 1 == 1"),
            ("test.rs", "fn f<'a>(s: &'a str) { assert!(true); }"),
        ] {
            let hits = collect_snippet_assertions(Path::new(path), snippet);
            assert!(
                hits.iter().any(|h| h.is_vacuous),
                "expected vacuous assertion for {path}: {snippet} -> {hits:?}"
            );
        }

        for (path, snippet) in [
            ("Test.java", "assertTrue(is_valid);"),
            ("test.rs", "assert!(result.is_ok(), \"msg\");"),
            ("test.rs", "assert_eq!(actual, true);"),
            ("test.rs", "assert_eq!(count, 1);"),
            ("test.ts", "expect(result).toBe(true);"),
            ("test.py", "assert 1 + 1 == 2"),
            ("test.py", "assert actual == 1"),
            ("test.py", "self.assertEqual(actual, 1)"),
            ("foo_test.go", "assert.Equal(t, got, 1)"),
        ] {
            let hits = collect_snippet_assertions(Path::new(path), snippet);
            assert!(
                !hits.is_empty() && hits.iter().all(|h| !h.is_vacuous),
                "expected real non-vacuous assertion for {path}: {snippet} -> {hits:?}"
            );
        }

        for (path, snippet) in [
            ("Test.java", "throw new AssertionError(\"x\");"),
            ("test.ts", "throw new AssertionError(\"x\");"),
        ] {
            let hits = collect_snippet_assertions(Path::new(path), snippet);
            assert!(
                hits.is_empty(),
                "object creation must not be classified as assertion for {path}: {snippet} -> {hits:?}"
            );
        }
    }
}
