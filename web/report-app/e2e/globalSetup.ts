import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { scenarios } from "../../../playground/scenarios.js";

export const reportPath = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../../../target/playwright/reforge-report.html",
);

function ensureReforgeBinary(repositoryRoot: string): string {
  const configured = process.env.REFORGE_BIN;
  if (configured) return resolve(repositoryRoot, configured);
  execFileSync(
    "cargo",
    [
      "build",
      "--locked",
      "--quiet",
      "-p",
      "reforge-cli",
      "--manifest-path",
      resolve(repositoryRoot, "Cargo.toml"),
    ],
    { cwd: repositoryRoot, stdio: "inherit" },
  );
  const binaryName = process.platform === "win32" ? "reforge.exe" : "reforge";
  return resolve(repositoryRoot, "target/debug", binaryName);
}

export default function generateReport() {
  const reportAppRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const repositoryRoot = resolve(reportAppRoot, "../..");
  mkdirSync(dirname(reportPath), { recursive: true });
  const reforgeBin = ensureReforgeBinary(repositoryRoot);

  execFileSync(
    reforgeBin,
    [
      "analyze",
      resolve(reportAppRoot, "src"),
      "--analysis",
      "codebase",
      "--analysis",
      "dataflow",
      "--set",
      "codebase.max-file-lines=1",
      "--set",
      "codebase.max-function-lines=1",
      "--set",
      "codebase.max-imports=1",
      "--set",
      "rules.enable=[\"reforge.codebase.large_file\",\"reforge.codebase.long_function\",\"reforge.codebase.import_heavy_file\"]",
      "--output",
      "html",
      "--output-file",
      reportPath,
    ],
    { cwd: repositoryRoot, stdio: "inherit" },
  );

  const siteRoot = resolve(repositoryRoot, "target/playwright/site");
  cpSync(resolve(repositoryRoot, "playground"), resolve(siteRoot, "playground"), { recursive: true });
  mkdirSync(resolve(siteRoot, "assets"), { recursive: true });
  cpSync(resolve(repositoryRoot, "assets/reforge-logo.png"), resolve(siteRoot, "assets/reforge-logo.png"));
  for (const scenario of Object.keys(scenarios)) {
    const fixture = resolve(repositoryRoot, "playground/fixtures", scenario);
    const output = resolve(siteRoot, "playground/reports", scenario, "index.html");
    const jsonOutput = resolve(siteRoot, "playground/reports", scenario, "report.json");
    mkdirSync(dirname(output), { recursive: true });
    execFileSync(
      reforgeBin,
      [
        "analyze",
        resolve(fixture, "after"),
        "--config",
        resolve(fixture, "reforge.toml"),
        "--output",
        "html",
        "--output-file",
        output,
        "--json-output",
        jsonOutput,
        "--reproducible",
      ],
      { cwd: repositoryRoot, stdio: "inherit" },
    );
  }
}
