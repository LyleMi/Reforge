use std::path::Path;

use anyhow::Result;

use super::SURFACE_RATCHET_RULE;
use super::git_diff::{ChangedFile, DiffScope};
use super::hints::{CheckFinding, LocalFinding};

const BRANCH_OPENERS: &[&str] = &["if ", "elif ", "else if ", "def ", "fn ", "function "];
const FALLBACK_KEYWORDS: &[&str] = &["legacy", "compat", "fallback"];

const NON_CODE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "json", "toml", "yaml", "yml", "lock", "csv", "svg", "html",
    "css", "xml", "ini", "cfg",
];

const TEST_DIR_SEGMENTS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "spec",
    "specs",
    "fixtures",
    "testdata",
];

#[derive(Clone, Copy)]
struct RatchetFlags {
    cli: bool,
    env: bool,
    branches: bool,
}

impl RatchetFlags {
    fn from_config(config: &toml::Value) -> Option<Self> {
        let table = config
            .get("architecture")
            .and_then(|arch| arch.get("ratchets"))
            .and_then(toml::Value::as_table)?;
        let flags = Self {
            cli: flag_enabled(table, "forbid-new-cli-flags"),
            env: flag_enabled(table, "forbid-new-env-vars"),
            branches: flag_enabled(table, "forbid-new-compat-branches"),
        };
        (flags.cli || flags.env || flags.branches).then_some(flags)
    }
}

pub(super) fn evaluate_surface_ratchets(
    config: &toml::Value,
    scope: &DiffScope,
    selected_rules: &[String],
    cli_ignore_paths: &[String],
) -> Result<Vec<CheckFinding>> {
    if !should_run_surface_ratchets(selected_rules) {
        return Ok(Vec::new());
    }
    let Some(flags) = RatchetFlags::from_config(config) else {
        return Ok(Vec::new());
    };
    let mut findings = Vec::new();
    for file in unignored_changed_files(config, scope, cli_ignore_paths)? {
        if !is_non_code_or_test_path(&file.path) {
            check_file_surface_ratchets(file, flags, &mut findings);
        }
    }
    Ok(findings)
}

pub(super) fn unignored_changed_files<'a>(
    config: &toml::Value,
    scope: &'a DiffScope,
    cli_ignore_paths: &[String],
) -> Result<Vec<&'a ChangedFile>> {
    let ignore_patterns = effective_ignore_patterns(config, cli_ignore_paths);
    let changed_paths = scope.changed_paths();
    let ignored = reforge_engine::api::ignored_relative_paths(&ignore_patterns, &changed_paths)?;
    Ok(scope
        .files
        .values()
        .filter(|file| !ignored.contains(&file.path))
        .collect())
}

fn should_run_surface_ratchets(selected_rules: &[String]) -> bool {
    selected_rules.is_empty()
        || selected_rules.iter().any(|rule| {
            rule == SURFACE_RATCHET_RULE || rule == "reforge.codebase.architecture_contract"
        })
}

pub(super) fn effective_ignore_patterns(
    config: &toml::Value,
    cli_ignore_paths: &[String],
) -> Vec<String> {
    if !cli_ignore_paths.is_empty() {
        return cli_ignore_paths.to_vec();
    }
    config
        .get("scope")
        .and_then(|scope| scope.get("ignore-paths"))
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn is_test_path(rel_path: &str) -> bool {
    let path = Path::new(rel_path);
    let lower = rel_path.to_ascii_lowercase();
    if lower
        .split('/')
        .any(|segment| TEST_DIR_SEGMENTS.contains(&segment))
    {
        return true;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    file_name.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || stem.ends_with("_spec")
}

fn is_non_code_or_test_path(rel_path: &str) -> bool {
    let path = Path::new(rel_path);
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && NON_CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    {
        return true;
    }
    is_test_path(rel_path)
}

fn check_file_surface_ratchets(
    file: &ChangedFile,
    flags: RatchetFlags,
    out: &mut Vec<CheckFinding>,
) {
    for (line_no, raw_line) in &file.added_lines {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_comment_only_line(trimmed) {
            continue;
        }
        if flags.cli && looks_like_new_cli_flag(trimmed) {
            out.push(ratchet_finding(
                "new_cli_flag",
                &file.path,
                *line_no,
                format!("Diff introduces a new CLI flag in {}:{}", file.path, line_no),
                "Reuse existing CLI surface or explicitly approve surface growth before adding another flag.",
            ));
        }
        if flags.env && looks_like_new_env_var(trimmed) {
            out.push(ratchet_finding(
                "new_env_var",
                &file.path,
                *line_no,
                format!(
                    "Diff introduces a new environment variable read in {}:{}",
                    file.path, line_no
                ),
                "Centralize configuration in the repository config layer instead of adding ad-hoc environment switches.",
            ));
        }
        if flags.branches && looks_like_new_fallback_branch(trimmed) {
            out.push(ratchet_finding(
                "new_compat_branch",
                &file.path,
                *line_no,
                format!(
                    "Diff introduces a new compatibility/fallback branch in {}:{}",
                    file.path, line_no
                ),
                "Replace or delete obsolete paths instead of stacking another fallback branch.",
            ));
        }
    }
}

pub(super) fn is_comment_only_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || (trimmed.starts_with('#') && !trimmed.starts_with("#[") && !trimmed.starts_with("#!["))
}

fn flag_enabled(table: &toml::map::Map<String, toml::Value>, key: &str) -> bool {
    table
        .get(key)
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

fn looks_like_new_cli_flag(trimmed: &str) -> bool {
    if trimmed.contains("#[arg(") {
        return !trimmed.contains("skip");
    }
    let declares = trimmed.contains("add_argument(") || trimmed.contains(".option(");
    declares && (trimmed.contains("\"--") || trimmed.contains("'--") || trimmed.contains("long"))
}

fn looks_like_new_env_var(trimmed: &str) -> bool {
    trimmed.contains("os.getenv(")
        || trimmed.contains("os.environ")
        || trimmed.contains("process.env.")
        || trimmed.contains("std::env::var(")
        || trimmed.contains("env::var(")
}

fn looks_like_new_fallback_branch(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    BRANCH_OPENERS
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        && FALLBACK_KEYWORDS.iter().any(|word| lower.contains(word))
}

fn ratchet_finding(
    kind: &str,
    path: &str,
    line: usize,
    message: String,
    action: &str,
) -> CheckFinding {
    CheckFinding::local(LocalFinding {
        prefix: "ratchet",
        rule: SURFACE_RATCHET_RULE,
        family: "boundary_integrity",
        title_prefix: "Surface ratchet",
        kind,
        path,
        line,
        message,
        action,
    })
}
