# Calibration protocol

Offline dev infrastructure (the release binary never contains or calls an LLM). Source trees and full reports stay in CI artifacts; this directory commits only manifests, anonymous anchors, labels, normalized summaries, and SHA-256 digests.

## Pipeline

1. `corpus validate` checks manifest version, schema 27, `--config calibration/reforge.toml` collection commands, unique repos, 40-char commits, licenses, all 5 frozen language strata, and mathematical satisfiability of per-stratum repository/share thresholds; `corpus matrix` emits typed metadata only.
2. `verify-reports` verifies repeated Codebase, Dataflow, and combined reports + sidecars for byte-identical determinism, isolation/union parity, coverage parity, and workspace/revision identity, writing a SHA-256 audit manifest.
3. `packet` builds blind review packets (omitting maturity, targets, thresholds, peer labels) while preserving objective `detected` flags for fixture verification. Two isolated reviewers emit provenance-tagged JSON labels (`reviewer_type`, `model`, `version`, `prompt_digest`, `timestamp`, optional adjudicator) scoring instrumentation, detection claim, usefulness, exceptions, action suitability, clustering, and coverage honesty.
4. `validate` checks label completeness/provenance; `summarize` separates dimension denominators by site stratum (`candidate`, `quiet`, `fixture`, `unsupported`), evaluates fixture recall against Reforge's `detected` outcomes, computes Raw agreement, Cohen's κ, Gwet's AC1, and PABAK, and binds metrics to current corpus/audit digests.
5. `verify-promotion` fails closed in release CI if any stable/default rule lacks digest-bound eligible evidence, independently re-verifying stratum distribution thresholds, recomputed Wilson 95% lower bounds, and inter-reviewer agreement metrics.

## Promotion gates (per rule & language)

| Gate | Threshold |
| --- | --- |
| Candidate / quiet samples | ≥40 candidate sites & ≥20 quiet sites across per-stratum repository & share limits in `corpus.toml` (5 repos / ≤25% share / ≥3 quiet repos for Rust & Python; 2 repos / ≤60% share / ≥2 quiet repos for JS & TS; 1 repo / ≤100% share / ≥1 quiet repo for TSX) |
| Wilson 95% lower bounds (candidate stratum) | Detection correctness ≥0.90; usefulness ≥0.80 |
| Inter-reviewer agreement (every non-empty stratum) | Raw ≥0.80; Gwet's AC1 ≥0.60 & PABAK ≥0.60 (Cohen's κ reported alongside; AC1/PABAK avoid the high-prevalence kappa paradox) |
| Integrity | Fixture recall ≥0.90 (verified against actual `detected` status); 100% honest unsupported coverage |

Insufficient samples stay `preview`/off. Calibration promotes only to `stable` advisory (`rules.enforce` always requires explicit opt-in); CI generates reports/audits only—never labels.
