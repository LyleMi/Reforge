use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use tree_sitter::{Language, Parser, Tree};

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::{LanguageFamily, adapter_for_source};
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

const PARALLEL_LCS_MIN_CANDIDATES: usize = 32;
const PARALLEL_BUCKET_MIN_TOTAL: usize = 64;

thread_local! {
    static THREAD_PARSER: RefCell<(Parser, Option<Language>)> =
        RefCell::new((Parser::new(), None));
}

#[derive(Debug, Clone)]
pub struct SimilarFunctionOptions {
    pub min_group_size: usize,
    pub min_tokens: usize,
    pub threshold: f64,
    pub include_test_similarity: bool,
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub display_path: String,
    pub source: Arc<str>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedSourceFile {
    pub file: SourceFile,
    pub family: LanguageFamily,
    pub tree: Tree,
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
impl SourceFile {
    pub(crate) fn new(path: &str, source: &str) -> Self {
        Self {
            path: PathBuf::from(path),
            display_path: path.to_string(),
            source: source.into(),
        }
    }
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
        if options.include_test_similarity || !crate::scan::asmdef::is_test_source(&file.file.path) {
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

#[cfg(test)]
pub(crate) fn parse_source_files(files: &[SourceFile]) -> Result<Vec<ParsedSourceFile>> {
    files
        .iter()
        .filter_map(|file| parse_source_file(file.clone()).transpose())
        .collect()
}

pub(crate) fn parse_source_file(file: SourceFile) -> Result<Option<ParsedSourceFile>> {
    let Some(adapter) = adapter_for_source(&file.path, &file.source) else {
        return Ok(None);
    };
    let mut file = file;
    if let Some(source) = crate::lang::vue_script_source(&file.path, &file.source) {
        file.source = Arc::from(source);
    }

    let language = adapter.language();
    let tree = THREAD_PARSER.with(|cell| -> Result<Option<Tree>> {
        let mut state = cell.borrow_mut();
        let (parser, cached_language) = &mut *state;
        if cached_language.as_ref() != Some(&language) {
            parser
                .set_language(&language)
                .with_context(|| format!("failed to load parser for {}", file.display_path))?;
            *cached_language = Some(language);
        } else {
            parser.reset();
        }
        Ok(parser.parse(file.source.as_ref(), None))
    })?;

    let Some(tree) = tree else {
        return Ok(None);
    };

    if tree.root_node().has_error() {
        return Ok(None);
    }

    Ok(Some(ParsedSourceFile {
        file,
        family: adapter.family,
        tree,
    }))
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
    let mut workspace = LcsWorkspace::default();
    let mut stats = SimilarityComparisonStats::default();

    for representative_pos in 0..indexes.len() {
        if used[representative_pos] {
            continue;
        }
        let representative_index = indexes[representative_pos];
        let representative_candidate = &candidates[representative_index];

        let query = bucket_index.query_candidates_after(representative_pos, &used);
        stats.multiset_pruned_pairs += query.multiset_pruned;
        stats.indexed_candidate_pairs += query.surviving_positions.len();

        let mut group_positions = vec![representative_pos];
        let mut lcs_positions = Vec::new();
        for &candidate_pos in &query.surviving_positions {
            let candidate_index = indexes[candidate_pos];
            if representative_candidate.tokens == candidates[candidate_index].tokens {
                group_positions.push(candidate_pos);
            } else {
                lcs_positions.push(candidate_pos);
            }
        }

        if !lcs_positions.is_empty() {
            stats.lcs_comparisons += lcs_positions.len();
            let batch = LcsBatch {
                representative: representative_candidate,
                candidates,
                indexes,
                threshold: options.threshold,
            };
            let matched = verify_lcs_candidates(&batch, &lcs_positions, &mut workspace);
            group_positions.extend(matched);
            group_positions.sort_unstable();
        }

        if group_positions.len() >= options.min_group_size {
            let mut group = Vec::with_capacity(group_positions.len());
            for pos in group_positions {
                used[pos] = true;
                group.push(indexes[pos]);
            }
            detections.push(similar_function_detection(
                candidates,
                &group,
                options.min_group_size,
                options.threshold,
            ));
        }
    }

    (detections, stats)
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
    let max_threads = available_worker_threads();
    if lcs_positions.len() >= PARALLEL_LCS_MIN_CANDIDATES && max_threads > 1 {
        let workers = max_threads.min(lcs_positions.len() / 8).max(1);
        let chunk_size = lcs_positions.len().div_ceil(workers);
        return std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for chunk in lcs_positions.chunks(chunk_size) {
                handles.push(scope.spawn(move || {
                    let mut local_workspace = LcsWorkspace::default();
                    chunk
                        .iter()
                        .copied()
                        .filter(|&pos| {
                            token_similarity_reaches(
                                &batch.representative.tokens,
                                &batch.candidates[batch.indexes[pos]].tokens,
                                batch.threshold,
                                &mut local_workspace,
                            )
                        })
                        .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|handle| handle.join().expect("similarity LCS worker panicked"))
                .collect()
        });
    }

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
