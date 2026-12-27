# Reforge v0.4.0

Reforge v0.4.0 turns repository-scale structural analysis into an everyday guardrail for coding agents and pull requests—adding diff-scoped checks with anti-gaming enforcement, architectural truth tables, AST-based comment cleanup, explicit acceptance gates, native coding-agent integrations, and an official GitHub Action.

## Highlights

- **Diff-scoped structural review & anti-gaming guards (`reforge check`):** check working-tree edits, `--staged` changes, git ref ranges (`--diff main...HEAD`), or explicit `--files` against repository-level rules and architecture surface ratchets. Fails closed by default on weakening `reforge.toml` edits (`reforge.anti_gaming.config_tampering`, opt out with `--allow-config-changes` after human review), test skips or deleted/tautological assertions (`reforge.anti_gaming.test_weakening`), and baseline suppression or `unresolved_*` limitation growth when baseline Issues disappear (`reforge.anti_gaming.coverage_regression`). `reforge-workflow verify` enforces matching suppression and limitation regression checks.
- **Agent-signal & architecture rules:** adds workspace fact extraction and Codebase rules for `reforge.codebase.anti_gaming` (`line_golf`, bare waivers, `silent_swallow`, `trivial_wrapper`, `fragmented_split`), `reforge.codebase.split_resource_ownership`, `reforge.codebase.ignored_boundary_input`, `reforge.codebase.deviant_entry_guard`, `reforge.codebase.vocabulary_drift`, `reforge.codebase.architecture_contract`, `reforge.codebase.duplicate_file`, and `reforge.codebase.redefined_name`.
- **Architectural truth tables (`reforge map`):** exports deterministic Markdown or JSON snapshots of observed repository facts (resources, routes/entry points, shared vocabularies, and dependency topology) for human review or agent context.
- **AST-based comment inventory & cleanup (`reforge comments`):** adds `reforge comments pick` and `reforge comments clean` using Tree-sitter nodes across common source, config, and markup grammars (never regex). Default cleanup retains protected comments (doc comments, licenses, tool directives, `TODO`/`FIXME`, generated notices, safety/rationale notes), validates post-edit AST equivalence, supports saved cleanup plans, and pairs with read-only `reforge.codebase.comment_hygiene`.
- **Explicit repository acceptance gates & glob path exclusions:** repeatable `--gate-rule <rule-id>` gates selected enabled preview rules cleanly alongside `--gate new|all`, failing closed on missing/disabled rules, partial coverage, or unreviewed scope/config shifts. `scope.ignore-paths` and repeatable `--ignore-path` support root-relative glob exclusions with early directory pruning across Codebase, Dataflow, and `comments`.
- **First-class agent & GitHub Actions integrations:**
  - Native plugin manifests, skills, and Stop hooks for **Antigravity (`agy`)**, **Claude Code (`claude`)**, **OpenAI Codex (`codex`)**, and **DeepSeek Harness (`dsh`)**, plus `--agent` / `-Agent` selection in `scripts/install.{sh,ps1}` and `scripts/install-agent-workflow.{sh,ps1}`.
  - Official composite **GitHub Action** (`uses: LyleMi/Reforge@v0.4.0`) supporting `check` and `analyze` modes, verified binary downloads (`SHA256SUMS` + `--version`), SARIF/HTML/JSON outputs, baseline gating, and `$GITHUB_STEP_SUMMARY` reporting.
- **Report Workbench, Playground UI & unified documentation:** upgrades the offline React Evidence Workbench (`web/report-app`) and interactive Agent-code Playground (`EN` / `中文`), unifies the mdBook documentation theme, and adds the [Agent & CI Integrations](https://lylemi.github.io/Reforge/integrations.html) and [GitHub Action](https://lylemi.github.io/Reforge/github-action.html) guides.

## Schema & coverage contract

Report schema `27` and workflow artifact schema `6` are unchanged. Core rules remain `preview` advisories by default with no health scores, severity rankings, or unverified defect claims. Dataflow remains opt-in and reports partial and unsupported coverage explicitly—empty `issues` never implies unobserved coverage.

## Upgrade

Use the verified release installer to replace both the binary and the `0.4.0` `reforge-analyze` skill (pass `--agent codex|claude|agy|dsh|all` or `-Agent` to target your coding agent; defaults to `codex`).

Unix:

```sh
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.sh | sh -s -- --version v0.4.0
```

PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.ps1))) -Version v0.4.0
```

CLI binary only from crates.io:

```sh
cargo install reforge-cli --version 0.4.0 --locked
```

GitHub Actions:

```yaml
- uses: LyleMi/Reforge@v0.4.0
  with:
    mode: check
```

Expected binary output is `reforge 0.4.0`; all distributed skills, investigator templates, and plugin manifests require CLI `0.4.0`. The installers and GitHub Action verify `SHA256SUMS` and the binary version before running. Unity, workflow, and calibration remain optional repository components.
