//! Public Tree-sitter syntax helpers and diff-hunk heuristics for CLI checks and guards.
//!
//! AST parsing, symbol spans, comment/string stripping, and assertion extraction delegate
//! to `crate::index::parse_source_lenient` and `crate::lang` Tree-sitter queries; diff-hunk
//! flag, env-var, and skip heuristics run on comment/string-stripped buffers in
//! `crate::lang::diff_syntax`.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::Path;

use crate::index::parse_source_lenient;
use crate::lang::{
    LanguageFamily, assertions, collect_rust_test_summary_in_tree, diff_syntax, spec_for_path,
    syntax_queries,
};

pub use crate::lang::{AssertionHit, RustTestItemKind, RustTestSpan, RustTestSummary};

/// Reusable Tree-sitter parsed source buffer allowing multiple syntax queries
/// on a single parse with lazy memoization of stripped buffers and AST summaries.
pub struct ParsedSource {
    inner: crate::index::ParsedSourceFile,
    stripped_comments: OnceCell<String>,
    stripped_comments_and_strings: OnceCell<String>,
    assertions: OnceCell<Vec<AssertionHit>>,
    rust_tests: OnceCell<RustTestSummary>,
}

impl ParsedSource {
    pub fn parse(path: &Path, source: &str) -> Option<Self> {
        Some(Self {
            inner: parse_source_lenient(path, source)?,
            stripped_comments: OnceCell::new(),
            stripped_comments_and_strings: OnceCell::new(),
            assertions: OnceCell::new(),
            rust_tests: OnceCell::new(),
        })
    }

    pub fn symbol_line_span(&self, start_line: usize) -> Option<usize> {
        syntax_queries::symbol_line_span_in_tree(
            &self.inner.tree,
            self.inner.family.spec(),
            start_line,
        )
    }

    pub fn rust_test_summary(&self) -> &RustTestSummary {
        self.rust_tests.get_or_init(|| {
            if self.inner.family != LanguageFamily::Rust {
                RustTestSummary::default()
            } else {
                collect_rust_test_summary_in_tree(&self.inner.tree, &self.inner.file.source)
            }
        })
    }

    pub fn inline_rust_test_spans(&self) -> Vec<(usize, usize)> {
        self.rust_test_summary().item_line_spans()
    }

    pub fn strip_comments(&self) -> &str {
        self.stripped_comments.get_or_init(|| {
            syntax_queries::strip_comments_in_tree(&self.inner.tree, &self.inner.file.source)
        })
    }

    pub fn strip_comments_and_strings(&self) -> &str {
        self.stripped_comments_and_strings.get_or_init(|| {
            syntax_queries::strip_comments_and_strings_in_tree(
                &self.inner.tree,
                self.inner.family.spec(),
                &self.inner.file.source,
            )
        })
    }

    pub fn collect_assertions(&self) -> &[AssertionHit] {
        self.assertions.get_or_init(|| {
            assertions::collect_assertions_in_tree(
                &self.inner.tree,
                self.inner.family.spec(),
                &self.inner.file.source,
            )
        })
    }
}

/// Replace all Tree-sitter comment and string-literal nodes with spaces while preserving
/// line endings. Returns `source` unchanged for unsupported extensions.
pub fn strip_comments_and_strings_for_path(path: &Path, source: &str) -> String {
    ParsedSource::parse(path, source).map_or_else(
        || source.to_string(),
        |parsed| parsed.strip_comments_and_strings().to_owned(),
    )
}

pub use crate::lang::diff_syntax::{
    is_env_var_read, is_non_code_extension, matches_surface_branch_keyword,
};

pub fn detect_cli_flag_lines(
    start_line: usize,
    code_only: &str,
    no_comments: &str,
    full_parsed: Option<&ParsedSource>,
    out_lines: &mut BTreeSet<usize>,
) {
    let file_has_yargs =
        full_parsed.is_some_and(|parsed| parsed.strip_comments_and_strings().contains("yargs"));
    diff_syntax::find_cli_flag_lines_in_chunk(
        start_line,
        code_only,
        no_comments,
        file_has_yargs,
        out_lines,
    );
}

pub fn find_test_skip_lines_for_path(
    path: &Path,
    sanitized: &[(usize, String)],
) -> BTreeSet<usize> {
    let allow_js_fit =
        spec_for_path(path).is_some_and(|spec| spec.family == LanguageFamily::JavaScriptTypeScript);
    diff_syntax::find_test_skip_lines_in_sanitized(sanitized, allow_js_fit)
}

/// Extract assertions from a partial diff hunk snippet.
pub fn collect_snippet_assertions(path: &Path, snippet: &str) -> Vec<AssertionHit> {
    let Some(adapter) = crate::lang::adapter_for_source(path, snippet) else {
        return Vec::new();
    };
    let prepared = if adapter.family == LanguageFamily::Python {
        diff_syntax::dedent_snippet(snippet)
    } else {
        snippet.to_string()
    };

    let parse_hits = |text: &str, offset: usize| {
        let parsed = parse_source_lenient(path, text)?;
        let clean = !parsed.tree.root_node().has_error();
        let hits: Vec<AssertionHit> = assertions::collect_assertions_in_tree(
            &parsed.tree,
            parsed.family.spec(),
            &parsed.file.source,
        )
        .into_iter()
        .map(|h| AssertionHit {
            line: h.line.saturating_sub(offset).max(1),
            end_line: h.end_line.saturating_sub(offset).max(1),
            is_vacuous: h.is_vacuous,
        })
        .collect();
        Some((clean, hits))
    };

    let (mut best_clean, mut best_hits) = parse_hits(&prepared, 0).unwrap_or((false, Vec::new()));
    if best_clean {
        return best_hits;
    }

    for (wrapped, offset) in adapter.family.wrap_snippet_candidates(&prepared) {
        let Some((clean, hits)) = parse_hits(&wrapped, offset) else {
            continue;
        };
        if hits.len() > best_hits.len() || (hits.len() == best_hits.len() && clean && !best_clean) {
            best_hits = hits;
            best_clean = clean;
            if best_clean && !best_hits.is_empty() {
                break;
            }
        }
    }
    best_hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_symbol_spans_rust_test_spans_and_comment_stripping() {
        let rs = ParsedSource::parse(
            Path::new("lib.rs"),
            "#[derive(Debug)]\npub struct Cfg {\n    pub port: u16,\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn checks() { let raw = r#\"} {\"#; assert_eq!(raw.len(), 3); }\n}\n#[cfg(not(test))]\nmod prod {}\n#[tokio::test]\nasync fn standalone() { assert!(true); }\n",
        )
        .unwrap();
        assert_eq!(
            (rs.symbol_line_span(1), rs.symbol_line_span(2)),
            (Some(4), Some(3))
        );
        assert_eq!(rs.inline_rust_test_spans(), vec![(5, 9), (12, 13)]);
        assert_eq!(rs.collect_assertions().len(), 2);
        let summary = rs.rust_test_summary();
        assert!(summary.is_test_attr_line(5));
        assert!(summary.is_test_attr_line(12));
        assert!(!summary.is_test_attr_line(10));

        let py =
            ParsedSource::parse(Path::new("app.py"), "@dec\ndef f(x):\n    return x\n").unwrap();
        assert_eq!(
            (py.symbol_line_span(1), py.symbol_line_span(2)),
            (Some(3), Some(2))
        );
        assert!(py.inline_rust_test_spans().is_empty());

        let parsed = ParsedSource::parse(
            Path::new("src/app.rs"),
            "/* drop */\nlet s = \"// keep\"; // drop\n",
        )
        .unwrap();
        let stripped = parsed.strip_comments();
        assert!(stripped.contains("\"// keep\"") && !stripped.contains("drop"));
        let no_strings = strip_comments_and_strings_for_path(
            Path::new("src/app.rs"),
            "let s = \"test.skip(\"; #[ignore]\n",
        );
        assert!(!no_strings.contains("test.skip(") && no_strings.contains("#[ignore]"));
    }

    #[test]
    fn collect_snippet_assertions_wraps_hunks_and_handles_vue_sfcs() {
        for (path, snippet, expected) in [
            ("test.rs", "assert!(true, \"msg\");", Some((1, true))),
            ("test.py", "    assert 1 == 1", Some((1, true))),
            (
                "foo_test.go",
                "func TestF(t *testing.T) {\n\tassert.True(t, true)\n}\n",
                Some((2, true)),
            ),
            (
                "FooTest.java",
                "@Test\npublic void t() {\n    assertTrue(true);\n}\n",
                Some((3, true)),
            ),
            (
                "FooTests.cs",
                "[Fact]\npublic void T() {\n    Assert.True(true);\n}\n",
                Some((3, true)),
            ),
            ("test.rs", "assert_eq!(count, 1);", Some((1, false))),
            ("Test.java", "throw new AssertionError(\"x\");", None),
        ] {
            let hits = collect_snippet_assertions(Path::new(path), snippet);
            assert_eq!(
                hits.first().map(|h| (h.line, h.is_vacuous)),
                expected,
                "{path}"
            );
        }

        let full_vue = "<template><div>Keep</div></template>\n<script setup lang=\"ts\">\nconst label = \"secret\"; // drop\nexpect(1).toBe(1);\n</script>\n<style>.x { color: red; }</style>\n";
        let parsed = ParsedSource::parse(Path::new("Component.vue"), full_vue).unwrap();
        let stripped = parsed.strip_comments();
        assert_eq!(stripped.len(), full_vue.len());
        assert!(
            stripped.contains("const label = \"secret\";")
                && !stripped.contains("Keep")
                && !stripped.contains("drop")
        );
        let stripped_all = parsed.strip_comments_and_strings();
        assert!(!stripped_all.contains("secret") && stripped_all.contains("expect(1).toBe(1);"));
        assert_eq!(parsed.collect_assertions().len(), 1);
        assert_eq!(
            collect_snippet_assertions(
                Path::new("App.vue"),
                "expect(true).toBe(true);\n</script>\n<style>.a {}</style>"
            )
            .len(),
            1
        );
    }
}
