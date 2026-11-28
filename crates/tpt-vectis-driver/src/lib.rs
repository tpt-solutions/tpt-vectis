// SPDX-License-Identifier: MIT OR Apache-2.0
//! Driver manifests, validation, and builds (DESIGN.md sections 7.4, 10, 11).
//!
//! * [`DriverManifest`]: parses and validates `driver.toml`.
//! * [`Access`] and [`DriverManifest::check_access`]: capability checks. A driver may only
//!   touch what it declared.
//! * [`build_driver`]: validates the driver, bundles its sources deterministically, runs the
//!   static checks, and returns the artifact, a [`VerificationReport`], and [`RollbackMetadata`].
//!
//! Compilation to native code or NDR-IR is not implemented yet. The artifact is a
//! deterministic source bundle. See the summary in todo.md.

mod build;
mod capability;
mod manifest;
mod report;

pub use build::{
    build_driver, verify_driver, BuildContext, DriverBuild, DriverError, DRIVER_MANIFEST,
};
pub use capability::{Access, CapabilityError, EFFECTS};
pub use manifest::{
    Capabilities, DriverCompat, DriverManifest, DriverSection, Execution, Verification,
};
pub use report::{Check, CheckStatus, RollbackMetadata, VerificationReport};
