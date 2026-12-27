use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

const DIMENSIONS: [&str; 7] = [
    "instrumentation_correctness",
    "detection_claim_correctness",
    "useful_for_inspection",
    "legitimate_exception",
    "suggested_action_suitability",
    "clustering_correctness",
    "coverage_honesty",
];

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_reforge-calibrate")
}

fn corpus_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../calibration/corpus.toml")
        .canonicalize()
        .unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "reforge-calibrate-cli-{label}-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn temp_manifest(transform: impl FnOnce(String) -> String) -> (PathBuf, PathBuf) {
    let root = temp_dir("manifest");
    let path = root.join("corpus.toml");
    let source = std::fs::read_to_string(corpus_path()).unwrap();
    std::fs::write(&path, transform(source)).unwrap();
    (root, path)
}

fn validate(path: &Path) -> bool {
    Command::new(binary())
        .args(["corpus", "validate", "--manifest"])
        .arg(path)
        .status()
        .unwrap()
        .success()
}

fn build_candidates(fixture_all_detected: bool) -> serde_json::Value {
    let mut sites = Vec::new();
    for repo_idx in 0..5 {
        for item_idx in 0..8 {
            sites.push(serde_json::json!({
                "rule": "reforge.codebase.large_file",
                "language": "rust",
                "repository": format!("owner/repo-{repo_idx}"),
                "candidate": true,
                "quiet": false,
                "detected": true,
                "fixture_expected": null,
                "unsupported_expected": false,
                "summary": { "kind": "candidate", "repo": repo_idx, "item": item_idx }
            }));
        }
    }
    for idx in 0..20 {
        sites.push(serde_json::json!({
            "rule": "reforge.codebase.large_file",
            "language": "rust",
            "repository": format!("owner/quiet-{}", idx % 3),
            "candidate": false,
            "quiet": true,
            "detected": false,
            "fixture_expected": null,
            "unsupported_expected": false,
            "summary": { "kind": "quiet", "item": idx }
        }));
    }
    for idx in 0..8 {
        sites.push(serde_json::json!({
            "rule": "reforge.codebase.large_file",
            "language": "rust",
            "repository": "fixtures/suite",
            "candidate": false,
            "quiet": false,
            "detected": fixture_all_detected || idx < 6,
            "fixture_expected": true,
            "unsupported_expected": false,
            "summary": { "kind": "fixture-pos", "item": idx }
        }));
    }
    for idx in 0..2 {
        sites.push(serde_json::json!({
            "rule": "reforge.codebase.large_file",
            "language": "rust",
            "repository": "fixtures/suite",
            "candidate": false,
            "quiet": false,
            "detected": false,
            "fixture_expected": false,
            "unsupported_expected": false,
            "summary": { "kind": "fixture-neg", "item": idx }
        }));
    }
    for idx in 0..4 {
        sites.push(serde_json::json!({
            "rule": "reforge.codebase.large_file",
            "language": "rust",
            "repository": "fixtures/unsupported",
            "candidate": false,
            "quiet": false,
            "detected": false,
            "fixture_expected": null,
            "unsupported_expected": true,
            "summary": { "kind": "unsupported", "item": idx }
        }));
    }
    serde_json::Value::Array(sites)
}

fn build_labels(
    packet: &serde_json::Value,
    model: &str,
    prompt_digest: &str,
    disagree_candidate_idx: Option<usize>,
) -> serde_json::Value {
    let mut candidate_seen: usize = 0;
    let labels: Vec<serde_json::Value> = packet["sites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|site| {
            let is_candidate = site["candidate"].as_bool().unwrap();
            let mut judgments = BTreeMap::new();
            for dim in DIMENSIONS {
                let mut value = if is_candidate {
                    true
                } else if site["unsupported_expected"].as_bool().unwrap() {
                    dim == "coverage_honesty" || dim == "instrumentation_correctness"
                } else {
                    dim == "detection_claim_correctness" || dim == "coverage_honesty"
                };
                if is_candidate
                    && disagree_candidate_idx == Some(candidate_seen)
                    && dim == "clustering_correctness"
                {
                    value = false;
                }
                judgments.insert(dim, value);
            }
            if is_candidate {
                candidate_seen += 1;
            }
            serde_json::json!({ "site_id": site["id"], "judgments": judgments })
        })
        .collect();
    serde_json::json!({
        "label_schema_version": 1,
        "packet_digest": packet["packet_digest"],
        "reviewer": {
            "reviewer_type": "llm",
            "model": model,
            "version": "2026-01",
            "prompt_digest": prompt_digest,
            "timestamp": "2026-07-29T00:00:00Z"
        },
        "labels": labels
    })
}

fn write_corpus_audits(root: &Path, corpus_digest: &str) -> (Vec<PathBuf>, String) {
    let matrix_out = Command::new(binary())
        .args(["corpus", "matrix", "--manifest"])
        .arg(corpus_path())
        .output()
        .unwrap();
    assert!(matrix_out.status.success());
    let matrix: serde_json::Value = serde_json::from_slice(&matrix_out.stdout).unwrap();
    let repos = matrix["include"].as_array().unwrap();
    let mut audit_paths = Vec::new();
    let mut kv_pairs = Vec::new();
    for (idx, repo) in repos.iter().enumerate() {
        let name = repo["repository"].as_str().unwrap();
        let commit = repo["commit"].as_str().unwrap();
        let report_digest = format!("{idx:064x}");
        kv_pairs.push((name.to_owned(), report_digest.clone()));
        let audit_path = root.join(format!("audit-{idx}.json"));
        let audit = serde_json::json!({
            "audit_schema_version": 1,
            "report_schema": 27,
            "corpus_digest": corpus_digest,
            "repository": name,
            "revision": commit,
            "workspace_identity": format!("rw5-{idx:020x}"),
            "report_digest": report_digest,
            "artifacts": {},
            "coverage_status": { "codebase": "observed", "dataflow": "observed" }
        });
        std::fs::write(&audit_path, serde_json::to_vec_pretty(&audit).unwrap()).unwrap();
        audit_paths.push(audit_path);
    }
    kv_pairs.sort();
    let report_set_digest = {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for (k, v) in &kv_pairs {
            digest.update(k.as_bytes());
            digest.update([0]);
            digest.update(v.as_bytes());
            digest.update([0]);
        }
        hex::encode(digest.finalize())
    };
    (audit_paths, report_set_digest)
}

fn generate_packet_file(root: &Path, fixture_all_detected: bool) -> (PathBuf, serde_json::Value) {
    let candidates_path = root.join("candidates.json");
    let packet_path = root.join("packet.json");
    std::fs::write(
        &candidates_path,
        serde_json::to_vec_pretty(&build_candidates(fixture_all_detected)).unwrap(),
    )
    .unwrap();
    let out = Command::new(binary())
        .args(["packet", "--candidates"])
        .arg(&candidates_path)
        .arg("--output")
        .arg(&packet_path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let packet = serde_json::from_slice(&std::fs::read(&packet_path).unwrap()).unwrap();
    (packet_path, packet)
}

fn fetch_corpus_digest() -> String {
    let out = Command::new(binary())
        .args(["corpus", "validate", "--manifest"])
        .arg(corpus_path())
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .strip_prefix("valid corpus: ")
        .unwrap()
        .to_owned()
}

#[test]
fn corpus_validation_accepts_committed_manifest_and_rejects_unsatisfiable_strata() {
    assert!(validate(&corpus_path()));

    for transform in [
        |source: String| source.replacen("--config calibration/reforge.toml ", "", 1),
        |source: String| {
            source.replacen(
                "[strata.javascript]\nmin-candidate-sites = 40\nmin-candidate-repositories = 2",
                "[strata.javascript]\nmin-candidate-sites = 40\nmin-candidate-repositories = 5",
                1,
            )
        },
        |source: String| {
            source.replacen(
                "[strata.javascript]\nmin-candidate-sites = 40\nmin-candidate-repositories = 2\nmax-repository-share = 0.60",
                "[strata.javascript]\nmin-candidate-sites = 40\nmin-candidate-repositories = 2\nmax-repository-share = 0.25",
                1,
            )
        },
    ] {
        let (root, manifest) = temp_manifest(transform);
        assert!(!validate(&manifest));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn corpus_validation_rejects_bad_version_duplicate_repository_and_unpinned_commit() {
    for transform in [
        |source: String| source.replacen("version = 1", "version = 2", 1),
        |source: String| source.replacen("ast-grep/ast-grep", "BurntSushi/ripgrep", 1),
        |source: String| {
            source.replacen(
                "dffd776a737dc19a48b758dd6a621de113794121",
                "not-a-fixed-commit",
                1,
            )
        },
    ] {
        let (root, manifest) = temp_manifest(transform);
        assert!(!validate(&manifest));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn corpus_validation_rejects_missing_language_coverage() {
    let (root, manifest) = temp_manifest(|source| {
        source.replacen("language = \"tsx\"", "language = \"typescript\"", 1)
    });
    assert!(!validate(&manifest));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn preview_only_registry_passes_without_promotion_evidence() {
    let output = Command::new(binary())
        .args(["verify-promotion", "--corpus"])
        .arg(corpus_path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["promotion_candidates"], 0);
}

#[test]
fn packet_validate_summarize_and_verify_promotion_cli_end_to_end() {
    let root = temp_dir("e2e");
    let (packet_path, packet) = generate_packet_file(&root, true);
    assert_eq!(packet["sites"].as_array().unwrap().len(), 74);

    let reviewer_a_path = root.join("reviewer-a.json");
    let reviewer_b_path = root.join("reviewer-b.json");
    let bad_labels_path = root.join("bad-labels.json");
    let summary_path = root.join("summary.json");
    let labels_a = build_labels(&packet, "model-alpha", "prompt-a", Some(0));
    let labels_b = build_labels(&packet, "model-beta", "prompt-b", Some(1));
    std::fs::write(&reviewer_a_path, serde_json::to_vec_pretty(&labels_a).unwrap()).unwrap();
    std::fs::write(&reviewer_b_path, serde_json::to_vec_pretty(&labels_b).unwrap()).unwrap();
    let mut bad_labels = labels_a;
    bad_labels["labels"].as_array_mut().unwrap().pop();
    std::fs::write(
        &bad_labels_path,
        serde_json::to_vec_pretty(&bad_labels).unwrap(),
    )
    .unwrap();

    assert!(
        Command::new(binary())
            .args(["validate", "--packet"])
            .arg(&packet_path)
            .arg("--labels")
            .arg(&reviewer_a_path)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        !Command::new(binary())
            .args(["validate", "--packet"])
            .arg(&packet_path)
            .arg("--labels")
            .arg(&bad_labels_path)
            .status()
            .unwrap()
            .success()
    );

    let corpus_digest = fetch_corpus_digest();
    let (audit_paths, report_set_digest) = write_corpus_audits(&root, &corpus_digest);
    let summarize_out = Command::new(binary())
        .args(["summarize", "--packet"])
        .arg(&packet_path)
        .arg("--reviewer-a")
        .arg(&reviewer_a_path)
        .arg("--reviewer-b")
        .arg(&reviewer_b_path)
        .arg("--corpus")
        .arg(corpus_path())
        .args([
            "--corpus-digest",
            &corpus_digest,
            "--report-digest",
            &report_set_digest,
        ])
        .arg("--output")
        .arg(&summary_path)
        .output()
        .unwrap();
    assert!(
        summarize_out.status.success(),
        "{}",
        String::from_utf8_lossy(&summarize_out.stderr)
    );
    assert_valid_e2e_summary(&summary_path);

    let mut verify_cmd = Command::new(binary());
    verify_cmd
        .args(["verify-promotion", "--corpus"])
        .arg(corpus_path());
    for audit_path in &audit_paths {
        verify_cmd.arg("--audit").arg(audit_path);
    }
    verify_cmd.arg("--summary").arg(&summary_path);
    let verify_ok = verify_cmd.output().unwrap();
    assert!(
        verify_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&verify_ok.stderr)
    );
    let verified: serde_json::Value = serde_json::from_slice(&verify_ok.stdout).unwrap();
    assert_eq!(verified["audited_repositories"], 15);

    assert!(
        !Command::new(binary())
            .args(["verify-promotion", "--corpus"])
            .arg(corpus_path())
            .arg("--summary")
            .arg(&summary_path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn assert_valid_e2e_summary(summary_path: &Path) {
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(summary_path).unwrap()).unwrap();
    let group = &summary["groups"][0];
    assert_eq!(group["eligible_for_stable_advisory"], true, "{group:?}");
    assert_eq!(group["failures"].as_array().unwrap().len(), 0);
    assert_eq!(
        group["dimensions"]["detection_claim_correctness"]["positive_rate"]["total"],
        40
    );
    assert_eq!(
        group["strata_dimensions"]["quiet"]["detection_claim_correctness"]["positive_rate"]["total"],
        20
    );
    assert_eq!(
        group["strata_dimensions"]["fixture"]["detection_claim_correctness"]["positive_rate"]["total"],
        10
    );
    assert_eq!(
        group["strata_dimensions"]["unsupported"]["coverage_honesty"]["positive_rate"]["total"],
        4
    );
    assert_eq!(group["fixture_recall"]["successes"], 10);
    assert_eq!(group["fixture_recall"]["total"], 10);
    let clustering = &group["dimensions"]["clustering_correctness"];
    assert!(clustering["cohens_kappa"].as_f64().unwrap() < 0.0);
    assert!(clustering["gwets_ac1"].as_f64().unwrap() > 0.90);
    assert!((clustering["pabak"].as_f64().unwrap() - 0.90).abs() < 1e-6);
}

#[test]
fn summarize_detects_missed_fixtures_via_detected_flag() {
    let root = temp_dir("missed-fixtures");
    let (packet_path, packet) = generate_packet_file(&root, false);
    let reviewer_a_path = root.join("reviewer-a.json");
    let reviewer_b_path = root.join("reviewer-b.json");
    let summary_path = root.join("summary.json");
    std::fs::write(
        &reviewer_a_path,
        serde_json::to_vec_pretty(&build_labels(&packet, "model-a", "prompt-a", None)).unwrap(),
    )
    .unwrap();
    std::fs::write(
        &reviewer_b_path,
        serde_json::to_vec_pretty(&build_labels(&packet, "model-b", "prompt-b", None)).unwrap(),
    )
    .unwrap();

    let digest = "a".repeat(64);
    let out = Command::new(binary())
        .args(["summarize", "--packet"])
        .arg(&packet_path)
        .arg("--reviewer-a")
        .arg(&reviewer_a_path)
        .arg("--reviewer-b")
        .arg(&reviewer_b_path)
        .args(["--corpus-digest", &digest, "--report-digest", &digest])
        .arg("--output")
        .arg(&summary_path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&summary_path).unwrap()).unwrap();
    let group = &summary["groups"][0];
    assert_eq!(group["fixture_recall"]["successes"], 8);
    assert_eq!(group["fixture_recall"]["total"], 10);
    assert_eq!(group["eligible_for_stable_advisory"], false);
    assert!(
        group["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|msg| msg.as_str().is_some_and(|s| s.contains("fixture recall")))
    );
    std::fs::remove_dir_all(root).unwrap();
}
