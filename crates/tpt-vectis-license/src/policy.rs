// SPDX-License-Identifier: MIT OR Apache-2.0
//! License policy: which licenses are acceptable, and how expressions are judged.
//!
//! Default policy (DESIGN.md section 13):
//! * allow: MIT, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, BSL-1.0, Unicode-DFS-2016, Unicode-3.0
//! * deny (by prefix): GPL-, AGPL-, LGPL-, MPL-, SSPL-, BUSL-, LicenseRef-, and the words
//!   NOASSERTION, unknown, proprietary
//! * exceptions: none. `Apache-2.0` alone is not allowed. It is accepted only inside an OR
//!   with an allowed license, such as `MIT OR Apache-2.0`.
//!
//! Users can narrow or extend the policy in a `vectis-license.toml` file.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::spdx::{self, Expr};
use crate::LicenseError;

const DEFAULT_ALLOW: &[&str] = &[
    "MIT",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "BSL-1.0",
    "Unicode-DFS-2016",
    "Unicode-3.0",
];

/// Patterns ending in `-` match any id that starts with them. Other patterns match exactly.
const DEFAULT_DENY: &[&str] = &[
    "GPL-",
    "AGPL-",
    "LGPL-",
    "MPL-",
    "SSPL-",
    "BUSL-",
    "LicenseRef-",
    "NOASSERTION",
    "unknown",
    "proprietary",
];

/// A license policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicensePolicy {
    allow: BTreeSet<String>,
    deny: Vec<String>,
    exceptions: BTreeSet<String>,
}

impl Default for LicensePolicy {
    fn default() -> Self {
        Self {
            allow: DEFAULT_ALLOW.iter().map(|s| (*s).to_owned()).collect(),
            deny: DEFAULT_DENY.iter().map(|s| (*s).to_owned()).collect(),
            exceptions: BTreeSet::new(),
        }
    }
}

/// On-disk form of `vectis-license.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyFile {
    /// `[licenses]`.
    #[serde(default)]
    pub licenses: LicensesSection,
    /// `[[redistributed]]`: toolchains or binaries shipped to users, with their licenses.
    #[serde(default)]
    pub redistributed: Vec<Redistributed>,
}

/// `[licenses]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LicensesSection {
    /// Replaces the default allow-list when present.
    #[serde(default)]
    pub allow: Option<Vec<String>>,
    /// Added to the default deny patterns.
    #[serde(default)]
    pub deny: Vec<String>,
    /// Explicit exceptions, written as `License WITH Exception`.
    #[serde(default)]
    pub exceptions: Vec<String>,
}

/// A redistributed component.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redistributed {
    /// Component name, for example a shader compiler.
    pub name: String,
    /// SPDX expression for its license.
    pub license: String,
}

impl PolicyFile {
    /// Parse a policy file.
    pub fn from_toml_str(input: &str) -> Result<Self, LicenseError> {
        toml::from_str(input).map_err(|e| LicenseError::Policy(e.to_string()))
    }

    /// Build the effective policy from this file.
    pub fn policy(&self) -> Result<LicensePolicy, LicenseError> {
        let mut policy = LicensePolicy::default();
        if let Some(allow) = &self.licenses.allow {
            policy.allow = allow.iter().cloned().collect();
        }
        policy.deny.extend(self.licenses.deny.iter().cloned());
        for exception in &self.licenses.exceptions {
            let parsed = spdx::parse(exception)
                .map_err(|e| LicenseError::Policy(format!("exception `{exception}`: {e}")))?;
            if !matches!(parsed, Expr::WithException { .. }) {
                return Err(LicenseError::Policy(format!(
                    "exception `{exception}` must have the form `License WITH Exception`"
                )));
            }
            policy.exceptions.insert(parsed.to_string());
        }
        Ok(policy)
    }
}

impl LicensePolicy {
    /// Whether a single license id is acceptable on its own.
    pub fn allows_id(&self, id: &str) -> bool {
        !self.denies_id(id) && self.allow.contains(id)
    }

    fn denies_id(&self, id: &str) -> bool {
        self.deny.iter().any(|pattern| {
            if pattern.ends_with('-') {
                id.starts_with(pattern.as_str())
            } else {
                id == pattern
            }
        })
    }

    /// Whether an expression is satisfiable under this policy. OR needs one satisfiable branch,
    /// AND needs all of them, and WITH needs an explicit exception.
    pub fn satisfies(&self, expr: &Expr) -> bool {
        match expr {
            Expr::License(id) => self.allows_id(id),
            Expr::WithException { license, exception } => {
                let key = format!("{license} WITH {exception}");
                self.exceptions.contains(&key) && !self.denies_id(license)
            }
            Expr::And(items) => items.iter().all(|e| self.satisfies(e)),
            Expr::Or(items) => items.iter().any(|e| self.satisfies(e)),
        }
    }

    /// Parse and evaluate an expression string.
    pub fn check_str(&self, text: &str) -> Result<bool, spdx::SpdxError> {
        Ok(self.satisfies(&spdx::parse(text)?))
    }

    /// Allowed license ids, in order.
    pub fn allowed_ids(&self) -> impl Iterator<Item = &str> {
        self.allow.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_license_with_mit_option_is_accepted() {
        let p = LicensePolicy::default();
        assert_eq!(p.check_str("MIT OR Apache-2.0"), Ok(true));
        assert_eq!(p.check_str("Apache-2.0 OR BSD-3-Clause"), Ok(true));
    }

    #[test]
    fn apache_only_is_rejected() {
        let p = LicensePolicy::default();
        assert_eq!(p.check_str("Apache-2.0"), Ok(false));
        assert_eq!(p.check_str("Apache-2.0 WITH LLVM-exception"), Ok(false));
    }

    #[test]
    fn copyleft_and_unknown_are_rejected() {
        let p = LicensePolicy::default();
        for bad in [
            "GPL-3.0-only",
            "AGPL-3.0",
            "LGPL-2.1",
            "MPL-2.0",
            "SSPL-1.0",
            "BUSL-1.1",
            "NOASSERTION",
            "unknown",
            "LicenseRef-Acme",
        ] {
            assert_eq!(p.check_str(bad), Ok(false), "{bad}");
        }
    }

    #[test]
    fn and_requires_every_term() {
        let p = LicensePolicy::default();
        assert_eq!(p.check_str("MIT AND GPL-2.0-only"), Ok(false));
        assert_eq!(p.check_str("MIT AND ISC"), Ok(true));
        assert_eq!(p.check_str("MIT OR GPL-2.0-only"), Ok(true));
    }

    #[test]
    fn unicode_and_bsl_are_allowed() {
        let p = LicensePolicy::default();
        assert_eq!(p.check_str("(MIT OR Apache-2.0) AND Unicode-3.0"), Ok(true));
        assert_eq!(p.check_str("BSL-1.0"), Ok(true));
    }

    #[test]
    fn explicit_exception_is_honored_only_when_configured() {
        let strict = LicensePolicy::default();
        assert_eq!(
            strict.check_str("Apache-2.0 WITH LLVM-exception"),
            Ok(false)
        );

        let file = PolicyFile::from_toml_str(
            "[licenses]\nexceptions = [\"Apache-2.0 WITH LLVM-exception\"]\n",
        )
        .unwrap();
        let p = file.policy().unwrap();
        assert_eq!(p.check_str("Apache-2.0 WITH LLVM-exception"), Ok(true));
    }

    #[test]
    fn policy_file_can_narrow_allow_list_and_extend_deny() {
        let file = PolicyFile::from_toml_str("[licenses]\nallow = [\"MIT\"]\ndeny = [\"Acme-\"]\n")
            .unwrap();
        let p = file.policy().unwrap();
        assert_eq!(p.check_str("ISC"), Ok(false), "allow list replaced");
        assert_eq!(p.check_str("MIT"), Ok(true));
        assert_eq!(p.check_str("Acme-1.0"), Ok(false), "extra deny pattern");
    }

    #[test]
    fn bad_exception_form_is_rejected() {
        let file = PolicyFile::from_toml_str("[licenses]\nexceptions = [\"MIT\"]\n").unwrap();
        assert!(file.policy().is_err());
    }
}
