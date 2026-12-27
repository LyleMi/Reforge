"""Render GitHub Actions step summaries for `reforge check` JSON reports."""

import sys

MAX_LOG_ITEMS = 10
MAX_TABLE_ITEMS = 20


def first_changed_loc(finding, fmt_location):
    locs = finding.get("changed_locations") or []
    return fmt_location(locs[0]) if locs else "-"


def log_check_findings(findings, fmt_location):
    for idx, finding in enumerate(findings[:MAX_LOG_ITEMS], start=1):
        msg = finding.get("message") or finding.get("title", "")
        print(f"  {idx}. [{finding.get('rule', '-')}] {first_changed_loc(finding, fmt_location)} - {msg}")


def append_check_findings_table(lines, findings, md_cell, fmt_location):
    if not findings:
        return
    lines.extend(["### Top findings", "", "| Rule | Location | Message |", "| --- | --- | --- |"])
    for finding in findings[:MAX_TABLE_ITEMS]:
        msg = finding.get("message") or finding.get("title") or ""
        loc = first_changed_loc(finding, fmt_location)
        lines.append(f"| `{md_cell(finding.get('rule', '-'))}` | `{md_cell(loc)}` | {md_cell(msg)} |")
    if len(findings) > MAX_TABLE_ITEMS:
        lines.extend(["", f"_Showing top {MAX_TABLE_ITEMS} of {len(findings)} findings._"])
    lines.append("")


def append_unknown_baseline(lines, unknown_baseline, md_cell):
    if not unknown_baseline:
        return
    lines.extend(["### Unknown baseline states", ""])
    for entry in unknown_baseline[:MAX_LOG_ITEMS]:
        lines.append(f"- `{md_cell(entry.get('issue_id', '-'))}`: {md_cell(entry.get('reason', ''))}")
    lines.append("")


def render_check_summary(data, ctx, md_cell, fmt_location):
    if not isinstance(data, dict) or "finding_count" not in data or "findings" not in data:
        sys.exit(2)
    findings = data.get("findings") or []
    findings_count = int(data.get("finding_count", len(findings)))
    scope = data.get("scope", "unknown")
    changed_files = data.get("changed_files") or []
    skipped = int(data.get("skipped_preexisting", 0))
    unknown_baseline = data.get("unknown_baseline") or []

    print(
        f"Reforge check summary: status={data.get('status', 'unknown')} "
        f"scope={scope} changed_files={len(changed_files)} "
        f"findings={findings_count} skipped_preexisting={skipped}"
    )
    log_check_findings(findings, fmt_location)

    lines = [
        "## Reforge (`check`)",
        "",
        f"- **Status:** `{ctx['status_label']}` (report status: `{data.get('status', 'unknown')}`)",
        f"- **Exit code:** `{ctx['exit_code']}`",
        f"- **Scope:** `{md_cell(scope)}` ({len(changed_files)} changed file(s), {skipped} preexisting skipped)",
        f"- **Findings:** `{findings_count}`",
    ]
    if unknown_baseline:
        lines.append(f"- **Unknown baseline states:** `{len(unknown_baseline)}` (fail-closed)")
    lines.append("")

    append_check_findings_table(lines, findings, md_cell, fmt_location)
    append_unknown_baseline(lines, unknown_baseline, md_cell)
    lines.extend([
        "### Coverage receipt",
        "",
        "Diff-scoped `reforge check` evaluates repository rules over changed files plus "
        "anti-gaming guards (`config_tampering`, `test_weakening`, `coverage_regression`). "
        "Run with `mode: analyze` for full workspace language and rule coverage receipts.",
        "",
    ])
    return findings_count, lines
