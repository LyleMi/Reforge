use super::*;

fn extract_gaming(sources: &[SourceFile]) -> Vec<gaming::GamingFinding> {
    let parsed = crate::index::parse_source_files(sources).unwrap();
    extract_workspace_facts(
        Path::new("."),
        &parsed,
        &[],
        sources,
        FactExtractionPlan {
            architecture: false,
            gaming: true,
        },
    )
    .gaming
}

fn count_of(findings: &[gaming::GamingFinding], path: &str, kind: gaming::GamingKind) -> usize {
    findings
        .iter()
        .filter(|g| g.path == path && g.kind == kind)
        .count()
}

fn kind_path_lines(
    findings: &[gaming::GamingFinding],
    kind: gaming::GamingKind,
) -> Vec<(&str, usize)> {
    findings
        .iter()
        .filter(|g| g.kind == kind)
        .map(|g| (g.path.as_str(), g.line))
        .collect()
}

fn wrappers_of(findings: &[gaming::GamingFinding]) -> Vec<(&str, &str)> {
    findings
        .iter()
        .filter(|g| g.kind == gaming::GamingKind::TrivialWrapper)
        .filter_map(|g| Some((g.path.as_str(), g.symbol.as_deref()?)))
        .collect()
}

#[test]
fn line_golf_flags_packed_code_and_jsx_without_idiomatic_false_positives() {
    let sources = vec![
        SourceFile::new(
            "src/worker.go",
            concat!(
                "package worker\n",
                "type Config struct { Host string; Port int }\n",
                "func clean(items []string) error {\n",
                "\tfor i := 0; i < len(items); i++ {\n",
                "\t\tif v, err := load(items[i]); err != nil {\n\t\t\treturn err\n\t\t} else if f, err := fallback(items[i]); err != nil {\n\t\t\treturn err\n\t\t} else {\n\t\t\t_ = v; _ = f\n\t\t}\n",
                "\t}\n",
                "\tswitch mode := resolveMode(); mode { default: return nil }\n",
                "}\n",
                "func golf(x int) int { first := x + 1; second := first * 2; third := second - 3; return third }\n",
            ),
        ),
        SourceFile::new(
            "src/golf.ts",
            concat!(
                "export function clean(input: Record<string, Map<string, Array<Promise<number>>>>, extra: Partial<Readonly<Record<string, Set<number>>>>): Promise<Map<string, number>> { return Promise.resolve(new Map()); }\n",
                "export function sig(x: number): { a: number; b: string };\n",
                "export type LongCb = (alpha: number, beta: string) => { a: number; b: string; c: boolean; d: number; e: string; f: boolean; g: number; h: string };\n",
                "export const fallback = firstVal ?? secondVal ?? thirdVal ?? fourthVal ?? fifthVal ?? sixthVal ?? seventhVal ?? eighthVal ?? ninthVal ?? tenthVal ?? eleventhVal ?? twelfthVal ?? thirteenthVal;\n",
                "export function pack(value: number): number { const next = value + 1; return next * 2; }\n",
                "const arrowGolf = (x: number) => { const a = x + 1; const b = a * 2; const c = b + 3; return c; };\n",
                "export function dense(firstCondition: boolean, secondCondition: boolean) { return firstCondition || (firstCondition && secondCondition ? firstCondition : secondCondition) || (firstCondition && secondCondition ? firstCondition : secondCondition) || (firstCondition && secondCondition ? firstCondition : secondCondition); }\n",
            ),
        ),
        SourceFile::new(
            "src/Table.tsx",
            concat!(
                "export function Clean() { const html = \"<div><span><b><i><u><em>very long html string exceeding one hundred sixty characters inside a literal</em></u></i></b></span></div>\"; return <div />; }\n",
                "export function Bad() { return <section><header><h1>Dashboard Title</h1><nav><a href=\"/home\">Home</a><span>Status</span></nav></header><main><p>Details</p><button>Save</button></main></section>; }\n",
            ),
        ),
        SourceFile::new(
            "src/golf.rs",
            concat!(
                "pub fn clean_ident(notif: i32, something_else: i32) -> i32 { notif + something_else + notif + something_else + notif + something_else + notif + something_else + notif + something_else + notif }\n",
                "pub fn clean_q(a: Result<i32, ()>) -> Result<i32, ()> { Ok(fallible_one(a)? + fallible_two(a)? + fallible_three(a)? + fallible_four(a)? + fallible_five(a)? + fallible_six(a)?) }\n",
                "fn pack(alpha: i32, beta: i32) where [(); 1 < 2]: { let first = alpha + 1; let second = beta + 2; first + second }\n",
            ),
        ),
        SourceFile::new(
            "src/golf.py",
            "def golf_call(x: int) -> int: return compute_something_very_long_with_parens(x, 1, 2, 3, 4)\na = 1; b = 2\n",
        ),
        SourceFile::new(
            "src/Golf.java",
            "class C { int golf(int x) { int first = x + 1; int second = first * 2; return second; } }\n",
        ),
        SourceFile::new(
            "src/Golf.cs",
            "class S { int Golf(int x) { var first = x + 1; var second = first * 2; return second; } }\n",
        ),
    ];
    let findings = extract_gaming(&sources);
    assert_eq!(
        kind_path_lines(&findings, gaming::GamingKind::LineGolf),
        vec![
            ("src/worker.go", 15),
            ("src/golf.ts", 5),
            ("src/golf.ts", 6),
            ("src/golf.ts", 7),
            ("src/Table.tsx", 2),
            ("src/golf.rs", 3),
            ("src/golf.py", 1),
            ("src/golf.py", 2),
            ("src/Golf.java", 1),
            ("src/Golf.cs", 1),
        ],
        "{findings:#?}"
    );
}

#[test]
fn silent_swallows_cover_rust_ts_python_java_and_csharp() {
    let sources = vec![
        SourceFile::new(
            "src/swallows.rs",
            concat!(
                "struct Temp; impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_file(\"a\"); close().ok(); } }\n",
                "pub fn cases(res: Result<(), ()>, tx: Sender<i32>, map: &mut Map<i32, i32>) -> Result<(), ()> {\n",
                "    let _ = tx.send(1); tx.try_send(2).ok(); let _ = map.insert(1, 2);\n",
                "    let _ = fallible_write()?; let _ = fallible_write(); // intentional best-effort cache warmup\n",
                "    let _ = fallible_write();\n",
                "    persist_record().ok();\n",
                "    match res { Ok(()) => {} Err(_e) => {} }\n",
                "    if let Ok(..) = attempt_sync() {}\n",
                "    fallible_call().is_ok();\n",
                "    Ok(())\n}\n",
            ),
        ),
        SourceFile::new(
            "src/catch.ts",
            concat!(
                "export function h(log: (e: unknown) => Promise<void>) {\n",
                "  try { work(); } catch (e) { void log(e); }\n",
                "  try { work(); } catch (e) {} // expected when offline fallback runs\n",
                "  try { work(); } catch (e) { void e; }\n",
                "  try { work(); } catch (e) { undefined; }\n",
                "  try { work(); } catch (e) {} // ignore\n",
                "}\n",
            ),
        ),
        SourceFile::new(
            "src/swallow.py",
            concat!(
                "def ok_cjk():\n    try: work()\n    except Exception:\n        # 兼容外部接口返回空结果时的降级处理\n        return None\n",
                "def bad1():\n    try: work()\n    except Exception as e:\n        # 0\n        pass\n",
                "def bad2():\n    try: work()\n    except (Exception, OSError): return\n",
            ),
        ),
        SourceFile::new(
            "src/S.java",
            "class C { void f() { try { r(); } catch (Exception e) {} } }\n",
        ),
        SourceFile::new(
            "src/S.cs",
            "class S { void F() { try { R(); } catch (Exception) {} } }\n",
        ),
    ];
    let findings = extract_gaming(&sources);
    assert_eq!(
        count_of(
            &findings,
            "src/swallows.rs",
            gaming::GamingKind::SilentSwallow
        ),
        5,
        "{findings:#?}"
    );
    assert_eq!(
        kind_path_lines(&findings, gaming::GamingKind::SilentSwallow)
            .into_iter()
            .filter(|(p, _)| *p == "src/catch.ts")
            .map(|(_, l)| l)
            .collect::<Vec<_>>(),
        vec![4, 5, 6]
    );
    assert_eq!(
        count_of(
            &findings,
            "src/swallow.py",
            gaming::GamingKind::SilentSwallow
        ),
        2
    );
    assert_eq!(
        count_of(&findings, "src/S.java", gaming::GamingKind::SilentSwallow),
        1
    );
    assert_eq!(
        count_of(&findings, "src/S.cs", gaming::GamingKind::SilentSwallow),
        1
    );
}

#[test]
fn waivers_gate_by_language_and_honor_substantive_rationales_and_codes() {
    let sources = vec![
        SourceFile::new(
            "src/waivers.rs",
            concat!(
                "// nolint\n// eslint-disable\n",
                "#[allow(dead_code, reason = \"retained for cross-crate serialization schema compatibility\")]\nfn ok1() {}\n",
                "// 第三方回调接口要求必须保留此未使用的字段定义\n#[allow(dead_code)]\nfn ok_cjk() {}\n",
                "#[expect(dead_code, reason = \"retained for external FFI binding contract\")]\npub fn ok_expect() {}\n",
                "#[allow(dead_code)]\nfn bad1() {}\n",
                "#[/* comment */ allow(warnings)]\npub fn bad2() {}\n",
                "#[expect(warnings)]\npub fn bad3() {}\n",
            ),
        ),
        SourceFile::new(
            "src/Codec.java",
            concat!(
                "public class Codec {\n",
                "    // Type erasure requires unchecked cast after runtime check.\n",
                "    @SuppressWarnings(\"unchecked\") public Object ok1(Object v) { return v; }\n",
                "    @SuppressWarnings(\"unchecked\") // runtime token tag guarantees safe cast\n",
                "    public Object ok2(Object v) { return v; }\n",
                "    @SuppressWarnings(\"all\") public Object bad(Object v) { return v; }\n",
                "}\n",
            ),
        ),
        SourceFile::new(
            "src/Pragma.cs",
            concat!(
                "#pragma warning disable // TODO 123\n",
                "#pragma warning disable CS0168 // TODO 123\n",
                "#pragma warning disable // legacy generated protobuf code cannot change\n",
                "class Pragma {}\n",
            ),
        ),
        SourceFile::new(
            "src/waivers.go",
            concat!(
                "package p\n",
                "//nolint -- see https://example.com/issue/42 for details\nfunc ok() {}\n",
                "/*\n * nolint\n */\nfunc bad1() {}\n",
                "// note //nolint\nfunc bad2() {}\n",
            ),
        ),
        SourceFile::new(
            "src/waivers.ts",
            concat!(
                "// Third-party library ships broken d.ts declarations for this overload\n// @ts-ignore\nexport const ok1 = call();\n",
                "// eslint-disable-next-line eqeqeq\nexport const ok2 = a == b;\n",
                "// @ts-ignore\nexport const bad1 = call();\n",
                "const bad2 = 1; // eslint-disable-line\n",
            ),
        ),
        SourceFile::new(
            "src/waivers.py",
            "a = 1  # NOQA: F401\nb = 2  # type: ignore  # dynamic payload from third party library\nc = 3  # NOQA\nd = 4  # type: ignore[arg-type]  # noqa\n",
        ),
    ];
    let findings = extract_gaming(&sources);
    assert_eq!(
        kind_path_lines(&findings, gaming::GamingKind::UnreasonedWaiver),
        vec![
            ("src/waivers.rs", 10),
            ("src/waivers.rs", 12),
            ("src/waivers.rs", 14),
            ("src/Codec.java", 6),
            ("src/Pragma.cs", 1),
            ("src/waivers.go", 5),
            ("src/waivers.go", 8),
            ("src/waivers.ts", 6),
            ("src/waivers.ts", 8),
            ("src/waivers.py", 3),
            ("src/waivers.py", 4),
        ],
        "{findings:#?}"
    );
}

#[test]
fn wrappers_and_fragmented_splits_handle_visibility_delegation_generics_and_languages() {
    let sources = vec![
        SourceFile::new(
            "src/clean.rs",
            concat!(
                "struct S { inner: Inner }\n",
                "impl S {\n",
                "    fn delegate(&self, x: i32) -> i32 { self.inner.process(x) }\n",
                "    fn m1(&self) -> i32 { 1 } fn m2(&self) -> i32 { 2 } fn m3(&self) -> i32 { 3 } fn m4(&self) -> i32 { 4 } fn m5(&self) -> i32 { 5 }\n",
                "}\n",
                "fn parse_cfg(raw: &str) -> Config { parse_typed::<Config>(raw) }\n",
                "fn multi_caller(x: i32) -> i32 { real_compute(x) }\n",
                "fn propagate(x: i32) -> Result<i32, E> { inner_fallible(x)? }\n",
                "pub(crate) fn crate_vis(x: i32) -> i32 { inner(x) }\n",
                "pub fn run(s: &S, raw: &str, x: i32) -> i32 { s.delegate(x) + parse_cfg(raw).v + multi_caller(x) + multi_caller(x + 1) + crate_vis(x) }\n",
            ),
        ),
        SourceFile::new(
            "src/wrappers.rs",
            concat!(
                "fn forward_mut(buf: &mut Vec<u8>) { write_real(buf); }\n",
                "pub(self) fn self_wrap(x: i32) -> i32 { inner(/* note */ (x)) }\n",
                "pub fn entry(buf: &mut Vec<u8>, x: i32) -> i32 {\n",
                "    fn nested_wrap(n: i32) -> i32 { real_work(n) }\n",
                "    forward_mut(buf); self_wrap(x) + nested_wrap(x)\n}\n",
                "#[cfg(test)] mod tests { use super::*; #[test] fn inflate() { self_wrap(1); self_wrap(2); } }\n",
            ),
        ),
        SourceFile::new(
            "src/pkg/mod.rs",
            "mod a; mod b;\nfn shared_mod(x: i32) -> i32 { real(x) }\n",
        ),
        SourceFile::new(
            "src/pkg/a.rs",
            "pub fn ua(x: i32) -> i32 { super::shared_mod(x) }\n",
        ),
        SourceFile::new(
            "src/pkg/b.rs",
            "pub fn ub(x: i32) -> i32 { super::shared_mod(x) }\n",
        ),
        SourceFile::new(
            "src/service.py",
            "def _typed_forward(uid: int, lim: int) -> int:\n    return compute_real(uid, lim)\ndef entry(uid: int, lim: int) -> int:\n    return _typed_forward(uid, lim)\n",
        ),
        SourceFile::new(
            "src/Worker.java",
            "class Worker {\n    public int run(int x, String raw) { return privateWrap(x) + parseCfg(raw).v(); }\n    private static int privateWrap(int x) { return realWork(x); }\n    private Config parseCfg(String raw) { return Json.<Config>parse(raw); }\n}\n",
        ),
        SourceFile::new(
            "src/Worker.cs",
            "class Worker {\n    public string Run(int x) => $\"{PrivateWrap(x)} {Fmt(x)} {Fmt(x + 1)}\";\n    private static int PrivateWrap(int x) => RealWork(x);\n    string Fmt(int x) => Render(x);\n}\n",
        ),
        SourceFile::new(
            "src/exports.ts",
            "function exported(x: number) { return work(x); }\nexport default { exported };\nfunction parseCfg(raw: string) { return parseJson<Config>(raw); }\nexport function run(raw: string) { return parseCfg(raw); }\n",
        ),
        SourceFile::new(
            "src/cjs.js",
            "function cjsHelper(x) { return realWork(x); }\nfunction entry(x) { return cjsHelper(x); }\nmodule.exports = { entry };\n",
        ),
    ];
    let findings = extract_gaming(&sources);
    assert!(
        findings.iter().all(|g| g.path != "src/clean.rs"),
        "{findings:#?}"
    );
    assert_eq!(
        wrappers_of(&findings),
        vec![
            ("src/wrappers.rs", "forward_mut"),
            ("src/wrappers.rs", "self_wrap"),
            ("src/wrappers.rs", "nested_wrap"),
            ("src/service.py", "_typed_forward"),
            ("src/Worker.java", "privateWrap"),
            ("src/Worker.cs", "PrivateWrap"),
            ("src/cjs.js", "cjsHelper"),
        ],
        "{findings:#?}"
    );
}

#[test]
fn rust_cfg_test_items_plan_gating_and_lenient_parse_fallback_work() {
    let test_rs = SourceFile::new(
        "src/cfg_items.rs",
        concat!(
            "#[cfg(test)] #[allow(dead_code)] fn helper() { let a = 1; let b = 2; let c = 3; let _ = fallible(); let _ = a + b + c; }\n",
            "#[allow(dead_code)] #[test] fn standalone() { let _ = fallible(); }\n",
            "#[tokio::test] async fn async_test() { let _ = fallible(); }\n",
            "#[allow(dead_code)] fn prod_bad() {}\n",
        ),
    );
    let findings = extract_gaming(&[test_rs]);
    assert_eq!(
        kind_path_lines(&findings, gaming::GamingKind::UnreasonedWaiver),
        vec![("src/cfg_items.rs", 4)],
        "{findings:#?}"
    );
    assert_eq!(
        count_of(&findings, "src/cfg_items.rs", gaming::GamingKind::LineGolf),
        0
    );
    assert_eq!(
        count_of(
            &findings,
            "src/cfg_items.rs",
            gaming::GamingKind::SilentSwallow
        ),
        0
    );

    let py = vec![SourceFile::new(
        "src/app.py",
        "import os\ndef run():\n    a = 1; b = 2  # noqa\n",
    )];
    let parsed = crate::index::parse_source_files(&py).unwrap();
    let arch_only = extract_workspace_facts(
        Path::new("."),
        &parsed,
        &[],
        &py,
        FactExtractionPlan {
            architecture: true,
            gaming: false,
        },
    );
    assert!(
        !arch_only.layer_facts.is_empty()
            && !arch_only.capability_ast.is_empty()
            && arch_only.gaming.is_empty()
    );
    let none = extract_workspace_facts(
        Path::new("."),
        &parsed,
        &[],
        &py,
        FactExtractionPlan {
            architecture: false,
            gaming: false,
        },
    );
    assert!(
        none.layer_facts.is_empty() && none.capability_ast.is_empty() && none.gaming.is_empty()
    );

    let broken = SourceFile::new(
        "src/broken.rs",
        "fn wrap(x: i32) -> i32 { real(x) }\npub fn entry(x: i32, m: &Map<&str, i32>) -> i32 { let _ = m.get(\"default_enabled\"); wrap(x) }\nfn bad( {\n",
    );
    let facts = extract_workspace_facts(
        Path::new("."),
        &[],
        &[],
        &[broken],
        FactExtractionPlan::all(),
    );
    assert!(facts.capability_ast.iter().any(|a| {
        a.scopes
            .iter()
            .any(|s| s.key_literals.iter().any(|k| k.value == "default_enabled"))
    }));
    assert_eq!(wrappers_of(&facts.gaming), vec![("src/broken.rs", "wrap")]);
}
