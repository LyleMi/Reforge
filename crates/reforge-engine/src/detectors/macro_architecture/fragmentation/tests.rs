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

#[test]
fn flags_rust_single_caller_parameter_bag_structs() {
    let sources = vec![SourceFile::new(
        "src/engine/worker.rs",
        r#"
struct AnalyzerInit<'a> {
    file: &'a str,
    index: &'a [usize],
    depth: usize,
}

fn build(init: AnalyzerInit<'_>) -> usize {
    init.file.len() + init.index.len() + init.depth
}

pub fn run(file: &str, index: &[usize]) -> usize {
    build(AnalyzerInit { file, index, depth: 1 })
}

struct OwnedBag {
    alpha: usize,
    beta: usize,
    gamma: usize,
    delta: usize,
}

fn consume(bag: OwnedBag) -> usize {
    bag.alpha + bag.beta + bag.gamma + bag.delta
}

pub fn entry() -> usize {
    consume(OwnedBag { alpha: 1, beta: 2, gamma: 3, delta: 4 })
}
"#,
    )];

    let parsed = parse_source_files(&sources).unwrap();
    let detections = detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default());
    assert_eq!(detections.len(), 2, "{detections:#?}");
    let names: BTreeSet<&str> = detections
        .iter()
        .filter_map(|d| match &d.subject {
            DetectedSubject::Symbol {
                declaration_kind,
                name,
                signature,
            } => {
                assert_eq!(declaration_kind, "type");
                assert_eq!(signature.as_deref(), Some("single_caller_param_bag"));
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(names, BTreeSet::from(["AnalyzerInit", "OwnedBag"]));
    assert!(detections.iter().all(|d| {
        d.kind == Rule::ArtificialFragmentation
            && d.metrics
                .iter()
                .any(|m| m.name == MetricId::TypeMemberCount)
    }));
}

#[test]
fn excludes_public_serde_impl_domain_and_test_structs() {
    let sources = vec![SourceFile::new(
        "src/engine/records.rs",
        r#"
pub struct PublicConfig<'a> {
    name: &'a str,
    root: &'a str,
    limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WirePayload<'a> {
    id: &'a str,
    kind: &'a str,
    body: &'a str,
}

struct CohesiveState<'a> {
    src: &'a str,
    pos: usize,
    len: usize,
}

impl CohesiveState<'_> {
    fn remaining(&self) -> usize {
        self.len.saturating_sub(self.pos)
    }
}

struct TraitBacked<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

impl std::fmt::Display for TraitBacked<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}{}", self.a, self.b, self.c)
    }
}

struct ReturnedRecord<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

struct CollectionItem<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

struct EmbeddedRecord<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

struct DomainOwner {
    owned: usize,
    embedded: EmbeddedRecord<'static>,
}

fn use_pub(c: PublicConfig<'_>) -> usize { c.limit }
fn use_wire(w: WirePayload<'_>) -> usize { w.id.len() }
fn use_state(s: &CohesiveState<'_>) -> usize { s.remaining() }
fn use_trait(t: &TraitBacked<'_>) -> String { t.to_string() }
fn make_ret<'a>(a: &'a str) -> ReturnedRecord<'a> { ReturnedRecord { a, b: a, c: a } }
fn use_ret(r: &ReturnedRecord<'_>) -> usize { r.a.len() }
fn use_vec(items: Vec<CollectionItem<'_>>) -> usize { items.len() }
fn use_emb(e: &EmbeddedRecord<'_>) -> usize { e.a.len() }

pub fn driver() -> usize {
    let r = make_ret("x");
    let _o = DomainOwner { owned: 1, embedded: EmbeddedRecord { a: "a", b: "b", c: "c" } };
    use_pub(PublicConfig { name: "n", root: "r", limit: 1 })
        + use_wire(WirePayload { id: "1", kind: "k", body: "b" })
        + use_state(&CohesiveState { src: "s", pos: 0, len: 1 })
        + use_trait(&TraitBacked { a: "a", b: "b", c: "c" }).len()
        + use_ret(&r)
        + use_vec(vec![CollectionItem { a: "a", b: "b", c: "c" }])
        + use_emb(&EmbeddedRecord { a: "a", b: "b", c: "c" })
}

#[cfg(test)]
mod tests {
    struct TestBag<'a> { a: &'a str, b: &'a str, c: &'a str }
    fn helper(bag: TestBag<'_>) -> usize { bag.a.len() }
    fn run_test() -> usize { helper(TestBag { a: "1", b: "2", c: "3" }) }
}
"#,
    )];

    let parsed = parse_source_files(&sources).unwrap();
    let detections = detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default());
    assert!(detections.is_empty(), "{detections:#?}");
}

#[test]
fn detects_typescript_go_and_python_param_bags() {
    let sources = vec![
        SourceFile::new(
            "src/ts/worker.ts",
            r#"
interface CheckOpts {
  root: string;
  limit: number;
  strict: boolean;
}
function runCheck(opts: CheckOpts): number {
  return opts.limit;
}
export function main(): number {
  const opts: CheckOpts = { root: ".", limit: 5, strict: true };
  return runCheck(opts);
}
"#,
        ),
        SourceFile::new(
            "src/go/worker.go",
            r#"
package worker

type checkArgs struct {
	root   string
	limit  int
	strict bool
}

func runCheck(a checkArgs) int {
	return a.limit
}

func Main() int {
	return runCheck(checkArgs{root: ".", limit: 5, strict: true})
}
"#,
        ),
        SourceFile::new(
            "src/py/worker.py",
            r#"
from dataclasses import dataclass

@dataclass
class _CheckArgs:
    root: str
    limit: int
    strict: bool

def _run_check(args: _CheckArgs) -> int:
    return args.limit

def main() -> int:
    return _run_check(_CheckArgs(root=".", limit=5, strict=True))
"#,
        ),
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let detections = detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default());
    let names: BTreeSet<&str> = detections
        .iter()
        .filter_map(|d| match &d.subject {
            DetectedSubject::Symbol { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["CheckOpts", "checkArgs", "_CheckArgs"])
    );
}

#[test]
fn flags_rust_super_glob_and_split_impl_shred_clusters() {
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
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/engine/mod.rs", "src/engine/alpha.rs"),
        ("src/engine/mod.rs", "src/engine/beta.rs"),
        ("src/engine/mod.rs", "src/engine/gamma.rs"),
        ("src/engine/alpha.rs", "src/engine/mod.rs"),
        ("src/engine/beta.rs", "src/engine/mod.rs"),
        ("src/engine/gamma.rs", "src/engine/mod.rs"),
    ]);

    let detections = detect(Path::new("."), &parsed, &dep_graph);
    assert_eq!(detections.len(), 1, "{detections:#?}");
    let det = &detections[0];
    assert_eq!(det.kind, Rule::ArtificialFragmentation);
    assert_eq!(det.subject, DetectedSubject::Group);
    assert_eq!(det.path, "src/engine/mod.rs");
    assert_eq!(det.related_locations.len(), 4);
    assert!(
        det.metrics
            .iter()
            .any(|m| m.name == MetricId::FragmentedClusterCouplingPercent && m.value == 100)
    );
    assert!(
        det.metrics
            .iter()
            .any(|m| m.name == MetricId::GroupSize && m.value == 3)
    );
}

#[test]
fn does_not_flag_independent_rule_modules_or_externally_imported_siblings() {
    let sources = vec![
        SourceFile::new(
            "src/rules/mod.rs",
            "mod rule_a;\nmod rule_b;\nmod rule_c;\npub fn run() -> usize { rule_a::check() + rule_b::check() + rule_c::check() }\n",
        ),
        SourceFile::new(
            "src/rules/rule_a.rs",
            "pub(super) fn check() -> usize { 1 }\n",
        ),
        SourceFile::new(
            "src/rules/rule_b.rs",
            "pub(super) fn check() -> usize { 2 }\n",
        ),
        SourceFile::new(
            "src/rules/rule_c.rs",
            "pub(super) fn check() -> usize { 3 }\n",
        ),
        SourceFile::new(
            "src/external/caller.rs",
            "use crate::shared::one;\npub fn ext() -> usize { one::a() }\n",
        ),
        SourceFile::new("src/shared.rs", "pub mod one;\nmod two;\nmod three;\n"),
        SourceFile::new(
            "src/shared/one.rs",
            "use super::*;\npub(super) fn a() -> usize { 1 }\npub(super) fn a2() -> usize { 2 }\n",
        ),
        SourceFile::new(
            "src/shared/two.rs",
            "use super::*;\npub(super) fn b() -> usize { 1 }\npub(super) fn b2() -> usize { 2 }\n",
        ),
        SourceFile::new(
            "src/shared/three.rs",
            "use super::*;\npub(super) fn c() -> usize { 1 }\npub(super) fn c2() -> usize { 2 }\n",
        ),
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/rules/mod.rs", "src/rules/rule_a.rs"),
        ("src/rules/mod.rs", "src/rules/rule_b.rs"),
        ("src/rules/mod.rs", "src/rules/rule_c.rs"),
        ("src/shared.rs", "src/shared/one.rs"),
        ("src/shared.rs", "src/shared/two.rs"),
        ("src/shared.rs", "src/shared/three.rs"),
        ("src/external/caller.rs", "src/shared/one.rs"),
    ]);

    let detections = detect(Path::new("."), &parsed, &dep_graph);
    assert!(detections.is_empty(), "{detections:#?}");
}

#[test]
fn detects_typescript_mutual_parent_shred_cluster() {
    let sources = vec![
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
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/pipeline/index.ts", "src/pipeline/a.ts"),
        ("src/pipeline/index.ts", "src/pipeline/b.ts"),
        ("src/pipeline/index.ts", "src/pipeline/c.ts"),
        ("src/pipeline/a.ts", "src/pipeline/index.ts"),
        ("src/pipeline/b.ts", "src/pipeline/index.ts"),
        ("src/pipeline/c.ts", "src/pipeline/index.ts"),
    ]);

    let detections = detect(Path::new("."), &parsed, &dep_graph);
    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert_eq!(detections[0].path, "src/pipeline/index.ts");
    assert_eq!(detections[0].subject, DetectedSubject::Group);
}

#[test]
fn treats_rust_index_rs_as_sibling_and_ignores_test_fan_in() {
    let sources = vec![
        SourceFile::new(
            "src/similarity.rs",
            "mod comparison;\nmod extraction;\nmod index;\npub fn run() -> usize { comparison::a() + extraction::b() + index::c() }\n",
        ),
        SourceFile::new(
            "src/similarity/comparison.rs",
            "use super::*;\npub(super) fn a() -> usize { 1 }\npub(super) fn a2() -> usize { 2 }\n",
        ),
        SourceFile::new(
            "src/similarity/extraction.rs",
            "pub(super) fn b() -> usize { 1 }\npub(super) fn b2() -> usize { 2 }\n",
        ),
        SourceFile::new(
            "src/similarity/index.rs",
            "use super::*;\npub(super) fn c() -> usize { 1 }\npub(super) fn c2() -> usize { 2 }\n",
        ),
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let dep_graph = dep_graph_from_edges(&[
        ("src/similarity.rs", "src/similarity/comparison.rs"),
        ("src/similarity.rs", "src/similarity/extraction.rs"),
        ("src/similarity.rs", "src/similarity/index.rs"),
        ("src/similarity/index_tests.rs", "src/similarity/index.rs"),
    ]);

    let detections = detect(Path::new("."), &parsed, &dep_graph);
    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert_eq!(detections[0].path, "src/similarity.rs");
    assert_eq!(detections[0].related_locations.len(), 4);
}

#[test]
fn excludes_multi_callee_local_accumulator_structs() {
    let sources = vec![SourceFile::new(
        "src/acc.rs",
        r#"
struct Accumulator<'a> {
    src: &'a str,
    count: usize,
    flag: bool,
}

fn f1(a: &mut Accumulator<'_>) { a.count += 1; }
fn f2(a: &mut Accumulator<'_>) { a.count += 2; }
fn f3(a: &mut Accumulator<'_>) { a.count += 3; }
fn f4(a: &mut Accumulator<'_>) { a.count += 4; }
fn f5(a: &mut Accumulator<'_>) { a.count += 5; }

pub fn run(src: &str) -> usize {
    let mut acc = Accumulator { src, count: 0, flag: false };
    f1(&mut acc); f2(&mut acc); f3(&mut acc); f4(&mut acc); f5(&mut acc);
    acc.count
}
"#,
    )];

    let parsed = parse_source_files(&sources).unwrap();
    let detections = detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default());
    assert!(detections.is_empty(), "{detections:#?}");
}

#[test]
fn excludes_documented_serde_struct_and_keeps_same_name_bags_scoped_by_visibility() {
    let sources = vec![
        SourceFile::new(
            "src/a/mod.rs",
            r#"
#[derive(Debug, Serialize)]
/// Wire representation documented between derive and struct.
struct DocumentedWire<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

fn use_wire(w: DocumentedWire<'_>) -> usize { w.a.len() }

struct SharedName<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

fn consume_a(s: SharedName<'_>) -> usize { s.a.len() }

pub fn run_a() -> usize {
    use_wire(DocumentedWire { a: "1", b: "2", c: "3" })
        + consume_a(SharedName { a: "1", b: "2", c: "3" })
}
"#,
        ),
        SourceFile::new(
            "src/b/mod.rs",
            r#"
struct SharedName<'a> {
    a: &'a str,
    b: &'a str,
    c: &'a str,
}

fn consume_b(s: SharedName<'_>) -> usize { s.a.len() }

pub fn run_b() -> usize {
    consume_b(SharedName { a: "1", b: "2", c: "3" })
}
"#,
        ),
    ];

    let parsed = parse_source_files(&sources).unwrap();
    let detections = detect(Path::new("."), &parsed, &DependencyGraphSnapshot::default());
    let paths_and_names: BTreeSet<(&str, &str)> = detections
        .iter()
        .filter_map(|d| match &d.subject {
            DetectedSubject::Symbol { name, .. } => Some((d.path.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        paths_and_names,
        BTreeSet::from([
            ("src/a/mod.rs", "SharedName"),
            ("src/b/mod.rs", "SharedName"),
        ]),
        "{detections:#?}"
    );
}
