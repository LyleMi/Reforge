pub(crate) mod agent_signals;
pub(crate) mod concepts;
pub(crate) mod data_flow;
pub(crate) mod dependency_graph;
pub(crate) mod drift;
pub(crate) mod duplicate_files;
pub(crate) mod facts;
pub(crate) mod manifest;
pub(crate) mod similarity;
pub(crate) mod structure;
pub(crate) mod unused_functions;

#[cfg(test)]
mod repository_contract_tests {
    use std::fs;
    use std::path::Path;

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
            assert!(
                lowered.contains(topic),
                "user guide must cover {topic}"
            );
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
            for term in ["Codebase", "Dataflow", "detector", "report"] {
                assert!(architecture.contains(&term.to_ascii_lowercase()));
            }
        }
    }
}
