// SPDX-License-Identifier: MIT OR Apache-2.0
//! Domain manifests (DESIGN.md section 12). A domain repo such as `tpt-nova-games`
//! ships one of these so that tpt-vectis can build its assets and drivers without
//! knowing what the domain means.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Issue};
use crate::range::VersionRange;

/// A parsed and validated domain manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainManifest {
    /// `[domain]`.
    pub domain: DomainSection,
    /// `[schemas]`: logical schema name to file path.
    #[serde(default)]
    pub schemas: BTreeMap<String, String>,
    /// `[drivers]`.
    #[serde(default)]
    pub drivers: DomainDrivers,
    /// `[assets]`.
    #[serde(default)]
    pub assets: DomainAssets,
    /// `[compatibility]`.
    pub compatibility: DomainCompatibility,
}

/// `[domain]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainSection {
    /// Short domain name, for example `games`, `sim`, or `viz`.
    pub name: String,
    /// Crate that implements the domain, for example `tpt-nova-games`.
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// Domain crate version (semver).
    pub version: String,
}

/// `[drivers]`. The directory key is `dir`. (The spec's `目录` was a typo.)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainDrivers {
    /// Directory holding the domain's driver sources.
    #[serde(default = "default_dir")]
    pub dir: String,
}

impl Default for DomainDrivers {
    fn default() -> Self {
        Self { dir: default_dir() }
    }
}

fn default_dir() -> String {
    "drivers".to_owned()
}

/// `[assets]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainAssets {
    /// Importer names this domain uses.
    #[serde(default)]
    pub importers: Vec<String>,
}

/// `[compatibility]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainCompatibility {
    /// Nova versions the domain supports.
    pub nova: VersionRange,
}

impl DomainManifest {
    /// Parse and validate a domain manifest from TOML text.
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        let manifest: Self = toml::from_str(input).map_err(|e| CoreError::Parse {
            source_name: "domain manifest".into(),
            message: e.to_string(),
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read, parse, and validate a domain manifest file.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let text = fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&text)
    }

    /// Check domain rules. All issues are returned together.
    pub fn validate(&self) -> Result<(), CoreError> {
        let mut issues = Vec::new();
        if !is_domain_name(&self.domain.name) {
            issues.push(Issue::new(
                "domain.name",
                format!(
                    "`{}` must be lowercase ASCII letters, digits, `_` or `-`, starting with a letter",
                    self.domain.name
                ),
            ));
        }
        if !self.domain.crate_name.starts_with("tpt-nova-") {
            issues.push(Issue::new(
                "domain.crate",
                format!("`{}` must start with `tpt-nova-`", self.domain.crate_name),
            ));
        }
        if let Err(e) = crate::range::parse_version(&self.domain.version) {
            issues.push(Issue::new("domain.version", e.to_string()));
        }
        if self.drivers.dir.trim().is_empty() {
            issues.push(Issue::new("drivers.dir", "must not be empty"));
        }
        for (name, path) in &self.schemas {
            if path.trim().is_empty() {
                issues.push(Issue::new(
                    format!("schemas.{name}"),
                    "path must not be empty",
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

fn is_domain_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAMES: &str = include_str!("../tests/fixtures/games.toml");
    const SIM: &str = include_str!("../tests/fixtures/sim.toml");
    const VIZ: &str = include_str!("../tests/fixtures/viz.toml");

    #[test]
    fn games_sim_viz_manifests_parse_with_the_same_core() {
        let games = DomainManifest::from_toml_str(GAMES).unwrap();
        let sim = DomainManifest::from_toml_str(SIM).unwrap();
        let viz = DomainManifest::from_toml_str(VIZ).unwrap();
        assert_eq!(games.domain.name, "games");
        assert_eq!(sim.domain.crate_name, "tpt-nova-sim");
        assert_eq!(viz.assets.importers, vec!["point_cloud", "cad_assembly"]);
        assert_eq!(viz.drivers.dir, "drivers");
        assert_eq!(
            sim.schemas.get("sensors").map(String::as_str),
            Some("schemas/sensors.nova.json")
        );
    }

    #[test]
    fn rejects_bad_domain_fields_all_at_once() {
        let input = r#"
[domain]
name = "Games Mode"
crate = "games-core"
version = "one"

[compatibility]
nova = ">=0.4.0"
"#;
        let err = DomainManifest::from_toml_str(input).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("domain.name"), "{text}");
        assert!(text.contains("domain.crate"), "{text}");
        assert!(text.contains("domain.version"), "{text}");
    }

    #[test]
    fn spec_typo_key_is_rejected() {
        let input = GAMES.replace("dir = \"drivers\"", "目录 = \"drivers\"");
        assert!(DomainManifest::from_toml_str(&input).is_err());
    }
}
