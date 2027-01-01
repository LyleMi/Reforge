use serde::{Deserialize, Serialize};

pub const DEFAULT_MIN_DUPLICATE_FILE_LINES: usize = 20;

macro_rules! define_threshold_fields {
    ($($variant:ident => ($field:ident, $short:literal, $toml:literal, $prov:literal)),+ $(,)?) => {
        /// Canonical descriptor for the 6 preset-governed integer codebase thresholds.
        /// Single source of truth across config parsing, presets, diffs, and provenance.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum ThresholdField {
            $($variant),+
        }

        impl ThresholdField {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn toml_key(self) -> &'static str {
                match self {
                    $(Self::$variant => $toml),+
                }
            }

            pub const fn short_key(self) -> &'static str {
                match self {
                    $(Self::$variant => $short),+
                }
            }

            pub const fn provenance_key(self) -> &'static str {
                match self {
                    $(Self::$variant => $prov),+
                }
            }

            pub const fn get(self, settings: &ThresholdSettings) -> usize {
                match self {
                    $(Self::$variant => settings.$field),+
                }
            }

            pub fn set(self, settings: &mut ThresholdSettings, value: usize) {
                match self {
                    $(Self::$variant => settings.$field = value),+
                }
            }
        }
    };
}

define_threshold_fields!(
    FileLines => (max_file_lines, "max-file-lines", "codebase.max-file-lines", "max_file_lines"),
    FunctionLines => (max_function_lines, "max-function-lines", "codebase.max-function-lines", "max_function_lines"),
    FunctionComplexity => (max_function_complexity, "max-function-complexity", "codebase.max-function-complexity", "max_function_complexity"),
    NestingDepth => (max_nesting_depth, "max-nesting-depth", "codebase.max-nesting-depth", "max_nesting_depth"),
    TypeLines => (max_type_lines, "max-type-lines", "codebase.max-type-lines", "max_type_lines"),
    TypeMembers => (max_type_members, "max-type-members", "codebase.max-type-members", "max_type_members"),
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThresholdSettings {
    pub max_file_lines: usize,
    pub max_function_lines: usize,
    pub max_function_complexity: usize,
    pub max_nesting_depth: usize,
    pub max_type_lines: usize,
    pub max_type_members: usize,
}

impl ThresholdSettings {
    pub const BALANCED: Self = Self {
        max_file_lines: 2_000,
        max_function_lines: 250,
        max_function_complexity: 35,
        max_nesting_depth: 7,
        max_type_lines: 600,
        max_type_members: 75,
    };

    pub const STRICT: Self = Self {
        max_file_lines: 1_200,
        max_function_lines: 150,
        max_function_complexity: 25,
        max_nesting_depth: 6,
        max_type_lines: 400,
        max_type_members: 50,
    };

    pub const RELAXED: Self = Self {
        max_file_lines: 3_000,
        max_function_lines: 350,
        max_function_complexity: 50,
        max_nesting_depth: 8,
        max_type_lines: 900,
        max_type_members: 100,
    };

    #[cfg(test)]
    pub const fn integer_entries(&self) -> [(&'static str, i64); ThresholdField::ALL.len()] {
        let mut entries = [("", 0i64); ThresholdField::ALL.len()];
        let mut index = 0;
        while index < ThresholdField::ALL.len() {
            let field = ThresholdField::ALL[index];
            entries[index] = (field.toml_key(), field.get(self) as i64);
            index += 1;
        }
        entries
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThresholdPreset {
    Strict,
    #[default]
    Balanced,
    Relaxed,
}

impl ThresholdPreset {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Balanced => "balanced",
            Self::Relaxed => "relaxed",
        }
    }

    pub const fn strictness_rank(self) -> u8 {
        match self {
            Self::Strict => 2,
            Self::Balanced => 1,
            Self::Relaxed => 0,
        }
    }

    pub const fn thresholds(self) -> ThresholdSettings {
        match self {
            Self::Strict => ThresholdSettings::STRICT,
            Self::Balanced => ThresholdSettings::BALANCED,
            Self::Relaxed => ThresholdSettings::RELAXED,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct ScopeConfig {
    /// Include hidden files and directories.
    pub include_hidden: bool,

    /// Include dependency and generated output directories.
    pub include_generated: bool,

    /// Do not apply .gitignore rules during scanning.
    pub no_gitignore: bool,

    /// Exclude test files and test directories from scanning.
    pub exclude_tests: bool,

    /// Additional path to skip during scanning. Can be repeated.
    pub ignore_paths: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EffectiveConfig {
    /// Effective codebase threshold settings after applying preset and overrides.
    pub thresholds: ThresholdSettings,

    /// Minimum line count for whole-source copy findings.
    pub min_duplicate_file_lines: usize,

    pub filters: ScopeConfig,
}

#[cfg(test)]
impl Default for EffectiveConfig {
    fn default() -> Self {
        Self {
            thresholds: ThresholdSettings::BALANCED,
            min_duplicate_file_lines: DEFAULT_MIN_DUPLICATE_FILE_LINES,
            filters: ScopeConfig::default(),
        }
    }
}
