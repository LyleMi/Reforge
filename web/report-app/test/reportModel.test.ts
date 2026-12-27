import { describe, expect, it } from "vitest";
import { normalizeLocale, resolveLocale, translatedLabel } from "../src/locale";
import {
  EMPTY_FILTERS,
  filterAndSortIssues,
  indexIssues,
  subjectLabel,
  validateReport,
} from "../src/reportModel";
import type { Issue, Report } from "../src/reportTypes";

const report = (overrides: Partial<Report> = {}): Report => ({
  schema_version: 28,
  producer: { name: "reforge.analyze", version: "test" },
  target: { root: "/work", workspace_identity: "rw5-test" },
  provenance: { identity_scheme: "reforge-identity-v7", scope_digest: "scope", analyses: {}, rules: {} },
  summary: { issue_count: 0, evidence_count: 0, scanned_files: 2 },
  suppression: { evidence_count: 0, by_rule: {} },
  coverage: { codebase: { status: "observed", scanned_files: 2 } },
  issues: [],
  ...overrides,
});

const sampleIssue = (overrides: Partial<Issue> = {}): Issue => ({
  id: "ri7-sample",
  kind: "advisory",
  content_fingerprint: "rc7-sample",
  analysis: "codebase",
  family: "reforge.codebase.responsibility_decomposition",
  subject: { kind: "file", entity: { key: "file:src/lib.rs", path: "src/lib.rs" } },
  title: "Large file",
  guidance: "Split responsibilities into focused modules.",
  evidence: [{
    id: "re7-sample",
    rule: "reforge.codebase.large_file",
    message: "file exceeds threshold",
    locations: [{ path: "src/lib.rs", line: 1 }],
    measurements: [{ name: "file.loc", value: 700, threshold: 600, unit: "lines" }],
  }],
  ...overrides,
});

describe("report locale", () => {
  it("normalizes supported Chinese and English locale forms", () => {
    expect(normalizeLocale("zh")).toBe("zh-CN");
    expect(normalizeLocale("zh-CN")).toBe("zh-CN");
    expect(normalizeLocale("zh-Hans-SG")).toBe("zh-CN");
    expect(normalizeLocale("en-US")).toBe("en");
    expect(normalizeLocale("fr")).toBeUndefined();
  });

  it("uses query, storage, browser, then English priority", () => {
    expect(resolveLocale({ search: "?lang=en", stored: "zh-CN", browserLanguages: ["zh"] })).toBe("en");
    expect(resolveLocale({ search: "", stored: "zh", browserLanguages: ["en-US"] })).toBe("zh-CN");
    expect(resolveLocale({ search: "", stored: null, browserLanguages: ["fr-FR", "zh-CN"] })).toBe("zh-CN");
    expect(resolveLocale({ search: "", stored: null, browserLanguages: ["fr-FR"] })).toBe("en");
  });

  it("falls back to the existing English formatter for unknown labels", () => {
    expect(translatedLabel("zh-CN", "future_status")).toBe("Future Status");
  });
});

describe("schema 28 report model", () => {
  it("accepts compact schema 28 and rejects old, incomplete, or transitional reports", () => {
    expect(validateReport(report()).schema_version).toBe(28);
    expect(() => validateReport({ schema_version: 27 })).toThrow(/requires schema 28/);
    expect(() => validateReport({ ...report(), extensions: {} })).toThrow(/must not contain extensions/);
    expect(() => validateReport({ ...report(), summary: undefined })).toThrow(/envelope is incomplete/);
    expect(() => validateReport({ ...report(), suppression: undefined })).toThrow(/envelope is incomplete/);
    expect(() => validateReport({
      ...report(),
      suppression: { evidence_count: 0, by_rule: {}, unused_config_suppressions: [123 as unknown as string] },
    })).toThrow(/envelope is incomplete/);
    expect(validateReport({
      ...report(),
      suppression: { evidence_count: 0, by_rule: {}, unused_config_suppressions: ["reforge.codebase.large_file @ src/old.rs"] },
    }).suppression.unused_config_suppressions).toEqual(["reforge.codebase.large_file @ src/old.rs"]);
  });

  it("renders canonical subjects in English and Chinese", () => {
    expect(subjectLabel({ kind: "repository" }, "en")).toBe("repository");
    expect(subjectLabel({ kind: "repository" }, "zh-CN")).toBe("仓库");
    expect(subjectLabel({ kind: "symbol", entity: { key: "rust:function:run", path: "src/lib.rs", symbol: "run" } })).toBe("run in src/lib.rs");
    expect(subjectLabel({ kind: "symbol", entity: { key: "rust:function:run", path: "src/lib.rs", symbol: "run" } }, "zh-CN")).toBe("src/lib.rs 中的 run");
    expect(subjectLabel({ kind: "group", members: [{ key: "a", path: "a" }, { key: "b", path: "b" }] })).toBe("2 related items");
    expect(subjectLabel({ kind: "group", members: [{ key: "a", path: "a" }, { key: "b", path: "b" }] }, "zh-CN")).toBe("2 个相关项");
  });

  it("rejects non-numeric and non-finite measurements", () => {
    const invalid = report({
      issues: [sampleIssue({
        evidence: [{
          id: "re7-test",
          rule: "reforge.codebase.large_file",
          message: "large",
          measurements: [{ name: "file.loc", value: "700" as unknown as number, unit: "lines" }],
        }],
      })],
    });
    expect(() => validateReport(invalid)).toThrow(/JSON numbers/);

    const infinite = report({
      issues: [sampleIssue({
        evidence: [{
          id: "re7-inf",
          rule: "reforge.codebase.large_file",
          message: "large",
          measurements: [{ name: "file.loc", value: Number.POSITIVE_INFINITY, unit: "lines" }],
        }],
      })],
    });
    expect(() => validateReport(infinite)).toThrow(/JSON numbers/);
  });

  it("indexes, filters, and sorts issues without matching raw JSON keys", () => {
    const policy = sampleIssue({
      id: "ri7-policy",
      kind: "policy",
      title: "Boundary bypass",
      evidence: [{ id: "re7-p", rule: "reforge.codebase.architecture_contract", message: "forbids direct db import" }],
    });
    const newAdvisory = sampleIssue({ id: "ri7-new", title: "Long function" });
    const unchangedAdvisory = sampleIssue({ id: "ri7-old", title: "Repeated literal" });
    const full = report({
      coverage: {
        codebase: {
          status: "observed",
          scanned_files: 3,
          rules: {
            "reforge.codebase.architecture_contract": { status: "observed", maturity: "stable", enabled_source: "enforce" },
            "reforge.codebase.large_file": { status: "observed", maturity: "preview", enabled_source: "enable" },
          },
        },
      },
      issues: [unchangedAdvisory, newAdvisory, policy],
      baseline_comparison: {
        issues: {
          "ri7-policy": { state: "unchanged" },
          "ri7-new": { state: "new" },
          "ri7-old": { state: "unchanged" },
        },
      },
    });

    const indexed = indexIssues(full);
    const ordered = filterAndSortIssues(indexed, EMPTY_FILTERS, "en");
    expect(ordered.map(item => item.issue.id)).toEqual(["ri7-policy", "ri7-new", "ri7-old"]);

    expect(filterAndSortIssues(indexed, { ...EMPTY_FILTERS, query: "content_fingerprint" }, "en")).toEqual([]);
    expect(filterAndSortIssues(indexed, { ...EMPTY_FILTERS, query: "direct db" }, "en").map(item => item.issue.id)).toEqual(["ri7-policy"]);
    expect(filterAndSortIssues(indexed, { ...EMPTY_FILTERS, maturity: "stable" }, "en").map(item => item.issue.id)).toEqual(["ri7-policy"]);
    expect(filterAndSortIssues(indexed, { ...EMPTY_FILTERS, baseline: "new" }, "en").map(item => item.issue.id)).toEqual(["ri7-new"]);
  });

  it("validates flow witnesses and handles malformed witnesses defensively during indexing", () => {
    const validWitness = {
      source: { path: "src/route.ts", symbol: "searchUser", language: "typescript", line: 12 },
      sink: { path: "src/db.ts", symbol: "queryUser", language: "typescript", line: 4 },
      ordered_steps: [
        { path: "src/route.ts", symbol: "searchUser", line: 15, operation: "call", resolution: "exact" as const },
      ],
      function_hops: 1,
      module_hops: 1,
      resolution: "exact" as const,
    };
    const validReport = report({
      coverage: {
        dataflow: { status: "observed", scanned_files: 2 },
      },
      issues: [sampleIssue({
        id: "ri7-flow",
        analysis: "dataflow",
        evidence: [{
          id: "re7-flow",
          rule: "reforge.dataflow.adapter_flow_bypass",
          message: "bypasses adapter",
          witness: validWitness,
        }],
      })],
    });
    expect(validateReport(validReport).issues).toHaveLength(1);
    const indexedValid = indexIssues(validReport);
    expect(filterAndSortIssues(indexedValid, { ...EMPTY_FILTERS, query: "src/route.ts" }, "en")).toHaveLength(1);
    expect(filterAndSortIssues(indexedValid, { ...EMPTY_FILTERS, query: "exact" }, "en")).toHaveLength(1);

    const malformedReport = report({
      coverage: { dataflow: { status: "observed", scanned_files: 2 } },
      issues: [sampleIssue({
        id: "ri7-bad-witness",
        analysis: "dataflow",
        evidence: [{
          id: "re7-bad",
          rule: "reforge.dataflow.adapter_flow_bypass",
          message: "malformed",
          witness: { source: null, sink: undefined, ordered_steps: "bad" } as unknown as typeof validWitness,
        }],
      })],
    });
    expect(() => validateReport(malformedReport)).toThrow(/malformed flow witness/);
    expect(() => indexIssues(malformedReport)).not.toThrow();

    const missingLanguageReport = report({
      coverage: { dataflow: { status: "observed", scanned_files: 2 } },
      issues: [sampleIssue({
        id: "ri7-missing-lang",
        analysis: "dataflow",
        evidence: [{
          id: "re7-missing-lang",
          rule: "reforge.dataflow.adapter_flow_bypass",
          message: "missing endpoint language",
          witness: {
            ...validWitness,
            source: { path: "src/route.ts", symbol: "searchUser", line: 12 } as unknown as typeof validWitness.source,
          },
        }],
      })],
    });
    expect(() => validateReport(missingLanguageReport)).toThrow(/malformed flow witness/);
  });

  it("indexes and filters unknown issue maturity cleanly", () => {
    const unknownReport = report({
      coverage: {
        codebase: { status: "observed", scanned_files: 1, rules: {} },
      },
      issues: [sampleIssue({ id: "ri7-unknown" })],
    });
    const indexed = indexIssues(unknownReport);
    expect(indexed[0].maturity).toBe("unknown");
    expect(
      filterAndSortIssues(indexed, { ...EMPTY_FILTERS, maturity: "unknown" }, "en").map(item => item.issue.id),
    ).toEqual(["ri7-unknown"]);
    expect(translatedLabel("zh-CN", "unknown")).toBe("未知");
  });
});
