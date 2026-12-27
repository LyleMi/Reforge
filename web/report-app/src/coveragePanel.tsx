import { useState, type RefObject } from "react";
import { t, translatedLabel, type Locale } from "./locale";
import type { AnalysisCoverage, CoverageLimitation, Report } from "./reportTypes";

type RuleCoverage = NonNullable<AnalysisCoverage["rules"]>[string];

function Limitations({ items, locale }: { items?: CoverageLimitation[]; locale: Locale }) {
  if (!items?.length) return null;
  return (
    <div className="limitations-list">
      <strong>{t(locale, "limitations")}</strong>
      {items.map((item, index) => (
        <p key={`${item.code}-${index}`}>
          <code>{item.code}</code> ({item.count}): {item.message}
        </p>
      ))}
    </div>
  );
}

function RuleReceipt({
  ruleName,
  rule,
  locale,
}: {
  ruleName: string;
  rule: RuleCoverage;
  locale: Locale;
}) {
  return (
    <div className="rule-receipt">
      <div className="rule-receipt-head">
        <code>{ruleName}</code>
        <span className={`status ${rule.status}`}>{translatedLabel(locale, rule.status)}</span>
      </div>
      <small>
        {translatedLabel(locale, rule.maturity)} · {translatedLabel(locale, rule.enabled_source)}
      </small>
      {rule.observations?.map((item, index) => (
        <small key={`${item.name}-${index}`}>
          {translatedLabel(locale, item.name)}: {item.count} {translatedLabel(locale, item.unit)}
        </small>
      ))}
      <Limitations items={rule.limitations} locale={locale} />
    </div>
  );
}

function LanguageCoverageList({
  languages,
  locale,
}: {
  languages: ReadonlyArray<[string, NonNullable<AnalysisCoverage["languages"]>[string]]>;
  locale: Locale;
}) {
  if (!languages.length) return null;
  return (
    <div className="coverage-group">
      <div className="section-label">{t(locale, "languagesHeading")}</div>
      {languages.map(([language, counts]) => (
        <div className="coverage-section" key={language}>
          <div className="coverage-row-head">
            <b>{translatedLabel(locale, language)}</b>
            <span className={`status ${counts.status}`}>
              {translatedLabel(locale, counts.status)}
            </span>
          </div>
          <small>
            {counts.files} {t(locale, "files")} · {counts.functions}{" "}
            {translatedLabel(locale, "functions")}
          </small>
          <Limitations items={counts.limitations} locale={locale} />
          {Object.entries(counts.capabilities ?? {}).map(([capability, receipt]) => (
            <div className="capability-row" key={capability}>
              <p>
                <code>{translatedLabel(locale, capability)}</code>:{" "}
                {translatedLabel(locale, receipt.status)}
              </p>
              <Limitations items={receipt.limitations} locale={locale} />
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

function DisabledRulesSection({
  rules,
  locale,
}: {
  rules: ReadonlyArray<[string, RuleCoverage]>;
  locale: Locale;
}) {
  const [expanded, setExpanded] = useState(false);
  if (!rules.length) return null;
  return (
    <div className="disabled-rules">
      <button
        type="button"
        className="disabled-rules-toggle"
        aria-expanded={expanded}
        onClick={() => setExpanded(current => !current)}
      >
        {t(locale, "disabledRules")} ({rules.length}) {expanded ? "▴" : "▾"}
      </button>
      {expanded ? (
        <div className="rule-receipt-list">
          {rules.map(([ruleName, rule]) => (
            <RuleReceipt key={ruleName} ruleName={ruleName} rule={rule} locale={locale} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

function AnalysisCoverageCard({
  name,
  coverage,
  locale,
}: {
  name: string;
  coverage: AnalysisCoverage;
  locale: Locale;
}) {
  const languages = Object.entries(coverage.languages ?? {});
  const allRules = Object.entries(coverage.rules ?? {});
  const activeRules = allRules.filter(([, rule]) => rule.enabled_source !== "disabled");
  const disabledRules = allRules.filter(([, rule]) => rule.enabled_source === "disabled");

  return (
    <article className="coverage">
      <div className="coverage-title">
        <h3>{translatedLabel(locale, name)}</h3>
        <span className={`status ${coverage.status}`}>{translatedLabel(locale, coverage.status)}</span>
      </div>
      <p>
        {coverage.scanned_files} {t(locale, "scannedFiles")}
      </p>

      <LanguageCoverageList languages={languages} locale={locale} />

      <Limitations items={coverage.limitations} locale={locale} />

      {activeRules.length ? (
        <div className="coverage-group">
          <div className="section-label">
            {t(locale, "rulesHeading")} ({activeRules.length})
          </div>
          <div className="rule-receipt-list">
            {activeRules.map(([ruleName, rule]) => (
              <RuleReceipt key={ruleName} ruleName={ruleName} rule={rule} locale={locale} />
            ))}
          </div>
        </div>
      ) : null}

      <DisabledRulesSection rules={disabledRules} locale={locale} />
    </article>
  );
}

export function CoverageAlert({
  report,
  analyses,
  locale,
  onInspectCoverage,
}: {
  report: Report;
  analyses: string[];
  locale: Locale;
  onInspectCoverage?: () => void;
}) {
  const unsupported = analyses.filter(
    name => report.coverage[name].status === "unsupported",
  );
  const partial = analyses.filter(
    name => !["observed", "not_applicable", "unsupported"].includes(report.coverage[name].status),
  );
  if (!unsupported.length && !partial.length) return null;

  const segments: string[] = [];
  if (unsupported.length) {
    segments.push(
      `${t(locale, "coverageUnsupported")}: ${unsupported.map(name => translatedLabel(locale, name)).join(", ")}`,
    );
  }
  if (partial.length) {
    segments.push(
      `${t(locale, "coveragePartial")}: ${partial.map(name => translatedLabel(locale, name)).join(", ")}`,
    );
  }

  return (
    <div
      className={`coverage-alert${unsupported.length ? " is-unsupported" : ""}`}
      role="status"
    >
      <span className="alert-dot" aria-hidden="true" />
      <p>{segments.join(" · ")}</p>
      {onInspectCoverage ? (
        <button type="button" className="alert-action" onClick={onInspectCoverage}>
          {t(locale, "jumpToCoverage")} →
        </button>
      ) : null}
    </div>
  );
}

export function CoveragePanel({
  report,
  analyses,
  locale,
  panelRef,
}: {
  report: Report;
  analyses: string[];
  locale: Locale;
  panelRef?: RefObject<HTMLDetailsElement | null>;
}) {
  const summaryText = analyses
    .map(name => `${translatedLabel(locale, name)}: ${translatedLabel(locale, report.coverage[name].status)}`)
    .join(" · ");

  return (
    <details
      ref={panelRef}
      className="coverage-panel"
      open={report.summary.issue_count === 0}
    >
      <summary>
        <div>
          <span className="section-label">{t(locale, "summary")}</span>
          <h2>{t(locale, "coverage")}</h2>
        </div>
        <span>{summaryText}</span>
      </summary>
      <div className="coverage-grid">
        {analyses.map(name => (
          <AnalysisCoverageCard
            key={name}
            name={name}
            coverage={report.coverage[name]}
            locale={locale}
          />
        ))}
      </div>
    </details>
  );
}
