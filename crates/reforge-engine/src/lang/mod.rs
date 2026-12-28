pub(crate) const PYTHON_LANGUAGE: &str = "python";

use std::path::Path;

use tree_sitter::{Language, Node};

pub(crate) mod comments;
pub(crate) mod lean;
mod rust_attrs;
mod vue;

pub(crate) use lean::LEAN_LANGUAGE;
pub(crate) use rust_attrs::{has_rust_cfg_test_attribute, rust_attributes_before};
pub(crate) use vue::vue_script_source;

use vue::{VueScriptLanguage, vue_script_language};

pub(crate) const BODY_FIELD: &str = "body";
pub(crate) const NAME_FIELD: &str = "name";
pub(crate) const PARAMETERS_FIELD: &str = "parameters";
pub(crate) const JAVASCRIPT_LANGUAGE: &str = "javascript";
pub(crate) const TYPESCRIPT_LANGUAGE: &str = "typescript";

pub(crate) const ARROW_FUNCTION: &str = "arrow_function";
pub(crate) const FUNCTION_DECLARATION: &str = "function_declaration";
pub(crate) const FUNCTION_DEFINITION: &str = "function_definition";
pub(crate) const FUNCTION_ITEM: &str = "function_item";
pub(crate) const GENERATOR_FUNCTION_DECLARATION: &str = "generator_function_declaration";
pub(crate) const METHOD_DECLARATION: &str = "method_declaration";
pub(crate) const METHOD_DEFINITION: &str = "method_definition";

pub(crate) const IDENTIFIER_KIND: &str = "identifier";
pub(crate) const FIELD_IDENTIFIER_KIND: &str = "field_identifier";
pub(crate) const PROPERTY_IDENTIFIER_KIND: &str = "property_identifier";
pub(crate) const SHORTHAND_PROPERTY_IDENTIFIER_KIND: &str = "shorthand_property_identifier";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LanguageFamily {
    Rust,
    JavaScriptTypeScript,
    Python,
    Go,
    Java,
    CSharp,
    Kotlin,
    Lean,
    Php,
    Ruby,
    Bash,
    PowerShell,
}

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

pub(crate) fn language_name_for_path(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "rs" => Some("rust"),
        "js" | "jsx" | "mjs" | "cjs" => Some(JAVASCRIPT_LANGUAGE),
        "ts" | "mts" | "cts" => Some(TYPESCRIPT_LANGUAGE),
        "tsx" | "vue" => Some("tsx"),
        "py" => Some("python"),
        "go" => Some("go"),
        "java" => Some("java"),
        "cs" | "csx" => Some("csharp"),
        "kt" => Some("kotlin"),
        "lean" => Some(LEAN_LANGUAGE),
        "php" => Some("php"),
        "rb" => Some("ruby"),
        "sh" | "bash" => Some("bash"),
        "ps1" | "psm1" => Some("powershell"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Some("cpp"),
        _ => None,
    }
}

pub(crate) fn adapter_for_path(path: &Path) -> Option<LanguageAdapter> {
    let extension = path.extension()?.to_str()?;

    match extension {
        "rs" => Some(LanguageAdapter {
            family: LanguageFamily::Rust,
            language: || tree_sitter_rust::LANGUAGE.into(),
        }),
        "js" | "jsx" | "mjs" | "cjs" => Some(LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_javascript::LANGUAGE.into(),
        }),
        "ts" | "mts" | "cts" => Some(LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        }),
        "tsx" | "vue" => Some(LanguageAdapter {
            family: LanguageFamily::JavaScriptTypeScript,
            language: || tree_sitter_typescript::LANGUAGE_TSX.into(),
        }),
        "py" => Some(LanguageAdapter {
            family: LanguageFamily::Python,
            language: || tree_sitter_python::LANGUAGE.into(),
        }),
        "go" => Some(LanguageAdapter {
            family: LanguageFamily::Go,
            language: || tree_sitter_go::LANGUAGE.into(),
        }),
        "java" => Some(LanguageAdapter {
            family: LanguageFamily::Java,
            language: || tree_sitter_java::LANGUAGE.into(),
        }),
        "cs" | "csx" => Some(LanguageAdapter {
            family: LanguageFamily::CSharp,
            language: || tree_sitter_c_sharp::LANGUAGE.into(),
        }),
        "kt" => Some(LanguageAdapter {
            family: LanguageFamily::Kotlin,
            language: || tree_sitter_kotlin_ng::LANGUAGE.into(),
        }),
        "lean" => Some(LanguageAdapter {
            family: LanguageFamily::Lean,
            language: || tree_sitter_lean::LANGUAGE.into(),
        }),
        "php" => Some(LanguageAdapter {
            family: LanguageFamily::Php,
            language: || tree_sitter_php::LANGUAGE_PHP.into(),
        }),
        "rb" => Some(LanguageAdapter {
            family: LanguageFamily::Ruby,
            language: || tree_sitter_ruby::LANGUAGE.into(),
        }),
        "sh" | "bash" => Some(LanguageAdapter {
            family: LanguageFamily::Bash,
            language: || tree_sitter_bash::LANGUAGE.into(),
        }),
        "ps1" | "psm1" => Some(LanguageAdapter {
            family: LanguageFamily::PowerShell,
            language: || tree_sitter_powershell::LANGUAGE.into(),
        }),
        _ => None,
    }
}

pub(crate) fn adapter_for_source(path: &Path, source: &str) -> Option<LanguageAdapter> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("vue") {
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

pub(crate) fn is_binding_identifier_kind(kind: &str) -> bool {
    matches!(
        kind,
        IDENTIFIER_KIND
            | FIELD_IDENTIFIER_KIND
            | PROPERTY_IDENTIFIER_KIND
            | SHORTHAND_PROPERTY_IDENTIFIER_KIND
            | "constant"
            | "name"
            | "variable_name"
    )
}

pub(crate) fn is_identifier_like_kind(kind: &str) -> bool {
    is_binding_identifier_kind(kind)
        || matches!(kind, "type_identifier" | "scoped_identifier" | "self")
}

pub(crate) fn child_by_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind() == kind)
}

pub(crate) fn has_ancestor_kind(mut node: Node<'_>, kind: &str) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == kind {
            return true;
        }
        node = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn recognizes_bash_and_powershell_script_extensions() {
        for path in ["build.sh", "install.bash"] {
            assert_eq!(
                adapter_for_path(Path::new(path)).map(|adapter| adapter.family),
                Some(LanguageFamily::Bash),
                "{path}"
            );
        }
        for path in ["deploy.ps1", "module.psm1"] {
            assert_eq!(
                adapter_for_path(Path::new(path)).map(|adapter| adapter.family),
                Some(LanguageFamily::PowerShell),
                "{path}"
            );
        }
        assert_eq!(
            adapter_for_path(Path::new("module.psd1")).map(|a| a.family),
            None
        );
    }

    #[test]
    fn parses_bundled_powershell_scripts() {
        let mut samples: Vec<(String, String)> = vec![(
            "inline/deploy.ps1".into(),
            "param([string]$Target = 'local')\n$ErrorActionPreference = 'Stop'\nfunction Invoke-Check {\n    param([string]$Path)\n    Get-ChildItem -Path $Path | Select-Object Name\n}\nInvoke-Check -Path $Target\n"
                .into(),
        )];
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        for rel in ["scripts/build-docs.ps1", "scripts/serve-docs.ps1"] {
            let candidate = manifest_dir.join("../..").join(rel);
            if candidate.is_file()
                && let Ok(source) = std::fs::read_to_string(&candidate)
            {
                samples.push((rel.into(), source));
            }
        }
        for (path, source) in samples {
            let adapter = adapter_for_source(Path::new(&path), &source).unwrap();
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(&adapter.language()).unwrap();
            let tree = parser.parse(&source, None).unwrap();

            assert!(
                !tree.root_node().has_error(),
                "{path}: {}",
                tree.root_node().to_sexp()
            );
        }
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
    fn recognizes_c_and_cpp_header_extensions() {
        assert_eq!(language_name_for_path(Path::new("foo.c")), Some("c"));
        assert_eq!(language_name_for_path(Path::new("foo.h")), Some("c"));
        for path in [
            "foo.cc", "foo.cpp", "foo.cxx", "foo.hh", "foo.hpp", "foo.hxx",
        ] {
            assert_eq!(
                language_name_for_path(Path::new(path)),
                Some("cpp"),
                "{path}"
            );
        }
    }
}
