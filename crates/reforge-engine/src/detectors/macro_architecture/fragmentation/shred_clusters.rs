use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageFamily, RustVisibility, rust_visibility};
use crate::model::{
    DependencyGraphSnapshot, DetectedEvidence, DetectedMeasurement, MetricId, PERCENT_SCALE, Rule,
    UNIT_FILES,
};

use super::super::ast_helpers::{parent_dir, rel_path_str};
use super::{
    FileAst, any_descendant, is_parent_basename, named_children, related_location, strip_extension,
};

const MIN_SHRED_SIBLINGS: usize = 3;
const MIN_CLUSTER_COUPLING_PERCENT: usize = 75;
const MIN_SPLIT_IMPL_FILES: usize = 3;
const MIN_SUPER_GLOB_FILES: usize = 2;
const MAX_NON_RUST_SHRED_LOC: usize = 450;

type EdgeMap = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Default)]
struct RustVisibilityCounts {
    public: usize,
    crate_visible: usize,
    restricted: usize,
}

impl RustVisibilityCounts {
    fn record(&mut self, visibility: RustVisibility) {
        match visibility {
            RustVisibility::Public => self.public += 1,
            RustVisibility::Crate => self.crate_visible += 1,
            RustVisibility::Restricted => self.restricted += 1,
        }
    }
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
    fn structural_proof(&mut self, total_children: usize) -> Option<String> {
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
        if median_loc >= MAX_NON_RUST_SHRED_LOC {
            return None;
        }
        if self.sibling_edges >= 2
            && self.sibling_edges + self.super_glob_files >= self.shredded.len()
        {
            Some(format!(
                "{} internal sibling cross-imports (median {median_loc} LOC)",
                self.sibling_edges
            ))
        } else if self.non_rust_count == total_children && self.parent_back_edges >= 2 {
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
    dep_graph: &DependencyGraphSnapshot,
) -> Vec<DetectedEvidence> {
    let mut outgoing = EdgeMap::new();
    let mut incoming = EdgeMap::new();
    for edge in &dep_graph.edges {
        let from = rel_path_str(root, &edge.from);
        let to = rel_path_str(root, &edge.to);
        if from != to {
            outgoing.entry(from.clone()).or_default().insert(to.clone());
            incoming.entry(to).or_default().insert(from);
        }
    }

    let mut signals_by_path: BTreeMap<String, FileSignals> = BTreeMap::new();
    let mut files_by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, file) in eligible {
        signals_by_path.insert(path.clone(), extract_file_signals(path, file));
        files_by_dir
            .entry(parent_dir(path))
            .or_default()
            .push(path.clone());
    }

    let mut detections = Vec::new();
    for (dir, files) in &files_by_dir {
        if dir == "." {
            continue;
        }
        let sibling_parent = format!("{dir}.rs");
        let Some(parent_path) = signals_by_path
            .contains_key(&sibling_parent)
            .then_some(sibling_parent)
            .or_else(|| files.iter().find(|path| is_parent_basename(path)).cloned())
        else {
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
    let mut stats = ClusterStats::default();

    for child in children {
        let child_signals = signals_by_path.get(child)?;
        stats.line_counts.push(child_signals.line_count);
        if child_signals.family != Some(LanguageFamily::Rust) {
            stats.non_rust_count += 1;
        }
        let sibling_out_count = outgoing.get(child).map_or(0, |targets| {
            targets
                .iter()
                .filter(|target| *target != child && siblings.contains(*target))
                .count()
        });
        stats.sibling_edges += sibling_out_count;

        let own_subtree_prefix = format!("{}/", strip_extension(child));
        let has_external_fan_in = incoming.get(child).is_some_and(|sources| {
            sources.iter().any(|source| {
                source != parent_path
                    && !siblings.contains(source)
                    && !source.starts_with(&own_subtree_prefix)
                    && !is_test_path(Path::new(source))
            })
        });
        if !has_external_fan_in {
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
    }

    let shredded_count = stats.shredded.len();
    let coupling_percent = (shredded_count * PERCENT_SCALE) / children.len();
    if shredded_count < MIN_SHRED_SIBLINGS || coupling_percent < MIN_CLUSTER_COUPLING_PERCENT {
        return None;
    }

    let proof = stats.structural_proof(children.len())?;
    stats.shredded.sort_by(|left, right| left.0.cmp(&right.0));

    let entity_key = |path: &str| format!("fragmented_cluster:{dir}:{path}");
    let parent_label = format!("parent module for `{dir}`");
    let mut related_locations = vec![related_location(
        parent_path,
        1,
        parent_label,
        entity_key(parent_path),
    )];
    for (path, reason) in &stats.shredded {
        related_locations.push(related_location(
            path,
            1,
            format!("shredded sibling ({reason})"),
            entity_key(path),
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
    let input = DetectedEvidenceInput::new(
        Rule::ArtificialFragmentation,
        parent_path,
        Some(1),
        message,
        measurements,
    );
    Some(DetectedEvidence::from(
        input
            .with_related_locations(related_locations)
            .with_group_subject(),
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
        stats.super_glob_files += usize::from(child_signals.has_super_glob);
        for type_name in &child_signals.inherent_impls {
            *stats
                .split_impl_counts
                .entry(type_name.clone())
                .or_default() += 1;
        }
        if let Some(reason) = rust_shred_reason(child_signals, &parent_signals.defined_types) {
            stats.shredded.push((child_path.to_string(), reason));
        }
        return;
    }

    let imports_parent = outgoing
        .get(child_path)
        .is_some_and(|targets| targets.contains(parent_path));
    let imported_by_parent = outgoing
        .get(parent_path)
        .is_some_and(|targets| targets.contains(child_path));
    stats.parent_back_edges += usize::from(imports_parent);

    if imported_by_parent
        && (imports_parent || sibling_out_count >= 2)
        && child_signals.line_count <= MAX_NON_RUST_SHRED_LOC
    {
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

fn rust_shred_reason(signals: &FileSignals, parent_types: &BTreeSet<String>) -> Option<String> {
    let RustVisibilityCounts {
        public,
        crate_visible,
        restricted,
    } = signals.visibility;
    if let Some(type_name) = signals
        .inherent_impls
        .iter()
        .find(|type_name| parent_types.contains(*type_name))
        && public <= restricted
    {
        return Some(format!("impl {type_name}, {restricted} pub(super)"));
    }
    if signals.has_super_glob && public <= restricted {
        return Some(format!("use super::*, {restricted} pub(super)"));
    }
    (restricted >= 2 && public == 0 && restricted >= crate_visible)
        .then(|| format!("{restricted} pub(super) items"))
}

fn extract_file_signals(path: &str, file: &ParsedSourceFile) -> FileSignals {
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

    for item in named_children(root) {
        if ast.view.is_rust_cfg_test(item) {
            continue;
        }
        if let Some(vis) = rust_visibility(item, ast.view.source) {
            signals.visibility.record(vis);
        }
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
                signals.has_super_glob |= any_descendant(item, |descendant| {
                    descendant.kind() == "use_wildcard"
                        && descendant.named_child_count() == 1
                        && descendant
                            .named_child(0)
                            .is_some_and(|child| child.kind() == "super")
                });
            }
            "impl_item" => {
                if item.child_by_field_name("trait").is_none()
                    && let Some(type_name) = item
                        .child_by_field_name("type")
                        .and_then(|ty| ast.type_ident(ty))
                {
                    signals.inherent_impls.insert(type_name.to_string());
                }
                for member in item
                    .child_by_field_name("body")
                    .map_or_else(Vec::new, named_children)
                {
                    if !ast.view.is_rust_cfg_test(member)
                        && let Some(vis) = rust_visibility(member, ast.view.source)
                    {
                        signals.visibility.record(vis);
                    }
                }
            }
            _ => {}
        }
    }
    signals
}
