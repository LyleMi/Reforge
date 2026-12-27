import React, { useEffect, useMemo, useRef, useState } from "react";
import { CoverageAlert, CoveragePanel } from "./coveragePanel";
import { IssueBrowser } from "./issueBrowser";
import { IssueDetail } from "./issueDetail";
import {
  initialLocale,
  persistLocale,
  replaceUrl,
  t,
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
  type Report,
} from "./reportModel";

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

export function nextSelectionState(params: {
  selectedId: string;
  visibleIds: readonly string[];
  allIssueIds: ReadonlySet<string>;
  filtersActive: boolean;
}): { activeId: string; nextSelectedId: string; hashToSync: string | null } {
  const { selectedId, visibleIds, allIssueIds, filtersActive } = params;
  if (visibleIds.length === 0) {
    if (allIssueIds.size === 0) {
      return { activeId: "", nextSelectedId: "", hashToSync: "" };
    }
    return { activeId: "", nextSelectedId: selectedId, hashToSync: null };
  }
  if (selectedId && visibleIds.includes(selectedId)) {
    return { activeId: selectedId, nextSelectedId: selectedId, hashToSync: selectedId };
  }
  if (filtersActive && selectedId && allIssueIds.has(selectedId)) {
    return { activeId: visibleIds[0], nextSelectedId: selectedId, hashToSync: null };
  }
  return { activeId: visibleIds[0], nextSelectedId: visibleIds[0], hashToSync: visibleIds[0] };
}

function useIssueSelection(
  issues: ListedIssue[],
  allIssueIds: ReadonlySet<string>,
  filtersActive: boolean,
) {
  const [selectedId, setSelectedId] = useState(readHashIssue);
  const detailHeading = useRef<HTMLHeadingElement>(null);
  const focusFrame = useRef<number | null>(null);
  const visibleIds = useMemo(() => issues.map(item => item.issue.id), [issues]);
  const state = useMemo(
    () => nextSelectionState({ selectedId, visibleIds, allIssueIds, filtersActive }),
    [selectedId, visibleIds, allIssueIds, filtersActive],
  );
  const selected = issues.find(item => item.issue.id === state.activeId);

  useEffect(() => {
    if (state.nextSelectedId !== selectedId) setSelectedId(state.nextSelectedId);
    if (state.hashToSync !== null) syncIssueHash(state.hashToSync);
  }, [state.nextSelectedId, state.hashToSync, selectedId]);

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
    syncIssueHash(id);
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

function IssueDetailPane({
  selected,
  locale,
  detailHeading,
  activeRuleFilter,
  onFilterRule,
}: {
  selected?: ListedIssue;
  locale: Locale;
  detailHeading: React.RefObject<HTMLHeadingElement | null>;
  activeRuleFilter: string;
  onFilterRule: (rule: string) => void;
}) {
  return (
    <section className="detail-pane">
      {selected ? (
        <IssueDetail
          issue={selected.issue}
          subjectText={selected.subjectText}
          maturity={selected.maturity}
          baseline={selected.baseline}
          locale={locale}
          headingRef={detailHeading}
          activeRuleFilter={activeRuleFilter}
          onFilterRule={onFilterRule}
        />
      ) : (
        <div className="empty-detail">
          <p>{t(locale, "selectIssue")}</p>
        </div>
      )}
    </section>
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
  const allIssueIds = useMemo(
    () => new Set(report.issues.map(issue => issue.id)),
    [report.issues],
  );
  const filtersActive = Object.values(filters).some(Boolean);
  const issues = useMemo(
    () => filterAndSortIssues(indexedIssues, filters, locale),
    [indexedIssues, filters, locale],
  );
  const { selected, detailHeading, choose, navigateList } = useIssueSelection(
    issues,
    allIssueIds,
    filtersActive,
  );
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
        <IssueDetailPane
          selected={selected}
          locale={locale}
          detailHeading={detailHeading}
          activeRuleFilter={filters.query}
          onFilterRule={filterByRule}
        />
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
