use std::collections::BTreeSet;
use std::path::Path;

use crate::detectors::concepts::{is_useful_concept_word, normalize_word, split_identifier_words};
use crate::model::RelatedLocation;

use super::super::{Occurrence, TypeShape};

pub(in crate::detectors::drift) fn field_overlap(left: &BTreeSet<String>, right: &BTreeSet<String>) -> f64 {
    let common = left.intersection(right).count();
    if common < 3 {
        return 0.0;
    }
    common as f64 / left.len().max(right.len()) as f64
}

pub(in crate::detectors::drift) fn shared_fields(group: &[&TypeShape]) -> Vec<String> {
    let Some((first, rest)) = group.split_first() else {
        return Vec::new();
    };
    let mut fields = first.fields.clone();
    for shape in rest {
        fields.retain(|field| shape.fields.contains(field));
    }
    fields.into_iter().collect()
}

pub(in crate::detectors::drift) fn concept_key(words: &[String], stop_words: &[&str], max_words: usize) -> String {
    let mut concepts = Vec::new();
    for word in words {
        let normalized = normalize_word(word);
        if !is_useful_concept_word(&normalized) || stop_words.contains(&normalized.as_str()) {
            continue;
        }
        if !concepts.contains(&normalized) {
            concepts.push(normalized);
        }
        if concepts.len() == max_words {
            break;
        }
    }

    concepts.join(" ")
}

pub(in crate::detectors::drift) fn path_words(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .flat_map(path_component_words_from_str)
        .collect()
}

pub(in crate::detectors::drift) fn path_component_words(path: &Path) -> Vec<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(path_component_words_from_str)
        .unwrap_or_default()
}

pub(in crate::detectors::drift) fn path_component_words_from_str(component: &str) -> Vec<String> {
    let without_extension = component
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(component);
    split_identifier_words(without_extension)
}

pub(in crate::detectors::drift) fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(in crate::detectors::drift) fn strip_line_comment(line: &str) -> &str {
    let slash = line.find("//");
    let hash = line.find('#');
    match (slash, hash) {
        (Some(left), Some(right)) => &line[..left.min(right)],
        (Some(index), None) | (None, Some(index)) => &line[..index],
        (None, None) => line,
    }
}

pub(in crate::detectors::drift) fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub(in crate::detectors::drift) fn leading_spaces(line: &str) -> usize {
    line.chars()
        .take_while(|character| character.is_ascii_whitespace())
        .count()
}

pub(in crate::detectors::drift) fn brace_delta(line: &str) -> isize {
    let mut delta = 0;
    for character in strip_line_comment(line).chars() {
        match character {
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

pub(in crate::detectors::drift) fn related_location(occurrence: &Occurrence) -> RelatedLocation {
    RelatedLocation {
        entity_key: None,
        ..occurrence.clone()
    }
}
