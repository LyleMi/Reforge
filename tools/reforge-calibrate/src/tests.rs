use std::collections::BTreeSet;
use std::path::Path;

use reforge_engine::api::{Analysis, Config};

use super::*;
use crate::model::{PacketSite, ReviewPacket};
use crate::packet::{packet_digest, site_id};

fn packet_site(repository_bucket: &str) -> PacketSite {
    let summary = serde_json::json!({"path": "src/lib.rs", "line": 10});
    PacketSite {
        id: site_id(
            "reforge.codebase.large_file",
            "rust",
            repository_bucket,
            &summary,
        )
        .unwrap(),
        rule: "reforge.codebase.large_file".into(),
        language: "rust".into(),
        repository_bucket: repository_bucket.into(),
        candidate: true,
        quiet: false,
        detected: Some(true),
        fixture_expected: Some(true),
        unsupported_expected: false,
        summary,
    }
}

fn packet(sites: Vec<PacketSite>) -> ReviewPacket {
    ReviewPacket {
        packet_schema_version: 1,
        packet_digest: packet_digest(&sites).unwrap(),
        sites,
    }
}

#[test]
fn wilson_lower_bound_is_conservative() {
    assert!(statistics::wilson_lower(40, 40) > 0.91);
    assert!(statistics::wilson_lower(36, 40) < 0.80);
    assert_eq!(statistics::wilson_lower(0, 0), 0.0);
}

#[test]
fn agreement_and_kappa_are_independent() {
    let pairs = [
        (true, true, true),
        (false, false, false),
        (true, false, false),
    ];
    assert_eq!(statistics::agreement(&pairs), 2.0 / 3.0);
    assert!(statistics::kappa(&pairs) < statistics::agreement(&pairs));
}

#[test]
fn gwets_ac1_and_pabak_resolve_high_prevalence_kappa_paradox() {
    // 38 TT, 1 TF, 1 FT -> 95% raw agreement, high prevalence (97.5% positive)
    let mut pairs = vec![(true, true, true); 38];
    pairs.push((true, false, false));
    pairs.push((false, true, false));

    let raw = statistics::agreement(&pairs);
    let cohens_kappa = statistics::kappa(&pairs);
    let ac1 = statistics::gwets_ac1(&pairs);
    let pabak = statistics::pabak(&pairs);

    assert!((raw - 0.95).abs() < 1e-9);
    assert!(cohens_kappa < 0.0, "Cohen's kappa suffers prevalence paradox: {cohens_kappa}");
    assert!(ac1 > 0.94, "Gwet's AC1 should stay high under 95% agreement: {ac1}");
    assert!((pabak - 0.90).abs() < 1e-9, "PABAK should be 0.90: {pabak}");
}

#[test]
fn gwets_ac1_and_pabak_reject_random_chance_agreement() {
    let mut pairs = Vec::new();
    pairs.extend([(true, true, true); 10]);
    pairs.extend([(true, false, false); 10]);
    pairs.extend([(false, true, false); 10]);
    pairs.extend([(false, false, false); 10]);

    assert!((statistics::agreement(&pairs) - 0.5).abs() < 1e-9);
    assert!(statistics::gwets_ac1(&pairs).abs() < 1e-9);
    assert!(statistics::pabak(&pairs).abs() < 1e-9);
}

#[test]
fn packet_digest_detects_site_mutation() {
    let mut packet = packet(vec![packet_site("repository-a")]);
    packet.sites[0].candidate = false;
    assert!(validation::validate_packet(&packet).is_err());
}

#[test]
fn packet_rejects_duplicate_and_overlapping_sites() {
    let duplicate = packet(vec![
        packet_site("repository-a"),
        packet_site("repository-a"),
    ]);
    assert!(validation::validate_packet(&duplicate).is_err());

    let mut overlapping_site = packet_site("repository-a");
    overlapping_site.quiet = true;
    let overlapping = packet(vec![overlapping_site]);
    assert!(validation::validate_packet(&overlapping).is_err());
}

#[test]
fn calibration_config_enables_all_registered_rules() {
    let config_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../calibration/reforge.toml");
    let raw = std::fs::read_to_string(&config_path).unwrap();
    Config::parse_toml(&raw).expect("calibration/reforge.toml must be valid");
    let parsed: toml::Value = toml::from_str(&raw).unwrap();
    let configured: BTreeSet<String> = parsed["rules"]["enable"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    let analyses = BTreeSet::from([Analysis::Codebase, Analysis::Dataflow]);
    let registered: BTreeSet<String> = reforge_engine::api::rules(&analyses)
        .into_iter()
        .map(|entry| entry["rule"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        configured, registered,
        "calibration/reforge.toml must enable every registered rule"
    );
}
