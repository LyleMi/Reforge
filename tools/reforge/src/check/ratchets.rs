use std::path::Path;

use anyhow::Result;
use reforge_engine::api::{
    Config, SurfaceRatchets, is_test_path,
    syntax::{
        is_branch_or_fn_opener, strip_comments_and_strings_for_path, strip_comments_for_path,
    },
};

use super::diff_lines::sanitize_added_lines;
use super::git_diff::{ChangedFile, DiffScope};
use super::hints::{CheckFinding, LocalFinding};
use super::rules::{ARCHITECTURE_CONTRACT_RULE, SURFACE_RATCHET_RULE};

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
    ".StringP(",
    ".StringVarP(",
    ".BoolP(",
    ".BoolVarP(",
    ".IntP(",
    ".IntVarP(",
];

const OPTION_CALL_FLAG_MARKERS: &[&str] = &["\"--", "'--", "describe:", "demandOption"];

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
    "Environment.GetEnvironmentVariable(",
];

pub(super) fn evaluate_surface_ratchets(
    config: &Config,
    scope: &DiffScope,
    selected_rules: &[String],
) -> Result<Vec<CheckFinding>> {
    if !should_run_surface_ratchets(selected_rules) {
        return Ok(Vec::new());
    }
    let flags = config.surface_ratchets();
    if !flags.any_enabled() {
        return Ok(Vec::new());
    }
    let mut findings = Vec::new();
    for file in unignored_changed_files(config, scope)? {
        if !is_non_code_or_test_path(&file.path) {
            let source = (!file.is_deleted)
                .then(|| scope.read_target_file(&file.path))
                .flatten();
            check_file_surface_ratchets(source.as_deref(), file, flags, &mut findings);
        }
    }
    Ok(findings)
}

pub(super) fn unignored_changed_files<'a>(
    config: &Config,
    scope: &'a DiffScope,
) -> Result<Vec<&'a ChangedFile>> {
    let changed_paths = scope.changed_paths();
    let ignored = config.scope_excluded_relative_paths(&changed_paths)?;
    Ok(scope
        .files
        .values()
        .filter(|file| !ignored.contains(&file.path))
        .collect())
}

fn should_run_surface_ratchets(selected_rules: &[String]) -> bool {
    selected_rules.is_empty()
        || selected_rules
            .iter()
            .any(|rule| rule == SURFACE_RATCHET_RULE || rule == ARCHITECTURE_CONTRACT_RULE)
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
    is_test_path(path)
}

fn check_file_surface_ratchets(
    source: Option<&str>,
    file: &ChangedFile,
    flags: SurfaceRatchets,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data {
        return;
    }
    if flags.forbid_new_cli_flags {
        for (line_no, code) in sanitize_added_lines(
            source,
            &file.path,
            &file.added_lines,
            strip_comments_for_path,
        ) {
            let trimmed = code.trim();
            if !trimmed.is_empty() && looks_like_new_cli_flag(trimmed) {
                out.push(ratchet_finding(
                    "new_cli_flag",
                    &file.path,
                    line_no,
                    format!("Diff introduces a new CLI flag in {}:{line_no}", file.path),
                    "Reuse existing CLI surface or explicitly approve surface growth before adding another flag.",
                ));
            }
        }
    }
    let needs_code_only = flags.forbid_new_env_vars || flags.forbid_new_compat_branches;
    if needs_code_only {
        for (line_no, code) in sanitize_added_lines(
            source,
            &file.path,
            &file.added_lines,
            strip_comments_and_strings_for_path,
        ) {
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                check_code_only_ratchet_line(&file.path, line_no, trimmed, flags, out);
            }
        }
    }
}

fn check_code_only_ratchet_line(
    path: &str,
    line_no: usize,
    trimmed: &str,
    flags: SurfaceRatchets,
    out: &mut Vec<CheckFinding>,
) {
    if flags.forbid_new_env_vars && looks_like_new_env_var(trimmed) {
        out.push(ratchet_finding(
            "new_env_var",
            path,
            line_no,
            format!("Diff introduces a new environment variable read in {path}:{line_no}"),
            "Centralize configuration in the repository config layer instead of adding ad-hoc environment switches.",
        ));
    }
    let branch_triggered =
        flags.forbid_new_compat_branches && looks_like_new_fallback_branch(trimmed);
    if branch_triggered {
        out.push(ratchet_finding(
            "new_compat_branch",
            path,
            line_no,
            format!("Diff introduces a new compatibility/fallback branch in {path}:{line_no}"),
            "Replace or delete obsolete paths instead of stacking another fallback branch.",
        ));
    }
}

fn looks_like_new_cli_flag(trimmed: &str) -> bool {
    if let Some(attr_start) = trimmed.find("#[arg(") {
        let attr = &trimmed[attr_start + "#[arg(".len()..];
        let attr_body = attr.split(')').next().unwrap_or(attr);
        return !contains_identifier_word(attr_body, &["skip"])
            && contains_identifier_word(attr_body, &["long", "short"]);
    }
    if DIRECT_CLI_FLAG_MARKERS.iter().any(|m| trimmed.contains(m)) {
        return true;
    }
    let is_yargs = trimmed.contains("yargs")
        && (trimmed.contains(".option(") || trimmed.contains(".options("));
    let is_option = trimmed.contains(".option(")
        && (OPTION_CALL_FLAG_MARKERS.iter().any(|m| trimmed.contains(m))
            || contains_identifier_word(trimmed, &["long"]));
    let is_argparse = trimmed.contains("add_argument(")
        && (["\"--", "'--"].iter().any(|m| trimmed.contains(m))
            || contains_identifier_word(trimmed, &["long"]));
    is_yargs || is_option || is_argparse
}

fn looks_like_new_env_var(trimmed: &str) -> bool {
    ENV_VAR_PATTERNS.iter().any(|pat| trimmed.contains(pat))
}

fn looks_like_new_fallback_branch(trimmed: &str) -> bool {
    if !is_branch_or_fn_opener(trimmed) {
        return false;
    }
    contains_identifier_word(trimmed, FALLBACK_KEYWORDS)
}

fn contains_identifier_word(text: &str, targets: &[&str]) -> bool {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_alphanumeric() {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
            let prev = bytes[end - 1];
            let curr = bytes[end];
            let camel_boundary = prev.is_ascii_lowercase() && curr.is_ascii_uppercase();
            let acronym_boundary = prev.is_ascii_uppercase()
                && curr.is_ascii_uppercase()
                && bytes
                    .get(end + 1)
                    .is_some_and(|next| next.is_ascii_lowercase());
            if camel_boundary || acronym_boundary {
                break;
            }
            end += 1;
        }
        let word = text[start..end].to_ascii_lowercase();
        let trimmed_digits = word.trim_end_matches(|ch: char| ch.is_ascii_digit());
        if targets
            .iter()
            .any(|target| word == *target || trimmed_digits == *target)
        {
            return true;
        }
        start = end;
    }
    false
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
        family: "reforge.check.boundary_integrity",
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
            assert!(
                is_test_path(Path::new(test_file)),
                "expected test path: {test_file}"
            );
        }
        for prod_file in [
            "src/contests.rs",
            "src/latest.rs",
            "src/specs.rs",
            "src/app.py",
            "src/service.ts",
        ] {
            assert!(
                !is_test_path(Path::new(prod_file)),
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
            renamed_from: None,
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
            None,
            &file,
            SurfaceRatchets {
                forbid_new_cli_flags: true,
                forbid_new_env_vars: true,
                forbid_new_compat_branches: true,
            },
            &mut findings,
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].family, "reforge.check.boundary_integrity");
        assert_eq!(findings[0].changed_locations[0].line, Some(4));
    }

    #[test]
    fn ratchets_avoid_positional_arg_string_literal_and_compatible_false_positives() {
        assert!(!looks_like_new_cli_flag(r#"#[arg(default_value = ".")]"#));
        assert!(looks_like_new_cli_flag("#[arg(long)]"));
        assert!(looks_like_new_cli_flag("#[arg(short = 'v')]"));
        assert!(!looks_like_new_cli_flag("formatStringP(buf)"));
        assert!(looks_like_new_cli_flag(
            r#"cmd.Flags().StringP("out", "o", "", "")"#
        ));
        assert!(looks_like_new_env_var(
            r#"var v = Environment.GetEnvironmentVariable("DEBUG");"#
        ));
        assert!(!looks_like_new_fallback_branch(
            "fn is_compatible(a: &str) -> bool {"
        ));
        assert!(!looks_like_new_fallback_branch(
            "if !check_compatibility(version) {"
        ));

        let file = ChangedFile {
            path: "src/app.rs".into(),
            renamed_from: None,
            is_new: false,
            is_deleted: false,
            net_lines: 2,
            ranges: Vec::new(),
            added_lines: vec![
                (1, r#"const DOC: &str = "use env::var(\"FOO\")";"#.into()),
                (2, r#"if msg == "legacy fallback" {"#.into()),
            ],
            removed_lines: Vec::new(),
            has_hunk_data: true,
        };
        let mut findings = Vec::new();
        check_file_surface_ratchets(
            None,
            &file,
            SurfaceRatchets {
                forbid_new_cli_flags: true,
                forbid_new_env_vars: true,
                forbid_new_compat_branches: true,
            },
            &mut findings,
        );
        assert!(
            findings.is_empty(),
            "string literals must not trip env/compat ratchets: {findings:?}"
        );
    }
}
