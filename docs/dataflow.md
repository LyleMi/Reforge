# Dataflow

Dataflow builds a language-neutral Flow IR over Rust, JavaScript/TypeScript/TSX, and Python. Every workspace language stays in `coverage`: supported languages get capability receipts and observations (reporting per-language `partial` status when `field_flow`/`dynamic_dispatch` remain unsupported or `direct_calls` is partial), while unsupported languages report `unsupported` (`unsupported_language`). Parse errors, unresolved edges (`unresolved_flow_edge`), budget truncation, and missing policies record stable limitation codes rather than speculative edges.

## Preview rules (default off, advisory-only)

- `reforge.dataflow.excessive_relay`: exact complete path meeting all `[dataflow.relay]` inclusive minima (`min-function-hops`, `min-module-hops`, `min-relay-percent`).
- `reforge.dataflow.flow_fan_out`: grouped by source symbol; meets both `[dataflow.fan-out]` minima (`min-sinks`, `min-modules`).
- `reforge.dataflow.adapter_flow_bypass`: requires `[[dataflow.policies]]` and an exact-only complete path bypassing declared adapter paths. Supports both repo-local public sinks (`path` + `symbol`) and external/library call-target sinks (`path = "*"`, `"external"`, or `""`, e.g., `reqwest::get`, `std::fs::write`, `fetch`, `sqlite3.connect`).

Same-module forwarding, modeled/unresolved paths, unsupported semantics, generated/test sources (test-origin calls never poison production entrypoints), and truncated searches never emit false exact witnesses.

## Frontend capabilities

- **Rust:** expression-valued `if` and `match` branch merging, `Result<T, E>`/`Option<T>` inner type unwrapping across `?`, `.unwrap()`, `.expect()`, and `if let Some/Ok`, basic closure/block forwarding, and cross-crate resolution within the same Cargo workspace.
- **JS/TS/TSX & Python:** Tree-sitter AST import extraction (multi-line ES imports, default/namespace imports, CommonJS `require`, multi-line Python `from ... import (...)`), class method & `this`/`self`/module-qualified calls, destructured and default parameters, value-preserving `await` / TS `as` / `!` forwarding, and zero unsound cross-repo global unique-name fallbacks.

## Search budgets vs. thresholds

- `[dataflow.search]` (`max-path-steps`, `max-function-hops`, `max-module-hops`, `max-paths-per-source`, `max-sinks-per-source`, `work-budget`) bounds deterministic traversal with visited-state memoization and honest per-source budget truncation accounting without altering rule claims.
- `[dataflow.relay]` and `[dataflow.fan-out]` set signal thresholds. Always interpret zero Issues alongside `partial`/`unsupported` coverage receipts.
