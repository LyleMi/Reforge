<div class="docs-hero">
  <img src="assets/reforge-logo.png" alt="" class="docs-hero-logo">
  <div class="docs-eyebrow">Repository-scale guardrails for agent &amp; human code</div>
  <h1>Catch architectural drift.<br><span>Trust the evidence.</span></h1>
  <p>The patch works and tests pass—yet a coding agent duplicated shared logic, bypassed a boundary, or weakened a check. Reforge catches repository-level drift offline with exact evidence, native Stop hooks, and explicit coverage receipts.</p>
  <div class="docs-actions">
    <a class="primary" href="user-guide.html">Get started</a>
    <a class="secondary" href="integrations.html">Agent &amp; CI integrations <span aria-hidden="true">→</span></a>
    <a class="secondary" href="playground/">Agent-code Playground <span aria-hidden="true">→</span></a>
    <a class="secondary" href="sample/">Example report <span aria-hidden="true">→</span></a>
  </div>
</div>

<div class="quick-command" aria-label="Quick start command">
  <code>reforge check . --staged</code>
</div>

## Design contract

Reforge replaces black-box scores and noisy heuristics with inspectable observations, typed measurements, and explicit coverage boundaries—so engineers and coding agents can verify every finding before changing a line.

<div class="feature-grid">
  <div class="feature-card findings">
    <span class="feature-number">01</span>
    <h3>Catch cross-file drift &amp; anti-gaming</h3>
    <p>Detect duplicated abstractions, boundary bypasses, dependency cycles, config tampering, and weakened or deleted tests across the whole repository.</p>
  </div>
  <div class="feature-card evidence">
    <span class="feature-number">02</span>
    <h3>Inspect exact evidence first</h3>
    <p>Every Issue links to rule ID, source locations, measurements, and ordered Dataflow witnesses when applicable—never an opaque score.</p>
  </div>
  <div class="feature-card coverage">
    <span class="feature-number">03</span>
    <h3>Trust explicit coverage receipts</h3>
    <p>Partial and unsupported surfaces and stale suppressions are declared up front—zero findings never hides unobserved files, languages, or rules.</p>
  </div>
</div>

## Core workflows &amp; ecosystem

<div class="analysis-grid">
  <div class="analysis-card">
    <div class="analysis-label">Guardrails</div>
    <h3>Diff checks, hooks &amp; maps</h3>
    <p>Run <code>reforge check</code> on staged edits or PR diffs, enforce turn checks via native <code>reforge hook stop</code>, and export truth tables with <code>reforge map</code>.</p>
    <a href="agent-workflows.html">Diff checks &amp; guardrails →</a>
  </div>
  <div class="analysis-card">
    <div class="analysis-label">Codebase</div>
    <h3>Structure, duplication &amp; drift</h3>
    <p>Analyze responsibilities, duplicated implementations, dependency tangles, vocabulary drift, and architecture contracts across one shared index.</p>
    <a href="analyses.html">Codebase analysis →</a>
  </div>
  <div class="analysis-card">
    <div class="analysis-label">Dataflow</div>
    <h3>Exact value-path checks</h3>
    <p>Opt-in Flow IR analysis for adapter boundary bypasses (local and external sinks), relay chains, and fan-out with ordered witnesses and honest partial-coverage receipts.</p>
    <a href="dataflow.html">Dataflow analysis →</a>
  </div>
  <div class="analysis-card">
    <div class="analysis-label">Integrations</div>
    <h3>Coding agents &amp; GitHub Actions</h3>
    <p>Plug into Antigravity (<code>agy</code>), Claude Code, OpenAI Codex, DeepSeek Harness (<code>dsh</code>), and GitHub Actions with verified offline binaries and native <code>reforge summary</code>.</p>
    <a href="integrations.html">Agent &amp; CI integrations →</a>
  </div>
</div>

## Evidence you can audit, not scores

Findings are evidence-backed review prompts—no health score, severity theater, or unverified defect claims. Reforge runs locally with zero uploads, exports terminal/HTML/JSON/SARIF reports (Schema 28), supports baseline diffing, `rules.enforce` on stable core rules, and `--gate-rule` acceptance gates in CI, and pairs cleanly with AST-based [comment cleanup](comments.md).

<div class="next-links">
  <a href="user-guide.html"><strong>Install &amp; run</strong><span>CLI setup, check/map/hook/summary/comments, baselines, and gates</span></a>
  <a href="integrations.html"><strong>Agent &amp; CI integrations</strong><span>Antigravity, Claude Code, Codex, DeepSeek Harness, and GitHub Actions</span></a>
  <a href="rule-cards.html"><strong>Rule reference</strong><span>All 43 rules, stable vs. preview maturity, capabilities, and legitimate exceptions</span></a>
</div>
