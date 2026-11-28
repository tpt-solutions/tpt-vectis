// SPDX-License-Identifier: MIT OR Apache-2.0
//! Verification reports and rollback metadata.

use serde::{Deserialize, Serialize};

/// Outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// The check passed.
    Passed,
    /// The check failed. The driver must not be used.
    Failed,
    /// The check needs runtime evidence and cannot be decided statically.
    Deferred,
}

/// One named check with its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// Stable check name.
    pub name: String,
    /// Result.
    pub status: CheckStatus,
    /// Human-readable detail, for example `src/lib.rs:12` for a failed effect scan.
    pub detail: String,
}

/// The verification report for one driver build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    /// Driver id.
    pub driver: String,
    /// Driver version.
    pub version: String,
    /// SHA-256 of the artifact bundle, hex.
    pub artifact_hash: String,
    /// All checks, in a fixed order.
    pub checks: Vec<Check>,
    /// Invariants from `[verification] requires` that still need runtime evidence.
    pub runtime_pending: Vec<String>,
    /// True when no static check failed.
    pub static_passed: bool,
    /// True only when static checks passed, nothing is pending, and runtime evidence exists.
    /// Static builds never set this, so unverified drivers stay out of the live world.
    pub live_eligible: bool,
    /// True for native drivers, which are trusted-only.
    pub trusted_only: bool,
}

impl VerificationReport {
    /// The failed checks.
    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks
            .iter()
            .filter(|c| c.status == CheckStatus::Failed)
    }
}

/// Where a hotfix can roll back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackMetadata {
    /// Driver id.
    pub driver: String,
    /// Version being installed.
    pub current_version: String,
    /// `id@version` to roll back to, or `None` for a first release with nothing to replace.
    pub rollback_to: Option<String>,
}
