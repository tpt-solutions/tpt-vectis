// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared types for tpt-vectis: identifiers, errors, the `vectis.toml` project
//! config, domain manifests, and Nova version ranges.
//!
//! This crate is domain-agnostic. It must not contain game, sim, or viz concepts.

pub mod config;
pub mod domain;
pub mod error;
pub mod id;
pub mod range;

pub use config::ProjectConfig;
pub use domain::DomainManifest;
pub use error::{CoreError, Issue, Result};
pub use id::Id;
pub use range::VersionRange;
