# Detectors

Every analyzer rule is owned by **Codebase** (source-tree/repository structural, topology, contract, and anti-gaming rules) and enforced by the static `RuleSpec` registry driving `reforge rules`, coverage, activation, enforcement, and suppression validation ([metrics-model.md](metrics-model.md)).

## Codebase rules

Tree-sitter Codebase rules cover 7 language families (8 grammars): Rust, JS/TS/TSX (and Vue `<script>`), Python, Go, Java, C# (`.cs`/`.csx`), and Lean 4 (`.lean`). Hidden paths and generated/dependency directories are skipped unless `--include-hidden` / `--include-generated` is set; `--exclude-tests` removes tests globally before detection using unified path classification (`crates/reforge-engine/src/index.rs`).

- **Stable enforceable core rules (11):** `large_file`, `long_function`, `complex_function`, `deep_nesting`, `large_type`, `duplicate_file`, `dependency_cycle`, `redefined_name`, `anti_gaming`, `architecture_contract`, and `artificial_fragmentation`. Every rule is eligible for `rules.enforce` (`policy` Issues).
- **File inventory (non-AST):** `large_file` (`max-file-lines`) and `duplicate_file` (identical decoded source ≥ `min-duplicate-file-lines`, default 20, including tests).
- **Structural & symbol (Tree-sitter; production-only unless noted):** `long_function`, `complex_function`, `deep_nesting`, `large_type`, and `redefined_name` (Python incl. tests: repeated undecorated direct definitions in one scope).
- **Dependency graph (conservative intra-root imports — JS/TS/Vue incl. `index.*`, Rust `mod`/`include!`/`use`, Python relative & local modules incl. `__init__.py`, C# `namespace`/`using` type references, Lean 4 `import`):** `dependency_cycle` (multi-file SCC).
- **Macro architecture (`stable`):** `artificial_fragmentation` (single-caller private parameter-bag structs and tightly coupled micro-module shred clusters).
- **Architecture contracts & anti-gaming (`stable`):** `architecture_contract` (declared `[[architecture.layers]]` and `[[architecture.capabilities]]` rules) and `anti_gaming` (multi-language `line_golf` with Go `for`/`if` and TS generic safety, bare/unreasoned waivers including Rust `#[allow(...)]`, Python/JS/TS/Rust `silent_swallow`, and single-caller `trivial_wrapper`).

## Isolation & suppressions

- Disabled rules record `enabled_source = "disabled"`, `status = "not_applicable"`, and zero observations; detector stages and AST walks run only when required by selected rules.
- `[[suppressions]]` (`rule`, target-relative `path`, `reason`, optional `line`) filters Evidence before Issue aggregation while recording audit counts in `suppression.by_rule` and surfacing any unmatched entries in `suppression.unused_config_suppressions`. Inline `reforge:ignore` directives are validated across all scanned files.
- Documentation checks are repository contract tests, not analyzer rules on target repos.
