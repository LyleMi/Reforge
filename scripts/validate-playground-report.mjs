#!/usr/bin/env node

import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { scenarios as playgroundScenarioDefinitions } from "../playground/scenarios.js";
import { collectReportPaths, extractEmbeddedReport, normalizePath } from "./report-helpers.mjs";

const args = process.argv.slice(2);
let beforePath;
let reportHtmlPath;
let reportJsonPath;
let scenarioId;
if (args.length === 4) {
  [beforePath, reportHtmlPath, reportJsonPath, scenarioId] = args;
} else if (args.length === 3) {
  [beforePath, reportHtmlPath, scenarioId] = args;
  reportJsonPath = resolve(dirname(reportHtmlPath), "report.json");
}

const definition = playgroundScenarioDefinitions[scenarioId];
if (!beforePath || !reportHtmlPath || !definition) {
  console.error("usage: node scripts/validate-playground-report.mjs <before.json> <after.html> [after.json] <scenario-id>");
  process.exit(2);
}

const analysis = definition.analysis.toLowerCase();
const { rule, afterFiles: files } = definition;

try {
  const before = JSON.parse(await readFile(beforePath, "utf8"));
  const html = await readFile(reportHtmlPath, "utf8");
  const report = extractEmbeddedReport(html);
  const jsonReport = JSON.parse(await readFile(reportJsonPath, "utf8"));
  const errors = [];
  if (before.schema_version !== 28) errors.push(`before: expected schema 28, found ${before.schema_version}`);
  if (before.issues?.length !== 0) errors.push(`before: expected zero Issues, found ${before.issues?.length ?? 0}`);
  if (report.schema_version !== 28) errors.push(`html: expected schema 28, found ${report.schema_version}`);
  if (jsonReport.schema_version !== 28) errors.push(`json: expected schema 28, found ${jsonReport.schema_version}`);
  if (JSON.stringify(report) !== JSON.stringify(jsonReport)) {
    errors.push("embedded HTML report payload does not match sidecar report.json");
  }
  if (before.coverage?.[analysis]?.status !== "observed") errors.push(`before: expected observed ${analysis} coverage, found ${before.coverage?.[analysis]?.status}`);
  if (report.coverage?.[analysis]?.status !== "observed") errors.push(`expected observed ${analysis} coverage, found ${report.coverage?.[analysis]?.status}`);
  if (report.issues?.length !== 1) errors.push(`expected exactly one Issue, found ${report.issues?.length ?? 0}`);
  const evidenceRules = new Set((report.issues ?? []).flatMap(issue => (issue.evidence ?? []).map(evidence => evidence.rule)));
  if (evidenceRules.size !== 1 || !evidenceRules.has(rule)) errors.push(`expected only ${rule}, found ${[...evidenceRules].join(", ")}`);
  const unexpectedPaths = collectReportPaths(report).map(normalizePath).filter(path => !files.includes(path));
  if (unexpectedPaths.length) errors.push(`unexpected fixture paths: ${[...new Set(unexpectedPaths)].join(", ")}`);
  const evidence = report.issues?.[0]?.evidence?.find(item => item.rule === rule);
  if (scenarioId === "typescript-service-bypass") {
    const witness = evidence?.witness;
    if (witness?.resolution !== "exact") errors.push(`expected exact witness, found ${witness?.resolution ?? "none"}`);
    if (!witness?.source || !witness?.sink || !witness?.ordered_steps?.length) errors.push("expected complete source, sink, and ordered witness steps");
    if (witness?.ordered_steps?.some(step => step.resolution !== "exact")) errors.push("expected every witness step to be exact");
    if (witness?.source?.path !== "src/user_search_route.ts") errors.push(`unexpected witness source ${witness?.source?.path ?? "none"}`);
    if (witness?.sink?.path !== "src/database.ts") errors.push(`unexpected witness sink ${witness?.sink?.path ?? "none"}`);
  }
  if (scenarioId === "python-duplicated-validation") {
    const members = new Set(report.issues?.[0]?.subject?.members?.map(member => member.path));
    for (const path of files) if (!members.has(path)) errors.push(`missing shadowed abstraction member ${path}`);
  }
  if (scenarioId === "typescript-helper-cycle") {
    const members = new Set(report.issues?.[0]?.subject?.members?.map(member => member.path));
    for (const path of files) if (!members.has(path)) errors.push(`missing dependency cycle member ${path}`);
    const edgeCount = evidence?.measurements?.find(item => item.name === "dependency.cycle_edges")?.value;
    if (edgeCount !== 3) errors.push(`expected 3 internal cycle edges, found ${edgeCount ?? "none"}`);
  }
  for (const otherId of Object.keys(playgroundScenarioDefinitions).filter(id => id !== scenarioId)) {
    if (html.includes(`playground/fixtures/${otherId}`)) errors.push(`report references other fixture ${otherId}`);
  }
  if (errors.length) throw new Error(errors.join("; "));
  console.log(`${scenarioId}: before=0, after=1 ${rule}, observed coverage (HTML + report.json matched).`);
} catch (error) {
  console.error(`Playground report validation failed: ${error.message}`);
  process.exit(1);
}
