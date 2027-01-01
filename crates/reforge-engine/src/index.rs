//! Canonical workspace source indexing types and unified test-path classification.

use std::cell::RefCell;
use std::collections::BTreeMap;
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

#[derive(Clone, Copy)]
enum OverlaySlot<'a> {
    Existing(&'a ParsedSourceFile),
    Lenient(usize),
}

/// Unified lookup over already-parsed + partial-parsed files plus leniently
/// re-parsed fallbacks for missing sources matching a caller predicate.
pub(crate) struct ParsedSourceOverlay<'a> {
    extra: Vec<ParsedSourceFile>,
    by_key: BTreeMap<String, OverlaySlot<'a>>,
}

impl<'a> ParsedSourceOverlay<'a> {
    pub(crate) fn build(
        parsed: &'a [ParsedSourceFile],
        partial_parsed: &'a [ParsedSourceFile],
        sources: &[SourceFile],
        key_of: impl Fn(&SourceFile) -> String,
        should_parse_missing: impl Fn(&SourceFile, &str) -> bool,
    ) -> Self {
        let mut by_key = BTreeMap::new();
        for entry in parsed.iter().chain(partial_parsed.iter()) {
            by_key
                .entry(key_of(&entry.file))
                .or_insert(OverlaySlot::Existing(entry));
        }
        let mut extra = Vec::new();
        for source in sources {
            let key = key_of(source);
            if by_key.contains_key(&key) || !should_parse_missing(source, &key) {
                continue;
            }
            if let Some(lenient) = parse_source_file_lenient(source.clone()) {
                let idx = extra.len();
                extra.push(lenient);
                by_key.insert(key, OverlaySlot::Lenient(idx));
            }
        }
        Self { extra, by_key }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&ParsedSourceFile> {
        self.by_key.get(key).map(|slot| self.resolve(*slot))
    }

    pub(crate) fn as_borrowed_map(&self) -> BTreeMap<&str, &ParsedSourceFile> {
        self.by_key
            .iter()
            .map(|(key, slot)| (key.as_str(), self.resolve(*slot)))
            .collect()
    }

    fn resolve(&self, slot: OverlaySlot<'a>) -> &ParsedSourceFile {
        match slot {
            OverlaySlot::Existing(parsed) => parsed,
            OverlaySlot::Lenient(idx) => &self.extra[idx],
        }
    }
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

pub(crate) struct ParseOutcome {
    pub(crate) parsed: Option<ParsedSourceFile>,
    pub(crate) has_syntax_error: bool,
}

pub(crate) fn parse_source_file_preserving_partial(file: SourceFile) -> Result<ParseOutcome> {
    let Some(parsed) = parse_source_file_with_options(file, true, true)? else {
        return Ok(ParseOutcome {
            parsed: None,
            has_syntax_error: false,
        });
    };
    let has_syntax_error = parsed.tree.root_node().has_error();
    Ok(ParseOutcome {
        parsed: Some(parsed),
        has_syntax_error,
    })
}

#[cfg(test)]
pub(crate) fn parse_source_file(file: SourceFile) -> Result<Option<ParsedSourceFile>> {
    parse_source_file_with_options(file, false, true)
}

/// Leniently parse an already-loaded `SourceFile` without rejecting syntax
/// errors, preserving its normalized `display_path`.
pub(crate) fn parse_source_file_lenient(file: SourceFile) -> Option<ParsedSourceFile> {
    parse_source_file_with_options(file, true, false)
        .ok()
        .flatten()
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
    always_extract_vue: bool,
) -> Result<Option<ParsedSourceFile>> {
    let Some(adapter) = adapter_for_source(&file.path, &file.source) else {
        return Ok(None);
    };
    let mut file = file;
    let should_extract_vue = always_extract_vue || crate::lang::has_vue_sfc_tag(&file.source);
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
    let lossy = path.to_string_lossy();
    let normalized = crate::pathing::normalize_path_text(&lossy);
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let (dir_part, file_name) = match trimmed.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", trimmed),
    };
    has_test_dir_segment(dir_part) || has_test_file_name(file_name) || has_test_stem(file_name)
}

/// Classify whether a repository-relative directory path is a test directory.
pub(crate) fn is_test_dir_path(path: &Path) -> bool {
    let lossy = path.to_string_lossy();
    let normalized = crate::pathing::normalize_path_text(&lossy);
    has_test_dir_segment(&normalized)
}

fn is_test_dir_name(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "test" | "tests" | "__tests__" | "spec" | "specs"
    ) || lower.ends_with("_tests")
        || lower.ends_with("-tests")
}

fn has_test_dir_segment(dir_part: &str) -> bool {
    dir_part
        .split('/')
        .filter(|s| !s.is_empty())
        .any(is_test_dir_name)
}

fn has_test_file_name(file_name: &str) -> bool {
    let lower_name = file_name.to_ascii_lowercase();
    lower_name == "tests.rs"
        || lower_name.starts_with("test_")
        || lower_name.contains(".test.")
        || lower_name.contains(".spec.")
}

fn has_test_stem(file_name: &str) -> bool {
    let Some(stem) = Path::new(file_name).file_stem().and_then(|s| s.to_str()) else {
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
