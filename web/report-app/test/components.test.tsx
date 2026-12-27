import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { CoverageAlert, CoveragePanel } from "../src/coveragePanel";
import { IssueDetail, measurementExceedsThreshold } from "../src/issueDetail";
import { ReportErrorBoundary, nextSelectionState } from "../src/reportApp";
import type { Issue, Report } from "../src/reportTypes";

const baseReport = (
  coverage: Report["coverage"],
  suppression: Report["suppression"] = { evidence_count: 0, by_rule: {} },
): Report => ({
  schema_version: 28,
  producer: { name: "reforge.analyze", version: "0.5.0" },
  target: { root: "/work", workspace_identity: "rw5-test" },
  provenance: { identity_scheme: "reforge-identity-v7", scope_digest: "scope", analyses: {}, rules: {} },
  summary: { issue_count: 1, evidence_count: 1, scanned_files: 2 },
  suppression,
  coverage,
  issues: [],
});

const flowIssue: Issue = {
  id: "ri7-flow",
  kind: "policy",
  content_fingerprint: "rc7-flow",
  analysis: "dataflow",
  family: "reforge.dataflow.boundary_violation",
  subject: { kind: "file", entity: { key: "file:src/route.ts", path: "src/route.ts" } },
  title: "Bypasses adapter",
  guidance: "Route calls through the service adapter.",
  evidence: [{
    id: "re7-flow",
    rule: "reforge.dataflow.adapter_flow_bypass",
    message: "Direct call reaches database sink",
    witness: {
      source: { path: "src/route.ts", symbol: "searchRoute", language: "typescript", line: 10 },
      sink: { path: "src/database.ts", symbol: "queryUser", language: "typescript", line: 3 },
      ordered_steps: [
        { path: "src/route.ts", symbol: "searchRoute", line: 12, operation: "call", resolution: "exact" },
        { path: "src/database.ts", symbol: "queryUser", line: 3, operation: "sink", resolution: "modeled" },
      ],
      function_hops: 1,
      module_hops: 1,
      resolution: "exact",
    },
  }],
};

describe("report components", () => {
  it("renders witness endpoint paths/lines, step resolution, and aria-pressed rule filter state", () => {
    const headingRef = React.createRef<HTMLHeadingElement | null>();
    const inactiveHtml = renderToStaticMarkup(
      <IssueDetail
        issue={flowIssue}
        subjectText="src/route.ts"
        maturity="stable"
        baseline="new"
        locale="en"
        headingRef={headingRef}
        activeRuleFilter=""
        onFilterRule={() => {}}
      />,
    );
    expect(inactiveHtml).toContain("src/route.ts:10");
    expect(inactiveHtml).toContain("src/database.ts:3");
    expect(inactiveHtml).toContain("Call · src/route.ts:12 · Exact");
    expect(inactiveHtml).toContain("Sink · src/database.ts:3 · Modeled");
    expect(inactiveHtml).toContain('aria-pressed="false"');

    const activeHtml = renderToStaticMarkup(
      <IssueDetail
        issue={flowIssue}
        subjectText="src/route.ts"
        maturity="stable"
        baseline="new"
        locale="en"
        headingRef={headingRef}
        activeRuleFilter="reforge.dataflow.adapter_flow_bypass"
        onFilterRule={() => {}}
      />,
    );
    expect(activeHtml).toContain('aria-pressed="true"');
  });

  it("distinguishes unsupported coverage from partial coverage in CoverageAlert", () => {
    const unsupportedHtml = renderToStaticMarkup(
      <CoverageAlert
        report={baseReport({ dataflow: { status: "unsupported", scanned_files: 3 } })}
        analyses={["dataflow"]}
        locale="en"
      />,
    );
    expect(unsupportedHtml).toContain("Coverage is unsupported: Dataflow");
    expect(unsupportedHtml).not.toContain("Coverage is partial");
    expect(unsupportedHtml).toContain("is-unsupported");

    const mixedHtml = renderToStaticMarkup(
      <CoverageAlert
        report={baseReport({
          codebase: { status: "partial", scanned_files: 3 },
          dataflow: { status: "unsupported", scanned_files: 3 },
        })}
        analyses={["codebase", "dataflow"]}
        locale="en"
      />,
    );
    expect(mixedHtml).toContain("Coverage is unsupported: Dataflow");
    expect(mixedHtml).toContain("Coverage is partial: Codebase");

    const observedHtml = renderToStaticMarkup(
      <CoverageAlert
        report={baseReport({ codebase: { status: "observed", scanned_files: 3 } })}
        analyses={["codebase"]}
        locale="en"
      />,
    );
    expect(observedHtml).toBe("");
  });

  it("captures rendering errors in ReportErrorBoundary", () => {
    const state = ReportErrorBoundary.getDerivedStateFromError(new Error("boom"));
    expect(state.error?.message).toBe("boom");
    const okHtml = renderToStaticMarkup(
      <ReportErrorBoundary locale="en" onLocaleChange={() => {}}>
        <p>healthy</p>
      </ReportErrorBoundary>,
    );
    expect(okHtml).toContain("healthy");
  });

  it("evaluates threshold direction cleanly for minimum-bound and maximum-bound metrics", () => {
    expect(measurementExceedsThreshold({ name: "file.clustered_function_percent", value: 50, threshold: 50, unit: "percent" })).toBe(true);
    expect(measurementExceedsThreshold({ name: "file.clustered_function_percent", value: 49, threshold: 50, unit: "percent" })).toBe(false);
    expect(measurementExceedsThreshold({ name: "flow.relay_ratio_percent", value: 90, threshold: 90, unit: "percent" })).toBe(true);
    expect(measurementExceedsThreshold({ name: "flow.relay_ratio_percent", value: 89, threshold: 90, unit: "percent" })).toBe(false);
    expect(measurementExceedsThreshold({ name: "group.size", value: 3, threshold: 3, unit: "items" })).toBe(true);
    expect(measurementExceedsThreshold({ name: "file.loc", value: 600, threshold: 600, unit: "lines" })).toBe(false);
    expect(measurementExceedsThreshold({ name: "file.loc", value: 601, threshold: 600, unit: "lines" })).toBe(true);
  });

  it("renders unused_config_suppressions in CoverageAlert and CoveragePanel", () => {
    const staleReport = baseReport(
      { codebase: { status: "observed", scanned_files: 3 } },
      {
        evidence_count: 1,
        by_rule: { "reforge.codebase.large_file": 1 },
        unused_config_suppressions: ["reforge.codebase.dependency_hub @ src/legacy.rs"],
      },
    );
    const alertHtml = renderToStaticMarkup(
      <CoverageAlert report={staleReport} analyses={["codebase"]} locale="en" />,
    );
    expect(alertHtml).toContain("Unused config suppressions: 1");

    const panelHtml = renderToStaticMarkup(
      <CoveragePanel report={staleReport} analyses={["codebase"]} locale="en" />,
    );
    expect(panelHtml).toContain("Unused config suppressions (1)");
    expect(panelHtml).toContain("reforge.codebase.dependency_hub @ src/legacy.rs");
    expect(panelHtml).toContain("reforge.codebase.large_file");
  });

  it("preserves selection and URL hash across empty or transient filter states", () => {
    const allIds = new Set(["ri7-a", "ri7-b"]);
    expect(
      nextSelectionState({ selectedId: "ri7-b", visibleIds: [], allIssueIds: allIds, filtersActive: true }),
    ).toEqual({ activeId: "", nextSelectedId: "ri7-b", hashToSync: null });

    expect(
      nextSelectionState({ selectedId: "ri7-b", visibleIds: ["ri7-a"], allIssueIds: allIds, filtersActive: true }),
    ).toEqual({ activeId: "ri7-a", nextSelectedId: "ri7-b", hashToSync: null });

    expect(
      nextSelectionState({ selectedId: "ri7-b", visibleIds: ["ri7-a", "ri7-b"], allIssueIds: allIds, filtersActive: false }),
    ).toEqual({ activeId: "ri7-b", nextSelectedId: "ri7-b", hashToSync: "ri7-b" });

    expect(
      nextSelectionState({ selectedId: "not-a-real-issue", visibleIds: ["ri7-a", "ri7-b"], allIssueIds: allIds, filtersActive: false }),
    ).toEqual({ activeId: "ri7-a", nextSelectedId: "ri7-a", hashToSync: "ri7-a" });
  });
});
