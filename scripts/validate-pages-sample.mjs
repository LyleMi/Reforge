#!/usr/bin/env node

import { readFile } from "node:fs/promises";
import { collectReportPaths, extractEmbeddedReport, normalizePath } from "./report-helpers.mjs";

const MIN_ISSUES = 8;
const MAX_ISSUES = 40;
const MIN_EVIDENCE_RULES = 3;
const GENERATED_REPORT_ASSETS = [
  "assets/report-app.js",
  "crates/reforge-output/assets/report-app.js",
];

const reportPath = process.argv[2];
if (!reportPath) {
  console.error("usage: node scripts/validate-pages-sample.mjs <report.html>");
  process.exit(2);
}

const isGeneratedReportAsset = path => {
  const normalized = normalizePath(path);
  return GENERATED_REPORT_ASSETS.some(
    asset => normalized === asset || normalized.endsWith(`/${asset}`),
  );
};

let report;
try {
  report = extractEmbeddedReport(await readFile(reportPath, "utf8"));
} catch (error) {
  console.error(`Pages sample validation failed: ${error.message}`);
  process.exit(1);
}

const errors = [];
const issues = Array.isArray(report.issues) ? report.issues : [];
if (JSON.stringify(report).includes("playground/fixtures")) {
  errors.push("Playground fixture paths must be excluded from self-analysis");
}
if (issues.length < MIN_ISSUES || issues.length > MAX_ISSUES) {
  errors.push(`expected ${MIN_ISSUES}-${MAX_ISSUES} issues, found ${issues.length}`);
}

const evidenceRules = new Set(
  issues.flatMap(issue =>
    (Array.isArray(issue.evidence) ? issue.evidence : [])
      .map(evidence => evidence?.rule)
      .filter(rule => typeof rule === "string"),
  ),
);
const generatedAssetReferences = new Set(
  collectReportPaths(report).filter(isGeneratedReportAsset),
);

if (evidenceRules.size < MIN_EVIDENCE_RULES) {
  errors.push(`expected at least ${MIN_EVIDENCE_RULES} evidence rules, found ${evidenceRules.size}`);
}

const scannedFiles = report.coverage?.codebase?.scanned_files;
if (!Number.isInteger(scannedFiles) || scannedFiles <= 0) {
  errors.push(`expected nonzero Codebase scanned files, found ${scannedFiles ?? 0}`);
}
if (generatedAssetReferences.size > 0) {
  errors.push(`generated report assets appear in findings: ${[...generatedAssetReferences].join(", ")}`);
}

if (errors.length > 0) {
  console.error("Pages sample validation failed:");
  for (const error of errors) console.error(`- ${error}`);
  process.exit(1);
}

console.log(
  `Pages sample validated: ${issues.length} issues, ${evidenceRules.size} evidence rules, ${scannedFiles} scanned files.`,
);
