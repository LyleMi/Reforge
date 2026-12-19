import { t, translatedLabel, type Locale } from "./locale";
import type { AnalysisCoverage, CoverageLimitation, Report } from "./reportTypes";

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

function AnalysisCoverageCard({
  name,
  coverage,
  locale,
}: {
  name: string;
  coverage: AnalysisCoverage;
  locale: Locale;
}) {
  return (
    <article className="coverage">
      <div className="coverage-title">
        <h3>{translatedLabel(locale, name)}</h3>
        <span className={`status ${coverage.status}`}>{translatedLabel(locale, coverage.status)}</span>
      </div>
      <p>
        {coverage.scanned_files} {t(locale, "scannedFiles")}
      </p>

      {Object.entries(coverage.languages ?? {}).map(([language, counts]) => (
        <div className="coverage-section" key={language}>
          <b>{translatedLabel(locale, language)}</b>
          <small>
            {translatedLabel(locale, counts.status)} · {counts.files} {t(locale, "files")} ·{" "}
            {counts.functions} {translatedLabel(locale, "functions")}
          </small>
          <Limitations items={counts.limitations} locale={locale} />
          {Object.entries(counts.capabilities ?? {}).map(([capability, receipt]) => (
            <div key={capability}>
              <p>
                <code>{translatedLabel(locale, capability)}</code>:{" "}
                {translatedLabel(locale, receipt.status)}
              </p>
              <Limitations items={receipt.limitations} locale={locale} />
            </div>
          ))}
        </div>
      ))}

      <Limitations items={coverage.limitations} locale={locale} />

      {Object.entries(coverage.rules ?? {}).map(([ruleName, rule]) => (
        <div className="coverage-section" key={ruleName}>
          <code>{ruleName}</code>
          <small>
            {translatedLabel(locale, rule.maturity)} · {translatedLabel(locale, rule.enabled_source)}{" "}
            · {translatedLabel(locale, rule.status)}
          </small>
          {rule.observations?.map((item, index) => (
            <small key={`${item.name}-${index}`}>
              {translatedLabel(locale, item.name)}: {item.count} {translatedLabel(locale, item.unit)}
            </small>
          ))}
          <Limitations items={rule.limitations} locale={locale} />
        </div>
      ))}
    </article>
  );
}

export function CoverageAlert({
  report,
  analyses,
  locale,
}: {
  report: Report;
  analyses: string[];
  locale: Locale;
}) {
  const partial = analyses.filter(
    name => !["observed", "not_applicable"].includes(report.coverage[name].status),
  );
  if (!partial.length) return null;
  return (
    <div className="coverage-alert" role="status">
      <span aria-hidden="true" />
      {t(locale, "coveragePartial")}: {partial.map(name => translatedLabel(locale, name)).join(", ")}
    </div>
  );
}

export function CoveragePanel({
  report,
  analyses,
  locale,
}: {
  report: Report;
  analyses: string[];
  locale: Locale;
}) {
  const summaryText = analyses
    .map(name => `${translatedLabel(locale, name)}: ${translatedLabel(locale, report.coverage[name].status)}`)
    .join(" · ");

  return (
    <details className="coverage-panel" open={report.summary.issue_count === 0}>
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
