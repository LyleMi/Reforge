<p align="center">
  <img src="assets/reforge-logo.png" alt="Reforge" width="144">
</p>

<h1 align="center">Reforge</h1>

<p align="center">
  Deterministic, offline code-quality guardrails that prevent coding agents and fast PRs from degrading your codebase.
</p>

<p align="center">
  <a href="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/LyleMi/Reforge/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/LyleMi/Reforge/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/LyleMi/Reforge"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/github/license/LyleMi/Reforge"></a>
  <a href="https://lylemi.github.io/Reforge/"><img alt="Documentation" src="https://img.shields.io/badge/docs-read-1556ad"></a>
</p>

The patch works. The tests pass. Yet a coding agent copied an old workaround, bypassed a service boundary, closed a dependency cycle, weakened or deleted a test, or quietly loosened config to make CI green. Reforge runs 100% offline across your entire repository to catch those cross-file regressions and anti-gaming patterns deterministically—backing every finding with exact source locations, measurements, and explicit coverage receipts instead of opaque health scores or severity theater.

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
| **Single-file linters** | Syntax and local style in one file at a time | Cross-file duplication, boundary bypasses, dependency cycles, and split resource ownership | Deterministic, but easy for agents to game via bare waivers, wrapper churn, config edits, or weakened tests |
| **LLM PR reviewers** | Diff hunks and partial file context | Repository-wide patterns outside the diff; silently skips unread files | Non-deterministic prose, uploads source code, and cannot prove what was actually covered |
| **Reforge** | Whole-repository AST, symbol, and dependency graph index | Declares every unsupported language, parse error, stale suppression, or partial surface up front in `coverage` and `suppression` | 100% offline and reproducible; exact Schema 28 `Issue` evidence, native Stop hooks, and fail-closed anti-gaming guards |

## Quick start

```sh
# Linux (x86_64/aarch64) & macOS verified binary + skill (Windows & --agent options: docs/user-guide.md#install)
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.sh | sh -s -- --version v0.5.0
# Or CLI only from crates.io (lean core grammars by default; add --features extended-comments for 13 extra comment-cleanup grammars)
cargo install reforge-cli --version 0.5.0 --locked

reforge init --profile agent-guard                             # generate v0.5.0 guardrail reforge.toml
reforge check . --staged                                       # diff-scoped structural & anti-gaming guard
reforge map .                                                  # deterministic architectural truth tables + coverage receipt
reforge analyze . --output html --output-file report.html      # full workspace scan + offline HTML workbench
reforge comments pick . --candidates                           # AST-based comment inventory & cleanup
```

`reforge init` defaults to `--profile agent-guard`, enabling the 13 `stable` deterministic circuit-breaker, topology, contract, and anti-gaming guardrails (zero `preview` heuristic noise for clean convergence in automated hooks/loops) so initializing `reforge.toml` never weakens `reforge check`; `--profile starter` enables the 4 core `stable` rules and `--profile full` adds the 19 `preview` advisories for deep manual audits. Exit codes are distinct: `0` pass/clean, `1` findings or gate failure, `2` usage, invalid `reforge.toml`, or git/IO error.

## Agent & CI integrations

Drop Reforge directly into your coding agent loop or pull-request CI with zero shell/AWK/Python wrappers:

- **GitHub Actions** ([docs/github-action.md](docs/github-action.md)):

  ```yaml
  - uses: actions/checkout@v7
    with:
      fetch-depth: 0
  - uses: LyleMi/Reforge@v0.5.0
    with:
      mode: check # diff-scoped structural review + anti-gaming guards + native `reforge summary`
  ```

- **Antigravity (`agy`)**: native plugin manifest (`.antigravity-plugin/plugin.json`) + root `hooks.json` invoking `reforge hook stop --agent agy` directly.
- **Claude Code (`claude`)**: native plugin manifest (`.claude-plugin/plugin.json`) + `hooks/hooks.json` invoking `reforge hook stop --agent claude` directly.
- **DeepSeek Harness (`dsh`)**: Cordis snippet (`integrations/dsh/cordis.patch.yml`) + `hooks/dsh-hooks.json` invoking `reforge hook stop --agent dsh` directly.
- **OpenAI Codex (`codex`)**: native plugin manifest (`.codex-plugin/plugin.json`, `.codex-plugin/bundle.json`) + bundled `reforge-analyze` skill (`--agent codex`).

```sh
# Install verified v0.5.0 binary + skill for your coding agent (codex | claude | agy | dsh | all)
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.sh | sh -s -- --version v0.5.0 --agent claude

# Or install full native plugin, hooks, and non-destructive managed instructions from a checkout
scripts/install-agent-workflow.sh --agent agy --skip-cli
```

See [docs/integrations.md](docs/integrations.md) for per-agent global and project-local setups, native `reforge hook stop` fail-closed guarantees, managed-block instruction upserts, and PowerShell commands.

## What Reforge checks

| Area | Signals |
| --- | --- |
| Responsibilities | Oversized files/types, long/complex functions, deep nesting, low module cohesion, artificial fragmentation |
| Duplication | Similar functions, duplicate files, repeated literals, duplicate string registries, repeated test setup, overlapping type shapes |
| Architecture drift | Dependency cycles/hubs, enum dispatch scatter, parallel implementations, shadowed abstractions, boundary bypasses, split resource ownership, architecture contracts & surface ratchets |
| Agent & review guards | Config tampering (including deleted `reforge.toml` and gutted contracts), test weakening (including deleted test files, multi-line vacuous assertions, and Rust `#[cfg(test)]`), coverage regressions, line-golf/waiver/wrapper anti-gaming, ignored boundary inputs, deviant entry guards, comment hygiene |

**Codebase languages:** Rust, JS/TS/TSX, Vue, Python, Go, Java, C#, Kotlin, Lean 4, PHP, Ruby, Bash, PowerShell (+ C/C++ dependency graph).

```text
Implementation duplication: 3 related items
  Rule:        reforge.codebase.shadowed_abstraction
  Locations:   forms/legacy_email_validator.py:1, forms/signup_email_validator.py:1, shared/email_validator.py:1
  Measurement: group size 3 (threshold 3)
  Guidance:    Consolidate shared behavior or make separate variants explicit.
```

## CI gates & comment cleanup

```sh
# Diff checks against a branch or explicit files
reforge check . --diff main...HEAD --baseline reforge-baseline.json

# AST-safe comment cleanup (protected comments kept unless --all; see docs/comments.md)
reforge comments clean . --text 'your code here' [--apply | --all --apply]

# Deterministic SARIF, JSON, & Step Summary Markdown
reforge analyze . --output sarif --output-file reforge.sarif --reproducible
reforge analyze . --output json --output-file report.json --reproducible
reforge summary --input report.json --mode analyze
```

Thirteen deterministic AST/graph/anti-gaming core rules are `stable` and eligible for `rules.enforce` (`policy` Issues gated by `--gate`), while 19 heuristic/drift/similarity rules stay honest `preview` advisories (selectively gateable via repeatable `--gate-rule <id>`, failing closed on incomplete coverage; see [gate guide](docs/user-guide.md#explicit-repository-acceptance-rules)). See [docs/agent-workflows.md](docs/agent-workflows.md) for `reforge check` guards and architecture contracts.

## Documentation & validation

- [User guide](https://lylemi.github.io/Reforge/user-guide.html) · [Integrations](docs/integrations.md) · [GitHub Action](docs/github-action.md) · [Codebase analysis](docs/analyses.md) · [Rule reference](docs/rule-cards.md) · [Configuration](docs/configuration.md) · [Diff checks](docs/agent-workflows.md) · [Comments](docs/comments.md) · [HTML reports](docs/report-app.md) · [Contributing](docs/contributing.md)

```sh
scripts/check-ci.sh   # full CI gate, or core Rust checks directly:
cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets --all-features -- -D warnings && cargo test --locked --workspace --all-targets --all-features && cargo test --locked --workspace --no-default-features
```
