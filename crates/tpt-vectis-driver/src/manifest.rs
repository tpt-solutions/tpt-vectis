// SPDX-License-Identifier: MIT OR Apache-2.0
//! `driver.toml` parsing and validation.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use semver::Version;
use serde::{Deserialize, Serialize};
use tpt_vectis_core::{CoreError, Id, Issue, VersionRange};

use crate::capability::EFFECTS;

/// A parsed and validated driver manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverManifest {
    /// `[driver]`.
    pub driver: DriverSection,
    /// `[capabilities]`.
    #[serde(default)]
    pub capabilities: Capabilities,
    /// `[compatibility]`.
    pub compatibility: DriverCompat,
    /// `[verification]`.
    #[serde(default)]
    pub verification: Verification,
}

/// `[driver]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverSection {
    /// Dotted driver id, for example `nova.physics.spring_joint`.
    pub id: Id,
    /// Driver version (semver).
    pub version: Version,
    /// Component this driver implements, for example `nova.physics.SpringJoint`.
    pub component: Id,
    /// Component schema version the driver is written against. Accepts `"2"` or `2`.
    #[serde(deserialize_with = "de_schema_version")]
    pub schema_version: u32,
    /// Execution model.
    pub execution: Execution,
    /// SPDX license expression for the driver's own code. Checked by the compatibility scanner.
    #[serde(default)]
    pub license: Option<String>,
    /// Driver ABI version. Native drivers must declare the ABI they were built against.
    #[serde(default)]
    pub abi: Option<u32>,
}

/// Execution model. Native drivers are trusted-only (DESIGN.md section 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Execution {
    /// Sandboxed: no unsafe code, no forbidden effects.
    Sandbox,
    /// Trusted native code. Must be signed and loaded only when trusted.
    Native,
    /// WebAssembly in the sandbox: no imports, fuel metered, checked by `tpt-vectis-wasm`.
    Wasm,
}

/// `[capabilities]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Components the driver may read.
    #[serde(default)]
    pub read: Vec<Id>,
    /// Components the driver may write.
    #[serde(default)]
    pub write: Vec<Id>,
    /// Event types the driver may emit.
    #[serde(default)]
    pub emit: Vec<Id>,
    /// Effects the driver must never perform: `filesystem`, `network`, or `process`.
    #[serde(default)]
    pub forbid: Vec<String>,
}

/// `[compatibility]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverCompat {
    /// Nova versions this driver runs on.
    pub nova: VersionRange,
    /// Earlier driver versions this one supersedes. Used for rollback targets.
    #[serde(default)]
    pub replaces: Vec<Version>,
}

/// `[verification]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    /// Named invariants that must hold at runtime, for example `finite_position`.
    #[serde(default)]
    pub requires: Vec<String>,
}

fn de_schema_version<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrInt {
        Int(u32),
        Str(String),
    }
    match StrOrInt::deserialize(deserializer)? {
        StrOrInt::Int(n) => Ok(n),
        StrOrInt::Str(s) => s.trim().parse::<u32>().map_err(|_| {
            serde::de::Error::custom(format!("schema_version `{s}` is not a positive integer"))
        }),
    }
}

impl DriverManifest {
    /// Parse and validate a `driver.toml` document.
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        let manifest: Self = toml::from_str(input).map_err(|e| CoreError::Parse {
            source_name: "driver.toml".into(),
            message: e.to_string(),
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read, parse, and validate a `driver.toml` file.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let text = fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&text)
    }

    /// Semantic checks. All issues are returned together.
    pub fn validate(&self) -> Result<(), CoreError> {
        let mut issues = Vec::new();

        if self.driver.schema_version == 0 {
            issues.push(Issue::new("driver.schema_version", "must be at least 1"));
        }

        // Effects must be known names, with no duplicates.
        let mut seen_effects = BTreeSet::new();
        for effect in &self.capabilities.forbid {
            if !EFFECTS.contains(&effect.as_str()) {
                issues.push(Issue::new(
                    "capabilities.forbid",
                    format!(
                        "unknown effect `{effect}`; expected one of {}",
                        EFFECTS.join(", ")
                    ),
                ));
            } else if !seen_effects.insert(effect.as_str()) {
                issues.push(Issue::new(
                    "capabilities.forbid",
                    format!("duplicate effect `{effect}`"),
                ));
            }
        }

        check_unique_ids(&self.capabilities.read, "capabilities.read", &mut issues);
        check_unique_ids(&self.capabilities.write, "capabilities.write", &mut issues);
        check_unique_ids(&self.capabilities.emit, "capabilities.emit", &mut issues);

        // Replaced versions must be strictly older, and not repeated.
        let mut seen_replaces = BTreeSet::new();
        for old in &self.compatibility.replaces {
            if *old >= self.driver.version {
                issues.push(Issue::new(
                    "compatibility.replaces",
                    format!(
                        "`{old}` must be older than this driver's version {}",
                        self.driver.version
                    ),
                ));
            }
            if !seen_replaces.insert(old.clone()) {
                issues.push(Issue::new(
                    "compatibility.replaces",
                    format!("duplicate version `{old}`"),
                ));
            }
        }

        for (i, check) in self.verification.requires.iter().enumerate() {
            let valid = !check.is_empty()
                && check
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && check.starts_with(|c: char| c.is_ascii_lowercase());
            if !valid {
                issues.push(Issue::new(
                    format!("verification.requires[{i}]"),
                    format!("`{check}` must be a lowercase snake_case check name"),
                ));
            }
        }

        if let Some(license) = &self.driver.license {
            if license.trim().is_empty() {
                issues.push(Issue::new(
                    "driver.license",
                    "must not be empty when present",
                ));
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(CoreError::Validation(issues))
        }
    }
}

fn check_unique_ids(ids: &[Id], field: &str, issues: &mut Vec<Issue>) {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id.as_str()) {
            issues.push(Issue::new(field, format!("duplicate entry `{id}`")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPRING: &str = include_str!("../tests/fixtures/spring_joint.toml");

    #[test]
    fn spec_example_parses_with_the_missing_quote_fixed() {
        let m = DriverManifest::from_toml_str(SPRING).unwrap();
        assert_eq!(m.driver.id.as_str(), "nova.physics.spring_joint");
        assert_eq!(m.driver.schema_version, 2);
        assert_eq!(
            m.compatibility.replaces,
            vec![Version::new(0, 2, 0), Version::new(0, 2, 1)]
        );
        assert_eq!(m.verification.requires.len(), 3);
    }

    #[test]
    fn schema_version_accepts_string_or_integer() {
        let as_int = SPRING.replace("schema_version = \"2\"", "schema_version = 2");
        assert_eq!(
            DriverManifest::from_toml_str(&as_int)
                .unwrap()
                .driver
                .schema_version,
            2
        );
        let bad = SPRING.replace("schema_version = \"2\"", "schema_version = \"two\"");
        assert!(DriverManifest::from_toml_str(&bad).is_err());
    }

    #[test]
    fn unknown_forbid_effect_is_rejected() {
        let bad = SPRING.replace("\"process\"]", "\"gpu\"]");
        let err = DriverManifest::from_toml_str(&bad).unwrap_err().to_string();
        assert!(err.contains("unknown effect `gpu`"), "{err}");
    }

    #[test]
    fn replaces_must_be_older_than_the_driver() {
        let bad = SPRING.replace(
            "replaces = [\"0.2.0\", \"0.2.1\"]",
            "replaces = [\"0.3.0\"]",
        );
        let err = DriverManifest::from_toml_str(&bad).unwrap_err().to_string();
        assert!(err.contains("must be older"), "{err}");
    }

    #[test]
    fn bad_component_id_is_reported() {
        let bad = SPRING.replace(
            "component = \"nova.physics.SpringJoint\"",
            "component = \"nova physics\"",
        );
        assert!(DriverManifest::from_toml_str(&bad).is_err());
    }

    #[test]
    fn duplicate_capability_entries_are_rejected() {
        let bad = SPRING.replace(
            "read = [\"Transform\", \"RigidBody\"]",
            "read = [\"Transform\", \"Transform\"]",
        );
        let err = DriverManifest::from_toml_str(&bad).unwrap_err().to_string();
        assert!(err.contains("duplicate entry `Transform`"), "{err}");
    }
}
