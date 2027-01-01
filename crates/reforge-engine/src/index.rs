//! Canonical workspace source indexing types and unified test-path classification.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use tree_sitter::{Language, Parser, Tree};

use crate::lang::{LanguageFamily, adapter_for_source};

thread_local! {
    static THREAD_PARSER: RefCell<(Parser, Option<Language>)> =
        RefCell::new((Parser::new(), None));
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub display_path: String,
    pub source: Arc<str>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedSourceFile {
    pub file: SourceFile,
    pub family: LanguageFamily,
    pub tree: Tree,
}

#[cfg(test)]
impl SourceFile {
    pub(crate) fn new(path: &str, source: &str) -> Self {
        Self {
            path: PathBuf::from(path),
            display_path: path.to_string(),
            source: source.into(),
        }
    }
}

#[cfg(test)]
pub(crate) fn parse_source_files(files: &[SourceFile]) -> Result<Vec<ParsedSourceFile>> {
    files
        .iter()
        .filter_map(|file| parse_source_file(file.clone()).transpose())
        .collect()
}

pub(crate) fn parse_source_file(file: SourceFile) -> Result<Option<ParsedSourceFile>> {
    parse_source_file_with_options(file, false)
}

/// Leniently parse an already-loaded `SourceFile` without rejecting syntax
/// errors, preserving its normalized `display_path`.
pub(crate) fn parse_source_file_lenient(file: SourceFile) -> Option<ParsedSourceFile> {
    parse_source_file_with_options(file, true).ok().flatten()
}

/// Leniently parse a source buffer without rejecting syntax errors so partial
/// snippets and edited diff hunks can still resolve spans and comments.
pub(crate) fn parse_source_lenient(path: &Path, source: &str) -> Option<ParsedSourceFile> {
    let file = SourceFile {
        path: path.to_path_buf(),
        display_path: crate::pathing::display_path(path),
        source: Arc::from(source),
    };
    parse_source_file_lenient(file)
}

fn parse_source_file_with_options(
    file: SourceFile,
    allow_errors: bool,
) -> Result<Option<ParsedSourceFile>> {
    let Some(adapter) = adapter_for_source(&file.path, &file.source) else {
        return Ok(None);
    };
    let mut file = file;
    let should_extract_vue = !allow_errors || crate::lang::has_vue_sfc_tag(&file.source);
    if should_extract_vue
        && let Some(source) = crate::lang::vue_script_source(&file.path, &file.source)
    {
        file.source = Arc::from(source);
    }

    let language = adapter.language();
    let tree = THREAD_PARSER.with(|cell| -> Result<Option<Tree>> {
        let mut state = cell.borrow_mut();
        let (parser, cached_language) = &mut *state;
        if cached_language.as_ref() != Some(&language) {
            parser
                .set_language(&language)
                .with_context(|| format!("failed to load parser for {}", file.display_path))?;
            *cached_language = Some(language);
        } else {
            parser.reset();
        }
        Ok(parser.parse(file.source.as_ref(), None))
    })?;

    let Some(tree) = tree else {
        return Ok(None);
    };

    if !allow_errors && tree.root_node().has_error() {
        return Ok(None);
    }

    Ok(Some(ParsedSourceFile {
        file,
        family: adapter.family,
        tree,
    }))
}

/// Classify whether a repository-relative path represents a test file or test directory.
///
/// Pure path-based classification with zero filesystem probing.
pub fn is_test_path(path: &Path) -> bool {
    has_test_dir_segment(path) || has_test_file_name(path) || has_test_stem(path)
}

/// Classify whether a repository-relative directory path is a test directory.
pub(crate) fn is_test_dir_path(path: &Path) -> bool {
    let normalized = crate::pathing::normalize_path_text(&path.to_string_lossy());
    normalized
        .split('/')
        .filter(|s| !s.is_empty())
        .any(is_test_dir_name)
}

fn is_test_dir_name(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "test" | "tests" | "__tests__" | "spec" | "specs"
    ) || lower.ends_with("_tests")
        || lower.ends_with("-tests")
}

fn has_test_dir_segment(path: &Path) -> bool {
    let normalized = crate::pathing::normalize_path_text(&path.to_string_lossy());
    let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    // Inspect directory segments only; bare filenames are checked by `has_test_file_name`/`has_test_stem`.
    let dir_segments = if segments.len() > 1 {
        &segments[..segments.len() - 1]
    } else {
        &[]
    };
    dir_segments.iter().copied().any(is_test_dir_name)
}

fn normalized_file_name(path: &Path) -> Option<String> {
    let normalized = crate::pathing::normalize_path_text(&path.to_string_lossy());
    let name = normalized
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|segment| !segment.is_empty())?;
    Some(name.to_owned())
}

fn has_test_file_name(path: &Path) -> bool {
    let Some(file_name) = normalized_file_name(path) else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();
    lower_name == "tests.rs"
        || lower_name.starts_with("test_")
        || lower_name.contains(".test.")
        || lower_name.contains(".spec.")
}

fn has_test_stem(path: &Path) -> bool {
    let Some(file_name) = normalized_file_name(path) else {
        return false;
    };
    let Some(stem) = Path::new(&file_name).file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower_stem = stem.to_ascii_lowercase();
    let snake_or_dot_suffix = lower_stem.ends_with("_test")
        || lower_stem.ends_with("_tests")
        || lower_stem.ends_with("_spec")
        || lower_stem.ends_with(".test")
        || lower_stem.ends_with(".spec");
    // Case-sensitive PascalCase test suffixes (Java/C#/Kotlin/Scala/etc.)
    // so lowercase words like `contests.rs`, `latest.rs`, `specs.rs` are never matched.
    let pascal_suffix = stem.ends_with("Test") || stem.ends_with("Tests") || stem.ends_with("Spec");
    snake_or_dot_suffix || pascal_suffix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_cross_language_test_paths_without_filesystem_probing() {
        for path in [
            "tests/integration.rs",
            "src/__tests__/button.tsx",
            "src/test/helper.py",
            "spec/models/user.rb",
            "specs/api.ts",
            "src/foo_tests/bar.rs",
            "src/foo-tests/bar.ts",
            "src/test_auth.py",
            "src/auth_test.go",
            "src/auth_test.py",
            "src/auth_test.rs",
            "src/auth_tests.rs",
            "src/auth_spec.rb",
            "src/auth.test.ts",
            "src/auth.spec.tsx",
            "src/detectors/drift/tests.rs",
            "src/FooTest.java",
            "src/FooTests.cs",
            "src/FooSpec.scala",
            "src/UserServiceTest.kt",
            r"tests\windows_case.rs",
        ] {
            assert!(is_test_path(Path::new(path)), "expected test path: {path}");
        }
    }

    #[test]
    fn rejects_non_test_paths_and_unity_only_directories() {
        for path in [
            "src/contests.rs",
            "src/latest.rs",
            "src/manifest.rs",
            "src/protest.py",
            "src/detectors/manifest/specs.rs",
            "src/app.ts",
            "src/UserService.java",
            "src/Player.cs",
            "Assets/EditMode/Player.cs",
            "Assets/PlayMode/Player.cs",
            "src/test",
            "src/spec",
        ] {
            assert!(
                !is_test_path(Path::new(path)),
                "expected non-test path: {path}"
            );
        }
        assert!(is_test_dir_path(Path::new("tests")));
        assert!(is_test_dir_path(Path::new("src/__tests__")));
        assert!(!is_test_dir_path(Path::new("src/core")));
    }

    #[test]
    fn parse_source_lenient_accepts_partial_syntax_while_strict_rejects_it() {
        let broken = "fn broken(x: usize) {\n    if x > 0 {\n        return;\n";
        assert!(
            parse_source_file(SourceFile::new("broken.rs", broken))
                .unwrap()
                .is_none()
        );
        let parsed = parse_source_lenient(Path::new("broken.rs"), broken).unwrap();
        assert_eq!(parsed.family, LanguageFamily::Rust);
        assert!(parsed.tree.root_node().has_error());
    }
}
