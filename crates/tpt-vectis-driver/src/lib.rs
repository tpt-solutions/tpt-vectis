// SPDX-License-Identifier: MIT OR Apache-2.0
//! Driver manifests, validation, and builds (DESIGN.md sections 7.4, 10, 11).
//!
//! * [`DriverManifest`]: parses and validates `driver.toml`.
//! * [`Access`] and [`DriverManifest::check_access`]: capability checks. A driver may only
//!   touch what it declared.
//! * [`build_driver`]: validates the driver, bundles its sources deterministically, runs the
//!   static checks, and returns the artifact, a [`VerificationReport`], and [`RollbackMetadata`].
//!
//! * [`trust`]: the gate for native drivers (ABI, rollback target, and a signature from a trusted key).
//! * `ndr/program.json`, if present, is an NDR-IR program. It is validated, and every capability
//!   it uses must be declared in the manifest.
//!
//! Compilation to native code is not implemented. The artifact is a deterministic source bundle.

mod build;
mod capability;
mod manifest;
mod report;
pub mod trust;

pub use build::{
    build_driver, verify_driver, BuildContext, DriverBuild, DriverError, DRIVER_MANIFEST,
    NDR_PROGRAM,
};
pub use capability::{Access, CapabilityError, EFFECTS};
pub use manifest::{
    Capabilities, DriverCompat, DriverManifest, DriverSection, Execution, Verification,
};
pub use report::{Check, CheckStatus, RollbackMetadata, VerificationReport};
