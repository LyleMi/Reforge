//! Cleanup grammars are independent of analyzer/dataflow language coverage.
use std::path::Path;

use tree_sitter::Language;

pub(super) fn language(path: &Path) -> Option<Language> {
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    #[cfg(feature = "extended-comments")]
    match extension {
        "c" | "h" => return Some(tree_sitter_c::LANGUAGE.into()),
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "C" | "H" => {
            return Some(tree_sitter_cpp::LANGUAGE.into());
        }
        "dart" => return Some(tree_sitter_dart::LANGUAGE.into()),
        "swift" => return Some(tree_sitter_swift::LANGUAGE.into()),
        "lua" => return Some(tree_sitter_lua::LANGUAGE.into()),
        "scala" | "sc" => return Some(tree_sitter_scala::LANGUAGE.into()),
        "r" | "R" => return Some(tree_sitter_r::LANGUAGE.into()),
        "html" | "htm" => return Some(tree_sitter_html::LANGUAGE.into()),
        "css" => return Some(tree_sitter_css::LANGUAGE.into()),
        "json" | "jsonc" => return Some(tree_sitter_json::LANGUAGE.into()),
        "yaml" | "yml" => return Some(tree_sitter_yaml::LANGUAGE.into()),
        "toml" => return Some(tree_sitter_toml_ng::LANGUAGE.into()),
        "sql" => return Some(tree_sitter_sequel::LANGUAGE.into()),
        _ => {}
    }
    let language = match extension {
        "pyi" | "pyw" => tree_sitter_python::LANGUAGE.into(),
        "kts" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        "phtml" => tree_sitter_php::LANGUAGE_PHP.into(),
        "rake" | "gemspec" => tree_sitter_ruby::LANGUAGE.into(),
        "psd1" => tree_sitter_powershell::LANGUAGE.into(),
        // Vue needs embedded-language parsing; never treat a component as TSX.
        "vue" => return None,
        _ if matches!(name, "Gemfile" | "Rakefile" | "Vagrantfile") => {
            tree_sitter_ruby::LANGUAGE.into()
        }
        _ => return crate::lang::adapter_for_path(path).map(|adapter| adapter.language()),
    };
    Some(language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_comment_languages_work_and_extended_follow_feature_flag() {
        assert!(language(Path::new("lib.rs")).is_some());
        assert!(language(Path::new("app.py")).is_some());
        assert!(language(Path::new("Component.vue")).is_none());
        assert_eq!(
            language(Path::new("main.c")).is_some(),
            cfg!(feature = "extended-comments")
        );
        assert_eq!(
            language(Path::new("query.sql")).is_some(),
            cfg!(feature = "extended-comments")
        );
    }
}
