# Configuration

`reforge.toml` uses `version = 2`. Generate a guardrail configuration via `reforge init` (defaults to `--profile agent-guard`; also supports `--profile starter` and `--profile full`):

```toml
version = 2

[analysis]
enabled = ["codebase"]

[scope]
include-hidden = false
include-generated = false
no-gitignore = false
exclude-tests = false
ignore-paths = []

[rules]
profile = "agent-guard"
enable = []
disable = []
enforce = []

[codebase]
preset = "balanced"
# Preset defaults (override only when needed):
# strict:   max-file-lines = 600,  function-similarity = 0.80
# balanced: max-file-lines = 800,  function-similarity = 0.85
# relaxed:  max-file-lines = 1200, function-similarity = 0.90

[dataflow.search]
max-path-steps = 24
max-function-hops = 8
max-module-hops = 8
max-paths-per-source = 100
max-sinks-per-source = 100
work-budget = 100000

[dataflow.relay]
min-function-hops = 4
min-module-hops = 2
min-relay-percent = 90

[dataflow.fan-out]
min-sinks = 4
min-modules = 3
```

## Precedence & rules

Overlay order: **defaults → preset → `reforge.toml` → `--set key=value` → CLI scope flags**. Config discovery stops at the `.git` repository root. Inspect provenance with `reforge config show` and validate with `reforge config validate`. `--set key=value` rejects malformed TOML literals rather than coercing silently to strings.

- `rules.profile` accepts `"agent-guard"`, `"starter"`, or `"full"`.
- `rules.{enable,disable,enforce}` accept complete rule IDs or namespace wildcards (`"reforge.*"`, `"reforge.codebase.*"`, `"reforge.dataflow.*"`). Duplicate, unknown, or explicitly conflicting individual IDs error; `rules.disable` overrides rules expanded from `rules.profile` or wildcards.
- `rules.enforce` implies `enable` and accepts `stable` rules only (`policy` Issues; wildcards in `enforce` expand to `stable` rules only). Preview rules emit `advisory` Issues unless gated via `--gate-rule` ([gate guide](user-guide.md#explicit-repository-acceptance-rules)).
- `[architecture]` supports `[[architecture.layers]]` (`from`, `forbid-import`, `forbid-call`, `exempt`), `[[architecture.owners]]` (`resource`, `ops`, `allowed`), `[[architecture.effects]]` (`entry`, `forbid`, `require-guard`, `exempt`), and `[architecture.ratchets]` (`forbid-new-cli-flags`, `forbid-new-env-vars`, `forbid-new-compat-branches`) evaluated by `reforge check` ([Diff Check & Agent Guardrails](agent-workflows.md)).
- `[[suppressions]]` entries that match zero detections during a scan are reported honestly in `suppression.unused_config_suppressions` so stale suppressions are surfaced rather than silently lingering.
- `codebase.min-duplicate-file-lines` defaults to `20` (> 0). Preset threshold defaults:

| Preset | `max-file-lines` | `function-similarity` | `min-module-functions` | `min-clustered-function-percent` |
| --- | ---: | ---: | ---: | ---: |
| `strict` | 600 | 0.80 | 16 | 40% |
| `balanced` | 800 | 0.85 | 20 | 50% |
| `relaxed` | 1200 | 0.90 | 30 | 60% |

## Dataflow policies

Each `[[dataflow.policies]]` entry targets one supported language and either repo-local public sink declarations or external/library call targets (`path = "*"`, `"external"`, or `""`):

```toml
[[dataflow.policies]]
name = "http-client"
language = "typescript"
protected-paths = ["src/domain/**"]
adapter-paths = ["src/adapters/http/**"]
exempt-paths = ["src/bin/**"]

[[dataflow.policies.sinks]]
path = "src/transport.ts"
symbol = "send"

# External / library call-target sink example:
[[dataflow.policies.sinks]]
path = "*"
symbol = "fetch"
```

## Scope & path exclusions

Scanning applies no file-count or byte cap; scope large repos via explicit ownership exclusions rather than truncation, store reports outside scanned trees, and note that ignore/suppression edits invalidate baseline comparability. Independent detector stages execute in parallel while preserving strictly deterministic output ordering.

`scope.ignore-paths` and repeatable `--ignore-path` accept root-relative case-sensitive paths/globs (`\` → `/`; leading `./` or `/` trimmed; no `!` negation; invalid globs fail with config key), compiled once per walk with early directory pruning across Codebase, Dataflow, and `comments`:

- Literal path: file/directory and descendants (`vendor` excludes `vendor/**`, not `vendor-old` or `src/vendor`).
- `*` / `?`: single path segment (`src/*.py`, `src/test_?.py`).
- `**`: cross-directory (`**/*.min.js`, `cases/**`, `**/vendor`).
- Classes / alternatives: `src/test_[ab].py`, `{cases,audits}/**`.
