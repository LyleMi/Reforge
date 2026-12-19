//! Independent producer for Reforge's experimental Unity analysis.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use reforge_schema::{
    ANALYSIS_UNITY, AnalysisCoverage, CoverageLimitation, CoverageObservation, CoverageStatus,
    EntityRef, Evidence, Issue, LanguageCoverage, Location, Measurement, Producer, Report,
    ReportInput, RuleExecution, Subject, SuppressionSummary, Target, default_provenance,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const ZERO_GUID: &str = "00000000000000000000000000000000";
const LIFECYCLE_METHODS: &[&str] = &[
    " Awake(",
    " OnEnable(",
    " Start(",
    " FixedUpdate(",
    " Update(",
    " LateUpdate(",
    " OnDisable(",
    " OnDestroy(",
    " OnApplicationPause(",
    " OnApplicationQuit(",
    " OnValidate(",
    " Reset(",
];

#[derive(Debug, Clone)]
pub struct Config {
    pub max_assembly_dependencies: usize,
    pub max_scene_objects: usize,
    pub max_prefab_objects: usize,
    pub max_serialized_fields: usize,
    pub max_lifecycle_methods: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_assembly_dependencies: 12,
            max_scene_objects: 5_000,
            max_prefab_objects: 500,
            max_serialized_fields: 20,
            max_lifecycle_methods: 8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub root: PathBuf,
    pub config: Config,
    pub reproducible: bool,
}

#[derive(Clone, Copy)]
struct RuleDef {
    name: &'static str,
    family: &'static str,
    subject: SubjectKind,
    observation: ObservationKind,
    description: &'static str,
}

#[derive(Clone, Copy)]
enum SubjectKind {
    File,
    Symbol,
    Group,
}

#[derive(Clone, Copy)]
enum ObservationKind {
    Assets,
    Assemblies,
}

macro_rules! unity_rules {
    ($(($name:expr, $family:expr, $subject:ident, $observation:ident, $description:expr)),* $(,)?) => {
        const RULES: &[RuleDef] = &[$(RuleDef {
            name: $name,
            family: $family,
            subject: SubjectKind::$subject,
            observation: ObservationKind::$observation,
            description: $description,
        }),*];
    };
}

unity_rules! {
    ("assembly_cycle", "dependency_topology", Group, Assemblies, "Reports cycles between Unity assembly definitions."),
    ("assembly_hub", "dependency_topology", File, Assemblies, "Reports Unity assemblies with many direct dependencies."),
    ("unresolved_assembly_reference", "reference_integrity", File, Assemblies, "Reports unresolved asmdef references."),
    ("runtime_editor_dependency", "runtime_editor_boundary", File, Assemblies, "Reports runtime assemblies that depend on Editor-only assemblies."),
    ("duplicate_guid", "reference_integrity", File, Assets, "Reports duplicate Unity meta GUIDs."),
    ("missing_meta", "reference_integrity", File, Assets, "Reports Unity assets without meta files."),
    ("orphan_meta", "reference_integrity", File, Assets, "Reports Unity meta files without assets."),
    ("broken_asset_reference", "reference_integrity", File, Assets, "Reports unresolved asset GUID references."),
    ("missing_script", "reference_integrity", File, Assets, "Reports missing MonoScript references."),
    ("non_text_serialization", "project_configuration", File, Assets, "Reports Unity projects that do not force text serialization."),
    ("scene_build_drift", "project_configuration", File, Assets, "Reports scenes absent from build settings."),
    ("large_scene", "responsibility_decomposition", File, Assets, "Reports scenes with many serialized objects."),
    ("large_prefab", "responsibility_decomposition", File, Assets, "Reports prefabs with many serialized objects."),
    ("serialized_field_bloat", "responsibility_decomposition", Symbol, Assets, "Reports Unity behaviours with many serialized fields."),
    ("lifecycle_overload", "lifecycle_correctness", Symbol, Assets, "Reports Unity behaviours with many lifecycle methods."),
    ("expensive_frame_call", "runtime_performance", File, Assets, "Reports expensive lookups reachable from frame-loop methods."),
    ("editor_api_in_runtime", "runtime_editor_boundary", File, Assets, "Reports UnityEditor API usage in runtime paths."),
    ("unbalanced_event_subscription", "lifecycle_correctness", Symbol, Assets, "Reports event subscriptions without matching unsubscriptions."),
}

pub fn rules() -> Vec<serde_json::Value> {
    RULES
        .iter()
        .map(|rule| {
            let (source, unit) = match rule.observation {
                ObservationKind::Assets => ("unity_assets", "unity_asset"),
                ObservationKind::Assemblies => ("unity_assemblies", "unity_assembly"),
            };
            serde_json::json!({
                "rule": unity_id(rule.name),
                "analysis": ANALYSIS_UNITY,
                "family": unity_id(rule.family),
                "subject": match rule.subject {
                    SubjectKind::File => "file",
                    SubjectKind::Symbol => "symbol",
                    SubjectKind::Group => "group",
                },
                "observation": { "source": source, "unit": unit },
                "description": rule.description,
                "guidance": guidance(rule.family),
                "languages": ["unity"],
                "measurements": ["group.size"],
            })
        })
        .collect()
}

#[derive(Debug)]
struct Detection {
    rule: &'static str,
    path: String,
    line: usize,
    message: String,
    value: usize,
    threshold: usize,
    related: Vec<(String, String)>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asmdef {
    name: String,
    #[serde(default)]
    references: Vec<String>,
    #[serde(default)]
    include_platforms: Vec<String>,
}

#[derive(Debug)]
struct Assembly {
    name: String,
    path: String,
    references: Vec<String>,
    editor_only: bool,
    guid: Option<String>,
}

#[derive(Default)]
struct Scan {
    detections: Vec<Detection>,
    limitations: Vec<CoverageLimitation>,
    assets: usize,
    assemblies: usize,
}

pub fn analyze(options: &AnalyzeOptions) -> Result<Report> {
    let root = options
        .root
        .canonicalize()
        .with_context(|| format!("failed to resolve analysis root {}", options.root.display()))?;
    if !root.join("Assets").is_dir() || !root.join("ProjectSettings/ProjectVersion.txt").is_file() {
        bail!(
            "{} is not a Unity project root (expected Assets and ProjectSettings)",
            root.display()
        );
    }

    let scan = scan_project(&root, &options.config)?;
    let coverage = unity_coverage(&scan);
    let issues = project_issues(scan.detections);
    let provenance = default_provenance(&coverage, &issues);
    Ok(Report::new(ReportInput {
        producer: Producer {
            name: "reforge.unity".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            revision: option_env!("REFORGE_BUILD_REVISION").map(str::to_owned),
        },
        target: Target {
            root: root.to_string_lossy().into_owned(),
            workspace_identity: workspace_identity(&root),
            source_revision: git(&root, &["rev-parse", "HEAD"]),
        },
        provenance,
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    }))
}

fn scan_project(root: &Path, config: &Config) -> Result<Scan> {
    let mut paths = Vec::new();
    collect_files(&root.join("Assets"), &mut paths)?;
    collect_files(&root.join("Packages"), &mut paths)?;
    let mut scan = Scan {
        assets: paths
            .iter()
            .filter(|path| extension(path) != Some("meta"))
            .count(),
        ..Scan::default()
    };
    scan_project_settings(root, &mut scan);
    scan_meta_and_assets(root, &paths, config, &mut scan)?;
    scan_assemblies(root, &paths, config, &mut scan)?;
    scan_csharp(root, &paths, config, &mut scan)?;
    scan_build_settings(root, &paths, &mut scan);
    Ok(scan)
}

fn unity_coverage(scan: &Scan) -> BTreeMap<String, AnalysisCoverage> {
    let status = if scan.limitations.is_empty() {
        CoverageStatus::Observed
    } else {
        CoverageStatus::Partial
    };
    BTreeMap::from([(
        ANALYSIS_UNITY.into(),
        AnalysisCoverage {
            status,
            scanned_files: scan.assets,
            languages: BTreeMap::from([(
                "unity".into(),
                LanguageCoverage {
                    status,
                    files: scan.assets,
                    functions: 0,
                    capabilities: BTreeMap::new(),
                    limitations: scan.limitations.clone(),
                },
            )]),
            rules: RULES
                .iter()
                .map(|rule| {
                    let (name, count, unit) = match rule.observation {
                        ObservationKind::Assets => {
                            ("unity_assets_scanned", scan.assets, "unity_asset")
                        }
                        ObservationKind::Assemblies => (
                            "unity_assemblies_scanned",
                            scan.assemblies,
                            "unity_assembly",
                        ),
                    };
                    (
                        unity_id(rule.name),
                        RuleExecution {
                            status,
                            maturity: "experimental".into(),
                            enabled_source: reforge_schema::RuleActivation::Internal,
                            observations: vec![CoverageObservation {
                                name: name.into(),
                                count,
                                unit: unit.into(),
                            }],
                            limitations: scan.limitations.clone(),
                        },
                    )
                })
                .collect(),
            limitations: scan.limitations.clone(),
        },
    )])
}

include!("projection.rs");
include!("scanning.rs");
