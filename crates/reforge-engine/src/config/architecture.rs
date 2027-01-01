use anyhow::{Result, bail};
use globset::GlobBuilder;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct ArchitectureConfig {
    pub(crate) layers: Vec<LayerRuleConfig>,
    pub(crate) capabilities: Vec<CapabilityRuleConfig>,
    pub(crate) ratchets: SurfaceRatchets,
}

impl ArchitectureConfig {
    pub(crate) fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.capabilities.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct LayerRuleConfig {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) from: Vec<String>,
    #[serde(default)]
    pub(crate) forbid_import: Vec<String>,
    #[serde(default)]
    pub(crate) forbid_call: Vec<String>,
    #[serde(default)]
    pub(crate) exempt: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct CapabilityRuleConfig {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) owner_paths: Vec<String>,
    #[serde(default)]
    pub(crate) scope: Vec<String>,
    #[serde(default)]
    pub(crate) exempt: Vec<String>,
    #[serde(default)]
    pub(crate) forbid_imports: Vec<String>,
    #[serde(default)]
    pub(crate) forbid_calls: Vec<String>,
    #[serde(default)]
    pub(crate) forbid_ast_patterns: Vec<CapabilityAstPatternConfig>,
}

const fn default_min_pattern_matches() -> usize {
    3
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum CapabilityAstPatternConfig {
    DelimiterScannerLoop {
        literals: Vec<String>,
        #[serde(default = "default_min_pattern_matches", rename = "min-literals")]
        min_literals: usize,
    },
    LinePrefixParser {
        prefixes: Vec<String>,
        #[serde(default = "default_min_pattern_matches", rename = "min-prefixes")]
        min_prefixes: usize,
    },
    UntypedKeyAccess {
        keys: Vec<String>,
        #[serde(default = "default_min_pattern_matches", rename = "min-keys")]
        min_keys: usize,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct SurfaceRatchets {
    pub forbid_new_cli_flags: bool,
    pub forbid_new_env_vars: bool,
    pub forbid_new_compat_branches: bool,
}

impl SurfaceRatchets {
    pub const fn any_enabled(self) -> bool {
        self.forbid_new_cli_flags || self.forbid_new_env_vars || self.forbid_new_compat_branches
    }
}

pub(super) fn validate_architecture_config(config: &ArchitectureConfig) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for layer in &config.layers {
        validate_layer_rule(layer)?;
        validate_unique_name(&mut names, &layer.name)?;
    }
    for capability in &config.capabilities {
        validate_capability_rule(capability)?;
        validate_unique_name(&mut names, &capability.name)?;
    }
    Ok(())
}

fn validate_unique_name(names: &mut std::collections::BTreeSet<String>, name: &str) -> Result<()> {
    if !names.insert(name.to_string()) {
        bail!("duplicate architecture rule name `{name}`");
    }
    Ok(())
}

fn validate_layer_rule(layer: &LayerRuleConfig) -> Result<()> {
    if layer.name.trim().is_empty() {
        bail!("architecture.layers entries must declare a non-empty `name`");
    }
    if layer.from.is_empty() {
        bail!(
            "architecture.layers `{}` must declare at least one `from` glob",
            layer.name
        );
    }
    if layer.forbid_import.is_empty() && layer.forbid_call.is_empty() {
        bail!(
            "architecture.layers `{}` must declare `forbid-import` or `forbid-call`",
            layer.name
        );
    }
    if layer
        .forbid_import
        .iter()
        .any(|item| item.trim().is_empty())
    {
        bail!(
            "architecture.layers `{}` must not declare an empty `forbid-import` entry",
            layer.name
        );
    }
    if layer.forbid_call.iter().any(|item| item.trim().is_empty()) {
        bail!(
            "architecture.layers `{}` must not declare an empty `forbid-call` entry",
            layer.name
        );
    }
    validate_globs(&layer.from, "architecture.layers.from")?;
    validate_globs(&layer.exempt, "architecture.layers.exempt")
}

fn validate_capability_rule(capability: &CapabilityRuleConfig) -> Result<()> {
    if capability.name.trim().is_empty() {
        bail!("architecture.capabilities entries must declare a non-empty `name`");
    }
    if capability.owner_paths.is_empty() {
        bail!(
            "architecture.capabilities `{}` must declare at least one `owner-paths` glob",
            capability.name
        );
    }
    if capability.forbid_imports.is_empty()
        && capability.forbid_calls.is_empty()
        && capability.forbid_ast_patterns.is_empty()
    {
        bail!(
            "architecture.capabilities `{}` must declare `forbid-imports`, `forbid-calls`, or `forbid-ast-patterns`",
            capability.name
        );
    }
    if capability
        .forbid_imports
        .iter()
        .any(|item| item.trim().is_empty())
    {
        bail!(
            "architecture.capabilities `{}` must not declare an empty `forbid-imports` entry",
            capability.name
        );
    }
    if capability
        .forbid_calls
        .iter()
        .any(|item| item.trim().is_empty())
    {
        bail!(
            "architecture.capabilities `{}` must not declare an empty `forbid-calls` entry",
            capability.name
        );
    }
    validate_globs(
        &capability.owner_paths,
        "architecture.capabilities.owner-paths",
    )?;
    validate_globs(&capability.scope, "architecture.capabilities.scope")?;
    validate_globs(&capability.exempt, "architecture.capabilities.exempt")?;
    for pattern in &capability.forbid_ast_patterns {
        validate_capability_ast_pattern(&capability.name, pattern)?;
    }
    Ok(())
}

fn validate_capability_ast_pattern(
    rule_name: &str,
    pattern: &CapabilityAstPatternConfig,
) -> Result<()> {
    let (kind, items, field, min_required, min_field) = match pattern {
        CapabilityAstPatternConfig::DelimiterScannerLoop {
            literals,
            min_literals,
        } => (
            "delimiter-scanner-loop",
            literals.as_slice(),
            "literals",
            *min_literals,
            "min-literals",
        ),
        CapabilityAstPatternConfig::LinePrefixParser {
            prefixes,
            min_prefixes,
        } => (
            "line-prefix-parser",
            prefixes.as_slice(),
            "prefixes",
            *min_prefixes,
            "min-prefixes",
        ),
        CapabilityAstPatternConfig::UntypedKeyAccess { keys, min_keys } => (
            "untyped-key-access",
            keys.as_slice(),
            "keys",
            *min_keys,
            "min-keys",
        ),
    };
    if items.is_empty() || items.iter().any(String::is_empty) {
        bail!(
            "architecture.capabilities `{rule_name}` pattern `{kind}` must declare non-empty `{field}`"
        );
    }
    if min_required == 0 || min_required > items.len() {
        bail!(
            "architecture.capabilities `{rule_name}` pattern `{kind}` must declare `{min_field}` in 1..={}",
            items.len()
        );
    }
    Ok(())
}

fn validate_globs(patterns: &[String], field: &str) -> Result<()> {
    for pattern in patterns {
        let normalized = crate::pathing::normalize_glob_pattern(pattern);
        if normalized.is_empty() {
            bail!("invalid empty glob `{pattern}` in {field}");
        }
        if let Err(error) = GlobBuilder::new(&normalized)
            .backslash_escape(false)
            .build()
        {
            bail!("invalid glob `{pattern}` in {field}: {error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_capability_rules() {
        let config: ArchitectureConfig = toml::from_str(
            r#"
[[capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-ast-patterns = [
  { kind = "delimiter-scanner-loop", literals = ["\"", "'", "\\", "//"], min-literals = 3 },
  { kind = "line-prefix-parser", prefixes = ["use ", "mod ", "fn "] },
  { kind = "untyped-key-access", keys = ["rules.enable", "rules.disable", "codebase.preset"], min-keys = 2 },
]
"#,
        )
        .unwrap();
        assert!(!config.is_empty());
        assert_eq!(config.capabilities.len(), 1);
        validate_architecture_config(&config).unwrap();

        let serialized = serde_json::to_string(&config).unwrap();
        assert!(serialized.contains("min-literals"));
        assert!(serialized.contains("min-prefixes"));
        assert!(serialized.contains("min-keys"));
    }

    #[test]
    fn rejects_invalid_capability_rules() {
        let missing_owners: ArchitectureConfig = toml::from_str(
            r#"
[[capabilities]]
name = "bad-cap"
forbid-calls = ["parse_manual"]
"#,
        )
        .unwrap();
        assert!(
            validate_architecture_config(&missing_owners)
                .unwrap_err()
                .to_string()
                .contains("owner-paths")
        );

        let missing_constraints: ArchitectureConfig = toml::from_str(
            r#"
[[capabilities]]
name = "empty-cap"
owner-paths = ["src/lang/**"]
"#,
        )
        .unwrap();
        assert!(
            validate_architecture_config(&missing_constraints)
                .unwrap_err()
                .to_string()
                .contains("forbid-ast-patterns")
        );

        let zero_threshold: ArchitectureConfig = toml::from_str(
            r#"
[[capabilities]]
name = "zero-threshold"
owner-paths = ["src/lang/**"]
forbid-ast-patterns = [
  { kind = "untyped-key-access", keys = ["a", "b"], min-keys = 0 },
]
"#,
        )
        .unwrap();
        assert!(
            validate_architecture_config(&zero_threshold)
                .unwrap_err()
                .to_string()
                .contains("min-keys")
        );
    }

    #[test]
    fn rejects_empty_after_normalization_globs_and_accepts_normalized_variants() {
        for bad in ["", "/", "./", r"\", "././"] {
            let cfg: ArchitectureConfig = toml::from_str(&format!(
                r#"
[[layers]]
name = "empty-glob"
from = [{bad:?}]
forbid-import = ["crate::cli"]
"#
            ))
            .unwrap();
            let err = validate_architecture_config(&cfg).unwrap_err().to_string();
            assert!(
                err.contains("invalid empty glob"),
                "expected empty-glob rejection for {bad:?}, got: {err}"
            );
        }

        let valid: ArchitectureConfig = toml::from_str(
            r#"
[[layers]]
name = "normalized-glob"
from = ["./src\\core/**/"]
forbid-import = ["crate::cli"]
"#,
        )
        .unwrap();
        validate_architecture_config(&valid).unwrap();
    }
}
