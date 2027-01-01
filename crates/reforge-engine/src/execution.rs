use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_FILE_LINES: usize = 2_000;
pub const DEFAULT_MIN_DUPLICATE_FILE_LINES: usize = 20;
pub const DEFAULT_MAX_FUNCTION_LINES: usize = 250;
pub const DEFAULT_MAX_FUNCTION_COMPLEXITY: usize = 35;
pub const DEFAULT_MAX_NESTING_DEPTH: usize = 7;
pub const DEFAULT_MAX_TYPE_LINES: usize = 600;
pub const DEFAULT_MAX_TYPE_MEMBERS: usize = 75;

/// Canonical descriptor for the 6 preset-governed integer codebase thresholds.
/// Single source of truth across config parsing, presets, diffs, and provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThresholdField {
    FileLines,
    FunctionLines,
    FunctionComplexity,
    NestingDepth,
    TypeLines,
    TypeMembers,
}

impl ThresholdField {
    pub const ALL: [Self; 6] = [
        Self::FileLines,
        Self::FunctionLines,
        Self::FunctionComplexity,
        Self::NestingDepth,
        Self::TypeLines,
        Self::TypeMembers,
    ];

    pub const fn toml_key(self) -> &'static str {
        match self {
            Self::FileLines => "codebase.max-file-lines",
            Self::FunctionLines => "codebase.max-function-lines",
            Self::FunctionComplexity => "codebase.max-function-complexity",
            Self::NestingDepth => "codebase.max-nesting-depth",
            Self::TypeLines => "codebase.max-type-lines",
            Self::TypeMembers => "codebase.max-type-members",
        }
    }

    pub const fn short_key(self) -> &'static str {
        match self {
            Self::FileLines => "max-file-lines",
            Self::FunctionLines => "max-function-lines",
            Self::FunctionComplexity => "max-function-complexity",
            Self::NestingDepth => "max-nesting-depth",
            Self::TypeLines => "max-type-lines",
            Self::TypeMembers => "max-type-members",
        }
    }

    pub const fn provenance_key(self) -> &'static str {
        match self {
            Self::FileLines => "max_file_lines",
            Self::FunctionLines => "max_function_lines",
            Self::FunctionComplexity => "max_function_complexity",
            Self::NestingDepth => "max_nesting_depth",
            Self::TypeLines => "max_type_lines",
            Self::TypeMembers => "max_type_members",
        }
    }

    pub const fn get(self, settings: &ThresholdSettings) -> usize {
        match self {
            Self::FileLines => settings.max_file_lines,
            Self::FunctionLines => settings.max_function_lines,
            Self::FunctionComplexity => settings.max_function_complexity,
            Self::NestingDepth => settings.max_nesting_depth,
            Self::TypeLines => settings.max_type_lines,
            Self::TypeMembers => settings.max_type_members,
        }
    }

    pub fn set(self, settings: &mut ThresholdSettings, value: usize) {
        match self {
            Self::FileLines => settings.max_file_lines = value,
            Self::FunctionLines => settings.max_function_lines = value,
            Self::FunctionComplexity => settings.max_function_complexity = value,
            Self::NestingDepth => settings.max_nesting_depth = value,
            Self::TypeLines => settings.max_type_lines = value,
            Self::TypeMembers => settings.max_type_members = value,
        }
    }
}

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
        max_file_lines: DEFAULT_MAX_FILE_LINES,
        max_function_lines: DEFAULT_MAX_FUNCTION_LINES,
        max_function_complexity: DEFAULT_MAX_FUNCTION_COMPLEXITY,
        max_nesting_depth: DEFAULT_MAX_NESTING_DEPTH,
        max_type_lines: DEFAULT_MAX_TYPE_LINES,
        max_type_members: DEFAULT_MAX_TYPE_MEMBERS,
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

impl FromStr for ThresholdPreset {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "strict" => Ok(Self::Strict),
            "balanced" => Ok(Self::Balanced),
            "relaxed" => Ok(Self::Relaxed),
            _ => Err("codebase.preset must be one of strict, balanced, relaxed"),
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
    /// Directory or file to scan.
    pub path: PathBuf,

    /// Effective codebase threshold settings after applying preset and overrides.
    pub thresholds: ThresholdSettings,

    /// Minimum line count for whole-source copy findings.
    pub min_duplicate_file_lines: usize,

    pub filters: ScopeConfig,

    /// Zero volatile runtime measurements for reproducible serialized reports.
    pub reproducible: bool,
}

#[cfg(test)]
impl EffectiveConfig {
    pub fn defaults_for_path(path: PathBuf) -> Self {
        Self {
            path,
            thresholds: ThresholdSettings::BALANCED,
            min_duplicate_file_lines: DEFAULT_MIN_DUPLICATE_FILE_LINES,
            filters: ScopeConfig::default(),
            reproducible: false,
        }
    }
}

#[cfg(test)]
impl Default for EffectiveConfig {
    fn default() -> Self {
        Self::defaults_for_path(PathBuf::from("."))
    }
}
