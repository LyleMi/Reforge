import { spawn, spawnSync } from "node:child_process";
import { cpSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const reportAppRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = resolve(reportAppRoot, "../..");
const siteRoot = resolve(repositoryRoot, "target/playwright/site");
mkdirSync(siteRoot, { recursive: true });
cpSync(resolve(repositoryRoot, "playground"), resolve(siteRoot, "playground"), { recursive: true });

function detectPython() {
  const candidates = process.platform === "win32"
    ? [
        { command: "py", prefix: ["-3"] },
        { command: "python", prefix: [] },
        { command: "python3", prefix: [] },
      ]
    : [
        { command: "python3", prefix: [] },
        { command: "python", prefix: [] },
        { command: "py", prefix: ["-3"] },
      ];
  for (const candidate of candidates) {
    const probe = spawnSync(
      candidate.command,
      [...candidate.prefix, "-c", "import sys; raise SystemExit(0 if sys.version_info[0] >= 3 else 1)"],
      { stdio: "ignore" },
    );
    if (!probe.error && probe.status === 0) return candidate;
  }
  throw new Error("Could not find a Python 3 interpreter (tried python3, python, py -3).");
}

const python = detectPython();
const server = spawn(
  python.command,
  [...python.prefix, "-m", "http.server", "4174", "--bind", "127.0.0.1", "--directory", siteRoot],
  { stdio: "inherit" },
);
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    try {
      server.kill(signal);
    } catch {
      server.kill();
    }
  });
}
server.on("exit", code => process.exit(code ?? 0));
