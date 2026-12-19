# Rule cards

Every rule is an advisory refactoring prompt — never a defect proof, health score, priority, or automatic architecture inference. Issue ID derives from typed subject + semantic anchor (invariant to prose, order, checkout path, line numbers); measurement, threshold, evidence-set, or witness edits update `content_fingerprint`.

All 43 core rules are currently `preview`, `default_enabled = false`, `validation_basis = fixture`, semantic version `1.0.0`, and ineligible for `rules.enforce` until each language passes `calibration/README.md` (CLI starter config enables 4 as advisories).

| Rule | Inspection claim | Capability | Fixtures | Legitimate exceptions |
| --- | --- | --- | --- | --- |
| `reforge.codebase.large_file` | File exceeds line bound. | file inventory | over/under bound | generated facades, tables |
| `reforge.codebase.large_directory` | Directory exceeds direct source-file bound. | directory inventory | wide/narrow dirs | flat owned packages |
| `reforge.codebase.comment_hygiene` | Unprotected comment matches empty/dup/template/code hint. | analyzer comments | hint/protected/string | intentional repetition |
| `reforge.codebase.debt_marker` | Comment contains `TODO`/`FIXME`. | source text | comment/non-comment | tracked debt |
| `reforge.codebase.similar_functions` | Normalized bodies are structurally similar. | syntax similarity | cloned/distinct | protocol impls, tests |
| `reforge.codebase.long_function` | Function exceeds line bound. | syntax & symbols | long/short | linear tables, parsers |
| `reforge.codebase.complex_function` | Estimated branch complexity exceeds bound. | control syntax | branchy/linear | explicit state machines |
| `reforge.codebase.deep_nesting` | Lexical control nesting exceeds bound. | control syntax | nested/guard-clause | recursive walkers |
| `reforge.codebase.many_parameters` | Parameter count exceeds bound. | symbol params | over/under arity | FFI & serialization |
| `reforge.codebase.large_type` | Type exceeds line span or member bound. | type observations | large/small types | generated schemas |
| `reforge.codebase.large_public_surface` | File exports exceed bound. | export syntax | broad/narrow | deliberate facades |
| `reforge.codebase.import_heavy_file` | File imports exceed bound. | import syntax | over/under bound | composition roots |
| `reforge.codebase.function_proliferation` | High count, density, and small-function ratio. | function inventory | dense/sparse | parser combinators |
| `reforge.codebase.duplicate_file` | Multiple files have identical decoded source (≥ min lines). | decoded inventory | identical/distinct | templates, snapshots |
| `reforge.codebase.redefined_name` | Python name has multiple undecorated defs in one scope. | Python syntax | dup/distinct/decorated | intentional rebinding |
| `reforge.codebase.low_module_cohesion` | ≥2 call- & concept-linked function clusters in one module. | module call graph | monolith/split | routers, registries |
| `reforge.codebase.unused_function` | Private function lacks project-local references. | symbols & refs | used/unused | reflection, macros |
| `reforge.codebase.repeated_literal` | Literal repeats beyond bound. | parsed literals | repeated/unique | protocol constants |
| `reforge.codebase.repeated_error_pattern` | Error-handling syntax repeats across sites. | error syntax | repeated/distinct | local recovery |
| `reforge.codebase.test_duplication` | Test setup patterns repeat across tests. | test syntax | dup/distinct setup | local readability |
| `reforge.codebase.happy_path_only_tests` | Test group asserts without error/boundary cases. | test syntax | positive-only/mixed | split error suites |
| `reforge.codebase.file_naming_drift` | Directory mixes file naming conventions. | path inventory | mixed/uniform | language-required names |
| `reforge.codebase.directory_drift` | Directory concepts exceed ownership bound. | paths & names | mixed/cohesive | plugin registries |
| `reforge.codebase.data_clump` | Parameter combination recurs across functions. | symbol params | recurring/distinct | stable protocols |
| `reforge.codebase.parallel_implementation` | Similar capabilities implemented independently in one family. | symbol concepts | parallel/cross-lang | platform variants |
| `reforge.codebase.shadowed_abstraction` | Local helpers duplicate a shared abstraction in one family. | symbols & concepts | local/shared overlap | compat shims |
| `reforge.codebase.duplicate_type_shape` | Type field shapes substantially overlap. | type fields | overlapping/distinct | boundary DTOs |
| `reforge.codebase.config_key_drift` | Config/env/route/endpoint keys repeat or drift. | literal concepts | repeated/distinct | external protocol keys |
| `reforge.codebase.fixture_factory_drift` | Test fixture/factory concepts repeat independently. | test symbols | dup/distinct | domain builders |
| `reforge.codebase.generic_bucket_drift` | Generic directory/file accumulates unrelated concepts. | file/dir subjects | generic/cohesive | tiny shared kernels |
| `reforge.codebase.adapter_boundary_bypass` | Naming/syntax suggests direct calls around an adapter. | heuristic concepts | bypass/conforming | bootstrap, migrations |
| `reforge.codebase.stale_compatibility_path` | Compatibility markers lack a retirement boundary. | compat syntax | stale/owned | long-term compat |
| `reforge.codebase.vocabulary_drift` | Overlapping string-literal vocabularies across modules. | literal vocab sets | overlapping/shared | test fixtures, mirrors |
| `reforge.codebase.split_resource_ownership` | Separate areas directly write/parse the same table/state file. | resource facts | split/single owner | migrations, tools |
| `reforge.codebase.ignored_boundary_input` | Declared CLI flag or request field never consumed. | boundary facts | ignored/used | reserved wire fields |
| `reforge.codebase.deviant_entry_guard` | Route/query deviates from majority guard or tenant scope. | boundary & SQL facts | deviant/consistent | public health routes |
| `reforge.codebase.architecture_contract` | Violates declared layer, resource, or entry contracts. | architecture facts | violating/conforming | explicit exemptions |
| `reforge.codebase.anti_gaming` | Detects `line_golf`, bare waivers, `silent_swallow`, `trivial_wrapper`, `fragmented_split`. | source & syntax | gaming/substantive (Py/JS/TS/Rs) | documented no-ops |
| `reforge.codebase.dependency_cycle` | Resolved local dependencies form a cycle. | dependency graph | cyclic/acyclic | generated modules |
| `reforge.codebase.dependency_hub` | File has outlier resolved dependency fan-in/fan-out/depth. | dependency graph | hub/leaf | facades, roots |
| `reforge.dataflow.adapter_flow_bypass` | Exact value path bypasses a single-language adapter policy. | exact Flow IR | bypass/conforming | explicit exemptions |
| `reforge.dataflow.excessive_relay` | Exact path meets configured forwarding depth & ratio. | exact Flow IR | long/short relay | middleware, pipelines |
| `reforge.dataflow.flow_fan_out` | One exact source reaches many cross-module sinks. | exact Flow IR | fan-out/narrow | orchestrators |

**Scope notes:** `redefined_name` checks direct undecorated `def`/`async def`/`class` per lexical scope (incl. tests; skips decorators and conditional/loop/try branches). `low_module_cohesion` (Python) links undecorated module functions on unshadowed bare-name calls with shared concept. `duplicate_file` hashes complete decoded source (≥ `min-duplicate-file-lines`, default 20; whitespace/comments significant).
