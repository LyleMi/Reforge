import { t, type Locale } from "./locale";
import type { Issue, Report, Subject } from "./reportTypes";

export const REPORT_SCHEMA_VERSION = 27;

export type IssueFilters = {
  query: string;
  analysis: string;
  kind: string;
  maturity: string;
  baseline: string;
};

export const EMPTY_FILTERS: IssueFilters = {
  query: "",
  analysis: "",
  kind: "",
  maturity: "",
  baseline: "",
};

export type IndexedIssue = {
  issue: Issue;
  maturity: string;
  baseline: string;
  searchText: string;
};

export type ListedIssue = IndexedIssue & {
  subjectText: string;
};

const BASELINE_RANK: Record<string, number> = {
  new: 0,
  updated: 1,
  unknown: 2,
  unchanged: 3,
  absent: 4,
  "": 5,
};
const FALLBACK_BASELINE_RANK = 5;

export function validateReport(value: unknown): Report {
  if (!value || typeof value !== "object") {
    throw new Error("Report data must be a JSON object.");
  }
  const report = value as Partial<Report> & Record<string, unknown>;
  validateEnvelope(report);
  validateRemovedFields(report);
  validateIssues(report as Report);
  return report as Report;
}

function hasValidCounts(report: Partial<Report>): boolean {
  const { summary, suppression } = report;
  return Boolean(
    summary
    && typeof summary.issue_count === "number"
    && typeof summary.evidence_count === "number"
    && typeof summary.scanned_files === "number"
    && suppression
    && typeof suppression.evidence_count === "number",
  );
}

function validateEnvelope(report: Partial<Report> & Record<string, unknown>): void {
  if (report.schema_version !== REPORT_SCHEMA_VERSION) {
    throw new Error(
      `Unsupported Reforge report schema ${String(report.schema_version ?? "missing")}; this report app requires schema 27.`,
    );
  }
  if (
    !report.producer?.name
    || !report.target?.workspace_identity
    || report.provenance?.identity_scheme !== "reforge-identity-v7"
    || !report.provenance.scope_digest
    || !hasValidCounts(report)
    || !Array.isArray(report.issues)
    || !report.coverage
    || Array.isArray(report.coverage)
  ) {
    throw new Error("The schema 27 report envelope is incomplete.");
  }
}

function validateRemovedFields(report: Record<string, unknown>): void {
  for (const removed of ["profile", "extensions", "findings"]) {
    if (removed in report) {
      throw new Error(`Schema 27 reports must not contain ${removed}.`);
    }
  }
}

function validateIssues(report: Report): void {
  for (const issue of report.issues) {
    if (!issue.analysis || !(issue.analysis in report.coverage)) {
      throw new Error(`Issue ${issue.id} names an analysis absent from coverage.`);
    }
    if (!Array.isArray(issue.evidence)) {
      throw new Error(`Issue ${issue.id} must include an evidence list.`);
    }
    for (const evidence of issue.evidence) {
      for (const measurement of evidence.measurements ?? []) {
        const invalidValue =
          typeof measurement.value !== "number" || !Number.isFinite(measurement.value);
        const invalidThreshold =
          measurement.threshold !== undefined
          && (typeof measurement.threshold !== "number"
            || !Number.isFinite(measurement.threshold));
        if (invalidValue || invalidThreshold) {
          throw new Error("Schema 27 measurements must use JSON numbers.");
        }
      }
    }
  }
}

export function parseEmbeddedReport(): { report?: Report; error?: string } {
  const node = document.getElementById("reforge-report-data");
  if (!node?.textContent?.trim()) return { error: "Missing JSON report data." };
  try {
    return { report: validateReport(JSON.parse(node.textContent)) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : "Invalid report JSON." };
  }
}

export function subjectLabel(subject: Subject, locale: Locale = "en"): string {
  if (subject.kind === "repository") return t(locale, "repositorySubject");
  if (subject.kind === "symbol") {
    const symbol = subject.entity.symbol ?? subject.entity.key;
    return locale === "zh-CN"
      ? `${subject.entity.path} 中的 ${symbol}`
      : `${symbol} in ${subject.entity.path}`;
  }
  if (subject.kind === "group") {
    return locale === "zh-CN"
      ? `${subject.members.length} 个相关项`
      : `${subject.members.length} related items`;
  }
  return subject.entity.path;
}

function issueMaturity(report: Report, issue: Issue): string {
  const rules = report.coverage[issue.analysis]?.rules;
  return (
    (rules && issue.evidence.map(evidence => rules[evidence.rule]?.maturity).find(Boolean))
    || "unknown"
  );
}

function issueBaseline(report: Report, issue: Issue): string {
  return report.baseline_comparison?.issues[issue.id]?.state ?? "";
}

function appendSubjectSearchParts(subject: Subject, parts: string[]): void {
  const entities =
    "members" in subject ? subject.members : "entity" in subject ? [subject.entity] : [];
  for (const entity of entities) {
    parts.push(entity.path, entity.symbol ?? "", entity.key);
  }
}

function buildIssueSearchText(issue: Issue): string {
  const parts: string[] = [
    issue.id,
    issue.kind,
    issue.analysis,
    issue.family,
    issue.title,
    issue.guidance,
    issue.content_fingerprint,
  ];
  appendSubjectSearchParts(issue.subject, parts);
  for (const evidence of issue.evidence) {
    parts.push(evidence.id, evidence.rule, evidence.message);
    for (const loc of evidence.locations ?? []) {
      parts.push(loc.path, loc.symbol ?? "", loc.line === undefined ? "" : String(loc.line));
    }
    for (const m of evidence.measurements ?? []) {
      parts.push(m.name, String(m.value), m.unit);
    }
    if (evidence.witness) {
      const { source, sink, resolution, ordered_steps } = evidence.witness;
      parts.push(source.path, source.symbol, sink.path, sink.symbol, resolution);
      for (const step of ordered_steps) {
        parts.push(step.path, step.symbol, step.operation, step.resolution);
      }
    }
  }
  return parts.filter(Boolean).join("\n").toLowerCase();
}

export function indexIssues(report: Report): IndexedIssue[] {
  return report.issues.map(issue => ({
    issue,
    maturity: issueMaturity(report, issue),
    baseline: issueBaseline(report, issue),
    searchText: buildIssueSearchText(issue),
  }));
}

function matchesIndexedIssue(
  entry: IndexedIssue,
  filters: IssueFilters,
  query: string,
  subjectText: string,
): boolean {
  const exactChecks: ReadonlyArray<[string, string]> = [
    [filters.analysis, entry.issue.analysis],
    [filters.kind, entry.issue.kind],
    [filters.maturity, entry.maturity],
    [filters.baseline, entry.baseline],
  ];
  if (exactChecks.some(([expected, actual]) => expected && actual !== expected)) {
    return false;
  }
  return !query || entry.searchText.includes(query) || subjectText.toLowerCase().includes(query);
}

function compareListedIssues(left: ListedIssue, right: ListedIssue): number {
  return (
    Number(left.issue.kind !== "policy") - Number(right.issue.kind !== "policy")
    || (BASELINE_RANK[left.baseline] ?? FALLBACK_BASELINE_RANK)
      - (BASELINE_RANK[right.baseline] ?? FALLBACK_BASELINE_RANK)
    || left.issue.analysis.localeCompare(right.issue.analysis)
    || left.issue.family.localeCompare(right.issue.family)
    || left.subjectText.localeCompare(right.subjectText)
    || left.issue.id.localeCompare(right.issue.id)
  );
}

export function filterAndSortIssues(
  indexed: readonly IndexedIssue[],
  filters: IssueFilters,
  locale: Locale,
): ListedIssue[] {
  const query = filters.query.trim().toLowerCase();
  const matched: ListedIssue[] = [];
  for (const entry of indexed) {
    const subjectText = subjectLabel(entry.issue.subject, locale);
    if (matchesIndexedIssue(entry, filters, query, subjectText)) {
      matched.push({ ...entry, subjectText });
    }
  }
  return matched.sort(compareListedIssues);
}
