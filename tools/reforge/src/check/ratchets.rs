use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::{
    SurfaceRatchets,
    syntax::{
        ParsedSource, detect_cli_flag_lines, is_env_var_read, is_non_code_extension,
        matches_surface_branch_keyword,
    },
};

use crate::fs_util::is_test_or_fixture_path;

use super::CheckEvalContext;
use super::git_diff::{
    ChangedFile, group_contiguous_added, line_in_spans, slice_line_range, split_source_lines,
};
use super::output::{CheckFinding, LocalFinding, LocalTarget};
use super::rules::{
    ARCHITECTURE_CONTRACT_RULE, BOUNDARY_INTEGRITY_FAMILY, SURFACE_RATCHET_RULE,
    local_rule_selected,
};

pub(super) fn evaluate_surface_ratchets(ctx: &CheckEvalContext<'_>) -> Result<Vec<CheckFinding>> {
    let flags = ctx.config.surface_ratchets();
    if !local_rule_selected(
        ctx.selected_rules,
        SURFACE_RATCHET_RULE,
        ARCHITECTURE_CONTRACT_RULE,
    ) || !flags.any_enabled()
    {
        return Ok(Vec::new());
    }
    let mut findings = Vec::new();
    for file in ctx.scope.files.values() {
        if !ctx.is_excluded(&file.path) && !is_non_code_or_test_path(&file.path) {
            let parsed = ctx.existing_target_parsed(file)?;
            check_file_surface_ratchets(parsed.as_deref(), file, flags, &mut findings);
        }
    }
    Ok(findings)
}

fn is_non_code_or_test_path(rel_path: &str) -> bool {
    is_non_code_extension(Path::new(rel_path)) || is_test_or_fixture_path(rel_path)
}

fn check_file_surface_ratchets(
    parsed: Option<&ParsedSource>,
    file: &ChangedFile,
    flags: SurfaceRatchets,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data || file.added_lines.is_empty() {
        return;
    }
    let added_lines: Vec<(usize, String)> = match parsed {
        Some(parsed) => {
            let test_spans = parsed.inline_rust_test_spans();
            file.added_lines
                .iter()
                .filter(|(l, _)| !line_in_spans(*l, &test_spans))
                .cloned()
                .collect()
        }
        None => file.added_lines.clone(),
    };
    if added_lines.is_empty() {
        return;
    }
    let full_code_only = parsed.map(ParsedSource::strip_comments_and_strings);
    let full_no_comments = flags
        .forbid_new_cli_flags
        .then(|| parsed.map(ParsedSource::strip_comments))
        .flatten();
    let chunks = extract_added_chunks(
        full_code_only,
        full_no_comments,
        &added_lines,
        flags.forbid_new_cli_flags,
    );

    if flags.forbid_new_cli_flags {
        let mut flag_lines = BTreeSet::new();
        for chunk in &chunks {
            detect_cli_flag_lines(
                chunk.start_line,
                &chunk.code_only,
                chunk.no_comments.as_deref().unwrap_or(&chunk.code_only),
                parsed,
                &mut flag_lines,
            );
        }
        for line_no in flag_lines {
            out.push(ratchet_finding(
                "new_cli_flag",
                &file.path,
                line_no,
                format!("Diff introduces a new CLI flag in {}:{line_no}", file.path),
                "Reuse existing CLI surface or explicitly approve surface growth before adding another flag.",
            ));
        }
    }

    let needs_code_only = flags.forbid_new_env_vars || flags.forbid_new_compat_branches;
    if needs_code_only {
        for chunk in &chunks {
            for (offset, code) in chunk.code_only.split('\n').enumerate() {
                let trimmed = code.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let line_no = chunk.start_line + offset;
                if flags.forbid_new_env_vars && is_env_var_read(trimmed) {
                    out.push(ratchet_finding(
                        "new_env_var",
                        &file.path,
                        line_no,
                        format!("Diff introduces a new environment variable read in {}:{line_no}", file.path),
                        "Centralize configuration in the repository config layer instead of adding ad-hoc environment switches.",
                    ));
                }
                let branch_triggered =
                    flags.forbid_new_compat_branches && matches_surface_branch_keyword(trimmed);
                if branch_triggered {
                    out.push(ratchet_finding(
                        "new_compat_branch",
                        &file.path,
                        line_no,
                        format!("Diff introduces a new compatibility/fallback branch in {}:{line_no}", file.path),
                        "Replace or delete obsolete paths instead of stacking another fallback branch.",
                    ));
                }
            }
        }
    }
}

struct SanitizedChunk {
    start_line: usize,
    code_only: String,
    no_comments: Option<String>,
}

fn extract_added_chunks(
    full_code_only: Option<&str>,
    full_no_comments: Option<&str>,
    added_lines: &[(usize, String)],
    need_no_comments: bool,
) -> Vec<SanitizedChunk> {
    let groups = group_contiguous_added(added_lines);
    let Some(code_src) = full_code_only else {
        return groups
            .into_iter()
            .map(|(start_line, raw)| SanitizedChunk {
                start_line,
                no_comments: need_no_comments.then(|| raw.clone()),
                code_only: raw,
            })
            .collect();
    };
    let code_lines = split_source_lines(code_src);
    let comment_lines = full_no_comments.map(split_source_lines);
    groups
        .into_iter()
        .filter_map(|(start_line, raw)| {
            let count = raw.split('\n').count();
            let code_only = slice_line_range(&code_lines, start_line, count)?;
            let no_comments = comment_lines
                .as_ref()
                .and_then(|lines| slice_line_range(lines, start_line, count));
            Some(SanitizedChunk {
                start_line,
                code_only,
                no_comments,
            })
        })
        .collect()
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
        family: BOUNDARY_INTEGRITY_FAMILY,
        title_prefix: "Surface ratchet",
        kind,
        target: LocalTarget::File { path, line },
        message,
        action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_RATCHETS: SurfaceRatchets = SurfaceRatchets {
        forbid_new_cli_flags: true,
        forbid_new_env_vars: true,
        forbid_new_compat_branches: true,
    };
    const CLI_ONLY: SurfaceRatchets = SurfaceRatchets {
        forbid_new_cli_flags: true,
        forbid_new_env_vars: false,
        forbid_new_compat_branches: false,
    };

    fn is_cli_flag(line: &str) -> bool {
        let mut lines = BTreeSet::new();
        detect_cli_flag_lines(1, line, line, None, &mut lines);
        !lines.is_empty()
    }

    fn run_ratchets(
        path: &str,
        src: &str,
        added: &[(usize, &str)],
        flags: SurfaceRatchets,
    ) -> Vec<CheckFinding> {
        let file = ChangedFile {
            path: path.into(),
            renamed_from: None,
            renamed_from_outside_scan: None,
            is_new: false,
            is_deleted: false,
            net_lines: added.len() as isize,
            ranges: Vec::new(),
            added_lines: added.iter().map(|(l, s)| (*l, (*s).into())).collect(),
            removed_lines: Vec::new(),
            has_hunk_data: true,
        };
        let parsed = ParsedSource::parse(Path::new(path), src);
        let mut out = Vec::new();
        check_file_surface_ratchets(parsed.as_ref(), &file, flags, &mut out);
        out
    }

    #[test]
    fn matches_multi_lang_flags_envs_and_compat_branches_without_common_fps() {
        for cli in [
            r#"Arg::new("debug")"#,
            r#"flag.String("m", "", "")"#,
            r#"flag.Int64Var(&x, "n", 0, "")"#,
            r#"cmd.Flags().Bool("v", false, "")"#,
            r#"cmd.PersistentFlags().StringVarP(&c, "c", "c", "", "")"#,
            r#"@click.option("--dry")"#,
            r#"typer.Option(False, "--dry")"#,
            r#"yargs.option("v", {})"#,
            "#[arg(long)]",
            "#[arg(short = 'v')]",
            r#"#[arg(long_about = "d", long)]"#,
        ] {
            assert!(is_cli_flag(cli), "missed CLI: {cli}");
        }
        for non_cli in [
            "p.add_argument('input')",
            r#"#[arg(default_value = ".")]"#,
            "formatStringP(buf)",
            r#"#[arg(long_about = "desc")]"#,
            r#"#[arg(default_value_t = get_long())]"#,
            "#[arg(skip, long)]",
        ] {
            assert!(!is_cli_flag(non_cli), "FP CLI: {non_cli}");
        }
        for env in [
            r#"env::var_os("D")"#,
            r#"os.Getenv("D")"#,
            r#"System.getenv("D")"#,
            r#"process.env["D"]"#,
            r#"Environment.GetEnvironmentVariable("D")"#,
        ] {
            assert!(is_env_var_read(env), "missed env: {env}");
        }
        for branch in [
            "pub fn legacy_decode() {}",
            "async def load_fallback():",
            "export function runLegacy() {}",
            "} else if use_compat {",
        ] {
            assert!(
                matches_surface_branch_keyword(branch),
                "missed branch: {branch}"
            );
        }
        assert!(!matches_surface_branch_keyword(
            "fn is_compatible(a: &str) -> bool {"
        ));
    }

    #[test]
    fn skips_comments_strings_inline_rust_tests_and_vue_non_script_blocks() {
        let rs_src = "/*\nlet _ = env::var_os(\"IGNORED\");\n*/\nconst S: &str = \"#[arg(long)] env::var(\\\"X\\\")\";\nif msg == \"legacy\" {}\nlet _ = env::var_os(\"REAL\");\n#[cfg(test)]\nmod t { #[test] fn ok() { let _ = std::env::var(\"T\"); fn helper_legacy() {} } }\n";
        let all: Vec<(usize, &str)> = rs_src
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l))
            .collect();
        let findings = run_ratchets("src/app.rs", rs_src, &all, ALL_RATCHETS);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].changed_locations[0].line, Some(6));

        let vue = "<template>\n  <div>{{ process.env.SECRET }}</div>\n</template>\n<script lang=\"ts\">\nconst s = process.env.SECRET;\nif (legacy) { run(); }\n</script>\n<style>\nif (legacy) { color: red; }\n</style>\n";
        assert!(
            run_ratchets(
                "src/App.vue",
                vue,
                &[
                    (2, "  <div>{{ process.env.SECRET }}</div>"),
                    (9, "if (legacy) { color: red; }")
                ],
                ALL_RATCHETS
            )
            .is_empty()
        );
        let vue_script = run_ratchets(
            "src/App.vue",
            vue,
            &[
                (5, "const s = process.env.SECRET;"),
                (6, "if (legacy) { run(); }"),
            ],
            ALL_RATCHETS,
        );
        assert_eq!(vue_script.len(), 2, "{vue_script:?}");
    }

    #[test]
    fn detects_multiline_clap_argparse_and_existing_yargs_options() {
        let rs = "struct Cli {\n#[arg(value_parser = f(), long)]\na: String,\n#[arg(\n    long\n)]\nb: bool,\n}\n";
        let rf = run_ratchets(
            "src/cli.rs",
            rs,
            &[
                (2, "#[arg(value_parser = f(), long)]"),
                (4, "#[arg("),
                (5, "    long"),
                (6, ")]"),
            ],
            CLI_ONLY,
        );
        assert_eq!(
            rf.iter()
                .map(|f| f.changed_locations[0].line)
                .collect::<Vec<_>>(),
            vec![Some(2), Some(4)]
        );

        let py = "parser.add_argument(\n    \"--foo\",\n)\n";
        let pf = run_ratchets(
            "src/cli.py",
            py,
            &[(1, "parser.add_argument("), (2, "    \"--foo\","), (3, ")")],
            CLI_ONLY,
        );
        assert_eq!(pf.len(), 1);

        let yargs = "import yargs from 'yargs';\nconst p = yargs(argv)\n  .option('new-flag', { type: 'string' });\n";
        let yf = run_ratchets(
            "src/cli.ts",
            yargs,
            &[(3, "  .option('new-flag', { type: 'string' });")],
            CLI_ONLY,
        );
        assert_eq!(yf.len(), 1);
        assert_eq!(yf[0].changed_locations[0].line, Some(3));
    }
}
