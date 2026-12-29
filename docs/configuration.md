# Configuration

`reforge.toml` uses `version = 2`. Generate a guardrail configuration via `reforge init` (defaults to `--profile agent-guard`; also supports `--profile starter` and `--profile full`):

```toml
version = 2

[analysis]
enabled = ["codebase"]

[codebase]
min-duplicate-file-lines = 20
preset = "balanced"

[rules]
disable = []
enable = [
    "reforge.codebase.large_file",
    "reforge.codebase.long_function",
    "reforge.codebase.dependency_cycle",
    "reforge.codebase.duplicate_file",
    "reforge.codebase.complex_function",
    "reforge.codebase.deep_nesting",
    "reforge.codebase.large_type",
    "reforge.codebase.redefined_name",
    "reforge.codebase.anti_gaming",
    "reforge.codebase.architecture_contract",
    "reforge.codebase.enum_dispatch_scatter",
    "reforge.codebase.duplicate_string_registry",
    "reforge.codebase.artificial_fragmentation",
]
enforce = []

[scope]
exclude-tests = false
ignore-paths = []
include-generated = false
include-hidden = false
no-gitignore = false
```

`reforge init` expands the chosen profile directly into `rules.enable` for explicit visibility; you may also set `rules.profile = "agent-guard"` (or `"starter"` / `"full"`) instead of listing individual rule IDs.

## Precedence & rules

Overlay order: **defaults → preset → `reforge.toml` → `--set key=value` → CLI scope flags**. Config discovery stops at the `.git` repository root. Inspect provenance with `reforge config show` and validate with `reforge config validate`. `--set key=value` rejects malformed TOML literals rather than coercing silently to strings.

- `rules.profile` accepts `"agent-guard"`, `"starter"`, or `"full"`:
  - `"agent-guard"` (default for `reforge init`; `reforge check` without `reforge.toml` runs its 12 non-contract rules): enables all 13 `stable` deterministic circuit-breaker, topology, contract, and anti-gaming guardrails (zero `preview` heuristic noise for clean convergence in automated hooks and agent loops).
  - `"starter"` (default for `reforge analyze` when `reforge.toml` or `[rules]` is omitted): enables the 4 core `stable` rules (`large_file`, `long_function`, `dependency_cycle`, `duplicate_file`).
  - `"full"`: enables all 32 Codebase rules, adding the 19 `preview` heuristic/drift/similarity advisories for deep manual audits.
- `rules.{enable,disable,enforce}` accept complete rule IDs or namespace wildcards (`"reforge.*"`, `"reforge.codebase.*"`). Duplicate, unknown, or explicitly conflicting individual IDs error; `rules.disable` overrides rules expanded from `rules.profile` or wildcards.
- `rules.enforce` implies `enable` and accepts `stable` rules only (`policy` Issues; wildcards in `enforce` expand to `stable` rules only). Preview rules emit `advisory` Issues unless gated via `--gate-rule` ([gate guide](user-guide.md#explicit-repository-acceptance-rules)).
- `[architecture]` supports `[[architecture.layers]]` (`from`, `forbid-import`, `forbid-call`, `exempt`), `[[architecture.owners]]` (`resource`, `ops`, `allowed`), `[[architecture.effects]]` (`entry`, `forbid`, `require-guard`, `exempt`), `[[architecture.capabilities]]` (`owner-paths`, `scope`, `forbid-ast-patterns`), and `[architecture.ratchets]` (`forbid-new-cli-flags`, `forbid-new-env-vars`, `forbid-new-compat-branches`) evaluated by `reforge check` ([Diff Check & Agent Guardrails](agent-workflows.md)).
- `[[suppressions]]` entries that match zero detections during a scan are reported honestly in `suppression.unused_config_suppressions` so stale suppressions are surfaced rather than silently lingering.
- `codebase.min-duplicate-file-lines` defaults to `20` (> 0). Preset threshold defaults (wide-deadband physical circuit breakers + heuristic defaults):

| Preset | `max-file-lines` | `max-function-lines` | `max-function-complexity` | `max-nesting-depth` | `max-type-lines` | `max-type-members` | `function-similarity` | `min-module-functions` | `min-clustered-function-percent` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `strict` | 1200 | 150 | 25 | 6 | 400 | 50 | 0.80 | 16 | 40% |
| `balanced` | 2000 | 250 | 35 | 7 | 600 | 75 | 0.85 | 20 | 50% |
| `relaxed` | 3000 | 350 | 50 | 8 | 900 | 100 | 0.90 | 30 | 60% |

## Scope & path exclusions

Scanning applies no file-count or byte cap; scope large repos via explicit ownership exclusions rather than truncation, store reports outside scanned trees, and note that ignore/suppression edits invalidate baseline comparability. Independent detector stages execute in parallel while preserving strictly deterministic output ordering.

`scope.ignore-paths` and repeatable `--ignore-path` accept root-relative case-sensitive paths/globs (`\` → `/`; leading `./` or `/` trimmed; no `!` negation; invalid globs fail with config key), compiled once per walk with early directory pruning across Codebase and `comments`:

- Literal path: file/directory and descendants (`vendor` excludes `vendor/**`, not `vendor-old` or `src/vendor`).
- `*` / `?`: single path segment (`src/*.py`, `src/test_?.py`).
- `**`: cross-directory (`**/*.min.js`, `cases/**`, `**/vendor`).
- Classes / alternatives: `src/test_[ab].py`, `{cases,audits}/**`.
