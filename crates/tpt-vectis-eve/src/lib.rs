// SPDX-License-Identifier: MIT OR Apache-2.0
//! AI-assisted shaping and repair (DESIGN.md sections 9, 16, 17).
//!
//! Rule: AI proposes, Vectis verifies, Nova loads only approved artifacts.
//!
//! This crate defines the proposal record and the admission rules. It does not call any model.
//! Every proposal must carry provenance (model, seed, prompt hash) so the run can be reproduced,
//! and no proposal reaches the live world without a passing shadow test that it did not produce
//! for itself.

use tpt_vectis_cas::{sha256, Encoder};

/// What the model was asked to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalKind {
    /// A patch to a driver's source or NDR program.
    DriverPatch,
    /// A sketch of an adapter between two schema versions.
    AdapterSketch,
    /// A suggested asset cleanup, for example a collision-hull repair.
    CleanupSuggestion,
    /// An explanation of a shader error. Advisory only, never applied.
    ShaderErrorExplanation,
    /// Draft of a schema migration.
    MigrationDraft,
}

impl ProposalKind {
    /// Stable tag used in records.
    pub fn tag(self) -> &'static str {
        match self {
            Self::DriverPatch => "driver_patch",
            Self::AdapterSketch => "adapter_sketch",
            Self::CleanupSuggestion => "cleanup_suggestion",
            Self::ShaderErrorExplanation => "shader_error_explanation",
            Self::MigrationDraft => "migration_draft",
        }
    }
}

/// What is needed to reproduce a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    /// Model identifier and version, for example `claude-sonnet-5-5`.
    pub model: String,
    /// Sampling seed. Recorded even when the model is not seedable, so the record is complete.
    pub seed: u64,
    /// SHA-256 of the prompt, hex. The prompt itself is stored elsewhere.
    pub prompt_sha256: String,
}

/// A proposed change. It is data. Nothing applies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Stable id for this proposal.
    pub id: String,
    /// What it proposes.
    pub kind: ProposalKind,
    /// Driver it targets, if any.
    pub target_driver: Option<String>,
    /// How to reproduce it.
    pub provenance: Provenance,
    /// The proposed content, for example a unified diff.
    pub body: String,
}

/// Result of a shadow test run against a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowResult {
    /// Proposal the run was for.
    pub proposal_id: String,
    /// Content hash of the proposal that was actually run, hex. Must match the proposal.
    pub proposal_digest: String,
    /// Whether the shadow run passed.
    pub passed: bool,
    /// Identifier of the run, for the audit log.
    pub run_id: String,
}

/// Why a proposal is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EveError {
    /// Provenance field missing or malformed.
    #[error("proposal `{id}` has no usable provenance: {field}")]
    MissingProvenance {
        /// Proposal id.
        id: String,
        /// Which field is wrong.
        field: &'static str,
    },
    /// Empty body.
    #[error("proposal `{0}` has an empty body")]
    EmptyBody(String),
    /// No shadow test was supplied for a live admission.
    #[error("proposal `{0}` has not been shadow-tested")]
    NotShadowTested(String),
    /// The shadow result is for a different proposal.
    #[error("shadow result is for proposal `{got}`, not `{expected}`")]
    ShadowForOtherProposal {
        /// This proposal.
        expected: String,
        /// The proposal the result names.
        got: String,
    },
    /// The shadow run was run against different content than this proposal has.
    #[error("shadow result was produced for different content than proposal `{0}`")]
    DigestMismatch(String),
    /// The shadow run failed.
    #[error("shadow run `{run}` failed for proposal `{id}`")]
    ShadowFailed {
        /// Proposal id.
        id: String,
        /// Failing run.
        run: String,
    },
}

/// Content digest of a proposal (hex). Covers everything that affects what would be applied.
pub fn digest(p: &Proposal) -> String {
    let mut enc = Encoder::new();
    enc.put_str("tpt-vectis/proposal/v1")
        .put_str(&p.id)
        .put_str(p.kind.tag())
        .put_str(p.target_driver.as_deref().unwrap_or(""))
        .put_str(&p.provenance.model)
        .put_u64(p.provenance.seed)
        .put_str(&p.provenance.prompt_sha256)
        .put_str(&p.body);
    sha256(&enc.finish()).to_hex()
}

/// Check the record is complete and reproducible. Does not judge whether it is correct.
pub fn validate_record(p: &Proposal) -> Result<(), EveError> {
    let missing = |field: &'static str| EveError::MissingProvenance {
        id: p.id.clone(),
        field,
    };
    if p.id.trim().is_empty() {
        return Err(missing("id"));
    }
    if p.provenance.model.trim().is_empty() {
        return Err(missing("model"));
    }
    let hash = &p.provenance.prompt_sha256;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing("prompt_sha256"));
    }
    if p.body.trim().is_empty() {
        return Err(EveError::EmptyBody(p.id.clone()));
    }
    Ok(())
}

/// Admission to the live world.
///
/// Every AI-generated proposal needs a shadow result that passed, names this proposal, and was
/// computed over this proposal's exact digest. Anything else is refused.
pub fn admit_live(p: &Proposal, shadow: Option<&ShadowResult>) -> Result<(), EveError> {
    validate_record(p)?;
    let shadow = shadow.ok_or_else(|| EveError::NotShadowTested(p.id.clone()))?;
    if shadow.proposal_id != p.id {
        return Err(EveError::ShadowForOtherProposal {
            expected: p.id.clone(),
            got: shadow.proposal_id.clone(),
        });
    }
    if shadow.proposal_digest != digest(p) {
        return Err(EveError::DigestMismatch(p.id.clone()));
    }
    if !shadow.passed {
        return Err(EveError::ShadowFailed {
            id: p.id.clone(),
            run: shadow.run_id.clone(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal() -> Proposal {
        Proposal {
            id: "prop-001".into(),
            kind: ProposalKind::AdapterSketch,
            target_driver: Some("nova.physics.spring_joint".into()),
            provenance: Provenance {
                model: "claude-sonnet-5-5".into(),
                seed: 42,
                prompt_sha256: sha256(b"prompt").to_hex(),
            },
            body: "--- a/adapter.rs\n+++ b/adapter.rs\n".into(),
        }
    }

    fn shadow_for(p: &Proposal, passed: bool) -> ShadowResult {
        ShadowResult {
            proposal_id: p.id.clone(),
            proposal_digest: digest(p),
            passed,
            run_id: "run-7".into(),
        }
    }

    #[test]
    fn complete_record_validates() {
        assert_eq!(validate_record(&proposal()), Ok(()));
    }

    #[test]
    fn missing_provenance_is_refused() {
        let mut p = proposal();
        p.provenance.model = " ".into();
        assert!(matches!(
            validate_record(&p),
            Err(EveError::MissingProvenance { field: "model", .. })
        ));

        let mut p = proposal();
        p.provenance.prompt_sha256 = "not-a-hash".into();
        assert!(matches!(
            validate_record(&p),
            Err(EveError::MissingProvenance {
                field: "prompt_sha256",
                ..
            })
        ));
    }

    #[test]
    fn live_admission_needs_a_passing_shadow_test_for_this_exact_proposal() {
        let p = proposal();
        assert!(matches!(
            admit_live(&p, None),
            Err(EveError::NotShadowTested(_))
        ));
        assert_eq!(admit_live(&p, Some(&shadow_for(&p, true))), Ok(()));
        assert!(matches!(
            admit_live(&p, Some(&shadow_for(&p, false))),
            Err(EveError::ShadowFailed { .. })
        ));
    }

    #[test]
    fn a_shadow_run_of_different_content_does_not_transfer() {
        let p = proposal();
        let mut edited = p.clone();
        edited.body.push_str("+ extra line\n");
        let shadow = shadow_for(&edited, true);
        assert!(matches!(
            admit_live(&p, Some(&shadow)),
            Err(EveError::DigestMismatch(_))
        ));
    }

    #[test]
    fn a_shadow_run_for_another_proposal_is_refused() {
        let p = proposal();
        let mut other = p.clone();
        other.id = "prop-002".into();
        assert!(matches!(
            admit_live(&p, Some(&shadow_for(&other, true))),
            Err(EveError::ShadowForOtherProposal { .. })
        ));
    }

    #[test]
    fn digest_changes_with_provenance() {
        let p = proposal();
        let mut q = p.clone();
        q.provenance.seed = 43;
        assert_ne!(digest(&p), digest(&q), "seed is part of what was run");
    }
}
