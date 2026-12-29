# Codebase analysis

Codebase (`reforge analyze .`) builds one shared workspace index (files, directories, Tree-sitter ASTs/symbols, imports, local dependency graph, naming/duplication signals, test structure) and evaluates enabled rules over it in parallel with deterministic output.

## Signal categories

| Area | Typical signals | Review question |
| --- | --- | --- |
| Responsibilities | Large files/types, long or complex functions, deep nesting, low module cohesion, artificial fragmentation | Does this unit own more than one reason to change? |
| Duplication | Similar functions, duplicate files, repeated literals, duplicate string registries, repeated test setup, overlapping type shapes | Is repetition intentional, or is a shared concept missing? |
| Architecture | Dependency cycles/hubs, enum dispatch scatter, parallel implementations, shadowed abstractions, boundary bypasses, split resources, architecture contracts | Is ownership clear and dependency direction intended? |
| Consistency & anti-gaming | Vocabulary drift, ignored boundary inputs, deviant entry guards, debt markers, line-golf/waiver/wrapper gaming | Has a local workaround leaked beyond its boundary? |

Full catalog: [Rule Reference](rule-cards.md).

## Activation, suppressions & output

Thirteen deterministic AST/graph/anti-gaming rules are `stable` and eligible for `rules.enforce` (`policy` Issues); the remaining 19 heuristic/drift/similarity rules stay honest `preview` advisories. Materialize and customize `reforge.toml` via `reforge init`: default `--profile agent-guard` enables all 13 `stable` deterministic circuit-breaker, topology, contract, and anti-gaming guardrails (zero `preview` heuristic noise for clean convergence in automated hooks/loops), `--profile starter` enables the 4 core `stable` rules, and `--profile full` adds the 19 `preview` advisories for deep manual audits (see [Configuration](configuration.md)). Suppress legitimate exceptions (generated facades, protocol signatures, composition roots, intentional shims) with reasoned `[[suppressions]]` entries instead of loosening global thresholds; any suppression that stops matching is surfaced in `suppression.unused_config_suppressions`.

Each `Issue` binds one typed subject (file, symbol, repository, or group) to `Evidence` (rule, locations, measurements). Always read `coverage` before trusting zero Issues: absence covers only observed files, languages, and enabled rules (unsupported discovered languages mark top-level Codebase coverage `partial`).

```sh
reforge analyze .                                                                  # terminal
reforge analyze . --output html --output-file reforge-report.html                  # standalone HTML
reforge analyze . --output json --output-file reforge-report.json --reproducible   # CI baseline (schema 28)
```

See [Baselines and CI gates](user-guide.md#baselines-and-ci-gates) and [Diff Check & Agent Guardrails](agent-workflows.md).
