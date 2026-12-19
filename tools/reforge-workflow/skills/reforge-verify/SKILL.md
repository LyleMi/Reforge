---
name: reforge-verify
description: Optional guard workflow that verifies an Applied artifact v6 workflow with direct checks and fresh `reforge analyze` schema 27 reports.
---

# Reforge Verify

Generated contract: CLI `0.3.1`, report schema `27`, artifact schema `6`.

1. Check `reforge-workflow --version`, `status`, and `validate`; require `Applied`.
2. Run every required command directly with `reforge-workflow check --kind
   <test|build|lint|custom> -- <program> <args...>`. Never use a shell wrapper.
3. Generate a fresh report with `reforge analyze`. Workflow does not invoke analyzers.
4. Finish with `reforge-workflow verify --report <file>...`.
5. Report the recorded `pass`, `failed`, or `needs_input` outcome. Pass requires every selected
   Issue to disappear, all checks (including a test) to pass, no coverage downgrade, no growth in
   suppressions or `unresolved_*` coverage limitations for selected analyses, no new Issue,
   and consistent workspace/write-set state. Missing producers or unobservable coverage needs
   input; never relabel it as pass.
