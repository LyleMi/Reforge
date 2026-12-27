use std::collections::HashMap;

use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimilarityComparisonStats {
    pub total_candidate_pairs: usize,
    /// Pairs passing the lossless filters when actually visited by grouping.
    pub indexed_candidate_pairs: usize,
    pub multiset_pruned_pairs: usize,
    pub lcs_comparisons: usize,
}

/// Pairwise oracle helper retained for lossless index property verification.
#[cfg(test)]
pub(super) struct CandidateIndex<'a> {
    candidates: &'a [FunctionCandidate],
    threshold: f64,
    pub stats: SimilarityComparisonStats,
}

#[cfg(test)]
impl<'a> CandidateIndex<'a> {
    pub(super) fn new(candidates: &'a [FunctionCandidate], threshold: f64) -> Self {
        Self {
            candidates,
            threshold,
            stats: SimilarityComparisonStats {
                total_candidate_pairs: candidates
                    .len()
                    .saturating_mul(candidates.len().saturating_sub(1))
                    / 2,
                ..SimilarityComparisonStats::default()
            },
        }
    }

    pub(super) fn contains(&mut self, left: usize, right: usize) -> bool {
        let left = &self.candidates[left];
        let right = &self.candidates[right];
        if left.family != right.family
            || left.category != right.category
            || length_ratio(left.tokens.len(), right.tokens.len()) < self.threshold
        {
            return false;
        }
        if multiset_dice_upper_bound(left, right) < self.threshold {
            self.stats.multiset_pruned_pairs += 1;
            return false;
        }
        self.stats.indexed_candidate_pairs += 1;
        true
    }
}

pub(super) struct BucketQueryResult {
    pub surviving_positions: Vec<usize>,
    pub multiset_pruned: usize,
}

/// Lossless length-bucketed + rarest-token inverted-index prefilter for a
/// single `(LanguageFamily, FunctionCategory)` candidate bucket.
pub(super) struct BucketIndex<'a> {
    candidates: &'a [FunctionCandidate],
    indexes: &'a [usize],
    threshold: f64,
    /// `(token_len, bucket_pos)` sorted ascending for O(log N) length-ratio windowing.
    by_length: Vec<(usize, usize)>,
    /// Inverted index mapping `TokenId -> sorted bucket_pos` of every candidate containing it.
    inverted: HashMap<TokenId, Vec<usize>>,
    /// Per-candidate rarest-first prefix tokens whose combined multiplicity guarantees
    /// any candidate reaching `multiset_dice_upper_bound >= threshold` shares >= 1 token.
    prefix_tokens: Vec<Vec<TokenId>>,
    /// Reusable deduplication stamp array across queries.
    seen_stamp: Vec<u32>,
    current_stamp: u32,
}

impl<'a> BucketIndex<'a> {
    pub(super) fn new(
        candidates: &'a [FunctionCandidate],
        indexes: &'a [usize],
        threshold: f64,
    ) -> Self {
        let mut by_length = indexes
            .iter()
            .enumerate()
            .map(|(bucket_pos, &cand_idx)| (candidates[cand_idx].tokens.len(), bucket_pos))
            .collect::<Vec<_>>();
        by_length.sort_unstable();

        let mut inverted: HashMap<TokenId, Vec<usize>> = HashMap::new();
        if threshold > 0.0 {
            for (bucket_pos, &cand_idx) in indexes.iter().enumerate() {
                for &(token, _) in &candidates[cand_idx].token_counts {
                    inverted.entry(token).or_default().push(bucket_pos);
                }
            }
        }

        let mut prefix_tokens = Vec::with_capacity(indexes.len());
        if threshold > 0.0 {
            for &cand_idx in indexes {
                let candidate = &candidates[cand_idx];
                let len = candidate.tokens.len();
                // Any B with length_ratio(L, M) >= t satisfies M >= L * t, so
                // overlap(A, B) >= t * (L + M) / 2 >= t * (1 + t) * L / 2.
                // Using floor() adds a conservative safety margin against rounding.
                let min_required_overlap =
                    ((threshold * (1.0 + threshold) * len as f64) / 2.0).floor() as usize;
                if min_required_overlap == 0 {
                    prefix_tokens.push(Vec::new());
                    continue;
                }
                let prefix_budget = len.saturating_sub(min_required_overlap) + 1;
                let mut sorted_counts: Vec<(usize, TokenId, usize)> = candidate
                    .token_counts
                    .iter()
                    .map(|&(token, count)| {
                        let df = inverted.get(&token).map_or(0, Vec::len);
                        (df, token, count)
                    })
                    .collect();
                sorted_counts.sort_unstable_by_key(|&(df, token, _)| (df, token));

                let mut prefix = Vec::new();
                let mut covered = 0usize;
                for (_, token, count) in sorted_counts {
                    prefix.push(token);
                    covered += count;
                    if covered >= prefix_budget {
                        break;
                    }
                }
                prefix_tokens.push(prefix);
            }
        }

        Self {
            candidates,
            indexes,
            threshold,
            by_length,
            inverted,
            prefix_tokens,
            seen_stamp: vec![0; indexes.len()],
            current_stamp: 0,
        }
    }

    pub(super) fn query_candidates_after(
        &mut self,
        representative_pos: usize,
        used: &[bool],
    ) -> BucketQueryResult {
        let rep = &self.candidates[self.indexes[representative_pos]];
        let rep_len = rep.tokens.len();

        if self.threshold <= 0.0 {
            let surviving = ((representative_pos + 1)..self.indexes.len())
                .filter(|&pos| !used[pos])
                .collect();
            return BucketQueryResult {
                surviving_positions: surviving,
                multiset_pruned: 0,
            };
        }

        let (lo_idx, hi_idx) = self.length_window_bounds(rep_len);
        let length_compatible_unused =
            self.count_length_compatible_unused(lo_idx, hi_idx, representative_pos, rep_len, used);
        if length_compatible_unused == 0 {
            return BucketQueryResult {
                surviving_positions: Vec::new(),
                multiset_pruned: 0,
            };
        }

        let window_len = hi_idx - lo_idx;
        let raw_candidates = if self.should_use_inverted_index(representative_pos, window_len) {
            self.collect_via_inverted_index(representative_pos, rep_len, used)
        } else {
            self.collect_via_length_window(lo_idx, hi_idx, representative_pos, rep_len, used)
        };

        let rep = &self.candidates[self.indexes[representative_pos]];
        let surviving_positions: Vec<usize> = raw_candidates
            .into_iter()
            .filter(|&pos| {
                multiset_dice_upper_bound(rep, &self.candidates[self.indexes[pos]])
                    >= self.threshold
            })
            .collect();
        let multiset_pruned = length_compatible_unused.saturating_sub(surviving_positions.len());

        BucketQueryResult {
            surviving_positions,
            multiset_pruned,
        }
    }

    fn count_length_compatible_unused(
        &self,
        lo_idx: usize,
        hi_idx: usize,
        representative_pos: usize,
        rep_len: usize,
        used: &[bool],
    ) -> usize {
        self.by_length[lo_idx..hi_idx]
            .iter()
            .filter(|&&(cand_len, pos)| {
                pos > representative_pos
                    && !used[pos]
                    && length_ratio(rep_len, cand_len) >= self.threshold
            })
            .count()
    }

    fn should_use_inverted_index(&self, representative_pos: usize, window_len: usize) -> bool {
        let prefix = self
            .prefix_tokens
            .get(representative_pos)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if prefix.is_empty() {
            return false;
        }
        let posting_work: usize = prefix
            .iter()
            .map(|token| {
                let list = self.inverted.get(token).map_or(&[][..], Vec::as_slice);
                let start = list.partition_point(|&pos| pos <= representative_pos);
                list.len() - start
            })
            .sum();
        posting_work <= window_len
    }

    fn collect_via_inverted_index(
        &mut self,
        representative_pos: usize,
        rep_len: usize,
        used: &[bool],
    ) -> Vec<usize> {
        self.next_stamp();
        let stamp = self.current_stamp;
        let mut raw = Vec::new();
        let prefix = self
            .prefix_tokens
            .get(representative_pos)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for token in prefix {
            let Some(list) = self.inverted.get(token) else {
                continue;
            };
            let start = list.partition_point(|&pos| pos <= representative_pos);
            for &pos in &list[start..] {
                if used[pos] || self.seen_stamp[pos] == stamp {
                    continue;
                }
                let cand_len = self.candidates[self.indexes[pos]].tokens.len();
                if length_ratio(rep_len, cand_len) >= self.threshold {
                    self.seen_stamp[pos] = stamp;
                    raw.push(pos);
                }
            }
        }
        raw.sort_unstable();
        raw
    }

    fn collect_via_length_window(
        &self,
        lo_idx: usize,
        hi_idx: usize,
        representative_pos: usize,
        rep_len: usize,
        used: &[bool],
    ) -> Vec<usize> {
        let mut raw: Vec<usize> = self.by_length[lo_idx..hi_idx]
            .iter()
            .filter_map(|&(cand_len, pos)| {
                (pos > representative_pos
                    && !used[pos]
                    && length_ratio(rep_len, cand_len) >= self.threshold)
                    .then_some(pos)
            })
            .collect();
        raw.sort_unstable();
        raw
    }

    fn length_window_bounds(&self, rep_len: usize) -> (usize, usize) {
        let min_len = ((rep_len as f64) * self.threshold)
            .floor()
            .max(0.0) as usize;
        let min_len = min_len.saturating_sub(1);
        let max_len = ((rep_len as f64) / self.threshold).ceil() as usize + 1;
        let lo = self.by_length.partition_point(|&(len, _)| len < min_len);
        let hi = self.by_length.partition_point(|&(len, _)| len <= max_len);
        (lo, hi)
    }

    fn next_stamp(&mut self) {
        self.current_stamp = self.current_stamp.wrapping_add(1);
        if self.current_stamp == 0 {
            self.seen_stamp.fill(0);
            self.current_stamp = 1;
        }
    }
}
