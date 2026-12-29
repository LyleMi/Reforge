//! Language-specific dependency-graph resolution specifications wired into `FAMILY_SPECS`.

use super::ast::DepGraphSpec;

pub(crate) const RUST_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["rs"],
    directory_index_file: Some("mod.rs"),
    supports_ts_nodenext: false,
};

pub(crate) const JS_TS_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["tsx", "vue", "ts", "mts", "cts", "js", "jsx", "mjs", "cjs"],
    directory_index_file: None,
    supports_ts_nodenext: true,
};

pub(crate) const PYTHON_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["py"],
    directory_index_file: Some("__init__.py"),
    supports_ts_nodenext: false,
};

pub(crate) const CSHARP_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["cs", "csx"],
    directory_index_file: None,
    supports_ts_nodenext: false,
};

pub(crate) const LEAN_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["lean"],
    directory_index_file: None,
    supports_ts_nodenext: false,
};
