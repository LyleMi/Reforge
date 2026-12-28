use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::detectors::facts::boundaries::{dominant_write_guards, is_public_exempt_route};
use crate::detectors::facts::resources::{is_split_state_readers, is_split_writers};
use crate::detectors::facts::vocabulary::{cluster_vocabularies, common_vocab_tokens};
use crate::detectors::facts::{
    AccessMode, BoundaryEntry, ResourceAccess, ResourceKind, WorkspaceFacts,
    extract_workspace_facts, is_cli_flag_unused, module_bucket,
};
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
pub struct MapCoverage {
    pub status: reforge_schema::CoverageStatus,
    pub discovered_files: usize,
    pub analyzed_files: usize,
    pub parsed_files: usize,
    pub parse_failures: usize,
    pub source_failures: usize,
    pub languages: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<reforge_schema::CoverageLimitation>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceMap {
    pub summary: MapSummary,
    pub coverage: MapCoverage,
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
    let root = crate::pathing::strip_verbatim_prefix(
        &options
            .root
            .canonicalize()
            .with_context(|| format!("failed to resolve map root {}", options.root.display()))?,
    );
    let args = options.config.effective_config(root, true);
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
    let coverage = build_map_coverage(&snapshot);
    let dependency_hubs = summarize_dependency_hubs(&snapshot.dependency_graph.nodes);
    let dependency_cycles = normalize_dependency_cycles(snapshot.dependency_cycles);
    let largest_files = summarize_largest_files(snapshot.file_locs);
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
        dependency_cycle_count: dependency_cycles.len(),
    };

    Ok(WorkspaceMap {
        summary,
        coverage,
        resources,
        boundaries,
        unused_cli_flags,
        vocabularies,
        constant_conflicts,
        dependency_cycles,
        dependency_hubs,
        largest_files,
    })
}

fn build_map_coverage(snapshot: &crate::scan::MapSnapshot) -> MapCoverage {
    let mut languages = BTreeMap::<String, usize>::new();
    let mut unparsed_langs = BTreeSet::<&'static str>::new();
    let mut unparsed_files = 0usize;
    for source in &snapshot.codebase_sources {
        if let Some(lang) = crate::lang::language_name_for_path(&source.path) {
            *languages.entry(lang.to_string()).or_default() += 1;
            if crate::lang::adapter_for_path(&source.path).is_none() {
                unparsed_langs.insert(lang);
                unparsed_files += 1;
            }
        }
    }
    let mut limitations = crate::model::source_failure_limitations(snapshot.source_failures.iter());
    if !snapshot.parse_failures.is_empty() {
        limitations.push(reforge_schema::CoverageLimitation {
            code: "parse_failure".into(),
            count: snapshot.parse_failures.len(),
            message: "source files could not be parsed".into(),
        });
    }
    if unparsed_files > 0 {
        let langs = unparsed_langs.into_iter().collect::<Vec<_>>().join(", ");
        limitations.push(reforge_schema::CoverageLimitation {
            code: "unsupported_language".into(),
            count: unparsed_files,
            message: format!(
                "AST-level map extraction does not support {unparsed_files} source file(s) in: {langs}"
            ),
        });
    }
    let status = if limitations.is_empty() {
        reforge_schema::CoverageStatus::Observed
    } else {
        reforge_schema::CoverageStatus::Partial
    };
    MapCoverage {
        status,
        discovered_files: snapshot.stats.source_files_discovered,
        analyzed_files: snapshot.stats.source_files_analyzed,
        parsed_files: snapshot.parsed_sources.len(),
        parse_failures: snapshot.parse_failures.len(),
        source_failures: snapshot.source_failures.len(),
        languages,
        limitations,
    }
}

fn summarize_dependency_hubs(
    nodes: &[crate::model::DependencyGraphNode],
) -> Vec<DependencyHubEntry> {
    let mut hubs = nodes
        .iter()
        .filter(|node| node.fan_in + node.fan_out >= 3)
        .map(|node| DependencyHubEntry {
            path: normalize_map_path(&node.path),
            fan_in: node.fan_in,
            fan_out: node.fan_out,
        })
        .collect::<Vec<_>>();
    hubs.sort_by(|left, right| {
        (right.fan_in + right.fan_out)
            .cmp(&(left.fan_in + left.fan_out))
            .then(left.path.cmp(&right.path))
    });
    hubs.truncate(15);
    hubs
}

fn normalize_dependency_cycles(cycles: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let mut normalized = cycles
        .into_iter()
        .map(|cycle| {
            cycle
                .into_iter()
                .map(|path| normalize_map_path(&path))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn summarize_largest_files(file_locs: Vec<(String, usize)>) -> Vec<FileHotspotEntry> {
    let mut files = file_locs
        .into_iter()
        .map(|(path, loc)| FileHotspotEntry {
            path: normalize_map_path(&path),
            loc,
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| right.loc.cmp(&left.loc).then(left.path.cmp(&right.path)));
    files.truncate(15);
    files
}

fn normalize_map_path(path: &str) -> String {
    let normalized = crate::pathing::normalize_path_text(path);
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_string()
}

fn summarize_resources(accesses: &[ResourceAccess]) -> Vec<ResourceMapEntry> {
    let mut grouped = BTreeMap::<String, (ResourceKind, BTreeSet<String>, BTreeSet<String>)>::new();
    for access in accesses {
        let entry = grouped
            .entry(access.canonical_id())
            .or_insert_with(|| (access.kind, BTreeSet::new(), BTreeSet::new()));
        match access.access {
            AccessMode::Write => {
                entry.1.insert(normalize_map_path(&access.path));
            }
            AccessMode::Read => {
                entry.2.insert(normalize_map_path(&access.path));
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
            if kind != ResourceKind::EnvVar && is_split_writers(writers.len(), writer_buckets.len())
            {
                flags.push("MULTI-WRITER".to_string());
            }
            if kind == ResourceKind::StateFile && is_split_state_readers(reader_buckets.len()) {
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
    let (_, dominant) = dominant_write_guards(entries);
    let dominant_guards = dominant
        .into_iter()
        .map(|(guard, _)| guard)
        .collect::<Vec<_>>();
    let mut rows = entries
        .iter()
        .map(|entry| boundary_map_row(entry, &dominant_guards))
        .collect::<Vec<_>>();

    rows.sort_by(|left, right| {
        left.flags
            .is_empty()
            .cmp(&right.flags.is_empty())
            .then(left.location.cmp(&right.location))
            .then(left.method.cmp(&right.method))
            .then(left.route.cmp(&right.route))
            .then(left.handler.cmp(&right.handler))
    });
    rows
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
        location: format!("{}:{}", normalize_map_path(&entry.path), entry.line),
        guards: entry.guards.iter().cloned().collect(),
        writes,
        flags,
    }
}

fn summarize_unused_flags(facts: &WorkspaceFacts) -> Vec<UnusedFlagEntry> {
    let mut flags = facts
        .cli_flags
        .iter()
        .filter(|flag| is_cli_flag_unused(flag, &facts.identifier_counts))
        .map(|flag| UnusedFlagEntry {
            flag: flag.raw_flag.clone(),
            location: format!("{}:{}", normalize_map_path(&flag.path), flag.line),
        })
        .collect::<Vec<_>>();
    flags.sort_by(|left, right| {
        left.location
            .cmp(&right.location)
            .then(left.flag.cmp(&right.flag))
    });
    flags
}

fn summarize_vocabularies(facts: &WorkspaceFacts) -> Vec<VocabularyClusterEntry> {
    cluster_vocabularies(&facts.vocabularies)
        .into_iter()
        .map(|members| {
            let common = common_vocab_tokens(&members);
            let shared_tokens = if common.is_empty() {
                members[0].tokens.iter().take(8).cloned().collect()
            } else {
                common.into_iter().take(8).collect()
            };
            let mut locations = members
                .iter()
                .map(|m| format!("{}:{} ({})", normalize_map_path(&m.path), m.line, m.name))
                .collect::<Vec<_>>();
            locations.sort();
            VocabularyClusterEntry {
                shared_tokens,
                locations,
            }
        })
        .collect()
}

fn summarize_constant_conflicts(facts: &WorkspaceFacts) -> Vec<ConstantConflictEntry> {
    let mut by_name = BTreeMap::<&str, Vec<(String, usize, &str)>>::new();
    for constant in &facts.constants {
        by_name.entry(constant.name.as_str()).or_default().push((
            normalize_map_path(&constant.location.path),
            constant.location.line,
            constant.value.as_str(),
        ));
    }
    by_name
        .into_iter()
        .filter_map(|(name, mut occurrences)| {
            occurrences.sort();
            let distinct_files = occurrences
                .iter()
                .map(|(path, _, _)| path.as_str())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn build_map_emits_reproducible_normalized_paths_across_checkouts() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mk_checkout = || {
            let dir = std::env::temp_dir().join(format!(
                "reforge-map-repro-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("domain")).unwrap();
            std::fs::create_dir_all(dir.join("routes")).unwrap();
            std::fs::write(
                dir.join("domain/tasks.py"),
                "DEFAULT_TIMEOUT = 30\ndef save(cur):\n    cur.execute('UPDATE tasks SET status = 1')\n",
            )
            .unwrap();
            std::fs::write(
                dir.join("routes/tasks.py"),
                "DEFAULT_TIMEOUT = 60\n@router.get('/tasks')\ndef run(cur):\n    cur.execute('UPDATE tasks SET status = 2')\n",
            )
            .unwrap();
            dir
        };

        let first_dir = mk_checkout();
        let second_dir = mk_checkout();

        let first = build_map(&MapOptions {
            root: first_dir.clone(),
            config: Config::defaults(),
        })
        .unwrap();
        let second = build_map(&MapOptions {
            root: second_dir.clone(),
            config: Config::defaults(),
        })
        .unwrap();

        let first_json = serde_json::to_string_pretty(&first).unwrap();
        let second_json = serde_json::to_string_pretty(&second).unwrap();
        assert_eq!(first_json, second_json);
        assert!(!first_json.contains(r"\\?\"));
        assert!(!first_json.contains('\\'));
        assert!(first_json.contains("domain/tasks.py"));
        assert!(first_json.contains("routes/tasks.py"));

        let _ = std::fs::remove_dir_all(first_dir);
        let _ = std::fs::remove_dir_all(second_dir);
    }
}
