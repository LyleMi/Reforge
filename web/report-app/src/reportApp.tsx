import React, { useEffect, useMemo, useRef, useState } from "react";
import { CoverageAlert, CoveragePanel } from "./coveragePanel";
import { IssueDetail } from "./issueDetail";
import {
  initialLocale,
  persistLocale,
  replaceUrl,
  t,
  translatedLabel,
  type Locale,
  type MessageKey,
} from "./locale";
import {
  EMPTY_FILTERS,
  filterAndSortIssues,
  indexIssues,
  parseEmbeddedReport,
  type IssueFilters,
  type ListedIssue,
} from "./reportModel";
import type { Report } from "./reportTypes";

const KIND_OPTIONS = ["policy", "advisory"] as const;
const MATURITY_OPTIONS = ["stable", "preview", "experimental", "unknown"] as const;
const BASELINE_OPTIONS = ["new", "updated", "unknown", "unchanged", "absent"] as const;

function readHashIssue(): string {
  const match = window.location.hash.match(/^#issue=(.*)$/);
  if (!match) return "";
  try {
    return decodeURIComponent(match[1]);
  } catch {
    // Malformed URI escapes in the URL hash fall back to the default selection.
    return "";
  }
}

function syncIssueHash(issueId: string): void {
  const targetHash = issueId ? `#issue=${encodeURIComponent(issueId)}` : "";
  if (window.location.hash === targetHash) return;
  replaceUrl(url => {
    url.hash = targetHash;
  });
}

function nextIssueIndex(key: string, current: number, total: number): number | null {
  if (total === 0) return null;
  if (key === "Home") return 0;
  if (key === "End") return total - 1;
  if (key === "ArrowDown") return Math.min(total - 1, current + 1);
  if (key === "ArrowUp") return Math.max(0, current - 1);
  return null;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return (
    target.isContentEditable
    || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)
  );
}

function Brand({ subtitle }: { subtitle?: string }) {
  return (
    <div className="brand">
      <span className="brand-mark" aria-hidden="true" />
      {subtitle ? (
        <div>
          <b>REFORGE</b>
          <span>{subtitle}</span>
        </div>
      ) : (
        <b>REFORGE</b>
      )}
    </div>
  );
}

function LanguagePicker({
  locale,
  onChange,
}: {
  locale: Locale;
  onChange: (locale: Locale) => void;
}) {
  return (
    <label className="language-picker">
      <span>{t(locale, "language")}</span>
      <select
        aria-label={t(locale, "language")}
        value={locale}
        onChange={event => onChange(event.target.value as Locale)}
      >
        <option value="en">EN</option>
        <option value="zh-CN">中文</option>
      </select>
    </label>
  );
}

function useIssueSelection(issues: ListedIssue[]) {
  const [selectedId, setSelectedId] = useState(readHashIssue);
  const detailHeading = useRef<HTMLHeadingElement>(null);
  const focusFrame = useRef<number | null>(null);
  const selected = issues.find(item => item.issue.id === selectedId) ?? issues[0];

  useEffect(() => {
    const next = selected?.issue.id ?? "";
    if (next !== selectedId) setSelectedId(next);
    syncIssueHash(next);
  }, [selected?.issue.id, selectedId]);

  useEffect(() => {
    const syncHash = () => setSelectedId(readHashIssue());
    window.addEventListener("hashchange", syncHash);
    return () => {
      window.removeEventListener("hashchange", syncHash);
      if (focusFrame.current !== null) cancelAnimationFrame(focusFrame.current);
    };
  }, []);

  const choose = (id: string, moveToDetail = false) => {
    setSelectedId(id);
    if (!moveToDetail || !window.matchMedia("(max-width: 760px)").matches) return;
    if (focusFrame.current !== null) cancelAnimationFrame(focusFrame.current);
    focusFrame.current = requestAnimationFrame(() => {
      focusFrame.current = null;
      detailHeading.current?.focus();
      detailHeading.current?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  };

  const navigateList = (event: React.KeyboardEvent, index: number) => {
    const nextIndex = nextIssueIndex(event.key, index, issues.length);
    if (nextIndex === null) return;
    event.preventDefault();
    choose(issues[nextIndex].issue.id);
    document.getElementById(`issue-option-${nextIndex}`)?.focus();
  };

  return { selected, detailHeading, choose, navigateList };
}

function ReportSummary({ report, locale }: { report: Report; locale: Locale }) {
  const metrics: ReadonlyArray<[MessageKey, number]> = [
    ["issuesCard", report.summary.issue_count],
    ["evidenceCard", report.summary.evidence_count],
    ["files", report.summary.scanned_files],
    ["suppressed", report.suppression.evidence_count],
  ];
  return (
    <section className="report-summary">
      <div>
        <p>
          {report.producer.name} {report.producer.version}
        </p>
        <h1>{t(locale, "title")}</h1>
      </div>
      <dl>
        {metrics.map(([labelKey, count]) => (
          <div key={labelKey}>
            <dt>{t(locale, labelKey)}</dt>
            <dd>{count}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

type IssueFilterBarProps = {
  resultCount: number;
  totalCount: number;
  hasBaseline: boolean;
  filtersActive: boolean;
  analyses: string[];
  filters: IssueFilters;
  locale: Locale;
  searchRef: React.RefObject<HTMLInputElement | null>;
  onFilterChange: (name: keyof IssueFilters, value: string) => void;
  onResetFilters: () => void;
};

function useSearchShortcut(searchRef: React.RefObject<HTMLInputElement | null>) {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "/" || event.metaKey || event.ctrlKey || event.altKey) return;
      if (isEditableElement(event.target)) return;
      event.preventDefault();
      searchRef.current?.focus();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [searchRef]);
}

function SearchBox({
  query,
  locale,
  searchRef,
  onChange,
}: {
  query: string;
  locale: Locale;
  searchRef: React.RefObject<HTMLInputElement | null>;
  onChange: (value: string) => void;
}) {
  return (
    <div className="search-wrap">
      <input
        ref={searchRef}
        aria-label={t(locale, "filter")}
        placeholder={t(locale, "search")}
        type="search"
        value={query}
        onChange={event => onChange(event.target.value)}
        onKeyDown={event => {
          if (event.key !== "Escape") return;
          if (query) onChange("");
          else event.currentTarget.blur();
        }}
      />
      {!query ? (
        <kbd className="search-kbd" aria-hidden="true">
          /
        </kbd>
      ) : null}
    </div>
  );
}

function buildFilterSelects(analyses: string[], hasBaseline: boolean): ReadonlyArray<{
  name: keyof IssueFilters;
  label: MessageKey;
  emptyLabel: MessageKey;
  options: readonly string[];
  disabled?: boolean;
}> {
  return [
    { name: "analysis", label: "analysis", emptyLabel: "allAnalyses", options: analyses },
    { name: "kind", label: "kind", emptyLabel: "allKinds", options: KIND_OPTIONS },
    { name: "maturity", label: "maturity", emptyLabel: "allMaturities", options: MATURITY_OPTIONS },
    {
      name: "baseline",
      label: "baselineState",
      emptyLabel: hasBaseline ? "allBaseline" : "baselineUnavailable",
      options: BASELINE_OPTIONS,
      disabled: !hasBaseline,
    },
  ];
}

function IssueFilterBar({
  resultCount,
  totalCount,
  hasBaseline,
  filtersActive,
  analyses,
  filters,
  locale,
  searchRef,
  onFilterChange,
  onResetFilters,
}: IssueFilterBarProps) {
  const selects = buildFilterSelects(analyses, hasBaseline);
  const countText =
    filtersActive && totalCount !== resultCount
      ? `${resultCount} / ${totalCount} ${t(locale, "results")}`
      : `${resultCount} ${t(locale, "results")}`;

  return (
    <div className="browser-heading">
      <div className="browser-title-row">
        <h2>{t(locale, "list")}</h2>
        <div className="browser-status">
          <span aria-live="polite">{countText}</span>
          {filtersActive && resultCount > 0 ? (
            <button type="button" className="reset-inline" onClick={onResetFilters}>
              {t(locale, "clearFilters")}
            </button>
          ) : null}
        </div>
      </div>
      <SearchBox
        query={filters.query}
        locale={locale}
        searchRef={searchRef}
        onChange={value => onFilterChange("query", value)}
      />
      <div className="filters">
        {selects.map(({ name, label, emptyLabel, options, disabled }) => (
          <select
            key={name}
            aria-label={t(locale, label)}
            value={filters[name]}
            onChange={event => onFilterChange(name, event.target.value)}
            disabled={disabled}
          >
            <option value="">{t(locale, emptyLabel)}</option>
            {options.map(value => (
              <option value={value} key={value}>
                {translatedLabel(locale, value)}
              </option>
            ))}
          </select>
        ))}
      </div>
    </div>
  );
}

type IssueBrowserProps = {
  report: Report;
  issues: ListedIssue[];
  selectedId?: string;
  locale: Locale;
  analyses: string[];
  filters: IssueFilters;
  searchRef: React.RefObject<HTMLInputElement | null>;
  onFilterChange: (name: keyof IssueFilters, value: string) => void;
  onResetFilters: () => void;
  choose: (id: string, moveToDetail?: boolean) => void;
  navigateList: (event: React.KeyboardEvent, index: number) => void;
};

function IssueBrowser({
  report,
  issues,
  selectedId,
  locale,
  analyses,
  filters,
  searchRef,
  onFilterChange,
  onResetFilters,
  choose,
  navigateList,
}: IssueBrowserProps) {
  const filtersActive = Object.values(filters).some(Boolean);

  return (
    <aside className="issue-browser" aria-label={t(locale, "issueList")}>
      <IssueFilterBar
        resultCount={issues.length}
        totalCount={report.issues.length}
        hasBaseline={Boolean(report.baseline_comparison)}
        filtersActive={filtersActive}
        analyses={analyses}
        filters={filters}
        locale={locale}
        searchRef={searchRef}
        onFilterChange={onFilterChange}
        onResetFilters={onResetFilters}
      />

      <div className="issue-list" role="listbox" aria-label={t(locale, "issueList")}>
        {issues.map(({ issue, baseline, subjectText }, index) => {
          const isSelected = issue.id === selectedId;
          return (
            <button
              id={`issue-option-${index}`}
              type="button"
              role="option"
              aria-selected={isSelected}
              tabIndex={isSelected || (!selectedId && index === 0) ? 0 : -1}
              className="issue-option"
              key={issue.id}
              onClick={() => choose(issue.id, true)}
              onKeyDown={event => navigateList(event, index)}
            >
              <span className="option-meta">
                <b className={`kind-mark ${issue.kind}`}>{translatedLabel(locale, issue.kind)}</b>
                {baseline ? <i>{translatedLabel(locale, baseline)}</i> : null}
                <small>{translatedLabel(locale, issue.analysis)}</small>
              </span>
              <strong>{issue.title}</strong>
              <span>{subjectText}</span>
              <span className="option-foot">
                <code>{issue.evidence[0]?.rule ?? issue.family}</code>
                {issue.evidence.length > 1 ? (
                  <em>
                    {issue.evidence.length} {t(locale, "evidenceItems")}
                  </em>
                ) : null}
              </span>
            </button>
          );
        })}
      </div>

      {!issues.length ? (
        <div className="empty">
          <strong>
            {report.issues.length ? t(locale, "noMatchingIssues") : t(locale, "noReportedIssues")}
          </strong>
          {filtersActive ? (
            <button type="button" onClick={onResetFilters}>
              {t(locale, "clearFilters")}
            </button>
          ) : null}
        </div>
      ) : null}
    </aside>
  );
}

function ReportTopbar({
  workspaceId,
  locale,
  onLocaleChange,
}: {
  workspaceId: string;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
}) {
  return (
    <header className="topbar">
      <Brand subtitle={t(locale, "reportEyebrow")} />
      <div className="workspace">
        <span>{t(locale, "workspace")}</span>
        <strong>{workspaceId}</strong>
      </div>
      <LanguagePicker locale={locale} onChange={onLocaleChange} />
    </header>
  );
}

function ReportView({
  report,
  locale,
  onLocaleChange,
}: {
  report: Report;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
}) {
  const [filters, setFilters] = useState<IssueFilters>(EMPTY_FILTERS);
  const searchRef = useRef<HTMLInputElement>(null);
  const coverageRef = useRef<HTMLDetailsElement>(null);
  const analyses = useMemo(() => Object.keys(report.coverage).sort(), [report]);
  const indexedIssues = useMemo(() => indexIssues(report), [report]);
  const issues = useMemo(
    () => filterAndSortIssues(indexedIssues, filters, locale),
    [indexedIssues, filters, locale],
  );
  const { selected, detailHeading, choose, navigateList } = useIssueSelection(issues);
  useSearchShortcut(searchRef);

  const inspectCoverage = () => {
    const panel = coverageRef.current;
    if (!panel) return;
    panel.open = true;
    panel.scrollIntoView({ behavior: "smooth", block: "start" });
  };
  const filterByRule = (rule: string) =>
    setFilters(current => ({ ...current, query: current.query === rule ? "" : rule }));

  return (
    <main className="report-shell">
      <ReportTopbar
        workspaceId={report.target.workspace_identity}
        locale={locale}
        onLocaleChange={onLocaleChange}
      />
      <ReportSummary report={report} locale={locale} />
      <CoverageAlert report={report} analyses={analyses} locale={locale} onInspectCoverage={inspectCoverage} />
      <section className="workbench">
        <IssueBrowser
          report={report}
          issues={issues}
          selectedId={selected?.issue.id}
          locale={locale}
          analyses={analyses}
          filters={filters}
          searchRef={searchRef}
          onFilterChange={(name, value) => setFilters(current => ({ ...current, [name]: value }))}
          onResetFilters={() => setFilters(EMPTY_FILTERS)}
          choose={choose}
          navigateList={navigateList}
        />
        <section className="detail-pane">
          {selected ? (
            <IssueDetail
              issue={selected.issue}
              subjectText={selected.subjectText}
              maturity={selected.maturity}
              baseline={selected.baseline}
              locale={locale}
              headingRef={detailHeading}
              activeRuleFilter={filters.query}
              onFilterRule={filterByRule}
            />
          ) : (
            <div className="empty-detail">
              <p>{t(locale, "selectIssue")}</p>
            </div>
          )}
        </section>
      </section>
      <CoveragePanel report={report} analyses={analyses} locale={locale} panelRef={coverageRef} />
      <footer>
        {report.target.workspace_identity} · {t(locale, "absence")}
      </footer>
    </main>
  );
}

type ReportErrorBoundaryProps = {
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
  children: React.ReactNode;
};

type ReportErrorBoundaryState = {
  error: Error | null;
};

export class ReportErrorBoundary extends React.Component<
  ReportErrorBoundaryProps,
  ReportErrorBoundaryState
> {
  state: ReportErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ReportErrorBoundaryState {
    return { error };
  }

  render() {
    const { error } = this.state;
    const { locale, onLocaleChange, children } = this.props;
    if (!error) return children;
    return (
      <main className="error" role="alert">
        <div className="error-header">
          <Brand />
          <LanguagePicker locale={locale} onChange={onLocaleChange} />
        </div>
        <h1>{t(locale, "reportUnavailable")}</h1>
        <p>{t(locale, "renderErrorLead")}</p>
        <details>
          <summary>{t(locale, "technical")}</summary>
          <p>{error.message || String(error)}</p>
        </details>
      </main>
    );
  }
}

export function App() {
  const parsed = useMemo(parseEmbeddedReport, []);
  const [locale, setLocale] = useState<Locale>(initialLocale);

  useEffect(() => {
    document.documentElement.lang = locale;
    document.title = t(locale, "documentTitle");
  }, [locale]);

  const changeLocale = (next: Locale) => {
    persistLocale(next);
    setLocale(next);
  };

  if (parsed.error) {
    return (
      <main className="error">
        <div className="error-header">
          <Brand />
          <LanguagePicker locale={locale} onChange={changeLocale} />
        </div>
        <h1>{t(locale, "reportUnavailable")}</h1>
        <p>{t(locale, "errorLead")}</p>
        <details>
          <summary>{t(locale, "technical")}</summary>
          <p>{parsed.error}</p>
        </details>
      </main>
    );
  }
  return (
    <ReportErrorBoundary locale={locale} onLocaleChange={changeLocale}>
      <ReportView report={parsed.report!} locale={locale} onLocaleChange={changeLocale} />
    </ReportErrorBoundary>
  );
}
