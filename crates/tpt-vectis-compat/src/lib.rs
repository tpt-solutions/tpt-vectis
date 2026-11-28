// SPDX-License-Identifier: MIT OR Apache-2.0
//! Compatibility repair layer (DESIGN.md sections 8 to 10).
//!
//! * [`graph`]: the compatibility graph (nodes: schemas, drivers, Nova, and so on; edges: requires,
//!   migrates_to, and so on).
//! * [`scan`]: static scans that find schema mismatches, driver ABI mismatches, missing
//!   capabilities, unsupported asset formats, domain conflicts, and license violations.
//! * [`fault`]: the structured fault JSON that Nova emits.
//! * [`repair`]: the repair planner. It selects an adapter when a verified one exists and
//!   otherwise reports the level honestly. Only a verified and shadow-tested adapter yields a
//!   hot-swappable plan.
//!
//! Safety rule: no unverified driver enters the live world. A plan with `hot_swap_allowed`
//! false must not be applied to a running world.

pub mod fault;
pub mod graph;
pub mod hotfix;
pub mod repair;
pub mod scan;

pub use fault::{Fault, FaultKind};
pub use graph::{CompatError, CompatGraph, Edge, EdgeKind, NodeKind, NodeRef};
pub use hotfix::{build_hotfix_pack, HotfixError, HotfixMode, HotfixRequest};
pub use repair::{plan_repair, Adapter, RepairError, RepairOptions, RepairPlan};
pub use scan::{scan, DomainExtension, Finding, FindingKind, WorldModel};
