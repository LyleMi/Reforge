use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use reforge_engine::api::Analysis;

use crate::corpus::{corpus_digest, load_corpus};
use crate::io::read_json;
use crate::model::{
    CalibrationSummary, DimensionSummary, GroupSummary, PromotionVerification, Rate, ReportAudit,
    StratumThresholds,
};
use crate::statistics::{dimension_meets_agreement, threshold_failures, wilson_lower};
use crate::validation::DIMENSIONS;

const METRIC_TOLERANCE: f64 = 1e-6;

pub(crate) fn verify_promotion(
    corpus_path: &Path,
    audit_paths: &[PathBuf],
    summary_paths: &[PathBuf],
) -> Result<PromotionVerification> {
    let manifest = load_corpus(corpus_path)?;
    let expected_corpus_digest = corpus_digest(corpus_path)?;
    let audits = audit_paths
        .iter()
        .map(|path| read_json::<ReportAudit>(path))
        .collect::<Result<Vec<_>>>()?;
    let report_digest = validate_audits(&manifest, &expected_corpus_digest, &audits)?;
    let summaries = summary_paths
        .iter()
        .map(|path| read_json::<CalibrationSummary>(path))
        .collect::<Result<Vec<_>>>()?;
    validate_summaries(
        &summaries,
        &expected_corpus_digest,
        report_digest.as_deref(),
    )?;

    let promoted = promoted_rule_languages();
    validate_promoted_evidence(&promoted, &summaries, &manifest.strata)?;

    Ok(PromotionVerification {
        verification_schema_version: 1,
        corpus_digest: expected_corpus_digest,
        audited_repositories: audits.len(),
        promotion_candidates: promoted.len(),
    })
}

fn validate_promoted_evidence(
    promoted: &[(String, String)],
    summaries: &[CalibrationSummary],
    strata: &BTreeMap<String, StratumThresholds>,
) -> Result<()> {
    let eligible = summaries
        .iter()
        .flat_map(|summary| &summary.groups)
        .filter(|group| group.eligible_for_stable_advisory && group.failures.is_empty())
        .map(|group| ((group.rule.as_str(), group.language.as_str()), group))
        .collect::<BTreeMap<_, _>>();
    for (rule, language) in promoted {
        let group = eligible
            .get(&(rule.as_str(), language.as_str()))
            .with_context(|| {
                format!(
                    "promoted rule `{rule}` language `{language}` lacks eligible calibration evidence"
                )
            })?;
        let thresholds = strata
            .get(language.as_str())
            .copied()
            .unwrap_or_else(|| StratumThresholds::for_language(language));
        validate_group_thresholds(group, thresholds)?;
    }
    Ok(())
}

fn validate_audits(
    manifest: &crate::model::CorpusManifest,
    corpus_digest: &str,
    audits: &[ReportAudit],
) -> Result<Option<String>> {
    if audits.is_empty() {
        return Ok(None);
    }
    if audits.len() != manifest.repositories.len() {
        bail!(
            "promotion verification requires {} corpus audits, found {}",
            manifest.repositories.len(),
            audits.len()
        );
    }
    let expected = manifest
        .repositories
        .iter()
        .map(|entry| (entry.repository.as_str(), entry.commit.as_str()))
        .collect::<BTreeMap<_, _>>();
    let mut seen = BTreeSet::new();
    for audit in audits {
        validate_audit(audit, corpus_digest, &expected)?;
        if !seen.insert(audit.repository.as_str()) {
            bail!("duplicate report audit for `{}`", audit.repository);
        }
    }
    Ok(Some(audit_set_digest(audits)))
}

fn validate_audit(
    audit: &ReportAudit,
    corpus_digest: &str,
    expected: &BTreeMap<&str, &str>,
) -> Result<()> {
    if audit.audit_schema_version != 1
        || audit.report_schema != reforge_schema::REPORT_SCHEMA_VERSION
    {
        bail!("unsupported report audit schema");
    }
    if audit.corpus_digest != corpus_digest {
        bail!(
            "report audit for `{}` is bound to a different corpus digest",
            audit.repository
        );
    }
    if expected.get(audit.repository.as_str()).copied() != Some(audit.revision.as_str()) {
        bail!(
            "report audit for `{}` does not match its frozen revision",
            audit.repository
        );
    }
    crate::io::validate_sha256("report", &audit.report_digest).with_context(|| {
        format!(
            "report audit for `{}` has an invalid digest",
            audit.repository
        )
    })
}

fn audit_set_digest(audits: &[ReportAudit]) -> String {
    crate::io::aggregate_kv_digest(
        audits
            .iter()
            .map(|audit| (audit.repository.as_str(), audit.report_digest.as_str())),
    )
}

fn validate_summaries(
    summaries: &[CalibrationSummary],
    corpus_digest: &str,
    report_digest: Option<&str>,
) -> Result<()> {
    for summary in summaries {
        validate_summary_provenance(summary)?;
        if summary.corpus_digest != corpus_digest {
            bail!("calibration summary is bound to a different corpus digest");
        }
        if report_digest != Some(summary.report_digest.as_str()) {
            bail!("calibration summary is bound to a different report audit digest");
        }
    }
    Ok(())
}

fn validate_summary_provenance(summary: &CalibrationSummary) -> Result<()> {
    if summary.summary_schema_version != 1
        || summary.validation_basis != "automated"
        || summary.reviewers.len() < 2
    {
        bail!("calibration summary lacks the required isolated review provenance");
    }
    for reviewer in &summary.reviewers {
        if [
            &reviewer.reviewer_type,
            &reviewer.model,
            &reviewer.version,
            &reviewer.prompt_digest,
            &reviewer.timestamp,
        ]
        .iter()
        .any(|field| field.trim().is_empty())
        {
            bail!("calibration summary contains incomplete reviewer provenance");
        }
    }
    let first = &summary.reviewers[0];
    let second = &summary.reviewers[1];
    if first.model == second.model
        && first.version == second.version
        && first.prompt_digest == second.prompt_digest
    {
        bail!("calibration summary reviewers must be isolated model/prompt executions");
    }
    Ok(())
}

fn promoted_rule_languages() -> Vec<(String, String)> {
    let analyses = BTreeSet::from([Analysis::Codebase, Analysis::Dataflow]);
    reforge_engine::api::rules(&analyses)
        .into_iter()
        .filter(|rule| {
            rule["maturity"].as_str() == Some("stable")
                || rule["default_enabled"].as_bool() == Some(true)
        })
        .flat_map(|rule| {
            let rule_id = rule["rule"].as_str().unwrap_or_default().to_owned();
            rule["languages"]
                .as_object()
                .into_iter()
                .flat_map(|languages| languages.keys())
                .map(move |language| (rule_id.clone(), language.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn validate_group_thresholds(group: &GroupSummary, thresholds: StratumThresholds) -> Result<()> {
    if !group.eligible_for_stable_advisory || !group.failures.is_empty() {
        bail!(
            "calibration group `{}`/`{}` is not marked eligible",
            group.rule,
            group.language
        );
    }
    validate_group_share(group)?;
    validate_rate("fixture_recall", group.fixture_recall)?;
    validate_rate("unsupported_coverage", group.unsupported_coverage)?;
    validate_dimension_map("candidate", &group.dimensions, group.candidate_sites)?;
    validate_group_strata(group)?;

    let failures = threshold_failures(group, thresholds);
    if !failures.is_empty() {
        bail!(
            "calibration group `{}`/`{}` does not satisfy promotion thresholds: {}",
            group.rule,
            group.language,
            failures.join("; ")
        );
    }
    Ok(())
}

fn validate_group_share(group: &GroupSummary) -> Result<()> {
    if !group.max_repository_share.is_finite()
        || group.max_repository_share <= 0.0
        || group.max_repository_share > 1.0
    {
        bail!(
            "calibration group `{}`/`{}` has invalid max_repository_share {}",
            group.rule,
            group.language,
            group.max_repository_share
        );
    }
    if group.candidate_repositories > 0 {
        let min_possible = 1.0 / (group.candidate_repositories as f64);
        if group.max_repository_share + METRIC_TOLERANCE < min_possible {
            bail!(
                "calibration group `{}`/`{}` has impossible max_repository_share {} for {} repositories",
                group.rule,
                group.language,
                group.max_repository_share,
                group.candidate_repositories
            );
        }
    }
    Ok(())
}

fn validate_group_strata(group: &GroupSummary) -> Result<()> {
    for (stratum, dims) in &group.strata_dimensions {
        let expected_total = match stratum.as_str() {
            "candidate" => {
                if dims != &group.dimensions {
                    bail!(
                        "calibration group `{}`/`{}` candidate stratum dimensions diverge from top-level dimensions",
                        group.rule,
                        group.language
                    );
                }
                group.candidate_sites
            }
            "quiet" => group.quiet_sites,
            "fixture" => group.fixture_recall.total,
            "unsupported" => group.unsupported_coverage.total,
            other => bail!("calibration group contains unknown stratum `{other}`"),
        };
        validate_dimension_map(stratum, dims, expected_total)?;
    }
    Ok(())
}

fn validate_dimension_map(
    stratum: &str,
    dimensions: &BTreeMap<String, DimensionSummary>,
    expected_total: usize,
) -> Result<()> {
    for required in DIMENSIONS {
        let dim = dimensions.get(required).with_context(|| {
            format!("stratum `{stratum}` is missing required dimension `{required}`")
        })?;
        validate_rate(required, dim.positive_rate)?;
        if dim.positive_rate.total != expected_total {
            bail!(
                "stratum `{stratum}` dimension `{required}` has denominator {}, expected {expected_total}",
                dim.positive_rate.total
            );
        }
        validate_agreement_metrics(stratum, required, dim)?;
    }
    Ok(())
}

fn validate_rate(label: &str, rate: Rate) -> Result<()> {
    if rate.successes > rate.total {
        bail!("rate `{label}` successes ({}) exceed total ({})", rate.successes, rate.total);
    }
    if !rate.wilson_95_lower.is_finite() {
        bail!("rate `{label}` has non-finite Wilson lower bound");
    }
    let recomputed = wilson_lower(rate.successes, rate.total);
    if (rate.wilson_95_lower - recomputed).abs() > METRIC_TOLERANCE {
        bail!(
            "rate `{label}` reported Wilson 95% lower bound {} does not match recomputed {recomputed}",
            rate.wilson_95_lower
        );
    }
    Ok(())
}

fn validate_agreement_metrics(
    stratum: &str,
    dimension: &str,
    dim: &DimensionSummary,
) -> Result<()> {
    if !dim.raw_agreement.is_finite()
        || !(0.0..=1.0).contains(&dim.raw_agreement)
        || !dim.cohens_kappa.is_finite()
        || !(-1.0..=1.0).contains(&dim.cohens_kappa)
        || !dim.gwets_ac1.is_finite()
        || !(-1.0..=1.0).contains(&dim.gwets_ac1)
        || !dim.pabak.is_finite()
        || !(-1.0..=1.0).contains(&dim.pabak)
    {
        bail!("stratum `{stratum}` dimension `{dimension}` has out-of-range agreement metrics");
    }
    let expected_pabak = 2.0 * dim.raw_agreement - 1.0;
    if (dim.pabak - expected_pabak).abs() > METRIC_TOLERANCE {
        bail!(
            "stratum `{stratum}` dimension `{dimension}` PABAK {} does not match raw agreement {}",
            dim.pabak,
            dim.raw_agreement
        );
    }
    if !dimension_meets_agreement(dim) {
        bail!(
            "stratum `{stratum}` dimension `{dimension}` fails inter-reviewer agreement thresholds"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_dimension(successes: usize, total: usize) -> DimensionSummary {
        DimensionSummary {
            positive_rate: Rate {
                successes,
                total,
                wilson_95_lower: wilson_lower(successes, total),
            },
            raw_agreement: 0.95,
            cohens_kappa: 0.0, // high-prevalence kappa paradox value
            gwets_ac1: 0.947,
            pabak: 0.90,
        }
    }

    fn valid_group() -> GroupSummary {
        let dims: BTreeMap<String, DimensionSummary> = DIMENSIONS
            .into_iter()
            .map(|name| (name.into(), valid_dimension(40, 40)))
            .collect();
        let quiet_dims: BTreeMap<String, DimensionSummary> = DIMENSIONS
            .into_iter()
            .map(|name| (name.into(), valid_dimension(20, 20)))
            .collect();
        let mut strata = BTreeMap::new();
        strata.insert("candidate".into(), dims.clone());
        strata.insert("quiet".into(), quiet_dims);
        GroupSummary {
            rule: "reforge.codebase.future_rule".into(),
            language: "rust".into(),
            candidate_sites: 40,
            candidate_repositories: 5,
            max_repository_share: 0.20,
            quiet_sites: 20,
            quiet_repositories: 3,
            fixture_recall: Rate {
                successes: 10,
                total: 10,
                wilson_95_lower: wilson_lower(10, 10),
            },
            unsupported_coverage: Rate {
                successes: 4,
                total: 4,
                wilson_95_lower: wilson_lower(4, 4),
            },
            dimensions: dims,
            strata_dimensions: strata,
            eligible_for_stable_advisory: true,
            failures: Vec::new(),
        }
    }

    #[test]
    fn current_registry_has_no_promotion_candidates() {
        assert!(promoted_rule_languages().is_empty());
    }

    #[test]
    fn promoted_rule_without_evidence_fails_closed() {
        assert!(
            validate_promoted_evidence(
                &[("reforge.codebase.future_rule".into(), "rust".into())],
                &[],
                &BTreeMap::new(),
            )
            .is_err()
        );
    }

    #[test]
    fn forged_audit_digests_fail_closed() {
        let expected = BTreeMap::from([("owner/repository", "revision")]);
        let mut audit = ReportAudit {
            audit_schema_version: 1,
            report_schema: reforge_schema::REPORT_SCHEMA_VERSION,
            corpus_digest: "corpus-digest".into(),
            repository: "owner/repository".into(),
            revision: "revision".into(),
            workspace_identity: "workspace".into(),
            report_digest: "0".repeat(64),
            artifacts: BTreeMap::new(),
            coverage_status: BTreeMap::new(),
        };

        audit.corpus_digest = "forged-corpus-digest".into();
        assert!(validate_audit(&audit, "corpus-digest", &expected).is_err());

        audit.corpus_digest = "corpus-digest".into();
        audit.report_digest = "not-a-sha256".into();
        assert!(validate_audit(&audit, "corpus-digest", &expected).is_err());
    }

    #[test]
    fn re_verifies_wilson_bounds_and_agreement_metrics_against_forgery() {
        let thresholds = StratumThresholds::for_language("rust");
        let base = valid_group();
        validate_group_thresholds(&base, thresholds).unwrap();

        // 1. Forged Wilson lower bound above recomputed value
        let mut forged_wilson = base.clone();
        forged_wilson
            .dimensions
            .get_mut("detection_claim_correctness")
            .unwrap()
            .positive_rate = Rate {
            successes: 30,
            total: 40,
            wilson_95_lower: 0.95,
        };
        forged_wilson
            .strata_dimensions
            .insert("candidate".into(), forged_wilson.dimensions.clone());
        assert!(validate_group_thresholds(&forged_wilson, thresholds).is_err());

        // 2. Honest but failing usefulness Wilson bound (< 0.80) with forged eligible_for_stable_advisory=true
        let mut low_usefulness = base.clone();
        low_usefulness
            .dimensions
            .get_mut("useful_for_inspection")
            .unwrap()
            .positive_rate = Rate {
            successes: 34,
            total: 40,
            wilson_95_lower: wilson_lower(34, 40),
        };
        low_usefulness
            .strata_dimensions
            .insert("candidate".into(), low_usefulness.dimensions.clone());
        assert!(validate_group_thresholds(&low_usefulness, thresholds).is_err());

        // 3. Failing inter-reviewer agreement despite eligible_for_stable_advisory=true
        let mut low_agreement = base.clone();
        let dim = low_agreement
            .dimensions
            .get_mut("clustering_correctness")
            .unwrap();
        dim.raw_agreement = 0.70;
        dim.gwets_ac1 = 0.45;
        dim.pabak = 0.40;
        low_agreement
            .strata_dimensions
            .insert("candidate".into(), low_agreement.dimensions.clone());
        assert!(validate_group_thresholds(&low_agreement, thresholds).is_err());

        // 4. Pooled denominator mismatch (total != candidate_sites)
        let mut pooled = base.clone();
        pooled
            .dimensions
            .get_mut("detection_claim_correctness")
            .unwrap()
            .positive_rate = Rate {
            successes: 60,
            total: 60,
            wilson_95_lower: wilson_lower(60, 60),
        };
        pooled
            .strata_dimensions
            .insert("candidate".into(), pooled.dimensions.clone());
        assert!(validate_group_thresholds(&pooled, thresholds).is_err());
    }
}
