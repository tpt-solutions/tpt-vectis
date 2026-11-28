// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dependency and redistribution license policy (DESIGN.md section 13).
//!
//! * [`spdx`]: parse and evaluate SPDX expressions (`MIT OR Apache-2.0`).
//! * [`LicensePolicy`]: allow and deny rules. Defaults match the project policy.
//! * [`cargo`]: classify `cargo metadata` packages as direct, transitive, build, dev, or optional.
//! * [`check`]: run the policy over a package set and produce a report with exit codes.
//! * [`bundled`]: check bundled binaries, vendored code, and redistributed toolchains.

pub mod bundled;
pub mod cargo;
pub mod check;
pub mod policy;
pub mod spdx;

pub use check::{check_packages, DepScope, LicenseReport, PackageLicense, Violation};
pub use policy::{LicensePolicy, PolicyFile};
pub use spdx::{parse as parse_spdx, Expr, SpdxError};

/// Exit codes for `vectis license check`.
pub mod exit {
    /// Every checked package satisfies the policy.
    pub const OK: i32 = 0;
    /// At least one violation was found.
    pub const VIOLATIONS: i32 = 1;
    /// The policy, metadata, or arguments could not be processed.
    pub const USAGE: i32 = 2;
}

/// Errors that stop a check from running at all. Policy violations are not errors. They appear in the report.
#[derive(Debug, thiserror::Error)]
pub enum LicenseError {
    /// Policy file is malformed.
    #[error("invalid license policy: {0}")]
    Policy(String),
    /// `cargo metadata` output could not be read.
    #[error("cannot read cargo metadata: {0}")]
    Metadata(String),
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
