<div class="docs-hero">
  <img src="assets/reforge-logo.png" alt="" class="docs-hero-logo">
  <div class="docs-eyebrow">Structural analysis for real codebases</div>
  <h1>See what deserves a refactor.<br><span>See the evidence first.</span></h1>
  <p>Local static analysis that pairs every structural finding with exact evidence and explicit coverage receipts.</p>
  <div class="docs-actions">
    <a class="primary" href="user-guide.html">Get started</a>
    <a class="secondary" href="playground/">Agent-code Playground <span aria-hidden="true">→</span></a>
    <a class="secondary" href="sample/">Example report <span aria-hidden="true">→</span></a>
  </div>
</div>

<div class="quick-command" aria-label="Quick start command">
  <code>reforge analyze . --output html --output-file reforge-report.html</code>
</div>

## Design contract

Reforge replaces opaque quality scores with inspectable observations, typed measurements, and explicit coverage boundaries.

<div class="feature-grid">
  <div class="feature-card findings">
    <span class="feature-number">01</span>
    <h3>Surface structural pressure</h3>
    <p>Detect duplication, oversized units, dependency cycles/hubs, naming drift, and boundary bypasses.</p>
  </div>
  <div class="feature-card evidence">
    <span class="feature-number">02</span>
    <h3>Inspect exact evidence</h3>
    <p>Every Issue links to rule ID, source locations, measurements, and ordered Dataflow witnesses when applicable.</p>
  </div>
  <div class="feature-card coverage">
    <span class="feature-number">03</span>
    <h3>Expose coverage limits</h3>
    <p>Partial and unsupported surfaces are reported explicitly—zero findings never implies unobserved coverage.</p>
  </div>
</div>

## Codebase analysis scope

<div class="analysis-grid">
  <div class="analysis-card">
    <div class="analysis-label">Structure</div>
    <h3>Responsibilities</h3>
    <p>Oversized files, functions, types, public surfaces, and directories.</p>
  </div>
  <div class="analysis-card">
    <div class="analysis-label">Patterns</div>
    <h3>Duplication &amp; drift</h3>
    <p>Similar functions, overlapping type shapes, generic buckets, naming drift, and dependency tangles.</p>
  </div>
</div>

<p class="section-action"><a href="analyses.html">Codebase analysis details →</a></p>

## Local review, not scoring

Findings are advisory review prompts—no health score, severity, priority, or defect prediction. Reforge runs offline with zero telemetry, exports terminal/HTML/JSON/YAML/SARIF reports, supports baseline diffing in CI, and offers opt-in [Dataflow analysis](dataflow.md) for exact value-path checks.

<div class="next-links">
  <a href="user-guide.html"><strong>Install &amp; run</strong><span>CLI workflow, check/map, baselines, and gates</span></a>
  <a href="agent-workflows.html"><strong>Diff checks &amp; guards</strong><span>Pre-commit checks, anti-gaming guards, and workflow state</span></a>
  <a href="rule-cards.html"><strong>Rule reference</strong><span>Claims, capabilities, and legitimate exceptions</span></a>
</div>
