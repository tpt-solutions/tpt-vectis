// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reads `cargo metadata --format-version 1` output and classifies dependencies by scope.
//!
//! Scope rules, applied to dependencies declared by workspace members:
//! * normal dependency -> Direct
//! * `kind = "build"` -> Build
//! * `kind = "dev"` -> Dev
//! * `optional = true` -> Optional
//!
//! If the same package is declared more than once, the scope listed first in [`DepScope`]
//! wins (Direct, then Transitive, Build, Dev, Optional).
//!
//! Anything reached only through another dependency is Transitive. Workspace members and
//! path dependencies (no `source`) are our own code and are not checked.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::check::{DepScope, PackageLicense};
use crate::LicenseError;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<RawPackage>,
    workspace_members: Vec<String>,
}

#[derive(Deserialize)]
struct RawPackage {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    source: Option<String>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawDependency {
    name: String,
    kind: Option<String>,
    #[serde(default)]
    optional: bool,
}

/// Convert `cargo metadata` JSON into the packages to check.
pub fn packages_from_metadata(json: &str) -> Result<Vec<PackageLicense>, LicenseError> {
    let meta: Metadata =
        serde_json::from_str(json).map_err(|e| LicenseError::Metadata(e.to_string()))?;

    // Scope per dependency name, from workspace members' declarations. Strongest wins.
    let mut scopes: BTreeMap<String, DepScope> = BTreeMap::new();
    for pkg in meta
        .packages
        .iter()
        .filter(|p| meta.workspace_members.contains(&p.id))
    {
        for dep in &pkg.dependencies {
            let scope = if dep.optional {
                DepScope::Optional
            } else {
                match dep.kind.as_deref() {
                    None => DepScope::Direct,
                    Some("build") => DepScope::Build,
                    Some("dev") => DepScope::Dev,
                    Some(_) => DepScope::Transitive,
                }
            };
            let entry = scopes.entry(dep.name.clone()).or_insert(scope);
            if scope < *entry {
                *entry = scope;
            }
        }
    }

    let mut out = Vec::new();
    for pkg in &meta.packages {
        if meta.workspace_members.contains(&pkg.id) || pkg.source.is_none() {
            continue;
        }
        out.push(PackageLicense {
            name: pkg.name.clone(),
            version: pkg.version.clone(),
            license: pkg.license.as_deref().map(normalize_legacy_license),
            scope: scopes
                .get(&pkg.name)
                .copied()
                .unwrap_or(DepScope::Transitive),
        });
    }
    Ok(out)
}

/// Rewrite the pre-SPDX `A/B` separator as ` OR `. Only the slash form is changed. Anything
/// else is left for the SPDX parser to judge.
pub fn normalize_legacy_license(text: &str) -> String {
    if text.contains('/') && !text.contains(['(', ')']) {
        text.split('/')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" OR ")
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = r#"{
      "packages": [
        {"id":"ws 0.1.0 (path)","name":"ws","version":"0.1.0","license":"MIT","source":null,
         "dependencies":[
           {"name":"serde","kind":null,"optional":false},
           {"name":"cc","kind":"build","optional":false},
           {"name":"pretty","kind":"dev","optional":false},
           {"name":"fancy","kind":null,"optional":true}
         ]},
        {"id":"serde 1.0.0 (registry)","name":"serde","version":"1.0.0","license":"MIT OR Apache-2.0","source":"registry"},
        {"id":"cc 1.0.0 (registry)","name":"cc","version":"1.0.0","license":"MIT OR Apache-2.0","source":"registry"},
        {"id":"pretty 1.0.0 (registry)","name":"pretty","version":"1.0.0","license":"MIT","source":"registry"},
        {"id":"fancy 1.0.0 (registry)","name":"fancy","version":"1.0.0","license":null,"source":"registry"},
        {"id":"itoa 1.0.0 (registry)","name":"itoa","version":"1.0.0","license":"MIT OR Apache-2.0","source":"registry"}
      ],
      "workspace_members": ["ws 0.1.0 (path)"]
    }"#;

    #[test]
    fn classifies_scopes_and_skips_workspace_members() {
        let pkgs = packages_from_metadata(META).unwrap();
        let by_name: BTreeMap<_, _> = pkgs.iter().map(|p| (p.name.as_str(), p.scope)).collect();
        assert_eq!(by_name["serde"], DepScope::Direct);
        assert_eq!(by_name["cc"], DepScope::Build);
        assert_eq!(by_name["pretty"], DepScope::Dev);
        assert_eq!(by_name["fancy"], DepScope::Optional);
        assert_eq!(by_name["itoa"], DepScope::Transitive);
        assert!(!by_name.contains_key("ws"));
    }

    #[test]
    fn strongest_scope_wins_when_declared_twice() {
        let json = META.replace(
            "{\"name\":\"pretty\",\"kind\":\"dev\",\"optional\":false}",
            "{\"name\":\"pretty\",\"kind\":null,\"optional\":false}",
        );
        let pkgs = packages_from_metadata(&json).unwrap();
        let pretty = pkgs.iter().find(|p| p.name == "pretty").unwrap();
        assert_eq!(pretty.scope, DepScope::Direct);
    }

    #[test]
    fn legacy_slash_separator_is_read_as_or() {
        // Some crates still declare `MIT/Apache-2.0`, which is not valid SPDX. It means the same
        // as `MIT OR Apache-2.0`, so it is normalized before evaluation.
        assert_eq!(
            normalize_legacy_license("MIT/Apache-2.0"),
            "MIT OR Apache-2.0"
        );
        assert_eq!(
            normalize_legacy_license("MIT OR Apache-2.0"),
            "MIT OR Apache-2.0"
        );
    }

    #[test]
    fn bad_json_is_a_metadata_error() {
        assert!(matches!(
            packages_from_metadata("{"),
            Err(LicenseError::Metadata(_))
        ));
    }
}
