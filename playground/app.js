import { fetchReport, loadSources } from "./data.js";
import { lineDiff, splitLines } from "./diff.js";
import { copy, scenarios } from "./scenarios.js";

const STORAGE_KEY = "reforge.locale";
const CONTENT_TABS = ["patch", "context", "source", "config", "command"];

const byId = id => document.getElementById(id);
const escapeHtml = value =>
  String(value ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
const ZH_LABELS = {
  observed: "已观测",
  partial: "部分覆盖",
  unsupported: "不支持",
  not_applicable: "不适用",
  stable: "稳定",
  preview: "预览",
  experimental: "实验性",
  unknown: "未知",
  codebase: "代码库",
  dataflow: "数据流",
  exact: "精确",
  modeled: "建模",
  unresolved: "未解析",
  policy: "策略",
  advisory: "建议",
  new: "新增",
  updated: "已更新",
  unchanged: "未变化",
  absent: "已消失",
  functions: "函数",
  files: "文件",
  lines: "行",
  items: "项",
  edges: "条边",
  steps: "步",
  modules: "模块",
  sinks: "汇点",
  branches: "分支",
  clusters: "簇",
  percent: "%",
  call: "调用",
  return: "返回",
  sink: "汇点",
  source: "源点",
  forward: "传递",
  assign: "赋值",
  parameter: "参数",
  param: "参数",
};

const humanize = (value, currentLocale = locale) => {
  const raw = String(value ?? "");
  const normalized = raw.toLowerCase();
  if (currentLocale === "zh-CN" && normalized in ZH_LABELS) {
    return ZH_LABELS[normalized];
  }
  return raw
    .replaceAll("_", " ")
    .replace(/\b\w/g, character => character.toUpperCase());
};

const formatLocation = (path, line) =>
  line !== undefined && line !== null && line > 0
    ? `${escapeHtml(path)}:${line}`
    : escapeHtml(path);

function normalizedLocale(value) {
  if (!value) return undefined;
  const normalized = value.trim().toLowerCase();
  if (normalized === "zh" || normalized === "zh-cn" || normalized.startsWith("zh-hans")) return "zh-CN";
  if (normalized === "en" || normalized.startsWith("en-")) return "en";
  return undefined;
}

function initialLocale() {
  const query = normalizedLocale(new URLSearchParams(location.search).get("lang"));
  let stored;
  try {
    stored = normalizedLocale(localStorage.getItem(STORAGE_KEY));
  } catch {
    // Local storage access may be denied on restricted file URLs.
  }
  const browserLanguages = navigator.languages?.length ? navigator.languages : [navigator.language];
  return query || stored || browserLanguages.map(normalizedLocale).find(Boolean) || "en";
}

let locale = initialLocale();
let scenarioId = new URLSearchParams(location.search).get("scenario");
if (!(scenarioId in scenarios)) scenarioId = undefined;
let loadedScenarioId;
let activeTab = "patch";
let activeFile = scenarioId ? scenarios[scenarioId].entry : undefined;
let renderVersion = 0;
let currentSources;
let currentReport;
let currentIssue;
const diffCache = new WeakMap();

function getCachedDiff(sources, path) {
  let byPath = diffCache.get(sources);
  if (!byPath) {
    byPath = new Map();
    diffCache.set(sources, byPath);
  }
  if (!byPath.has(path)) {
    byPath.set(path, lineDiff(sources.before[path], sources.after[path]));
  }
  return byPath.get(path);
}

function updateUrl() {
  try {
    const url = new URL(location.href);
    if (scenarioId) url.searchParams.set("scenario", scenarioId);
    else url.searchParams.delete("scenario");
    url.searchParams.set("lang", locale);
    history.replaceState(null, "", url);
  } catch {
    // Restricted origins and file URLs may disallow replacing history entries.
  }
}

function evidenceLines(issue, path) {
  const lines = new Set();
  for (const evidence of issue?.evidence ?? []) {
    for (const location of evidence.locations ?? []) {
      if (location.path === path) lines.add(location.line ?? 0);
    }
  }
  return lines;
}

function renderSourceFile(path, rows, extraClass = "", header = "") {
  const cls = extraClass ? `source-file ${extraClass}` : "source-file";
  return `<div class="${cls}" data-source-path="${escapeHtml(path)}">${header}<pre><code>${rows}</code></pre></div>`;
}

function renderCode(path, source, issue) {
  const relevant = evidenceLines(issue, path);
  const rows = splitLines(source)
    .map(
      (line, index) =>
        `<span class="code-line${relevant.has(index + 1) ? " evidence-line" : ""}" data-new-line="${index + 1}">`
        + `<span class="line-number">${index + 1}</span>`
        + `<span class="line-code">${escapeHtml(line) || " "}</span>`
        + `</span>`,
    )
    .join("");
  return renderSourceFile(path, rows);
}

function renderPatch(path, sources, issue) {
  const relevant = evidenceLines(issue, path);
  const rows = getCachedDiff(sources, path);
  const beforeLabel = sources.before[path] === null ? "/dev/null" : `before/${escapeHtml(path)}`;
  const afterLabel = sources.after[path] === null ? "/dev/null" : `after/${escapeHtml(path)}`;
  const renderedRows = rows
    .map(row => {
      const sign = row.kind === "addition" ? "+" : row.kind === "deletion" ? "−" : " ";
      const highlight = row.newLine && relevant.has(row.newLine) ? " evidence-line" : "";
      const newAttr = row.newLine ? ` data-new-line="${row.newLine}"` : "";
      return (
        `<span class="code-line diff-${row.kind}${highlight}"${newAttr}>`
        + `<span class="diff-sign">${sign}</span>`
        + `<span class="line-number old">${row.oldLine ?? ""}</span>`
        + `<span class="line-number new">${row.newLine ?? ""}</span>`
        + `<span class="line-code">${escapeHtml(row.text) || " "}</span>`
        + `</span>`
      );
    })
    .join("");
  const header = `<div class="diff-header"><span>${beforeLabel}</span><span>→</span><span>${afterLabel}</span></div>`;
  return renderSourceFile(path, renderedRows, "diff-file", header);
}

function filesForTab(scenario, sources) {
  if (activeTab === "patch") {
    return [...new Set([...scenario.beforeFiles, ...scenario.afterFiles])].filter(
      path => sources.before[path] !== sources.after[path],
    );
  }
  if (activeTab === "context") return scenario.contextFiles;
  if (activeTab === "source") return scenario.afterFiles;
  return [];
}

function renderCodePanel() {
  if (!currentSources || !scenarioId) return;
  const scenario = scenarios[scenarioId];
  const files = filesForTab(scenario, currentSources);
  const fileTabs = byId("file-tabs");
  if (!files.length) {
    activeFile = undefined;
    fileTabs.hidden = true;
    fileTabs.innerHTML = "";
    if (activeTab === "patch") byId("patch-files").innerHTML = "";
    else if (activeTab === "context") byId("context-files").innerHTML = "";
    else if (activeTab === "source") byId("source-files").innerHTML = "";
    return;
  }
  if (!files.includes(activeFile)) activeFile = files[0];
  fileTabs.hidden = false;
  const panelTarget = `${activeTab}-files`;
  fileTabs.innerHTML = files
    .map(
      path =>
        `<button type="button" role="tab" data-file="${escapeHtml(path)}" aria-selected="${path === activeFile}" `
        + `aria-controls="${panelTarget}" class="${evidenceLines(currentIssue, path).size ? "has-evidence" : ""}">${escapeHtml(path)}</button>`,
    )
    .join("");
  if (activeTab === "patch") {
    byId("patch-files").innerHTML = renderPatch(activeFile, currentSources, currentIssue);
  } else if (activeTab === "context") {
    byId("context-files").innerHTML = renderCode(
      activeFile,
      currentSources.before[activeFile] ?? currentSources.after[activeFile],
      currentIssue,
    );
  } else if (activeTab === "source") {
    byId("source-files").innerHTML = renderCode(activeFile, currentSources.after[activeFile], currentIssue);
  }
}

function renderTabs() {
  document
    .querySelectorAll("[data-tab]")
    .forEach(button => button.setAttribute("aria-selected", String(button.dataset.tab === activeTab)));
  for (const tab of CONTENT_TABS) byId(`${tab}-panel`).hidden = tab !== activeTab;
  renderCodePanel();
}

function renderEndpoint(target, role) {
  const symbolName = String(target?.symbol ?? "").split("::").at(-1) ?? "";
  return (
    `<div class="flow-endpoint">`
    + `<span>${escapeHtml(copy[locale][role])}</span>`
    + `<strong>${escapeHtml(symbolName)}</strong>`
    + `<small>${formatLocation(target?.path ?? "", target?.line)}</small>`
    + `</div>`
  );
}

function formatRelationships(relationships) {
  return relationships
    .map(([from, to]) => `${escapeHtml(from.split("/").at(-1))} → ${escapeHtml(to.split("/").at(-1))}`)
    .join("; ");
}

function renderSpecialEvidence(issue, evidence) {
  const scenario = scenarios[scenarioId];
  const container = byId("special-evidence");
  if (scenario.visualization === "witness") {
    const { witness } = evidence;
    if (!witness?.source || !witness?.sink) {
      container.innerHTML = "";
      return;
    }
    const formatResolution = value =>
      locale === "zh-CN" && String(value ?? "").toLowerCase() in ZH_LABELS
        ? ZH_LABELS[String(value).toLowerCase()]
        : String(value ?? "");
    const steps = (witness.ordered_steps ?? [])
      .map(
        (step, index) =>
          `<li><i>${index + 1}</i><div><strong>${escapeHtml(humanize(step.operation))}</strong>`
          + `<small>${formatLocation(step.path, step.line)} · ${escapeHtml(step.symbol)} · ${escapeHtml(formatResolution(step.resolution))}</small>`
          + `</div></li>`,
      )
      .join("");
    container.innerHTML =
      `<div class="witness"><p><strong>${escapeHtml(copy[locale].exactWitness)}</strong>`
      + `<span>${escapeHtml(formatResolution(witness.resolution))}</span></p>`
      + `${renderEndpoint(witness.source, "source")}<ol>${steps}</ol>${renderEndpoint(witness.sink, "sink")}</div>`;
    return;
  }
  const members = issue.subject?.members ?? [];
  if (scenario.visualization === "group") {
    const items = members
      .map(
        (member, index) =>
          `<button type="button" data-evidence-path="${escapeHtml(member.path)}" data-evidence-line="1">`
          + `<span>0${index + 1}</span><strong>${escapeHtml(member.path)}</strong>`
          + `${member.symbol ? `<small>${escapeHtml(member.symbol)}</small>` : ""}</button>`,
      )
      .join("");
    container.innerHTML = `<div class="implementation-group"><p>${escapeHtml(copy[locale].implementationGroup)}</p><div>${items}</div></div>`;
    return;
  }
  const ringNodes = members
    .map(member => `<span>${escapeHtml(member.path.split("/").at(-1))}</span>`)
    .join("");
  const cycleSvg =
    `<svg class="cycle-arrows" viewBox="0 0 340 132" aria-hidden="true">`
    + `<defs><marker id="cycle-arrow" viewBox="0 0 8 8" refX="6" refY="4" markerWidth="6" markerHeight="6" orient="auto">`
    + `<path d="M0,1 L7,4 L0,7 Z" fill="currentColor"/></marker></defs>`
    + `<path d="M214,34 Q270,52 276,88" marker-end="url(#cycle-arrow)"/>`
    + `<path d="M236,105 L104,105" marker-end="url(#cycle-arrow)"/>`
    + `<path d="M64,88 Q70,52 126,34" marker-end="url(#cycle-arrow)"/>`
    + `</svg>`;
  container.innerHTML =
    `<div class="cycle-view"><p>${escapeHtml(copy[locale].dependencyLoop)}</p>`
    + `<div class="cycle-ring" aria-hidden="true">${cycleSvg}${ringNodes}</div>`
    + `<ol><li class="before-edge">${escapeHtml(copy[locale].beforeDirection)}: ${formatRelationships(scenario.relationships.slice(0, -1))}</li>`
    + `<li>${escapeHtml(copy[locale].afterDirection)}: ${formatRelationships(scenario.relationships)}</li></ol></div>`;
}

function renderReport(report) {
  const scenario = scenarios[scenarioId];
  const issue = report.issues.find(candidate => candidate.evidence?.some(item => item.rule === scenario.rule));
  if (!issue) throw new Error(`Missing ${scenario.rule}`);
  const evidence = issue.evidence.find(item => item.rule === scenario.rule);
  currentReport = report;
  currentIssue = issue;
  byId("scenario-rule").textContent = evidence.rule;
  byId("issue-title").textContent = issue.title;
  byId("issue-guidance").textContent = issue.guidance;
  byId("evidence-message").textContent = evidence.message;
  const analysisCoverage = report.coverage?.[scenario.analysis.toLowerCase()];
  byId("issue-maturity").textContent = humanize(analysisCoverage?.rules?.[scenario.rule]?.maturity ?? "unknown");
  byId("coverage-status").textContent = `${copy[locale].coverage}: ${humanize(analysisCoverage?.status)}`;
  byId("measurements").innerHTML = (evidence.measurements ?? [])
    .map(
      item =>
        `<div><dt>${escapeHtml(item.name)}</dt><dd><strong>${item.value}</strong> ${escapeHtml(locale === "zh-CN" ? humanize(item.unit) : item.unit)}`
        + `${item.threshold === undefined ? "" : `<small>${escapeHtml(copy[locale].threshold)} ${item.threshold}</small>`}</dd></div>`,
    )
    .join("");
  byId("evidence-locations").innerHTML = (evidence.locations ?? [])
    .map(
      location =>
        `<button type="button" data-evidence-path="${escapeHtml(location.path)}" data-evidence-line="${location.line ?? 0}">`
        + `${formatLocation(location.path, location.line)}`
        + `${location.symbol ? `<span>${escapeHtml(location.symbol)}</span>` : ""}</button>`,
    )
    .join("");
  renderSpecialEvidence(issue, evidence);
  setResultState("content");
  renderCodePanel();
}

function setResultState(active) {
  for (const state of ["loading", "error", "content"]) {
    byId(`result-${state}`).hidden = state !== active;
  }
}

function updateScenarioCopy(scenario) {
  const text = scenario[locale];
  const fields = [
    ["review-title", text.title],
    ["review-setup", text.setup],
    ["scenario-title", text.title],
    ["change-title", text.change],
    ["scenario-language", `${scenario.language} · ${humanize(scenario.analysis)}`],
    ["maintainer-task", text.task],
    ["agent-chose", text.chose],
    ["repository-conflict", `${text.expects} ${text.observed}`],
    ["plain-explanation", text.explanation],
    ["context-note", text.context],
  ];
  for (const [id, value] of fields) byId(id).textContent = value;
  byId("report-link").href = `reports/${scenarioId}/?lang=${encodeURIComponent(locale)}`;
  byId("scenario-command").textContent =
    `reforge analyze playground/fixtures/${scenarioId}/after `
    + `--config playground/fixtures/${scenarioId}/reforge.toml `
    + `--output html --output-file reforge-report.html --reproducible`;
}

async function renderDetail() {
  const scenario = scenarios[scenarioId];
  updateScenarioCopy(scenario);

  if (loadedScenarioId === scenarioId && currentSources && currentReport) {
    renderTabs();
    renderReport(currentReport);
    return;
  }

  const version = ++renderVersion;
  loadedScenarioId = undefined;
  currentSources = undefined;
  currentReport = undefined;
  currentIssue = undefined;
  setResultState("loading");
  renderTabs();

  const [sourcesResult, reportResult] = await Promise.allSettled([
    loadSources(scenarioId),
    fetchReport(scenarioId),
  ]);
  if (version !== renderVersion) return;

  if (sourcesResult.status === "fulfilled") {
    currentSources = sourcesResult.value;
    byId("scenario-config").textContent = currentSources.config;
    renderTabs();
  } else {
    byId("patch-files").textContent = sourcesResult.reason;
  }

  if (reportResult.status === "fulfilled") {
    try {
      renderReport(reportResult.value);
      loadedScenarioId = scenarioId;
    } catch (error) {
      showReportError(error);
    }
  } else {
    showReportError(reportResult.reason);
  }
}

function showReportError(error) {
  setResultState("error");
  byId("result-error").textContent =
    `${copy[locale].reportError} (${error instanceof Error ? error.message : String(error)})`;
}

function render() {
  document.documentElement.lang = locale;
  document.title = locale === "zh-CN" ? "Reforge Agent 代码习惯审查" : "Reforge Agent Code Habits";
  byId("locale").value = locale;
  document.querySelectorAll("[data-i18n]").forEach(node => {
    node.textContent = copy[locale][node.dataset.i18n];
  });
  byId("scenario-cards").innerHTML = Object.entries(scenarios)
    .map(
      ([id, scenario]) =>
        `<button type="button" class="scenario-card" data-scenario="${id}" aria-pressed="${id === scenarioId}" aria-controls="scenario-detail">`
        + `<span class="habit-label">${escapeHtml(scenario[locale].habit)}</span>`
        + `<strong>${escapeHtml(scenario[locale].title)}</strong>`
        + `<span class="card-summary">${escapeHtml(scenario[locale].chose)}</span>`
        + `<span class="card-action">${escapeHtml(id === scenarioId ? copy[locale].selected : copy[locale].openExample)} <i aria-hidden="true">→</i></span>`
        + `</button>`,
    )
    .join("");
  byId("scenario-detail").hidden = !scenarioId;
  if (scenarioId) {
    void renderDetail();
  }
}

function moveTabFocus(event, container, selector) {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  const tabs = [...container.querySelectorAll(selector)];
  const current = tabs.indexOf(event.target.closest(selector));
  if (current === -1 || !tabs.length) return;
  event.preventDefault();
  const next =
    event.key === "Home"
      ? 0
      : event.key === "End"
        ? tabs.length - 1
        : (current + (event.key === "ArrowRight" ? 1 : -1) + tabs.length) % tabs.length;
  tabs[next].focus();
  tabs[next].click();
}

function bindTabList(id, selector, onSelect) {
  const container = byId(id);
  container.addEventListener("click", event => {
    const button = event.target.closest(selector);
    if (button) onSelect(button);
  });
  container.addEventListener("keydown", event => moveTabFocus(event, container, selector));
}

bindTabList("content-tabs", "[data-tab]", button => {
  activeTab = button.dataset.tab;
  renderTabs();
});
bindTabList("file-tabs", "[data-file]", button => {
  activeFile = button.dataset.file;
  renderCodePanel();
});

byId("result-content").addEventListener("click", event => {
  const button = event.target.closest("[data-evidence-path]");
  if (!button) return;
  document
    .querySelectorAll("[data-evidence-path].is-active")
    .forEach(node => node.classList.remove("is-active"));
  button.classList.add("is-active");
  const path = button.dataset.evidencePath;
  activeTab = currentSources && currentSources.before[path] !== currentSources.after[path] ? "patch" : "source";
  activeFile = path;
  renderTabs();
  const line = Number(button.dataset.evidenceLine);
  const selector = `[data-source-path="${CSS.escape(path)}"]${line ? ` [data-new-line="${line}"]` : ""}`;
  const target = document.querySelector(selector);
  if (target) {
    target.classList.add("evidence-target");
    target.scrollIntoView({ behavior: "smooth", block: "center" });
    setTimeout(() => target.classList.remove("evidence-target"), 1400);
  }
});

async function copySnippet(text) {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below handles restricted contexts and non-HTTPS origins.
  }
  try {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "");
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(textarea);
    return ok;
  } catch {
    return false;
  }
}

document.addEventListener("click", event => {
  const button = event.target.closest("[data-copy-target]");
  if (!button) return;
  const text = byId(button.dataset.copyTarget)?.textContent ?? "";
  if (!text) return;
  void copySnippet(text).then(copied => {
    if (!copied) return;
    button.textContent = copy[locale].copied;
    button.classList.add("is-copied");
    setTimeout(() => {
      button.textContent = copy[locale].copy;
      button.classList.remove("is-copied");
    }, 1500);
  });
});

byId("scenario-cards").addEventListener("click", event => {
  const button = event.target.closest("[data-scenario]");
  if (!button) return;
  scenarioId = button.dataset.scenario;
  activeTab = "patch";
  activeFile = scenarios[scenarioId].entry;
  updateUrl();
  render();
  if (matchMedia("(max-width: 760px)").matches) {
    byId("scenario-detail").scrollIntoView({ behavior: "smooth", block: "start" });
  }
});

byId("locale").addEventListener("change", event => {
  locale = event.target.value;
  try {
    localStorage.setItem(STORAGE_KEY, locale);
  } catch {
    // Visible locale switch still succeeds when local storage is unavailable.
  }
  updateUrl();
  render();
});

render();
