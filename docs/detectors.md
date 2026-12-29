# Detectors

Every analyzer rule is owned by **Codebase** (source-tree/repository structural, drift, and anti-gaming rules) and enforced by the static `RuleSpec` registry driving `reforge rules`, coverage, activation, enforcement, and suppression validation ([metrics-model.md](metrics-model.md)).

## Codebase rules

Tree-sitter Codebase rules cover 14 languages: Rust, JS/TS/TSX (and Vue `<script>`), Python, Go, Java, C# (`.cs`/`.csx`), Kotlin, Lean 4 (`.lean`), PHP, Ruby, Bash, and PowerShell (with C/C++ also included in the dependency graph). Hidden paths and generated/dependency directories are skipped unless `--include-hidden` / `--include-generated` is set; `--exclude-tests` removes tests globally before detection using unified path classification (`crates/reforge-engine/src/index.rs`).

- **Stable enforceable core rules (13):** `large_file`, `long_function`, `complex_function`, `deep_nesting`, `large_type`, `duplicate_file`, `dependency_cycle`, `redefined_name`, `anti_gaming`, `architecture_contract`, `enum_dispatch_scatter`, `duplicate_string_registry`, and `artificial_fragmentation`. These rules are eligible for `rules.enforce` (`policy` Issues).
- **File & comments:** `large_file` (`max-file-lines`), `comment_hygiene` (unprotected comment hints; [comments.md](comments.md)), `debt_marker` (`TODO`/`FIXME` inside parsed comments), `duplicate_file` (identical decoded source ≥ `min-duplicate-file-lines`, default 20, including tests).
- **Structural & symbol (Tree-sitter; production-only unless noted):** `long_function`, `complex_function`, `deep_nesting`, `large_type`, `low_module_cohesion` (JS/TS/TSX/Vue/Python: ≥2 call- & concept-linked clusters of ≥3 module functions), `redefined_name` (Python incl. tests: repeated undecorated direct definitions in one scope), `similar_functions` (alpha-normalized bodies grouped within language family + callable kind across all 14 Codebase languages), `unused_function` (private free/local functions with no project-wide reference across Rust, JS/TS/TSX, Vue, Python, Go, C#, and Lean 4; test references count).
- **Dependency graph (conservative intra-root imports — JS/TS/Vue incl. `index.*`, Rust `mod`/`include!`/`use`, Python relative incl. `__init__.py`, Ruby `require_relative`, quoted C/C++ `#include`, C# `namespace`/`using` type references, Lean 4 `import`):** `dependency_cycle` (multi-file SCC), `dependency_hub` (outlier fan-in/fan-out, transitive reach, condensation depth, instability %).
- **Macro architecture (`stable`):** `enum_dispatch_scatter` (same enum/union switched across too many files), `duplicate_string_registry` (overlapping static string identifier registries duplicated across files), `artificial_fragmentation` (tightly coupled micro-modules fragmenting one cohesive cluster).
- **Duplication & test risk:** `repeated_literal`, `repeated_error_pattern`, `data_clump`, `test_duplication`, `happy_path_only_tests` (≥3 asserted tests without error/boundary evidence in test bodies/assertions).
- **Drift heuristics (`preview`):** `parallel_implementation` & `shadowed_abstraction` (scoped per language family), `duplicate_type_shape`, `adapter_boundary_bypass`.
- **Agent & anti-gaming signals:** `vocabulary_drift`, `split_resource_ownership`, `ignored_boundary_input`, `deviant_entry_guard`, `architecture_contract`, and `anti_gaming` (multi-language `line_golf` with Go `for`/`if` and TS generic safety, bare/unreasoned waivers including Rust `#[allow(...)]`, Python/JS/TS/Rust `silent_swallow`, single-caller `trivial_wrapper`, `fragmented_split`).

## Isolation & suppressions

- Disabled rules record `enabled_source = "disabled"`, `status = "not_applicable"`, and zero observations; detector stages and AST walks run only when required by selected rules.
- `[[suppressions]]` (`rule`, target-relative `path`, `reason`, optional `line`) filters Evidence before Issue aggregation while recording audit counts in `suppression.by_rule` and surfacing any unmatched entries in `suppression.unused_config_suppressions`. Inline `reforge:ignore` directives are validated across all scanned files.
- Documentation checks are repository contract tests, not analyzer rules on target repos.
