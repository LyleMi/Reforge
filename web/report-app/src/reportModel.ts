import { t, type Locale } from "./locale";
import type { Issue, Report, Subject } from "./reportTypes";
export type { Report } from "./reportTypes";

export {
  REPORT_SCHEMA_VERSION,
  parseEmbeddedReport,
  validateReport,
} from "./reportValidation";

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

function appendEndpointSearchParts(endpoint: unknown, parts: string[]): void {
  if (!endpoint || typeof endpoint !== "object") return;
  const record = endpoint as Record<string, unknown>;
  if (typeof record.path === "string") parts.push(record.path);
  if (typeof record.symbol === "string") parts.push(record.symbol);
  if (typeof record.line === "number" && Number.isFinite(record.line)) {
    parts.push(String(record.line));
  }
}

function appendStepSearchParts(step: unknown, parts: string[]): void {
  if (!step || typeof step !== "object") return;
  const record = step as Record<string, unknown>;
  appendEndpointSearchParts(record, parts);
  if (typeof record.operation === "string") parts.push(record.operation);
  if (typeof record.resolution === "string") parts.push(record.resolution);
}

function appendWitnessSearchParts(witness: unknown, parts: string[]): void {
  if (!witness || typeof witness !== "object") return;
  const record = witness as Record<string, unknown>;
  appendEndpointSearchParts(record.source, parts);
  appendEndpointSearchParts(record.sink, parts);
  if (typeof record.resolution === "string") {
    parts.push(record.resolution);
  }
  if (Array.isArray(record.ordered_steps)) {
    for (const step of record.ordered_steps) {
      appendStepSearchParts(step, parts);
    }
  }
}

function appendEvidenceSearchParts(evidence: Issue["evidence"][number], parts: string[]): void {
  parts.push(evidence.id, evidence.rule, evidence.message);
  for (const loc of evidence.locations ?? []) {
    parts.push(loc.path, loc.symbol ?? "", loc.line === undefined ? "" : String(loc.line));
  }
  for (const m of evidence.measurements ?? []) {
    parts.push(m.name, String(m.value), m.unit);
  }
  appendWitnessSearchParts(evidence.witness, parts);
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
    appendEvidenceSearchParts(evidence, parts);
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
