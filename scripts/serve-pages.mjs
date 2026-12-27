#!/usr/bin/env node

import { createServer } from "node:http";
import { spawnSync } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { extname, join, resolve, sep } from "node:path";

const root = resolve(import.meta.dirname, "..");
const site = resolve(root, process.argv[2] ?? "target/docs-site");
const port = Number(process.env.REFORGE_DOCS_PORT ?? "3000");

const build = spawnSync(process.execPath, [resolve(root, "scripts/build-pages.mjs"), site], {
  cwd: root,
  stdio: "inherit",
});
if (build.error) throw build.error;
if (build.status !== 0) process.exit(build.status ?? 1);

const TEXT_PLAIN = "text/plain; charset=utf-8";

const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".toml": TEXT_PLAIN,
  ".ts": TEXT_PLAIN,
  ".py": TEXT_PLAIN,
};

function safeResolve(pathname) {
  let decoded;
  try {
    decoded = decodeURIComponent(pathname);
  } catch {
    return null;
  }
  const relative = decoded.replace(/^\/+/, "");
  const fullPath = resolve(site, relative);
  if (fullPath !== site && !fullPath.startsWith(site + sep)) return null;
  return fullPath;
}

const server = createServer((req, res) => {
  const method = req.method ?? "GET";
  if (method !== "GET" && method !== "HEAD") {
    res.writeHead(405, { "Content-Type": TEXT_PLAIN });
    res.end("Method Not Allowed");
    return;
  }
  const url = new URL(req.url ?? "/", `http://127.0.0.1:${port}`);
  const resolved = safeResolve(url.pathname);
  if (!resolved) {
    res.writeHead(403, { "Content-Type": TEXT_PLAIN });
    res.end("Forbidden");
    return;
  }
  let target = resolved;
  try {
    const stat = statSync(target);
    if (stat.isDirectory()) {
      if (!url.pathname.endsWith("/")) {
        res.writeHead(301, { Location: `${url.pathname}/${url.search}` });
        res.end();
        return;
      }
      target = join(target, "index.html");
    }
    const body = readFileSync(target);
    const contentType = MIME_TYPES[extname(target).toLowerCase()] ?? "application/octet-stream";
    res.writeHead(200, { "Content-Type": contentType, "Content-Length": body.length });
    if (method === "HEAD") res.end();
    else res.end(body);
  } catch {
    res.writeHead(404, { "Content-Type": TEXT_PLAIN });
    res.end("Not Found");
  }
});

server.listen(port, "127.0.0.1", () => {
  console.log(`Serving Reforge docs, sample report, and Playground at http://127.0.0.1:${port}/`);
});

for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => server.close(() => process.exit(0)));
}
