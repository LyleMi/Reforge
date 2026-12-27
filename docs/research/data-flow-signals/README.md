# Data-flow Signals Research Archive

> **Status:** Archived design rationale. Normative behavior lives in [Dataflow](../../dataflow.md), [Codebase Analysis](../../analyses.md), [Configuration](../../configuration.md), [Report Format](../../report-schema.md), and [Calibration Protocol](https://github.com/LyleMi/Reforge/blob/main/calibration/README.md).

## Decision

- **Shipped:** Bounded, language-neutral Flow IR over Tree-sitter ASTs (exact local def-use, direct-call summaries, explicit `[[dataflow.policies]]`, ordered witnesses, and per-language capability receipts) supporting opt-in preview rules (`adapter_flow_bypass`, `excessive_relay`, `flow_fan_out`).
- **Rejected:** Generic `abnormal_data_flow` scoring, whole-program security taint claims, inferred boundary intent without declared policy, and speculative/unresolved edges inside conservative witnesses.

## Evaluated signal families

| Signal | Confidence tier | Tree-sitter feasibility | Primary false-positive risks | Outcome |
| --- | --- | --- | --- | --- |
| **Boundary policy escape** | Conservative with explicit policy; experimental if inferred | Reliable for declarations, imports, direct calls, and local def-use; no dynamic dispatch/points-to | Defense-in-depth, inline guards, composition roots, framework middleware | Shipped as opt-in `reforge.dataflow.adapter_flow_bypass` (requires explicit `[[dataflow.policies]]`) |
| **Pass-through chains & data clumps** | Experimental | Reliable for parameters, call args, returns, and direct forwarding summaries | Intentional pipelines, middleware, protocol signatures | Shipped as `reforge.dataflow.excessive_relay` + Codebase `data_clump` |
| **Mutable state fan-out & cyclic journeys** | Conservative for writer dispersion; experimental for cyclic journeys | Linear indexing for module writes and bounded direct-call sinks | Orchestrators, event dispatch, telemetry hubs | Shipped as `reforge.dataflow.flow_fan_out` + Codebase `split_resource_ownership` / `dependency_cycle` |
| **Ownership leakage / feature envy** | Experimental | Syntax-only member access lacks full type/receiver ownership across languages | Builders, serializers, adapters, cross-cutting mappers | Deferred; partial structural coverage via `low_module_cohesion` |
| **Representation churn & schema diffusion** | Experimental | Reliable for struct/type shapes; mapping equivalence requires type semantics | Intentional boundary DTOs and wire-format isolation | Partial structural coverage via `duplicate_type_shape` and `vocabulary_drift` |
| **Feasibility & validation design** | Gated rollout | Exact-edge subset is linear/bounded; whole-program points-to is out of scope | Quiet reports mistaken for complete coverage | Adopted capability receipts, explicit `partial`/`unsupported` statuses, and corpus calibration gates |

## Design invariants carried forward

1. **Witness before interpretation:** Record exact source-to-sink edges before emitting findings; never include unresolved or ambiguous edges in an exact witness.
2. **Declared intent:** Policy bypasses require repository-owned configuration naming protected paths, allowed adapters, and exact sink declarations.
3. **Explicit non-coverage:** Parse failures, dynamic dispatch, field/alias flow, unsupported languages, and search-budget truncation surface as coverage limitations rather than silent zeroes.
4. **Bounded deterministic search:** `[dataflow.search]` caps steps, hops, paths, sinks, and work budget deterministically without changing rule semantics.
5. **Evidence-only reporting:** Hop counts and sink fan-out remain typed measurements on `Evidence`, never aggregated into scores or defect claims.
