use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;

fn source(path: &str, contents: &str) -> SourceFile {
    SourceFile {
        path: PathBuf::from(path),
        display_path: path.replace('\\', "/"),
        source: Arc::from(contents),
    }
}

fn metric_value(detection: &DetectedEvidence, name: &str) -> Option<usize> {
    detection
        .metrics
        .iter()
        .find(|metric| metric.name.as_str() == name)
        .map(|metric| metric.value)
}

#[test]
fn detects_resolved_javascript_cycle() {
    let sources = vec![
        source("project/src/a.ts", "import { b } from './b';\n"),
        source("project/src/b.ts", "import { a } from './a';\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    let detections = &scan.detections;

    let cycle = detections
        .iter()
        .find(|detection| detection.kind == Rule::DependencyCycle)
        .expect("cycle should be reported");
    assert_eq!(cycle.related_locations.len(), 2);
    assert_eq!(cycle.metrics[0].name, MetricId::DependencyCycleFiles);
    assert_eq!(metric_value(cycle, "dependency.cycle_edges"), Some(2));
    assert_eq!(
        metric_value(cycle, "dependency.cycle_density_percent"),
        Some(100)
    );
    assert_eq!(scan.snapshot.nodes.len(), 2);
    assert_eq!(scan.snapshot.edges.len(), 2);
    assert!(
        scan.snapshot
            .nodes
            .iter()
            .any(|node| node.path == "project/src/a.ts" && node.fan_in == 1 && node.fan_out == 1)
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|edge| edge.from == "project/src/a.ts" && edge.to == "project/src/b.ts")
    );
}

#[test]
fn resolves_imports_from_vue_script_blocks() {
    let sources = vec![
        source(
            "project/src/App.vue",
            "<template><Widget /></template>\n<script setup lang=\"ts\">\nimport Widget from './Widget.vue';\n</script>\n",
        ),
        source(
            "project/src/Widget.vue",
            "<script setup lang=\"ts\">\nexport const label = 'widget';\n</script>\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.snapshot.edges.len(), 1, "{:#?}", scan.snapshot);
    assert_eq!(scan.snapshot.edges[0].from, "project/src/App.vue");
    assert_eq!(scan.snapshot.edges[0].to, "project/src/Widget.vue");
}

#[test]
fn resolves_rust_module_layouts_and_ignores_inline_modules() {
    let sources = vec![
        source(
            "project/src/main.rs",
            "mod direct;\nmod directory;\npub(crate) mod visible;\nmod inline { pub fn value() {} }\n",
        ),
        source("project/src/direct.rs", "mod child;\n"),
        source("project/src/direct/child.rs", "pub fn child() {}\n"),
        source("project/src/directory/mod.rs", "mod nested;\n"),
        source("project/src/directory/nested.rs", "pub fn nested() {}\n"),
        source("project/src/visible.rs", "pub fn visible() {}\n"),
        source(
            "project/src/custom.rs",
            "#[path = \"../custom_impl.rs\"]\nmod custom_impl;\n",
        ),
        source("project/custom_impl.rs", "pub fn custom() {}\n"),
        source(
            "project/src/container.rs",
            "include!(\"fragments/types.rs\");\n",
        ),
        source("project/src/fragments/types.rs", "mod aggregation;\n"),
        source(
            "project/src/container/aggregation.rs",
            "pub fn aggregate() {}\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert_eq!(scan.snapshot.edges.len(), 8, "{:#?}", scan.snapshot);
}

#[test]
fn ignores_javascript_imports_of_non_source_assets() {
    let sources = vec![
        source(
            "project/src/main.tsx",
            "import { App } from './reportApp';\nimport './styles.css';\n",
        ),
        source("project/src/reportApp.tsx", "export const App = {};\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0);
    assert_eq!(scan.snapshot.edges.len(), 1, "{:#?}", scan.snapshot);
}

#[test]
fn detects_resolved_csharp_namespace_cycle() {
    let sources = vec![
        source(
            "project/Assets/Core/A.cs",
            "using Project.Runtime;\nnamespace Project.Core { public class A { private B value; } }\n",
        ),
        source(
            "project/Assets/Runtime/B.cs",
            "using Project.Core;\nnamespace Project.Runtime;\npublic class B { private A value; }\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.snapshot.edges.len(), 2, "{:#?}", scan.snapshot);
    assert!(
        scan.detections
            .iter()
            .any(|detection| detection.kind == Rule::DependencyCycle)
    );
    assert_eq!(scan.unresolved_edges, 0);
}

#[test]
fn ignores_external_csharp_namespaces() {
    let sources = vec![source(
        "project/Assets/App.cs",
        "using System;\nusing UnityEngine;\nnamespace Project.App;\npublic class App {}\n",
    )];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert!(scan.snapshot.edges.is_empty());
    assert_eq!(scan.unresolved_edges, 0);
}

#[test]
fn ignores_csharp_types_mentioned_only_in_comments_and_strings() {
    let sources = vec![
        source(
            "project/Assets/Core/A.cs",
            "namespace Project.Core;\npublic class A {}\n",
        ),
        source(
            "project/Assets/App.cs",
            "namespace Project.App;\n// using Project.Core; A fake;\npublic class App { string text = \"Project.Core.A\"; }\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert!(scan.snapshot.edges.is_empty(), "{:#?}", scan.snapshot);
}

#[test]
fn ignores_unresolved_external_imports() {
    let sources = vec![source(
        "project/src/a.ts",
        "import express from 'express';\nimport local from './missing';\n",
    )];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert!(scan.detections.is_empty());
    assert_eq!(scan.unresolved_edges, 1);
}

#[test]
fn resolves_rust_use_crate_super_grouped_imports_for_cycles() {
    let sources = vec![
        source("project/src/lib.rs", "mod a;\nmod b;\nmod shared;\n"),
        source(
            "project/src/a.rs",
            "use crate::{\n    b::from_b,\n    shared::Common,\n};\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
        ),
        source(
            "project/src/b.rs",
            "use super::a::from_a;\nuse crate::shared::Common;\n",
        ),
        source("project/src/shared.rs", "pub struct Common;\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/src/a.rs" && e.to == "project/src/b.rs"),
        "{:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/src/b.rs" && e.to == "project/src/a.rs"),
        "{:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.detections
            .iter()
            .any(|d| d.kind == Rule::DependencyCycle),
        "a.rs <-> b.rs cycle must be detected"
    );
}

#[test]
fn skips_cfg_test_inline_module_uses_when_building_rust_dependency_graph() {
    let sources = vec![
        source("project/src/lang/mod.rs", "mod vue;\npub fn helper() {}\n"),
        source(
            "project/src/lang/vue.rs",
            "pub fn parse() {}\n#[cfg(test)]\nmod tests {\n    use crate::lang::helper;\n}\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert!(
        scan.detections
            .iter()
            .all(|d| d.kind != Rule::DependencyCycle),
        "cfg(test) inline module imports must not create production dependency cycles: {:#?}",
        scan.detections
    );
}

#[test]
fn skips_cfg_test_external_modules_and_includes_in_rust_dependency_graph() {
    let sources = vec![
        source(
            "project/src/feature.rs",
            concat!(
                "mod prod_child;\n",
                "#[path = \"../custom_prod.rs\"]\n",
                "mod custom_prod;\n",
                "#[cfg(test)]\n",
                "mod tests;\n",
                "#[cfg(test)]\n",
                "#[path = \"../custom_tests.rs\"]\n",
                "mod path_tests;\n",
                "#[path = \"../missing_tests.rs\"]\n",
                "#[cfg(test)]\n",
                "mod missing_tests;\n",
                "#[cfg(test)]\n",
                "include!(\"test_fragment.rs\");\n",
                "#[cfg(test)]\n",
                "mod inline_tests {\n",
                "    include!(\"missing_fragment.rs\");\n",
                "}\n",
            ),
        ),
        source("project/src/feature/prod_child.rs", "pub fn run() {}\n"),
        source("project/custom_prod.rs", "pub fn custom() {}\n"),
        source("project/src/feature/tests.rs", "#[test] fn unit() {}\n"),
        source("project/custom_tests.rs", "#[test] fn custom_unit() {}\n"),
        source("project/src/test_fragment.rs", "#[test] fn frag() {}\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    let edges: Vec<(&str, &str)> = scan
        .snapshot
        .edges
        .iter()
        .map(|edge| (edge.from.as_str(), edge.to.as_str()))
        .collect();
    assert_eq!(
        edges,
        vec![
            ("project/src/feature.rs", "project/custom_prod.rs"),
            (
                "project/src/feature.rs",
                "project/src/feature/prod_child.rs"
            ),
        ],
        "cfg(test) external modules and includes must not add production edges"
    );
}

#[test]
fn resolves_js_ts_multiline_imports_nodenext_extensions_and_ignores_export_const_strings() {
    let sources = vec![
        source(
            "project/src/index.ts",
            "import {\n  alpha,\n  beta,\n} from './utils.js';\nexport {\n  gamma,\n} from './helper.jsx';\nexport const FAKE_PATH = './nonexistent';\nexport type Name = './also-not-an-import';\n",
        ),
        source(
            "project/src/utils.ts",
            "export const alpha = 1;\nexport const beta = 2;\n",
        ),
        source("project/src/helper.tsx", "export const gamma = 3;\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert_eq!(scan.snapshot.edges.len(), 2, "{:#?}", scan.snapshot.edges);
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/src/index.ts" && e.to == "project/src/utils.ts")
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/src/index.ts" && e.to == "project/src/helper.tsx")
    );
}

#[test]
fn resolves_python_packages_init_py_multiline_and_local_module_imports() {
    let sources = vec![
        source("project/pkg/__init__.py", "VALUE = 1\n"),
        source(
            "project/pkg/a.py",
            "import os\nfrom . import (\n    b,\n    sub,\n)\nfrom pkg.local_mod import helper\n",
        ),
        source("project/pkg/b.py", "from . import a\n"),
        source("project/pkg/sub/__init__.py", "SUB = 2\n"),
        source("project/pkg/local_mod.py", "def helper():\n    return 1\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/pkg/a.py" && e.to == "project/pkg/b.py"),
        "{:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/pkg/a.py" && e.to == "project/pkg/sub/__init__.py"),
        "{:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/pkg/a.py" && e.to == "project/pkg/local_mod.py"),
        "{:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.detections
            .iter()
            .any(|d| d.kind == Rule::DependencyCycle),
        "Python a.py <-> b.py cycle must be detected"
    );
}

#[test]
fn csharp_handles_verbatim_raw_strings_and_exact_qualified_lookups() {
    let sources = vec![
        source(
            "project/Core/A.cs",
            "namespace Project.Core;\npublic class A {}\n",
        ),
        source(
            "project/Core/App.cs",
            "namespace Project.Core;\npublic class App {}\n",
        ),
        source(
            "project/Client.cs",
            concat!(
                "namespace Project.Client;\n",
                "public class Client {\n",
                "    string path = @\"C:\\dir\\\"\"Project.Core.A\"\"\\\";\n",
                "    string raw = \"\"\"\n",
                "        Project.Core.A should be ignored inside raw strings\n",
                "    \"\"\";\n",
                "    Project.Core.App app;\n",
                "}\n",
            ),
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));

    assert_eq!(scan.snapshot.edges.len(), 1, "{:#?}", scan.snapshot.edges);
    assert_eq!(scan.snapshot.edges[0].from, "project/Client.cs");
    assert_eq!(scan.snapshot.edges[0].to, "project/Core/App.cs");
}

#[test]
fn handles_csharp_partial_classes_js_dot_index_python_mixed_init_and_rust_dynamic_include() {
    let sources = vec![
        source(
            "project/Core/Widget.Part1.cs",
            "namespace Project.Core { public partial class Widget { public void A() { Widget other = this; } } }\n",
        ),
        source(
            "project/Core/Widget.Part2.cs",
            "namespace Project.Core { public partial class Widget { public void B() { Widget other = this; } } }\n",
        ),
        source(
            "project/web/index.ts",
            "export const rootVal = 1;\n",
        ),
        source(
            "project/web/consumer.ts",
            "import { rootVal } from '.';\nexport const v = rootVal;\n",
        ),
        source("project/py_pkg/__init__.py", "SYM = 1\n"),
        source("project/py_pkg/sub.py", "SUB = 2\n"),
        source(
            "project/py_pkg/app.py",
            "from . import sub, SYM\n",
        ),
        source(
            "project/src/gen_user.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert!(
        scan.detections
            .iter()
            .all(|d| d.kind != Rule::DependencyCycle),
        "C# partial classes must not form false cycles: {:#?}",
        scan.detections
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/web/consumer.ts" && e.to == "project/web/index.ts"),
        "JS `.` import must resolve `./index.ts`: {:#?}",
        scan.snapshot.edges
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .any(|e| e.from == "project/py_pkg/app.py" && e.to == "project/py_pkg/sub.py")
            && scan
                .snapshot
                .edges
                .iter()
                .any(|e| e.from == "project/py_pkg/app.py" && e.to == "project/py_pkg/__init__.py"),
        "Python `from . import sub, SYM` must resolve both sub.py and __init__.py: {:#?}",
        scan.snapshot.edges
    );
}
