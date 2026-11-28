// SPDX-License-Identifier: MIT OR Apache-2.0
//! Validated dotted identifiers such as `nova.physics.spring_joint` or
//! `nova.physics.SpringJoint`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

const MAX_LEN: usize = 128;

/// A validated, dot-separated identifier.
///
/// Grammar: one or more segments separated by `.`. Each segment starts with an ASCII
/// letter and continues with ASCII letters, digits, or `_`. Total length is at most 128 bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id(String);

impl Id {
    /// Parse and validate an identifier.
    pub fn new(value: &str) -> Result<Self, CoreError> {
        validate(value)?;
        Ok(Self(value.to_owned()))
    }

    /// The identifier as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate(value: &str) -> Result<(), CoreError> {
    let invalid = |reason| CoreError::InvalidId {
        value: value.to_owned(),
        reason,
    };
    if value.is_empty() {
        return Err(invalid("identifier is empty"));
    }
    if value.len() > MAX_LEN {
        return Err(invalid("identifier is longer than 128 bytes"));
    }
    for segment in value.split('.') {
        let mut chars = segment.chars();
        match chars.next() {
            None => return Err(invalid("empty segment between dots")),
            Some(c) if !c.is_ascii_alphabetic() => {
                return Err(invalid("each segment must start with an ASCII letter"));
            }
            Some(_) => {}
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(invalid(
                "segments may contain only ASCII letters, digits, and underscores",
            ));
        }
    }
    Ok(())
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Id {
    type Err = CoreError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for Id {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        validate(&value)?;
        Ok(Self(value))
    }
}

impl From<Id> for String {
    fn from(id: Id) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_dotted_and_camel_case_ids() {
        assert!(Id::new("nova.physics.spring_joint").is_ok());
        assert!(Id::new("nova.physics.SpringJoint").is_ok());
        assert!(Id::new("Transform").is_ok());
    }

    #[test]
    fn rejects_malformed_ids() {
        for bad in [
            "",
            ".nova",
            "nova.",
            "nova..x",
            "1nova",
            "nova-physics",
            "nova physics",
        ] {
            assert!(Id::new(bad).is_err(), "should reject {bad:?}");
        }
        let too_long = "a".repeat(129);
        assert!(Id::new(&too_long).is_err());
    }
}
