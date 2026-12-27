import React, { useEffect, useRef, useState } from "react";
import { t, translatedLabel, type Locale, type MessageKey } from "./locale";
import type { Evidence, Issue, Measurement } from "./reportTypes";

const INCLUSIVE_MINIMUM_METRICS = new Set([
  "file.clustered_function_percent",
  "file.module_function_count",
  "flow.relay_ratio_percent",
  "flow.function_hops",
  "flow.module_hops",
  "flow.sink_count",
  "flow.module_count",
  "group.size",
]);

export function measurementExceedsThreshold(item: Measurement): boolean {
  if (item.threshold === undefined || item.threshold <= 0) return false;
  return INCLUSIVE_MINIMUM_METRICS.has(item.name)
    ? item.value >= item.threshold
    : item.value > item.threshold;
}

const locationLabel = (path: string, line?: number) => (line ? `${path}:${line}` : path);

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below handles restricted file:// contexts.
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.opacity = "0";
  try {
    document.body.appendChild(textarea);
    textarea.select();
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    textarea.remove();
  }
}

function useCopyStatus() {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const triggerCopy = (key: string, text: string) => {
    void copyText(text).then(ok => {
      if (!ok) return;
      setCopiedKey(key);
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setCopiedKey(null);
      }, 1500);
    });
  };

  return { copiedKey, triggerCopy };
}

function CopyButton({
  value,
  copyKey,
  copiedKey,
  onCopy,
  locale,
}: {
  value: string;
  copyKey: string;
  copiedKey: string | null;
  onCopy: (key: string, text: string) => void;
  locale: Locale;
}) {
  const isCopied = copiedKey === copyKey;
  return (
    <button
      type="button"
      className={`copy-btn${isCopied ? " is-copied" : ""}`}
      onClick={() => onCopy(copyKey, value)}
    >
      {isCopied ? t(locale, "copied") : t(locale, "copy")}
    </button>
  );
}

function TechnicalDetails({
  locale,
  className = "technical",
  entries,
  copiedKey,
  onCopy,
}: {
  locale: Locale;
  className?: string;
  entries: ReadonlyArray<[MessageKey, string]>;
  copiedKey: string | null;
  onCopy: (key: string, text: string) => void;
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
              <CopyButton
                value={value}
                copyKey={`${key}:${value}`}
                copiedKey={copiedKey}
                onCopy={onCopy}
                locale={locale}
              />
            </dd>
          </React.Fragment>
        ))}
      </dl>
    </details>
  );
}

function MeasurementRow({ item, locale }: { item: Measurement; locale: Locale }) {
  const hasRatio = item.threshold !== undefined && item.threshold > 0;
  const fillRatio = hasRatio ? Math.min(1, Math.max(0, item.value / item.threshold!)) : 0;
  const exceeds = measurementExceedsThreshold(item);
  return (
    <>
      <dt>
        <span>{translatedLabel(locale, item.name)}</span>
        {hasRatio ? (
          <span className="measurement-track" aria-hidden="true">
            <span
              className={`measurement-fill${exceeds ? " is-over" : ""}`}
              style={{ transform: `scaleX(${fillRatio.toFixed(4)})` }}
            />
          </span>
        ) : null}
      </dt>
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
    </>
  );
}

function FlowWitnessView({ evidence, locale }: { evidence: Evidence; locale: Locale }) {
  const witness = evidence.witness;
  if (!witness?.source || !witness.sink) return null;
  const steps = Array.isArray(witness.ordered_steps) ? witness.ordered_steps : [];
  return (
    <section className="flow-witness" aria-label={t(locale, "witness")}>
      <div className="section-label">{t(locale, "witness")}</div>
      <div className="witness-endpoints">
        <span className="witness-endpoint">
          <b>{witness.source.symbol}</b>
          <small>{locationLabel(witness.source.path, witness.source.line)}</small>
        </span>
        <span aria-hidden="true">→</span>
        <span className="witness-endpoint">
          <b>{witness.sink.symbol}</b>
          <small>{locationLabel(witness.sink.path, witness.sink.line)}</small>
        </span>
      </div>
      <small>
        {witness.function_hops} {t(locale, "functionHops")} · {witness.module_hops}{" "}
        {t(locale, "moduleHops")} · {translatedLabel(locale, witness.resolution)}
      </small>
      <ol>
        {steps.map((step, index) => (
          <li key={`${step.path}-${step.symbol}-${index}`}>
            <span>{index + 1}</span>
            <div>
              <b>{step.symbol}</b>
              <small>
                {translatedLabel(locale, step.operation)} · {locationLabel(step.path, step.line)}
                {step.resolution ? ` · ${translatedLabel(locale, step.resolution)}` : ""}
              </small>
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}

function LocationsList({
  evidence,
  locale,
  copiedKey,
  onCopy,
}: {
  evidence: Evidence;
  locale: Locale;
  copiedKey: string | null;
  onCopy: (key: string, text: string) => void;
}) {
  if (!evidence.locations?.length) return null;
  return (
    <section>
      <div className="section-label">{t(locale, "locations")}</div>
      <div className="locations">
        {evidence.locations.map((item, index) => {
          const target = locationLabel(item.path, item.line);
          const key = `loc:${evidence.id}:${index}`;
          const isCopied = copiedKey === key;
          return (
            <button
              type="button"
              className={`location-chip${isCopied ? " is-copied" : ""}`}
              key={`${item.path}-${item.line ?? ""}-${item.symbol ?? ""}-${index}`}
              title={t(locale, "copy")}
              onClick={() => onCopy(key, target)}
            >
              <code>
                {target}
                {item.symbol ? <span> · {item.symbol}</span> : null}
              </code>
              <em aria-live="polite">{isCopied ? t(locale, "copied") : ""}</em>
            </button>
          );
        })}
      </div>
    </section>
  );
}

function EvidenceView({
  evidence,
  locale,
  copiedKey,
  onCopy,
  activeRuleFilter,
  onFilterRule,
}: {
  evidence: Evidence;
  locale: Locale;
  copiedKey: string | null;
  onCopy: (key: string, text: string) => void;
  activeRuleFilter?: string;
  onFilterRule?: (rule: string) => void;
}) {
  const isRuleFiltered = activeRuleFilter === evidence.rule;
  return (
    <article className="evidence" data-testid="evidence">
      <div className="evidence-heading">
        <div className="evidence-rule-bar">
          <code>{evidence.rule}</code>
          <div className="evidence-actions">
            {onFilterRule ? (
              <button
                type="button"
                className={`rule-action-btn${isRuleFiltered ? " is-active" : ""}`}
                aria-pressed={isRuleFiltered}
                onClick={() => onFilterRule(evidence.rule)}
              >
                {t(locale, "filterByRule")}
              </button>
            ) : null}
            <CopyButton
              value={evidence.rule}
              copyKey={`rule:${evidence.id}`}
              copiedKey={copiedKey}
              onCopy={onCopy}
              locale={locale}
            />
          </div>
        </div>
        <p>{evidence.message}</p>
      </div>

      <LocationsList
        evidence={evidence}
        locale={locale}
        copiedKey={copiedKey}
        onCopy={onCopy}
      />

      {evidence.measurements?.length ? (
        <section>
          <div className="section-label">{t(locale, "measurements")}</div>
          <dl className="measurements">
            {evidence.measurements.map((item, index) => (
              <MeasurementRow item={item} locale={locale} key={`${item.name}-${index}`} />
            ))}
          </dl>
        </section>
      ) : null}

      <FlowWitnessView evidence={evidence} locale={locale} />

      <TechnicalDetails
        locale={locale}
        entries={[["evidenceId", evidence.id]]}
        copiedKey={copiedKey}
        onCopy={onCopy}
      />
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
  activeRuleFilter,
  onFilterRule,
}: {
  issue: Issue;
  subjectText: string;
  maturity: string;
  baseline: string;
  locale: Locale;
  headingRef: React.RefObject<HTMLHeadingElement | null>;
  activeRuleFilter?: string;
  onFilterRule?: (rule: string) => void;
}) {
  const { copiedKey, triggerCopy } = useCopyStatus();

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
          <EvidenceView
            evidence={evidence}
            locale={locale}
            key={evidence.id}
            copiedKey={copiedKey}
            onCopy={triggerCopy}
            activeRuleFilter={activeRuleFilter}
            onFilterRule={onFilterRule}
          />
        ))}
      </div>

      <TechnicalDetails
        locale={locale}
        className="technical issue-technical"
        entries={[
          ["issueId", issue.id],
          ["fingerprint", issue.content_fingerprint],
        ]}
        copiedKey={copiedKey}
        onCopy={triggerCopy}
      />
    </article>
  );
}
