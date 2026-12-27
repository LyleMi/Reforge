# Diff check & optional agent guard

Use `reforge check` as a fast diff-scoped guardrail in local hooks, coding-agent Stop hooks, or CI pull requests. For native plugins, skills, and Stop hooks across Antigravity (`agy`), DeepSeek Harness (`dsh`), OpenAI Codex (`codex`), and Claude Code (`claude`), see [Agent & CI Integrations](integrations.md); for pull-request automation, see [GitHub Action](github-action.md).

## Diff check guards (`reforge check`)

- **Diff targets:** check working-tree changes (`reforge check .`), staged edits (`reforge check . --staged`), a git ref range (`reforge check . --diff main...HEAD`), or explicit paths (`reforge check . --files src/auth.ts`).
- **Anti-gaming guards:** by default, `reforge check` fails closed on weakening edits to `reforge.toml` (`reforge.anti_gaming.config_tampering`, opt out with `--allow-config-changes` after human review), added test skips / tautological or deleted test assertions (`reforge.anti_gaming.test_weakening`), and baseline suppression or `unresolved_*` limitation growth when baseline Issues disappear (`reforge.anti_gaming.coverage_regression`). Pass `--advisory` to report without exiting non-zero.

## Optional approval guard (`reforge-workflow`)

`reforge-workflow` is an optional report consumer (never invokes Reforge analyzers). Inputs must be schema 27 reports sharing workspace identity and source revision; conflicting content for one Issue ID fails.

```bash
reforge analyze . --output json --output-file report.json --reproducible
reforge-workflow start --report report.json --goal "split the boundary"
reforge-workflow plan --artifact plan.json
reforge-workflow approve
reforge-workflow mark-applied
reforge-workflow check --kind lint -- cargo clippy --workspace
reforge-workflow check --kind test -- cargo test --workspace
reforge-workflow verify --report report-after.json
```

State lives in `--run <dir>` (default `.reforge-workflow`) using only `run.json`, `reports/`, `plan.json`, `approval.json`, `application.json`, `checks.json`, and `verification.json` (`status` and `validate` are read-only; legacy artifact versions are rejected).

- **Lifecycle (Artifact v6):** `Imported -> Planned -> Approved -> Applied -> Verified` (artifact v5 runs must restart).
- **Plan & scope:** `plan.json` declares selection, `notes`, changes, target-relative write set, and required checks. `approve` freezes plan hash, write set, and workspace snapshot; `mark-applied` rejects edits outside the write set; `check` executes commands directly with timeout and no shell.
- **Verification:** `pass` requires selected Issues absent, every required check passing (≥1 `test`), no coverage downgrade, no suppression growth, no `unresolved_*` coverage limitation growth in selected analyses, no new Issues, and consistent scope. Missing reports/producers or unobservable coverage yields `needs_input`; remaining/new Issues, failed checks, suppression growth, or coverage/limitation degradation yields `failed`.
