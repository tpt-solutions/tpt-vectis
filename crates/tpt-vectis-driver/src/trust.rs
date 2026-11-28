// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trusted native drivers (DESIGN.md section 11, phase 3).
//!
//! A native driver is loaded only when all of these hold:
//! * its manifest declares `abi = NATIVE_ABI`, the ABI this crate was built against;
//! * it has a rollback target;
//! * its artifact hash carries an ed25519 signature from a key in the trusted set.
//!
//! Signature body: `[32] public key` then `[64] signature`, over the 32-byte artifact hash.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::build::DriverBuild;
use crate::manifest::Execution;

/// The native driver ABI version this build of tpt-vectis accepts.
pub const NATIVE_ABI: u32 = 1;
/// Length of a signature body.
pub const SIGNATURE_BODY_LEN: usize = 32 + 64;

/// Why a native driver is not trusted.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TrustError {
    /// The driver is sandboxed, so this gate does not apply.
    #[error("driver `{0}` is not a native driver")]
    NotNative(String),
    /// The declared ABI is missing or does not match.
    #[error("native driver must declare abi = {expected}; it declares {declared:?}")]
    AbiMismatch {
        /// What the manifest says.
        declared: Option<u32>,
        /// What this build accepts.
        expected: u32,
    },
    /// Native drivers need a rollback target.
    #[error("native driver has no rollback target")]
    NoRollback,
    /// The signature body has the wrong length.
    #[error("signature body must be {SIGNATURE_BODY_LEN} bytes, got {0}")]
    BadSignatureLength(usize),
    /// The public key bytes are not a valid ed25519 key.
    #[error("signature names an invalid public key")]
    BadKey,
    /// The signing key is not one the caller trusts.
    #[error("signed by a key that is not trusted")]
    Untrusted,
    /// The signature does not verify over the artifact hash.
    #[error("signature does not verify over the artifact hash")]
    BadSignature,
}

/// Produce a signature body for a native driver's artifact.
pub fn sign_native_artifact(build: &DriverBuild, key: &SigningKey) -> Vec<u8> {
    let signature = key.sign(&build.artifact_hash.0);
    let mut body = Vec::with_capacity(SIGNATURE_BODY_LEN);
    body.extend_from_slice(key.verifying_key().as_bytes());
    body.extend_from_slice(&signature.to_bytes());
    body
}

/// Check every condition for loading `build` as a native driver.
pub fn verify_native_trust(
    build: &DriverBuild,
    signature_body: &[u8],
    trusted: &[VerifyingKey],
) -> Result<(), TrustError> {
    let id = build.manifest.driver.id.to_string();
    if build.manifest.driver.execution != Execution::Native {
        return Err(TrustError::NotNative(id));
    }
    let declared = build.manifest.driver.abi;
    if declared != Some(NATIVE_ABI) {
        return Err(TrustError::AbiMismatch {
            declared,
            expected: NATIVE_ABI,
        });
    }
    if build.rollback.rollback_to.is_none() {
        return Err(TrustError::NoRollback);
    }
    if signature_body.len() != SIGNATURE_BODY_LEN {
        return Err(TrustError::BadSignatureLength(signature_body.len()));
    }
    let mut key_bytes = [0u8; 32];
    key_bytes.copy_from_slice(&signature_body[..32]);
    let mut sig_bytes = [0u8; 64];
    sig_bytes.copy_from_slice(&signature_body[32..]);

    let signer = VerifyingKey::from_bytes(&key_bytes).map_err(|_| TrustError::BadKey)?;
    if !trusted.iter().any(|k| k.as_bytes() == signer.as_bytes()) {
        return Err(TrustError::Untrusted);
    }
    signer
        .verify_strict(&build.artifact_hash.0, &Signature::from_bytes(&sig_bytes))
        .map_err(|_| TrustError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::{build_driver, BuildContext, DRIVER_MANIFEST};
    use std::fs;

    const SPRING: &str = include_str!("../tests/fixtures/spring_joint.toml");
    const CLEAN: &str = "pub fn step(x: f32) -> f32 { x * 0.5 }\n";

    fn native_build(manifest: &str, source: &str) -> (tempfile::TempDir, DriverBuild) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(DRIVER_MANIFEST), manifest).unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), source).unwrap();
        let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
        (dir, build)
    }

    fn trusted_native() -> String {
        SPRING.replace("execution = \"sandbox\"", "execution = \"native\"\nabi = 1")
    }

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    #[test]
    fn signed_native_driver_from_a_trusted_key_is_accepted() {
        let (_d, build) = native_build(&trusted_native(), CLEAN);
        let k = key(3);
        let body = sign_native_artifact(&build, &k);
        assert_eq!(
            verify_native_trust(&build, &body, &[k.verifying_key()]),
            Ok(())
        );
    }

    #[test]
    fn untrusted_signer_is_refused() {
        let (_d, build) = native_build(&trusted_native(), CLEAN);
        let body = sign_native_artifact(&build, &key(3));
        assert_eq!(
            verify_native_trust(&build, &body, &[key(4).verifying_key()]),
            Err(TrustError::Untrusted)
        );
    }

    #[test]
    fn signature_for_different_sources_does_not_transfer() {
        let (_d1, original) = native_build(&trusted_native(), CLEAN);
        let (_d2, tampered) = native_build(&trusted_native(), "pub fn step() -> f32 { 9.0 }\n");
        let k = key(3);
        let body = sign_native_artifact(&original, &k);
        assert_eq!(
            verify_native_trust(&tampered, &body, &[k.verifying_key()]),
            Err(TrustError::BadSignature)
        );
    }

    #[test]
    fn abi_must_match_exactly() {
        let missing = SPRING.replace("execution = \"sandbox\"", "execution = \"native\"");
        let (_d, build) = native_build(&missing, CLEAN);
        let k = key(3);
        let body = sign_native_artifact(&build, &k);
        assert_eq!(
            verify_native_trust(&build, &body, &[k.verifying_key()]),
            Err(TrustError::AbiMismatch {
                declared: None,
                expected: NATIVE_ABI
            })
        );
    }

    #[test]
    fn sandboxed_drivers_are_not_subject_to_this_gate() {
        let (_d, build) = native_build(SPRING, CLEAN);
        let k = key(3);
        let body = sign_native_artifact(&build, &k);
        assert!(matches!(
            verify_native_trust(&build, &body, &[k.verifying_key()]),
            Err(TrustError::NotNative(_))
        ));
    }

    #[test]
    fn native_driver_without_rollback_is_refused() {
        let first = trusted_native().replace("replaces = [\"0.2.0\", \"0.2.1\"]", "");
        let (_d, build) = native_build(&first, CLEAN);
        let k = key(3);
        let body = sign_native_artifact(&build, &k);
        assert_eq!(
            verify_native_trust(&build, &body, &[k.verifying_key()]),
            Err(TrustError::NoRollback)
        );
    }

    #[test]
    fn malformed_signature_bodies_are_refused() {
        let (_d, build) = native_build(&trusted_native(), CLEAN);
        let k = key(3);
        assert_eq!(
            verify_native_trust(&build, &[0u8; 10], &[k.verifying_key()]),
            Err(TrustError::BadSignatureLength(10))
        );
    }
}
