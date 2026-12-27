---
name: reforge-analyze
description: Run Reforge Codebase/Dataflow analysis, diff-scoped structural checks, architectural maps, and comment cleanup while enforcing schema 28 evidence, witness, coverage, and anti-gaming contracts.
---

# Reforge Analyze

Generated contract: CLI `0.5.0`, report schema `28`.

1. Check `reforge --version`; stop on a version mismatch.
2. Choose the command that matches the task:
   - Diff-scoped review before finishing or committing: `reforge check <root>` (or `reforge check <root> --staged`, `--diff <ref>`, or `--files <path>...`). It evaluates changed files against repository structure and fails closed on anti-gaming regressions (`config_tampering`, `test_weakening`, `coverage_regression`).
   - Initialize repository guardrails: `reforge init [path] --profile agent-guard` (default profile; also supports `starter` or `full`).
   - Architectural orientation: `reforge map <root>` (or `--output json`) exports deterministic architectural truth tables (resources, routes, vocabularies, topology) with coverage receipts.
   - Full analysis report: `reforge analyze <root> --output json --output-file <report>.json --reproducible`. Omit `--analysis` for Codebase, pass `--analysis dataflow` for Dataflow alone, or pass `--analysis codebase --analysis dataflow` for one combined report. Request raw metrics, complete Flow IR, or read/syntax diagnostics only through `--metrics-output`, `--flow-ir-output`, or `--diagnostics-output`.
   - Comment inventory and cleanup: `reforge comments pick <root>` inspects comments with protections and review hints; `reforge comments clean <root> ...` previews a diff by default and modifies files only with `--apply`.
3. Treat `issues` as the only decision units and read their nested Evidence. For Dataflow, preserve the source-to-sink order of the witness and never present a partial/unresolved path as exact.
4. Read every selected analysis coverage status, language count, limitation, rule execution, and suppression count (including any `unused_config_suppressions`) before interpreting absence. Empty Issues is an observed zero only for observable coverage.
5. Use `reforge rules --output json` for rule ownership, maturity (`stable`/`preview`), descriptions, languages, default state, and measurements. Put durable settings in versioned `reforge.toml`; temporary overrides use dotted `--set key=value`, `--ignore-path <glob>`, or `--gate <new|all> --gate-rule <rule>`.
6. Do not add suppressions, weaken or delete `reforge.toml` (or pass `--allow-config-changes`), alter thresholds, install dependencies, edit source, or publish changes unless the user explicitly asks.
7. Treat advisory findings as inspection prompts, not a blind zero-issue loop. Never clear warnings by line-golfing, swallowing errors, adding bare waivers, slicing code into single-caller pass-through helpers, obfuscating names, or skipping/weakening/deleting tests; if an advisory finding looks like a false positive, explain why to the user instead of degrading code.
