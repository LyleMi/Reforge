use std::path::Path;

use anyhow::Result;

use super::git_diff::{ChangedFile, DiffScope};
use super::hints::{CheckFinding, LocalFinding};
use super::rules::SURFACE_RATCHET_RULE;

mod comments;
pub(super) use comments::{
    is_comment_only_line, looks_like_rust_char_literal, strip_comments_with_state,
};

const FALLBACK_KEYWORDS: &[&str] = &["legacy", "compat", "fallback"];

const NON_CODE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "json", "toml", "yaml", "yml", "lock", "csv", "svg", "html",
    "css", "xml", "ini", "cfg",
];

const NON_PROD_DIR_SEGMENTS: &[&str] = &["fixtures", "testdata"];

const DIRECT_CLI_FLAG_MARKERS: &[&str] = &[
    "Arg::new(",
    "@click.option(",
    "typer.Option(",
    "flag.String(",
    "flag.StringVar(",
    "flag.Bool(",
    "flag.BoolVar(",
    "flag.Int(",
    "flag.IntVar(",
    "flag.Int64(",
    "flag.Int64Var(",
    "flag.Uint(",
    "flag.UintVar(",
    "flag.Uint64(",
    "flag.Uint64Var(",
    "flag.Float64(",
    "flag.Float64Var(",
    "flag.Duration(",
    "flag.DurationVar(",
    "flag.Var(",
    ".Flags().String",
    ".Flags().Bool",
    ".Flags().Int",
    ".Flags().Uint",
    ".Flags().Float",
    ".Flags().Duration",
    ".Flags().Count",
    ".PersistentFlags().String",
    ".PersistentFlags().Bool",
    ".PersistentFlags().Int",
    ".PersistentFlags().Uint",
    ".PersistentFlags().Float",
    ".PersistentFlags().Duration",
    ".PersistentFlags().Count",
    "StringP(",
    "StringVarP(",
    "BoolP(",
    "BoolVarP(",
    "IntP(",
    "IntVarP(",
];

const OPTION_CALL_FLAG_MARKERS: &[&str] = &["\"--", "'--", "long", "describe:", "demandOption"];

const ENV_VAR_PATTERNS: &[&str] = &[
    "os.getenv(",
    "os.environ",
    "process.env.",
    "process.env[",
    "std::env::var(",
    "env::var(",
    "std::env::var_os(",
    "env::var_os(",
    "os.Getenv(",
    "os.LookupEnv(",
    "System.getenv(",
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
    reforge_engine::api::is_test_path(Path::new(rel_path))
}

fn is_non_code_or_test_path(rel_path: &str) -> bool {
    let path = Path::new(rel_path);
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && NON_CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    {
        return true;
    }
    if rel_path
        .replace('\\', "/")
        .split('/')
        .any(|seg| NON_PROD_DIR_SEGMENTS.contains(&seg.to_ascii_lowercase().as_str()))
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
    if !file.has_hunk_data {
        return;
    }
    let is_rust = file.path.ends_with(".rs");
    let mut in_block_comment = false;
    let mut prev_line: Option<usize> = None;
    for (line_no, raw_line) in &file.added_lines {
        if let Some(prev) = prev_line
            && *line_no > prev + 1
        {
            in_block_comment = false;
        }
        prev_line = Some(*line_no);
        let code = strip_comments_with_state(raw_line, is_rust, &mut in_block_comment);
        let trimmed = code.trim();
        if !trimmed.is_empty() && !is_comment_only_line(trimmed) {
            check_ratchet_line(&file.path, *line_no, trimmed, flags, out);
        }
    }
}

fn check_ratchet_line(
    path: &str,
    line_no: usize,
    trimmed: &str,
    flags: RatchetFlags,
    out: &mut Vec<CheckFinding>,
) {
    if flags.cli && looks_like_new_cli_flag(trimmed) {
        out.push(ratchet_finding(
            "new_cli_flag",
            path,
            line_no,
            format!("Diff introduces a new CLI flag in {path}:{line_no}"),
            "Reuse existing CLI surface or explicitly approve surface growth before adding another flag.",
        ));
    }
    if flags.env && looks_like_new_env_var(trimmed) {
        out.push(ratchet_finding(
            "new_env_var",
            path,
            line_no,
            format!("Diff introduces a new environment variable read in {path}:{line_no}"),
            "Centralize configuration in the repository config layer instead of adding ad-hoc environment switches.",
        ));
    }
    if flags.branches && looks_like_new_fallback_branch(trimmed) {
        out.push(ratchet_finding(
            "new_compat_branch",
            path,
            line_no,
            format!("Diff introduces a new compatibility/fallback branch in {path}:{line_no}"),
            "Replace or delete obsolete paths instead of stacking another fallback branch.",
        ));
    }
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
    if DIRECT_CLI_FLAG_MARKERS.iter().any(|m| trimmed.contains(m)) {
        return true;
    }
    let is_yargs = trimmed.contains("yargs")
        && (trimmed.contains(".option(") || trimmed.contains(".options("));
    let is_option = trimmed.contains(".option(")
        && OPTION_CALL_FLAG_MARKERS.iter().any(|m| trimmed.contains(m));
    let is_argparse = trimmed.contains("add_argument(")
        && ["\"--", "'--", "long"].iter().any(|m| trimmed.contains(m));
    is_yargs || is_option || is_argparse
}

fn looks_like_new_env_var(trimmed: &str) -> bool {
    ENV_VAR_PATTERNS.iter().any(|pat| trimmed.contains(pat))
}

fn looks_like_new_fallback_branch(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    let head = strip_branch_modifiers(&lower);
    let is_opener = is_branch_or_fn_opener(head);
    is_opener && FALLBACK_KEYWORDS.iter().any(|word| lower.contains(word))
}

fn is_branch_or_fn_opener(head: &str) -> bool {
    if let Some(rest) = head.strip_prefix("else")
        && let Some(after) = rest.strip_prefix(|ch: char| ch.is_ascii_whitespace())
    {
        return is_branch_or_fn_opener(after.trim_start());
    }
    let word = leading_ident(head);
    let after = &head[word.len()..];
    match word {
        "if" => after.starts_with('(') || after.starts_with(|ch: char| ch.is_ascii_whitespace()),
        "elif" | "def" | "fn" | "function" | "func" => {
            after.starts_with(|ch: char| ch.is_ascii_whitespace())
        }
        _ => false,
    }
}

fn strip_branch_modifiers(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix('}') {
            s = rest;
            continue;
        }
        if let Some(rest) = s.strip_prefix("pub(")
            && let Some((_, after)) = rest.split_once(')')
        {
            s = after;
            continue;
        }
        let word = leading_ident(s);
        let after = &s[word.len()..];
        let is_modifier = matches!(
            word,
            "pub"
                | "export"
                | "default"
                | "async"
                | "unsafe"
                | "const"
                | "static"
                | "private"
                | "public"
                | "protected"
        ) && after.starts_with(|ch: char| ch.is_ascii_whitespace());
        if !is_modifier {
            return s;
        }
        s = after;
    }
}

fn leading_ident(s: &str) -> &str {
    let end = s
        .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .unwrap_or(s.len());
    &s[..end]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_test_path_matches_multi_language_conventions_without_false_positives() {
        for test_file in [
            "tests/test_app.py",
            "src/__tests__/app.ts",
            "src/tests.rs",
            "src/auth_tests.rs",
            "src/auth_test.go",
            "src/FooTest.java",
            "src/FooTests.cs",
            "src/FooSpec.scala",
            "src/app.spec.ts",
            "src/app.test.tsx",
        ] {
            assert!(is_test_path(test_file), "expected test path: {test_file}");
        }
        for prod_file in [
            "src/contests.rs",
            "src/latest.rs",
            "src/specs.rs",
            "src/app.py",
            "src/service.ts",
        ] {
            assert!(
                !is_test_path(prod_file),
                "prod path must not match is_test_path: {prod_file}"
            );
        }
    }

    #[test]
    fn hardened_surface_ratchets_match_multi_lang_flags_envs_branches_and_skip_block_comments() {
        for cli_line in [
            r#"Arg::new("debug-mode")"#,
            r#"flag.String("mode", "fast", "run mode")"#,
            r#"cmd.Flags().Bool("verbose", false, "verbose")"#,
            r#"cmd.PersistentFlags().StringVarP(&cfg, "config", "c", "", "")"#,
            r#"@click.option("--dry-run", is_flag=True)"#,
            r#"dry_run: bool = typer.Option(False, "--dry-run")"#,
            r#"yargs.option("verbose", { type: "boolean" })"#,
        ] {
            assert!(looks_like_new_cli_flag(cli_line), "missed CLI: {cli_line}");
        }
        assert!(!looks_like_new_cli_flag("p.add_argument('input')"));

        for env_line in [
            r#"let v = env::var_os("DEBUG");"#,
            r#"let v = os.Getenv("DEBUG")"#,
            r#"String v = System.getenv("DEBUG");"#,
            r#"const v = process.env["DEBUG"];"#,
        ] {
            assert!(looks_like_new_env_var(env_line), "missed env: {env_line}");
        }

        for branch_line in [
            "pub fn legacy_decode() {}",
            "pub(crate) async fn handle_fallback() {}",
            "async fn compat_mode() {}",
            "async def load_fallback():",
            "export function runLegacy() {}",
            "} else if use_compat {",
        ] {
            assert!(
                looks_like_new_fallback_branch(branch_line),
                "missed branch: {branch_line}"
            );
        }

        let file = ChangedFile {
            path: "src/app.rs".into(),
            is_new: false,
            is_deleted: false,
            net_lines: 4,
            ranges: Vec::new(),
            added_lines: vec![
                (1, "/*".into()),
                (2, r#"let _ = env::var_os("IGNORED_IN_COMMENT");"#.into()),
                (3, "*/".into()),
                (4, r#"/* note */ let _ = env::var_os("REAL_ENV");"#.into()),
            ],
            removed_lines: Vec::new(),
            has_hunk_data: true,
        };
        let mut findings = Vec::new();
        check_file_surface_ratchets(
            &file,
            RatchetFlags {
                cli: true,
                env: true,
                branches: true,
            },
            &mut findings,
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].changed_locations[0].line, Some(4));
    }
}
