use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::detectors::facts::boundaries::is_public_exempt_route;
use crate::detectors::facts::{
    AccessMode, BoundaryEntry, ResourceAccess, ResourceKind, WorkspaceFacts,
    extract_workspace_facts, is_cli_flag_unused, module_bucket,
};
use crate::execution::{EffectiveConfig, ProgressMode};
use crate::scan::collect_map_snapshot;

use super::Config;

mod render;
pub use render::render_markdown;

#[derive(Debug, Clone)]
pub struct MapOptions {
    pub root: PathBuf,
    pub config: Config,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceMap {
    pub summary: MapSummary,
    pub resources: Vec<ResourceMapEntry>,
    pub boundaries: Vec<BoundaryMapEntry>,
    pub unused_cli_flags: Vec<UnusedFlagEntry>,
    pub vocabularies: Vec<VocabularyClusterEntry>,
    pub constant_conflicts: Vec<ConstantConflictEntry>,
    pub dependency_cycles: Vec<Vec<String>>,
    pub dependency_hubs: Vec<DependencyHubEntry>,
    pub largest_files: Vec<FileHotspotEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapSummary {
    pub scanned_files: usize,
    pub resource_count: usize,
    pub flagged_resource_count: usize,
    pub route_count: usize,
    pub flagged_route_count: usize,
    pub cli_flag_count: usize,
    pub unused_cli_flag_count: usize,
    pub overlapping_vocabulary_count: usize,
    pub constant_conflict_count: usize,
    pub dependency_cycle_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceMapEntry {
    pub resource: String,
    pub writers: Vec<String>,
    pub readers: Vec<String>,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoundaryMapEntry {
    pub method: String,
    pub route: String,
    pub handler: String,
    pub location: String,
    pub guards: Vec<String>,
    pub writes: Vec<String>,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnusedFlagEntry {
    pub flag: String,
    pub location: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VocabularyClusterEntry {
    pub shared_tokens: Vec<String>,
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConstantConflictEntry {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyHubEntry {
    pub path: String,
    pub fan_in: usize,
    pub fan_out: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileHotspotEntry {
    pub path: String,
    pub loc: usize,
}

pub fn build_map(options: &MapOptions) -> Result<WorkspaceMap> {
    let root = options
        .root
        .canonicalize()
        .with_context(|| format!("failed to resolve map root {}", options.root.display()))?;
    let mut args = EffectiveConfig::defaults_for_path(root);
    args.progress = ProgressMode::Never;
    args.filters.include_hidden = options.config.scope.include_hidden;
    args.filters.include_generated = options.config.scope.include_generated;
    args.filters.no_gitignore = options.config.scope.no_gitignore;
    args.filters.exclude_tests = options.config.scope.exclude_tests;
    args.filters.ignore_paths = options.config.scope.ignore_paths.clone();

    let snapshot = collect_map_snapshot(&args)?;
    let facts = extract_workspace_facts(
        &args.path,
        &snapshot.parsed_sources,
        &snapshot.codebase_sources,
    );

    let resources = summarize_resources(&facts.resources);
    let boundaries = summarize_boundaries(&facts.boundaries);
    let unused_cli_flags = summarize_unused_flags(&facts);
    let vocabularies = summarize_vocabularies(&facts);
    let constant_conflicts = summarize_constant_conflicts(&facts);

    let mut dependency_hubs = snapshot
        .dependency_graph
        .nodes
        .iter()
        .filter(|node| node.fan_in + node.fan_out >= 3)
        .map(|node| DependencyHubEntry {
            path: node.path.clone(),
            fan_in: node.fan_in,
            fan_out: node.fan_out,
        })
        .collect::<Vec<_>>();
    dependency_hubs.sort_by(|left, right| {
        (right.fan_in + right.fan_out)
            .cmp(&(left.fan_in + left.fan_out))
            .then(left.path.cmp(&right.path))
    });
    dependency_hubs.truncate(15);

    let largest_files = snapshot
        .file_locs
        .into_iter()
        .take(15)
        .map(|(path, loc)| FileHotspotEntry { path, loc })
        .collect::<Vec<_>>();

    let summary = MapSummary {
        scanned_files: snapshot.codebase_sources.len(),
        resource_count: resources.len(),
        flagged_resource_count: resources.iter().filter(|r| !r.flags.is_empty()).count(),
        route_count: boundaries.len(),
        flagged_route_count: boundaries.iter().filter(|b| !b.flags.is_empty()).count(),
        cli_flag_count: facts.cli_flags.len(),
        unused_cli_flag_count: unused_cli_flags.len(),
        overlapping_vocabulary_count: vocabularies.len(),
        constant_conflict_count: constant_conflicts.len(),
        dependency_cycle_count: snapshot.dependency_cycles.len(),
    };

    Ok(WorkspaceMap {
        summary,
        resources,
        boundaries,
        unused_cli_flags,
        vocabularies,
        constant_conflicts,
        dependency_cycles: snapshot.dependency_cycles,
        dependency_hubs,
        largest_files,
    })
}

fn summarize_resources(accesses: &[ResourceAccess]) -> Vec<ResourceMapEntry> {
    let mut grouped = BTreeMap::<String, (ResourceKind, BTreeSet<String>, BTreeSet<String>)>::new();
    for access in accesses {
        let entry = grouped
            .entry(access.canonical_id())
            .or_insert_with(|| (access.kind, BTreeSet::new(), BTreeSet::new()));
        match access.access {
            AccessMode::Write => {
                entry.1.insert(access.path.clone());
            }
            AccessMode::Read => {
                entry.2.insert(access.path.clone());
            }
        }
    }

    let mut entries = grouped
        .into_iter()
        .map(|(resource, (kind, writers, readers))| {
            let mut flags = Vec::new();
            let writer_buckets = writers
                .iter()
                .map(|p| module_bucket(p))
                .collect::<BTreeSet<_>>();
            let reader_buckets = readers
                .iter()
                .map(|p| module_bucket(p))
                .collect::<BTreeSet<_>>();
            if kind != ResourceKind::EnvVar && (writer_buckets.len() >= 2 || writers.len() >= 3) {
                flags.push("MULTI-WRITER".to_string());
            }
            if kind == ResourceKind::StateFile && reader_buckets.len() >= 3 {
                flags.push("MULTI-READER".to_string());
            }
            ResourceMapEntry {
                resource,
                writers: writers.into_iter().collect(),
                readers: readers.into_iter().collect(),
                flags,
            }
        })
        .collect::<Vec<_>>();

    entries.sort_by(|left, right| {
        right
            .flags
            .is_empty()
            .cmp(&left.flags.is_empty())
            .reverse()
            .then(
                (right.writers.len() + right.readers.len())
                    .cmp(&(left.writers.len() + left.readers.len())),
            )
            .then(left.resource.cmp(&right.resource))
    });
    entries
}

fn summarize_boundaries(entries: &[BoundaryEntry]) -> Vec<BoundaryMapEntry> {
    let dominant_guards = dominant_write_guards(entries);
    let mut rows = entries
        .iter()
        .map(|entry| boundary_map_row(entry, &dominant_guards))
        .collect::<Vec<_>>();

    rows.sort_by(|left, right| {
        left.flags
            .is_empty()
            .cmp(&right.flags.is_empty())
            .then(left.location.cmp(&right.location))
    });
    rows
}

fn dominant_write_guards(entries: &[BoundaryEntry]) -> Vec<String> {
    let write_routes = entries
        .iter()
        .filter(|entry| entry.method.is_write() && !is_public_exempt_route(&entry.route_path))
        .collect::<Vec<_>>();
    if write_routes.len() < 4 {
        return Vec::new();
    }
    let mut guard_counts = BTreeMap::<&str, usize>::new();
    for entry in &write_routes {
        for guard in &entry.guards {
            *guard_counts.entry(guard.as_str()).or_insert(0) += 1;
        }
    }
    guard_counts
        .into_iter()
        .filter(|(_, count)| *count >= 3 && *count * 4 >= write_routes.len() * 3)
        .map(|(guard, _)| guard.to_string())
        .collect()
}

fn boundary_map_row(entry: &BoundaryEntry, dominant_guards: &[String]) -> BoundaryMapEntry {
    let mut writes = Vec::new();
    if entry.has_db_write {
        writes.push("db_write".to_string());
    }
    if entry.has_file_write {
        writes.push("file_write".to_string());
    }
    if entry.has_write_call && writes.is_empty() {
        writes.push("write_call".to_string());
    }
    let mut flags = Vec::new();
    if !entry.method.is_write() && entry.has_any_write() {
        flags.push("GET-WITH-WRITE".to_string());
    }
    if entry.method.is_write() && !is_public_exempt_route(&entry.route_path) {
        flags.extend(
            dominant_guards
                .iter()
                .filter(|guard| !entry.guards.contains(*guard))
                .map(|guard| format!("OMITS:{guard}")),
        );
    }
    BoundaryMapEntry {
        method: entry.method.as_str().to_string(),
        route: entry.route_path.clone(),
        handler: entry.handler_name.clone(),
        location: format!("{}:{}", entry.path, entry.line),
        guards: entry.guards.iter().cloned().collect(),
        writes,
        flags,
    }
}

fn summarize_unused_flags(facts: &WorkspaceFacts) -> Vec<UnusedFlagEntry> {
    facts
        .cli_flags
        .iter()
        .filter(|flag| is_cli_flag_unused(flag, &facts.identifier_counts))
        .map(|flag| UnusedFlagEntry {
            flag: flag.raw_flag.clone(),
            location: format!("{}:{}", flag.path, flag.line),
        })
        .collect()
}

fn summarize_vocabularies(facts: &WorkspaceFacts) -> Vec<VocabularyClusterEntry> {
    let mut clusters = Vec::new();
    let mut used = vec![false; facts.vocabularies.len()];
    for i in 0..facts.vocabularies.len() {
        if used[i] {
            continue;
        }
        let members = collect_vocab_peers(i, &facts.vocabularies, &mut used);
        if members.len() >= 2 {
            used[i] = true;
            clusters.push(build_vocab_cluster(&members));
        }
    }
    clusters
}

fn collect_vocab_peers<'a>(
    seed_index: usize,
    all: &'a [crate::detectors::facts::VocabularySet],
    used: &mut [bool],
) -> Vec<&'a crate::detectors::facts::VocabularySet> {
    let seed = &all[seed_index];
    let mut members = vec![seed];
    for (used_slot, candidate) in used[seed_index + 1..]
        .iter_mut()
        .zip(&all[seed_index + 1..])
    {
        if *used_slot || candidate.path == seed.path {
            continue;
        }
        let shared = seed.tokens.intersection(&candidate.tokens).count();
        let union = seed.tokens.union(&candidate.tokens).count();
        if shared >= 3 && union > 0 && shared * 2 >= union {
            *used_slot = true;
            members.push(candidate);
        }
    }
    members
}

fn build_vocab_cluster(
    members: &[&crate::detectors::facts::VocabularySet],
) -> VocabularyClusterEntry {
    let mut common = members[0].tokens.clone();
    for member in &members[1..] {
        common = common.intersection(&member.tokens).cloned().collect();
    }
    let shared_tokens = if common.is_empty() {
        members[0].tokens.iter().take(8).cloned().collect()
    } else {
        common.into_iter().take(8).collect()
    };
    VocabularyClusterEntry {
        shared_tokens,
        locations: members
            .iter()
            .map(|m| format!("{}:{} ({})", m.path, m.line, m.name))
            .collect(),
    }
}

fn summarize_constant_conflicts(facts: &WorkspaceFacts) -> Vec<ConstantConflictEntry> {
    let mut by_name = BTreeMap::<&str, Vec<(&str, usize, &str)>>::new();
    for constant in &facts.constants {
        by_name.entry(constant.name.as_str()).or_default().push((
            constant.path.as_str(),
            constant.line,
            constant.value.as_str(),
        ));
    }
    by_name
        .into_iter()
        .filter_map(|(name, occurrences)| {
            let distinct_files = occurrences
                .iter()
                .map(|(path, _, _)| *path)
                .collect::<BTreeSet<_>>();
            let distinct_vals = occurrences
                .iter()
                .map(|(_, _, value)| *value)
                .collect::<BTreeSet<_>>();
            if distinct_files.len() < 2 || distinct_vals.len() < 2 {
                return None;
            }
            Some(ConstantConflictEntry {
                name: name.to_string(),
                values: occurrences
                    .into_iter()
                    .map(|(path, line, val)| format!("{path}:{line} = {val}"))
                    .collect(),
            })
        })
        .collect()
}
