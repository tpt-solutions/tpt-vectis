// SPDX-License-Identifier: MIT OR Apache-2.0
//! Static compatibility scan over a world description and a set of driver manifests.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tpt_vectis_core::range::parse_version;
use tpt_vectis_driver::DriverManifest;
use tpt_vectis_license::{check_packages, DepScope, LicensePolicy, PackageLicense};

/// A domain extension loaded into the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainExtension {
    /// Domain name, for example `games`.
    pub name: String,
    /// Domain version.
    pub version: String,
    /// Names of domains this one must not coexist with.
    #[serde(default)]
    pub conflicts_with: Vec<String>,
}

/// What the world (a running or planned Nova scene) looks like to the scanner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldModel {
    /// Nova version the world runs on (semver).
    pub nova_version: String,
    /// Component name to schema version.
    #[serde(default)]
    pub components: BTreeMap<String, u32>,
    /// Asset formats the runtime can load.
    #[serde(default)]
    pub supported_asset_formats: Vec<String>,
    /// Asset formats present in the world's assets.
    #[serde(default)]
    pub used_asset_formats: Vec<String>,
    /// Loaded domain extensions.
    #[serde(default)]
    pub domain_extensions: Vec<DomainExtension>,
}

/// Category of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A driver's schema version differs from the world's component schema.
    SchemaMismatch,
    /// A driver does not support the world's Nova version.
    DriverAbiMismatch,
    /// A driver reads or writes a component the world does not have.
    MissingCapability,
    /// An asset uses a format the runtime cannot load.
    UnsupportedAssetFormat,
    /// Two loaded domain extensions conflict.
    DomainConflict,
    /// A driver's license is not allowed by the policy, or is missing.
    LicenseViolation,
}

/// One scan result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Category.
    pub kind: FindingKind,
    /// The driver, format, or domain concerned.
    pub subject: String,
    /// Explanation.
    pub detail: String,
}

/// Run every scan. Findings are sorted by kind, then subject.
pub fn scan(
    world: &WorldModel,
    drivers: &[DriverManifest],
    policy: &LicensePolicy,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let nova = parse_version(&world.nova_version).ok();

    for driver in drivers {
        let id = driver.driver.id.to_string();
        let component = driver.driver.component.to_string();

        match world.components.get(&component) {
            Some(found) if *found != driver.driver.schema_version => findings.push(Finding {
                kind: FindingKind::SchemaMismatch,
                subject: id.clone(),
                detail: format!(
                    "driver expects {component} schema {}, world has schema {found}",
                    driver.driver.schema_version
                ),
            }),
            _ => {}
        }

        if let Some(nova) = &nova {
            if !driver.compatibility.nova.contains(nova) {
                findings.push(Finding {
                    kind: FindingKind::DriverAbiMismatch,
                    subject: id.clone(),
                    detail: format!("Nova {nova} is outside {}", driver.compatibility.nova),
                });
            }
        }

        let needed = driver
            .capabilities
            .read
            .iter()
            .chain(&driver.capabilities.write)
            .map(|c| c.to_string());
        for name in needed {
            if !world.components.contains_key(&name) {
                findings.push(Finding {
                    kind: FindingKind::MissingCapability,
                    subject: id.clone(),
                    detail: format!("world has no component `{name}`"),
                });
            }
        }

        let license = driver.driver.license.clone();
        let pkg = PackageLicense {
            name: id.clone(),
            version: driver.driver.version.to_string(),
            license,
            scope: DepScope::Direct,
        };
        let report = check_packages(policy, std::slice::from_ref(&pkg));
        for violation in report.violations {
            findings.push(Finding {
                kind: FindingKind::LicenseViolation,
                subject: id.clone(),
                detail: format!("license {}: {}", violation.license, violation.reason),
            });
        }
    }

    for format in &world.used_asset_formats {
        if !world.supported_asset_formats.contains(format) {
            findings.push(Finding {
                kind: FindingKind::UnsupportedAssetFormat,
                subject: format.clone(),
                detail: format!("runtime cannot load `{format}` assets"),
            });
        }
    }

    let exts = &world.domain_extensions;
    for (i, a) in exts.iter().enumerate() {
        for b in &exts[i + 1..] {
            if a.conflicts_with.contains(&b.name) || b.conflicts_with.contains(&a.name) {
                findings.push(Finding {
                    kind: FindingKind::DomainConflict,
                    subject: format!("{} + {}", a.name, b.name),
                    detail: format!("domains `{}` and `{}` conflict", a.name, b.name),
                });
            }
        }
    }

    findings.sort_by(|a, b| (a.kind, &a.subject).cmp(&(b.kind, &b.subject)));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPRING: &str = include_str!("../../tpt-vectis-driver/tests/fixtures/spring_joint.toml");

    fn world(schema: u32, nova: &str) -> WorldModel {
        WorldModel {
            nova_version: nova.into(),
            components: BTreeMap::from([
                ("nova.physics.SpringJoint".to_owned(), schema),
                ("Transform".to_owned(), 1),
                ("RigidBody".to_owned(), 1),
                ("SpringJoint".to_owned(), schema),
            ]),
            supported_asset_formats: vec!["gltf".into(), "png".into()],
            used_asset_formats: vec!["gltf".into()],
            domain_extensions: vec![],
        }
    }

    #[test]
    fn clean_world_has_no_findings() {
        let driver = DriverManifest::from_toml_str(SPRING).unwrap();
        let findings = scan(&world(2, "0.4.1"), &[driver], &LicensePolicy::default());
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn detects_schema_mismatch_before_runtime() {
        let driver = DriverManifest::from_toml_str(SPRING).unwrap();
        let findings = scan(&world(1, "0.4.1"), &[driver], &LicensePolicy::default());
        assert!(findings
            .iter()
            .any(|f| f.kind == FindingKind::SchemaMismatch));
    }

    #[test]
    fn detects_abi_missing_capability_unsupported_format_and_license() {
        let text = SPRING
            .replace(
                "license = \"MIT OR Apache-2.0\"",
                "license = \"GPL-3.0-only\"",
            )
            .replace(
                "read = [\"Transform\", \"RigidBody\"]",
                "read = [\"Transform\", \"Terrain\"]",
            );
        let driver = DriverManifest::from_toml_str(&text).unwrap();
        let mut w = world(2, "0.6.0");
        w.used_asset_formats.push("fbx".into());
        let findings = scan(&w, &[driver], &LicensePolicy::default());
        let kinds: Vec<FindingKind> = findings.iter().map(|f| f.kind).collect();
        assert!(kinds.contains(&FindingKind::DriverAbiMismatch));
        assert!(kinds.contains(&FindingKind::MissingCapability));
        assert!(kinds.contains(&FindingKind::UnsupportedAssetFormat));
        assert!(kinds.contains(&FindingKind::LicenseViolation));
    }

    #[test]
    fn domain_conflicts_are_reported_once_per_pair() {
        let mut w = world(2, "0.4.1");
        w.domain_extensions = vec![
            DomainExtension {
                name: "games".into(),
                version: "0.1.0".into(),
                conflicts_with: vec!["sim".into()],
            },
            DomainExtension {
                name: "sim".into(),
                version: "0.1.0".into(),
                conflicts_with: vec![],
            },
        ];
        let findings = scan(&w, &[], &LicensePolicy::default());
        let conflicts: Vec<_> = findings
            .iter()
            .filter(|f| f.kind == FindingKind::DomainConflict)
            .collect();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].subject, "games + sim");
    }
}
