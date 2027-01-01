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
        .find(|m| m.name.as_str() == name)
        .map(|m| m.value)
}

fn assert_has_edges(scan: &DependencyGraphScan, expected: &[(&str, &str)]) {
    for &(from, to) in expected {
        assert!(
            scan.snapshot
                .edges
                .iter()
                .any(|e| e.from == from && e.to == to),
            "missing edge {from} -> {to}\nactual: {:#?}",
            scan.snapshot.edges
        );
    }
}

fn targets_from<'a>(scan: &'a DependencyGraphScan, from: &str) -> Vec<&'a str> {
    scan.snapshot
        .edges
        .iter()
        .filter(|e| e.from == from)
        .map(|e| e.to.as_str())
        .collect()
}

#[test]
fn detects_javascript_cycle_vue_blocks_and_unresolved_imports() {
    let sources = vec![
        source(
            "project/src/a.ts",
            "import { b } from './b';\nimport express from 'express';\nimport x from './missing';\n",
        ),
        source("project/src/b.ts", "import { a } from './a';\n"),
        source(
            "project/src/App.vue",
            "<template><Widget /></template>\n<script setup lang=\"ts\">\nimport Widget from './Widget.vue';\n</script>\n",
        ),
        source(
            "project/src/Widget.vue",
            "<script setup lang=\"ts\">\nexport const label = 'w';\n</script>\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    let cycle = scan
        .detections
        .iter()
        .find(|d| d.kind == Rule::DependencyCycle)
        .expect("cycle should be reported");
    assert_eq!(cycle.related_locations.len(), 2);
    assert_eq!(cycle.metrics[0].name, MetricId::DependencyCycleFiles);
    assert_eq!(metric_value(cycle, "dependency.cycle_edges"), Some(2));
    assert_eq!(
        metric_value(cycle, "dependency.cycle_density_percent"),
        Some(100)
    );
    assert_eq!(scan.unresolved_edges, 1);
    assert_has_edges(
        &scan,
        &[
            ("project/src/a.ts", "project/src/b.ts"),
            ("project/src/b.ts", "project/src/a.ts"),
            ("project/src/App.vue", "project/src/Widget.vue"),
        ],
    );
}

#[test]
fn resolves_js_ts_nodenext_query_suffixes_index_priority_and_ignores_assets() {
    let sources = vec![
        source("project/src/index.ts", "export const root = 1;\n"),
        source("project/src/a/index.ts", "export const parentVal = 2;\n"),
        source("project/src/a/b/Button.ts", "export const btn = 'ts';\n"),
        source(
            "project/src/a/b/Button.vue",
            "<script setup lang=\"ts\">export const btn = 'vue';</script>\n",
        ),
        source("project/src/a/b/utils.ts", "export const alpha = 1;\n"),
        source("project/src/a/b/helper.tsx", "export const gamma = 3;\n"),
        source("project/src/a/b/lazy.ts", "export const lazy = 3;\n"),
        source("project/src/a/b/legacy.ts", "export const legacy = 4;\n"),
        source("project/src/a/b/sub/index.ts", "export default 3;\n"),
        source(
            "project/src/a/b/app.ts",
            concat!(
                "import { parentVal } from '..';\n",
                "import { root } from '../..';\n",
                "import { btn } from './Button';\n",
                "import {\n  alpha,\n} from './utils.js';\n",
                "export { gamma } from './helper.jsx';\n",
                "import legacy = require('./legacy');\n",
                "const mod = import(/* chunk */ './lazy');\n",
                "import raw from './legacy.js?raw';\n",
                "import sub from './sub/#frag';\n",
                "import './styles.scss';\n",
                "import icon from './logo.svg?url';\n",
                "export const FAKE = './nonexistent';\n",
                "import { user } from './missing.service';\n",
            ),
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 1, "{:#?}", scan.unresolved_by_file);
    assert_has_edges(
        &scan,
        &[
            ("project/src/a/b/app.ts", "project/src/a/index.ts"),
            ("project/src/a/b/app.ts", "project/src/index.ts"),
            ("project/src/a/b/app.ts", "project/src/a/b/Button.ts"),
            ("project/src/a/b/app.ts", "project/src/a/b/utils.ts"),
            ("project/src/a/b/app.ts", "project/src/a/b/helper.tsx"),
            ("project/src/a/b/app.ts", "project/src/a/b/legacy.ts"),
            ("project/src/a/b/app.ts", "project/src/a/b/lazy.ts"),
            ("project/src/a/b/app.ts", "project/src/a/b/sub/index.ts"),
        ],
    );
    assert!(
        scan.snapshot
            .edges
            .iter()
            .all(|e| e.to != "project/src/a/b/Button.vue")
    );
}

#[test]
fn resolves_rust_modules_use_cycles_targets_includes_and_raw_idents() {
    let sources = vec![
        source(
            "project/src/lib.rs",
            concat!(
                "mod a; mod b; mod directory; mod r#type;\n",
                "mod inline { mod child; use super::a::from_a; }\n",
                "#[path = \"../custom_impl.rs\"] mod custom_impl;\n",
                "include!(\"fragments/step1.rs\");\n",
                "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
            ),
        ),
        source(
            "project/src/a.rs",
            "use crate::{ /* note */ b::from_b, r#type::Item };\npub fn from_a() {}\n",
        ),
        source(
            "project/src/b.rs",
            "use super::a::from_a;\npub fn from_b() {}\n",
        ),
        source("project/src/directory/mod.rs", "mod nested;\n"),
        source("project/src/directory/nested.rs", "pub fn nested() {}\n"),
        source("project/src/type.rs", "pub struct Item;\n"),
        source("project/src/inline/child.rs", "pub fn c() {}\n"),
        source("project/custom_impl.rs", "pub fn custom() {}\n"),
        source(
            "project/src/fragments/step1.rs",
            "include!(\"step2.rs\");\n",
        ),
        source("project/src/fragments/step2.rs", "mod deep;\n"),
        source("project/src/deep.rs", "pub fn d() {}\n"),
        source(
            "project/src/bin/tool.rs",
            "mod cli_util;\nuse crate::cli_util::init;\nfn main() { init(); }\n",
        ),
        source("project/src/bin/cli_util.rs", "pub fn init() {}\n"),
        source(
            "project/tests/integration.rs",
            "mod common;\nuse crate::common::setup;\n#[test] fn t() { setup(); }\n",
        ),
        source("project/tests/common/mod.rs", "pub fn setup() {}\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert!(
        scan.detections
            .iter()
            .any(|d| d.kind == Rule::DependencyCycle)
    );
    assert_has_edges(
        &scan,
        &[
            ("project/src/a.rs", "project/src/b.rs"),
            ("project/src/b.rs", "project/src/a.rs"),
            ("project/src/a.rs", "project/src/type.rs"),
            ("project/src/lib.rs", "project/src/inline/child.rs"),
            ("project/src/lib.rs", "project/custom_impl.rs"),
            ("project/src/fragments/step2.rs", "project/src/deep.rs"),
            ("project/src/bin/tool.rs", "project/src/bin/cli_util.rs"),
            (
                "project/tests/integration.rs",
                "project/tests/common/mod.rs",
            ),
        ],
    );
}

#[test]
fn skips_rust_cfg_test_edges_handles_2018_bin_module_and_shared_includes() {
    let sources = vec![
        source(
            "project/src/lib.rs",
            "pub mod bin;\npub mod shared;\nmod a;\nmod b;\n",
        ),
        source("project/src/shared.rs", "pub fn shared_fn() {}\n"),
        source("project/src/bin.rs", "pub mod helper;\n"),
        source(
            "project/src/bin/helper.rs",
            concat!(
                "use crate::shared::shared_fn;\n",
                "#[cfg(test)] mod tests;\n",
                "#[cfg(test)] #[path = \"../missing_tests.rs\"] mod missing;\n",
                "#[cfg(test)] include!(\"missing_frag.rs\");\n",
                "#[test] fn standalone() { use crate::a::from_a; from_a(); }\n",
            ),
        ),
        source("project/src/bin/helper/tests.rs", "#[test] fn u() {}\n"),
        source(
            "project/src/a/mod.rs",
            "include!(\"../inc.rs\");\npub fn from_a() {}\n",
        ),
        source("project/src/b/mod.rs", "include!(\"../inc.rs\");\n"),
        source("project/src/inc.rs", "mod leaf;\n"),
        source("project/src/inc/leaf.rs", "pub fn leaf() {}\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 0, "{:#?}", scan.unresolved_by_file);
    assert_eq!(
        targets_from(&scan, "project/src/bin/helper.rs"),
        vec!["project/src/shared.rs"]
    );
    assert_has_edges(&scan, &[("project/src/inc.rs", "project/src/inc/leaf.rs")]);
}

#[test]
fn resolves_python_packages_cycles_overflow_and_stdlib_non_shadowing() {
    let sources = vec![
        source("project/top.py", "X = 1\n"),
        source("project/pkg/__init__.py", "SYM = 1\n"),
        source(
            "project/pkg/a.py",
            "import os\nfrom . import (\n    b,\n    sub,\n    SYM,\n)\nfrom pkg.local_mod import helper\n",
        ),
        source("project/pkg/b.py", "from . import a\n"),
        source("project/pkg/sub/__init__.py", "SUB = 2\n"),
        source("project/pkg/sub/json.py", "def custom(): pass\n"),
        source(
            "project/pkg/sub/worker.py",
            "import json\nimport pkg.local_mod\n",
        ),
        source("project/pkg/local_mod.py", "def helper(): return 1\n"),
        source("project/pkg/overflow.py", "from ... import top\n"),
        source("project/scripts/helper.py", "def h(): pass\n"),
        source("project/scripts/run.py", "import helper\n"),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 1, "{:#?}", scan.unresolved_by_file);
    assert!(
        scan.detections
            .iter()
            .any(|d| d.kind == Rule::DependencyCycle)
    );
    assert_has_edges(
        &scan,
        &[
            ("project/pkg/a.py", "project/pkg/b.py"),
            ("project/pkg/a.py", "project/pkg/sub/__init__.py"),
            ("project/pkg/a.py", "project/pkg/__init__.py"),
            ("project/pkg/a.py", "project/pkg/local_mod.py"),
            ("project/scripts/run.py", "project/scripts/helper.py"),
        ],
    );
    assert_eq!(
        targets_from(&scan, "project/pkg/sub/worker.py"),
        vec!["project/pkg/local_mod.py"]
    );
    assert!(targets_from(&scan, "project/pkg/overflow.py").is_empty());
}

#[test]
fn detects_csharp_cycle_and_ignores_external_comments_strings_and_partial_self_refs() {
    let sources = vec![
        source(
            "project/Core/A.cs",
            "using System;\nusing Project.Runtime;\nnamespace Project.Core { public class A { private B value; } }\n",
        ),
        source(
            "project/Runtime/B.cs",
            "using Project.Core;\nnamespace Project.Runtime;\npublic class B { private A value; }\n",
        ),
        source(
            "project/Client.cs",
            concat!(
                "namespace Project.Client;\n",
                "// using Project.Core; A fake;\n",
                "public class Client {\n",
                "    string s1 = @\"C:\\dir\\\"\"Project.Core.A\"\"\\\";\n",
                "    string s2 = \"\"\"\n        Project.Core.A\n    \"\"\";\n",
                "}\n",
            ),
        ),
        source(
            "project/Core/Widget.Part1.cs",
            "namespace Project.Core { public partial class Widget { public void M() { Widget w = this; } } }\n",
        ),
        source(
            "project/Core/Widget.Part2.cs",
            "namespace Project.Core { public partial class Widget { public void N() { Widget w = this; } } }\n",
        ),
    ];

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    assert_eq!(scan.unresolved_edges, 0);
    assert_eq!(scan.snapshot.edges.len(), 2, "{:#?}", scan.snapshot.edges);
    assert!(
        scan.detections
            .iter()
            .any(|d| d.kind == Rule::DependencyCycle)
    );
}

#[test]
fn csharp_resolves_types_patterns_attributes_aliases_nested_types_and_global_usings() {
    let mut sources: Vec<SourceFile> = [
        "ReturnType",
        "ParamType",
        "BaseType",
        "TypeArg",
        "AsTarget",
        "IsTarget",
        "NegPattern",
        "SwitchType",
        "NewTarget",
        "TypeOfTarget",
        "CastTarget",
        "ShadowedNoDep",
    ]
    .iter()
    .map(|n| {
        source(
            &format!("project/Core/{n}.cs"),
            &format!("namespace Project.Core;\npublic class {n} {{}}\n"),
        )
    })
    .collect();
    sources.extend([
        source("project/GlobalUsings.cs", "global using MyApp.Shared;\nglobal using GAlias = MyApp.GlobalModels;\nglobal using static Acme.GlobalUtil;\n"),
        source("project/Shared/SharedSvc.cs", "namespace MyApp.Shared;\npublic class SharedSvc {}\n"),
        source("project/GlobalModels/GlobalItem.cs", "namespace MyApp.GlobalModels;\npublic class GlobalItem {}\n"),
        source("project/Acme/GlobalUtil.cs", "namespace Acme;\npublic static class GlobalUtil { public static int Value() => 1; }\n"),
        source("project/TopLevelType.cs", "public static class TopLevelType { public static int Method() => 3; }\n"),
        source("project/Core/ShadowTopLevel.cs", "namespace Project.Core;\npublic class TopLevelType {}\n"),
        source("project/Core/TagAttribute.cs", "namespace Project.Core;\npublic class TagAttribute : System.Attribute {}\n"),
        source("project/Core/Outer.cs", "namespace Project.Core;\npublic class Outer<T> { public class Nested {} }\n"),
        source("project/Core/StaticOne.cs", "namespace Project.Core;\npublic class StaticOne { public static void Go() {} }\n"),
        source("project/Extra/StaticImport.cs", "namespace Project.Extra;\npublic class StaticImport { public static void Helper() {} }\n"),
        source("project/Models/Order.cs", "namespace MyApp.Models;\npublic class Order {}\n"),
        source("project/RealAttrs/CustomAttribute.cs", "namespace MyApp.RealAttrs;\npublic class CustomAttribute : System.Attribute {}\n"),
        source("project/Core/CustomAttribute.cs", "namespace Project.Core;\npublic class CustomAttribute : System.Attribute {}\n"),
        source(
            "project/Core/Consumer.cs",
            concat!(
                "using static Project.Extra.StaticImport;\n",
                "using M = MyApp.Models;\n",
                "using Real = MyApp.RealAttrs;\n",
                "namespace Project.Core;\n",
                "[Tag]\n[Real::CustomAttribute]\n",
                "public class Consumer : BaseType {\n",
                "    private SharedSvc svc;\n",
                "    private M::Order order;\n",
                "    private GAlias::GlobalItem gi;\n",
                "    private Outer<TypeArg>.Nested nested;\n",
                "    public int ShadowedNoDep { get; set; }\n",
                "    public ReturnType Handle(ParamType input, object raw) {\n",
                "        int ShadowedNoDep = this.ShadowedNoDep + Value() + global::TopLevelType.Method();\n",
                "        var a = raw as AsTarget; if (raw is IsTarget) {} if (raw is not NegPattern) {}\n",
                "        switch (raw) { case SwitchType: break; }\n",
                "        StaticOne.Go(); Helper(); var n = new NewTarget(); var t = typeof(TypeOfTarget); var c = (CastTarget)raw;\n",
                "        return new ReturnType();\n",
                "    }\n",
                "}\n",
            ),
        ),
        source("project/Core/Unrelated.cs", "namespace Project.Core;\npublic class Unrelated { private Nested notTop; public int Other() => 42; }\n"),
    ]);

    let scan = scan_dependency_graph_report(&sources, Path::new("project"));
    let targets = targets_from(&scan, "project/Core/Consumer.cs");
    for expected in [
        "project/Core/ReturnType.cs",
        "project/Core/ParamType.cs",
        "project/Core/BaseType.cs",
        "project/Core/TypeArg.cs",
        "project/Core/AsTarget.cs",
        "project/Core/IsTarget.cs",
        "project/Core/NegPattern.cs",
        "project/Core/SwitchType.cs",
        "project/Core/NewTarget.cs",
        "project/Core/TypeOfTarget.cs",
        "project/Core/CastTarget.cs",
        "project/Core/TagAttribute.cs",
        "project/Core/Outer.cs",
        "project/Core/StaticOne.cs",
        "project/Extra/StaticImport.cs",
        "project/Shared/SharedSvc.cs",
        "project/Models/Order.cs",
        "project/GlobalModels/GlobalItem.cs",
        "project/RealAttrs/CustomAttribute.cs",
        "project/Acme/GlobalUtil.cs",
        "project/TopLevelType.cs",
    ] {
        assert!(
            targets.contains(&expected),
            "missing Consumer.cs -> {expected}\nactual: {targets:#?}"
        );
    }
    assert!(!targets.contains(&"project/Core/ShadowedNoDep.cs"));
    assert!(!targets.contains(&"project/Core/CustomAttribute.cs"));
    assert!(!targets.contains(&"project/Core/ShadowTopLevel.cs"));
    let unrelated = targets_from(&scan, "project/Core/Unrelated.cs");
    assert!(
        !unrelated.contains(&"project/Acme/GlobalUtil.cs")
            && !unrelated.contains(&"project/Core/Outer.cs")
    );
}
