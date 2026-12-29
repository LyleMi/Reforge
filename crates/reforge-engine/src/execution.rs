use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_FILE_LINES: usize = 2_000;
pub const DEFAULT_MIN_DUPLICATE_FILE_LINES: usize = 20;
pub const DEFAULT_MAX_FUNCTION_LINES: usize = 250;
pub const DEFAULT_MAX_FUNCTION_COMPLEXITY: usize = 35;
pub const DEFAULT_MAX_NESTING_DEPTH: usize = 7;
pub const DEFAULT_MAX_TYPE_LINES: usize = 600;
pub const DEFAULT_MAX_TYPE_MEMBERS: usize = 75;
pub const DEFAULT_CHURN_WINDOW_DAYS: usize = 180;
pub const DEFAULT_CHURN_MAX_COMMIT_LINES: usize = 2_000;

/// Canonical public TOML keys for the 6 preset-governed integer codebase thresholds.
pub const CODEBASE_INT_THRESHOLD_KEYS: [&str; 6] = [
    "codebase.max-file-lines",
    "codebase.max-function-lines",
    "codebase.max-function-complexity",
    "codebase.max-nesting-depth",
    "codebase.max-type-lines",
    "codebase.max-type-members",
];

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

    pub const fn integer_values(&self) -> [usize; 6] {
        [
            self.max_file_lines,
            self.max_function_lines,
            self.max_function_complexity,
            self.max_nesting_depth,
            self.max_type_lines,
            self.max_type_members,
        ]
    }

    pub const fn integer_entries(&self) -> [(&'static str, i64); 6] {
        let values = self.integer_values();
        [
            (CODEBASE_INT_THRESHOLD_KEYS[0], values[0] as i64),
            (CODEBASE_INT_THRESHOLD_KEYS[1], values[1] as i64),
            (CODEBASE_INT_THRESHOLD_KEYS[2], values[2] as i64),
            (CODEBASE_INT_THRESHOLD_KEYS[3], values[3] as i64),
            (CODEBASE_INT_THRESHOLD_KEYS[4], values[4] as i64),
            (CODEBASE_INT_THRESHOLD_KEYS[5], values[5] as i64),
        ]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChurnMode {
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Default)]
pub struct ScanFilterArgs {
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

    pub filters: ScanFilterArgs,

    /// Git churn collection mode.
    pub churn: Option<ChurnMode>,

    /// Number of days of git history to include in churn metrics.
    pub churn_window_days: Option<usize>,

    /// Skip commits whose numstat added+deleted line count exceeds this value.
    pub churn_max_commit_lines: Option<usize>,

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
            filters: ScanFilterArgs::default(),
            churn: None,
            churn_window_days: None,
            churn_max_commit_lines: None,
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
