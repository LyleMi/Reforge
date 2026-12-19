# Calibration protocol

Offline dev infrastructure (the release binary never contains or calls an LLM). Source trees and full reports stay in CI artifacts; this directory commits only manifests, anonymous anchors, labels, normalized summaries, and SHA-256 digests.

## Pipeline

1. `corpus validate` checks manifest version, schema 27, unique repos, 40-char commits, licenses, and all 5 frozen language strata; `corpus matrix` emits typed metadata only.
2. `verify-reports` verifies repeated Codebase, Dataflow, and combined reports + sidecars for byte-identical determinism, isolation/union parity, coverage parity, and workspace/revision identity, writing a SHA-256 audit manifest.
3. `packet` builds blind review packets (omitting maturity, targets, thresholds, peer labels). Two isolated reviewers emit provenance-tagged JSON labels (`reviewer_type`, `model`, `version`, `prompt_digest`, `timestamp`, optional adjudicator) scoring instrumentation, detection claim, usefulness, exceptions, action suitability, clustering, and coverage honesty.
4. `validate` checks label completeness/provenance; `summarize` binds metrics to current corpus/audit digests; `verify-promotion` fails closed in release CI if any stable/default rule lacks digest-bound eligible evidence.

## Promotion gates (per rule & language)

| Gate | Threshold |
| --- | --- |
| Candidate / quiet samples | ≥40 sites across ≥5 repos (≤25% per repo) / ≥20 quiet sites across ≥3 repos |
| Wilson 95% lower bounds | Detection correctness ≥0.90; usefulness ≥0.80 |
| Inter-reviewer agreement | Raw ≥0.80; Cohen's κ ≥0.60 |
| Integrity | Fixture recall ≥0.90; 100% honest unsupported coverage |

Insufficient samples stay `preview`/off. Calibration promotes only to `stable` advisory (`rules.enforce` always requires explicit opt-in); CI generates reports/audits only—never labels.
