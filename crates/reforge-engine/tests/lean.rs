use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use reforge_engine::api::map::{MapOptions, build_map, render_markdown};
use reforge_engine::api::{AnalyzeOptions, Config, analyze};
use reforge_schema::{ANALYSIS_CODEBASE, CoverageStatus};

fn temp_lean_workspace(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "reforge-lean-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn analyzes_lean_workspace_end_to_end_with_contracts_map_and_lake_exclusion() {
    let root = temp_lean_workspace("e2e");
    fs::create_dir_all(root.join("MyPkg/Core")).unwrap();
    fs::create_dir_all(root.join("MyPkg/Ui")).unwrap();
    fs::create_dir_all(root.join(".lake/packages/dep")).unwrap();

    fs::write(
        root.join("MyPkg/Core/Model.lean"),
        "import MyPkg.Ui.View\n\nstructure Item where\n  id : Nat\n  label : String\n",
    )
    .unwrap();
    fs::write(
        root.join("MyPkg/Ui/View.lean"),
        "def render (name : String) : String := s!\"hello {name}\"\n",
    )
    .unwrap();
    fs::write(
        root.join(".lake/packages/dep/External.lean"),
        "def ignoredDep := 42\n",
    )
    .unwrap();
    fs::write(
        root.join("reforge.toml"),
        r#"version = 2

[analysis]
enabled = ["codebase"]

[rules]
profile = "full"

[[architecture.layers]]
name = "core-no-ui"
from = ["MyPkg/Core/**"]
forbid-import = ["MyPkg.Ui"]
"#,
    )
    .unwrap();

    let config =
        Config::parse_toml(&fs::read_to_string(root.join("reforge.toml")).unwrap()).unwrap();
    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: config.clone(),
        reproducible: true,
        metrics_output: None,
        flow_ir_output: None,
        diagnostics_output: None,
    })
    .unwrap();

    assert_eq!(report.summary.scanned_files, 2);
    let codebase_coverage = &report.coverage[ANALYSIS_CODEBASE];
    assert!(
        codebase_coverage.languages.contains_key("lean"),
        "{:?}",
        codebase_coverage.languages
    );
    assert!(
        report.issues.iter().any(|issue| {
            issue
                .evidence
                .iter()
                .any(|ev| ev.rule == "reforge.codebase.architecture_contract")
        }),
        "expected architecture contract violation on Lean import: {:?}",
        report.issues
    );
    assert_eq!(
        codebase_coverage.rules["reforge.codebase.long_function"].status,
        CoverageStatus::Observed
    );
    assert_eq!(
        codebase_coverage.rules["reforge.codebase.dependency_cycle"].status,
        CoverageStatus::Observed
    );

    let map = build_map(&MapOptions {
        root: root.clone(),
        config,
    })
    .unwrap();
    assert_eq!(map.coverage.languages.get("lean"), Some(&2));
    let rendered = render_markdown(&map);
    assert!(rendered.contains("MyPkg/Core/Model.lean"), "{rendered}");
    assert!(!rendered.contains(".lake/"), "{rendered}");

    let _ = fs::remove_dir_all(root);
}
