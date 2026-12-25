<p align="center">
  <img src="assets/reforge-logo.png" alt="Reforge" width="144">
</p>

<h1 align="center">Reforge</h1>

<p align="center">
  Local static analyzer for repository-level structural risk, duplication, and architecture drift.
</p>

<p align="center">
  <a href="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/LyleMi/Reforge/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/LyleMi/Reforge"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/github/license/LyleMi/Reforge"></a>
  <a href="https://lylemi.github.io/Reforge/"><img alt="Documentation" src="https://img.shields.io/badge/docs-read-1556ad"></a>
</p>

Reforge runs offline over a repository and emits evidence-backed `Issue` records (rule ID, locations, measurements, and optional exact Dataflow witnesses) alongside explicit `Coverage` receipts. No source upload, health score, severity ranking, or defect claims.

<p align="center">
  <a href="https://lylemi.github.io/Reforge/playground/"><strong>Agent-code Playground →</strong></a>
  &nbsp;·&nbsp;
  <a href="https://lylemi.github.io/Reforge/sample/"><strong>Example report →</strong></a>
</p>

<p align="center">
  <img src="assets/report-preview.png" alt="Reforge HTML Evidence Workbench" width="900">
</p>

## Quick start

```sh
# Linux / macOS release binary + skill (Windows/pinned: docs/user-guide.md#install)
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/main/scripts/install.sh | sh
# Or CLI only from crates.io
cargo install reforge-cli --locked

reforge analyze .                                              # 4 default Codebase preview rules
reforge init                                                   # generate reforge.toml
reforge analyze . --output html --output-file reforge-report.html
```

## Scope & findings

| Area | Signals |
| --- | --- |
| Responsibilities | Oversized files/types/directories, long/complex functions, deep nesting, broad public surfaces |
| Duplication | Similar functions, repeated literals, repeated test setup, overlapping type shapes |
| Architecture drift | Dependency cycles/hubs, generic buckets, parallel implementations, boundary bypasses |
| Consistency & guards | Naming/vocabulary drift, stale compatibility paths, debt markers, comment hygiene, anti-gaming |

**Codebase languages:** Rust, JS/TS/TSX, Vue, Python, Go, Java, C#, Kotlin, PHP, Ruby, Bash, PowerShell (+ C/C++ dependency graph).

```text
Implementation duplication: 3 related items
  Rule:        reforge.codebase.shadowed_abstraction
  Locations:   forms/legacy_email_validator.py:1, forms/signup_email_validator.py:1, shared/email_validator.py:1
  Measurement: group size 3 (threshold 3)
  Guidance:    Consolidate shared behavior or make separate variants explicit.
```

## Diff checks, maps, comment cleanup & Dataflow

```sh
# Diff-scoped structural review & anti-gaming guards; architectural truth tables
reforge check . --staged
reforge map . --output markdown

# AST-based comment inventory & cleanup (protected comments kept unless --all; see docs/comments.md)
reforge comments pick . --candidates
reforge comments clean . --text 'your code here' [--apply | --all --apply]

# Deterministic SARIF & opt-in Dataflow (alone or combined over one workspace index)
reforge analyze . --output sarif --output-file reforge.sarif --reproducible
reforge analyze . --analysis codebase --analysis dataflow --output json --reproducible
```

Core rules are `preview` advisories; `--gate` targets enforced `stable` rules, while repeatable `--gate-rule <id>` gates selected enabled preview rules ([gate guide](docs/user-guide.md#explicit-repository-acceptance-rules)). See [docs/agent-workflows.md](docs/agent-workflows.md) for `reforge check` guards and [docs/dataflow.md](docs/dataflow.md) for Dataflow policies and coverage limits.

## Documentation & validation

- [User guide](https://lylemi.github.io/Reforge/user-guide.html) · [Codebase analysis](docs/analyses.md) · [Rule reference](docs/rule-cards.md) · [Configuration](docs/configuration.md) · [Diff checks](docs/agent-workflows.md) · [HTML reports](docs/report-app.md) · [Contributing](docs/contributing.md)

```sh
scripts/check-ci.sh   # full CI gate, or core Rust checks directly:
cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings && cargo test --locked --workspace --all-targets --all-features
```
