use anyhow::{Result, bail};
use globset::Glob;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct ArchitectureConfig {
    pub(crate) layers: Vec<LayerRuleConfig>,
    pub(crate) owners: Vec<OwnerRuleConfig>,
    pub(crate) effects: Vec<EffectRuleConfig>,
    pub(crate) ratchets: SurfaceRatchetConfig,
}

impl ArchitectureConfig {
    pub(crate) fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.owners.is_empty() && self.effects.is_empty()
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
pub(crate) struct OwnerRuleConfig {
    pub(crate) name: String,
    pub(crate) resource: String,
    #[serde(default)]
    pub(crate) ops: Vec<String>,
    #[serde(default)]
    pub(crate) allowed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct EffectRuleConfig {
    pub(crate) name: String,
    pub(crate) entry: String,
    #[serde(default)]
    pub(crate) forbid: Vec<String>,
    #[serde(default)]
    pub(crate) require_guard: Vec<String>,
    #[serde(default)]
    pub(crate) exempt: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) struct SurfaceRatchetConfig {
    pub(crate) forbid_new_cli_flags: bool,
    pub(crate) forbid_new_env_vars: bool,
    pub(crate) forbid_new_compat_branches: bool,
}

pub(super) fn validate_architecture_config(config: &ArchitectureConfig) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for layer in &config.layers {
        validate_layer_rule(layer)?;
        validate_unique_name(&mut names, &layer.name)?;
    }
    for owner in &config.owners {
        validate_owner_rule(owner)?;
        validate_unique_name(&mut names, &owner.name)?;
    }
    for effect in &config.effects {
        validate_effect_rule(effect)?;
        validate_unique_name(&mut names, &effect.name)?;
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
    validate_globs(&layer.from, "architecture.layers.from")?;
    validate_globs(&layer.exempt, "architecture.layers.exempt")
}

fn validate_owner_rule(owner: &OwnerRuleConfig) -> Result<()> {
    if owner.name.trim().is_empty() || owner.resource.trim().is_empty() {
        bail!("architecture.owners entries must declare non-empty `name` and `resource`");
    }
    if owner.allowed.is_empty() {
        bail!(
            "architecture.owners `{}` must declare at least one `allowed` glob",
            owner.name
        );
    }
    for op in &owner.ops {
        if !matches!(op.to_ascii_lowercase().as_str(), "read" | "write") {
            bail!(
                "invalid operation `{op}` in architecture.owners `{}`; expected `read` or `write`",
                owner.name
            );
        }
    }
    Glob::new(&owner.resource)?;
    validate_globs(&owner.allowed, "architecture.owners.allowed")
}

fn validate_effect_rule(effect: &EffectRuleConfig) -> Result<()> {
    if effect.name.trim().is_empty() || effect.entry.trim().is_empty() {
        bail!("architecture.effects entries must declare non-empty `name` and `entry`");
    }
    validate_effect_constraints(effect)?;
    validate_effect_entry(effect)?;
    for forbidden in &effect.forbid {
        if !matches!(forbidden.as_str(), "db_write" | "file_write" | "any_write") {
            bail!(
                "invalid forbid effect `{forbidden}` in architecture.effects `{}`; expected `db_write`, `file_write`, or `any_write`",
                effect.name
            );
        }
    }
    validate_globs(&effect.exempt, "architecture.effects.exempt")
}

fn validate_effect_constraints(effect: &EffectRuleConfig) -> Result<()> {
    if effect.forbid.is_empty() && effect.require_guard.is_empty() {
        bail!(
            "architecture.effects `{}` must declare `forbid` or `require-guard`",
            effect.name
        );
    }
    if effect
        .require_guard
        .iter()
        .any(|guard| guard.trim().is_empty())
    {
        bail!(
            "architecture.effects `{}` must not declare an empty `require-guard` entry",
            effect.name
        );
    }
    Ok(())
}

fn validate_effect_entry(effect: &EffectRuleConfig) -> Result<()> {
    if let Some(verb) = effect.entry.strip_prefix("http:") {
        if !matches!(
            verb.to_ascii_uppercase().as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "WRITE" | "ANY" | "*"
        ) {
            bail!(
                "invalid http selector `{}` in architecture.effects `{}`",
                effect.entry,
                effect.name
            );
        }
        return Ok(());
    }
    Glob::new(&effect.entry)?;
    Ok(())
}

fn validate_globs(patterns: &[String], field: &str) -> Result<()> {
    for pattern in patterns {
        if let Err(error) = Glob::new(pattern) {
            bail!("invalid glob `{pattern}` in {field}: {error}");
        }
    }
    Ok(())
}
