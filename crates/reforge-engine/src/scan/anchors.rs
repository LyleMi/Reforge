use std::collections::{BTreeMap, BTreeSet};

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::LanguageSpec;
use crate::model::{DetectedEvidence, DetectedSubject, RawMetrics};
use crate::pathing::normalize_control_path;

pub(super) fn assign_stable_anchors(
    detections: &mut [DetectedEvidence],
    raw_metrics: &RawMetrics,
    sources: &[SourceFile],
    parsed_sources: &[ParsedSourceFile],
    partial_parsed_sources: &[ParsedSourceFile],
) {
    if detections.is_empty() {
        return;
    }

    let relevant_paths = detections
        .iter()
        .flat_map(|detection| {
            std::iter::once(normalize_control_path(&detection.path)).chain(
                detection
                    .related_locations
                    .iter()
                    .map(|loc| normalize_control_path(&loc.path)),
            )
        })
        .collect::<BTreeSet<_>>();

    let source_by_path = sources
        .iter()
        .map(|source| {
            (
                normalize_control_path(&source.display_path),
                source.source.as_ref(),
            )
        })
        .filter(|(path, _)| relevant_paths.contains(path))
        .collect::<BTreeMap<_, _>>();
    let qualified_symbols =
        qualified_symbol_index(parsed_sources, partial_parsed_sources, &relevant_paths);
    let functions = index_symbols(
        "function",
        raw_metrics
            .functions
            .iter()
            .map(|m| (m.path.as_str(), m.name.as_str(), m.line, m.loc)),
        &qualified_symbols,
    );
    let types = index_symbols(
        "type",
        raw_metrics
            .types
            .iter()
            .map(|m| (m.path.as_str(), m.name.as_str(), m.line, m.loc)),
        &qualified_symbols,
    );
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
                location.entity_key =
                    Some(lookups.location_anchor(&location.path, Some(location.line)));
            }
        }
        detection.semantic_anchor = lookups.detection_anchor(detection);
    }
}

struct SymbolMetric {
    qualified: String,
    line: usize,
    loc: usize,
}

type QualifiedSymbolMap = BTreeMap<String, BTreeMap<(&'static str, usize, String), String>>;

struct AnchorLookups<'a> {
    functions: &'a SymbolIndex,
    types: &'a SymbolIndex,
    sources: &'a BTreeMap<String, &'a str>,
    qualified_symbols: &'a QualifiedSymbolMap,
    same_line_ordinals: BTreeMap<(crate::model::Rule, String, String, String, usize), usize>,
}

impl AnchorLookups<'_> {
    fn detection_anchor(&mut self, detection: &DetectedEvidence) -> String {
        match &detection.subject {
            DetectedSubject::File => format!("file:{}", normalize_control_path(&detection.path)),
            DetectedSubject::Symbol {
                declaration_kind,
                name,
                signature,
            } => self.direct_symbol_anchor(declaration_kind, name, signature.as_deref(), detection),
            DetectedSubject::Group => self.group_anchor(detection),
        }
    }

    fn direct_symbol_anchor(
        &mut self,
        declaration_kind: &str,
        name: &str,
        signature: Option<&str>,
        detection: &DetectedEvidence,
    ) -> String {
        let norm_path = normalize_control_path(&detection.path);
        let qualified = detection
            .line
            .map(|line| {
                qualified_name(
                    declaration_kind,
                    &norm_path,
                    line,
                    name,
                    self.qualified_symbols,
                )
            })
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
            "function" => self.functions.get(&norm_path),
            "type" => self.types.get(&norm_path),
            _ => None,
        };
        if let Some(metrics) = scope_metrics
            && let Some(line) = detection.line
        {
            let mut total_same = 0usize;
            let mut before_line = 0usize;
            for metric in metrics {
                if metric.qualified == qualified {
                    total_same += 1;
                    if metric.line < line {
                        before_line += 1;
                    }
                }
            }
            if total_same > 1 {
                let same_line_seen = self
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

    fn group_anchor(&self, detection: &DetectedEvidence) -> String {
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
                .map(|(path, line)| self.location_anchor(path, line))
                .collect::<Vec<_>>()
        };
        members.sort();
        members.dedup();
        format!("group:{}:{}", detection.kind.as_str(), members.join("|"))
    }

    fn location_anchor(&self, path: &str, line: Option<usize>) -> String {
        let norm_path = normalize_control_path(path);
        if let Some(line) = line {
            if let Some(anchor) =
                enclosing_symbol_anchor("function", &norm_path, line, self.functions)
            {
                return anchor;
            }
            if let Some(anchor) = enclosing_symbol_anchor("type", &norm_path, line, self.types) {
                return anchor;
            }
        }
        text_anchor_normalized(&norm_path, line, self.sources)
    }
}

type SymbolIndex = BTreeMap<String, Vec<SymbolMetric>>;

fn index_symbols<'a>(
    scope: &'static str,
    metrics: impl Iterator<Item = (&'a str, &'a str, usize, usize)>,
    qualified_symbols: &QualifiedSymbolMap,
) -> SymbolIndex {
    let mut files = SymbolIndex::new();
    for (path, name, line, loc) in metrics {
        let norm_path = normalize_control_path(path);
        let qualified = qualified_name(scope, &norm_path, line, name, qualified_symbols);
        files.entry(norm_path).or_default().push(SymbolMetric {
            qualified,
            line,
            loc,
        });
    }
    files
}

fn find_enclosing_symbol(metrics: &[SymbolMetric], line: usize) -> Option<&SymbolMetric> {
    metrics
        .iter()
        .filter(|metric| metric.line <= line && line < metric.line + metric.loc.max(1))
        .max_by_key(|metric| metric.line)
}

fn enclosing_symbol_anchor(
    scope: &str,
    norm_path: &str,
    line: usize,
    index: &SymbolIndex,
) -> Option<String> {
    let metrics = index.get(norm_path)?;
    let selected = find_enclosing_symbol(metrics, line)?;
    let ordinal = metrics
        .iter()
        .filter(|metric| metric.line <= selected.line && metric.qualified == selected.qualified)
        .count();
    Some(format!(
        "{scope}:{norm_path}::{}#{ordinal}",
        selected.qualified
    ))
}

fn text_anchor_normalized(
    norm_path: &str,
    line: Option<usize>,
    sources: &BTreeMap<String, &str>,
) -> String {
    let Some(source) = sources.get(norm_path) else {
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
    norm_path: &str,
    line: usize,
    name: &str,
    qualified_symbols: &QualifiedSymbolMap,
) -> String {
    let normalized = normalize_whitespace(name);
    let static_scope = match scope {
        "function" => Some("function"),
        "type" => Some("type"),
        _ => None,
    };
    static_scope
        .and_then(|s| {
            qualified_symbols
                .get(norm_path)
                .and_then(|file_map| file_map.get(&(s, line, normalized.clone())))
        })
        .cloned()
        .unwrap_or(normalized)
}

fn qualified_symbol_index(
    parsed_sources: &[ParsedSourceFile],
    partial_parsed_sources: &[ParsedSourceFile],
    relevant_paths: &BTreeSet<String>,
) -> QualifiedSymbolMap {
    let mut index = QualifiedSymbolMap::new();
    for parsed in parsed_sources.iter().chain(partial_parsed_sources.iter()) {
        let norm_path = normalize_control_path(&parsed.file.display_path);
        if !relevant_paths.contains(&norm_path) {
            continue;
        }
        let file_map = index.entry(norm_path).or_default();
        collect_qualified_symbols(
            parsed.tree.root_node(),
            parsed.family.spec(),
            parsed.file.source.as_ref(),
            file_map,
        );
    }
    index
}

fn collect_qualified_symbols(
    node: tree_sitter::Node<'_>,
    spec: &'static LanguageSpec,
    source: &str,
    file_map: &mut BTreeMap<(&'static str, usize, String), String>,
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
        let normalized_name = normalize_whitespace(&name);
        segments.push(normalized_name.clone());
        file_map.insert(
            (scope, node.start_position().row + 1, normalized_name),
            segments.join("::"),
        );
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_qualified_symbols(child, spec, source, file_map);
    }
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
        let partial_outcome = crate::index::parse_source_file_preserving_partial(SourceFile::new(
            "src/partial.rs",
            "struct Partial;\nimpl Partial {\n    fn method(&self) {}\n}\nfn broken( {\n",
        ))
        .unwrap();
        assert!(partial_outcome.has_syntax_error);
        let partial = vec![partial_outcome.parsed.unwrap()];
        let mut all_relevant = relevant;
        all_relevant.insert("src/partial.rs".to_string());
        let index = qualified_symbol_index(&parsed, &partial, &all_relevant);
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
            ("function", "src/partial.rs", 3, "method", "Partial::method"),
        ] {
            assert_eq!(
                index
                    .get(path)
                    .and_then(|m| m.get(&(scope, line, name.to_owned())))
                    .map(String::as_str),
                Some(expected)
            );
        }
        assert!(!index.get("src/lib.rs").is_some_and(|m| m.contains_key(&(
            "type",
            2,
            "Foo".to_owned()
        ))));

        let sources = BTreeMap::from([(
            "src/a.rs".to_string(),
            "let  x = 1;\n\n   let x   =   1;\nempty\n\n",
        )]);
        assert_eq!(
            text_anchor_normalized("src/a.rs", Some(1), &sources),
            "text:src/a.rs:let x = 1;#1"
        );
        assert_eq!(
            text_anchor_normalized("src/a.rs", Some(3), &sources),
            "text:src/a.rs:let x = 1;#2"
        );
        assert_eq!(
            text_anchor_normalized("src/a.rs", Some(2), &sources),
            "text-blank:src/a.rs#1"
        );
        assert_eq!(
            text_anchor_normalized("src/a.rs", Some(4), &sources),
            "text:src/a.rs:empty#1"
        );
        assert_eq!(
            text_anchor_normalized("src/a.rs", Some(5), &sources),
            "text-blank:src/a.rs#2"
        );
    }
}
