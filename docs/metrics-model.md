# Measurements and evidence

- **Measurement:** typed numeric observation attached to `Evidence` (`name`, numeric value, optional threshold, `unit`). Measurements justify detector triggers—Reforge never aggregates them into grades, health scores, or cross-rule rankings.
- **Issue & Evidence:** `Issue` is the baseline, gate, and SARIF decision unit; nested `Evidence` records rule, message, locations, and measurements. Prose and ordering never alter identity; measurement, threshold, or evidence-set changes update `content_fingerprint` while preserving Issue ID.
- **Coverage:** records the observed denominator, rule activation/maturity, and per-language capability limitations; unresolved/unsupported semantics are never silently omitted.
- **Debug sidecar:** raw Codebase metrics are excluded from the report contract and emitted only via `--metrics-output PATH`.
