#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { cp, mkdir, mkdtemp, rm } from "node:fs/promises";
import { resolve } from "node:path";
import { tmpdir } from "node:os";
import { scenarios as playgroundScenarioDefinitions } from "../playground/scenarios.js";

const root = resolve(import.meta.dirname, "..");
const site = resolve(root, process.argv[2] ?? "_site");
const configuredBinary = process.env.REFORGE_BIN;
const binaryName = process.platform === "win32" ? "reforge.exe" : "reforge";
const binary = configuredBinary ? resolve(root, configuredBinary) : resolve(root, "target/release", binaryName);

function run(command, args) {
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (!configuredBinary) run("cargo", ["build", "--locked", "--release", "-p", "reforge-cli"]);
run("mdbook", ["build", "--dest-dir", site]);
await cp(resolve(root, "playground"), resolve(site, "playground"), { recursive: true });
await mkdir(resolve(site, "sample"), { recursive: true });

const OUTPUT_FILE_FLAG = "--output-file";
run(binary, ["analyze", ".", "--config", ".github/pages/reforge.toml", "--output", "html", OUTPUT_FILE_FLAG, resolve(site, "sample/index.html"), "--reproducible"]);
run("node", ["scripts/validate-pages-sample.mjs", resolve(site, "sample/index.html")]);

const playgroundScenarios = Object.keys(playgroundScenarioDefinitions);
const validationDirectory = await mkdtemp(resolve(tmpdir(), "reforge-playground-"));

for (const scenario of playgroundScenarios) {
  const fixture = resolve(root, "playground/fixtures", scenario);
  const reportHtml = resolve(site, "playground/reports", scenario, "index.html");
  const reportJson = resolve(site, "playground/reports", scenario, "report.json");
  const beforeReport = resolve(validationDirectory, `${scenario}-before.json`);
  await mkdir(resolve(reportHtml, ".."), { recursive: true });
  run(binary, ["analyze", resolve(fixture, "before"), "--config", resolve(fixture, "reforge.toml"), "--output", "json", OUTPUT_FILE_FLAG, beforeReport, "--reproducible"]);
  run(binary, ["analyze", resolve(fixture, "after"), "--config", resolve(fixture, "reforge.toml"), "--output", "html", OUTPUT_FILE_FLAG, reportHtml, "--json-output", reportJson, "--reproducible"]);
  run("node", ["scripts/validate-playground-report.mjs", beforeReport, reportHtml, reportJson, scenario]);
}
await rm(validationDirectory, { recursive: true, force: true });

console.log(`Pages site built at ${site}`);
