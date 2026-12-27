import type { FlowEndpoint, FlowStep, FlowWitness, Report } from "./reportTypes";

export const REPORT_SCHEMA_VERSION = 27;

export function validateReport(value: unknown): Report {
  if (!value || typeof value !== "object") {
    throw new Error("Report data must be a JSON object.");
  }
  const report = value as Partial<Report> & Record<string, unknown>;
  validateEnvelope(report);
  validateRemovedFields(report);
  validateIssues(report as Report);
  return report as Report;
}

function hasValidCounts(report: Partial<Report>): boolean {
  const { summary, suppression } = report;
  return Boolean(
    summary
    && typeof summary.issue_count === "number"
    && typeof summary.evidence_count === "number"
    && typeof summary.scanned_files === "number"
    && suppression
    && typeof suppression.evidence_count === "number",
  );
}

function validateEnvelope(report: Partial<Report> & Record<string, unknown>): void {
  if (report.schema_version !== REPORT_SCHEMA_VERSION) {
    throw new Error(
      `Unsupported Reforge report schema ${String(report.schema_version ?? "missing")}; this report app requires schema 27.`,
    );
  }
  if (
    !report.producer?.name
    || !report.target?.workspace_identity
    || report.provenance?.identity_scheme !== "reforge-identity-v7"
    || !report.provenance.scope_digest
    || !hasValidCounts(report)
    || !Array.isArray(report.issues)
    || !report.coverage
    || Array.isArray(report.coverage)
  ) {
    throw new Error("The schema 27 report envelope is incomplete.");
  }
}

function validateRemovedFields(report: Record<string, unknown>): void {
  for (const removed of ["profile", "extensions", "findings"]) {
    if (removed in report) {
      throw new Error(`Schema 27 reports must not contain ${removed}.`);
    }
  }
}

function isFlowEndpoint(value: unknown): value is FlowEndpoint {
  if (!value || typeof value !== "object") return false;
  const endpoint = value as Record<string, unknown>;
  return (
    typeof endpoint.path === "string"
    && typeof endpoint.symbol === "string"
    && (endpoint.language === undefined || typeof endpoint.language === "string")
    && (endpoint.line === undefined || (typeof endpoint.line === "number" && Number.isFinite(endpoint.line)))
  );
}

function isFlowStep(value: unknown): value is FlowStep {
  if (!value || typeof value !== "object") return false;
  const step = value as Record<string, unknown>;
  return (
    typeof step.path === "string"
    && typeof step.symbol === "string"
    && typeof step.operation === "string"
    && typeof step.resolution === "string"
    && (step.line === undefined || (typeof step.line === "number" && Number.isFinite(step.line)))
  );
}

function isValidWitness(value: unknown): value is FlowWitness {
  if (!value || typeof value !== "object") return false;
  const witness = value as Record<string, unknown>;
  return (
    isFlowEndpoint(witness.source)
    && isFlowEndpoint(witness.sink)
    && typeof witness.resolution === "string"
    && typeof witness.function_hops === "number"
    && Number.isFinite(witness.function_hops)
    && typeof witness.module_hops === "number"
    && Number.isFinite(witness.module_hops)
    && Array.isArray(witness.ordered_steps)
    && witness.ordered_steps.every(isFlowStep)
  );
}

function validateIssues(report: Report): void {
  for (const issue of report.issues) {
    if (!issue.analysis || !(issue.analysis in report.coverage)) {
      throw new Error(`Issue ${issue.id} names an analysis absent from coverage.`);
    }
    if (!Array.isArray(issue.evidence)) {
      throw new Error(`Issue ${issue.id} must include an evidence list.`);
    }
    for (const evidence of issue.evidence) {
      for (const measurement of evidence.measurements ?? []) {
        const invalidValue =
          typeof measurement.value !== "number" || !Number.isFinite(measurement.value);
        const invalidThreshold =
          measurement.threshold !== undefined
          && (typeof measurement.threshold !== "number"
            || !Number.isFinite(measurement.threshold));
        if (invalidValue || invalidThreshold) {
          throw new Error("Schema 27 measurements must use JSON numbers.");
        }
      }
      if (evidence.witness !== undefined && !isValidWitness(evidence.witness)) {
        throw new Error(`Issue ${issue.id} includes a malformed flow witness.`);
      }
    }
  }
}

export function parseEmbeddedReport(): { report?: Report; error?: string } {
  const node = document.getElementById("reforge-report-data");
  if (!node?.textContent?.trim()) return { error: "Missing JSON report data." };
  try {
    return { report: validateReport(JSON.parse(node.textContent)) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : "Invalid report JSON." };
  }
}
