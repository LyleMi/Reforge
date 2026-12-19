import { scenarios } from "./scenarios.js";

const reportCache = new Map();
const sourceCache = new Map();

function cachedLoad(cache, key, loader) {
  if (!cache.has(key)) {
    const pending = loader().catch(error => {
      cache.delete(key);
      throw error;
    });
    cache.set(key, pending);
  }
  return cache.get(key);
}

export function fetchReport(id) {
  return cachedLoad(reportCache, id, async () => {
    const response = await fetch(`reports/${id}/index.html`);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const parsed = new DOMParser().parseFromString(await response.text(), "text/html");
    const data = parsed.getElementById("reforge-report-data")?.textContent;
    if (!data) throw new Error("Missing #reforge-report-data");
    const report = JSON.parse(data);
    if (report.schema_version !== 27 || !Array.isArray(report.issues)) {
      throw new Error("Unsupported report schema");
    }
    return report;
  });
}

async function fetchText(path) {
  const response = await fetch(path);
  if (!response.ok) throw new Error(`${response.status} ${path}`);
  return response.text();
}

export function loadSources(id) {
  if (!(id in scenarios)) {
    return Promise.reject(new Error(`Unknown scenario: ${id}`));
  }
  return cachedLoad(sourceCache, id, async () => {
    const scenario = scenarios[id];
    const paths = [...new Set([...scenario.beforeFiles, ...scenario.afterFiles])];
    const entries = await Promise.all([
      fetchText(`fixtures/${id}/reforge.toml`).then(value => ["config", value]),
      ...scenario.beforeFiles.map(path =>
        fetchText(`fixtures/${id}/before/${path}`).then(value => [`before:${path}`, value]),
      ),
      ...scenario.afterFiles.map(path =>
        fetchText(`fixtures/${id}/after/${path}`).then(value => [`after:${path}`, value]),
      ),
    ]);
    const values = Object.fromEntries(entries);
    return {
      config: values.config,
      before: Object.fromEntries(paths.map(path => [path, values[`before:${path}`] ?? null])),
      after: Object.fromEntries(paths.map(path => [path, values[`after:${path}`] ?? null])),
    };
  });
}
