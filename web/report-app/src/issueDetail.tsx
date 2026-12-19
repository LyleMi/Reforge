import React from "react";
import { t, translatedLabel, type Locale, type MessageKey } from "./locale";
import type { Evidence, Issue } from "./reportTypes";

const locationLabel = (path: string, line?: number) => (line ? `${path}:${line}` : path);

function TechnicalDetails({
  locale,
  className = "technical",
  entries,
}: {
  locale: Locale;
  className?: string;
  entries: ReadonlyArray<[MessageKey, string]>;
}) {
  return (
    <details className={className}>
      <summary>{t(locale, "technical")}</summary>
      <dl>
        {entries.map(([key, value]) => (
          <React.Fragment key={key}>
            <dt>{t(locale, key)}</dt>
            <dd>
              <code>{value}</code>
            </dd>
          </React.Fragment>
        ))}
      </dl>
    </details>
  );
}

function FlowWitnessView({ evidence, locale }: { evidence: Evidence; locale: Locale }) {
  const witness = evidence.witness;
  if (!witness) return null;
  return (
    <section className="flow-witness" aria-label={t(locale, "witness")}>
      <div className="section-label">{t(locale, "witness")}</div>
      <b>
        {witness.source.symbol} <span aria-hidden="true">→</span> {witness.sink.symbol}
      </b>
      <small>
        {witness.function_hops} {t(locale, "functionHops")} · {witness.module_hops}{" "}
        {t(locale, "moduleHops")} · {translatedLabel(locale, witness.resolution)}
      </small>
      <ol>
        {witness.ordered_steps.map((step, index) => (
          <li key={`${step.path}-${step.symbol}-${index}`}>
            <span>{index + 1}</span>
            <div>
              <b>{step.symbol}</b>
              <small>
                {translatedLabel(locale, step.operation)} · {locationLabel(step.path, step.line)}
              </small>
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}

function EvidenceView({ evidence, locale }: { evidence: Evidence; locale: Locale }) {
  return (
    <article className="evidence" data-testid="evidence">
      <div className="evidence-heading">
        <code>{evidence.rule}</code>
        <p>{evidence.message}</p>
      </div>

      {evidence.locations?.length ? (
        <section>
          <div className="section-label">{t(locale, "locations")}</div>
          <div className="locations">
            {evidence.locations.map((item, index) => (
              <code key={`${item.path}-${item.line ?? ""}-${item.symbol ?? ""}-${index}`}>
                {locationLabel(item.path, item.line)}
                {item.symbol ? <span> · {item.symbol}</span> : null}
              </code>
            ))}
          </div>
        </section>
      ) : null}

      {evidence.measurements?.length ? (
        <section>
          <div className="section-label">{t(locale, "measurements")}</div>
          <dl className="measurements">
            {evidence.measurements.map((item, index) => (
              <React.Fragment key={`${item.name}-${index}`}>
                <dt>{translatedLabel(locale, item.name)}</dt>
                <dd>
                  <strong>{item.value}</strong> {translatedLabel(locale, item.unit)}
                  {item.threshold === undefined ? (
                    ""
                  ) : (
                    <small>
                      {t(locale, "threshold")}: {item.threshold}
                    </small>
                  )}
                </dd>
              </React.Fragment>
            ))}
          </dl>
        </section>
      ) : null}

      <FlowWitnessView evidence={evidence} locale={locale} />

      <TechnicalDetails locale={locale} entries={[["evidenceId", evidence.id]]} />
    </article>
  );
}

export function IssueDetail({
  issue,
  subjectText,
  maturity,
  baseline,
  locale,
  headingRef,
}: {
  issue: Issue;
  subjectText: string;
  maturity: string;
  baseline: string;
  locale: Locale;
  headingRef: React.RefObject<HTMLHeadingElement | null>;
}) {
  return (
    <article className="issue-detail issue" aria-labelledby="issue-detail-title">
      <div className="detail-kicker">
        <span className={`kind-mark ${issue.kind}`}>{translatedLabel(locale, issue.kind)}</span>
        {baseline ? (
          <span className={`baseline-mark ${baseline}`}>{translatedLabel(locale, baseline)}</span>
        ) : (
          <span className="baseline-mark muted">{t(locale, "baselineUnavailable")}</span>
        )}
        <span className="maturity">{translatedLabel(locale, maturity)}</span>
      </div>

      <p className="family">
        {issue.analysis} / {issue.family}
      </p>
      <h2 id="issue-detail-title" tabIndex={-1} ref={headingRef}>
        {issue.title}
      </h2>

      <div className="detail-intro">
        <section>
          <div className="section-label">{t(locale, "guidance")}</div>
          <p>{issue.guidance}</p>
        </section>
        <section>
          <div className="section-label">{t(locale, "subject")}</div>
          <p className="subject">{subjectText}</p>
        </section>
      </div>

      <div className="evidence-stack">
        {issue.evidence.map(evidence => (
          <EvidenceView evidence={evidence} locale={locale} key={evidence.id} />
        ))}
      </div>

      <TechnicalDetails
        locale={locale}
        className="technical issue-technical"
        entries={[
          ["issueId", issue.id],
          ["fingerprint", issue.content_fingerprint],
        ]}
      />
    </article>
  );
}
