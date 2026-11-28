// SPDX-License-Identifier: MIT OR Apache-2.0
//! Nova integration (DESIGN.md sections 3, 12).
//!
//! This crate reads a domain's component schemas and builds the [`WorldModel`] that the
//! compatibility scanner needs. It does not depend on tpt-nova.
//!
//! **Provisional format.** Neither DESIGN.md nor tpt-nova fixes the schema file format yet. The
//! format read here is versioned, so it can be replaced without breaking callers:
//!
//! ```json
//! {
//!   "format": "nova-components",
//!   "format_version": 1,
//!   "components": { "nova.physics.SpringJoint": { "schema_version": 2 } }
//! }
//! ```
//!
//! Changing the Nova ABI is a Level 3 engine fault (DESIGN.md section 8.2). It is not something
//! this crate can repair.

use std::collections::BTreeMap;

use serde::Deserialize;
use tpt_vectis_compat::{DomainExtension, WorldModel};
use tpt_vectis_core::range::parse_version;
use tpt_vectis_core::{DomainManifest, Id};

/// The only component schema format version this crate reads.
pub const COMPONENT_FORMAT_VERSION: u32 = 1;

/// Why a schema file or domain cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NovaError {
    /// The file is not valid JSON of the expected shape.
    #[error("invalid component schema file: {0}")]
    Parse(String),
    /// The format name or version is not one this crate reads.
    #[error("unsupported component schema format `{format}` version {version}")]
    UnsupportedFormat {
        /// Declared format name.
        format: String,
        /// Declared format version.
        version: u32,
    },
    /// A component name is not a valid identifier.
    #[error("component `{0}` is not a valid identifier")]
    BadComponentName(String),
    /// A component declares schema version 0.
    #[error("component `{0}` declares schema version 0; versions start at 1")]
    ZeroSchema(String),
}

#[derive(Deserialize)]
struct ComponentFile {
    format: String,
    format_version: u32,
    components: BTreeMap<String, ComponentEntry>,
}

#[derive(Deserialize)]
struct ComponentEntry {
    schema_version: u32,
}

/// Read a component schema file. Returns component name to schema version, in name order.
pub fn load_component_schemas(json: &str) -> Result<BTreeMap<String, u32>, NovaError> {
    let file: ComponentFile =
        serde_json::from_str(json).map_err(|e| NovaError::Parse(e.to_string()))?;
    if file.format != "nova-components" || file.format_version != COMPONENT_FORMAT_VERSION {
        return Err(NovaError::UnsupportedFormat {
            format: file.format,
            version: file.format_version,
        });
    }
    let mut out = BTreeMap::new();
    for (name, entry) in file.components {
        if Id::new(&name).is_err() {
            return Err(NovaError::BadComponentName(name));
        }
        if entry.schema_version == 0 {
            return Err(NovaError::ZeroSchema(name));
        }
        out.insert(name, entry.schema_version);
    }
    Ok(out)
}

/// The domain as the compatibility scanner sees it.
pub fn domain_extension(domain: &DomainManifest) -> DomainExtension {
    DomainExtension {
        name: domain.domain.name.clone(),
        version: domain.domain.version.clone(),
        conflicts_with: Vec::new(),
    }
}

/// Check that `nova_version` is inside the domain's supported range. Returns a message if not.
pub fn check_domain_range(domain: &DomainManifest, nova_version: &str) -> Result<(), String> {
    let nova = parse_version(nova_version).map_err(|e| e.to_string())?;
    if domain.compatibility.nova.contains(&nova) {
        Ok(())
    } else {
        Err(format!(
            "domain `{}` supports Nova {}, not {nova}",
            domain.domain.name, domain.compatibility.nova
        ))
    }
}

/// Build the world model for a compatibility scan.
///
/// `components` comes from [`load_component_schemas`]. `domains` are the loaded domain
/// extensions. `supported_formats` is what the runtime can load. `used_formats` is what the
/// world's assets use.
pub fn world_model(
    nova_version: &str,
    components: BTreeMap<String, u32>,
    domains: &[DomainManifest],
    supported_formats: &[&str],
    used_formats: &[&str],
) -> WorldModel {
    WorldModel {
        nova_version: nova_version.to_owned(),
        components,
        supported_asset_formats: supported_formats.iter().map(|s| (*s).to_owned()).collect(),
        used_asset_formats: used_formats.iter().map(|s| (*s).to_owned()).collect(),
        domain_extensions: domains.iter().map(domain_extension).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPONENTS: &str = r#"{
      "format": "nova-components",
      "format_version": 1,
      "components": {
        "nova.physics.SpringJoint": {"schema_version": 2},
        "Transform": {"schema_version": 1}
      }
    }"#;

    fn games() -> DomainManifest {
        DomainManifest::from_toml_str(include_str!(
            "../../tpt-vectis-core/tests/fixtures/games.toml"
        ))
        .unwrap()
    }

    #[test]
    fn loads_components_in_name_order() {
        let schemas = load_component_schemas(COMPONENTS).unwrap();
        assert_eq!(schemas["nova.physics.SpringJoint"], 2);
        assert_eq!(schemas.keys().next().unwrap(), "Transform");
    }

    #[test]
    fn rejects_unknown_formats_bad_names_and_zero_versions() {
        let wrong = COMPONENTS.replace("\"format_version\": 1", "\"format_version\": 9");
        assert!(matches!(
            load_component_schemas(&wrong),
            Err(NovaError::UnsupportedFormat { version: 9, .. })
        ));
        let bad_name = COMPONENTS.replace("Transform", "not a name");
        assert!(matches!(
            load_component_schemas(&bad_name),
            Err(NovaError::BadComponentName(_))
        ));
        let zero = COMPONENTS.replace("\"schema_version\": 1", "\"schema_version\": 0");
        assert!(matches!(
            load_component_schemas(&zero),
            Err(NovaError::ZeroSchema(_))
        ));
    }

    #[test]
    fn domain_range_is_checked_against_nova() {
        let d = games();
        assert!(check_domain_range(&d, "0.4.1").is_ok());
        assert!(check_domain_range(&d, "0.6.0")
            .unwrap_err()
            .contains("supports Nova"));
    }

    #[test]
    fn world_model_feeds_the_compatibility_scan() {
        let domains = [games()];
        let world = world_model(
            "0.4.1",
            load_component_schemas(COMPONENTS).unwrap(),
            &domains,
            &["png", "gltf"],
            &["png", "fbx"],
        );
        assert_eq!(world.domain_extensions[0].name, "games");
        let driver = tpt_vectis_driver::DriverManifest::from_toml_str(include_str!(
            "../../tpt-vectis-driver/tests/fixtures/spring_joint.toml"
        ))
        .unwrap();
        let findings = tpt_vectis_compat::scan(
            &world,
            &[driver],
            &tpt_vectis_license::LicensePolicy::default(),
        );
        assert!(findings.iter().any(|f| f.kind
            == tpt_vectis_compat::FindingKind::UnsupportedAssetFormat
            && f.subject == "fbx"));
        // Schema 2 matches the driver's expectation, so no schema mismatch.
        assert!(!findings
            .iter()
            .any(|f| f.kind == tpt_vectis_compat::FindingKind::SchemaMismatch));
    }
}
