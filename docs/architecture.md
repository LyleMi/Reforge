# Architecture

## Crate boundaries

- `tools/reforge`: CLI and config surface (`analyze`, `rules`, `init`, `config`, `comments`, `check`, `map`).
- `crates/reforge-engine`: shared workspace index, execution planner, Codebase/Dataflow detectors, evidence aggregation, and report projection.
- `crates/reforge-schema`: public `Report` (schema 27), stable IDs, typed witnesses, coverage, and baseline comparison.
- `crates/reforge-output`: human, JSON, YAML, SARIF, and offline HTML renderers.
- `web/report-app`: offline React UI embedded into `reforge-output`.

## Pipeline & report model

Each selected source is walked, read, language-classified, and parsed once into a shared workspace index consumed by whichever analyses typed `Config` enables. An analysis is an execution selection and `Coverage` key, not a report wrapper:

```text
Report
├── Coverage (by analysis: languages, rule execution, limitations)
└── Issue
    └── Evidence (Measurement, Location, optional Flow witness)
```

Detectors emit `DetectedEvidence` with a semantic anchor (no report ID). A single static `RuleSpec` registry defines analysis ownership, family, subject kind, observation source, language support, measurements, and description. After suppression, the engine groups Evidence by `(family, Subject)` into `Issue`s; schema projection assigns stable IDs and returns `Report` directly. Debug metrics and Flow IR are materialized only when requested via explicit sidecar flags.

## Comment subsystem

`reforge_engine::api::comments` reuses scope traversal and Tree-sitter parsers with separate versioned inventory/plan types (leaving the report schema unchanged). The optional `comment_hygiene` Codebase rule shares the extractor over indexed ASTs; only explicit comment-apply writes source files.
