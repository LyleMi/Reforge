# Architecture

## Crate boundaries

Reforge is a 4-crate Rust 2024 workspace (MSRV 1.88):

- `tools/reforge`: `reforge-cli` (`analyze`, `rules`, `init`, `config`, `comments`, `check`, `map`, `hook`, `summary`).
- `crates/reforge-engine`: canonical workspace index (`index.rs`), execution planner, Codebase/Dataflow detectors, evidence aggregation, and report projection.
- `crates/reforge-schema`: public `Report` (schema 28), stable IDs, typed witnesses, `RuleMaturity`, coverage, `SuppressionSummary` (including `unused_config_suppressions`), `load_report`, and baseline comparison.
- `crates/reforge-output`: human, JSON, SARIF, and offline HTML renderers.
- `web/report-app`: offline React UI (IIFE bundle) embedded into `reforge-output`.

Crate and module isolation boundaries are self-enforced via `[[architecture.layers]]` in the root `reforge.toml`.

## Pipeline & report model

Each selected source is walked, read, language-classified, and parsed once into a shared workspace index (`index.rs`) consumed by whichever analyses typed `Config` enables. An analysis is an execution selection and `Coverage` key, not a report wrapper:

```text
Report (schema 28)
├── Coverage (by analysis: languages, rule execution, limitations)
├── Suppression (evidence_count, by_rule, unused_config_suppressions)
└── Issue
    └── Evidence (Measurement, Location, optional Flow witness)
```

Detectors emit `DetectedEvidence` with a semantic anchor (no report ID). A single static `RuleSpec` registry defines analysis ownership, maturity (`stable` | `preview`), family, subject kind, observation source, language support, measurements, and description. Independent detector stages run in parallel with strictly deterministic ordering. After suppression (tracking stale `[[suppressions]]` entries), the engine groups Evidence by `(family, Subject)` into `Issue`s; schema projection assigns stable IDs and returns `Report` directly. Debug metrics and Flow IR are materialized only when requested via explicit sidecar flags.

## Comment subsystem

`reforge_engine::api::comments` reuses scope traversal and Tree-sitter parsers with separate versioned inventory/plan types (leaving the report schema unchanged). The 12 core analyzer grammars are included by default; 13 extra cleanup-only grammars are opt-in via the `extended-comments` Cargo feature. The optional `comment_hygiene` Codebase rule shares the extractor over indexed ASTs; only explicit comment-apply writes source files.
