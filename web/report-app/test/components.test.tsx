import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { CoverageAlert } from "../src/coveragePanel";
import { IssueDetail } from "../src/issueDetail";
import { ReportErrorBoundary } from "../src/reportApp";
import type { Issue, Report } from "../src/reportTypes";

const baseReport = (coverage: Report["coverage"]): Report => ({
  schema_version: 27,
  producer: { name: "reforge.analyze", version: "0.4.0" },
  target: { root: "/work", workspace_identity: "rw5-test" },
  provenance: { identity_scheme: "reforge-identity-v7", scope_digest: "scope", analyses: {}, rules: {} },
  summary: { issue_count: 1, evidence_count: 1, scanned_files: 2 },
  suppression: { evidence_count: 0, by_rule: {} },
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
});
