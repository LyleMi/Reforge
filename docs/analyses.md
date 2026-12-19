# Codebase analysis

Codebase (`reforge analyze .`) builds one shared workspace index (files, directories, Tree-sitter ASTs/symbols, imports, local dependency graph, naming/duplication signals, test structure, optional Git churn) and evaluates enabled rules over it.

## Signal categories

| Area | Typical signals | Review question |
| --- | --- | --- |
| Responsibilities | Large files/types/directories, long or complex functions, broad public surfaces | Does this unit own more than one reason to change? |
| Duplication | Similar functions, repeated literals, repeated test setup, overlapping type shapes | Is repetition intentional, or is a shared concept missing? |
| Architecture | Dependency cycles/hubs, parallel implementations, boundary bypasses, split resources | Is ownership clear and dependency direction intended? |
| Consistency | Naming/vocabulary drift, generic buckets, stale compatibility paths, debt markers, anti-gaming | Has a local workaround leaked beyond its boundary? |

Full catalog: [Rule Reference](rule-cards.md).

## Activation, suppressions & output

Core rules default to `preview`/off in the registry; starter defaults enable four advisories (`large_file`, `long_function`, `dependency_cycle`, `similar_functions`). Materialize and customize `reforge.toml` via `reforge init` (see [Configuration](configuration.md)). Suppress legitimate exceptions (generated facades, protocol signatures, composition roots, intentional shims) with reasoned `[[suppressions]]` entries instead of loosening global thresholds.

Each `Issue` binds one typed subject (file, symbol, repository, or group) to `Evidence` (rule, locations, measurements). Always read `coverage` before trusting zero Issues: absence covers only observed files, languages, and enabled rules.

```sh
reforge analyze .                                                                  # terminal
reforge analyze . --output html --output-file reforge-report.html                  # standalone HTML
reforge analyze . --output json --output-file reforge-report.json --reproducible   # CI baseline
```

See [Baselines and CI gates](user-guide.md#baselines-and-ci-gates) and opt-in [Dataflow analysis](dataflow.md).
