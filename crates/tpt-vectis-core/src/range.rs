// SPDX-License-Identifier: MIT OR Apache-2.0
//! Version ranges such as `nova = ">=0.4.0,<0.6.0"`.

use std::fmt;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// A semver requirement with explicit operators.
///
/// Bare versions such as `0.4.0` are rejected. In semver a bare version means a caret
/// range (`^0.4.0`), which silently allows `0.5.x`. Requiring an explicit operator
/// makes the bounds visible in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct VersionRange {
    req: VersionReq,
    source: String,
}

impl VersionRange {
    /// Parse a range. Components are separated by commas and each has an operator.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        let trimmed = input.trim();
        let invalid = |reason: String| CoreError::InvalidRange {
            value: input.to_owned(),
            reason,
        };
        if trimmed.is_empty() {
            return Err(invalid("range is empty".into()));
        }
        for part in trimmed.split(',') {
            let part = part.trim();
            if part.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(invalid(format!(
                    "`{part}` has no operator; write it as `>={part}` or `={part}`"
                )));
            }
        }
        let req = VersionReq::parse(trimmed).map_err(|e| invalid(e.to_string()))?;
        Ok(Self {
            req,
            source: trimmed.to_owned(),
        })
    }

    /// Whether `version` satisfies the range.
    pub fn contains(&self, version: &Version) -> bool {
        self.req.matches(version)
    }

    /// The normalized source text.
    pub fn as_str(&self) -> &str {
        &self.source
    }
}

/// Parse a semantic version, with a message suitable for manifests.
pub fn parse_version(input: &str) -> Result<Version, CoreError> {
    Version::parse(input.trim()).map_err(|e| CoreError::InvalidVersion {
        value: input.to_owned(),
        reason: e.to_string(),
    })
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

impl TryFrom<String> for VersionRange {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<VersionRange> for String {
    fn from(range: VersionRange) -> Self {
        range.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bounded_range() {
        let r = VersionRange::parse(">=0.4.0,<0.6.0").unwrap();
        assert!(r.contains(&Version::parse("0.4.1").unwrap()));
        assert!(r.contains(&Version::parse("0.5.9").unwrap()));
        assert!(!r.contains(&Version::parse("0.6.0").unwrap()));
        assert!(!r.contains(&Version::parse("0.3.9").unwrap()));
    }

    #[test]
    fn rejects_bare_version_with_hint() {
        let err = VersionRange::parse("0.4.0").unwrap_err().to_string();
        assert!(err.contains("no operator"), "{err}");
    }

    #[test]
    fn rejects_empty_and_garbage() {
        assert!(VersionRange::parse("   ").is_err());
        assert!(VersionRange::parse(">=banana").is_err());
    }

    #[test]
    fn version_parse_reports_value() {
        let err = parse_version("1.2").unwrap_err().to_string();
        assert!(err.contains("1.2"), "{err}");
    }
}
