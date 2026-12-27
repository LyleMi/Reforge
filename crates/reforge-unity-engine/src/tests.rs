use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use reforge_schema::{ANALYSIS_UNITY, Report};

use crate::{AnalyzeOptions, Config, analyze};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn temp_project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "reforge-unity-engine-{name}-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    init_unity_root(&dir);
    dir
}

fn init_unity_root(dir: &Path) {
    fs::create_dir_all(dir.join("Assets")).unwrap();
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 2022.3.0f1\n",
    )
    .unwrap();
    fs::write(
        dir.join("ProjectSettings/EditorSettings.asset"),
        "%YAML 1.1\nEditorSettings:\n  m_SerializationMode: 2\n",
    )
    .unwrap();
}

fn write_with_meta(root: &Path, rel: &str, contents: &[u8], guid: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, contents).unwrap();
    fs::write(
        format!("{}.meta", path.display()),
        format!("fileFormatVersion: 2\nguid: {guid}\n"),
    )
    .unwrap();
}

fn rule_names(report: &Report) -> Vec<String> {
    report
        .issues
        .iter()
        .flat_map(|issue| issue.evidence.iter().map(|ev| ev.rule.clone()))
        .collect()
}

fn evidence_lines(report: &Report, rule: &str) -> Vec<Option<usize>> {
    let mut lines: Vec<Option<usize>> = report
        .issues
        .iter()
        .flat_map(|issue| &issue.evidence)
        .filter(|ev| ev.rule == rule)
        .map(|ev| ev.locations[0].line)
        .collect();
    lines.sort();
    lines
}

#[test]
fn arithmetic_assignments_do_not_trigger_unbalanced_event_subscription() {
    let root = temp_project("arith-events");
    let cs = r#"
using UnityEngine;

public class Counter : MonoBehaviour
{
    private int count;
    private float elapsed;
    private Vector3 position;

    void Update()
    {
        count += 1;
        elapsed += Time.deltaTime;
        position += new Vector3(1f, 0f, 0f);
        int step = 2;
        count += step;
        count -= 1;
        string label = "count += 1";
        label += " items";
        // OnClick += FakeCommentHandler;
    }
}
"#;
    write_with_meta(
        &root,
        "Assets/Scripts/Counter.cs",
        cs.as_bytes(),
        "11111111111111111111111111111111",
    );

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    let rules = rule_names(&report);
    assert!(
        !rules.contains(&"reforge.unity.unbalanced_event_subscription".into()),
        "arithmetic should not trigger unbalanced_event_subscription: {rules:?}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn real_event_subscriptions_detected_when_unbalanced_and_clean_when_paired() {
    let root = temp_project("real-events");
    let unbalanced = r#"
using System;
using UnityEngine;

public class Listener : MonoBehaviour
{
    public event Action OnReady;

    void OnEnable()
    {
        OnReady += HandleReady;
        EventBus.OnTick += () => Debug.Log("tick");
        EventBus.OnLoad += new Action(Refresh);
    }

    void HandleReady() {}
    void Refresh() {}
}
"#;
    let balanced = r#"
using System;
using UnityEngine;

public class CleanListener : MonoBehaviour
{
    void OnEnable() { EventBus.OnPing += HandlePing; }
    void OnDisable() { EventBus.OnPing -= HandlePing; }
    void HandlePing() {}
}
"#;
    write_with_meta(
        &root,
        "Assets/Scripts/Listener.cs",
        unbalanced.as_bytes(),
        "11111111111111111111111111111112",
    );
    write_with_meta(
        &root,
        "Assets/Scripts/CleanListener.cs",
        balanced.as_bytes(),
        "11111111111111111111111111111113",
    );

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    let event_issues: Vec<_> = report
        .issues
        .iter()
        .filter(|issue| {
            issue
                .evidence
                .iter()
                .any(|ev| ev.rule == "reforge.unity.unbalanced_event_subscription")
        })
        .collect();
    assert_eq!(event_issues.len(), 1);
    assert!(
        event_issues[0].evidence[0].locations[0]
            .path
            .ends_with("Listener.cs")
    );
    assert_eq!(event_issues[0].evidence[0].measurements[0].value, 3.0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn expensive_frame_call_tracks_method_scope_and_handles_crlf_utf8() {
    let root = temp_project("frame-scope-utf8");
    let cs = concat!(
        "// 日本語コメント 🚀 with multi-byte UTF-8 and CRLF\r\n",
        "using UnityEngine;\r\n",
        "public class Mover : MonoBehaviour {\r\n",
        "    void Update() {\r\n",
        "        // GetComponent<AudioSource>() inside comment is ignored\r\n",
        "        var label = \"GameObject.Find inside string is ignored\";\r\n",
        "        if (enabled) {\r\n",
        "            var rb = GetComponent<Rigidbody>();\r\n",
        "        }\r\n",
        "    }\r\n",
        "    void LateUpdate() => Resources.Load(\"Hero\");\r\n",
        "    void Start() {\r\n",
        "        var cam = GetComponent<Camera>();\r\n",
        "        var obj = GameObject.Find(\"Manager\");\r\n",
        "    }\r\n",
        "}\r\n",
    );
    write_with_meta(
        &root,
        "Assets/Scripts/Mover.cs",
        cs.as_bytes(),
        "22222222222222222222222222222221",
    );

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    assert_eq!(
        evidence_lines(&report, "reforge.unity.expensive_frame_call"),
        vec![Some(8), Some(11)]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn editor_api_in_runtime_respects_unity_editor_preprocessor_guards() {
    let root = temp_project("editor-guards");
    let cs = r#"
#if UNITY_EDITOR
using UnityEditor;
#endif
using UnityEngine;

public class RuntimeHelper : MonoBehaviour
{
    void Foo()
    {
#if UNITY_EDITOR
        UnityEditor.AssetDatabase.Refresh();
#if SOME_NESTED_FLAG
        UnityEditor.EditorUtility.SetDirty(this);
#endif
#else
        UnityEditor.AssetDatabase.SaveAssets();
#endif

#if !UNITY_EDITOR
        UnityEditor.EditorApplication.Beep();
#else
        UnityEditor.EditorApplication.Step();
#endif

#if UNITY_EDITOR && CUSTOM_TOOL
        UnityEditor.AssetDatabase.Refresh();
#endif

#if UNITY_EDITOR || RUNTIME_FALLBACK
        UnityEditor.AssetDatabase.Refresh();
#endif
    }
}
"#;
    write_with_meta(
        &root,
        "Assets/Scripts/RuntimeHelper.cs",
        cs.as_bytes(),
        "33333333333333333333333333333331",
    );

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    assert_eq!(
        evidence_lines(&report, "reforge.unity.editor_api_in_runtime"),
        vec![Some(17), Some(21), Some(31)]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn binary_assets_aggregate_into_single_coverage_limitation() {
    let root = temp_project("binary-agg");
    for index in 0..5 {
        write_with_meta(
            &root,
            &format!("Assets/Textures/tex_{index}.png"),
            &[0x89, 0x50, 0x4E, 0x47, 0xFF, 0xFE, index as u8],
            &format!("{index:032x}"),
        );
    }

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    let binary_lims: Vec<_> = report.coverage[ANALYSIS_UNITY]
        .limitations
        .iter()
        .filter(|lim| lim.code == "binary_asset")
        .collect();
    assert_eq!(binary_lims.len(), 1);
    assert_eq!(binary_lims[0].count, 5);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn package_cache_indexes_guids_and_assemblies_without_false_positives() {
    let root = temp_project("pkg-cache");
    let pkg_script_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let pkg_asmdef_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    write_with_meta(
        &root,
        "Library/PackageCache/com.example.pkg@1.0.0/Runtime/PkgBehaviour.cs",
        b"using UnityEngine;\npublic class PkgBehaviour : MonoBehaviour {}\n",
        pkg_script_guid,
    );
    write_with_meta(
        &root,
        "Library/PackageCache/com.example.pkg@1.0.0/Runtime/Example.Pkg.asmdef",
        br#"{ "name": "Example.Pkg" }"#,
        pkg_asmdef_guid,
    );
    let missing_guid = "cccccccccccccccccccccccccccccccc";
    let prefab = format!(
        "%YAML 1.1\n--- !u!114 &1\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {pkg_script_guid}, type: 3}}\n--- !u!114 &2\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {missing_guid}, type: 3}}\n"
    );
    write_with_meta(
        &root,
        "Assets/Prefabs/Hero.prefab",
        prefab.as_bytes(),
        "dddddddddddddddddddddddddddddddd",
    );
    let app_asmdef = format!(
        r#"{{ "name": "Game.App", "references": ["Example.Pkg", "GUID:{pkg_asmdef_guid}", "Missing.Assembly"] }}"#
    );
    write_with_meta(
        &root,
        "Assets/Scripts/Game.App.asmdef",
        app_asmdef.as_bytes(),
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    );

    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();

    let unity_cov = &report.coverage[ANALYSIS_UNITY];
    assert!(
        !unity_cov
            .limitations
            .iter()
            .any(|lim| lim.code == "package_cache_unavailable")
    );
    assert_eq!(unity_cov.scanned_files, 2);
    assert_eq!(
        evidence_lines(&report, "reforge.unity.missing_script"),
        vec![Some(7)]
    );

    let unresolved_asm: Vec<_> = report
        .issues
        .iter()
        .flat_map(|issue| &issue.evidence)
        .filter(|ev| ev.rule == "reforge.unity.unresolved_assembly_reference")
        .collect();
    assert_eq!(unresolved_asm.len(), 1);
    assert!(unresolved_asm[0].message.contains("Missing.Assembly"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reproducible_mode_redacts_host_path_and_matches_across_directories() {
    let base = std::env::temp_dir().join(format!(
        "reforge-unity-repro-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&base);
    let dir_a = base.join("copy-a").join("SampleGame");
    let dir_b = base.join("copy-b").join("SampleGame");
    for dir in [&dir_a, &dir_b] {
        init_unity_root(dir);
        write_with_meta(
            dir,
            "Assets/Scripts/Player.cs",
            b"using UnityEngine;\npublic class Player : MonoBehaviour {}\n",
            "99999999999999999999999999999999",
        );
    }

    let report_a = analyze(&AnalyzeOptions {
        root: dir_a.clone(),
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    let report_b = analyze(&AnalyzeOptions {
        root: dir_b,
        config: Config::default(),
        reproducible: true,
    })
    .unwrap();
    assert_eq!(report_a.target.root, ".");
    assert_eq!(
        serde_json::to_string(&report_a).unwrap(),
        serde_json::to_string(&report_b).unwrap()
    );

    let non_repro = analyze(&AnalyzeOptions {
        root: dir_a,
        config: Config::default(),
        reproducible: false,
    })
    .unwrap();
    assert!(!non_repro.target.root.starts_with(r"\\?\"));
    assert!(!non_repro.target.root.starts_with("//?/"));
    assert!(non_repro.target.root.ends_with("SampleGame"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn scans_asset_integrity_scene_drift_and_assembly_topology() {
    let root = temp_project("assets-and-asm");
    fs::create_dir_all(root.join("Assets/Data")).unwrap();
    fs::write(root.join("Assets/Data/raw.txt"), "hello").unwrap();
    fs::write(
        root.join("Assets/Data/ghost.txt.meta"),
        "fileFormatVersion: 2\nguid: 1234567890abcdef1234567890abcdef\n",
    )
    .unwrap();
    let dup_guid = "abcdefabcdefabcdefabcdefabcdefab";
    write_with_meta(&root, "Assets/Data/one.txt", b"one", dup_guid);
    write_with_meta(&root, "Assets/Data/two.txt", b"two", dup_guid);
    write_with_meta(
        &root,
        "Assets/Scenes/Main.unity",
        b"%YAML 1.1\n--- !u!1 &1\nGameObject:\n--- !u!1 &2\nGameObject:\n--- !u!1 &3\nGameObject:\n",
        "fedcbafedcbafedcbafedcbafedcbafe",
    );
    write_with_meta(
        &root,
        "Assets/A/A.asmdef",
        br#"{ "name": "Game.A", "references": ["Game.B", "Game.Ed"] }"#,
        "10000000000000000000000000000001",
    );
    write_with_meta(
        &root,
        "Assets/B/B.asmdef",
        br#"{ "name": "Game.B", "references": ["Game.A"] }"#,
        "10000000000000000000000000000002",
    );
    write_with_meta(
        &root,
        "Assets/Editor/Ed.asmdef",
        br#"{ "name": "Game.Ed", "includePlatforms": ["Editor"] }"#,
        "10000000000000000000000000000003",
    );

    let config = Config {
        max_scene_objects: 2,
        ..Config::default()
    };
    let report = analyze(&AnalyzeOptions {
        root: root.clone(),
        config,
        reproducible: true,
    })
    .unwrap();
    report.validate().unwrap();
    let rules = rule_names(&report);
    for expected in [
        "reforge.unity.missing_meta",
        "reforge.unity.orphan_meta",
        "reforge.unity.duplicate_guid",
        "reforge.unity.scene_build_drift",
        "reforge.unity.large_scene",
        "reforge.unity.assembly_cycle",
        "reforge.unity.runtime_editor_dependency",
    ] {
        assert!(
            rules.contains(&expected.to_string()),
            "expected {expected} in {rules:?}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}
