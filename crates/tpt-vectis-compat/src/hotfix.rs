// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hotfix packs: the packaged form of a repair plan (DESIGN.md sections 9 and 10).
//!
//! A hotfix pack is an ordinary `.nvpk` with a fixed layout:
//! * `Manifest`: mode (`live` or `shadow`), fault trace, fault hash, driver id, signed flag.
//! * `Drivers`: the driver's source bundle and its manifest (JSON), when the plan changes a driver.
//! * `Compatibility`: the fault, the plan, the adapter, the adapter bundle, the rollback
//!   metadata, and the verification report. Every item is logged inside the pack.
//!
//! Rules enforced when the pack is built:
//! * A live pack needs a plan that is verified and swappable (`hot_swap_allowed`).
//! * Every pack needs a rollback target.
//! * A live pack must be signed.
//! * A native driver must be signed, in any mode.
//! * A driver that fails its static checks is never packed.
//! * A shadow pack may be unsigned and unverified. It is marked `shadow` and must be
//!   shadow-tested before a live pack is built from the same plan.

use ed25519_dalek::SigningKey;
use tpt_vectis_cas::{sha256, Encoder};
use tpt_vectis_driver::{DriverBuild, Execution};
use tpt_vectis_pack::{PackError, PackReader, PackWriter, SectionKind, Table};

use crate::fault::Fault;
use crate::repair::{Adapter, RepairPlan};

/// Whether the pack is for live use or for shadow testing only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotfixMode {
    /// May be swapped into a running world after the checks in the plan pass.
    Live,
    /// Must run in shadow mode. Never swapped into the live world.
    Shadow,
}

impl HotfixMode {
    fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Shadow => "shadow",
        }
    }
}

/// Inputs to [`build_hotfix_pack`].
pub struct HotfixRequest<'a> {
    /// The runtime fault being repaired.
    pub fault: &'a Fault,
    /// The plan for that fault.
    pub plan: &'a RepairPlan,
    /// The replacement driver, when the plan installs one.
    pub driver: Option<&'a DriverBuild>,
    /// The adapter the plan loads, when it loads one.
    pub adapter: Option<&'a Adapter>,
    /// Source or bytes of the adapter, stored as-is in the pack.
    pub adapter_bundle: Option<&'a [u8]>,
    /// Live or shadow.
    pub mode: HotfixMode,
    /// Signing key. Required for live packs and for native drivers.
    pub signing: Option<&'a SigningKey>,
}

/// Reasons a hotfix pack cannot be built.
#[derive(Debug, thiserror::Error)]
pub enum HotfixError {
    /// Live mode needs a verified, swappable plan.
    #[error("plan is not swappable (verification `{0}`); build a shadow pack first")]
    NotSwappable(String),
    /// Every hotfix needs a rollback target.
    #[error("the plan has no rollback target; every hotfix needs one")]
    NoRollbackTarget,
    /// Live packs must be signed.
    #[error("live hotfix packs must be signed")]
    LiveUnsigned,
    /// Native drivers must be signed.
    #[error("native driver `{0}` must be signed")]
    NativeUnsigned(String),
    /// The driver failed its static checks.
    #[error("driver `{0}` failed static checks; it cannot be packed")]
    DriverFailed(String),
    /// An adapter bundle was given without a matching adapter.
    #[error("adapter bundle given, but the plan does not load an adapter")]
    AdapterMismatch,
    /// The plan does not change a driver, so there is nothing to pack.
    #[error("plan (level {0}) does not install a driver or adapter; nothing to pack")]
    NothingToPack(u8),
    /// Pack writing failed.
    #[error(transparent)]
    Pack(#[from] PackError),
    /// JSON serialization failed.
    #[error("cannot serialize {0}: {1}")]
    Json(&'static str, String),
}

/// Build the hotfix pack. Returns the bytes. They have been re-read and verified.
pub fn build_hotfix_pack(req: &HotfixRequest<'_>) -> Result<Vec<u8>, HotfixError> {
    let plan = req.plan;

    if req.mode == HotfixMode::Live {
        if !plan.hot_swap_allowed || plan.verification != "passed" {
            return Err(HotfixError::NotSwappable(plan.verification.clone()));
        }
        if req.signing.is_none() {
            return Err(HotfixError::LiveUnsigned);
        }
    }
    // Check the level first: levels 0 and 3 never install a driver, so they have no rollback target.
    if !matches!(plan.repair_level, 1 | 2) {
        return Err(HotfixError::NothingToPack(plan.repair_level));
    }
    if plan.rollback_to.is_none() {
        return Err(HotfixError::NoRollbackTarget);
    }
    if req.adapter_bundle.is_some() && req.adapter.is_none() {
        return Err(HotfixError::AdapterMismatch);
    }
    if let Some(driver) = req.driver {
        let id = driver.manifest.driver.id.to_string();
        if !driver.report.static_passed {
            return Err(HotfixError::DriverFailed(id));
        }
        if driver.manifest.driver.execution == Execution::Native && req.signing.is_none() {
            return Err(HotfixError::NativeUnsigned(id));
        }
    }

    let mut writer = PackWriter::new();
    writer.set_table(SectionKind::Manifest, &manifest_table(req)?)?;
    writer.set_table(SectionKind::Drivers, &drivers_table(req)?)?;
    writer.set_table(SectionKind::Compatibility, &compat_table(req)?)?;

    let bytes = match req.signing {
        Some(key) => writer.build_signed(key),
        None => writer.build(),
    };

    // Re-read what was built, so a pack that does not verify is never returned.
    let reader = PackReader::parse(&bytes)?;
    reader.verify(req.signing.map(SigningKey::verifying_key).as_ref())?;
    Ok(bytes)
}

fn json<T: serde::Serialize>(name: &'static str, value: &T) -> Result<Vec<u8>, HotfixError> {
    serde_json::to_vec_pretty(value).map_err(|e| HotfixError::Json(name, e.to_string()))
}

fn manifest_table(req: &HotfixRequest<'_>) -> Result<Table, HotfixError> {
    let fault_hash = sha256(&json("fault", req.fault)?).to_hex();
    let driver = req.driver.map_or("none".to_owned(), |d| {
        format!("{}@{}", d.manifest.driver.id, d.manifest.driver.version)
    });
    let mut t = Table::new();
    t.push("mode", req.mode.label())?;
    t.push("fault_trace", req.fault.trace_id.clone())?;
    t.push("fault_sha256", fault_hash)?;
    t.push("driver", driver)?;
    t.push("signed", if req.signing.is_some() { "yes" } else { "no" })?;
    Ok(t)
}

fn drivers_table(req: &HotfixRequest<'_>) -> Result<Table, HotfixError> {
    let mut t = Table::new();
    if let Some(driver) = req.driver {
        let key = format!(
            "{}@{}",
            driver.manifest.driver.id, driver.manifest.driver.version
        );
        t.push(format!("{key}/bundle"), driver.artifact.clone())?;
        t.push(
            format!("{key}/manifest.json"),
            json("driver manifest", &driver.manifest)?,
        )?;
    }
    Ok(t)
}

fn compat_table(req: &HotfixRequest<'_>) -> Result<Table, HotfixError> {
    let mut t = Table::new();
    t.push("fault.json", json("fault", req.fault)?)?;
    t.push("plan.json", json("plan", req.plan)?)?;
    if let Some(rollback) = req.plan.rollback_to.as_deref() {
        t.push("rollback_to", rollback)?;
    }
    if let Some(driver) = req.driver {
        let id = &driver.manifest.driver.id;
        t.push(format!("report/{id}"), json("report", &driver.report)?)?;
        t.push(
            format!("rollback/{id}"),
            json("rollback", &driver.rollback)?,
        )?;
    }
    if let Some(adapter) = req.adapter {
        t.push(
            format!("adapter/{}.json", adapter.id),
            json("adapter", adapter)?,
        )?;
    }
    if let Some(bundle) = req.adapter_bundle {
        let id = req.adapter.map(|a| a.id.as_str()).unwrap_or_default();
        t.push(format!("adapter/{id}.bundle"), bundle.to_vec())?;
    }
    // Content-address the plan so the log entry can be checked later.
    let mut enc = Encoder::new();
    enc.put_str("tpt-vectis/hotfix-plan/v1")
        .put_bytes(&json("plan", req.plan)?);
    t.push("plan_sha256", sha256(&enc.finish()).to_hex())?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::{plan_repair, RepairOptions};
    use crate::FaultKind;
    use tpt_vectis_driver::{build_driver, BuildContext, DRIVER_MANIFEST};
    use tpt_vectis_pack::generate_signing_key_from_seed;

    const SPRING: &str = include_str!("../../tpt-vectis-driver/tests/fixtures/spring_joint.toml");
    const CLEAN: &str = "pub fn step(x: f32) -> f32 { x * 0.5 }\n";

    fn fault() -> Fault {
        Fault {
            kind: FaultKind::DriverSchemaMismatch,
            component: "nova.physics.SpringJoint".into(),
            expected_schema: "2".into(),
            found_schema: "1".into(),
            driver: "nova.physics.spring_joint".into(),
            driver_version: "0.3.0".into(),
            nova_version: "0.4.1".into(),
            entity_sample: vec![1042],
            trace_id: "trace_example".into(),
        }
    }

    fn adapter(verified: bool, shadow_tested: bool) -> Adapter {
        Adapter {
            id: "nova.physics.spring_joint.v1_to_v2".into(),
            driver: "nova.physics.spring_joint".into(),
            from_schema: "1".into(),
            to_schema: "2".into(),
            verified,
            shadow_tested,
        }
    }

    fn driver(execution: &str) -> (tempfile::TempDir, DriverBuild) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = SPRING.replace(
            "execution = \"sandbox\"",
            &format!("execution = \"{execution}\""),
        );
        std::fs::write(dir.path().join(DRIVER_MANIFEST), manifest).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), CLEAN).unwrap();
        let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
        (dir, build)
    }

    fn plan(adapters: &[Adapter], shadow: bool) -> RepairPlan {
        plan_repair(
            &fault(),
            adapters,
            &RepairOptions {
                rollback_to: Some("nova.physics.spring_joint@0.2.0".into()),
                shadow,
            },
        )
        .unwrap()
    }

    fn key() -> SigningKey {
        generate_signing_key_from_seed(&[9u8; 32])
    }

    #[test]
    fn signed_live_hotfix_with_adapter_verifies_and_logs_its_inputs() {
        let (_d, build) = driver("sandbox");
        let adapters = [adapter(true, true)];
        let p = plan(&adapters, false);
        let k = key();
        let bytes = build_hotfix_pack(&HotfixRequest {
            fault: &fault(),
            plan: &p,
            driver: Some(&build),
            adapter: Some(&adapters[0]),
            adapter_bundle: Some(b"adapter source"),
            mode: HotfixMode::Live,
            signing: Some(&k),
        })
        .unwrap();

        let reader = PackReader::parse(&bytes).unwrap();
        let report = reader.verify(Some(&k.verifying_key())).unwrap();
        assert!(report.signer.is_some());
        let manifest = reader.table(SectionKind::Manifest).unwrap();
        assert_eq!(manifest.get("mode"), Some(&b"live"[..]));
        let compat = reader.table(SectionKind::Compatibility).unwrap();
        assert!(compat.get("plan.json").is_some());
        assert!(compat
            .get("adapter/nova.physics.spring_joint.v1_to_v2.bundle")
            .is_some());
        assert!(compat.get("plan_sha256").is_some());
    }

    #[test]
    fn live_pack_refuses_unverified_plans_and_unsigned_packs() {
        let (_d, build) = driver("sandbox");
        let adapters = [adapter(true, false)];
        let p = plan(&adapters, false);
        let k = key();
        let f = fault();
        let base = |signing| HotfixRequest {
            fault: &f,
            plan: &p,
            driver: Some(&build),
            adapter: Some(&adapters[0]),
            adapter_bundle: None,
            mode: HotfixMode::Live,
            signing,
        };
        assert!(matches!(
            build_hotfix_pack(&base(Some(&k))),
            Err(HotfixError::NotSwappable(_))
        ));

        let good = adapter(true, true);
        let verified_plan = plan(std::slice::from_ref(&good), false);
        let unsigned = HotfixRequest {
            plan: &verified_plan,
            adapter: Some(&good),
            signing: None,
            ..base(None)
        };
        assert!(matches!(
            build_hotfix_pack(&unsigned),
            Err(HotfixError::LiveUnsigned)
        ));
    }

    #[test]
    fn shadow_pack_may_be_unsigned_and_is_marked() {
        let (_d, build) = driver("sandbox");
        let adapters = [adapter(true, false)];
        let p = plan(&adapters, true);
        let bytes = build_hotfix_pack(&HotfixRequest {
            fault: &fault(),
            plan: &p,
            driver: Some(&build),
            adapter: Some(&adapters[0]),
            adapter_bundle: None,
            mode: HotfixMode::Shadow,
            signing: None,
        })
        .unwrap();
        let manifest = PackReader::parse(&bytes)
            .unwrap()
            .table(SectionKind::Manifest)
            .unwrap();
        assert_eq!(manifest.get("mode"), Some(&b"shadow"[..]));
    }

    #[test]
    fn native_driver_must_be_signed_even_in_shadow_mode() {
        let (_d, build) = driver("native");
        let adapters = [adapter(true, false)];
        let p = plan(&adapters, true);
        let err = build_hotfix_pack(&HotfixRequest {
            fault: &fault(),
            plan: &p,
            driver: Some(&build),
            adapter: None,
            adapter_bundle: None,
            mode: HotfixMode::Shadow,
            signing: None,
        })
        .unwrap_err();
        assert!(matches!(err, HotfixError::NativeUnsigned(_)));
    }

    #[test]
    fn plan_without_rollback_or_driver_change_is_refused() {
        let (_d, build) = driver("sandbox");
        let p = plan_repair(&fault(), &[], &RepairOptions::default());
        assert!(p.is_err(), "planner already refuses swaps without rollback");

        let mut no_rollback = plan(&[adapter(true, true)], false);
        no_rollback.rollback_to = None;
        let err = build_hotfix_pack(&HotfixRequest {
            fault: &fault(),
            plan: &no_rollback,
            driver: Some(&build),
            adapter: None,
            adapter_bundle: None,
            mode: HotfixMode::Shadow,
            signing: None,
        })
        .unwrap_err();
        assert!(matches!(err, HotfixError::NoRollbackTarget));

        let engine = plan_repair(
            &Fault {
                kind: FaultKind::EngineFault,
                ..fault()
            },
            &[],
            &RepairOptions {
                rollback_to: Some("x@1.0.0".into()),
                shadow: false,
            },
        )
        .unwrap();
        let err = build_hotfix_pack(&HotfixRequest {
            fault: &fault(),
            plan: &engine,
            driver: None,
            adapter: None,
            adapter_bundle: None,
            mode: HotfixMode::Shadow,
            signing: None,
        })
        .unwrap_err();
        assert!(matches!(err, HotfixError::NothingToPack(3)));
    }
}
