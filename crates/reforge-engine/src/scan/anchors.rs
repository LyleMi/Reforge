use std::collections::{BTreeMap, BTreeSet};

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::LanguageSpec;
use crate::model::{DetectedEvidence, DetectedSubject, RawMetrics};

pub(super) fn assign_stable_anchors(
    detections: &mut [DetectedEvidence],
    raw_metrics: &RawMetrics,
    sources: &[SourceFile],
    parsed_sources: &[ParsedSourceFile],
) {
    if detections.is_empty() {
        return;
    }

    let relevant_paths = detections
        .iter()
        .flat_map(|detection| {
            std::iter::once(normalize_anchor_path(&detection.path)).chain(
                detection
                    .related_locations
                    .iter()
                    .map(|loc| normalize_anchor_path(&loc.path)),
            )
        })
        .collect::<BTreeSet<_>>();

    let source_by_path = sources
        .iter()
        .map(|source| {
            (
                normalize_anchor_path(&source.display_path),
                source.source.as_ref(),
            )
        })
        .filter(|(path, _)| relevant_paths.contains(path))
        .collect::<BTreeMap<_, _>>();
    let qualified_symbols = qualified_symbol_index(parsed_sources, &relevant_paths);
    let functions = index_symbols(raw_metrics.functions.iter().map(|metric| {
        (
            normalize_anchor_path(&metric.path),
            SymbolMetric {
                name: &metric.name,
                line: metric.line,
                loc: metric.loc,
            },
        )
    }));
    let types = index_symbols(raw_metrics.types.iter().map(|metric| {
        (
            normalize_anchor_path(&metric.path),
            SymbolMetric {
                name: &metric.name,
                line: metric.line,
                loc: metric.loc,
            },
        )
    }));
    let mut lookups = AnchorLookups {
        functions: &functions,
        types: &types,
        sources: &source_by_path,
        qualified_symbols: &qualified_symbols,
        same_line_ordinals: BTreeMap::new(),
    };
    for detection in detections {
        for location in &mut detection.related_locations {
            if location.entity_key.is_none() {
                location.entity_key = Some(location_anchor(
                    &location.path,
                    Some(location.line),
                    &lookups,
                ));
            }
        }
        detection.semantic_anchor = detection_anchor(detection, &mut lookups);
    }
}

fn detection_anchor(detection: &DetectedEvidence, lookups: &mut AnchorLookups<'_>) -> String {
    match &detection.subject {
        DetectedSubject::Repository => {
            format!("repository:{}", detection.kind.as_str())
        }
        DetectedSubject::Directory => {
            format!("directory:{}", normalize_anchor_path(&detection.path))
        }
        DetectedSubject::File => format!("file:{}", normalize_anchor_path(&detection.path)),
        DetectedSubject::Symbol {
            declaration_kind,
            name,
            signature,
        } => direct_symbol_anchor(
            declaration_kind,
            name,
            signature.as_deref(),
            detection,
            lookups,
        ),
        DetectedSubject::Group => group_anchor(detection, lookups),
    }
}

fn direct_symbol_anchor(
    declaration_kind: &str,
    name: &str,
    signature: Option<&str>,
    detection: &DetectedEvidence,
    lookups: &mut AnchorLookups<'_>,
) -> String {
    let norm_path = normalize_anchor_path(&detection.path);
    let qualified = detection
        .line
        .and_then(|line| {
            lookups
                .qualified_symbols
                .get(&symbol_key(declaration_kind, &norm_path, line, name))
        })
        .cloned()
        .unwrap_or_else(|| normalize_whitespace(name));
    let base = format!(
        "{}:{}:{}::{}:{}",
        detection.language,
        declaration_kind,
        norm_path,
        qualified,
        signature.unwrap_or("declaration")
    );
    // Disambiguate colliding declarations (e.g. multiple `<anonymous>` arrows or
    // overloaded methods in one file) using their static AST declaration ordinal
    // so fixing one symbol never mutates another symbol's anchor.
    let scope_metrics = match declaration_kind {
        "function" => lookups.functions.get(&norm_path),
        "type" => lookups.types.get(&norm_path),
        _ => None,
    };
    if let Some(metrics) = scope_metrics
        && let Some(line) = detection.line
    {
        let mut total_same = 0usize;
        let mut before_line = 0usize;
        for metric in metrics {
            if qualified_name(
                declaration_kind,
                &norm_path,
                metric.line,
                metric.name,
                lookups.qualified_symbols,
            ) == qualified
            {
                total_same += 1;
                if metric.line < line {
                    before_line += 1;
                }
            }
        }
        if total_same > 1 {
            let same_line_seen = lookups
                .same_line_ordinals
                .entry((
                    detection.kind,
                    norm_path,
                    declaration_kind.to_string(),
                    qualified,
                    line,
                ))
                .or_insert(0);
            *same_line_seen += 1;
            return format!("{base}#{}", before_line + *same_line_seen);
        }
    }
    base
}

#[derive(Clone, Copy)]
struct SymbolMetric<'a> {
    name: &'a str,
    line: usize,
    loc: usize,
}

struct AnchorLookups<'a> {
    functions: &'a SymbolIndex<'a>,
    types: &'a SymbolIndex<'a>,
    sources: &'a BTreeMap<String, &'a str>,
    qualified_symbols: &'a BTreeMap<String, String>,
    same_line_ordinals: BTreeMap<(crate::model::Rule, String, String, String, usize), usize>,
}

type SymbolIndex<'a> = BTreeMap<String, Vec<SymbolMetric<'a>>>;

fn index_symbols<'a>(metrics: impl Iterator<Item = (String, SymbolMetric<'a>)>) -> SymbolIndex<'a> {
    let mut files = BTreeMap::<String, Vec<_>>::new();
    for (path, metric) in metrics {
        files.entry(path).or_default().push(metric);
    }
    files
}

fn symbol_anchor<'a>(
    scope: &str,
    path: &str,
    line: Option<usize>,
    metrics: &[SymbolMetric<'a>],
    lookups: &AnchorLookups<'_>,
) -> String {
    let norm_path = normalize_anchor_path(path);
    let selected = line.and_then(|line| {
        metrics
            .iter()
            .filter(|metric| metric.line <= line && line < metric.line + metric.loc.max(1))
            .max_by_key(|metric| metric.line)
            .copied()
            .or_else(|| metrics.iter().find(|metric| metric.line == line).copied())
    });
    let Some(selected) = selected else {
        return format!(
            "{scope}:{norm_path}:{}",
            text_anchor(&norm_path, line, lookups.sources)
        );
    };
    let qualified = qualified_name(
        scope,
        &norm_path,
        selected.line,
        selected.name,
        lookups.qualified_symbols,
    );
    let ordinal = metrics
        .iter()
        .filter(|metric| {
            metric.line <= selected.line
                && qualified_name(
                    scope,
                    &norm_path,
                    metric.line,
                    metric.name,
                    lookups.qualified_symbols,
                ) == qualified
        })
        .count();
    format!("{scope}:{norm_path}::{qualified}#{ordinal}")
}

fn group_anchor(detection: &DetectedEvidence, lookups: &AnchorLookups<'_>) -> String {
    let mut members = if !detection.related_locations.is_empty()
        && detection
            .related_locations
            .iter()
            .all(|location| location.entity_key.is_some())
    {
        detection
            .related_locations
            .iter()
            .filter_map(|location| location.entity_key.clone())
            .collect::<Vec<_>>()
    } else {
        std::iter::once((detection.path.as_str(), detection.line))
            .chain(
                detection
                    .related_locations
                    .iter()
                    .map(|location| (location.path.as_str(), Some(location.line))),
            )
            .map(|(path, line)| location_anchor(path, line, lookups))
            .collect::<Vec<_>>()
    };
    members.sort();
    members.dedup();
    format!("group:{}:{}", detection.kind.as_str(), members.join("|"))
}

fn location_anchor(path: &str, line: Option<usize>, lookups: &AnchorLookups<'_>) -> String {
    let norm_path = normalize_anchor_path(path);
    let functions = lookups
        .functions
        .get(&norm_path)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if line.is_some_and(|line| {
        functions
            .iter()
            .any(|metric| metric.line <= line && line < metric.line + metric.loc.max(1))
    }) {
        return symbol_anchor("function", &norm_path, line, functions, lookups);
    }
    let types = lookups
        .types
        .get(&norm_path)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if line.is_some_and(|line| {
        types
            .iter()
            .any(|metric| metric.line <= line && line < metric.line + metric.loc.max(1))
    }) {
        return symbol_anchor("type", &norm_path, line, types, lookups);
    }
    text_anchor(&norm_path, line, lookups.sources)
}

fn text_anchor(path: &str, line: Option<usize>, sources: &BTreeMap<String, &str>) -> String {
    let norm_path = normalize_anchor_path(path);
    let Some(source) = sources.get(&norm_path) else {
        return format!("text:{norm_path}:unavailable");
    };
    let line_index = line.unwrap_or(1).saturating_sub(1);
    let target = source.lines().nth(line_index).map(normalize_whitespace);
    match target.as_deref() {
        None => format!("text-eof:{norm_path}#{line_index}"),
        Some("") => {
            let ordinal = source
                .lines()
                .take(line_index + 1)
                .filter(|candidate| candidate.trim().is_empty())
                .count();
            format!("text-blank:{norm_path}#{ordinal}")
        }
        Some(content) => {
            let ordinal = source
                .lines()
                .take(line_index + 1)
                .filter(|candidate| normalized_whitespace_eq(candidate, content))
                .count();
            format!("text:{norm_path}:{content}#{ordinal}")
        }
    }
}

fn normalized_whitespace_eq(raw: &str, normalized_target: &str) -> bool {
    raw.split_whitespace()
        .eq(normalized_target.split_whitespace())
}

fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn qualified_name(
    scope: &str,
    path: &str,
    line: usize,
    name: &str,
    qualified_symbols: &BTreeMap<String, String>,
) -> String {
    qualified_symbols
        .get(&symbol_key(scope, path, line, name))
        .cloned()
        .unwrap_or_else(|| normalize_whitespace(name))
}

fn qualified_symbol_index(
    parsed_sources: &[ParsedSourceFile],
    relevant_paths: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    let mut index = BTreeMap::new();
    for parsed in parsed_sources {
        if !relevant_paths.contains(&normalize_anchor_path(&parsed.file.display_path)) {
            continue;
        }
        collect_qualified_symbols(
            parsed.tree.root_node(),
            parsed.family.spec(),
            parsed.file.source.as_ref(),
            &parsed.file.display_path,
            &mut index,
        );
    }
    index
}

fn collect_qualified_symbols(
    node: tree_sitter::Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    path: &str,
    index: &mut BTreeMap<String, String>,
) {
    let symbol = if let Some(callable) = spec.extract_callable(node, source) {
        callable.name.map(|name| ("function", name))
    } else {
        spec.extract_type_name(node, source)
            .map(|name| ("type", name))
    };

    if let Some((scope, name)) = symbol {
        let mut segments = Vec::new();
        let mut parent = node.parent();
        while let Some(container) = parent {
            if let Some(segment) = spec.extract_container_name(container, source) {
                segments.push(normalize_whitespace(&segment));
            }
            parent = container.parent();
        }
        segments.reverse();
        segments.push(normalize_whitespace(&name));
        index.insert(
            symbol_key(scope, path, node.start_position().row + 1, &name),
            segments.join("::"),
        );
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_qualified_symbols(child, spec, source, path, index);
    }
}

fn symbol_key(scope: &str, path: &str, line: usize, name: &str) -> String {
    format!(
        "{scope}\0{}\0{line}\0{}",
        normalize_anchor_path(path),
        normalize_whitespace(name)
    )
}

fn normalize_anchor_path(path: &str) -> String {
    crate::pathing::normalize_path_text(path)
        .trim_start_matches("./")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::parse_source_file;

    #[test]
    fn builds_qualified_symbol_and_text_anchors() {
        let cases = [
            (
                "src/lib.rs",
                "struct Foo { x: i32 }\nfn make() -> Foo { Foo { x: { fn inner() {} 1 } } }\nimpl Foo { fn method(&self) {} }\n",
            ),
            (
                "src/app.ts",
                "class Service {\n  run() { return { handler: () => 1 }; }\n}\n",
            ),
            (
                "src/Main.lean",
                "structure Point where\n  x : Nat\ndef add (a b : Nat) : Nat := a + b\n",
            ),
            (
                "src/Service.cs",
                "namespace Core.App { public class Worker { public void Run() {} } }\n",
            ),
        ];
        let parsed: Vec<_> = cases
            .iter()
            .map(|(p, s)| parse_source_file(SourceFile::new(p, s)).unwrap().unwrap())
            .collect();
        let relevant: BTreeSet<String> = cases.iter().map(|(p, _)| (*p).to_string()).collect();
        let index = qualified_symbol_index(&parsed, &relevant);
        for (scope, path, line, name, expected) in [
            ("function", "src/lib.rs", 2, "inner", "inner"),
            ("function", "src/lib.rs", 3, "method", "Foo::method"),
            ("function", "src/app.ts", 2, "handler", "Service::handler"),
            ("type", "src/Main.lean", 1, "Point", "Point"),
            ("function", "src/Main.lean", 3, "add", "add"),
            (
                "function",
                "src/Service.cs",
                1,
                "Run",
                "Core.App::Worker::Run",
            ),
        ] {
            assert_eq!(
                index
                    .get(&symbol_key(scope, path, line, name))
                    .map(String::as_str),
                Some(expected)
            );
        }
        assert!(!index.contains_key(&symbol_key("type", "src/lib.rs", 2, "Foo")));

        let sources = BTreeMap::from([(
            "src/a.rs".to_string(),
            "let  x = 1;\n\n   let x   =   1;\nempty\n\n",
        )]);
        assert_eq!(
            text_anchor("src/a.rs", Some(1), &sources),
            "text:src/a.rs:let x = 1;#1"
        );
        assert_eq!(
            text_anchor("src/a.rs", Some(3), &sources),
            "text:src/a.rs:let x = 1;#2"
        );
        assert_eq!(
            text_anchor("src/a.rs", Some(2), &sources),
            "text-blank:src/a.rs#1"
        );
        assert_eq!(
            text_anchor("src/a.rs", Some(4), &sources),
            "text:src/a.rs:empty#1"
        );
        assert_eq!(
            text_anchor("src/a.rs", Some(5), &sources),
            "text-blank:src/a.rs#2"
        );
    }
}
