// SPDX-License-Identifier: MIT OR Apache-2.0
//! Repair planner.
//!
//! Levels (DESIGN.md section 8.2):
//! * 0: configuration repair. Changes settings only. No driver code is loaded.
//! * 1: adapter driver repair. Loads a known adapter. Hot-swappable only when the adapter is
//!   verified and shadow-tested.
//! * 2: driver regeneration. Needs a new driver, which must be verified and shadow-tested
//!   before any swap. Never hot-swappable directly.
//! * 3: engine patch. Reported honestly as not hot-fixable.
//!
//! Safety rules enforced here (DESIGN.md section 10):
//! * `hot_swap_allowed` is true only when verification has passed.
//! * Every driver swap needs a rollback target, otherwise planning fails.
//! * Swaps are planned for the frame boundary (a scheduler safepoint) only.

use serde::{Deserialize, Serialize};

use crate::fault::{Fault, FaultKind};

/// A known adapter from one schema to another, for one driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapter {
    /// Adapter id, for example `nova.physics.spring_joint.v1_to_v2`.
    pub id: String,
    /// Driver the adapter serves.
    pub driver: String,
    /// Schema the adapter reads.
    pub from_schema: String,
    /// Schema the adapter produces.
    pub to_schema: String,
    /// Whether the adapter passed static verification.
    pub verified: bool,
    /// Whether the adapter passed a shadow test in a running Nova.
    pub shadow_tested: bool,
}

impl Adapter {
    /// Verified and shadow-tested. Only then may it be swapped in.
    pub fn is_swappable(&self) -> bool {
        self.verified && self.shadow_tested
    }
}

/// Options for planning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepairOptions {
    /// `id@version` to roll back to. Required for any driver swap.
    pub rollback_to: Option<String>,
    /// Plan for shadow testing only: nothing is swapped into the live world.
    pub shadow: bool,
}

/// A plan for one fault. Matches the JSON example in DESIGN.md section 9.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairPlan {
    /// Repair level, 0 to 3.
    pub repair_level: u8,
    /// Machine-readable action name.
    pub action: String,
    /// Adapter to load, if any.
    pub adapter: Option<String>,
    /// Whether a data migration is needed.
    pub requires_migration: bool,
    /// `passed`, `pending`, or `not_applicable`.
    pub verification: String,
    /// True only when the plan may be applied to a running world now.
    pub hot_swap_allowed: bool,
    /// Where the swap happens. Set only for hot-swappable plans.
    pub swap_point: Option<String>,
    /// Rollback target, if the plan changes a driver.
    pub rollback_to: Option<String>,
    /// Human-readable notes.
    pub notes: String,
}

/// Planning failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepairError {
    /// A driver swap was requested without a rollback target. Planning refuses (DESIGN.md section 10).
    #[error("no rollback target for `{0}`; refusing to plan a swap without one")]
    NoRollbackTarget(String),
}

/// Plan a repair for `fault`.
pub fn plan_repair(
    fault: &Fault,
    adapters: &[Adapter],
    options: &RepairOptions,
) -> Result<RepairPlan, RepairError> {
    match fault.kind {
        FaultKind::EngineFault => Ok(RepairPlan {
            repair_level: 3,
            action: "requires_engine_rebuild".into(),
            adapter: None,
            requires_migration: false,
            verification: "not_applicable".into(),
            hot_swap_allowed: false,
            swap_point: None,
            rollback_to: None,
            notes: "Nova ABI, scheduler, or core change. This cannot be hot-fixed; rebuild the engine or update the app."
                .into(),
        }),

        FaultKind::MissingCapability => Ok(RepairPlan {
            repair_level: 0,
            action: "disable_unsupported_capability".into(),
            adapter: None,
            requires_migration: false,
            verification: "pending".into(),
            hot_swap_allowed: false,
            swap_point: None,
            rollback_to: None,
            notes: format!(
                "Disable the capability `{}` for `{}` in configuration. No driver code changes.",
                fault.component, fault.driver
            ),
        }),

        FaultKind::DriverSchemaMismatch | FaultKind::DriverAbiMismatch => {
            let rollback_to = options
                .rollback_to
                .clone()
                .ok_or_else(|| RepairError::NoRollbackTarget(fault.driver.clone()))?;

            let adapter = adapters.iter().find(|a| {
                a.driver == fault.driver
                    && (fault.kind == FaultKind::DriverAbiMismatch
                        || (a.from_schema == fault.found_schema && a.to_schema == fault.expected_schema))
            });

            let (level, action, adapter_id, requires_migration, verified) = match adapter {
                Some(a) => (
                    1,
                    "load_adapter_driver",
                    Some(a.id.clone()),
                    a.from_schema != a.to_schema,
                    a.is_swappable(),
                ),
                None => (2, "regenerate_driver", None, true, false),
            };

            let hot_swap_allowed = verified && !options.shadow;
            let verification = if verified { "passed" } else { "pending" };
            let notes = match (level, verified, options.shadow) {
                (1, true, false) => "Verified adapter. Swap at the next frame boundary; roll back if the shadow check fails.".to_owned(),
                (1, true, true) => "Shadow mode: run the adapter in shadow before any swap.".to_owned(),
                (1, false, _) => "Adapter exists but is not verified and shadow-tested. Not swappable.".to_owned(),
                _ => "No verified adapter. A regenerated driver must be verified and shadow-tested before it can be swapped.".to_owned(),
            };

            Ok(RepairPlan {
                repair_level: level,
                action: action.into(),
                adapter: adapter_id,
                requires_migration,
                verification: verification.into(),
                hot_swap_allowed,
                swap_point: hot_swap_allowed.then(|| "frame_boundary".to_owned()),
                rollback_to: Some(rollback_to),
                notes,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spring_fault() -> Fault {
        Fault {
            kind: FaultKind::DriverSchemaMismatch,
            component: "nova.physics.SpringJoint".into(),
            expected_schema: "2".into(),
            found_schema: "1".into(),
            driver: "nova.physics.spring_joint".into(),
            driver_version: "0.3.0".into(),
            nova_version: "0.4.1".into(),
            entity_sample: vec![1042, 1043, 1044],
            trace_id: "trace_example".into(),
        }
    }

    fn v1_to_v2(verified: bool, shadow_tested: bool) -> Adapter {
        Adapter {
            id: "nova.physics.spring_joint.v1_to_v2".into(),
            driver: "nova.physics.spring_joint".into(),
            from_schema: "1".into(),
            to_schema: "2".into(),
            verified,
            shadow_tested,
        }
    }

    fn opts() -> RepairOptions {
        RepairOptions {
            rollback_to: Some("nova.physics.spring_joint@0.2.0".into()),
            shadow: false,
        }
    }

    #[test]
    fn spec_example_yields_the_spec_repair_plan() {
        let plan = plan_repair(&spring_fault(), &[v1_to_v2(true, true)], &opts()).unwrap();
        assert_eq!(plan.repair_level, 1);
        assert_eq!(plan.action, "load_adapter_driver");
        assert_eq!(
            plan.adapter.as_deref(),
            Some("nova.physics.spring_joint.v1_to_v2")
        );
        assert!(plan.requires_migration);
        assert_eq!(plan.verification, "passed");
        assert!(plan.hot_swap_allowed);
        assert_eq!(plan.swap_point.as_deref(), Some("frame_boundary"));
        assert_eq!(
            plan.rollback_to.as_deref(),
            Some("nova.physics.spring_joint@0.2.0")
        );
    }

    #[test]
    fn unverified_adapter_is_never_hot_swapped() {
        // The repair type stays level 1 (an adapter is the right kind of fix), but the plan is
        // pending and must not be swapped until shadow testing passes.
        let plan = plan_repair(&spring_fault(), &[v1_to_v2(true, false)], &opts()).unwrap();
        assert_eq!(plan.repair_level, 1);
        assert_eq!(
            plan.adapter.as_deref(),
            Some("nova.physics.spring_joint.v1_to_v2")
        );
        assert!(!plan.hot_swap_allowed);
        assert_eq!(plan.swap_point, None);
        assert_eq!(plan.verification, "pending");
    }

    #[test]
    fn shadow_mode_never_swaps_even_a_verified_adapter() {
        let shadow = RepairOptions {
            shadow: true,
            ..opts()
        };
        let plan = plan_repair(&spring_fault(), &[v1_to_v2(true, true)], &shadow).unwrap();
        assert_eq!(plan.repair_level, 1);
        assert!(!plan.hot_swap_allowed);
    }

    #[test]
    fn no_adapter_means_level_2_not_a_silent_swap() {
        let plan = plan_repair(&spring_fault(), &[], &opts()).unwrap();
        assert_eq!(plan.repair_level, 2);
        assert_eq!(plan.action, "regenerate_driver");
        assert!(!plan.hot_swap_allowed);
    }

    #[test]
    fn swap_without_rollback_target_is_refused() {
        let no_rollback = RepairOptions::default();
        let err = plan_repair(&spring_fault(), &[v1_to_v2(true, true)], &no_rollback).unwrap_err();
        assert!(matches!(err, RepairError::NoRollbackTarget(_)));
    }

    #[test]
    fn engine_faults_are_reported_as_level_3() {
        let fault = Fault {
            kind: FaultKind::EngineFault,
            ..spring_fault()
        };
        let plan = plan_repair(&fault, &[], &RepairOptions::default()).unwrap();
        assert_eq!(plan.repair_level, 3);
        assert!(!plan.hot_swap_allowed);
        assert!(plan.notes.contains("cannot be hot-fixed"));
    }

    #[test]
    fn missing_capability_is_a_configuration_repair() {
        let fault = Fault {
            kind: FaultKind::MissingCapability,
            ..spring_fault()
        };
        let plan = plan_repair(&fault, &[], &RepairOptions::default()).unwrap();
        assert_eq!(plan.repair_level, 0);
        assert!(!plan.hot_swap_allowed);
    }

    #[test]
    fn plan_serializes_with_spec_field_names() {
        let plan = plan_repair(&spring_fault(), &[v1_to_v2(true, true)], &opts()).unwrap();
        let json = serde_json::to_string(&plan).unwrap();
        for key in [
            "repair_level",
            "action",
            "adapter",
            "requires_migration",
            "verification",
            "rollback_to",
        ] {
            assert!(json.contains(&format!("\"{key}\"")), "missing {key}");
        }
    }
}
