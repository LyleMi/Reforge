# Rule cards

Every rule is an evidence-backed refactoring prompt — never a defect proof, health score, priority, or automatic architecture inference. Issue ID derives from typed subject + semantic anchor (invariant to prose, order, checkout path, line numbers); measurement, threshold, evidence-set, or witness edits update `content_fingerprint`.

In v0.5.0, **14 deterministic AST, graph, and anti-gaming rules are `stable`** (eligible for `rules.enforce` -> `policy` Issues and `--gate`), while **29 heuristic, drift, similarity, and Dataflow rules remain honest `preview`** (`advisory` Issues, selectively gateable via `--gate-rule`). Use `reforge rules --output json` for live per-rule maturity, languages, and measurements, and `reforge init --profile agent-guard` to enable the default guardrail set.

| Rule | Maturity | Inspection claim | Capability | Legitimate exceptions |
| --- | --- | --- | --- | --- |
| `reforge.codebase.large_file` | `stable` | File exceeds line bound. | file inventory | generated facades, tables |
| `reforge.codebase.large_directory` | `stable` | Directory exceeds direct source-file bound. | directory inventory | flat owned packages |
| `reforge.codebase.comment_hygiene` | `preview` | Unprotected comment matches empty/dup/template/code hint. | analyzer comments | intentional repetition |
| `reforge.codebase.debt_marker` | `preview` | Parsed comment contains `TODO`/`FIXME`. | comment AST | tracked debt |
| `reforge.codebase.similar_functions` | `preview` | Normalized bodies are structurally similar. | syntax similarity | protocol impls, tests |
| `reforge.codebase.long_function` | `stable` | Function exceeds line bound. | syntax & symbols | linear tables, parsers |
| `reforge.codebase.complex_function` | `stable` | Estimated branch complexity exceeds bound. | control syntax | explicit state machines |
| `reforge.codebase.deep_nesting` | `stable` | Lexical control nesting exceeds bound. | control syntax | recursive walkers |
| `reforge.codebase.many_parameters` | `stable` | Parameter count exceeds bound. | symbol params | FFI & serialization |
| `reforge.codebase.large_type` | `stable` | Type exceeds line span or member bound. | type observations | generated schemas |
| `reforge.codebase.large_public_surface` | `stable` | File exports exceed bound. | export syntax | deliberate facades |
| `reforge.codebase.import_heavy_file` | `stable` | File imports exceed bound. | import syntax | composition roots |
| `reforge.codebase.function_proliferation` | `preview` | High count, density, and small-function ratio. | function inventory | parser combinators |
| `reforge.codebase.duplicate_file` | `stable` | Multiple files have identical decoded source (≥ min lines). | decoded inventory | templates, snapshots |
| `reforge.codebase.redefined_name` | `stable` | Python name has multiple undecorated defs in one scope. | Python syntax | intentional rebinding |
| `reforge.codebase.low_module_cohesion` | `preview` | ≥2 call- & concept-linked function clusters in one module. | module call graph | routers, registries |
| `reforge.codebase.unused_function` | `preview` | Private function lacks project-local references. | symbols & refs | reflection, macros |
| `reforge.codebase.repeated_literal` | `preview` | Literal repeats beyond bound. | parsed literals | protocol constants |
| `reforge.codebase.repeated_error_pattern` | `preview` | Error-handling syntax repeats across sites. | error syntax | local recovery |
| `reforge.codebase.test_duplication` | `preview` | Test setup patterns repeat across tests. | test syntax | local readability |
| `reforge.codebase.happy_path_only_tests` | `preview` | Test group asserts without error/boundary cases. | test AST assertions | split error suites |
| `reforge.codebase.file_naming_drift` | `preview` | Directory mixes file naming conventions. | path inventory | language-required names |
| `reforge.codebase.directory_drift` | `preview` | Directory concepts exceed ownership bound. | paths & names | plugin registries |
| `reforge.codebase.data_clump` | `preview` | Parameter combination recurs across functions. | symbol params | stable protocols |
| `reforge.codebase.parallel_implementation` | `preview` | Similar capabilities implemented independently in one family. | symbol concepts | platform variants |
| `reforge.codebase.shadowed_abstraction` | `preview` | Local helpers duplicate a shared abstraction in one family. | symbols & concepts | compat shims |
| `reforge.codebase.duplicate_type_shape` | `preview` | Type field shapes substantially overlap. | type fields | boundary DTOs |
| `reforge.codebase.config_key_drift` | `preview` | Config/env/route/endpoint keys repeat or drift. | literal concepts | external protocol keys |
| `reforge.codebase.fixture_factory_drift` | `preview` | Test fixture/factory concepts repeat independently. | test symbols | domain builders |
| `reforge.codebase.generic_bucket_drift` | `preview` | Generic directory/file accumulates unrelated concepts. | file/dir subjects | tiny shared kernels |
| `reforge.codebase.adapter_boundary_bypass` | `preview` | Naming/syntax suggests direct calls around an adapter. | heuristic concepts | bootstrap, migrations |
| `reforge.codebase.stale_compatibility_path` | `preview` | Compatibility markers lack a retirement boundary. | compat syntax | long-term compat |
| `reforge.codebase.vocabulary_drift` | `preview` | Overlapping string-literal vocabularies across modules. | literal vocab sets | test fixtures, mirrors |
| `reforge.codebase.split_resource_ownership` | `preview` | Separate areas directly write/parse the same table/state file. | resource facts | migrations, tools |
| `reforge.codebase.ignored_boundary_input` | `preview` | Declared CLI flag or request field never consumed. | boundary facts | reserved wire fields |
| `reforge.codebase.deviant_entry_guard` | `preview` | Route/query deviates from majority guard or tenant scope. | boundary & SQL facts | public health routes |
| `reforge.codebase.architecture_contract` | `stable` | Violates declared layer, resource, or entry contracts. | architecture facts | explicit exemptions |
| `reforge.codebase.anti_gaming` | `stable` | Detects `line_golf`, unreasoned waivers, `silent_swallow`, `trivial_wrapper`, `fragmented_split`. | source & syntax | documented no-ops |
| `reforge.codebase.dependency_cycle` | `stable` | Resolved local dependencies form a cycle. | dependency graph | generated modules |
| `reforge.codebase.dependency_hub` | `preview` | File has outlier resolved dependency fan-in/fan-out/depth. | dependency graph | facades, roots |
| `reforge.dataflow.adapter_flow_bypass` | `preview` | Exact value path bypasses a single-language adapter policy. | exact Flow IR | explicit exemptions |
| `reforge.dataflow.excessive_relay` | `preview` | Exact path meets configured forwarding depth & ratio. | exact Flow IR | middleware, pipelines |
| `reforge.dataflow.flow_fan_out` | `preview` | One exact source reaches many cross-module sinks. | exact Flow IR | orchestrators |

**Scope notes:** `redefined_name` checks direct undecorated `def`/`async def`/`class` per lexical scope (incl. tests; skips decorators and conditional/loop/try branches). `low_module_cohesion` (Python) links undecorated module functions on unshadowed bare-name calls with shared concept. `duplicate_file` hashes complete decoded source (≥ `min-duplicate-file-lines`, default 20; whitespace/comments significant).

## Diff-check guard & ratchet rules (`reforge check`)

In addition to the 43 `reforge analyze` registry rules above, `reforge check` evaluates four diff-scoped local rules (also listed by `reforge rules` and selectable individually via `--rule <id>`; see [Diff Check & Agent Guardrails](agent-workflows.md)):

| Rule | Inspection claim | Trigger / configuration | Legitimate exceptions |
| --- | --- | --- | --- |
| `reforge.architecture.surface_ratchet` | Added production code introduces a new CLI flag (`new_cli_flag`), environment variable read (`new_env_var`), or `legacy`/`compat`/`fallback` branch (`new_compat_branch`). | Opt-in `[architecture.ratchets]` flags (`forbid-new-cli-flags`, `forbid-new-env-vars`, `forbid-new-compat-branches`); skips comments (incl. `/* ... */`), non-code extensions, test paths, and `scope.ignore-paths`. | Reviewed surface additions (`--advisory` or updating `[architecture.ratchets]` with `--allow-config-changes`) |
| `reforge.anti_gaming.config_tampering` | Diff deletes or weakens `reforge.toml` (adds suppressions, disables/removes rules, narrows scope, relaxes thresholds/presets, guts `[architecture]`/`[[dataflow.policies]]`, or disables `forbid-new-*` ratchets). | Enabled by default in `reforge check` (even in `--files` mode). | Human-reviewed policy changes (`--allow-config-changes`) |
| `reforge.anti_gaming.test_weakening` | Diff deletes test files, adds test skips/ignores, introduces single- or multi-line vacuous assertions, or deletes test assertions (including Rust inline `#[cfg(test)]`) without substantive replacement. | Enabled by default in `reforge check`. | Intentional test removals/refactors reviewed with `--advisory` |
| `reforge.anti_gaming.coverage_regression` | Suppressed evidence increases or `unresolved_*` coverage limitations grow on modified analyses. | Enabled by default in `reforge check --baseline`. | Reviewed baseline regeneration |
