use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;

use crate::model::Rule;

/// Unified pure path-based test-file classifier (zero filesystem probing).
pub fn is_test_path(path: &Path) -> bool {
    crate::index::is_test_path(path)
}

pub const ARCHITECTURE_CONTRACT_RULE: &str = Rule::ArchitectureContract.rule_id();
pub const ANTI_GAMING_RULE: &str = Rule::AntiGaming.rule_id();
pub const LONG_FUNCTION_RULE: &str = Rule::LongFunction.rule_id();
pub const COMPLEX_FUNCTION_RULE: &str = Rule::ComplexFunction.rule_id();
pub const DEPENDENCY_CYCLE_RULE: &str = Rule::DependencyCycle.rule_id();

pub const SHARED_REUSE_RULES: &[&str] = &[Rule::DuplicateFile.rule_id()];

pub const EXTRA_CROSS_FILE_RULES: &[&str] = &[Rule::DependencyCycle.rule_id()];

pub const SYMBOL_BODY_RULES: &[&str] = &[
    Rule::ComplexFunction.rule_id(),
    Rule::DeepNesting.rule_id(),
    Rule::AntiGaming.rule_id(),
    Rule::LargeType.rule_id(),
    Rule::ArchitectureContract.rule_id(),
];

pub const FILE_GROWTH_RULES: &[&str] = &[Rule::LargeFile.rule_id()];

const STARTER_PROFILE_RULES: &[Rule] = &[
    Rule::LargeFile,
    Rule::LongFunction,
    Rule::DependencyCycle,
    Rule::DuplicateFile,
];

const AGENT_GUARD_EXTRA_RULES: &[Rule] = &[
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::LargeType,
    Rule::RedefinedName,
    Rule::AntiGaming,
    Rule::ArchitectureContract,
    Rule::ArtificialFragmentation,
];

/// Expand a named `[rules] profile` (`"starter"`, `"agent-guard"`, or `"full"`)
/// into its canonical rule IDs.
pub fn profile_rules(profile: &str) -> Option<Vec<String>> {
    match profile {
        "starter" => Some(
            STARTER_PROFILE_RULES
                .iter()
                .map(|rule| rule.rule_id().to_owned())
                .collect(),
        ),
        "agent-guard" => Some(
            STARTER_PROFILE_RULES
                .iter()
                .chain(AGENT_GUARD_EXTRA_RULES.iter())
                .map(|rule| rule.rule_id().to_owned())
                .collect(),
        ),
        "full" => {
            let mut rules = crate::manifest::rule_registry()
                .iter()
                .map(|spec| spec.rule.clone())
                .collect::<Vec<_>>();
            rules.sort();
            Some(rules)
        }
        _ => None,
    }
}

pub(super) fn ignored_relative_paths(
    patterns: &[String],
    paths: &[String],
) -> Result<BTreeSet<String>> {
    if patterns.is_empty() {
        return Ok(BTreeSet::new());
    }
    let ignores = crate::scan::IgnorePaths::new(patterns)?;
    let root = Path::new("");
    Ok(paths
        .iter()
        .filter(|path| {
            let normalized = crate::pathing::normalize_control_path(path);
            ignores.matches(Path::new(&normalized), root)
        })
        .cloned()
        .collect())
}
