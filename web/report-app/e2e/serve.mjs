import { createServer } from "node:http";
import { cpSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const reportAppRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = resolve(reportAppRoot, "../..");
const siteRoot = resolve(repositoryRoot, "target/playwright/site");
mkdirSync(siteRoot, { recursive: true });
cpSync(resolve(repositoryRoot, "playground"), resolve(siteRoot, "playground"), { recursive: true });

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
  ".toml": TEXT_PLAIN,
  ".ts": TEXT_PLAIN,
  ".tsx": TEXT_PLAIN,
  ".py": TEXT_PLAIN,
  ".txt": TEXT_PLAIN,
};

function safeResolve(pathname) {
  let decoded;
  try {
    decoded = decodeURIComponent(pathname);
  } catch {
    return null;
  }
  const relative = decoded.replace(/^\/+/, "");
  const fullPath = resolve(siteRoot, relative);
  if (fullPath !== siteRoot && !fullPath.startsWith(siteRoot + sep)) {
    return null;
  }
  return fullPath;
}

const server = createServer((req, res) => {
  const method = req.method ?? "GET";
  if (method !== "GET" && method !== "HEAD") {
    res.writeHead(405, { "Content-Type": TEXT_PLAIN });
    res.end("Method Not Allowed");
    return;
  }

  const url = new URL(req.url ?? "/", "http://127.0.0.1:4174");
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
    if (method === "HEAD") {
      res.end();
    } else {
      res.end(body);
    }
  } catch {
    res.writeHead(404, { "Content-Type": TEXT_PLAIN });
    res.end("Not Found");
  }
});

server.listen(4174, "127.0.0.1");

for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    server.close(() => process.exit(0));
  });
}
