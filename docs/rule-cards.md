# Rule cards

Every rule is an evidence-backed refactoring prompt — never a defect proof, health score, priority, or automatic architecture inference. Issue ID derives from typed subject + semantic anchor (invariant to prose, order, checkout path, line numbers); measurement, threshold, or evidence-set edits update `content_fingerprint`.

In v0.5.0, all **11 deterministic AST, graph, contract, and anti-gaming Codebase rules are `stable`** (eligible for `rules.enforce` -> `policy` Issues and `--gate`). Use `reforge rules --output json` for live per-rule maturity, languages, and measurements. `reforge init --profile agent-guard` (default) and `--profile full` enable all 11 `stable` rules; `--profile starter` enables the 4 core `stable` rules (`large_file`, `long_function`, `dependency_cycle`, `duplicate_file`).

| Rule | Maturity | Inspection claim | Capability | Legitimate exceptions |
| --- | --- | --- | --- | --- |
| `reforge.codebase.large_file` | `stable` | File exceeds line bound. | file inventory | generated facades, tables |
| `reforge.codebase.long_function` | `stable` | Function exceeds line bound. | syntax & symbols | linear tables, parsers |
| `reforge.codebase.complex_function` | `stable` | Estimated branch complexity exceeds bound. | control syntax | explicit state machines |
| `reforge.codebase.deep_nesting` | `stable` | Lexical control nesting exceeds bound. | control syntax | recursive walkers |
| `reforge.codebase.large_type` | `stable` | Type exceeds line span or member bound. | type observations | generated schemas |
| `reforge.codebase.duplicate_file` | `stable` | Multiple files have identical decoded source (≥ min lines). | decoded inventory | templates, snapshots |
| `reforge.codebase.redefined_name` | `stable` | Python name has multiple undecorated defs in one scope. | Python syntax | intentional rebinding |
| `reforge.codebase.architecture_contract` | `stable` | Violates declared layer or capability contracts. | architecture facts | explicit exemptions |
| `reforge.codebase.anti_gaming` | `stable` | Detects `line_golf`, unreasoned waivers, `silent_swallow`, `trivial_wrapper`. | source & syntax | documented no-ops |
| `reforge.codebase.dependency_cycle` | `stable` | Resolved local dependencies form a cycle. | dependency graph | generated modules |
| `reforge.codebase.artificial_fragmentation` | `stable` | Private single-caller parameter bags or tightly coupled micro-module shred clusters. | module & call graph | public API re-export layers |

**Scope notes:** `redefined_name` checks direct undecorated `def`/`async def`/`class` per lexical scope (incl. tests; skips decorators and conditional/loop/try branches). `duplicate_file` hashes complete decoded source (≥ `min-duplicate-file-lines`, default 20; whitespace/comments significant).

## Diff-check guard & ratchet rules (`reforge check`)

In addition to the 11 `reforge analyze` registry rules above, `reforge check` evaluates four diff-scoped local rules (also listed by `reforge rules` and selectable individually via `--rule <id>`; see [Diff Check & Agent Guardrails](agent-workflows.md)):

| Rule | Inspection claim | Trigger / configuration | Legitimate exceptions |
| --- | --- | --- | --- |
| `reforge.architecture.surface_ratchet` | Added production code introduces a new CLI flag (`new_cli_flag`), environment variable read (`new_env_var`), or `legacy`/`compat`/`fallback` branch (`new_compat_branch`). | Opt-in `[architecture.ratchets]` flags (`forbid-new-cli-flags`, `forbid-new-env-vars`, `forbid-new-compat-branches`); skips comments (incl. `/* ... */`), string literals for env/branch checks, non-code extensions, test paths, and `scope.ignore-paths`. | Reviewed surface additions (`--advisory` or updating `[architecture.ratchets]` with `--allow-config-changes`) |
| `reforge.anti_gaming.config_tampering` | Diff deletes, weakens, or adds a weakening `reforge.toml` (including subdirectory configs: adds suppressions, disables/removes rules, narrows scope, relaxes thresholds/presets, guts `[architecture]` contracts, or disables `forbid-new-*` ratchets). | Enabled by default in `reforge check` (even in `--files` mode). | Human-reviewed policy changes (`--allow-config-changes`) |
| `reforge.anti_gaming.test_weakening` | Diff deletes or renames away test files, adds test skips/ignores, introduces single- or multi-line vacuous assertions, or deletes test assertions (including Rust inline `#[cfg(test)]`) without substantive replacement. | Enabled by default in `reforge check`. | Intentional test removals/refactors reviewed with `--advisory` |
| `reforge.anti_gaming.coverage_regression` | Suppressed evidence increases or `unresolved_*` coverage limitations grow on modified analyses. | Enabled by default in `reforge check --baseline`. | Reviewed baseline regeneration |
