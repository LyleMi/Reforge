use std::collections::{BTreeMap, HashMap};

use anyhow::{Result, bail};

use crate::evidence_analysis::DetectedEvidenceInput;
pub use crate::index::SourceFile;
#[cfg(test)]
pub(crate) use crate::index::parse_source_files;
pub(crate) use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::LanguageFamily;
use crate::model::{DetectedEvidence, DetectedMeasurement, RelatedLocation, Rule};

mod comparison;
mod extraction;
mod index;

use comparison::{LcsWorkspace, length_ratio, multiset_dice_upper_bound, token_similarity_reaches};
use extraction::extract_candidates_from_parsed;
use index::BucketIndex;
#[cfg(test)]
use index::CandidateIndex;
pub use index::SimilarityComparisonStats;

type TokenId = u32;

const PARALLEL_BUCKET_MIN_TOTAL: usize = 64;

#[derive(Debug, Clone)]
pub struct SimilarFunctionOptions {
    pub min_group_size: usize,
    pub min_tokens: usize,
    pub threshold: f64,
    pub include_test_similarity: bool,
}

#[derive(Debug, Clone)]
pub struct SimilarFunctionScan {
    pub detections: Vec<DetectedEvidence>,
    pub candidate_count: usize,
    pub comparison_stats: SimilarityComparisonStats,
}

pub trait SimilarFunctionProgress {
    fn report_extract_progress(&mut self, _completed: usize, _total: usize, _path: &str) {}

    fn report_compare_progress(&mut self, _completed: usize, _total: usize) {}
}

#[cfg(test)]
struct NoopSimilarityProgress;

#[cfg(test)]
impl SimilarFunctionProgress for NoopSimilarityProgress {}

#[derive(Debug, Clone)]
struct FunctionCandidate {
    family: LanguageFamily,
    category: FunctionCategory,
    name: String,
    path: String,
    line: usize,
    tokens: Vec<TokenId>,
    token_counts: Vec<(TokenId, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FunctionCategory {
    Function,
    Method,
}

#[derive(Debug, Clone, Copy)]
struct CandidateExtraction<'a> {
    source: &'a str,
    file: &'a SourceFile,
    family: LanguageFamily,
    min_tokens: usize,
    include_test_similarity: bool,
}

#[derive(Debug, Default)]
struct TokenInterner {
    ids_by_token: HashMap<String, TokenId>,
}

impl TokenInterner {
    fn intern(&mut self, token: &str) -> TokenId {
        if let Some(id) = self.ids_by_token.get(token) {
            return *id;
        }

        let id = self.ids_by_token.len() as TokenId;
        self.ids_by_token.insert(token.to_string(), id);
        id
    }
}

#[cfg(test)]
pub fn scan_similar_functions(
    files: &[SourceFile],
    options: &SimilarFunctionOptions,
) -> Result<Vec<DetectedEvidence>> {
    Ok(scan_similar_functions_report(files, options)?.detections)
}

#[cfg(test)]
pub fn scan_similar_functions_report(
    files: &[SourceFile],
    options: &SimilarFunctionOptions,
) -> Result<SimilarFunctionScan> {
    let mut progress = NoopSimilarityProgress;
    scan_similar_functions_report_with_progress(files, options, &mut progress)
}

#[cfg(test)]
pub fn scan_similar_functions_report_with_progress(
    files: &[SourceFile],
    options: &SimilarFunctionOptions,
    progress: &mut dyn SimilarFunctionProgress,
) -> Result<SimilarFunctionScan> {
    let parsed_files = parse_source_files(files)?;
    scan_parsed_similar_functions_report_with_progress(&parsed_files, options, progress)
}

pub(crate) fn scan_parsed_similar_functions_report_with_progress(
    files: &[ParsedSourceFile],
    options: &SimilarFunctionOptions,
    progress: &mut dyn SimilarFunctionProgress,
) -> Result<SimilarFunctionScan> {
    validate_options(options)?;

    if options.min_group_size == 0 {
        return Ok(SimilarFunctionScan {
            detections: Vec::new(),
            candidate_count: 0,
            comparison_stats: SimilarityComparisonStats::default(),
        });
    }

    let mut candidates = Vec::new();
    let mut interner = TokenInterner::default();
    for (index, file) in files.iter().enumerate() {
        if options.include_test_similarity || !is_test_path(&file.file.path) {
            candidates.extend(extract_candidates_from_parsed(
                file,
                options.min_tokens,
                options.include_test_similarity,
                &mut interner,
            ));
        }
        progress.report_extract_progress(index + 1, files.len(), &file.file.display_path);
    }

    let candidate_count = candidates.len();
    let (detections, comparison_stats) = group_candidates(&candidates, options, progress);
    Ok(SimilarFunctionScan {
        detections,
        candidate_count,
        comparison_stats,
    })
}

fn validate_options(options: &SimilarFunctionOptions) -> Result<()> {
    if !(0.0..=1.0).contains(&options.threshold) {
        bail!("--function-similarity must be between 0.0 and 1.0");
    }

    Ok(())
}

fn group_candidates(
    candidates: &[FunctionCandidate],
    options: &SimilarFunctionOptions,
    progress: &mut dyn SimilarFunctionProgress,
) -> (Vec<DetectedEvidence>, SimilarityComparisonStats) {
    let buckets = candidate_buckets(candidates);
    let total_pairs = total_comparisons(&buckets);
    let mut comparison_progress = ComparisonProgress::new(progress, total_pairs);

    let bucket_list: Vec<&Vec<usize>> = buckets.values().collect();
    let max_threads = available_worker_threads();

    let bucket_results: Vec<(Vec<DetectedEvidence>, SimilarityComparisonStats)> =
        if bucket_list.len() > 1 && candidates.len() >= PARALLEL_BUCKET_MIN_TOTAL && max_threads > 1
        {
            let worker_count = max_threads.min(bucket_list.len());
            let chunk_size = bucket_list.len().div_ceil(worker_count);
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for chunk in bucket_list.chunks(chunk_size) {
                    handles.push(scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|indexes| group_candidate_bucket_indexed(candidates, indexes, options))
                            .collect::<Vec<_>>()
                    }));
                }
                handles
                    .into_iter()
                    .flat_map(|handle| handle.join().expect("similarity bucket worker panicked"))
                    .collect()
            })
        } else {
            bucket_list
                .iter()
                .map(|indexes| group_candidate_bucket_indexed(candidates, indexes, options))
                .collect()
        };

    let mut detections = Vec::new();
    let mut stats = SimilarityComparisonStats {
        total_candidate_pairs: candidates
            .len()
            .saturating_mul(candidates.len().saturating_sub(1))
            / 2,
        ..SimilarityComparisonStats::default()
    };

    for (bucket_indexes, (bucket_detections, bucket_stats)) in
        bucket_list.iter().zip(bucket_results)
    {
        detections.extend(bucket_detections);
        stats.indexed_candidate_pairs += bucket_stats.indexed_candidate_pairs;
        stats.multiset_pruned_pairs += bucket_stats.multiset_pruned_pairs;
        stats.lcs_comparisons += bucket_stats.lcs_comparisons;
        comparison_progress.advance_by(pair_count(bucket_indexes));
    }

    (detections, stats)
}

fn available_worker_threads() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
}

fn candidate_buckets(
    candidates: &[FunctionCandidate],
) -> BTreeMap<(LanguageFamily, FunctionCategory), Vec<usize>> {
    let mut buckets: BTreeMap<(LanguageFamily, FunctionCategory), Vec<usize>> = BTreeMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        buckets
            .entry((candidate.family, candidate.category))
            .or_default()
            .push(index);
    }
    buckets
}

fn total_comparisons(buckets: &BTreeMap<(LanguageFamily, FunctionCategory), Vec<usize>>) -> usize {
    buckets.values().map(|indexes| pair_count(indexes)).sum()
}

fn pair_count(indexes: &[usize]) -> usize {
    indexes
        .len()
        .saturating_mul(indexes.len().saturating_sub(1))
        / 2
}

fn group_candidate_bucket_indexed(
    candidates: &[FunctionCandidate],
    indexes: &[usize],
    options: &SimilarFunctionOptions,
) -> (Vec<DetectedEvidence>, SimilarityComparisonStats) {
    let mut bucket_index = BucketIndex::new(candidates, indexes, options.threshold);
    let mut detections = Vec::new();
    let mut used = vec![false; indexes.len()];
    let mut prior_matches: Vec<Vec<usize>> = vec![Vec::new(); indexes.len()];
    let mut workspace = LcsWorkspace::default();
    let mut stats = SimilarityComparisonStats::default();

    for representative_pos in 0..indexes.len() {
        if used[representative_pos] {
            continue;
        }
        let query = bucket_index.query_candidates_after(representative_pos, &used);
        stats.multiset_pruned_pairs += query.multiset_pruned;
        stats.indexed_candidate_pairs += query.surviving_positions.len();

        let batch = LcsBatch {
            representative: &candidates[indexes[representative_pos]],
            candidates,
            indexes,
            threshold: options.threshold,
        };
        let forward_matches = verify_forward_matches(
            &batch,
            &query.surviving_positions,
            &mut workspace,
            &mut stats,
        );
        let group_positions =
            assemble_group_positions(representative_pos, &prior_matches, &forward_matches, &used);

        if group_positions.len() >= options.min_group_size {
            let group = group_positions
                .into_iter()
                .map(|pos| {
                    used[pos] = true;
                    indexes[pos]
                })
                .collect::<Vec<_>>();
            detections.push(similar_function_detection(
                candidates,
                &group,
                options.min_group_size,
                options.threshold,
            ));
        } else {
            for &later_pos in &forward_matches {
                prior_matches[later_pos].push(representative_pos);
            }
        }
    }

    (detections, stats)
}

fn verify_forward_matches(
    batch: &LcsBatch<'_>,
    surviving_positions: &[usize],
    workspace: &mut LcsWorkspace,
    stats: &mut SimilarityComparisonStats,
) -> Vec<usize> {
    let mut forward_matches = Vec::new();
    let mut lcs_positions = Vec::new();
    for &candidate_pos in surviving_positions {
        if batch.representative.tokens == batch.candidates[batch.indexes[candidate_pos]].tokens {
            forward_matches.push(candidate_pos);
        } else {
            lcs_positions.push(candidate_pos);
        }
    }
    if !lcs_positions.is_empty() {
        stats.lcs_comparisons += lcs_positions.len();
        forward_matches.extend(verify_lcs_candidates(batch, &lcs_positions, workspace));
    }
    forward_matches
}

fn assemble_group_positions(
    representative_pos: usize,
    prior_matches: &[Vec<usize>],
    forward_matches: &[usize],
    used: &[bool],
) -> Vec<usize> {
    let mut group_positions = Vec::with_capacity(
        1 + prior_matches[representative_pos].len() + forward_matches.len(),
    );
    group_positions.push(representative_pos);
    for &earlier_pos in &prior_matches[representative_pos] {
        if !used[earlier_pos] {
            group_positions.push(earlier_pos);
        }
    }
    group_positions.extend(forward_matches.iter().copied());
    group_positions.sort_unstable();
    group_positions.dedup();
    group_positions
}

struct LcsBatch<'a> {
    representative: &'a FunctionCandidate,
    candidates: &'a [FunctionCandidate],
    indexes: &'a [usize],
    threshold: f64,
}

fn verify_lcs_candidates(
    batch: &LcsBatch<'_>,
    lcs_positions: &[usize],
    workspace: &mut LcsWorkspace,
) -> Vec<usize> {
    lcs_positions
        .iter()
        .copied()
        .filter(|&pos| {
            token_similarity_reaches(
                &batch.representative.tokens,
                &batch.candidates[batch.indexes[pos]].tokens,
                batch.threshold,
                workspace,
            )
        })
        .collect()
}

struct ComparisonProgress<'a> {
    progress: &'a mut dyn SimilarFunctionProgress,
    total: usize,
    completed: usize,
    last_reported_percent: Option<usize>,
}

impl<'a> ComparisonProgress<'a> {
    fn new(progress: &'a mut dyn SimilarFunctionProgress, total: usize) -> Self {
        Self {
            progress,
            total,
            completed: 0,
            last_reported_percent: None,
        }
    }

    fn advance_by(&mut self, amount: usize) {
        if amount == 0 || self.total == 0 {
            return;
        }

        self.completed = (self.completed + amount).min(self.total);
        let percent = self.completed.saturating_mul(100) / self.total;
        if self.last_reported_percent != Some(percent) || self.completed == self.total {
            self.progress
                .report_compare_progress(self.completed, self.total);
            self.last_reported_percent = Some(percent);
        }
    }
}

fn similar_function_detection(
    candidates: &[FunctionCandidate],
    group: &[usize],
    min_group_size: usize,
    threshold: f64,
) -> DetectedEvidence {
    let representative = &candidates[group[0]];
    let related_locations = group
        .iter()
        .map(|&index| {
            let candidate = &candidates[index];
            RelatedLocation {
                path: candidate.path.clone(),
                line: candidate.line,
                name: Some(candidate.name.clone()),
                entity_key: None,
            }
        })
        .collect::<Vec<_>>();

    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::SimilarFunctions,
            representative.path.clone(),
            Some(representative.line),
            format!(
                "{} structurally similar functions/methods found at similarity >= {:.2}",
                group.len(),
                threshold
            ),
            vec![DetectedMeasurement::threshold(
                crate::model::MetricId::GroupSize,
                group.len(),
                min_group_size,
                "functions",
            )],
        )
        .with_related_locations(related_locations)
        .with_group_subject(),
    )
}

#[cfg(test)]
#[path = "../similar_functions_tests.rs"]
mod tests;

#[cfg(test)]
mod additional_tests;

#[cfg(test)]
#[path = "../script_similarity_tests.rs"]
mod script_tests;

#[cfg(test)]
mod index_tests;
