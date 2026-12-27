import React from "react";
import { t, translatedLabel, type Locale, type MessageKey } from "./locale";
import type { IssueFilters, ListedIssue } from "./reportModel";
import type { Report } from "./reportTypes";

const KIND_OPTIONS = ["policy", "advisory"] as const;
const MATURITY_OPTIONS = ["stable", "preview", "unknown"] as const;
const BASELINE_OPTIONS = ["new", "updated", "unknown", "unchanged", "absent"] as const;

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

export type IssueBrowserProps = {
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

export function IssueBrowser({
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
