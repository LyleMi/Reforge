//! Path and capability lookup over the language specification registry.

use std::path::Path;

use tree_sitter::Language;

use super::ast::{JAVASCRIPT_LANGUAGE, LEAN_LANGUAGE, PYTHON_LANGUAGE, TYPESCRIPT_LANGUAGE};
use super::specs::{
    CAP_CSHARP, CAP_GO, CAP_JAVA, CAP_JS_TS, CAP_LEAN, CAP_PYTHON, CAP_RUST, LanguageCapabilities,
    LanguageCapability, LanguageFamily, LanguageSpec,
};
use super::vue::{VueScriptLanguage, vue_script_language};

pub(crate) struct LanguageEntry {
    pub(crate) name: &'static str,
    pub(crate) extensions: &'static [&'static str],
    pub(crate) family: Option<LanguageFamily>,
    pub(crate) grammar: Option<fn() -> Language>,
    pub(crate) capabilities: LanguageCapabilities,
}

pub(crate) const LANGUAGE_ENTRIES: &[LanguageEntry] = &[
    LanguageEntry {
        name: "rust",
        extensions: &["rs"],
        family: Some(LanguageFamily::Rust),
        grammar: Some(|| tree_sitter_rust::LANGUAGE.into()),
        capabilities: CAP_RUST,
    },
    LanguageEntry {
        name: JAVASCRIPT_LANGUAGE,
        extensions: &["js", "jsx", "mjs", "cjs"],
        family: Some(LanguageFamily::JavaScriptTypeScript),
        grammar: Some(|| tree_sitter_javascript::LANGUAGE.into()),
        capabilities: CAP_JS_TS,
    },
    LanguageEntry {
        name: TYPESCRIPT_LANGUAGE,
        extensions: &["ts", "mts", "cts"],
        family: Some(LanguageFamily::JavaScriptTypeScript),
        grammar: Some(|| tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        capabilities: CAP_JS_TS,
    },
    LanguageEntry {
        name: "tsx",
        extensions: &["tsx", "vue"],
        family: Some(LanguageFamily::JavaScriptTypeScript),
        grammar: Some(|| tree_sitter_typescript::LANGUAGE_TSX.into()),
        capabilities: CAP_JS_TS,
    },
    LanguageEntry {
        name: PYTHON_LANGUAGE,
        extensions: &["py"],
        family: Some(LanguageFamily::Python),
        grammar: Some(|| tree_sitter_python::LANGUAGE.into()),
        capabilities: CAP_PYTHON,
    },
    LanguageEntry {
        name: "go",
        extensions: &["go"],
        family: Some(LanguageFamily::Go),
        grammar: Some(|| tree_sitter_go::LANGUAGE.into()),
        capabilities: CAP_GO,
    },
    LanguageEntry {
        name: "java",
        extensions: &["java"],
        family: Some(LanguageFamily::Java),
        grammar: Some(|| tree_sitter_java::LANGUAGE.into()),
        capabilities: CAP_JAVA,
    },
    LanguageEntry {
        name: "csharp",
        extensions: &["cs", "csx"],
        family: Some(LanguageFamily::CSharp),
        grammar: Some(|| tree_sitter_c_sharp::LANGUAGE.into()),
        capabilities: CAP_CSHARP,
    },
    LanguageEntry {
        name: LEAN_LANGUAGE,
        extensions: &["lean"],
        family: Some(LanguageFamily::Lean),
        grammar: Some(|| tree_sitter_lean::LANGUAGE.into()),
        capabilities: CAP_LEAN,
    },
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct LanguageAdapter {
    pub(crate) family: LanguageFamily,
    language: fn() -> Language,
}

impl LanguageAdapter {
    pub(crate) fn language(self) -> Language {
        (self.language)()
    }
}

fn entry_matches_ext(entry: &LanguageEntry, ext: &str) -> bool {
    entry
        .extensions
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(ext))
}

pub(crate) fn spec_for_path(path: &Path) -> Option<&'static LanguageSpec> {
    let ext = path.extension()?.to_str()?;
    LANGUAGE_ENTRIES
        .iter()
        .find(|entry| entry_matches_ext(entry, ext))
        .and_then(|entry| entry.family)
        .map(LanguageFamily::spec)
}

pub(crate) fn language_names_with(capability: LanguageCapability) -> Vec<&'static str> {
    LANGUAGE_ENTRIES
        .iter()
        .filter(|entry| entry.capabilities.contains(capability))
        .map(|entry| entry.name)
        .collect()
}

pub(crate) fn language_name_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    LANGUAGE_ENTRIES
        .iter()
        .find(|entry| entry_matches_ext(entry, ext))
        .map(|entry| entry.name)
}

pub(crate) fn adapter_for_path(path: &Path) -> Option<LanguageAdapter> {
    let ext = path.extension()?.to_str()?;
    let entry = LANGUAGE_ENTRIES
        .iter()
        .find(|entry| entry_matches_ext(entry, ext))?;
    Some(LanguageAdapter {
        family: entry.family?,
        language: entry.grammar?,
    })
}

pub(crate) fn adapter_for_source(path: &Path, source: &str) -> Option<LanguageAdapter> {
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vue"))
    {
        return adapter_for_path(path);
    }

    Some(match vue_script_language(source) {
        VueScriptLanguage::JavaScript => LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_javascript::LANGUAGE.into(),
        },
        VueScriptLanguage::TypeScript => LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        },
        VueScriptLanguage::Tsx => LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_typescript::LANGUAGE_TSX.into(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::super::specs::all_specs;
    use super::*;

    #[test]
    fn family_specs_table_covers_every_family_in_discriminant_order() {
        let families = [
            LanguageFamily::Rust,
            LanguageFamily::JavaScriptTypeScript,
            LanguageFamily::Python,
            LanguageFamily::Go,
            LanguageFamily::Java,
            LanguageFamily::CSharp,
            LanguageFamily::Lean,
        ];
        assert_eq!(all_specs().len(), families.len());
        for (idx, family) in families.into_iter().enumerate() {
            assert_eq!(family as usize, idx);
            let spec = family.spec();
            assert!(!spec.callable_kinds.is_empty());
        }
    }

    #[test]
    fn recognizes_modern_javascript_typescript_and_csharp_extensions() {
        for path in ["app.mjs", "app.cjs", "app.mts", "app.cts"] {
            assert_eq!(
                adapter_for_path(Path::new(path)).map(|adapter| adapter.family),
                Some(LanguageFamily::JavaScriptTypeScript),
                "{path}"
            );
        }
        assert_eq!(
            adapter_for_path(Path::new("script.csx")).map(|adapter| adapter.family),
            Some(LanguageFamily::CSharp)
        );
        assert_eq!(
            adapter_for_path(Path::new("Component.vue")).map(|adapter| adapter.family),
            Some(LanguageFamily::JavaScriptTypeScript)
        );
    }

    #[test]
    fn recognizes_lean_extension_and_parses_lean4_syntax() {
        assert_eq!(language_name_for_path(Path::new("Main.lean")), Some("lean"));
        let adapter = adapter_for_path(Path::new("Main.lean")).unwrap();
        assert_eq!(adapter.family, LanguageFamily::Lean);

        let source = r#"/-! Module overview -/
import Init
import MyPkg.Core

namespace MyPkg

/-- A point in 2D space. -/
structure Point (α : Type) where
  x : α
  y : α

inductive Color where
  | red
  | green
  | blue

private def helper {α : Type} [Add α] (a b : α) : α :=
  a + b

def compute (x' : Nat) (flag : Bool) : Nat :=
  if flag && x' > 0 then
    match x' with
    | 0 => 0
    | n + 1 => helper n 1
  else
    0

theorem compute_zero : compute 0 false = 0 := by
  simp [compute]

end MyPkg
"#;
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&adapter.language()).unwrap();
        let tree = parser.parse(source, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "Lean parse error: {}",
            tree.root_node().to_sexp()
        );
    }

    #[test]
    fn selects_typescript_adapter_for_vue_ts_script_source() {
        let source = r#"<template><div>{{ identity('value') }}</div></template>
<script setup lang="ts">
const identity = <T>(value: T): T => value;
</script>"#;
        let extracted =
            super::super::vue::vue_script_source(Path::new("Component.vue"), source).unwrap();
        let adapter = adapter_for_source(Path::new("Component.vue"), source).unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&adapter.language()).unwrap();
        let tree = parser.parse(&extracted, None).unwrap();

        assert!(
            !tree.root_node().has_error(),
            "{}",
            tree.root_node().to_sexp()
        );
    }
}
