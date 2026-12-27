use std::path::Path;
use std::process::Command;

/// Return the Git HEAD revision used by the public report target, if available.
///
/// Scope, configuration, policy, and per-rule evaluation provenance are
/// computed separately in `api::report::provenance`.
pub(crate) fn git_revision(root: &Path) -> Option<String> {
    let root = crate::pathing::strip_verbatim_prefix(root);
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}
