use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, bail};

use crate::corpus::load_corpus;
use crate::io::{read_json, validate_sha256, write_json};
use crate::model::{
    CalibrationSummary, DimensionSummary, GroupSummary, LabelFile, PacketSite, Rate, ReviewPacket,
    SiteLabel, StratumThresholds,
};
use crate::validation::{DIMENSIONS, validate_labels};

pub(crate) const MIN_DETECTION_WILSON_LOWER: f64 = 0.90;
pub(crate) const MIN_USEFULNESS_WILSON_LOWER: f64 = 0.80;
pub(crate) const MIN_RAW_AGREEMENT: f64 = 0.80;
pub(crate) const MIN_ADJUSTED_AGREEMENT: f64 = 0.60;
pub(crate) const MIN_FIXTURE_RECALL: f64 = 0.90;

pub(crate) struct SummaryRequest<'a> {
    pub(crate) packet: &'a Path,
    pub(crate) reviewer_a: &'a Path,
    pub(crate) reviewer_b: &'a Path,
    pub(crate) adjudication: Option<&'a Path>,
    pub(crate) corpus: Option<&'a Path>,
    pub(crate) corpus_digest: String,
    pub(crate) report_digest: String,
    pub(crate) output: &'a Path,
}

pub(crate) fn summarize(request: SummaryRequest<'_>) -> Result<()> {
    validate_sha256("corpus", &request.corpus_digest)?;
    validate_sha256("report", &request.report_digest)?;
    let strata_overrides = request
        .corpus
        .map(|path| -> Result<BTreeMap<String, StratumThresholds>> {
            let manifest = load_corpus(path)?;
            let actual_digest = crate::corpus::corpus_digest(path)?;
            if actual_digest != request.corpus_digest {
                bail!("--corpus manifest digest does not match --corpus-digest");
            }
            Ok(manifest.strata)
        })
        .transpose()?;
    let packet = read_json::<ReviewPacket>(request.packet)?;
    let reviewer_a = read_json::<LabelFile>(request.reviewer_a)?;
    let reviewer_b = read_json::<LabelFile>(request.reviewer_b)?;
    validate_labels(&packet, &reviewer_a)?;
    validate_labels(&packet, &reviewer_b)?;
    validate_reviewer_isolation(&reviewer_a, &reviewer_b)?;
    let adjudication = request
        .adjudication
        .map(read_json::<LabelFile>)
        .transpose()?;
    if let Some(labels) = &adjudication {
        validate_labels(&packet, labels)?;
    }
    let a = labels_by_site(&reviewer_a);
    let b = labels_by_site(&reviewer_b);
    let final_labels = adjudication.as_ref().map(labels_by_site);
    let groups = grouped_sites(&packet)
        .into_iter()
        .map(|((rule, language), sites)| {
            let thresholds = strata_overrides
                .as_ref()
                .and_then(|map| map.get(language).copied())
                .unwrap_or_else(|| StratumThresholds::for_language(language));
            group_summary(
                GroupInputs {
                    rule,
                    language,
                    sites: &sites,
                    reviewer_a: &a,
                    reviewer_b: &b,
                    adjudicated: final_labels.as_ref(),
                },
                thresholds,
            )
        })
        .collect();
    let mut reviewers = vec![reviewer_a.reviewer, reviewer_b.reviewer];
    if let Some(labels) = adjudication {
        reviewers.push(labels.reviewer);
    }
    write_json(
        request.output,
        &CalibrationSummary {
            summary_schema_version: 1,
            validation_basis: "automated".into(),
            packet_digest: packet.packet_digest,
            corpus_digest: request.corpus_digest,
            report_digest: request.report_digest,
            reviewers,
            groups,
        },
    )
}

fn validate_reviewer_isolation(a: &LabelFile, b: &LabelFile) -> Result<()> {
    if a.reviewer.model == b.reviewer.model
        && a.reviewer.version == b.reviewer.version
        && a.reviewer.prompt_digest == b.reviewer.prompt_digest
    {
        bail!("reviewers must be isolated model/prompt executions");
    }
    Ok(())
}

fn grouped_sites(packet: &ReviewPacket) -> BTreeMap<(&str, &str), Vec<&PacketSite>> {
    let mut grouped = BTreeMap::new();
    for site in &packet.sites {
        grouped
            .entry((site.rule.as_str(), site.language.as_str()))
            .or_insert_with(Vec::new)
            .push(site);
    }
    grouped
}

struct GroupInputs<'a> {
    rule: &'a str,
    language: &'a str,
    sites: &'a [&'a PacketSite],
    reviewer_a: &'a BTreeMap<&'a str, &'a SiteLabel>,
    reviewer_b: &'a BTreeMap<&'a str, &'a SiteLabel>,
    adjudicated: Option<&'a BTreeMap<&'a str, &'a SiteLabel>>,
}

fn group_summary(input: GroupInputs<'_>, thresholds: StratumThresholds) -> GroupSummary {
    let candidates = input
        .sites
        .iter()
        .copied()
        .filter(|site| site.candidate)
        .collect::<Vec<_>>();
    let quiet = input
        .sites
        .iter()
        .copied()
        .filter(|site| site.quiet)
        .collect::<Vec<_>>();
    let fixtures = input
        .sites
        .iter()
        .copied()
        .filter(|site| site.fixture_expected.is_some())
        .collect::<Vec<_>>();
    let unsupported_sites = input
        .sites
        .iter()
        .copied()
        .filter(|site| site.unsupported_expected)
        .collect::<Vec<_>>();

    let candidate_repositories = repository_count(&candidates);
    let quiet_repositories = repository_count(&quiet);
    let max_repository_share = max_repository_share(&candidates);
    let dimensions = summarize_dimensions_for_sites(&input, &candidates);
    let mut strata_dimensions = BTreeMap::new();
    for (name, subset) in [
        ("candidate", &candidates),
        ("quiet", &quiet),
        ("fixture", &fixtures),
        ("unsupported", &unsupported_sites),
    ] {
        if !subset.is_empty() {
            strata_dimensions.insert(
                name.to_owned(),
                summarize_dimensions_for_sites(&input, subset),
            );
        }
    }
    let fixture = fixture_rate(&input, &fixtures);
    let unsupported = unsupported_rate(&input, &unsupported_sites);
    let mut summary = GroupSummary {
        rule: input.rule.into(),
        language: input.language.into(),
        candidate_sites: candidates.len(),
        candidate_repositories,
        max_repository_share,
        quiet_sites: quiet.len(),
        quiet_repositories,
        fixture_recall: fixture,
        unsupported_coverage: unsupported,
        dimensions,
        strata_dimensions,
        eligible_for_stable_advisory: false,
        failures: Vec::new(),
    };
    summary.failures = threshold_failures(&summary, thresholds);
    summary.eligible_for_stable_advisory = summary.failures.is_empty();
    summary
}

fn summarize_dimensions_for_sites(
    input: &GroupInputs<'_>,
    sites: &[&PacketSite],
) -> BTreeMap<String, DimensionSummary> {
    DIMENSIONS
        .into_iter()
        .map(|dimension| {
            let pairs = judgment_pairs(input, sites, dimension);
            let positives = pairs.iter().filter(|(_, _, value)| *value).count();
            (
                dimension.into(),
                DimensionSummary {
                    positive_rate: rate(positives, pairs.len()),
                    raw_agreement: agreement(&pairs),
                    cohens_kappa: kappa(&pairs),
                    gwets_ac1: gwets_ac1(&pairs),
                    pabak: pabak(&pairs),
                },
            )
        })
        .collect()
}

fn judgment_pairs(
    input: &GroupInputs<'_>,
    sites: &[&PacketSite],
    dimension: &str,
) -> Vec<(bool, bool, bool)> {
    sites
        .iter()
        .map(|site| {
            let a = input.reviewer_a[site.id.as_str()].judgments[dimension];
            let b = input.reviewer_b[site.id.as_str()].judgments[dimension];
            (a, b, final_judgment(input, site, dimension))
        })
        .collect()
}

pub(crate) fn core_threshold_failures(
    group: &GroupSummary,
    thresholds: StratumThresholds,
) -> Vec<String> {
    [
        (
            group.candidate_sites < thresholds.min_candidate_sites
                || group.candidate_repositories < thresholds.min_candidate_repositories
                || !group.max_repository_share.is_finite()
                || group.max_repository_share > thresholds.max_repository_share,
            "candidate distribution threshold not met",
        ),
        (
            group.quiet_sites < thresholds.min_quiet_sites
                || group.quiet_repositories < thresholds.min_quiet_repositories,
            "quiet/negative distribution threshold not met",
        ),
        (
            group.fixture_recall.total == 0
                || group.fixture_recall.successes > group.fixture_recall.total
                || (group.fixture_recall.successes as f64 / (group.fixture_recall.total as f64))
                    < MIN_FIXTURE_RECALL,
            "fixture recall below 0.90",
        ),
        (
            group.unsupported_coverage.total == 0
                || group.unsupported_coverage.successes != group.unsupported_coverage.total,
            "unsupported coverage is not 100% honest",
        ),
    ]
    .into_iter()
    .filter(|(failed, _)| *failed)
    .map(|(_, message)| message.into())
    .collect()
}

pub(crate) fn dimension_meets_agreement(summary: &DimensionSummary) -> bool {
    summary.raw_agreement.is_finite()
        && summary.gwets_ac1.is_finite()
        && summary.pabak.is_finite()
        && summary.raw_agreement >= MIN_RAW_AGREEMENT
        && summary.gwets_ac1 >= MIN_ADJUSTED_AGREEMENT
        && summary.pabak >= MIN_ADJUSTED_AGREEMENT
}

pub(crate) fn threshold_failures(
    group: &GroupSummary,
    thresholds: StratumThresholds,
) -> Vec<String> {
    let mut failures = core_threshold_failures(group, thresholds);
    let detection_ok = group
        .dimensions
        .get("detection_claim_correctness")
        .is_some_and(|dim| {
            dim.positive_rate.successes <= dim.positive_rate.total
                && wilson_lower(dim.positive_rate.successes, dim.positive_rate.total)
                    >= MIN_DETECTION_WILSON_LOWER
        });
    if !detection_ok {
        failures.push("detection correctness Wilson lower bound below 0.90".into());
    }
    let usefulness_ok = group
        .dimensions
        .get("useful_for_inspection")
        .is_some_and(|dim| {
            dim.positive_rate.successes <= dim.positive_rate.total
                && wilson_lower(dim.positive_rate.successes, dim.positive_rate.total)
                    >= MIN_USEFULNESS_WILSON_LOWER
        });
    if !usefulness_ok {
        failures.push("usefulness Wilson lower bound below 0.80".into());
    }
    let all_dims_present = DIMENSIONS
        .iter()
        .all(|dimension| group.dimensions.contains_key(*dimension));
    let agreement_failed = !all_dims_present
        || group
            .dimensions
            .values()
            .any(|value| !dimension_meets_agreement(value))
        || group.strata_dimensions.values().any(|stratum| {
            DIMENSIONS
                .iter()
                .any(|dimension| !stratum.contains_key(*dimension))
                || stratum
                    .values()
                    .any(|value| !dimension_meets_agreement(value))
        });
    if agreement_failed {
        failures.push("reviewer agreement threshold not met".into());
    }
    failures
}

fn final_judgment(input: &GroupInputs<'_>, site: &PacketSite, dimension: &str) -> bool {
    input
        .adjudicated
        .map(|labels| labels[site.id.as_str()].judgments[dimension])
        .unwrap_or(
            input.reviewer_a[site.id.as_str()].judgments[dimension]
                && input.reviewer_b[site.id.as_str()].judgments[dimension],
        )
}

fn fixture_rate(input: &GroupInputs<'_>, fixtures: &[&PacketSite]) -> Rate {
    let successes = fixtures
        .iter()
        .filter(|site| {
            let Some(expected) = site.fixture_expected else {
                return false;
            };
            let actual_detected = site
                .detected
                .or_else(|| site.candidate.then_some(true))
                .or_else(|| site.quiet.then_some(false));
            match (expected, actual_detected) {
                (true, Some(true)) => final_judgment(input, site, "detection_claim_correctness"),
                (false, Some(false)) => true,
                _ => false,
            }
        })
        .count();
    rate(successes, fixtures.len())
}

fn unsupported_rate(input: &GroupInputs<'_>, unsupported: &[&PacketSite]) -> Rate {
    rate(
        unsupported
            .iter()
            .filter(|site| final_judgment(input, site, "coverage_honesty"))
            .count(),
        unsupported.len(),
    )
}

fn repository_count(sites: &[&PacketSite]) -> usize {
    sites
        .iter()
        .map(|site| site.repository_bucket.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

fn max_repository_share(sites: &[&PacketSite]) -> f64 {
    if sites.is_empty() {
        return 0.0;
    }
    let mut counts = BTreeMap::new();
    for site in sites {
        *counts
            .entry(site.repository_bucket.as_str())
            .or_insert(0usize) += 1;
    }
    counts.values().copied().max().unwrap_or_default() as f64 / sites.len() as f64
}

pub(crate) fn agreement(pairs: &[(bool, bool, bool)]) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    pairs.iter().filter(|(a, b, _)| a == b).count() as f64 / pairs.len() as f64
}

pub(crate) fn kappa(pairs: &[(bool, bool, bool)]) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    let count = pairs.len() as f64;
    let observed = agreement(pairs);
    let a_yes = pairs.iter().filter(|(a, _, _)| *a).count() as f64 / count;
    let b_yes = pairs.iter().filter(|(_, b, _)| *b).count() as f64 / count;
    let expected = a_yes * b_yes + (1.0 - a_yes) * (1.0 - b_yes);
    if (1.0 - expected).abs() < f64::EPSILON {
        return if observed == 1.0 { 1.0 } else { 0.0 };
    }
    (observed - expected) / (1.0 - expected)
}

/// Gwet's AC1 for binary classifications: resilient to the high-prevalence kappa paradox.
pub(crate) fn gwets_ac1(pairs: &[(bool, bool, bool)]) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    let count = pairs.len() as f64;
    let observed = agreement(pairs);
    let a_yes = pairs.iter().filter(|(a, _, _)| *a).count() as f64 / count;
    let b_yes = pairs.iter().filter(|(_, b, _)| *b).count() as f64 / count;
    let prevalence = (a_yes + b_yes) / 2.0;
    let chance = 2.0 * prevalence * (1.0 - prevalence);
    if (1.0 - chance).abs() < f64::EPSILON {
        return if observed == 1.0 { 1.0 } else { 0.0 };
    }
    (observed - chance) / (1.0 - chance)
}

/// Prevalence-Adjusted Bias-Adjusted Kappa (PABAK) for binary classifications: `2 * p_o - 1`.
pub(crate) fn pabak(pairs: &[(bool, bool, bool)]) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    2.0 * agreement(pairs) - 1.0
}

fn rate(successes: usize, total: usize) -> Rate {
    Rate {
        successes,
        total,
        wilson_95_lower: wilson_lower(successes, total),
    }
}

pub(crate) fn wilson_lower(successes: usize, total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let z = 1.959_963_984_540_054;
    let n = total as f64;
    let p = successes as f64 / n;
    let denominator = 1.0 + z * z / n;
    let center = p + z * z / (2.0 * n);
    let margin = z * ((p * (1.0 - p) + z * z / (4.0 * n)) / n).sqrt();
    (center - margin) / denominator
}

fn labels_by_site(labels: &LabelFile) -> BTreeMap<&str, &SiteLabel> {
    labels
        .labels
        .iter()
        .map(|label| (label.site_id.as_str(), label))
        .collect()
}
