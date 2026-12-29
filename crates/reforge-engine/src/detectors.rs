pub(crate) mod agent_signals;
pub(crate) mod dependency_graph;
pub(crate) mod duplicate_files;
pub(crate) mod file_hygiene;
pub(crate) mod macro_architecture;
pub(crate) mod structure;

pub(crate) use dependency_graph::scan_parsed_dependency_graph_report;
pub(crate) use structure::{StructureOptions, collect_raw_structure_metrics};
