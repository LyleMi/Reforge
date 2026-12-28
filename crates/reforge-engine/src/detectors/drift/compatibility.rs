use super::*;

pub(super) fn collect_compatibility_paths(
    file: &SourceFile,
    path_intent: usize,
    signals: &mut DriftSignals,
) {
    if has_compatibility_exit_boundary(&file.source) {
        return;
    }

    for (index, line) in file.source.lines().enumerate() {
        let code = code_without_quoted_literals(strip_line_comment(line));
        let code_words = split_identifier_words(&code);
        let Some(occurrence_name) = compatibility_occurrence_name(line, &code_words, path_intent)
        else {
            continue;
        };

        let score = path_intent
            + compatibility_intent_score(&code_words)
            + compatibility_context_score(line, &code_words);
        if score < 2 {
            continue;
        }

        signals
            .compatibility_paths
            .entry(file.display_path.clone())
            .or_default()
            .push(Occurrence {
                path: file.display_path.clone(),
                line: index + 1,
                name: Some(occurrence_name),
                entity_key: None,
            });
    }
}

pub(super) fn compatibility_path_intent(file_words: &[String]) -> usize {
    compatibility_intent_score(file_words)
}

fn compatibility_occurrence_name(
    line: &str,
    code_words: &[String],
    path_intent: usize,
) -> Option<String> {
    if let Some(name) = function_or_class_name(line) {
        let words = split_identifier_words(&name);
        if compatibility_intent_score(&words) > 0 {
            return Some(name);
        }
        if words.iter().any(|word| word == COMPATIBILITY_FALLBACK_WORD)
            && has_fallback_compatibility_context(path_intent, code_words)
        {
            return Some(name);
        }
    }

    let strong_intent = code_words
        .iter()
        .find(|word| COMPATIBILITY_STRONG_WORDS.contains(&word.as_str()));
    if let Some(word) = strong_intent {
        return Some(format!("{word} compatibility marker"));
    }

    if code_words
        .iter()
        .any(|word| word == COMPATIBILITY_FALLBACK_WORD)
        && has_fallback_compatibility_context(path_intent, code_words)
    {
        return Some(format!(
            "{} compatibility marker",
            COMPATIBILITY_FALLBACK_WORD
        ));
    }

    let weak_intent = code_words
        .iter()
        .find(|word| COMPATIBILITY_WEAK_WORDS.contains(&word.as_str()));
    weak_intent.map(|word| format!("{word} compatibility marker"))
}

fn compatibility_intent_score(words: &[String]) -> usize {
    let mut score = 0;
    if words
        .iter()
        .any(|word| COMPATIBILITY_STRONG_WORDS.contains(&word.as_str()))
    {
        score += 2;
    }
    if words
        .iter()
        .any(|word| COMPATIBILITY_WEAK_WORDS.contains(&word.as_str()))
    {
        score += 1;
    }
    if words.iter().any(|word| is_compatibility_version_word(word)) {
        score += 1;
    }
    score
}

fn compatibility_context_score(line: &str, words: &[String]) -> usize {
    let lowered = strip_line_comment(line).to_ascii_lowercase();
    let mut score = 0;

    if function_or_class_name(line).is_some() {
        score += 1;
    }
    if contains_any(
        &lowered,
        &[
            "if ", "if(", "match ", "switch ", "case ", "else ", "? ", "&&", "||",
        ],
    ) && words.iter().any(|word| {
        is_compatibility_version_word(word) || COMPATIBILITY_WEAK_WORDS.contains(&word.as_str())
    }) {
        score += 1;
    }
    if contains_any(&lowered, &["deprecated(", "@deprecated", "#[deprecated"]) {
        score += 1;
    }

    score
}

fn has_fallback_compatibility_context(path_intent: usize, words: &[String]) -> bool {
    path_intent > 0
        || words.iter().any(|word| {
            is_compatibility_version_word(word)
                || COMPATIBILITY_STRONG_WORDS.contains(&word.as_str())
                || COMPATIBILITY_WEAK_WORDS.contains(&word.as_str())
        })
}

/// Match compatibility exit-boundary markers only inside comments, docstrings,
/// or deprecation annotations, and on word boundaries so code identifiers such
/// as `expires_at`, `token.expires`, or `struct Policy { owner: String }` never
/// suppress `StaleCompatibilityPath`.
fn has_compatibility_exit_boundary(source: &str) -> bool {
    for line in source.lines() {
        let Some(note) = extract_compatibility_note_text(line) else {
            continue;
        };
        let lowered = note.to_ascii_lowercase();
        if COMPATIBILITY_EXIT_PATTERNS
            .iter()
            .any(|pattern| contains_bounded_pattern(&lowered, pattern))
        {
            return true;
        }
    }
    false
}

fn extract_compatibility_note_text(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.starts_with("//")
        || trimmed.starts_with('#') && !trimmed.starts_with("#[")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with("\"\"\"")
        || trimmed.starts_with("'''")
    {
        return Some(trimmed);
    }
    if trimmed.to_ascii_lowercase().contains("deprecated") {
        return Some(trimmed);
    }
    if let Some((_, comment)) = line.split_once("//") {
        return Some(comment);
    }
    if let Some((_, comment)) = line.split_once("/*") {
        return Some(comment);
    }
    if let Some(pos) = line.find('#')
        && !line[pos..].starts_with("#[")
        && !line[pos..].starts_with("#![")
    {
        return Some(&line[pos..]);
    }
    None
}

fn contains_bounded_pattern(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    let check_end = needle_bytes
        .last()
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    haystack.match_indices(needle).any(|(idx, _)| {
        let before_ok =
            idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
        let after_idx = idx + needle.len();
        let after_ok = !check_end
            || after_idx >= bytes.len()
            || !(bytes[after_idx].is_ascii_alphanumeric() || bytes[after_idx] == b'_');
        before_ok && after_ok
    })
}

fn is_compatibility_version_word(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('v') else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit())
}

const COMPATIBILITY_STRONG_WORDS: &[&str] =
    &["deprecated", "legacy", "obsolete", "polyfill", "shim"];

const COMPATIBILITY_WEAK_WORDS: &[&str] = &["compat", "compatibility"];

const COMPATIBILITY_FALLBACK_WORD: &str = "fallback";

const COMPATIBILITY_EXIT_PATTERNS: &[&str] = &[
    "delete after",
    "expires",
    "migration plan",
    "migrate after",
    "owner:",
    "remove after",
    "remove once",
    "sunset",
];
