use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;

use crate::execution::ThresholdSettings;

/// Canonical preset threshold values exported directly from `ThresholdSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresetDefaults {
    pub integers: &'static [(&'static str, i64)],
    pub function_similarity: f64,
}

macro_rules! preset_integer_table {
    ($settings:expr) => {
        &[
            (
                "codebase.max-file-lines",
                $settings.file.max_file_lines as i64,
            ),
            (
                "codebase.max-dir-files",
                $settings.file.max_dir_files as i64,
            ),
            (
                "codebase.min-similar-functions",
                $settings.similarity.min_similar_functions as i64,
            ),
            (
                "codebase.min-function-tokens",
                $settings.similarity.min_function_tokens as i64,
            ),
            (
                "codebase.max-function-lines",
                $settings.structure.max_function_lines as i64,
            ),
            (
                "codebase.max-function-complexity",
                $settings.structure.max_function_complexity as i64,
            ),
            (
                "codebase.max-nesting-depth",
                $settings.structure.max_nesting_depth as i64,
            ),
            (
                "codebase.max-function-parameters",
                $settings.structure.max_function_parameters as i64,
            ),
            (
                "codebase.max-type-lines",
                $settings.structure.max_type_lines as i64,
            ),
            (
                "codebase.max-type-members",
                $settings.structure.max_type_members as i64,
            ),
            (
                "codebase.max-imports",
                $settings.structure.max_imports as i64,
            ),
            (
                "codebase.max-public-items",
                $settings.structure.max_public_items as i64,
            ),
            (
                "codebase.max-functions-per-file",
                $settings.structure.max_functions_per_file as i64,
            ),
            (
                "codebase.max-functions-per-100-lines",
                $settings.structure.max_functions_per_100_lines as i64,
            ),
            (
                "codebase.max-small-function-ratio",
                $settings.structure.max_small_function_ratio as i64,
            ),
            (
                "codebase.min-module-functions",
                $settings.structure.min_module_functions as i64,
            ),
            (
                "codebase.min-clustered-function-percent",
                $settings.structure.min_clustered_function_percent as i64,
            ),
            (
                "codebase.min-repeated-literal-occurrences",
                $settings.repetition.min_repeated_literal_occurrences as i64,
            ),
            (
                "codebase.min-data-clump-occurrences",
                $settings.repetition.min_data_clump_occurrences as i64,
            ),
        ]
    };
}

const STRICT_INT_THRESHOLDS: &[(&str, i64)] = preset_integer_table!(ThresholdSettings::STRICT);
const BALANCED_INT_THRESHOLDS: &[(&str, i64)] = preset_integer_table!(ThresholdSettings::BALANCED);
const RELAXED_INT_THRESHOLDS: &[(&str, i64)] = preset_integer_table!(ThresholdSettings::RELAXED);

/// Return canonical threshold defaults for a named codebase preset
/// (`"strict"`, `"balanced"`, or `"relaxed"`).
pub fn preset_defaults(preset: &str) -> Option<PresetDefaults> {
    match preset {
        "strict" => Some(PresetDefaults {
            integers: STRICT_INT_THRESHOLDS,
            function_similarity: ThresholdSettings::STRICT.similarity.function_similarity,
        }),
        "balanced" => Some(PresetDefaults {
            integers: BALANCED_INT_THRESHOLDS,
            function_similarity: ThresholdSettings::BALANCED.similarity.function_similarity,
        }),
        "relaxed" => Some(PresetDefaults {
            integers: RELAXED_INT_THRESHOLDS,
            function_similarity: ThresholdSettings::RELAXED.similarity.function_similarity,
        }),
        _ => None,
    }
}

/// Unified pure path-based test-file classifier (zero filesystem probing).
pub fn is_test_path(path: &Path) -> bool {
    crate::index::is_test_path(path)
}

const STARTER_PROFILE_RULES: &[&str] = &[
    "reforge.codebase.large_file",
    "reforge.codebase.long_function",
    "reforge.codebase.dependency_cycle",
    "reforge.codebase.similar_functions",
];

const AGENT_GUARD_EXTRA_RULES: &[&str] = &[
    "reforge.codebase.shadowed_abstraction",
    "reforge.codebase.parallel_implementation",
    "reforge.codebase.duplicate_type_shape",
    "reforge.codebase.duplicate_file",
    "reforge.codebase.redefined_name",
    "reforge.codebase.adapter_boundary_bypass",
    "reforge.codebase.vocabulary_drift",
    "reforge.codebase.split_resource_ownership",
    "reforge.codebase.ignored_boundary_input",
    "reforge.codebase.deviant_entry_guard",
    "reforge.codebase.anti_gaming",
    "reforge.codebase.architecture_contract",
];

/// Expand a named `[rules] profile` (`"starter"`, `"agent-guard"`, or `"full"`)
/// into its canonical rule IDs.
pub fn profile_rules(profile: &str) -> Option<Vec<String>> {
    match profile {
        "starter" => Some(
            STARTER_PROFILE_RULES
                .iter()
                .map(|rule| (*rule).to_owned())
                .collect(),
        ),
        "agent-guard" => Some(
            STARTER_PROFILE_RULES
                .iter()
                .chain(AGENT_GUARD_EXTRA_RULES.iter())
                .map(|rule| (*rule).to_owned())
                .collect(),
        ),
        "full" => {
            let mut rules = crate::detectors::manifest::rule_registry()
                .iter()
                .map(|spec| spec.rule.clone())
                .collect::<Vec<_>>();
            rules.sort();
            Some(rules)
        }
        _ => None,
    }
}

pub fn has_declared_architecture_contracts(value: &toml::Value) -> bool {
    value
        .get("architecture")
        .cloned()
        .and_then(|arch| {
            arch.try_into::<crate::scan::config::ArchitectureConfig>()
                .ok()
        })
        .is_some_and(|arch| !arch.is_empty())
}

pub fn ignored_relative_paths(patterns: &[String], paths: &[String]) -> Result<BTreeSet<String>> {
    if patterns.is_empty() {
        return Ok(BTreeSet::new());
    }
    let ignores = crate::scan::IgnorePaths::new(patterns)?;
    let root = Path::new("");
    Ok(paths
        .iter()
        .filter(|path| ignores.matches(Path::new(path.as_str()), root))
        .cloned()
        .collect())
}
