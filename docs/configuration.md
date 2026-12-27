# Configuration

`reforge.toml` uses `version = 2` (generate starter file via `reforge init`):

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
enable = [
  "reforge.codebase.large_file",
  "reforge.codebase.long_function",
  "reforge.codebase.dependency_cycle",
  "reforge.codebase.similar_functions",
]
disable = []
enforce = []

[codebase]
preset = "balanced"
churn = "auto"
max-file-lines = 600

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

Overlay order: **defaults → preset → `reforge.toml` → `--set key=value` → CLI scope flags**. Inspect provenance with `reforge config show` and validate with `reforge config validate`.

- `rules.{enable,disable,enforce}` require complete rule IDs; duplicate, conflicting, or unknown IDs error.
- `enforce` implies `enable` and accepts `stable` rules only (`policy` Issues). Preview rules emit `advisory` Issues unless gated via `--gate-rule` ([gate guide](user-guide.md#explicit-repository-acceptance-rules)); experimental rules stay internal.
- `[architecture.ratchets]` (`forbid-new-cli-flags`, `forbid-new-env-vars`, `forbid-new-compat-branches`) configures opt-in diff-scoped surface ratchets (`reforge.architecture.surface_ratchet`) evaluated by `reforge check` ([Diff Check & Agent Workflows](agent-workflows.md)).
- `codebase.min-duplicate-file-lines` defaults to `20` (> 0). `low_module_cohesion` preset defaults (override via `codebase.min-module-functions` > 0 and `codebase.min-clustered-function-percent` in `0..=100`):

| Preset | `min-module-functions` | `min-clustered-function-percent` |
| --- | ---: | ---: |
| `strict` | 16 | 40% |
| `balanced` | 20 | 50% |
| `relaxed` | 30 | 60% |

## Dataflow policies

Each `[[dataflow.policies]]` entry targets one supported language and exact public sink declarations (unsupported languages or non-unique sinks error; `[dataflow.search]` bounds traversal deterministically without changing rule semantics):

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
```

## Scope & path exclusions

Scanning applies no file-count or byte cap; scope large repos via explicit ownership exclusions rather than truncation, store reports outside scanned trees, and note that ignore/suppression edits invalidate baseline comparability. Analysis runs serially (`CARGO_BUILD_JOBS=4` / `RUST_TEST_THREADS=4` recommended on high-core hosts).

`scope.ignore-paths` and repeatable `--ignore-path` accept root-relative case-sensitive paths/globs (`\` → `/`; leading `./` or `/` trimmed; no `!` negation; invalid globs fail with config key), compiled once per walk with early directory pruning across Codebase, Dataflow, and `comments`:

- Literal path: file/directory and descendants (`vendor` excludes `vendor/**`, not `vendor-old` or `src/vendor`).
- `*` / `?`: single path segment (`src/*.py`, `src/test_?.py`).
- `**`: cross-directory (`**/*.min.js`, `cases/**`, `**/vendor`).
- Classes / alternatives: `src/test_[ab].py`, `{cases,audits}/**`.
