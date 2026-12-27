use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::io::sha256_file;
use crate::model::{CorpusManifest, Matrix, StratumThresholds};

const REQUIRED_LANGUAGES: [&str; 5] = ["javascript", "python", "rust", "tsx", "typescript"];

pub(crate) fn load_corpus(path: &Path) -> Result<CorpusManifest> {
    let input = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let manifest = toml::from_str::<CorpusManifest>(&input)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    validate_corpus(&manifest)?;
    Ok(manifest)
}

pub(crate) fn validate_corpus(manifest: &CorpusManifest) -> Result<()> {
    validate_manifest_header(manifest)?;
    validate_collection_metadata(manifest)?;
    let repo_counts = validate_repositories(manifest)?;
    let languages: BTreeSet<&str> = repo_counts.keys().copied().collect();
    let required = BTreeSet::from(REQUIRED_LANGUAGES);
    if languages != required {
        bail!(
            "calibration corpus languages must be exactly {}; found {}",
            REQUIRED_LANGUAGES.join(", "),
            languages.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    validate_strata(manifest, &repo_counts)?;
    Ok(())
}

fn validate_manifest_header(manifest: &CorpusManifest) -> Result<()> {
    if manifest.version != 1 {
        bail!(
            "unsupported calibration corpus version {}",
            manifest.version
        );
    }
    if manifest.report_schema != reforge_schema::REPORT_SCHEMA_VERSION {
        bail!(
            "calibration corpus report schema {} does not match schema {}",
            manifest.report_schema,
            reforge_schema::REPORT_SCHEMA_VERSION
        );
    }
    if manifest.frozen_at.trim().is_empty() {
        bail!("calibration corpus frozen-at must not be empty");
    }
    if manifest.repositories.is_empty() {
        bail!("calibration corpus must contain pinned repositories");
    }
    Ok(())
}

fn validate_repositories(manifest: &CorpusManifest) -> Result<BTreeMap<&str, usize>> {
    let mut repositories = BTreeSet::new();
    let mut language_counts = BTreeMap::new();
    for entry in &manifest.repositories {
        validate_repository(entry)?;
        if !repositories.insert(entry.repository.as_str()) {
            bail!("duplicate corpus repository `{}`", entry.repository);
        }
        *language_counts.entry(entry.language.as_str()).or_insert(0) += 1;
    }
    Ok(language_counts)
}

fn validate_strata(manifest: &CorpusManifest, repo_counts: &BTreeMap<&str, usize>) -> Result<()> {
    let required = BTreeSet::from(REQUIRED_LANGUAGES);
    let declared: BTreeSet<&str> = manifest.strata.keys().map(String::as_str).collect();
    if declared != required {
        bail!(
            "calibration corpus strata must declare exactly {}; found {}",
            REQUIRED_LANGUAGES.join(", "),
            declared.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    for (language, thresholds) in &manifest.strata {
        let count = repo_counts.get(language.as_str()).copied().unwrap_or(0);
        validate_stratum(language, *thresholds, count)?;
    }
    Ok(())
}

fn validate_stratum(
    language: &str,
    thresholds: StratumThresholds,
    repo_count: usize,
) -> Result<()> {
    validate_stratum_counts(language, thresholds, repo_count)?;
    validate_stratum_share(language, thresholds)
}

fn validate_stratum_counts(
    language: &str,
    thresholds: StratumThresholds,
    repo_count: usize,
) -> Result<()> {
    if thresholds.min_candidate_sites == 0 || thresholds.min_quiet_sites == 0 {
        bail!("stratum `{language}` site thresholds must be positive");
    }
    if thresholds.min_candidate_repositories == 0
        || thresholds.min_candidate_repositories > repo_count
    {
        bail!(
            "stratum `{language}` requires {} candidate repositories but corpus only pins {repo_count}",
            thresholds.min_candidate_repositories
        );
    }
    if thresholds.min_quiet_repositories == 0 || thresholds.min_quiet_repositories > repo_count {
        bail!(
            "stratum `{language}` requires {} quiet repositories but corpus only pins {repo_count}",
            thresholds.min_quiet_repositories
        );
    }
    Ok(())
}

fn validate_stratum_share(language: &str, thresholds: StratumThresholds) -> Result<()> {
    if !thresholds.max_repository_share.is_finite()
        || thresholds.max_repository_share <= 0.0
        || thresholds.max_repository_share > 1.0
    {
        bail!(
            "stratum `{language}` max-repository-share must be in (0.0, 1.0], found {}",
            thresholds.max_repository_share
        );
    }
    let min_achievable_share = 1.0 / (thresholds.min_candidate_repositories as f64);
    if thresholds.max_repository_share + 1e-9 < min_achievable_share {
        bail!(
            "stratum `{language}` max-repository-share {} is mathematically unsatisfiable with {} required repositories (minimum possible share is {min_achievable_share:.4})",
            thresholds.max_repository_share,
            thresholds.min_candidate_repositories
        );
    }
    Ok(())
}

fn validate_repository(entry: &crate::model::CorpusRepository) -> Result<()> {
    if !valid_repository(&entry.repository) {
        bail!(
            "corpus repository `{}` must use an owner/name identifier",
            entry.repository
        );
    }
    if !crate::io::is_lowercase_hex(&entry.commit, 40) {
        bail!(
            "corpus repository `{}` must pin a lowercase 40-character commit",
            entry.repository
        );
    }
    if entry.license.trim().is_empty() {
        bail!(
            "corpus repository `{}` must declare a license",
            entry.repository
        );
    }
    Ok(())
}

fn validate_collection_metadata(manifest: &CorpusManifest) -> Result<()> {
    let metadata = &manifest.collection;
    for (name, value) in [
        ("clone-command", &metadata.clone_command),
        ("codebase-command", &metadata.codebase_command),
        ("dataflow-command", &metadata.dataflow_command),
        ("combined-command", &metadata.combined_command),
        ("reports", &metadata.reports),
    ] {
        if value.trim().is_empty() {
            bail!("calibration corpus collection.{name} must not be empty");
        }
    }
    for (name, value) in [
        ("codebase-command", &metadata.codebase_command),
        ("dataflow-command", &metadata.dataflow_command),
        ("combined-command", &metadata.combined_command),
    ] {
        if !value.contains("--config calibration/reforge.toml") {
            bail!("calibration corpus collection.{name} must pass `--config calibration/reforge.toml`");
        }
    }
    Ok(())
}

fn valid_repository(value: &str) -> bool {
    value
        .split_once('/')
        .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'))
        && !value.chars().any(char::is_whitespace)
}

pub(crate) fn corpus_matrix(manifest: &CorpusManifest) -> Matrix {
    Matrix {
        include: manifest.repositories.clone(),
    }
}

pub(crate) fn corpus_digest(path: &Path) -> Result<String> {
    sha256_file(path)
}
