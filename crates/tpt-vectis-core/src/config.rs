// SPDX-License-Identifier: MIT OR Apache-2.0
//! `vectis.toml`: the project manifest.
//!
//! ```toml
//! [project]
//! name = "my-world"
//!
//! [nova]
//! version = ">=0.4.0,<0.6.0"
//!
//! [assets]
//! dirs = ["assets"]
//!
//! [drivers]
//! dirs = ["drivers"]
//!
//! [pack]
//! output = "dist/world.nvpk"
//! ```

use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Issue};
use crate::range::VersionRange;

/// Parsed and validated `vectis.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    /// `[project]` section.
    pub project: ProjectSection,
    /// `[nova]` section: target Nova versions.
    pub nova: NovaSection,
    /// `[assets]` section.
    #[serde(default)]
    pub assets: AssetsSection,
    /// `[drivers]` section.
    #[serde(default)]
    pub drivers: DriversSection,
    /// `[pack]` section.
    #[serde(default)]
    pub pack: PackSection,
}

/// `[project]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSection {
    /// Project name, used in pack manifests.
    pub name: String,
}

/// `[nova]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NovaSection {
    /// Nova versions this project targets, for example `>=0.4.0,<0.6.0`.
    pub version: VersionRange,
}

/// `[assets]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsSection {
    /// Directories scanned for source assets, relative to the project root.
    #[serde(default = "default_asset_dirs")]
    pub dirs: Vec<String>,
}

impl Default for AssetsSection {
    fn default() -> Self {
        Self {
            dirs: default_asset_dirs(),
        }
    }
}

/// `[drivers]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriversSection {
    /// Driver source directories, each containing a `driver.toml`.
    #[serde(default = "default_driver_dirs")]
    pub dirs: Vec<String>,
}

impl Default for DriversSection {
    fn default() -> Self {
        Self {
            dirs: default_driver_dirs(),
        }
    }
}

/// `[pack]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackSection {
    /// Output path for `vectis pack`.
    #[serde(default = "default_pack_output")]
    pub output: String,
}

impl Default for PackSection {
    fn default() -> Self {
        Self {
            output: default_pack_output(),
        }
    }
}

fn default_asset_dirs() -> Vec<String> {
    vec!["assets".to_owned()]
}

fn default_driver_dirs() -> Vec<String> {
    vec!["drivers".to_owned()]
}

fn default_pack_output() -> String {
    "dist/world.nvpk".to_owned()
}

impl ProjectConfig {
    /// Parse and validate a `vectis.toml` document.
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        let config: Self = toml::from_str(input).map_err(|e| CoreError::Parse {
            source_name: "vectis.toml".into(),
            message: e.to_string(),
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Read, parse, and validate `path`.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        let text = fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&text)
    }

    /// Check semantic rules that serde cannot express. All issues are returned together.
    pub fn validate(&self) -> Result<(), CoreError> {
        let mut issues = Vec::new();
        if self.project.name.trim().is_empty() {
            issues.push(Issue::new("project.name", "must not be empty"));
        }
        check_relative_dirs(&self.assets.dirs, "assets.dirs", &mut issues);
        check_relative_dirs(&self.drivers.dirs, "drivers.dirs", &mut issues);
        if self.pack.output.trim().is_empty() {
            issues.push(Issue::new("pack.output", "must not be empty"));
        }
        if issues.is_empty() {
            Ok(())
        } else {
            Err(CoreError::Validation(issues))
        }
    }
}

/// Directories must be relative and must not escape the project root with `..`.
pub(crate) fn check_relative_dirs(dirs: &[String], field: &str, issues: &mut Vec<Issue>) {
    if dirs.is_empty() {
        issues.push(Issue::new(field, "must list at least one directory"));
    }
    for (i, dir) in dirs.iter().enumerate() {
        let path = Path::new(dir);
        let escapes = path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        });
        if dir.trim().is_empty() || escapes || path.is_absolute() {
            issues.push(Issue::new(
                format!("{field}[{i}]"),
                format!("`{dir}` must be a non-empty relative path inside the project"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[project]
name = "sim-demo"

[nova]
version = ">=0.4.0,<0.6.0"
"#;

    #[test]
    fn defaults_are_applied() {
        let cfg = ProjectConfig::from_toml_str(GOOD).unwrap();
        assert_eq!(cfg.assets.dirs, vec!["assets"]);
        assert_eq!(cfg.drivers.dirs, vec!["drivers"]);
        assert_eq!(cfg.pack.output, "dist/world.nvpk");
        assert_eq!(cfg.nova.version.as_str(), ">=0.4.0,<0.6.0");
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let input = format!("{GOOD}\n[surprise]\nx = 1\n");
        let err = ProjectConfig::from_toml_str(&input)
            .unwrap_err()
            .to_string();
        assert!(err.contains("surprise"), "{err}");
    }

    #[test]
    fn escaping_dirs_are_reported_with_field_names() {
        let input = r#"
[project]
name = "x"
[nova]
version = ">=0.4.0"
[assets]
dirs = ["../secret", "/abs"]
"#;
        let err = ProjectConfig::from_toml_str(input).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("assets.dirs[0]"), "{text}");
        assert!(text.contains("assets.dirs[1]"), "{text}");
    }

    #[test]
    fn bad_nova_range_is_a_parse_error_with_location() {
        let input = GOOD.replace(">=0.4.0,<0.6.0", "0.4.0");
        let err = ProjectConfig::from_toml_str(&input)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no operator"), "{err}");
    }
}
