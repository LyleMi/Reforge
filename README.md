<p align="center">
  <img src="assets/reforge-logo.png" alt="Reforge" width="144">
</p>

<h1 align="center">Reforge</h1>

<p align="center">
  Catch the architectural drift, duplicated logic, and anti-gaming that coding agents and fast PRs leave behind.
</p>

<p align="center">
  <a href="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/LyleMi/Reforge/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/LyleMi/Reforge"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/github/license/LyleMi/Reforge"></a>
  <a href="https://lylemi.github.io/Reforge/"><img alt="Documentation" src="https://img.shields.io/badge/docs-read-1556ad"></a>
</p>

The patch works. The tests pass. Yet a coding agent copied an old workaround, bypassed a service boundary, closed a dependency cycle, or weakened a test to make CI green. Reforge runs offline across your entire repository to catch those cross-file patterns deterministically—backing every finding with exact source locations, measurements, and explicit coverage receipts instead of black-box health scores, severity theater, or unverified defect claims.

<p align="center">
  <a href="https://lylemi.github.io/Reforge/playground/"><strong>Agent-code Playground →</strong></a>
  &nbsp;·&nbsp;
  <a href="https://lylemi.github.io/Reforge/sample/"><strong>Example report →</strong></a>
  &nbsp;·&nbsp;
  <a href="docs/integrations.md"><strong>Agent &amp; CI integrations →</strong></a>
</p>

<p align="center">
  <img src="assets/report-preview.png" alt="Reforge HTML Evidence Workbench" width="900">
</p>

## Why Reforge?

| Tool class | What it sees | What it misses | Why teams can (or cannot) trust it |
| --- | --- | --- | --- |
| **Single-file linters** | Syntax and local style in one file at a time | Cross-file duplication, boundary bypasses, dependency cycles, and split resource ownership | Deterministic, but easy for agents to game via bare waivers, wrapper churn, or weakened tests |
| **LLM PR reviewers** | Diff hunks and partial file context | Repository-wide patterns outside the diff; silently skips unread files | Non-deterministic prose, uploads source code, and cannot prove what was actually covered |
| **Reforge** | Whole-repository AST, symbol, dependency graph, and Flow IR index | Declares every unsupported language, parse error, or partial surface up front in `coverage` | 100% offline and reproducible; exact `Issue` evidence and anti-gaming guards—no health scores or severity guessing |

## Quick start

```sh
# Linux / macOS verified binary + skill (Windows & --agent options: docs/user-guide.md#install)
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.sh | sh -s -- --version v0.4.0
# Or CLI only from crates.io
cargo install reforge-cli --version 0.4.0 --locked

reforge check . --staged                                       # diff-scoped structural & anti-gaming guard
reforge map .                                                  # deterministic architectural truth tables
reforge analyze . --output html --output-file report.html      # full workspace scan + offline HTML workbench
reforge comments pick . --candidates                           # AST-based comment inventory & cleanup
```

Generate a customizable `reforge.toml` with `reforge init` (default `reforge analyze .` enables 4 starter Codebase preview rules; `reforge check` enables structural, agent-signal, and anti-gaming checks scoped to your diff).

## Agent & CI integrations

Drop Reforge directly into your coding agent loop or pull-request CI:

- **GitHub Actions** ([docs/github-action.md](docs/github-action.md)):

  ```yaml
  - uses: LyleMi/Reforge@v0.4.0
    with:
      mode: check # diff-scoped structural review + anti-gaming guards + Job Summary
  ```

- **Claude Code (`claude`)**: native plugin manifest (`.claude-plugin/plugin.json`) + `Stop` hook (`hooks/hooks.json`), or install skills via `--agent claude`.
- **Antigravity (`agy`)**: native plugin manifest (`.antigravity-plugin/plugin.json`) + root `hooks.json` `Stop` hook, or install via `--agent agy`.
- **DeepSeek Harness (`dsh`)**: ready-to-use hook snippet (`integrations/dsh/cordis.patch.yml`) + `.dsh/skills/reforge-analyze`, or install via `--agent dsh`.
- **OpenAI Codex (`codex`)**: native plugin manifest (`.codex-plugin/plugin.json`) + investigator agent + bundled `reforge-analyze` skill (`--agent codex`).

```sh
# Install verified v0.4.0 binary + skill for your coding agent (codex | claude | agy | dsh | all)
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.sh | sh -s -- --version v0.4.0 --agent claude

# Or install full native plugin, hooks, and instructions from a checkout
scripts/install-agent-workflow.sh --agent agy --skip-cli
```

See [docs/integrations.md](docs/integrations.md) for per-agent global and project-local setups, Stop hook loop guards, and PowerShell commands.

## What Reforge checks

| Area | Signals |
| --- | --- |
| Responsibilities | Oversized files/types/directories, long/complex functions, deep nesting, broad public surfaces, low module cohesion |
| Duplication | Similar functions, duplicate files, repeated literals, repeated test setup, overlapping type shapes |
| Architecture drift | Dependency cycles/hubs, generic buckets, parallel implementations, shadowed abstractions, boundary bypasses, split resource ownership, architecture contracts |
| Agent & review guards | Config tampering, test weakening, coverage regressions, line-golf/waiver/wrapper anti-gaming, ignored boundary inputs, deviant entry guards, comment hygiene |

**Codebase languages:** Rust, JS/TS/TSX, Vue, Python, Go, Java, C#, Kotlin, PHP, Ruby, Bash, PowerShell (+ C/C++ dependency graph).

```text
Implementation duplication: 3 related items
  Rule:        reforge.codebase.shadowed_abstraction
  Locations:   forms/legacy_email_validator.py:1, forms/signup_email_validator.py:1, shared/email_validator.py:1
  Measurement: group size 3 (threshold 3)
  Guidance:    Consolidate shared behavior or make separate variants explicit.
```

## CI gates, comment cleanup & Dataflow

```sh
# Diff checks against a branch or explicit files
reforge check . --diff main...HEAD --baseline reforge-baseline.json

# AST-safe comment cleanup (protected comments kept unless --all; see docs/comments.md)
reforge comments clean . --text 'your code here' [--apply | --all --apply]

# Deterministic SARIF & opt-in Dataflow (alone or combined over one workspace index)
reforge analyze . --output sarif --output-file reforge.sarif --reproducible
reforge analyze . --analysis codebase --analysis dataflow --output json --reproducible
```

Core rules stay honest `preview` advisories by default: `--gate` enforces `stable` rules, while repeatable `--gate-rule <id>` lets a repository explicitly gate selected preview rules and fails closed on incomplete coverage ([gate guide](docs/user-guide.md#explicit-repository-acceptance-rules)). See [docs/agent-workflows.md](docs/agent-workflows.md) for `reforge check` guards and [docs/dataflow.md](docs/dataflow.md) for Dataflow policies and partial-coverage receipts.

## Documentation & validation

- [User guide](https://lylemi.github.io/Reforge/user-guide.html) · [Integrations](docs/integrations.md) · [GitHub Action](docs/github-action.md) · [Codebase analysis](docs/analyses.md) · [Rule reference](docs/rule-cards.md) · [Configuration](docs/configuration.md) · [Diff checks](docs/agent-workflows.md) · [Comments](docs/comments.md) · [HTML reports](docs/report-app.md) · [Contributing](docs/contributing.md)

```sh
scripts/check-ci.sh   # full CI gate, or core Rust checks directly:
cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings && cargo test --locked --workspace --all-targets --all-features
```
