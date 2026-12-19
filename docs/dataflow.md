# Dataflow

Dataflow builds a language-neutral Flow IR over Rust, JavaScript/TypeScript/TSX, and Python. Every workspace language stays in `coverage`: supported languages get capability receipts and observations, while others report `unsupported`. Parse errors, unresolved edges, budget truncation, and missing policies record stable limitation codes rather than speculative edges.

## Preview rules (default off, advisory-only)

- `reforge.dataflow.excessive_relay`: exact complete path meeting all `[dataflow.relay]` inclusive minima (`min-function-hops`, `min-module-hops`, `min-relay-percent`).
- `reforge.dataflow.flow_fan_out`: grouped by source symbol; meets both `[dataflow.fan-out]` minima (`min-sinks`, `min-modules`).
- `reforge.dataflow.adapter_flow_bypass`: requires `[[dataflow.policies]]` and an exact complete path bypassing declared adapter paths.

Same-module forwarding, modeled/unresolved paths, unsupported semantics, generated/test sources, and truncated searches never emit these Issues.

## Search budgets vs. thresholds

- `[dataflow.search]` (`max-path-steps`, `max-function-hops`, `max-module-hops`, `max-paths-per-source`, `max-sinks-per-source`, `work-budget`) bounds deterministic traversal without altering rule claims.
- `[dataflow.relay]` and `[dataflow.fan-out]` set signal thresholds. Always interpret zero Issues alongside `partial`/`unsupported` coverage receipts.
