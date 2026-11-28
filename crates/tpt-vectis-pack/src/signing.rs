// SPDX-License-Identifier: MIT OR Apache-2.0
//! ed25519 signing of the pack root hash. Uses `ed25519-dalek` (BSD-3-Clause).
//!
//! Signature section body: `[32] public key` then `[64] signature`.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use tpt_vectis_cas::ContentId;

use crate::{Hex, PackError};

/// Length of an ed25519 public key.
pub const PUBLIC_KEY_LEN: usize = 32;
/// Length of an ed25519 signature.
pub const SIGNATURE_LEN: usize = 64;
const BODY_LEN: usize = PUBLIC_KEY_LEN + SIGNATURE_LEN;

/// Build a signing key from a 32-byte seed. Key generation and storage are outside this
/// crate (see todo.md, section 11). The CLI reads the seed from a hex file.
pub fn generate_signing_key_from_seed(seed: &[u8; 32]) -> SigningKey {
    SigningKey::from_bytes(seed)
}

/// Produce a signature section body over `root`.
pub(crate) fn sign_root(key: &SigningKey, root: &ContentId) -> Vec<u8> {
    let signature = key.sign(&root.0);
    let mut body = Vec::with_capacity(BODY_LEN);
    body.extend_from_slice(key.verifying_key().as_bytes());
    body.extend_from_slice(&signature.to_bytes());
    body
}

/// Verify a signature section body against `root`.
///
/// If `trusted` is given, the embedded key must equal it. Otherwise the embedded key is
/// accepted as-is, and the caller must decide whether to trust it.
pub(crate) fn verify_root(
    body: &[u8],
    root: &ContentId,
    trusted: Option<&VerifyingKey>,
) -> Result<VerifyingKey, PackError> {
    if body.len() != BODY_LEN {
        return Err(PackError::Signature(format!(
            "signature body must be {BODY_LEN} bytes, got {}",
            body.len()
        )));
    }
    let mut key_bytes = [0u8; PUBLIC_KEY_LEN];
    key_bytes.copy_from_slice(&body[..PUBLIC_KEY_LEN]);
    let mut sig_bytes = [0u8; SIGNATURE_LEN];
    sig_bytes.copy_from_slice(&body[PUBLIC_KEY_LEN..]);

    let key = VerifyingKey::from_bytes(&key_bytes)
        .map_err(|e| PackError::Signature(format!("invalid public key: {e}")))?;
    if let Some(expected) = trusted {
        if expected.as_bytes() != key.as_bytes() {
            return Err(PackError::Signature(format!(
                "signed by {}, which is not the trusted key {}",
                Hex(key.as_bytes()),
                Hex(expected.as_bytes())
            )));
        }
    }
    let signature = Signature::from_bytes(&sig_bytes);
    key.verify_strict(&root.0, &signature)
        .map_err(|e| PackError::Signature(format!("signature does not verify: {e}")))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_vectis_cas::sha256;

    #[test]
    fn sign_then_verify_and_reject_tampering() {
        let key = generate_signing_key_from_seed(&[7u8; 32]);
        let root = sha256(b"pack root");
        let body = sign_root(&key, &root);
        let vk = verify_root(&body, &root, Some(&key.verifying_key())).unwrap();
        assert_eq!(vk.as_bytes(), key.verifying_key().as_bytes());

        let other_root = sha256(b"different root");
        assert!(verify_root(&body, &other_root, None).is_err());

        let mut flipped = body.clone();
        flipped[40] ^= 1;
        assert!(verify_root(&flipped, &root, None).is_err());
    }

    #[test]
    fn untrusted_signer_is_rejected_when_trust_is_pinned() {
        let signer = generate_signing_key_from_seed(&[1u8; 32]);
        let pinned = generate_signing_key_from_seed(&[2u8; 32]);
        let root = sha256(b"r");
        let body = sign_root(&signer, &root);
        assert!(verify_root(&body, &root, Some(&pinned.verifying_key())).is_err());
    }
}
