// SPDX-License-Identifier: MIT OR Apache-2.0
//! Error types shared across tpt-vectis crates.

use std::fmt;
use std::path::PathBuf;

/// One validation problem, tied to the field it concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Dotted field path, for example `nova.version` or `drivers[0].id`.
    pub field: String,
    /// Human-readable explanation.
    pub message: String,
}

impl Issue {
    /// Build an issue for `field`.
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}`: {}", self.field, self.message)
    }
}

/// Errors produced by the core crate.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// An identifier does not match the required grammar.
    #[error("invalid identifier `{value}`: {reason}")]
    InvalidId {
        /// The rejected value.
        value: String,
        /// Why it was rejected.
        reason: &'static str,
    },

    /// A version range string could not be parsed.
    #[error("invalid version range `{value}`: {reason}")]
    InvalidRange {
        /// The rejected value.
        value: String,
        /// Why it was rejected.
        reason: String,
    },

    /// A semantic version string could not be parsed.
    #[error("invalid version `{value}`: {reason}")]
    InvalidVersion {
        /// The rejected value.
        value: String,
        /// Why it was rejected.
        reason: String,
    },

    /// A TOML document could not be parsed or did not match the schema.
    #[error("failed to parse {source_name}: {message}")]
    Parse {
        /// File name or description of the input.
        source_name: String,
        /// Parser message, including line and column when available.
        message: String,
    },

    /// A parsed document failed semantic validation. All issues are reported together.
    #[error("{}", format_issues(.0))]
    Validation(Vec<Issue>),

    /// Reading a file failed.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The path that could not be read.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

fn format_issues(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Convenience alias.
pub type Result<T, E = CoreError> = std::result::Result<T, E>;
