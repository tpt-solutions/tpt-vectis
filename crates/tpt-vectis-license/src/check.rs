// SPDX-License-Identifier: MIT OR Apache-2.0
//! Running the policy over packages and producing a report.

use serde::{Deserialize, Serialize};

use crate::exit;
use crate::policy::LicensePolicy;

/// Why a package is in the dependency graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepScope {
    /// A normal dependency of a workspace member.
    Direct,
    /// A dependency of a dependency.
    Transitive,
    /// A build dependency of a workspace member.
    Build,
    /// A dev dependency of a workspace member.
    Dev,
    /// An optional dependency of a workspace member.
    Optional,
}

/// One package and its declared license.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageLicense {
    /// Crate name.
    pub name: String,
    /// Crate version.
    pub version: String,
    /// Declared SPDX expression, if any.
    pub license: Option<String>,
    /// Dependency scope.
    pub scope: DepScope,
}

/// A package that fails the policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    /// Crate name.
    pub name: String,
    /// Crate version.
    pub version: String,
    /// Dependency scope.
    pub scope: DepScope,
    /// Declared license, or `<none>`.
    pub license: String,
    /// Why it fails.
    pub reason: String,
}

/// Result of a policy check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseReport {
    /// Number of packages checked.
    pub checked: usize,
    /// Failing packages, sorted by name and version.
    pub violations: Vec<Violation>,
    /// True when there are no violations.
    pub passed: bool,
}

impl LicenseReport {
    /// Process exit code for the CLI.
    pub fn exit_code(&self) -> i32 {
        if self.passed {
            exit::OK
        } else {
            exit::VIOLATIONS
        }
    }

    /// Human-readable multi-line report.
    pub fn render_text(&self) -> String {
        let mut out = format!("checked {} packages\n", self.checked);
        if self.passed {
            out.push_str("license policy: PASS\n");
        } else {
            out.push_str(&format!(
                "license policy: FAIL ({} violations)\n",
                self.violations.len()
            ));
            for v in &self.violations {
                out.push_str(&format!(
                    "  - {} {} [{:?}] license={}: {}\n",
                    v.name, v.version, v.scope, v.license, v.reason
                ));
            }
        }
        out
    }
}

/// Check every package against `policy`.
pub fn check_packages(policy: &LicensePolicy, packages: &[PackageLicense]) -> LicenseReport {
    let mut violations: Vec<Violation> = packages
        .iter()
        .filter_map(|pkg| {
            let (license, reason) = match &pkg.license {
                None => ("<none>".to_owned(), "no license declared".to_owned()),
                Some(text) => match policy.check_str(text) {
                    Ok(true) => return None,
                    Ok(false) => (
                        text.clone(),
                        "license is not satisfiable under the policy".to_owned(),
                    ),
                    Err(e) => (text.clone(), format!("invalid SPDX expression: {e}")),
                },
            };
            Some(Violation {
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                scope: pkg.scope,
                license,
                reason,
            })
        })
        .collect();
    violations.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    LicenseReport {
        checked: packages.len(),
        passed: violations.is_empty(),
        violations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, license: Option<&str>, scope: DepScope) -> PackageLicense {
        PackageLicense {
            name: name.into(),
            version: "1.0.0".into(),
            license: license.map(Into::into),
            scope,
        }
    }

    #[test]
    fn passing_set_has_exit_ok() {
        let packages = vec![
            pkg("serde", Some("MIT OR Apache-2.0"), DepScope::Direct),
            pkg(
                "proc-macro2",
                Some("MIT OR Apache-2.0"),
                DepScope::Transitive,
            ),
        ];
        let report = check_packages(&LicensePolicy::default(), &packages);
        assert!(report.passed);
        assert_eq!(report.exit_code(), exit::OK);
        assert!(report.render_text().contains("PASS"));
    }

    #[test]
    fn violations_cover_missing_bad_and_copyleft() {
        let packages = vec![
            pkg("zeta", Some("GPL-3.0-only"), DepScope::Dev),
            pkg("alpha", None, DepScope::Transitive),
            pkg("broken", Some("MIT OR"), DepScope::Build),
            pkg("ok", Some("ISC"), DepScope::Direct),
        ];
        let report = check_packages(&LicensePolicy::default(), &packages);
        assert_eq!(report.checked, 4);
        assert!(!report.passed);
        assert_eq!(report.exit_code(), exit::VIOLATIONS);
        let names: Vec<&str> = report.violations.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["alpha", "broken", "zeta"], "sorted");
        assert!(report.violations[1].reason.contains("invalid SPDX"));
        assert_eq!(report.violations[0].license, "<none>");
    }

    #[test]
    fn scope_is_preserved_in_violations() {
        let report = check_packages(
            &LicensePolicy::default(),
            &[pkg("x", Some("AGPL-3.0"), DepScope::Optional)],
        );
        assert_eq!(report.violations[0].scope, DepScope::Optional);
    }
}
