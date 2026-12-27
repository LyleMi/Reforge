#!/usr/bin/env python3
"""Render GitHub Actions step summaries from Reforge JSON reports."""

from collections import Counter
import json
import os
import sys

from summary_check import render_check_summary

MAX_CELL_LEN = 180
MAX_LOG_ITEMS = 10
MAX_TABLE_ITEMS = 20


def md_cell(text):
    value = str("" if text is None else text)
    value = value.replace("\r\n", " ").replace("\n", " ").replace("\r", " ")
    value = value.replace("|", "\\|").replace("`", "'")
    if len(value) > MAX_CELL_LEN:
        return value[: MAX_CELL_LEN - 3] + "..."
    return value


def fmt_location(loc):
    path = loc.get("path") or ""
    line = loc.get("line")
    return f"{path}:{line}" if line is not None else path


def first_member_path(members):
    if not isinstance(members, list) or not members:
        return None
    first = members[0]
    if not isinstance(first, dict) or not first.get("path"):
        return None
    extra = f" (+{len(members) - 1})" if len(members) > 1 else ""
    return f"{first['path']}{extra}"


def subject_location(subj):
    if not isinstance(subj, dict):
        return "-"
    entity = subj.get("entity")
    if isinstance(entity, dict) and entity.get("path"):
        return entity["path"]
    return first_member_path(subj.get("members")) or subj.get("kind") or "-"


def issue_location(issue):
    for ev in issue.get("evidence") or []:
        locs = ev.get("locations") or []
        if locs:
            return fmt_location(locs[0])
        witness = ev.get("witness")
        src = witness.get("source") if isinstance(witness, dict) else None
        if isinstance(src, dict) and src.get("path"):
            return fmt_location(src)
    return subject_location(issue.get("subject"))


def merge_limitations(totals, entries):
    for lim in entries or []:
        code = lim.get("code")
        if code:
            count = int(lim.get("count", 0))
            totals[code] = max(totals.get(code, 0), count)


def collect_limitations(a_cov, langs):
    totals = {}
    merge_limitations(totals, a_cov.get("limitations"))
    for r_cov in (a_cov.get("rules") or {}).values():
        merge_limitations(totals, (r_cov or {}).get("limitations"))
    for l_cov in langs.values():
        merge_limitations(totals, (l_cov or {}).get("limitations"))
    return totals


def append_coverage_table(lines, coverage):
    if not coverage:
        return
    lines.extend([
        "### Coverage receipts",
        "",
        "| Analysis | Status | Scanned files | Languages | Limitations |",
        "| --- | --- | --- | --- | --- |",
    ])
    for a_name in sorted(coverage.keys()):
        a_cov = coverage[a_name] or {}
        langs = a_cov.get("languages") or {}
        lang_parts = [
            f"`{md_cell(name)}` ({md_cell((langs[name] or {}).get('status', 'unknown'))}, {(langs[name] or {}).get('files', 0)})"
            for name in sorted(langs.keys())
        ]
        lim_totals = collect_limitations(a_cov, langs)
        lim_str = ", ".join(f"`{md_cell(k)}` ({v})" for k, v in sorted(lim_totals.items())) or "none"
        lines.append(
            f"| `{md_cell(a_name)}` | `{md_cell(a_cov.get('status', 'unknown'))}` "
            f"| {a_cov.get('scanned_files', 0)} | {', '.join(lang_parts) or 'none'} | {lim_str} |"
        )
    lines.append("")


def append_baseline_line(lines, baseline_cmp):
    if not isinstance(baseline_cmp, dict):
        return
    entries = (baseline_cmp.get("issues") or {}).values()
    counts = Counter(entry.get("state") for entry in entries if isinstance(entry, dict) and entry.get("state"))
    if not counts:
        return
    summary = ", ".join(f"`{count}` {state}" for state, count in sorted(counts.items()))
    lines.append(f"- **Baseline comparison:** {summary}")


def issue_rule_name(issue):
    ev = (issue.get("evidence") or [{}])[0]
    return ev.get("rule") or issue.get("family") or "-"


def log_analyze_issues(issues):
    for idx, issue in enumerate(issues[:MAX_LOG_ITEMS], start=1):
        print(f"  {idx}. [{issue_rule_name(issue)}] ({issue.get('kind', '-')}) {issue_location(issue)} - {issue.get('title', '')}")


def append_analyze_findings_table(lines, issues):
    if not issues:
        return
    lines.extend(["### Top findings", "", "| Rule | Kind | Location | Message |", "| --- | --- | --- | --- |"])
    for issue in issues[:MAX_TABLE_ITEMS]:
        ev = (issue.get("evidence") or [{}])[0]
        msg = issue.get("title") or ev.get("message") or ""
        lines.append(
            f"| `{md_cell(issue_rule_name(issue))}` | `{md_cell(issue.get('kind', '-'))}` "
            f"| `{md_cell(issue_location(issue))}` | {md_cell(msg)} |"
        )
    if len(issues) > MAX_TABLE_ITEMS:
        lines.extend(["", f"_Showing top {MAX_TABLE_ITEMS} of {len(issues)} findings._"])
    lines.append("")


def append_generated_reports(lines, ctx):
    outputs = [f"JSON: `{md_cell(ctx['json_path'])}`"]
    for label, key in (("SARIF", "sarif_file"), ("HTML", "html_file")):
        if ctx[key]:
            outputs.append(f"{label}: `{md_cell(ctx[key])}`")
    lines.extend(["### Generated reports", ""])
    lines.extend(f"- {item}" for item in outputs)
    lines.append("")


def render_analyze_summary(data, ctx):
    if not isinstance(data, dict) or "schema_version" not in data or "issues" not in data:
        sys.exit(2)
    issues = data.get("issues") or []
    summary = data.get("summary") or {}
    findings_count = int(summary.get("issue_count", len(issues)))
    scanned_files = int(summary.get("scanned_files", 0))
    supp_count = int((data.get("suppression") or {}).get("evidence_count", 0))
    kinds = Counter(item.get("kind") for item in issues)
    advisory_cnt, policy_cnt = kinds["advisory"], kinds["policy"]

    print(
        f"Reforge analyze summary: status={ctx['status_label']} exit_code={ctx['exit_code']} "
        f"scanned_files={scanned_files} issues={findings_count} "
        f"(advisory={advisory_cnt}, policy={policy_cnt}) suppressions={supp_count}"
    )
    log_analyze_issues(issues)

    lines = [
        "## Reforge (`analyze`)",
        "",
        f"- **Status:** `{ctx['status_label']}`",
        f"- **Exit code:** `{ctx['exit_code']}`",
        f"- **Analysis:** `{md_cell(ctx['analysis_req'])}`",
        f"- **Scanned files:** `{scanned_files}`",
        f"- **Findings (Issues):** `{findings_count}` (`{advisory_cnt}` advisory, `{policy_cnt}` policy)",
        f"- **Suppressions:** `{supp_count}` evidence item(s)",
    ]
    append_baseline_line(lines, data.get("baseline_comparison"))
    lines.append("")
    append_coverage_table(lines, data.get("coverage") or {})
    append_analyze_findings_table(lines, issues)
    append_generated_reports(lines, ctx)
    return findings_count, lines


def main():
    exit_code = int(os.environ["REFORGE_SUMMARY_EXIT_CODE"])
    advisory = os.environ["REFORGE_SUMMARY_ADVISORY"] == "true"
    ctx = {
        "json_path": os.environ["REFORGE_SUMMARY_JSON"],
        "exit_code": exit_code,
        "status_label": "PASS" if exit_code == 0 else ("FAIL (advisory)" if advisory else "FAIL"),
        "analysis_req": os.environ["REFORGE_SUMMARY_ANALYSIS"],
        "sarif_file": os.environ.get("REFORGE_SUMMARY_SARIF", ""),
        "html_file": os.environ.get("REFORGE_SUMMARY_HTML", ""),
    }

    with open(ctx["json_path"], "r", encoding="utf-8") as fh:
        data = json.load(fh)

    if os.environ["REFORGE_SUMMARY_MODE"] == "check":
        findings_count, lines = render_check_summary(data, ctx, md_cell, fmt_location)
    else:
        findings_count, lines = render_analyze_summary(data, ctx)

    with open(os.environ["REFORGE_SUMMARY_MD_OUT"], "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines))
    with open(os.environ["REFORGE_SUMMARY_META_OUT"], "w", encoding="utf-8") as fh:
        fh.write(f"{findings_count}\n")


if __name__ == "__main__":
    main()
