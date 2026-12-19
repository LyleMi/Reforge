# Report format

`reforge_schema::Report` (`schema_version = 27`, strict deserialization rejecting unknown fields) contains: `schema_version`, `producer`, `target`, `provenance`, `summary`, `suppression`, `coverage`, `issues`, and optional `baseline_comparison`. Older schemas are rejected; regenerate with the current CLI.

- **`provenance`**: identity scheme (`reforge-identity-v7`), evaluated scope digest, per-analysis config/policy digests, and per-rule semantic version + evaluation digest.
- **`issues`**: `kind` (`advisory` | `policy`), `analysis`, `family`, typed `subject`, prose, `evidence`, stable ID (`ri7-*`), and `content_fingerprint` (`rc7-*`).
  - Subject entities store independent `key`, `path`, and optional `symbol` (groups hold structured entity members). Symbol keys encode language, qualified owner, kind, name, and signature/disambiguator. Prose, ordering, checkout path, comments, and line numbers never affect identity.
  - `evidence` carries `re7-*` ID (rule + semantic anchor), measurements, locations, and optional Dataflow witness (typed source/sink, ordered steps, hop counts, and `exact` | `modeled` | `unresolved` | `unsupported` resolution; policy witnesses require all-exact value-preserving edges).
  - Measurements, thresholds, evidence-set edits, or substantive witness edits change `content_fingerprint` while keeping the `ri7-*` ID.
- **`coverage`**: keyed by analysis and language with capability receipts (syntax, symbols, lexical scopes, local def-use, direct calls, call/return composition, field flow, dynamic dispatch) and per-rule maturity, activation source, status, observation count, and limitations. Zero Evidence never erases the observed denominator.
- **`baseline_comparison`**: maps every current/previous Issue ID to `new`, `unchanged`, `updated` (same ID, changed fingerprint), `absent`, or `unknown` (with optional reason when scope, config/policy, rule semantics, analysis set, or coverage changed). Requires matching producer name, identity scheme, and workspace identity; producer version and unrelated analyses may differ.
