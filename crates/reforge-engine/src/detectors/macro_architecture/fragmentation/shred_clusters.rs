use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tree_sitter::Node;

use crate::evidence_analysis::{DetectedEvidenceInput, related_location};
use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageFamily, expand_rust_use_argument};
use crate::model::{
    DependencyGraphSnapshot, DetectedEvidence, DetectedMeasurement, MetricId, PERCENT_SCALE, Rule,
    UNIT_FILES,
};
use crate::pathing::{is_dir_or_ancestor, is_rust_crate_root_file, parent_dir, relative_path};

use super::super::ast_helpers::FileAst;
use super::{ResolvedRustVisibility, resolve_rust_item_visibility};

const MIN_SHRED_SIBLINGS: usize = 3;
const MIN_CLUSTER_COUPLING_PERCENT: usize = 75;
const MIN_SPLIT_IMPL_FILES: usize = 3;
const MIN_SUPER_GLOB_FILES: usize = 2;
const MAX_SHRED_MEDIAN_LOC: usize = 450;

type EdgeMap = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Default)]
struct RustVisibilityCounts {
    public: usize,
    crate_visible: usize,
    super_visible: usize,
    scoped_restricted: usize,
}

#[derive(Debug, Default)]
struct FileSignals {
    family: Option<LanguageFamily>,
    line_count: usize,
    visibility: RustVisibilityCounts,
    has_super_glob: bool,
    defined_types: BTreeSet<String>,
    inherent_impls: BTreeSet<String>,
}

#[derive(Default)]
struct ClusterStats {
    shredded: Vec<(String, String)>,
    super_glob_files: usize,
    split_impl_counts: BTreeMap<String, usize>,
    sibling_edges: usize,
    parent_back_edges: usize,
    non_rust_count: usize,
    line_counts: Vec<usize>,
}

impl ClusterStats {
    fn structural_proof(&mut self) -> Option<String> {
        if self.line_counts.is_empty() {
            return None;
        }
        self.line_counts.sort_unstable();
        let median_loc = self.line_counts[self.line_counts.len() / 2];

        if let Some((type_name, count)) = self
            .split_impl_counts
            .iter()
            .filter(|(_, count)| **count >= MIN_SPLIT_IMPL_FILES)
            .max_by(|left, right| left.1.cmp(right.1).then_with(|| right.0.cmp(left.0)))
        {
            return Some(format!(
                "split `impl {type_name}` across {count} sibling files"
            ));
        }
        if self.super_glob_files >= MIN_SUPER_GLOB_FILES {
            return Some(format!(
                "{} siblings use `use super::*`",
                self.super_glob_files
            ));
        }
        if median_loc >= MAX_SHRED_MEDIAN_LOC {
            return None;
        }
        if self.sibling_edges >= 2
            && self.sibling_edges + self.super_glob_files >= self.shredded.len()
        {
            Some(format!(
                "{} internal sibling cross-imports (median {median_loc} LOC)",
                self.sibling_edges
            ))
        } else if self.non_rust_count == self.line_counts.len() && self.parent_back_edges >= 2 {
            Some(format!(
                "{} siblings circularly import parent (median {median_loc} LOC)",
                self.parent_back_edges
            ))
        } else {
            None
        }
    }
}

pub(super) fn detect(
    root: &Path,
    eligible: &[(String, &ParsedSourceFile)],
    known_paths: &BTreeSet<&str>,
    rust_crate_roots: &BTreeMap<&str, String>,
    dep_graph: &DependencyGraphSnapshot,
) -> Vec<DetectedEvidence> {
    let mut outgoing = EdgeMap::new();
    let mut incoming = EdgeMap::new();
    for edge in &dep_graph.edges {
        let from = relative_path(root, &edge.from);
        let to = relative_path(root, &edge.to);
        if from != to {
            outgoing.entry(from.clone()).or_default().insert(to.clone());
            incoming.entry(to).or_default().insert(from);
        }
    }

    let mut signals_by_path: BTreeMap<String, FileSignals> = BTreeMap::new();
    let mut files_by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, file) in eligible {
        let dir = parent_dir(path).to_string();
        let crate_root = rust_crate_roots
            .get(path.as_str())
            .map_or("", String::as_str);
        signals_by_path.insert(
            path.clone(),
            extract_file_signals(path, file, &dir, crate_root, known_paths),
        );
        files_by_dir.entry(dir).or_default().push(path.clone());
    }
    for files in files_by_dir.values_mut() {
        files.sort();
    }

    let mut detections = Vec::new();
    for (dir, files) in &files_by_dir {
        if dir == "." || is_cargo_src_root(dir, files) {
            continue;
        }
        let Some(parent_path) = select_parent_path(dir, files, &signals_by_path) else {
            continue;
        };
        let children: Vec<String> = files
            .iter()
            .filter(|path| path.as_str() != parent_path && !is_parent_basename(path))
            .cloned()
            .collect();
        if children.len() >= MIN_SHRED_SIBLINGS
            && let Some(evidence) = evaluate_directory_cluster(
                dir,
                &parent_path,
                &children,
                &signals_by_path,
                &outgoing,
                &incoming,
            )
        {
            detections.push(evidence);
        }
    }
    detections
}

fn is_cargo_src_root(dir: &str, files: &[String]) -> bool {
    (dir == "src" || dir.ends_with("/src"))
        && files.iter().any(|path| {
            let base = path.rsplit('/').next().unwrap_or(path);
            is_rust_crate_root_file(base)
        })
}

fn select_parent_path(
    dir: &str,
    sorted_files: &[String],
    signals_by_path: &BTreeMap<String, FileSignals>,
) -> Option<String> {
    let has_rust_children = sorted_files.iter().any(|path| {
        !is_parent_basename(path)
            && signals_by_path
                .get(path)
                .is_some_and(|sig| sig.family == Some(LanguageFamily::Rust))
    });
    if has_rust_children {
        let sibling_parent = format!("{dir}.rs");
        if signals_by_path.contains_key(&sibling_parent) {
            return Some(sibling_parent);
        }
    }
    sorted_files
        .iter()
        .filter(|path| {
            let is_rust = path.ends_with(".rs");
            has_rust_children || !is_rust
        })
        .filter_map(|path| parent_basename_rank(path).map(|rank| (rank, path)))
        .min_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(right.1)))
        .map(|(_, path)| path.clone())
}

fn evaluate_directory_cluster(
    dir: &str,
    parent_path: &str,
    children: &[String],
    signals_by_path: &BTreeMap<String, FileSignals>,
    outgoing: &EdgeMap,
    incoming: &EdgeMap,
) -> Option<DetectedEvidence> {
    let parent_signals = signals_by_path.get(parent_path)?;
    let siblings: BTreeSet<String> = children.iter().cloned().collect();
    let dir_prefix = format!("{dir}/");
    let mut stats = ClusterStats::default();

    for child in children {
        let child_signals = signals_by_path.get(child)?;
        let has_external_fan_in = incoming.get(child).is_some_and(|sources| {
            sources.iter().any(|source| {
                source != parent_path
                    && !source.starts_with(&dir_prefix)
                    && !is_test_path(Path::new(source))
            })
        });
        if has_external_fan_in {
            continue;
        }

        let sibling_out_count = outgoing.get(child).map_or(0, |targets| {
            targets
                .iter()
                .filter(|target| *target != child && siblings.contains(*target))
                .count()
        });

        record_cluster_child(
            &mut stats,
            child,
            child_signals,
            parent_path,
            parent_signals,
            sibling_out_count,
            outgoing,
        );
    }

    let shredded_count = stats.shredded.len();
    let coupling_percent = (shredded_count * PERCENT_SCALE) / children.len();
    if shredded_count < MIN_SHRED_SIBLINGS || coupling_percent < MIN_CLUSTER_COUPLING_PERCENT {
        return None;
    }

    let proof = stats.structural_proof()?;
    stats.shredded.sort_by(|left, right| left.0.cmp(&right.0));

    let entity_key = |path: &str| format!("fragmented_cluster:{dir}:{path}");
    let parent_label = format!("parent module for `{dir}`");
    let mut related_locations = vec![related_location(
        parent_path,
        1,
        Some(parent_label),
        Some(entity_key(parent_path)),
    )];
    for (path, reason) in &stats.shredded {
        related_locations.push(related_location(
            path,
            1,
            Some(format!("shredded sibling ({reason})")),
            Some(entity_key(path)),
        ));
    }

    let message = format!(
        "Directory `{dir}` fragments parent `{parent_path}` into {shredded_count}/{} parent-private sibling files ({coupling_percent}% cluster coupling, 0 external fan-in; {proof}); consolidate cohesive internals or expose independent module boundaries",
        children.len(),
    );
    let measurements = vec![
        DetectedMeasurement::threshold(
            MetricId::FragmentedClusterCouplingPercent,
            coupling_percent,
            MIN_CLUSTER_COUPLING_PERCENT,
            "%",
        ),
        DetectedMeasurement::threshold(
            MetricId::GroupSize,
            shredded_count,
            MIN_SHRED_SIBLINGS,
            UNIT_FILES,
        ),
    ];
    let input = DetectedEvidenceInput::group(
        Rule::ArtificialFragmentation,
        parent_path,
        Some(1),
        message,
        measurements,
    );
    Some(DetectedEvidence::from(
        input.with_related_locations(related_locations),
    ))
}

fn record_cluster_child(
    stats: &mut ClusterStats,
    child_path: &str,
    child_signals: &FileSignals,
    parent_path: &str,
    parent_signals: &FileSignals,
    sibling_out_count: usize,
    outgoing: &EdgeMap,
) {
    if child_signals.family == Some(LanguageFamily::Rust) {
        let Some(reason) = rust_shred_reason(child_signals, &parent_signals.defined_types) else {
            return;
        };
        stats.line_counts.push(child_signals.line_count);
        stats.sibling_edges += sibling_out_count;
        stats.super_glob_files += usize::from(child_signals.has_super_glob);
        for type_name in split_parent_impls(child_signals, &parent_signals.defined_types) {
            *stats
                .split_impl_counts
                .entry(type_name.to_string())
                .or_default() += 1;
        }
        stats.shredded.push((child_path.to_string(), reason));
        return;
    }

    let imports_parent = outgoing
        .get(child_path)
        .is_some_and(|targets| targets.contains(parent_path));
    let imported_by_parent = outgoing
        .get(parent_path)
        .is_some_and(|targets| targets.contains(child_path));

    if imported_by_parent
        && (imports_parent || sibling_out_count >= 2)
        && child_signals.line_count <= MAX_SHRED_MEDIAN_LOC
    {
        stats.line_counts.push(child_signals.line_count);
        stats.non_rust_count += 1;
        stats.sibling_edges += sibling_out_count;
        stats.parent_back_edges += usize::from(imports_parent);
        let label = if imports_parent {
            "mutual import with parent".to_string()
        } else {
            format!("{sibling_out_count} sibling imports")
        };
        stats.shredded.push((
            child_path.to_string(),
            format!("{label} ({} LOC)", child_signals.line_count),
        ));
    }
}

fn split_parent_impls<'a>(
    signals: &'a FileSignals,
    parent_types: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a str> {
    signals
        .inherent_impls
        .iter()
        .filter(|type_name| {
            parent_types.contains(*type_name) && !signals.defined_types.contains(*type_name)
        })
        .map(String::as_str)
}

fn rust_shred_reason(signals: &FileSignals, parent_types: &BTreeSet<String>) -> Option<String> {
    let RustVisibilityCounts {
        public,
        crate_visible,
        super_visible,
        scoped_restricted,
    } = signals.visibility;
    let parent_restricted = super_visible + scoped_restricted;
    let restricted_label = format_restricted_label(super_visible, scoped_restricted);
    if let Some(type_name) = split_parent_impls(signals, parent_types).next()
        && public <= parent_restricted
    {
        return Some(format!("impl {type_name}, {restricted_label}"));
    }
    if signals.has_super_glob && public <= parent_restricted {
        return Some(format!("use super::*, {restricted_label}"));
    }
    (parent_restricted >= 2 && public == 0 && parent_restricted >= crate_visible)
        .then(|| format!("{restricted_label} items"))
}

fn format_restricted_label(super_visible: usize, scoped_restricted: usize) -> String {
    match (super_visible, scoped_restricted) {
        (s, 0) => format!("{s} pub(super)"),
        (0, r) => format!("{r} pub(in ...)"),
        (s, r) => format!("{s} pub(super), {r} pub(in ...)"),
    }
}

fn record_rust_item_visibility(
    item: Node<'_>,
    ast: FileAst<'_>,
    dir: &str,
    crate_root: &str,
    known_paths: &BTreeSet<&str>,
    counts: &mut RustVisibilityCounts,
) {
    match resolve_rust_item_visibility(item, ast, crate_root, known_paths) {
        Some(ResolvedRustVisibility::Public) => counts.public += 1,
        Some(ResolvedRustVisibility::Crate) => counts.crate_visible += 1,
        Some(ResolvedRustVisibility::Scoped { is_super: true, .. }) => counts.super_visible += 1,
        Some(ResolvedRustVisibility::Scoped {
            is_super: false,
            dir: scope_dir,
        }) if is_dir_or_ancestor(&scope_dir, dir) => {
            counts.scoped_restricted += 1;
        }
        _ => {}
    }
}

fn extract_file_signals(
    path: &str,
    file: &ParsedSourceFile,
    dir: &str,
    crate_root: &str,
    known_paths: &BTreeSet<&str>,
) -> FileSignals {
    let ast = FileAst::new(path, file);
    let root = file.tree.root_node();
    let mut signals = FileSignals {
        family: Some(file.family),
        line_count: file.file.source.lines().count(),
        ..Default::default()
    };
    if file.family != LanguageFamily::Rust {
        return signals;
    }

    let mut root_cursor = root.walk();
    for item in root.named_children(&mut root_cursor) {
        if ast.is_rust_cfg_test(item) {
            continue;
        }
        record_rust_item_visibility(
            item,
            ast,
            dir,
            crate_root,
            known_paths,
            &mut signals.visibility,
        );
        match item.kind() {
            "struct_item" | "enum_item" => {
                if let Some(name) = item
                    .child_by_field_name("name")
                    .and_then(|node| ast.text(node))
                {
                    signals.defined_types.insert(name.to_string());
                }
            }
            "use_declaration" => {
                if let Some(arg) = item.child_by_field_name("argument") {
                    signals.has_super_glob |= expand_rust_use_argument(arg, ast.source)
                        .iter()
                        .any(|segments| segments.as_slice() == ["super", "*"]);
                }
            }
            "impl_item" => {
                if item.child_by_field_name("trait").is_none()
                    && let Some(type_name) = item
                        .child_by_field_name("type")
                        .and_then(|ty| ast.type_ident(ty))
                {
                    signals.inherent_impls.insert(type_name.to_string());
                }
                if let Some(body) = item.child_by_field_name("body") {
                    let mut body_cursor = body.walk();
                    for member in body.named_children(&mut body_cursor) {
                        if !ast.is_rust_cfg_test(member) {
                            record_rust_item_visibility(
                                member,
                                ast,
                                dir,
                                crate_root,
                                known_paths,
                                &mut signals.visibility,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    signals
}

fn parent_basename_rank(path: &str) -> Option<usize> {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base {
        "mod.rs" => Some(0),
        "lib.rs" => Some(1),
        "main.rs" => Some(2),
        "index.ts" => Some(3),
        "index.tsx" => Some(4),
        "index.js" => Some(5),
        "index.jsx" => Some(6),
        "__init__.py" => Some(8),
        _ if !base.ends_with(".rs")
            && base.rsplit_once('.').map_or(base, |(stem, _)| stem) == "index" =>
        {
            Some(7)
        }
        _ => None,
    }
}

fn is_parent_basename(path: &str) -> bool {
    parent_basename_rank(path).is_some()
}
