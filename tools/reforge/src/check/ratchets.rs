use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use reforge_engine::api::{
    Config, SurfaceRatchets,
    syntax::{ParsedSource, is_branch_or_fn_opener},
};

use super::diff_lines::group_contiguous_added;
use super::git_diff::{ChangedFile, DiffScope, is_test_or_fixture_path};
use super::hints::{CheckFinding, LocalFinding};
use super::rules::{
    ARCHITECTURE_CONTRACT_RULE, BOUNDARY_INTEGRITY_FAMILY, SURFACE_RATCHET_RULE,
    local_rule_selected,
};

const FALLBACK_KEYWORDS: &[&str] = &["legacy", "compat", "fallback"];

const NON_CODE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "json", "toml", "yaml", "yml", "lock", "csv", "svg", "html",
    "css", "xml", "ini", "cfg",
];

const DIRECT_CLI_FLAG_MARKERS: &[&str] = &[
    "Arg::new(",
    "@click.option(",
    "typer.Option(",
    "flag.Var(",
    ".StringP(",
    ".StringVarP(",
    ".BoolP(",
    ".BoolVarP(",
    ".IntP(",
    ".IntVarP(",
];

const GO_FLAG_TYPES: &[&str] = &[
    "String", "Bool", "Int", "Int64", "Uint", "Uint64", "Float64", "Duration",
];
const COBRA_FLAG_TYPES: &[&str] = &[
    "String", "Bool", "Int", "Uint", "Float", "Duration", "Count",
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
    let flags = config.surface_ratchets();
    if !local_rule_selected(
        selected_rules,
        SURFACE_RATCHET_RULE,
        ARCHITECTURE_CONTRACT_RULE,
    ) || !flags.any_enabled()
    {
        return Ok(Vec::new());
    }
    let mut findings = Vec::new();
    for file in unignored_changed_files(config, scope)? {
        if !is_non_code_or_test_path(&file.path) {
            let source = (!file.is_deleted)
                .then(|| scope.read_target_file(&file.path))
                .transpose()?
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
    let ignored = config.scope_excluded_relative_paths(&scope.changed_paths())?;
    Ok(scope
        .files
        .values()
        .filter(|file| !ignored.contains(&file.path))
        .collect())
}

fn is_non_code_or_test_path(rel_path: &str) -> bool {
    Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| NON_CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        || is_test_or_fixture_path(rel_path)
}

fn check_file_surface_ratchets(
    source: Option<&str>,
    file: &ChangedFile,
    flags: SurfaceRatchets,
    out: &mut Vec<CheckFinding>,
) {
    if !file.has_hunk_data || file.added_lines.is_empty() {
        return;
    }
    let parsed = source.and_then(|src| ParsedSource::parse(Path::new(&file.path), src));
    let added_lines: Vec<(usize, String)> = match parsed.as_ref() {
        Some(parsed) => {
            let mut test_spans = parsed.inline_rust_test_spans();
            test_spans.extend(
                parsed
                    .rust_test_functions()
                    .into_iter()
                    .map(|s| (s.start_line, s.end_line)),
            );
            file.added_lines
                .iter()
                .filter(|(l, _)| !test_spans.iter().any(|&(s, e)| *l >= s && *l <= e))
                .cloned()
                .collect()
        }
        None => file.added_lines.clone(),
    };
    if added_lines.is_empty() {
        return;
    }
    let full_code_only = parsed
        .as_ref()
        .map(ParsedSource::strip_comments_and_strings);
    let full_no_comments = flags
        .forbid_new_cli_flags
        .then(|| parsed.as_ref().map(ParsedSource::strip_comments))
        .flatten();
    let chunks = extract_added_chunks(
        full_code_only.as_deref(),
        full_no_comments.as_deref(),
        &added_lines,
        flags.forbid_new_cli_flags,
    );

    if flags.forbid_new_cli_flags {
        let has_yargs = full_code_only
            .as_deref()
            .is_some_and(|c| c.contains("yargs"));
        let mut flag_lines = BTreeSet::new();
        for chunk in &chunks {
            find_cli_flag_lines_in_chunk(
                chunk.start_line,
                &chunk.code_only,
                chunk.no_comments.as_deref().unwrap_or(&chunk.code_only),
                has_yargs,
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
                if flags.forbid_new_env_vars && looks_like_new_env_var(trimmed) {
                    out.push(ratchet_finding(
                        "new_env_var",
                        &file.path,
                        line_no,
                        format!("Diff introduces a new environment variable read in {}:{line_no}", file.path),
                        "Centralize configuration in the repository config layer instead of adding ad-hoc environment switches.",
                    ));
                }
                let branch_triggered =
                    flags.forbid_new_compat_branches && looks_like_new_fallback_branch(trimmed);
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
    let code_lines: Vec<&str> = code_src.split('\n').collect();
    let comment_lines: Option<Vec<&str>> = full_no_comments.map(|s| s.split('\n').collect());
    groups
        .into_iter()
        .filter_map(|(start_line, raw)| {
            let count = raw.split('\n').count();
            let start_idx = start_line.saturating_sub(1);
            let end_idx = (start_idx + count).min(code_lines.len());
            (start_idx < end_idx).then(|| SanitizedChunk {
                start_line,
                code_only: code_lines[start_idx..end_idx].join("\n"),
                no_comments: comment_lines
                    .as_ref()
                    .map(|lines| lines[start_idx..(start_idx + count).min(lines.len())].join("\n")),
            })
        })
        .collect()
}

fn balanced_paren_end(text: &str, open_paren_idx: usize) -> usize {
    let mut depth = 0usize;
    for (offset, &b) in text.as_bytes()[open_paren_idx..].iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return open_paren_idx + offset;
                }
            }
            _ => {}
        }
    }
    text.len()
}

fn line_at_offset(start_line: usize, chunk: &str, offset: usize) -> usize {
    start_line + chunk[..offset].bytes().filter(|&b| b == b'\n').count()
}

fn clap_arg_top_level_keys(body: &str) -> Vec<&str> {
    fn leading_ident(seg: &str) -> Option<&str> {
        let t = seg.trim_start();
        let end = t
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        (end > 0).then_some(&t[..end])
    }
    let (mut keys, mut depth, mut seg_start) = (Vec::new(), 0usize, 0usize);
    for (idx, b) in body.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(key) = leading_ident(&body[seg_start..idx]) {
                    keys.push(key);
                }
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(key) = leading_ident(&body[seg_start..]) {
        keys.push(key);
    }
    keys
}

fn for_each_occurrence(haystack: &str, needle: &str, mut f: impl FnMut(usize)) {
    let mut search = 0;
    while let Some(rel) = haystack[search..].find(needle) {
        let pos = search + rel;
        f(pos);
        search = pos + needle.len();
    }
}

fn find_cli_flag_lines_in_chunk(
    start_line: usize,
    code_only: &str,
    no_comments: &str,
    file_has_yargs: bool,
    out_lines: &mut BTreeSet<usize>,
) {
    let mut search = 0;
    while let Some(rel) = code_only[search..].find("#[arg(") {
        let pos = search + rel;
        let open_idx = pos + "#[arg".len();
        let close_idx = balanced_paren_end(code_only, open_idx);
        let keys = clap_arg_top_level_keys(&code_only[open_idx + 1..close_idx]);
        if !keys.contains(&"skip") && (keys.contains(&"long") || keys.contains(&"short")) {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        }
        search = close_idx.min(code_only.len()).max(pos + 1);
    }

    for marker in DIRECT_CLI_FLAG_MARKERS {
        for_each_occurrence(code_only, marker, |pos| {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        });
    }
    for_each_occurrence(code_only, "flag.", |pos| {
        let rest = &code_only[pos + 5..];
        if GO_FLAG_TYPES.iter().any(|t| {
            rest.strip_prefix(t)
                .is_some_and(|after| after.starts_with('(') || after.starts_with("Var("))
        }) {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        }
    });
    for prefix in [".Flags().", ".PersistentFlags()."] {
        for_each_occurrence(code_only, prefix, |pos| {
            let rest = &code_only[pos + prefix.len()..];
            if COBRA_FLAG_TYPES.iter().any(|t| rest.starts_with(t)) {
                out_lines.insert(line_at_offset(start_line, code_only, pos));
            }
        });
    }

    let has_yargs = file_has_yargs || code_only.contains("yargs");
    for call_marker in [".option(", ".options(", "add_argument("] {
        for_each_occurrence(code_only, call_marker, |pos| {
            let open_idx = pos + call_marker.len() - 1;
            let close_idx = balanced_paren_end(code_only, open_idx);
            let code_body = &code_only[open_idx + 1..close_idx];
            let raw_body = no_comments
                .get(open_idx + 1..close_idx)
                .unwrap_or(code_body);
            let is_flag = match call_marker {
                ".options(" => has_yargs,
                ".option(" => {
                    has_yargs
                        || OPTION_CALL_FLAG_MARKERS
                            .iter()
                            .any(|m| raw_body.contains(m))
                        || contains_identifier_word(code_body, &["long"])
                }
                "add_argument(" => {
                    ["\"--", "'--"].iter().any(|m| raw_body.contains(m))
                        || contains_identifier_word(code_body, &["long"])
                }
                _ => false,
            };
            if is_flag {
                out_lines.insert(line_at_offset(start_line, code_only, pos));
            }
        });
    }
}

fn looks_like_new_env_var(trimmed: &str) -> bool {
    ENV_VAR_PATTERNS.iter().any(|pat| trimmed.contains(pat))
}

fn looks_like_new_fallback_branch(trimmed: &str) -> bool {
    is_branch_or_fn_opener(trimmed) && contains_identifier_word(trimmed, FALLBACK_KEYWORDS)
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
            let (prev, curr) = (bytes[end - 1], bytes[end]);
            let boundary = (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
                || (prev.is_ascii_uppercase()
                    && curr.is_ascii_uppercase()
                    && bytes.get(end + 1).is_some_and(u8::is_ascii_lowercase));
            if boundary {
                break;
            }
            end += 1;
        }
        let word = text[start..end].to_ascii_lowercase();
        let trimmed = word.trim_end_matches(|c: char| c.is_ascii_digit());
        if targets.iter().any(|t| word == *t || trimmed == *t) {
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
        family: BOUNDARY_INTEGRITY_FAMILY,
        title_prefix: "Surface ratchet",
        kind,
        path: Some(path),
        line: Some(line),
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
        find_cli_flag_lines_in_chunk(1, line, line, false, &mut lines);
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
        let mut out = Vec::new();
        check_file_surface_ratchets(Some(src), &file, flags, &mut out);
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
            assert!(looks_like_new_env_var(env), "missed env: {env}");
        }
        for branch in [
            "pub fn legacy_decode() {}",
            "async def load_fallback():",
            "export function runLegacy() {}",
            "} else if use_compat {",
        ] {
            assert!(
                looks_like_new_fallback_branch(branch),
                "missed branch: {branch}"
            );
        }
        assert!(!looks_like_new_fallback_branch(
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
