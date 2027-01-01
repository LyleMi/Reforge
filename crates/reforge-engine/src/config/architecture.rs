use anyhow::{Result, bail};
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

    pub(crate) fn normalized_policy(&self) -> String {
        let mut normalized = self.clone();
        normalized.ratchets = Default::default();
        for layer in &mut normalized.layers {
            normalize_glob_list(&mut layer.from);
            sort_and_dedup(&mut layer.forbid_import);
            sort_and_dedup(&mut layer.forbid_call);
            normalize_glob_list(&mut layer.exempt);
        }
        normalized.layers.sort_by(|a, b| a.name.cmp(&b.name));
        for cap in &mut normalized.capabilities {
            normalize_glob_list(&mut cap.owner_paths);
            normalize_glob_list(&mut cap.scope);
            normalize_glob_list(&mut cap.exempt);
            sort_and_dedup(&mut cap.forbid_imports);
            sort_and_dedup(&mut cap.forbid_calls);
            for pattern in &mut cap.forbid_ast_patterns {
                sort_and_dedup(pattern.items_mut());
            }
            cap.forbid_ast_patterns
                .sort_by(|a, b| ast_pattern_sort_key(a).cmp(&ast_pattern_sort_key(b)));
            cap.forbid_ast_patterns.dedup();
        }
        normalized.capabilities.sort_by(|a, b| a.name.cmp(&b.name));
        serde_json::to_string(&normalized).expect("ArchitectureConfig is JSON-serializable")
    }
}

fn sort_and_dedup<T: Ord>(items: &mut Vec<T>) {
    items.sort();
    items.dedup();
}

fn normalize_glob_list(items: &mut Vec<String>) {
    for item in items.iter_mut() {
        *item = crate::pathing::normalize_glob_pattern(item);
    }
    sort_and_dedup(items);
}

fn ast_pattern_sort_key(
    pattern: &CapabilityAstPatternConfig,
) -> (CapabilityAstPatternKind, usize, &[String]) {
    let (items, min_required) = pattern.parts();
    (pattern.kind(), min_required, items)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CapabilityAstPatternKind {
    DelimiterScannerLoop,
    LinePrefixParser,
    UntypedKeyAccess,
}

impl CapabilityAstPatternKind {
    pub(crate) const fn meta(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::DelimiterScannerLoop => ("delimiter-scanner-loop", "literals", "min-literals"),
            Self::LinePrefixParser => ("line-prefix-parser", "prefixes", "min-prefixes"),
            Self::UntypedKeyAccess => ("untyped-key-access", "keys", "min-keys"),
        }
    }

    pub(crate) const fn kind_name(self) -> &'static str {
        self.meta().0
    }
}

impl CapabilityAstPatternConfig {
    pub(crate) const fn kind(&self) -> CapabilityAstPatternKind {
        match self {
            Self::DelimiterScannerLoop { .. } => CapabilityAstPatternKind::DelimiterScannerLoop,
            Self::LinePrefixParser { .. } => CapabilityAstPatternKind::LinePrefixParser,
            Self::UntypedKeyAccess { .. } => CapabilityAstPatternKind::UntypedKeyAccess,
        }
    }

    pub(crate) fn parts(&self) -> (&[String], usize) {
        match self {
            Self::DelimiterScannerLoop {
                literals,
                min_literals,
            } => (literals, *min_literals),
            Self::LinePrefixParser {
                prefixes,
                min_prefixes,
            } => (prefixes, *min_prefixes),
            Self::UntypedKeyAccess { keys, min_keys } => (keys, *min_keys),
        }
    }

    pub(crate) const fn kind_name(&self) -> &'static str {
        self.kind().kind_name()
    }

    pub(crate) fn items(&self) -> &[String] {
        self.parts().0
    }

    fn items_mut(&mut self) -> &mut Vec<String> {
        match self {
            Self::DelimiterScannerLoop { literals, .. } => literals,
            Self::LinePrefixParser { prefixes, .. } => prefixes,
            Self::UntypedKeyAccess { keys, .. } => keys,
        }
    }

    pub(crate) fn min_required(&self) -> usize {
        self.parts().1
    }

    pub(crate) const fn schema_field_names(&self) -> (&'static str, &'static str) {
        let (_, items, min_items) = self.kind().meta();
        (items, min_items)
    }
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

fn validate_non_empty_entries(
    section: &str,
    rule_name: &str,
    field: &str,
    entries: &[String],
) -> Result<()> {
    if entries.iter().any(|item| item.trim().is_empty()) {
        bail!("{section} `{rule_name}` must not declare an empty `{field}` entry");
    }
    Ok(())
}

struct ContractValidationSpec<'a> {
    section: &'static str,
    name: &'a str,
    primary_glob_field: &'static str,
    primary_globs: &'a [String],
    has_constraints: bool,
    constraint_hint: &'static str,
    non_empty_lists: &'a [(&'static str, &'a [String])],
    glob_lists: &'a [(&'static str, &'a [String])],
}

impl ContractValidationSpec<'_> {
    fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            bail!("{} entries must declare a non-empty `name`", self.section);
        }
        if self.primary_globs.is_empty() {
            bail!(
                "{} `{}` must declare at least one `{}` glob",
                self.section,
                self.name,
                self.primary_glob_field
            );
        }
        if !self.has_constraints {
            bail!(
                "{} `{}` must declare {}",
                self.section,
                self.name,
                self.constraint_hint
            );
        }
        for &(field, entries) in self.non_empty_lists {
            validate_non_empty_entries(self.section, self.name, field, entries)?;
        }
        for &(field, patterns) in self.glob_lists {
            validate_globs(patterns, field)?;
        }
        Ok(())
    }
}

fn validate_layer_rule(layer: &LayerRuleConfig) -> Result<()> {
    ContractValidationSpec {
        section: "architecture.layers",
        name: &layer.name,
        primary_glob_field: "from",
        primary_globs: &layer.from,
        has_constraints: !layer.forbid_import.is_empty() || !layer.forbid_call.is_empty(),
        constraint_hint: "`forbid-import` or `forbid-call`",
        non_empty_lists: &[
            ("forbid-import", &layer.forbid_import),
            ("forbid-call", &layer.forbid_call),
        ],
        glob_lists: &[
            ("architecture.layers.from", &layer.from),
            ("architecture.layers.exempt", &layer.exempt),
        ],
    }
    .validate()
}

fn validate_capability_rule(capability: &CapabilityRuleConfig) -> Result<()> {
    ContractValidationSpec {
        section: "architecture.capabilities",
        name: &capability.name,
        primary_glob_field: "owner-paths",
        primary_globs: &capability.owner_paths,
        has_constraints: !capability.forbid_imports.is_empty()
            || !capability.forbid_calls.is_empty()
            || !capability.forbid_ast_patterns.is_empty(),
        constraint_hint: "`forbid-imports`, `forbid-calls`, or `forbid-ast-patterns`",
        non_empty_lists: &[
            ("forbid-imports", &capability.forbid_imports),
            ("forbid-calls", &capability.forbid_calls),
        ],
        glob_lists: &[
            (
                "architecture.capabilities.owner-paths",
                &capability.owner_paths,
            ),
            ("architecture.capabilities.scope", &capability.scope),
            ("architecture.capabilities.exempt", &capability.exempt),
        ],
    }
    .validate()?;
    for pattern in &capability.forbid_ast_patterns {
        validate_capability_ast_pattern(&capability.name, pattern)?;
    }
    Ok(())
}

fn validate_capability_ast_pattern(
    rule_name: &str,
    pattern: &CapabilityAstPatternConfig,
) -> Result<()> {
    let kind = pattern.kind_name();
    let items = pattern.items();
    let (field, min_field) = pattern.schema_field_names();
    let min_required = pattern.min_required();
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
        if let Err(error) = crate::pathing::compile_architecture_glob(pattern) {
            bail!("{error} in {field}");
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
