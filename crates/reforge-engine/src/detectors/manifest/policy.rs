use super::*;

#[test]
fn registry_covers_every_executable_rule_once() {
    let registry = rule_registry();
    assert_eq!(registry.len(), Rule::ALL.len());
    let mut kinds = registry.iter().map(|entry| entry.kind).collect::<Vec<_>>();
    kinds.sort();
    kinds.dedup();
    assert_eq!(kinds.as_slice(), Rule::ALL);
    assert_eq!(
        registry
            .iter()
            .map(|entry| entry.analysis.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            reforge_schema::ANALYSIS_CODEBASE,
            reforge_schema::ANALYSIS_DATAFLOW,
        ])
    );
    assert!(registry.iter().all(|entry| {
        !entry.rule.is_empty()
            && !entry.description.is_empty()
            && !entry.family.guidance().is_empty()
            && !entry.language_capabilities.is_empty()
    }));
}

#[test]
fn rules_and_families_are_unique_within_their_contracts() {
    let registry = rule_registry();
    let rules = registry
        .iter()
        .map(|entry| entry.rule.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(rules.len(), registry.len());

    let families = registry
        .iter()
        .map(|entry| entry.family.id())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(families.len(), 18);
}

#[test]
fn readability_rules_share_family_and_subject_kind() {
    let long_function = rule_spec(Rule::LongFunction);
    assert_eq!(long_function.allowed_subjects, [SubjectKind::Symbol]);
    assert_eq!(long_function.family, IssueFamily::FunctionReadability);
}

#[test]
fn rule_specs_have_unique_typed_measurements() {
    for entry in rule_registry() {
        let mut measurements = entry.measurements.clone();
        measurements.sort_unstable();
        measurements.dedup();
        assert_eq!(
            measurements.len(),
            entry.measurements.len(),
            "{:?}",
            entry.kind
        );
    }
}

#[test]
fn script_languages_are_scoped_to_parsed_detectors() {
    let long_function = rule_spec(Rule::LongFunction);
    assert!(long_function.language_capabilities.contains_key("bash"));
    assert!(
        long_function
            .language_capabilities
            .contains_key("powershell")
    );

    for kind in [
        Rule::UnusedFunction,
        Rule::DependencyCycle,
        Rule::DependencyHub,
        Rule::RepeatedErrorPattern,
        Rule::LargeType,
        Rule::LargePublicSurface,
        Rule::ImportHeavyFile,
        Rule::HappyPathOnlyTests,
        Rule::IgnoredBoundaryInput,
        Rule::DeviantEntryGuard,
        Rule::AntiGaming,
    ] {
        let entry = rule_spec(kind);
        assert!(
            !entry.language_capabilities.contains_key("bash"),
            "{kind:?}"
        );
        assert!(
            !entry.language_capabilities.contains_key("powershell"),
            "{kind:?}"
        );
    }
}

#[test]
fn detector_language_and_metric_contracts_match_implementations() {
    assert_eq!(
        rule_spec(Rule::RepeatedErrorPattern)
            .language_capabilities
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["go", "javascript", "python", "rust", "tsx", "typescript"]
    );
    assert_eq!(
        rule_spec(Rule::IgnoredBoundaryInput)
            .language_capabilities
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["go", "javascript", "python", "rust", "tsx", "typescript"]
    );
    assert_eq!(
        rule_spec(Rule::DeviantEntryGuard)
            .language_capabilities
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["javascript", "python", "tsx", "typescript"]
    );
    assert_eq!(
        rule_spec(Rule::AntiGaming)
            .language_capabilities
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "csharp",
            "go",
            "java",
            "javascript",
            "kotlin",
            "php",
            "python",
            "rust",
            "tsx",
            "typescript"
        ]
    );
    assert!(
        !rule_spec(Rule::AntiGaming)
            .language_capabilities
            .contains_key("ruby")
    );
    assert!(
        rule_spec(Rule::ImportHeavyFile)
            .language_capabilities
            .contains_key("ruby")
    );
    for kind in [
        Rule::IgnoredBoundaryInput,
        Rule::DeviantEntryGuard,
        Rule::ArchitectureContract,
    ] {
        assert!(
            !rule_spec(kind)
                .measurements
                .contains(&MetricId::FunctionLoc),
            "{kind:?} must not declare bogus FunctionLoc metric"
        );
    }
}

#[test]
fn lean_language_capabilities_match_implementations() {
    for kind in [
        Rule::LongFunction,
        Rule::LargeType,
        Rule::LargePublicSurface,
        Rule::ImportHeavyFile,
        Rule::UnusedFunction,
        Rule::DependencyCycle,
        Rule::DependencyHub,
        Rule::SimilarFunctions,
        Rule::ArchitectureContract,
    ] {
        assert!(
            rule_spec(kind).language_capabilities.contains_key("lean"),
            "lean should be enabled for {kind:?}"
        );
    }
    for kind in [
        Rule::AntiGaming,
        Rule::HappyPathOnlyTests,
        Rule::RepeatedErrorPattern,
        Rule::ExcessiveRelay,
    ] {
        assert!(
            !rule_spec(kind).language_capabilities.contains_key("lean"),
            "lean should not claim unsupported {kind:?}"
        );
    }
}

#[test]
fn deterministic_core_rules_are_stable_and_heuristics_remain_preview() {
    let expected_stable = std::collections::BTreeSet::from([
        Rule::LargeFile,
        Rule::LargeDirectory,
        Rule::LongFunction,
        Rule::ComplexFunction,
        Rule::DeepNesting,
        Rule::ManyParameters,
        Rule::LargeType,
        Rule::LargePublicSurface,
        Rule::ImportHeavyFile,
        Rule::DuplicateFile,
        Rule::DependencyCycle,
        Rule::RedefinedName,
        Rule::AntiGaming,
        Rule::ArchitectureContract,
    ]);
    assert_eq!(expected_stable.len(), 14);

    let mut actual_stable = std::collections::BTreeSet::new();
    for entry in rule_registry() {
        let expected = if expected_stable.contains(&entry.kind) {
            RuleMaturity::Stable
        } else {
            RuleMaturity::Preview
        };
        assert_eq!(
            entry.maturity, expected,
            "unexpected maturity for {:?}",
            entry.kind
        );
        for (lang, cap) in &entry.language_capabilities {
            assert_eq!(
                cap.maturity, expected,
                "language capability maturity mismatch for {:?}/{lang}",
                entry.kind
            );
        }
        if entry.maturity == RuleMaturity::Stable {
            actual_stable.insert(entry.kind);
        }
    }
    assert_eq!(actual_stable, expected_stable);
}

#[test]
fn low_module_cohesion_has_the_preview_file_contract() {
    let entry = rule_spec(Rule::LowModuleCohesion);
    assert_eq!(entry.analysis, reforge_schema::ANALYSIS_CODEBASE);
    assert_eq!(entry.family, IssueFamily::ResponsibilityDecomposition);
    assert_eq!(entry.allowed_subjects, [SubjectKind::File]);
    assert_eq!(entry.semantic_version, "1.1.0");
    assert_eq!(entry.maturity, RuleMaturity::Preview);
    assert!(!entry.default_enabled);
    assert_eq!(
        entry
            .language_capabilities
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["javascript", "python", "tsx", "typescript"]
    );
    assert_eq!(
        entry.measurements,
        [
            MetricId::FileModuleFunctionCount,
            MetricId::FileResponsibilityClusterCount,
            MetricId::FileClusteredFunctionPercent,
        ]
    );
}
