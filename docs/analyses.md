# Codebase analysis

Codebase (`reforge analyze .`) builds one shared workspace index (files, Tree-sitter ASTs/symbols, imports, local dependency graph, and anti-gaming signals) and evaluates enabled rules over it in parallel with deterministic output.

## Signal categories

| Area | Typical signals | Review question |
| --- | --- | --- |
| Responsibilities | Large files/types, long or complex functions, deep nesting, artificial fragmentation | Does this unit own more than one reason to change, or was a cohesive unit artificially shredded? |
| Duplication & scope hygiene | Identical duplicate files, Python scope name redefinitions | Is repetition intentional, or is a shared module or cleanup needed? |
| Architecture & topology | Local dependency cycles, declared layer & capability architecture contracts | Is ownership clear and dependency direction intended? |
| Anti-gaming | Line-golfing, bare waivers, silent error swallows, trivial single-caller wrappers | Was a structural warning dodged instead of addressed honestly? |

Full catalog: [Rule Reference](rule-cards.md).

## Activation, suppressions & output

All 11 deterministic AST, graph, contract, and anti-gaming rules are `stable` and eligible for `rules.enforce` (`policy` Issues). Materialize and customize `reforge.toml` via `reforge init`: default `--profile agent-guard` enables all 11 `stable` rules, `--profile starter` enables the 4 core `stable` rules, and `--profile full` enables all 11 rules (see [Configuration](configuration.md)). Suppress legitimate exceptions (generated facades, protocol signatures, composition roots) with reasoned `[[suppressions]]` entries instead of loosening global thresholds; any suppression that stops matching is surfaced in `suppression.unused_config_suppressions`.

Each `Issue` binds one typed subject (file, symbol, repository, or group) to `Evidence` (rule, locations, measurements). Always read `coverage` before trusting zero Issues: absence covers only observed files, languages, and enabled rules (unsupported discovered languages mark top-level Codebase coverage `partial`).

```sh
reforge analyze .                                                                  # terminal
reforge analyze . --output sarif --output-file reforge.sarif --reproducible        # SARIF 2.1.0
reforge analyze . --output json --output-file reforge-report.json --reproducible   # CI baseline (schema 28)
```

See [Baselines and CI gates](user-guide.md#baselines-and-ci-gates) and [Diff Check & Agent Guardrails](agent-workflows.md).
