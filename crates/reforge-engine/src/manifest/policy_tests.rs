use super::*;

#[test]
fn registry_covers_every_executable_rule_once() {
    let registry = rule_registry();
    assert_eq!(registry.len(), Rule::ALL.len());
    for (index, &kind) in Rule::ALL.iter().enumerate() {
        assert_eq!(registry[index].kind, kind);
        assert_eq!(rule_spec(kind).kind, kind);
        assert_eq!(rule_spec(kind).rule, kind.rule_id());
        assert_eq!(Rule::from_rule_id(rule_spec(kind).rule), Some(kind));
    }
    assert_eq!(
        registry
            .iter()
            .map(|entry| entry.analysis)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([reforge_schema::ANALYSIS_CODEBASE])
    );
    assert!(registry.iter().all(|entry| {
        !entry.rule.is_empty()
            && !entry.description.is_empty()
            && !entry.family.guidance().is_empty()
            && !entry.language_capabilities().is_empty()
    }));
}

#[test]
fn rules_and_families_are_unique_within_their_contracts() {
    let registry = rule_registry();
    let rules = registry
        .iter()
        .map(|entry| entry.rule)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(rules.len(), registry.len());

    let families = registry
        .iter()
        .map(|entry| entry.family.id())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(families.len(), 5);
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
        let mut measurements = entry.measurements.to_vec();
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
fn detector_language_and_metric_contracts_match_implementations() {
    assert_eq!(
        rule_spec(Rule::AntiGaming)
            .language_capabilities()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "csharp",
            "go",
            "java",
            "javascript",
            "python",
            "rust",
            "tsx",
            "typescript"
        ]
    );
    assert!(
        !rule_spec(Rule::ArchitectureContract)
            .measurements
            .contains(&MetricId::FunctionLoc),
        "ArchitectureContract must not declare bogus FunctionLoc metric"
    );
}

#[test]
fn lean_language_capabilities_match_implementations() {
    for kind in [
        Rule::LongFunction,
        Rule::LargeType,
        Rule::DependencyCycle,
        Rule::ArchitectureContract,
        Rule::ArtificialFragmentation,
    ] {
        assert!(
            rule_spec(kind).supports_language("lean"),
            "lean should be enabled for {kind:?}"
        );
    }
    assert!(
        !rule_spec(Rule::AntiGaming).supports_language("lean"),
        "lean should not claim unsupported AntiGaming"
    );
}

#[test]
fn all_core_rules_are_stable() {
    let expected_stable = std::collections::BTreeSet::from([
        Rule::LargeFile,
        Rule::LongFunction,
        Rule::ComplexFunction,
        Rule::DeepNesting,
        Rule::LargeType,
        Rule::DuplicateFile,
        Rule::DependencyCycle,
        Rule::RedefinedName,
        Rule::AntiGaming,
        Rule::ArchitectureContract,
        Rule::ArtificialFragmentation,
    ]);
    assert_eq!(expected_stable.len(), 11);

    let mut actual_stable = std::collections::BTreeSet::new();
    for entry in rule_registry() {
        assert_eq!(
            entry.maturity,
            RuleMaturity::Stable,
            "unexpected maturity for {:?}",
            entry.kind
        );
        for (lang, cap) in &entry.language_capabilities() {
            assert_eq!(
                cap.maturity,
                RuleMaturity::Stable,
                "language capability maturity mismatch for {:?}/{lang}",
                entry.kind
            );
        }
        actual_stable.insert(entry.kind);
    }
    assert_eq!(actual_stable, expected_stable);
}

#[test]
fn artificial_fragmentation_declares_stable_contract() {
    let fragmentation = rule_spec(Rule::ArtificialFragmentation);
    assert_eq!(
        fragmentation.family,
        IssueFamily::ResponsibilityDecomposition
    );
    assert_eq!(
        fragmentation.allowed_subjects,
        [SubjectKind::Symbol, SubjectKind::Group]
    );
    assert_eq!(fragmentation.observation_source, ObservationSource::Files);
    assert_eq!(
        fragmentation.measurements,
        [
            MetricId::TypeMemberCount,
            MetricId::GroupSize,
            MetricId::FragmentedClusterCouplingPercent,
        ]
    );
}

#[test]
fn ast_requirement_is_false_only_for_text_only_file_rules() {
    let non_ast: std::collections::BTreeSet<Rule> = rule_registry()
        .iter()
        .filter(|spec| !spec.requires_ast)
        .map(|spec| spec.kind)
        .collect();
    assert_eq!(
        non_ast,
        std::collections::BTreeSet::from([Rule::LargeFile, Rule::DuplicateFile])
    );
}

#[test]
fn ast_requiring_file_rules_report_syntax_ast_capability_instead_of_file_inventory() {
    for spec in rule_registry() {
        for (lang, cap) in &spec.language_capabilities() {
            if spec.requires_ast {
                assert!(
                    !cap.capabilities.iter().any(|c| c == "file_inventory"),
                    "AST-requiring rule {:?}/{lang} must not report only file_inventory: {:?}",
                    spec.kind,
                    cap.capabilities
                );
                if spec.observation_source == ObservationSource::Files {
                    assert_eq!(
                        cap.capabilities,
                        vec!["syntax_ast"],
                        "{:?}/{lang}",
                        spec.kind
                    );
                }
            } else if spec.observation_source == ObservationSource::Files {
                assert_eq!(
                    cap.capabilities,
                    vec!["file_inventory"],
                    "{:?}/{lang}",
                    spec.kind
                );
            }
        }
    }
}
