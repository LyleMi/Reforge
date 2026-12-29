use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use reforge_engine::api::{Analysis, Config, rules};

fn monorepo_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    (root.join("Cargo.toml").is_file() && root.join("docs/SUMMARY.md").is_file()).then_some(root)
}

fn read_monorepo_doc(name: &str) -> Option<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs")
        .join(name);
    if !path.is_file() {
        return None;
    }
    Some(
        fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display())),
    )
}

#[test]
fn user_guide_covers_the_public_operating_contract() {
    let Some(user_guide) = read_monorepo_doc("user-guide.md") else {
        return;
    };
    let lowered = user_guide.to_ascii_lowercase();
    for topic in ["install", "analyze", "output", "troubleshoot"] {
        assert!(lowered.contains(topic), "user guide must cover {topic}");
    }
}

#[test]
fn report_documentation_tracks_schema_fields() {
    let Some(report_schema) = read_monorepo_doc("report-schema.md") else {
        return;
    };
    for field in [
        "schema_version",
        "provenance",
        "content_fingerprint",
        "baseline_comparison",
        "advisory",
        "policy",
    ] {
        assert!(
            report_schema.contains(field),
            "report schema documentation must cover {field}"
        );
    }
}

#[test]
fn metrics_and_architecture_contracts_are_present() {
    if let Some(metrics_doc) = read_monorepo_doc("metrics-model.md") {
        let metrics = metrics_doc.to_ascii_lowercase();
        for term in ["Evidence", "Issue", "Coverage"] {
            assert!(metrics.contains(&term.to_ascii_lowercase()));
        }
    }
    if let Some(architecture_doc) = read_monorepo_doc("architecture.md") {
        let architecture = architecture_doc.to_ascii_lowercase();
        for term in ["Codebase", "detector", "report"] {
            assert!(architecture.contains(&term.to_ascii_lowercase()));
        }
    }
}

#[test]
fn example_configs_validate_and_docs_stay_synced_with_live_rules_and_links() {
    let Some(root) = monorepo_root() else {
        return;
    };
    let example_cfg = fs::read_to_string(root.join("examples/repository-gate/reforge.toml"))
        .expect("example reforge.toml must exist");
    Config::parse_toml(&example_cfg).expect("examples/repository-gate/reforge.toml must be valid");

    let live_rules: BTreeSet<String> = rules(&BTreeSet::from([Analysis::Codebase]))
        .into_iter()
        .map(|entry| entry.rule)
        .collect();
    let rule_cards = read_monorepo_doc("rule-cards.md").expect("docs/rule-cards.md must exist");
    for rule in &live_rules {
        assert!(
            rule_cards.contains(rule),
            "docs/rule-cards.md missing live rule `{rule}`"
        );
    }
    for token in rule_cards.split('`') {
        if token.starts_with("reforge.codebase.") && !token.contains('*') {
            assert!(
                live_rules.contains(token),
                "docs/rule-cards.md documents removed rule `{token}`"
            );
        }
    }

    let mut markdown_files = vec![root.join("README.md")];
    for entry in fs::read_dir(root.join("docs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "md") {
            markdown_files.push(path);
        }
    }

    let forbidden = [
        "reforge map",
        "reforge comments",
        "--output html",
        "extended-comments",
        "web/report-app",
        "scripts/install.ps1",
        "scripts/install-agent-workflow.ps1",
    ];

    for md_path in &markdown_files {
        let content = fs::read_to_string(md_path).unwrap();
        for stale in forbidden {
            assert!(
                !content.contains(stale),
                "{} still references removed feature `{stale}`",
                md_path.display()
            );
        }
        verify_relative_markdown_links(md_path, &content);
    }
}

fn verify_relative_markdown_links(md_path: &Path, content: &str) {
    let base_dir = md_path.parent().unwrap();
    let mut rest = content;
    while let Some(start) = rest.find("](") {
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            break;
        };
        let raw_target = after[..end].trim();
        rest = &after[end + 1..];
        if raw_target.is_empty()
            || raw_target.starts_with("http://")
            || raw_target.starts_with("https://")
            || raw_target.starts_with('#')
            || raw_target.starts_with("mailto:")
        {
            continue;
        }
        let target_file = raw_target.split('#').next().unwrap_or("");
        if !target_file.ends_with(".md") {
            continue;
        }
        assert!(
            base_dir.join(target_file).is_file(),
            "{} links to missing markdown file `{raw_target}`",
            md_path.display()
        );
    }
}

#[test]
fn missing_monorepo_doc_returns_none() {
    assert!(read_monorepo_doc("nonexistent-contract-doc.md").is_none());
}
