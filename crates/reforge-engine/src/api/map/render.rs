use super::WorkspaceMap;

pub fn render_markdown(map: &WorkspaceMap) -> String {
    let mut out = String::new();
    let s = &map.summary;
    out.push_str("# Reforge Workspace Map\n\n");
    out.push_str(&format!(
        "- **Scanned files**: {} | **Resources**: {} ({} flagged) | **Routes**: {} ({} flagged)\n",
        s.scanned_files,
        s.resource_count,
        s.flagged_resource_count,
        s.route_count,
        s.flagged_route_count
    ));
    out.push_str(&format!(
        "- **CLI flags**: {} ({} unused) | **Overlapping vocabularies**: {} | **Constant conflicts**: {} | **Dependency cycles**: {}\n",
        s.cli_flag_count, s.unused_cli_flag_count, s.overlapping_vocabulary_count, s.constant_conflict_count, s.dependency_cycle_count
    ));
    let cov = &map.coverage;
    let status = match cov.status {
        reforge_schema::CoverageStatus::Observed => "observed",
        reforge_schema::CoverageStatus::Partial => "partial",
        reforge_schema::CoverageStatus::Unsupported => "unsupported",
        reforge_schema::CoverageStatus::NotApplicable => "not_applicable",
    };
    out.push_str(&format!(
        "- **Coverage**: `{status}` ({} analyzed / {} discovered, {} parsed, {} parse failures, {} source failures)\n",
        cov.analyzed_files,
        cov.discovered_files,
        cov.parsed_files,
        cov.parse_failures,
        cov.source_failures
    ));
    for limitation in &cov.limitations {
        out.push_str(&format!(
            "  - Limitation `{}` ({}): {}\n",
            limitation.code, limitation.count, limitation.message
        ));
    }
    out.push('\n');

    render_resources(&mut out, map);
    render_boundaries(&mut out, map);
    render_vocabularies_and_constants(&mut out, map);
    render_topology(&mut out, map);
    out
}

fn render_resources(out: &mut String, map: &WorkspaceMap) {
    out.push_str("## 1. Resource Ownership Map\n\n");
    if map.resources.is_empty() {
        out.push_str(
            "_No SQL tables, structured state files, or environment variables observed._\n\n",
        );
        return;
    }
    out.push_str("| Resource | Flags | Writers | Readers |\n| --- | --- | --- | --- |\n");
    for row in map.resources.iter().take(40) {
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            row.resource,
            compact_list(&row.flags, row.flags.len()),
            compact_list(&row.writers, 3),
            compact_list(&row.readers, 3)
        ));
    }
    out.push('\n');
}

fn render_boundaries(out: &mut String, map: &WorkspaceMap) {
    out.push_str("## 2. Boundary & Entry Effect Matrix\n\n");
    if !map.boundaries.is_empty() {
        out.push_str("| Method | Route | Handler | Location | Guards | Writes | Flags |\n| --- | --- | --- | --- | --- | --- | --- |\n");
        for row in map.boundaries.iter().take(50) {
            out.push_str(&format!(
                "| `{}` | `{}` | `{}` | `{}` | {} | {} | {} |\n",
                row.method,
                row.route,
                row.handler,
                row.location,
                compact_list(&row.guards, 3),
                compact_list(&row.writes, 2),
                compact_list(&row.flags, row.flags.len())
            ));
        }
        out.push('\n');
    }
    if !map.unused_cli_flags.is_empty() {
        out.push_str("### Potentially Unused CLI Flags\n\n");
        for item in map.unused_cli_flags.iter().take(20) {
            out.push_str(&format!("- `{}` at `{}`\n", item.flag, item.location));
        }
        out.push('\n');
    }
    if map.boundaries.is_empty() && map.unused_cli_flags.is_empty() {
        out.push_str("_No HTTP routes or unused CLI flags observed._\n\n");
    }
}

fn render_vocabularies_and_constants(out: &mut String, map: &WorkspaceMap) {
    out.push_str("## 3. Vocabulary & Defaults Ledger\n\n");
    if !map.vocabularies.is_empty() {
        out.push_str("### Overlapping String Vocabularies\n\n");
        for cluster in map.vocabularies.iter().take(20) {
            out.push_str(&format!(
                "- Shared tokens `{}` across: {}\n",
                cluster.shared_tokens.join(", "),
                cluster.locations.join("; ")
            ));
        }
        out.push('\n');
    }
    if !map.constant_conflicts.is_empty() {
        out.push_str("### Conflicting Cross-File Constants\n\n");
        for conflict in map.constant_conflicts.iter().take(20) {
            out.push_str(&format!(
                "- `{}`: {}\n",
                conflict.name,
                conflict.values.join(" | ")
            ));
        }
        out.push('\n');
    }
    if map.vocabularies.is_empty() && map.constant_conflicts.is_empty() {
        out.push_str(
            "_No overlapping vocabularies or conflicting cross-file constants observed._\n\n",
        );
    }
}

fn render_topology(out: &mut String, map: &WorkspaceMap) {
    out.push_str("## 4. Module Dependency & Hotspot Topology\n\n");
    if !map.dependency_cycles.is_empty() {
        out.push_str("### Dependency Cycles\n\n");
        for cycle in &map.dependency_cycles {
            out.push_str(&format!("- {}\n", cycle.join(" -> ")));
        }
        out.push('\n');
    }
    if !map.dependency_hubs.is_empty() {
        out.push_str(
            "### Top Dependency Hubs\n\n| File | Fan-In | Fan-Out |\n| --- | ---: | ---: |\n",
        );
        for hub in map.dependency_hubs.iter().take(10) {
            out.push_str(&format!(
                "| `{}` | {} | {} |\n",
                hub.path, hub.fan_in, hub.fan_out
            ));
        }
        out.push('\n');
    }
    if !map.largest_files.is_empty() {
        out.push_str("### Largest Source Files\n\n| File | LOC |\n| --- | ---: |\n");
        for file in map.largest_files.iter().take(10) {
            out.push_str(&format!("| `{}` | {} |\n", file.path, file.loc));
        }
        out.push('\n');
    }
}

fn compact_list(items: &[String], limit: usize) -> String {
    if items.is_empty() {
        return "-".to_string();
    }
    if items.len() <= limit {
        return items.join(", ");
    }
    format!(
        "{} (+{} more)",
        items[..limit].join(", "),
        items.len() - limit
    )
}
