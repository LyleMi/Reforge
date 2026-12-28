use super::*;
use crate::lang::LanguageFamily;

#[test]
fn rust_lifetimes_and_utf8_survive_code_stripping() {
    let code = strip_code_line_literals_and_comments_for_family(
        "fn call<'a>(payload: &'a Payload) -> &'a str { let label = \"中文\"; label }",
        Some(LanguageFamily::Rust),
    );
    assert!(code.contains("call"));
    assert!(code.contains("payload"));
    assert!(code.contains("label"));
    assert!(!code.contains("中文"));
}

#[test]
fn python_hash_comments_and_quotes_are_stripped() {
    let code = strip_code_line_literals_and_comments_for_family(
        "value = 'payload.name'  # apply(payload)",
        Some(LanguageFamily::Python),
    );
    assert!(!code.contains("payload"));
    assert!(!code.contains("apply"));
}

#[test]
fn advance_triple_quote_only_tracks_supported_languages_and_ignores_comments() {
    let mut state = None;
    assert!(!advance_triple_quote_line(
        "let x = \"\"\"raw\"\"\";",
        Some(LanguageFamily::Rust),
        &mut state
    ));
    assert_eq!(state, None);

    assert!(!advance_triple_quote_line(
        "# \"\"\"comment only",
        Some(LanguageFamily::Python),
        &mut state
    ));
    assert_eq!(state, None);
    assert!(!advance_triple_quote_line(
        "// \"\"\"comment only",
        Some(LanguageFamily::Kotlin),
        &mut state
    ));
    assert_eq!(state, None);

    assert!(advance_triple_quote_line(
        "doc = \"\"\"start",
        Some(LanguageFamily::Python),
        &mut state
    ));
    assert_eq!(state, Some('"'));
    assert!(advance_triple_quote_line(
        "body line",
        Some(LanguageFamily::Python),
        &mut state
    ));
    assert!(advance_triple_quote_line(
        "end\"\"\"",
        Some(LanguageFamily::Python),
        &mut state
    ));
    assert_eq!(state, None);
}

#[test]
fn resources_avoid_sql_prose_len_and_bare_mode_false_positives_and_classify_python_env() {
    let root = Path::new(".");
    let rust_src = SourceFile::new(
        "src/resources.rs",
        r#"
fn parse(window: &str) {
    let rest = &window["insert into ".len()..];
    let msg = "select item from list";
    let mode = "w";
    let other = "a";
    let file = "state.json";
    let _ = (rest, msg, mode, other, file);
}
"#,
    );
    let py_src = SourceFile::new(
        "scripts/summary.py",
        r#"
import os
def main():
    advisory = os.environ["REFORGE_SUMMARY_ADVISORY"] == "true"
    mode = os.environ["REFORGE_SUMMARY_MODE"] == "check"
    sarif = os.environ.get("REFORGE_SUMMARY_SARIF", "")
    opt = os.getenv("REFORGE_SUMMARY_OPT", "")
    os.environ["REFORGE_WRITTEN_VAR"] = "1"
    with open("output_state.json", "w") as fh:
        fh.write("{}")
    return (advisory, mode, sarif, opt)
"#,
    );
    let sources = vec![rust_src, py_src];
    let facts = extract_workspace_facts(root, &[], &sources);

    assert!(
        facts
            .resources
            .iter()
            .all(|r| r.kind != ResourceKind::SqlTable),
        "non-SQL code/prose must not emit SQL tables: {:#?}",
        facts.resources
    );
    assert!(
        !facts
            .resources
            .iter()
            .any(|r| r.name == "state.json" && r.access == AccessMode::Write),
        "bare \"w\"/\"a\" literals outside open() must not flag state.json as Write: {:#?}",
        facts.resources
    );
    assert!(
        facts
            .resources
            .iter()
            .any(|r| r.name == "output_state.json" && r.access == AccessMode::Write),
        "open(..., \"w\") must be classified as Write: {:#?}",
        facts.resources
    );
    for read_env in [
        "REFORGE_SUMMARY_ADVISORY",
        "REFORGE_SUMMARY_MODE",
        "REFORGE_SUMMARY_SARIF",
        "REFORGE_SUMMARY_OPT",
    ] {
        assert!(
            facts
                .resources
                .iter()
                .any(|r| r.kind == ResourceKind::EnvVar
                    && r.name == read_env
                    && r.access == AccessMode::Read),
            "{read_env} must be classified as Read: {:#?}",
            facts.resources
        );
        assert!(
            !facts
                .resources
                .iter()
                .any(|r| r.kind == ResourceKind::EnvVar
                    && r.name == read_env
                    && r.access == AccessMode::Write),
            "{read_env} must not be classified as Write: {:#?}",
            facts.resources
        );
    }
    assert!(
        facts
            .resources
            .iter()
            .any(|r| r.kind == ResourceKind::EnvVar
                && r.name == "REFORGE_WRITTEN_VAR"
                && r.access == AccessMode::Write),
        "os.environ[...] = must be classified as Write: {:#?}",
        facts.resources
    );
}

#[test]
fn detects_rust_clap_and_go_flag_cobra_cli_flags() {
    let root = Path::new(".");
    let rust_cli = SourceFile::new(
        "src/cli.rs",
        r#"
#[derive(Parser)]
struct Cli {
    #[arg(long)]
    output_file: Option<String>,
    #[arg(short, long = "ignore-path")]
    ignore_paths: Vec<String>,
    #[arg(long)]
    orphan_option: bool,
}
fn run(cli: Cli) {
    let _ = (&cli.output_file, &cli.ignore_paths);
    let _ = Arg::new("extra").long("builder-flag");
}
"#,
    );
    let go_cli = SourceFile::new(
        "cmd/main.go",
        r#"
package main
import "flag"
func main() {
    outDir := flag.String("output-dir", ".", "dir")
    var dryRun bool
    flag.BoolVar(&dryRun, "dry-run", false, "dry")
    cmd.Flags().StringP("config-path", "c", "", "cfg")
    cmd.PersistentFlags().IntVarP(&retries, "max-retries", "r", 3, "retries")
    _ = outDir
    _ = dryRun
}
"#,
    );
    let sources = vec![rust_cli, go_cli];
    let facts = extract_workspace_facts(root, &[], &sources);
    let flags: Vec<&str> = facts
        .cli_flags
        .iter()
        .map(|f| f.raw_flag.as_str())
        .collect();
    for expected in [
        "--output-file",
        "--ignore-path",
        "--orphan-option",
        "--builder-flag",
        "--output-dir",
        "--dry-run",
        "--config-path",
        "--max-retries",
    ] {
        assert!(
            flags.contains(&expected),
            "expected CLI flag {expected}, got {flags:?}"
        );
    }
    let unused: Vec<&str> = facts
        .cli_flags
        .iter()
        .filter(|f| is_cli_flag_unused(f, &facts.identifier_counts))
        .map(|f| f.raw_flag.as_str())
        .collect();
    assert!(unused.contains(&"--orphan-option"), "{unused:?}");
    assert!(!unused.contains(&"--output-file"), "{unused:?}");
    assert!(!unused.contains(&"--ignore-path"), "{unused:?}");
    assert!(!unused.contains(&"--output-dir"), "{unused:?}");
    assert!(!unused.contains(&"--dry-run"), "{unused:?}");
}

#[test]
fn gaming_handles_utf8_js_catch_hardened_waivers_and_wrappers() {
    let root = Path::new(".");
    let js_src = SourceFile::new(
        "src/catch.ts",
        r#"
export function run() {
    try { log("中文🚀 emoji prefix"); } catch (err) {}
    try { log("中文🚀"); } catch (err) { /* fallback is intentional when storage is blocked */ }
}
// @ts-expect-error foo bar
// @ts-expect-error legacy browser API lacks typing support
//eslint-disable-next-line
"#,
    );
    let rust_src = SourceFile::new(
        "src/lib.rs",
        r#"
#![allow(warnings)]
#![allow(clippy::all)]
#[allow(warnings)] // generated protobuf bindings omit docs
pub fn entry(m: HashMap<String, i32>, v: Vec<(u8, u8)>) -> Result<i32, ()> {
    _wrap_generic(m, v)
}
fn _wrap_generic(
    map: HashMap<String, i32>,
    items: Vec<(u8, u8)>,
) -> Result<i32, ()> {
    real_work(
        map,
        items,
    )?
}
"#,
    );
    let extra_waivers = SourceFile::new(
        "src/waivers.go",
        r#"
package main
func f() {
    //nolint
    //nolint:errcheck
    x := 1
    _ = x
}
"#,
    );
    let java_csharp = SourceFile::new(
        "src/Check.java",
        r#"
@SuppressWarnings("all")
public class Check {}
"#,
    );
    let csharp_pragma = SourceFile::new(
        "src/Check.cs",
        r#"
#pragma warning disable
public class Check {}
"#,
    );
    let kotlin_src = SourceFile::new(
        "src/Service.kt",
        r#"
fun topLevelPublic(value: Int): Int = realWork(value)
"#,
    );
    let plain_js = SourceFile::new(
        "src/exported.js",
        r#"
function exportedHelper(value) { return realWork(value); }
export { exportedHelper };
"#,
    );

    let sources = vec![
        js_src,
        rust_src,
        extra_waivers,
        java_csharp,
        csharp_pragma,
        kotlin_src,
        plain_js,
    ];
    let parsed = crate::detectors::similarity::parse_source_files(&sources).unwrap();
    let facts = extract_workspace_facts(root, &parsed, &sources);
    let messages: Vec<String> = facts
        .gaming
        .iter()
        .map(|g| format!("{}:[{}] {}", g.path, g.kind.label(), g.message))
        .collect();

    assert_eq!(
        facts
            .gaming
            .iter()
            .filter(|g| g.path == "src/catch.ts" && g.kind == gaming::GamingKind::SilentSwallow)
            .count(),
        1,
        "UTF-8 catch test should detect exactly 1 silent swallow: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/catch.ts") && m.contains("@ts-expect-error")),
        "2-word arbitrary excuse must be flagged: {messages:#?}"
    );
    assert_eq!(
        facts
            .gaming
            .iter()
            .filter(|g| g.path == "src/catch.ts" && g.message.contains("@ts-expect-error"))
            .count(),
        1,
        "substantive @ts-expect-error must not be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/catch.ts") && m.contains("eslint-disable-next-line")),
        "whitespace-free //eslint-disable-next-line must be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/lib.rs") && m.contains("#![allow(warnings)]")),
        "inner #![allow(warnings)] must be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/lib.rs") && m.contains("#![allow(clippy::all)]")),
        "inner #![allow(clippy::all)] must be flagged: {messages:#?}"
    );
    assert_eq!(
        facts
            .gaming
            .iter()
            .filter(|g| g.path == "src/lib.rs" && g.message.contains("allow(warnings)"))
            .count(),
        1,
        "reasoned #[allow(warnings)] must not be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/waivers.go") && m.contains("nolint")),
        "bare //nolint must be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/Check.java") && m.contains("@SuppressWarnings")),
        "@SuppressWarnings without reason must be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/Check.cs") && m.contains("#pragma warning disable")),
        "bare #pragma warning disable must be flagged: {messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("src/lib.rs") && m.contains("_wrap_generic")),
        "multiline Rust wrapper with generic commas and `?` must be detected: {messages:#?}"
    );
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("topLevelPublic") || m.contains("exportedHelper")),
        "public Kotlin fun and exported JS function must not be treated as private wrappers: {messages:#?}"
    );
}

#[test]
fn inline_rust_cfg_test_modules_are_excluded_from_production_facts() {
    let root = Path::new(".");
    let rust_src = SourceFile::new(
        "src/module.rs",
        r##"
pub fn prod() -> usize { 1 }

#[cfg(test)]
mod tests {
    #[allow(warnings)]
    fn fixture() {
        let open = '{';
        let raw = r#"
            { unmatched open brace in raw string {
            }
        "#;
        let _ = (open, raw, "SELECT id FROM fake_table WHERE org_id = 1");
    }
}

pub fn after_tests() -> usize {
    #[allow(dead_code)]
    let x = 2;
    x
}
"##,
    );
    let facts = extract_workspace_facts(root, &[], &[rust_src]);
    assert_eq!(
        facts.gaming.len(),
        1,
        "only post-test-module unreasoned allow should remain, test module must be skipped despite char/raw braces: {:#?}",
        facts.gaming
    );
    assert!(facts.gaming[0].message.contains("dead_code"));
    assert!(facts.resources.is_empty(), "{:#?}", facts.resources);
}
