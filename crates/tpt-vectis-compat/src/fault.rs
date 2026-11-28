// SPDX-License-Identifier: MIT OR Apache-2.0
//! The structured fault report Nova emits when it detects an incompatibility.

use serde::{Deserialize, Serialize};

/// Fault categories. The levels they map to are in [`crate::repair`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    /// A driver's component schema does not match the live component.
    DriverSchemaMismatch,
    /// A driver's Nova ABI range does not include the running Nova.
    DriverAbiMismatch,
    /// A driver needs a component or capability the world does not provide.
    MissingCapability,
    /// A Nova ABI, scheduler, or core bug. Not fixable by a driver.
    EngineFault,
}

/// A runtime fault, matching the JSON example in DESIGN.md section 9.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// Fault category.
    pub kind: FaultKind,
    /// Component involved.
    pub component: String,
    /// Schema version the driver expects. Empty when not applicable.
    #[serde(default)]
    pub expected_schema: String,
    /// Schema version found in the world. Empty when not applicable.
    #[serde(default)]
    pub found_schema: String,
    /// Driver id.
    pub driver: String,
    /// Driver version.
    pub driver_version: String,
    /// Running Nova version.
    pub nova_version: String,
    /// A few entity ids that exhibit the fault, for diagnostics.
    #[serde(default)]
    pub entity_sample: Vec<u64>,
    /// Trace id from the runtime.
    pub trace_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_spec_example_json() {
        let json = r#"{
          "kind": "driver_schema_mismatch",
          "component": "nova.physics.SpringJoint",
          "expected_schema": "2",
          "found_schema": "1",
          "driver": "nova.physics.spring_joint",
          "driver_version": "0.3.0",
          "nova_version": "0.4.1",
          "entity_sample": [1042, 1043, 1044],
          "trace_id": "trace_1"
        }"#;
        let fault: Fault = serde_json::from_str(json).unwrap();
        assert_eq!(fault.kind, FaultKind::DriverSchemaMismatch);
        assert_eq!(fault.entity_sample, vec![1042, 1043, 1044]);
        let back: Fault = serde_json::from_str(&serde_json::to_string(&fault).unwrap()).unwrap();
        assert_eq!(back, fault);
    }
}
