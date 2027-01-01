use std::collections::BTreeSet;

use super::*;
use crate::index::{SourceFile, parse_source_files};
use crate::model::{DependencyGraphEdge, DependencyGraphNode, DetectedSubject, MetricId, Rule};

fn dep_graph_from_edges(edges: &[(&str, &str)]) -> DependencyGraphSnapshot {
    let mut nodes_set = BTreeSet::new();
    let mut graph_edges = Vec::new();
    for &(from, to) in edges {
        nodes_set.insert(from.to_string());
        nodes_set.insert(to.to_string());
        graph_edges.push(DependencyGraphEdge {
            from: from.to_string(),
            to: to.to_string(),
        });
    }
    let nodes = nodes_set
        .into_iter()
        .map(|path| DependencyGraphNode {
            fan_in: graph_edges.iter().filter(|e| e.to == path).count(),
            fan_out: graph_edges.iter().filter(|e| e.from == path).count(),
            path,
        })
        .collect();
    DependencyGraphSnapshot {
        nodes,
        edges: graph_edges,
    }
}

fn symbol_names(detections: &[DetectedEvidence]) -> BTreeSet<&str> {
    detections
        .iter()
        .filter_map(|d| match &d.subject {
            DetectedSubject::Symbol { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect()
}

fn run_param_bags(sources: &[SourceFile]) -> Vec<DetectedEvidence> {
    let parsed = parse_source_files(sources).unwrap();
    detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default())
}

#[test]
fn flags_rust_param_bags_and_excludes_wire_impl_returned_container_embedded_and_tests() {
    let sources = vec![SourceFile::new(
        "src/engine/worker.rs",
        r#"
struct AnalyzerInit<'a> { file: &'a str, index: &'a [usize], depth: usize }
fn build(init: AnalyzerInit<'_>) -> usize { init.file.len() + init.index.len() + init.depth }
struct OwnedBag { alpha: usize, beta: usize, gamma: usize, delta: usize }
fn consume(bag: OwnedBag) -> usize { bag.alpha + bag.beta + bag.gamma + bag.delta }
struct EmptyImplBag<'a> { a: &'a str, b: &'a str, c: &'a str }
impl EmptyImplBag<'_> { /* empty */ }
fn use_empty(x: EmptyImplBag<'_>) -> usize { x.a.len() }

pub struct PublicCfg<'a> { a: &'a str, b: &'a str, c: &'a str }
#[derive(Debug, Serialize)]
/// doc between derive and struct
struct WirePayload<'a> { a: &'a str, b: &'a str, c: &'a str }
struct WithImpl<'a> { a: &'a str, b: &'a str, c: &'a str }
impl WithImpl<'_> { fn len(&self) -> usize { self.a.len() } }
trait Marker {}
struct MarkerBag<'a> { a: &'a str, b: &'a str, c: &'a str }
impl Marker for MarkerBag<'_> {}
struct ReturnedBag<'a> { a: &'a str, b: &'a str, c: &'a str }
struct VecItem<'a> { a: &'a str, b: &'a str, c: &'a str }
struct Embedded<'a> { a: &'a str, b: &'a str, c: &'a str }
struct Owner { emb: Embedded<'static> }

fn use_pub(c: PublicCfg<'_>) -> usize { c.a.len() }
fn use_wire(w: WirePayload<'_>) -> usize { w.a.len() }
fn use_marker(m: MarkerBag<'_>) -> usize { m.a.len() }
fn make_ret<'a>(a: &'a str) -> ReturnedBag<'a> { ReturnedBag { a, b: a, c: a } }
fn use_ret(r: &ReturnedBag<'_>) -> usize { r.a.len() }
fn use_vec(xs: Vec<VecItem<'_>>) -> usize { xs.len() }
fn use_emb(e: &Embedded<'_>) -> usize { e.a.len() }

pub fn run(file: &str, index: &[usize]) -> usize {
    let r = make_ret("x");
    let _o = Owner { emb: Embedded { a: "a", b: "b", c: "c" } };
    build(AnalyzerInit { file, index, depth: 1 })
        + consume(OwnedBag { alpha: 1, beta: 2, gamma: 3, delta: 4 })
        + use_empty(EmptyImplBag { a: "a", b: "b", c: "c" })
        + use_pub(PublicCfg { a: "a", b: "b", c: "c" })
        + use_wire(WirePayload { a: "a", b: "b", c: "c" })
        + WithImpl { a: "a", b: "b", c: "c" }.len()
        + use_marker(MarkerBag { a: "a", b: "b", c: "c" })
        + use_ret(&r)
        + use_vec(vec![VecItem { a: "a", b: "b", c: "c" }])
        + use_emb(&Embedded { a: "a", b: "b", c: "c" })
}

#[cfg(test)]
mod tests {
    struct TestBag<'a> { a: &'a str, b: &'a str, c: &'a str }
    fn h(b: TestBag<'_>) -> usize { b.a.len() }
    fn t() -> usize { h(TestBag { a: "1", b: "2", c: "3" }) }
}
"#,
    )];

    let detections = run_param_bags(&sources);
    assert_eq!(
        symbol_names(&detections),
        BTreeSet::from(["AnalyzerInit", "OwnedBag", "EmptyImplBag"]),
        "{detections:#?}"
    );
    assert!(detections.iter().all(|d| {
        d.kind == Rule::ArtificialFragmentation
            && matches!(
                &d.subject,
                DetectedSubject::Symbol { declaration_kind, signature, .. }
                    if declaration_kind == "type" && signature.as_deref() == Some("single_caller_param_bag")
            )
            && d.metrics.iter().any(|m| m.name == MetricId::TypeMemberCount)
    }));
}

#[test]
fn detects_multi_lang_param_bags_with_visibility_casts_ctors_and_embedded_exclusions() {
    let sources = vec![
        SourceFile::new(
            "src/ts/worker.ts",
            concat!(
                "interface LocalOpts { a: string; b: number; c: boolean; }\n",
                "interface CastBag { a: string; b: number; c: boolean; }\n",
                "interface ExportedOpts { a: string; b: number; c: boolean; }\n",
                "class Svc { private runMethod(o: LocalOpts): number { return o.b; } go(): number { return this.runMethod({ a: 'x', b: 1, c: true }); } }\n",
                "function useCast(c: CastBag): number { return c.b; }\n",
                "function useExp(e: ExportedOpts): number { return e.b; }\n",
                "export function main(): number { return useCast({ a: 'x', b: 1, c: true } as CastBag) + useExp({ a: 'x', b: 1, c: true }); }\n",
                "export type { ExportedOpts };\n",
            ),
        ),
        SourceFile::new(
            "src/ts/other.ts",
            "export function make(): LocalOpts { return { a: '', b: 0, c: false }; }\n",
        ),
        SourceFile::new(
            "pkg/types.go",
            "package pkg\ntype sharedArgs struct { a, b, c int }\nfunc use(x sharedArgs) int { return x.a }\nfunc entry() int { return use(sharedArgs{a: 1, b: 2, c: 3}) }\n",
        ),
        SourceFile::new(
            "pkg/runner.go",
            "package pkg\nfunc makeShared() sharedArgs { return sharedArgs{a: 1, b: 2, c: 3} }\n",
        ),
        SourceFile::new(
            "solo/g.go",
            "package solo\ntype groupedBag struct { a, b, c int }\nfunc use(x groupedBag) int { return x.a }\nfunc entry() int { return use(groupedBag{a: 1, b: 2, c: 3}) }\n",
        ),
        SourceFile::new(
            "src/py/worker.py",
            concat!(
                "from dataclasses import dataclass\n",
                "@dataclass\nclass _PyBag:\n    a: str\n    b: int\n    c: bool\n",
                "@dataclass\nclass _EmbBag:\n    a: str\n    b: int\n    c: bool\n",
                "class Owner:\n    item: _EmbBag\n",
                "def _use(x: _PyBag) -> int: return x.b\n",
                "def _use_e(x: _EmbBag) -> int: return x.b\n",
                "def main() -> int: return _use(_PyBag(a='x', b=1, c=True)) + _use_e(_EmbBag(a='x', b=1, c=True))\n",
            ),
        ),
        SourceFile::new(
            "src/Cases.java",
            concat!(
                "class Cases {\n",
                "    private record JavaCtorBag<T>(T a, T b, T c) {}\n",
                "    static class Consumer { Consumer(JavaCtorBag<String> bag) {} }\n",
                "    private record JavaEmbBag(int a, int b, int c) {}\n",
                "    private JavaEmbBag stored;\n",
                "    void useEmb(JavaEmbBag e) {}\n",
                "    void run() { new Consumer(new JavaCtorBag<String>(\"a\", \"b\", \"c\")); useEmb(new JavaEmbBag(1, 2, 3)); }\n",
                "}\n",
            ),
        ),
        SourceFile::new(
            "src/Cases.cs",
            concat!(
                "class Host {\n",
                "    [DataContract] private record WireBag(string A, string B, string C);\n",
                "    private record PropBag(string A, string B, string C);\n",
                "    private PropBag Stored { get; set; }\n",
                "    record NestedBag<T>(T A, T B, T C);\n",
                "    int Use(NestedBag<string> b) => 1;\n",
                "    void UseW(WireBag w) {} void UseP(PropBag p) {}\n",
                "    int Run() { UseW(new WireBag(\"a\",\"b\",\"c\")); UseP(new PropBag(\"a\",\"b\",\"c\")); return Use(new NestedBag<string>(\"a\",\"b\",\"c\")); }\n",
                "}\n",
                "internal record InternalBag(int A, int B, int C);\n",
                "class H2 { int Use(InternalBag b) => b.A; int Run() => Use(new InternalBag(1, 2, 3)); }\n",
            ),
        ),
        SourceFile::new(
            "src/Other.cs",
            "class Other { InternalBag Make() => new InternalBag(1, 2, 3); }\n",
        ),
    ];

    assert_eq!(
        symbol_names(&run_param_bags(&sources)),
        BTreeSet::from([
            "LocalOpts",
            "CastBag",
            "groupedBag",
            "_PyBag",
            "JavaCtorBag",
            "NestedBag"
        ]),
    );
}

#[test]
fn flags_rust_and_ts_shred_clusters_and_handles_pub_in_and_index_rs() {
    let sources = vec![
        SourceFile::new(
            "src/engine/mod.rs",
            "mod alpha;\nmod beta;\nmod gamma;\nstruct Engine { x: usize }\npub fn run() -> usize { let e = Engine { x: 1 }; e.a() + e.b() + e.c() }\n",
        ),
        SourceFile::new(
            "src/engine/alpha.rs",
            "use super::*;\nimpl Engine { pub(super) fn a(&self) -> usize { self.x } }\n",
        ),
        SourceFile::new(
            "src/engine/beta.rs",
            "use super::*;\nimpl Engine { pub(super) fn b(&self) -> usize { self.x + 1 } }\n",
        ),
        SourceFile::new(
            "src/engine/gamma.rs",
            "use super::*;\nimpl Engine { pub(super) fn c(&self) -> usize { self.x + 2 } }\n",
        ),
        SourceFile::new("src/pipeline.rs", "pub fn unrelated() {}\n"),
        SourceFile::new(
            "src/pipeline/index.ts",
            "import { a } from './a';\nimport { b } from './b';\nimport { c } from './c';\nexport const state = 1;\nexport function run() { return a() + b() + c(); }\n",
        ),
        SourceFile::new(
            "src/pipeline/a.ts",
            "import { state } from './index';\nexport function a() { return state + 1; }\n",
        ),
        SourceFile::new(
            "src/pipeline/b.ts",
            "import { state } from './index';\nexport function b() { return state + 2; }\n",
        ),
        SourceFile::new(
            "src/pipeline/c.ts",
            "import { state } from './index';\nexport function c() { return state + 3; }\n",
        ),
        SourceFile::new(
            "src/commented/mod.rs",
            "mod a;\nmod b;\nmod index;\npub fn run() {}\n",
        ),
        SourceFile::new(
            "src/commented/a.rs",
            "use super::/* note */*;\npub(in crate::commented) fn a1() {}\npub(in crate::commented) fn a2() {}\n",
        ),
        SourceFile::new(
            "src/commented/b.rs",
            "pub(in crate::commented) fn b1() {}\npub(in crate::commented) fn b2() {}\n",
        ),
        SourceFile::new(
            "src/commented/index.rs",
            "use super::*;\npub(in crate::commented) fn c1() {}\npub(in crate::commented) fn c2() {}\n",
        ),
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/engine/mod.rs", "src/engine/alpha.rs"),
        ("src/engine/mod.rs", "src/engine/beta.rs"),
        ("src/engine/mod.rs", "src/engine/gamma.rs"),
        ("src/engine/alpha.rs", "src/engine/mod.rs"),
        ("src/engine/beta.rs", "src/engine/mod.rs"),
        ("src/engine/gamma.rs", "src/engine/mod.rs"),
        ("src/pipeline/index.ts", "src/pipeline/a.ts"),
        ("src/pipeline/index.ts", "src/pipeline/b.ts"),
        ("src/pipeline/index.ts", "src/pipeline/c.ts"),
        ("src/pipeline/a.ts", "src/pipeline/index.ts"),
        ("src/pipeline/b.ts", "src/pipeline/index.ts"),
        ("src/pipeline/c.ts", "src/pipeline/index.ts"),
        ("src/commented/mod.rs", "src/commented/a.rs"),
        ("src/commented/mod.rs", "src/commented/b.rs"),
        ("src/commented/mod.rs", "src/commented/index.rs"),
        ("src/commented/index_tests.rs", "src/commented/index.rs"),
    ]);

    let detections = detect(Path::new("."), &parsed, &dep_graph);
    let paths: BTreeSet<&str> = detections.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        BTreeSet::from([
            "src/engine/mod.rs",
            "src/pipeline/index.ts",
            "src/commented/mod.rs"
        ]),
        "{detections:#?}"
    );
    let engine = detections
        .iter()
        .find(|d| d.path == "src/engine/mod.rs")
        .unwrap();
    assert_eq!(engine.subject, DetectedSubject::Group);
    assert!(
        engine
            .metrics
            .iter()
            .any(|m| m.name == MetricId::FragmentedClusterCouplingPercent && m.value == 100)
    );
    let commented = detections
        .iter()
        .find(|d| d.path == "src/commented/mod.rs")
        .unwrap();
    assert!(
        commented
            .related_locations
            .iter()
            .filter_map(|l| l.name.as_deref())
            .filter(|n| n.starts_with("shredded sibling"))
            .all(|l| l.contains("pub(in ...)"))
    );
}

#[test]
fn shred_clusters_exclude_independent_pub_self_local_impls_and_cargo_src_root() {
    let sources = vec![
        SourceFile::new(
            "src/rules/mod.rs",
            "mod a;\nmod b;\nmod c;\npub fn run() {}\n",
        ),
        SourceFile::new("src/rules/a.rs", "pub(super) fn check() -> usize { 1 }\n"),
        SourceFile::new("src/rules/b.rs", "pub(super) fn check() -> usize { 2 }\n"),
        SourceFile::new("src/rules/c.rs", "pub(super) fn check() -> usize { 3 }\n"),
        SourceFile::new("src/self_only/mod.rs", "mod a;\nmod b;\nmod c;\n"),
        SourceFile::new(
            "src/self_only/a.rs",
            "pub(self) fn a1() {}\npub(self) fn a2() {}\n",
        ),
        SourceFile::new(
            "src/self_only/b.rs",
            "pub(self) fn b1() {}\npub(self) fn b2() {}\n",
        ),
        SourceFile::new(
            "src/self_only/c.rs",
            "pub(self) fn c1() {}\npub(self) fn c2() {}\n",
        ),
        SourceFile::new("src/local/mod.rs", "mod a;\nmod b;\nmod c;\n"),
        SourceFile::new(
            "src/local/a.rs",
            "struct S; impl S { fn f(&self) {} }\npub(super) fn a1() {}\npub(super) fn a2() {}\n",
        ),
        SourceFile::new(
            "src/local/b.rs",
            "struct S; impl S { fn f(&self) {} }\npub(super) fn b1() {}\npub(super) fn b2() {}\n",
        ),
        SourceFile::new(
            "src/local/c.rs",
            "struct S; impl S { fn f(&self) {} }\npub(super) fn c1() {}\npub(super) fn c2() {}\n",
        ),
        SourceFile::new(
            "crates/sub/src/lib.rs",
            "mod a;\nmod b;\nmod c;\nstruct Root { x: usize }\n",
        ),
        SourceFile::new(
            "crates/sub/src/a.rs",
            "use super::*;\nimpl Root { pub(super) fn a(&self) -> usize { self.x } }\n",
        ),
        SourceFile::new(
            "crates/sub/src/b.rs",
            "use super::*;\nimpl Root { pub(super) fn b(&self) -> usize { self.x } }\n",
        ),
        SourceFile::new(
            "crates/sub/src/c.rs",
            "use super::*;\nimpl Root { pub(super) fn c(&self) -> usize { self.x } }\n",
        ),
    ];
    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/rules/mod.rs", "src/rules/a.rs"),
        ("src/rules/mod.rs", "src/rules/b.rs"),
        ("src/rules/mod.rs", "src/rules/c.rs"),
        ("src/self_only/mod.rs", "src/self_only/a.rs"),
        ("src/self_only/mod.rs", "src/self_only/b.rs"),
        ("src/self_only/mod.rs", "src/self_only/c.rs"),
        ("src/self_only/a.rs", "src/self_only/b.rs"),
        ("src/self_only/b.rs", "src/self_only/c.rs"),
        ("src/self_only/c.rs", "src/self_only/a.rs"),
    ]);
    assert!(detect(Path::new("."), &parsed, &dep_graph).is_empty());
}

#[test]
fn macro_file_filter_uses_relative_path_when_root_contains_tests_segment() {
    let root = std::env::temp_dir().join("tests").join("workspace");
    let worker_path = root.join("src").join("worker.rs");
    let sources = vec![SourceFile::new(
        &worker_path.to_string_lossy(),
        "struct LocalBag<'a> { a: &'a str, b: &'a str, c: &'a str }\nfn consume(b: LocalBag<'_>) -> usize { b.a.len() }\npub fn run(a: &str) -> usize { consume(LocalBag { a, b: a, c: a }) }\n",
    )];
    let parsed = parse_source_files(&sources).unwrap();
    assert_eq!(
        detect(&root, &parsed, &DependencyGraphSnapshot::default()).len(),
        1
    );
}
