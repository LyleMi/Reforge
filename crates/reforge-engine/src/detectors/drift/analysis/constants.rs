use super::super::{BypassKind, BypassRule};

pub(in crate::detectors::drift) const WORD_CONFIG: &str = "config";
pub(in crate::detectors::drift) const WORD_FACTORY: &str = "factory";

pub(in crate::detectors::drift) const HTTP_BYPASS_PATTERNS: &[&str] = &[
    "fetch(",
    "axios.",
    "axios(",
    "requests.get(",
    "requests.post(",
    "reqwest::",
    "hyper::",
    "http.client",
];

pub(in crate::detectors::drift) const CONFIG_BYPASS_PATTERNS: &[&str] = &[
    "process.env",
    "std::env::var",
    "env::var(",
    "os.environ",
    "os.getenv(",
    "getenv(",
];

pub(in crate::detectors::drift) const FILESYSTEM_BYPASS_PATTERNS: &[&str] = &[
    "fs.readfile",
    "fs.writefile",
    "std::fs::read",
    "std::fs::write",
    "file::open",
    "read_to_string",
];

pub(in crate::detectors::drift) const LOGGING_BYPASS_PATTERNS: &[&str] = &[
    "console.log(",
    "println!(",
    "dbg!(",
    "print(",
    "log.printf(",
    "log.println(",
];

pub(in crate::detectors::drift) const BYPASS_RULES: &[BypassRule] = &[
    BypassRule {
        kind: BypassKind::Http,
        patterns: HTTP_BYPASS_PATTERNS,
        occurrence_name: "direct HTTP call",
    },
    BypassRule {
        kind: BypassKind::Config,
        patterns: CONFIG_BYPASS_PATTERNS,
        occurrence_name: "direct config read",
    },
    BypassRule {
        kind: BypassKind::Filesystem,
        patterns: FILESYSTEM_BYPASS_PATTERNS,
        occurrence_name: "direct filesystem call",
    },
    BypassRule {
        kind: BypassKind::Logging,
        patterns: LOGGING_BYPASS_PATTERNS,
        occurrence_name: "direct log call",
    },
];

pub(in crate::detectors::drift) const PARALLEL_CAPABILITY_WORDS: &[&str] = &[
    "adapt",
    "adapter",
    "build",
    "cache",
    "client",
    WORD_CONFIG,
    "load",
    "logger",
    "map",
    "normalize",
    "parse",
    "retry",
    "validate",
];

pub(in crate::detectors::drift) const PARALLEL_STOP_WORDS: &[&str] = &[
    "a", "and", "do", "for", "from", "get", "has", "is", "make", "new", "of", "set", "the", "to",
    "with",
];

pub(in crate::detectors::drift) const SHADOW_HELPER_WORDS: &[&str] = &[
    "common",
    "helper",
    "helpers",
    "shared",
    "util",
    "utils",
    "adapter",
    "normalizer",
    "validator",
    "mapper",
    WORD_FACTORY,
];

pub(in crate::detectors::drift) const SHADOW_STOP_WORDS: &[&str] = &[
    "common",
    "helper",
    "helpers",
    "shared",
    "util",
    "utils",
    WORD_FACTORY,
    "make",
    "create",
    "build",
    "get",
    "set",
];

pub(in crate::detectors::drift) const FIXTURE_WORDS: &[&str] = &[
    "builder",
    "dummy",
    WORD_FACTORY,
    "fake",
    "fixture",
    "mock",
    "sample",
    "setup",
    "test",
];

pub(in crate::detectors::drift) const GENERIC_BUCKET_WORDS: &[&str] = &[
    "common", "helper", "helpers", "lib", "misc", "shared", "util", "utils",
];

pub(in crate::detectors::drift) const CONFIG_KEY_WORDS: &[&str] = &[
    "api",
    "auth",
    "base",
    "client",
    "code",
    WORD_CONFIG,
    "database",
    "db",
    "endpoint",
    "env",
    "error",
    "host",
    "key",
    "path",
    "port",
    "route",
    "secret",
    "service",
    "token",
    "url",
];

pub(in crate::detectors::drift) const HTTP_BOUNDARY_WORDS: &[&str] = &[
    "adapter",
    "adapters",
    "api",
    "client",
    "clients",
    "gateway",
    "http",
    "request",
    "transport",
];

pub(in crate::detectors::drift) const CONFIG_BOUNDARY_WORDS: &[&str] =
    &[WORD_CONFIG, "configuration", "env", "setting", "settings"];

pub(in crate::detectors::drift) const FS_BOUNDARY_WORDS: &[&str] = &[
    "dao",
    "filesystem",
    "persistence",
    "repository",
    "storage",
    "store",
];

pub(in crate::detectors::drift) const LOG_BOUNDARY_WORDS: &[&str] =
    &["log", "logger", "logging", "telemetry", "trace", "tracing"];
