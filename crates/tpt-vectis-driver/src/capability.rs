// SPDX-License-Identifier: MIT OR Apache-2.0
//! Capability checks. Safety rule: no driver receives capabilities it did not declare.

use crate::manifest::DriverManifest;

/// Effects a driver can forbid. Keep in sync with [`forbidden_tokens`].
pub const EFFECTS: &[&str] = &["filesystem", "network", "process"];

/// The kind of access a driver requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read a component.
    Read,
    /// Write a component.
    Write,
    /// Emit an event.
    Emit,
}

impl Access {
    fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Emit => "emit",
        }
    }
}

/// A capability check failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityError {
    /// The access is not in the manifest.
    #[error("driver `{driver}` has no `{access}` capability for `{target}`")]
    Undeclared {
        /// Driver id.
        driver: String,
        /// Access kind.
        access: &'static str,
        /// Component or event name.
        target: String,
    },
}

impl DriverManifest {
    /// Allow `access` to `target` only if the manifest declares it.
    pub fn check_access(&self, access: Access, target: &str) -> Result<(), CapabilityError> {
        let list = match access {
            Access::Read => &self.capabilities.read,
            Access::Write => &self.capabilities.write,
            Access::Emit => &self.capabilities.emit,
        };
        if list.iter().any(|id| id.as_str() == target) {
            Ok(())
        } else {
            Err(CapabilityError::Undeclared {
                driver: self.driver.id.to_string(),
                access: access.label(),
                target: target.to_owned(),
            })
        }
    }

    /// Whether this driver forbids `effect`.
    pub fn forbids(&self, effect: &str) -> bool {
        self.capabilities.forbid.iter().any(|e| e == effect)
    }
}

/// Source tokens that indicate an effect. The scan is conservative and may flag comments.
pub fn forbidden_tokens(effect: &str) -> &'static [&'static str] {
    match effect {
        "filesystem" => &["std::fs", "tokio::fs", "File::open", "File::create"],
        "network" => &["std::net", "TcpStream", "TcpListener", "UdpSocket"],
        "process" => &["std::process", "Command::new"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undeclared_access_is_refused() {
        let m = DriverManifest::from_toml_str(include_str!("../tests/fixtures/spring_joint.toml"))
            .unwrap();
        assert!(m.check_access(Access::Read, "Transform").is_ok());
        assert!(m.check_access(Access::Write, "SpringJoint").is_ok());
        let err = m.check_access(Access::Write, "Transform").unwrap_err();
        assert!(err
            .to_string()
            .contains("no `write` capability for `Transform`"));
        assert!(m.forbids("network"));
        assert!(!m.forbids("gpu"));
    }

    #[test]
    fn every_listed_effect_has_tokens() {
        for effect in EFFECTS {
            assert!(!forbidden_tokens(effect).is_empty(), "{effect}");
        }
    }
}
