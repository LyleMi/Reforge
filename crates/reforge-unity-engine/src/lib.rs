//! Independent producer for Reforge's experimental Unity analysis.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use reforge_schema::{
    ANALYSIS_UNITY, AnalysisCoverage, CoverageLimitation, CoverageObservation, CoverageStatus,
    LanguageCoverage, Producer, Report, ReportInput, RuleExecution, SuppressionSummary, Target,
    default_provenance,
};
use serde::Deserialize;

mod assembly_scanning;
mod asset_scanning;
mod csharp_scanning;
mod projection;
mod scan_support;
mod scanning;

#[cfg(test)]
mod tests;

pub(crate) const ZERO_GUID: &str = "00000000000000000000000000000000";
pub(crate) const LIFECYCLE_METHODS: &[&str] = &[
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
pub(crate) struct RuleDef {
    pub(crate) name: &'static str,
    pub(crate) family: &'static str,
    pub(crate) subject: SubjectKind,
    pub(crate) observation: ObservationKind,
    pub(crate) description: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) enum SubjectKind {
    File,
    Symbol,
    Group,
}

#[derive(Clone, Copy)]
pub(crate) enum ObservationKind {
    Assets,
    Assemblies,
}

macro_rules! unity_rules {
    ($(($name:expr, $family:expr, $subject:ident, $observation:ident, $description:expr)),* $(,)?) => {
        pub(crate) const RULES: &[RuleDef] = &[$(RuleDef {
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
                "rule": projection::unity_id(rule.name),
                "analysis": ANALYSIS_UNITY,
                "family": projection::unity_id(rule.family),
                "subject": match rule.subject {
                    SubjectKind::File => "file",
                    SubjectKind::Symbol => "symbol",
                    SubjectKind::Group => "group",
                },
                "observation": { "source": source, "unit": unit },
                "description": rule.description,
                "guidance": projection::guidance(rule.family),
                "languages": ["unity"],
                "measurements": ["group.size"],
            })
        })
        .collect()
}

#[derive(Debug)]
pub(crate) struct Detection {
    pub(crate) rule: &'static str,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) message: String,
    pub(crate) value: usize,
    pub(crate) threshold: usize,
    pub(crate) related: Vec<(String, String)>,
}

impl Detection {
    pub(crate) fn new(
        rule: &'static str,
        path: impl Into<String>,
        line: usize,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule,
            path: path.into(),
            line,
            message: message.into(),
            value: 1,
            threshold: 1,
            related: Vec::new(),
        }
    }

    pub(crate) fn with_metric(mut self, value: usize, threshold: usize) -> Self {
        self.value = value;
        self.threshold = threshold;
        self
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Asmdef {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) references: Vec<String>,
    #[serde(default)]
    pub(crate) include_platforms: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Assembly {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) references: Vec<String>,
    pub(crate) editor_only: bool,
    pub(crate) guid: Option<String>,
}

#[derive(Default)]
pub(crate) struct Scan {
    pub(crate) detections: Vec<Detection>,
    pub(crate) limitations: Vec<CoverageLimitation>,
    pub(crate) assets: usize,
    pub(crate) assemblies: usize,
}

impl Scan {
    pub(crate) fn push_metric(
        &mut self,
        rule: &'static str,
        path: impl Into<String>,
        message: impl Into<String>,
        metric: (usize, usize),
    ) {
        self.detections
            .push(Detection::new(rule, path, 1, message).with_metric(metric.0, metric.1));
    }

    pub(crate) fn push_at(
        &mut self,
        rule: &'static str,
        path: impl Into<String>,
        line: usize,
        message: impl Into<String>,
    ) {
        self.detections.push(Detection::new(rule, path, line, message));
    }

    pub(crate) fn push_simple(
        &mut self,
        rule: &'static str,
        path: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.push_at(rule, path, 1, message);
    }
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

    let scan = scanning::scan_project(&root, &options.config)?;
    let coverage = unity_coverage(&scan);
    let issues = projection::project_issues(scan.detections);
    let provenance = default_provenance(&coverage, &issues);
    let reported_root = if options.reproducible {
        ".".into()
    } else {
        projection::normalize_path_text(&root.to_string_lossy())
    };
    Ok(Report::new(ReportInput {
        producer: Producer {
            name: "reforge.unity".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            revision: option_env!("REFORGE_BUILD_REVISION").map(str::to_owned),
        },
        target: Target {
            root: reported_root,
            workspace_identity: projection::workspace_identity(&root),
            source_revision: projection::git(&root, &["rev-parse", "HEAD"]),
        },
        provenance,
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    }))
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
                        projection::unity_id(rule.name),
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
