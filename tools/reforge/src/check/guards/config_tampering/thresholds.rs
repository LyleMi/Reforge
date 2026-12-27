use crate::configuration::{
    default_config, effective_config_with_preset, preset_thresholds, value_at,
};

use super::super::{GuardAlert, guard_finding};
use super::{ConfigDiff, find_line_number};
use crate::check::rules::CONFIG_TAMPERING_RULE;
use crate::check::hints::CheckFinding;

struct ThresholdComparison<'a> {
    old_raw: &'a toml::Value,
    new_raw: &'a toml::Value,
    old_effective: &'a toml::Value,
    new_effective: &'a toml::Value,
}

pub(super) fn check_threshold_relaxations(diff: &ConfigDiff<'_>, out: &mut Vec<CheckFinding>) {
    let (Ok(old_effective), Ok(new_effective)) = (
        effective_config_with_preset(diff.old_toml),
        effective_config_with_preset(diff.new_toml),
    ) else {
        return;
    };
    let cmp = ThresholdComparison {
        old_raw: diff.old_toml,
        new_raw: diff.new_toml,
        old_effective: &old_effective,
        new_effective: &new_effective,
    };

    for &(full_key, _) in preset_thresholds("balanced").integers {
        evaluate_threshold_key(diff, &cmp, full_key, true, out);
    }
    for full_key in [
        "codebase.min-duplicate-file-lines",
        "codebase.function-similarity",
    ] {
        evaluate_threshold_key(diff, &cmp, full_key, true, out);
    }

    let defaults: toml::Value =
        toml::from_str(default_config()).expect("built-in configuration must be valid");
    for section in ["dataflow.relay", "dataflow.fan-out"] {
        for key in table_keys(&defaults, section) {
            let full_key = format!("{section}.{key}");
            evaluate_threshold_key(diff, &cmp, &full_key, true, out);
        }
    }
    for key in table_keys(&defaults, "dataflow.search") {
        let full_key = format!("dataflow.search.{key}");
        evaluate_threshold_key(diff, &cmp, &full_key, false, out);
    }
}

fn table_keys(config: &toml::Value, path: &str) -> Vec<String> {
    value_at(config, path)
        .and_then(toml::Value::as_table)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default()
}

fn evaluate_threshold_key(
    diff: &ConfigDiff<'_>,
    cmp: &ThresholdComparison<'_>,
    full_key: &str,
    higher_is_relaxed: bool,
    out: &mut Vec<CheckFinding>,
) {
    if value_at(cmp.old_raw, full_key).is_none() && value_at(cmp.new_raw, full_key).is_none() {
        return;
    }
    let (Some(old_val), Some(new_val)) = (
        numeric_at(cmp.old_effective, full_key),
        numeric_at(cmp.new_effective, full_key),
    ) else {
        return;
    };
    let relaxed = if higher_is_relaxed {
        new_val > old_val + 1e-12
    } else {
        new_val + 1e-12 < old_val
    };
    if !relaxed {
        return;
    }
    let short_key = full_key.rsplit('.').next().unwrap_or(full_key);
    let line = find_line_number(&diff.view, &[short_key]);
    out.push(guard_finding(GuardAlert {
        rule: CONFIG_TAMPERING_RULE,
        kind: "threshold_relaxed",
        path: diff.view.display_path,
        line,
        message: format!(
            "Config diff in {}:{} relaxes threshold `{short_key}` from {} to {}",
            diff.view.display_path,
            line,
            format_number(old_val),
            format_number(new_val),
        ),
        action: "Fix the structural issue instead of raising thresholds in reforge.toml, or pass --allow-config-changes after human review.",
    }));
}

fn format_number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value}")
    }
}

fn numeric_at(config: &toml::Value, path: &str) -> Option<f64> {
    let value = value_at(config, path)?;
    value
        .as_float()
        .or_else(|| value.as_integer().map(|n| n as f64))
}
