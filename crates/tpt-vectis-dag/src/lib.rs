// SPDX-License-Identifier: MIT OR Apache-2.0
//! Deterministic build DAG.
//!
//! * [`BuildNode`] describes one step. Its cache key is a hash of its input hashes, tool
//!   version, config hash, target, and schema version.
//! * [`BuildGraph`] holds nodes and dependency edges. It rejects cycles.
//! * [`Builder`] runs the graph level by level in parallel. Nodes whose keys are cached are
//!   restored instead of executed. Early cutoff: when a node's output bytes do not change, its
//!   dependents hit the cache.
//! * [`Importer`] and [`ImporterRegistry`] map file extensions to importers. No format is
//!   hardcoded in the core.

mod builder;
mod graph;
mod importer;
mod node;

pub use builder::{BuildError, BuildReport, Builder, NodeExecutor, NodeResult};
pub use graph::{BuildGraph, GraphError};
pub use importer::{ImportError, Importer, ImporterRegistry, RawImporter};
pub use node::{BuildNode, BuildNodeId, BuildNodeKind, BuildTarget, OutputSpec, ToolId};
