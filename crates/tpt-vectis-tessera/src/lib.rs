// SPDX-License-Identifier: MIT OR Apache-2.0
//! Distributed compute for tpt-vectis (DESIGN.md section 16).
//!
//! Local builds always work and are the default. This crate decides which nodes *may* run on a
//! remote worker, and checks what a worker sends back. It contains no network code. A transport
//! would sit on top of [`RemoteJob`] and [`verify_result`].
//!
//! Rules:
//! * Only nodes whose tool is on the allow-list may leave the machine. The default list holds
//!   deterministic, license-clean tools (texture compression, LOD generation, shader compilation,
//!   and similar).
//! * Signing and key operations never leave the machine.
//! * Driver nodes are verified locally.
//! * A result is accepted only if it is for the job's key, which is the node's key recomputed from
//!   the input ids. Because nodes are deterministic and content-addressed, a retried job gives the
//!   same key and the same output, so retries are safe.

use std::collections::BTreeSet;

use tpt_vectis_cas::ContentId;
use tpt_vectis_dag::{BuildGraph, BuildNode, BuildNodeId, BuildNodeKind};

/// Tools that may run remotely by default. Each is deterministic and license-clean.
pub const DEFAULT_REMOTE_TOOLS: &[&str] = &[
    "texture-compress",
    "mesh-lod",
    "shader-compile",
    "light-bake",
    "collision-hull",
    "dataset-preprocess",
];

/// Which nodes may run remotely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePolicy {
    /// Tool names allowed to run remotely.
    pub allowed_tools: BTreeSet<String>,
}

impl Default for RemotePolicy {
    fn default() -> Self {
        Self {
            allowed_tools: DEFAULT_REMOTE_TOOLS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }
}

/// Where a node runs, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// Runs on the local machine.
    Local {
        /// Why it cannot go remote.
        reason: String,
    },
    /// May run on a remote worker.
    Remote,
}

/// Decide where `node` runs. Rules are checked in order and the first match wins.
pub fn classify(node: &BuildNode, policy: &RemotePolicy) -> Placement {
    let local = |reason: &str| Placement::Local {
        reason: reason.to_owned(),
    };
    let tool = node.tool.name.as_str();
    let is_signing = matches!(&node.kind, BuildNodeKind::Custom(k) if k == "sign" || k == "key")
        || tool.contains("sign")
        || tool.contains("key");
    if is_signing {
        return local("signing and key operations never leave the machine");
    }
    if node.kind == BuildNodeKind::Driver {
        return local("driver nodes are verified locally");
    }
    if !policy.allowed_tools.contains(tool) {
        return local(&format!("tool `{tool}` is not on the remote allow-list"));
    }
    Placement::Remote
}

/// Split a graph into local and remote node ids, both in id order.
pub fn split(graph: &BuildGraph, policy: &RemotePolicy) -> (Vec<BuildNodeId>, Vec<BuildNodeId>) {
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for node in graph.nodes() {
        match classify(node, policy) {
            Placement::Local { .. } => local.push(node.id.clone()),
            Placement::Remote => remote.push(node.id.clone()),
        }
    }
    (local, remote)
}

/// Work sent to a worker. It is self-describing: the worker needs no project state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteJob {
    /// Node being computed.
    pub node: BuildNodeId,
    /// Input object ids, in the order the executor expects them.
    pub input_ids: Vec<ContentId>,
    /// The key the result must match.
    pub key: ContentId,
}

impl RemoteJob {
    /// Build a job for `node`, given its complete input list (external inputs, then upstream outputs).
    pub fn new(node: &BuildNode, input_ids: Vec<ContentId>) -> Self {
        let key = node.key(&input_ids);
        Self {
            node: node.id.clone(),
            input_ids,
            key,
        }
    }
}

/// Why a returned result is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultError {
    /// The result claims a different key than the job asked for.
    #[error("result key {got} does not match job key {expected}")]
    WrongKey {
        /// The job's key.
        expected: ContentId,
        /// The key in the result.
        got: ContentId,
    },
    /// The job's inputs do not produce the key it claims, so the job itself is inconsistent.
    #[error("job key does not match its node and inputs")]
    InconsistentJob,
    /// The number of outputs does not match the node's declaration.
    #[error("node declares {expected} outputs but the result has {got}")]
    OutputCount {
        /// Declared outputs.
        expected: usize,
        /// Outputs received.
        got: usize,
    },
}

/// Check a worker's result against the job and the node. Accepting only matching keys means a
/// faulty or malicious worker cannot put bytes under the wrong key.
pub fn verify_result(
    node: &BuildNode,
    job: &RemoteJob,
    result_key: ContentId,
    output_ids: &[ContentId],
) -> Result<(), ResultError> {
    if node.key(&job.input_ids) != job.key {
        return Err(ResultError::InconsistentJob);
    }
    if result_key != job.key {
        return Err(ResultError::WrongKey {
            expected: job.key,
            got: result_key,
        });
    }
    if output_ids.len() != node.outputs.len() {
        return Err(ResultError::OutputCount {
            expected: node.outputs.len(),
            got: output_ids.len(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_vectis_cas::sha256;
    use tpt_vectis_dag::{BuildTarget, OutputSpec, ToolId};

    fn node(name: &str, tool: &str, kind: BuildNodeKind) -> BuildNode {
        let mut n = BuildNode::new(
            BuildNodeId::new(name),
            kind,
            ToolId::new(tool, "1"),
            BuildTarget("linux-x86_64".into()),
        );
        n.outputs.push(OutputSpec::new("out"));
        n
    }

    #[test]
    fn allow_listed_deterministic_tools_may_go_remote() {
        let n = node("tex", "texture-compress", BuildNodeKind::Transform);
        assert_eq!(classify(&n, &RemotePolicy::default()), Placement::Remote);
    }

    #[test]
    fn signing_and_keys_never_leave_the_machine() {
        let policy = RemotePolicy {
            allowed_tools: ["sign-artifact".to_owned()].into_iter().collect(),
        };
        let by_tool = node("s", "sign-artifact", BuildNodeKind::Transform);
        assert!(matches!(
            classify(&by_tool, &policy),
            Placement::Local { .. }
        ));
        let by_kind = node("k", "anything", BuildNodeKind::Custom("key".into()));
        assert!(matches!(
            classify(&by_kind, &policy),
            Placement::Local { .. }
        ));
    }

    #[test]
    fn tools_off_the_allow_list_stay_local_with_a_reason() {
        let n = node("ai", "ai-upscale", BuildNodeKind::Transform);
        match classify(&n, &RemotePolicy::default()) {
            Placement::Local { reason } => assert!(reason.contains("allow-list"), "{reason}"),
            other => panic!("expected local, got {other:?}"),
        }
    }

    #[test]
    fn drivers_are_always_local() {
        let mut policy = RemotePolicy::default();
        policy.allowed_tools.insert("driver-build".into());
        let n = node("d", "driver-build", BuildNodeKind::Driver);
        assert!(matches!(classify(&n, &policy), Placement::Local { .. }));
    }

    #[test]
    fn split_partitions_a_graph() {
        let mut g = BuildGraph::new();
        g.add_node(node("tex", "texture-compress", BuildNodeKind::Transform))
            .unwrap();
        g.add_node(node("ai", "ai-upscale", BuildNodeKind::Transform))
            .unwrap();
        let (local, remote) = split(&g, &RemotePolicy::default());
        assert_eq!(remote, vec![BuildNodeId::new("tex")]);
        assert_eq!(local, vec![BuildNodeId::new("ai")]);
    }

    #[test]
    fn results_must_match_the_job_key_and_output_count() {
        let n = node("tex", "texture-compress", BuildNodeKind::Transform);
        let inputs = vec![sha256(b"texture")];
        let job = RemoteJob::new(&n, inputs);
        let outputs = vec![sha256(b"compressed")];

        assert_eq!(verify_result(&n, &job, job.key, &outputs), Ok(()));
        assert!(matches!(
            verify_result(&n, &job, sha256(b"other"), &outputs),
            Err(ResultError::WrongKey { .. })
        ));
        assert!(matches!(
            verify_result(&n, &job, job.key, &[]),
            Err(ResultError::OutputCount {
                expected: 1,
                got: 0
            })
        ));
    }

    #[test]
    fn a_job_with_a_forged_key_is_inconsistent() {
        let n = node("tex", "texture-compress", BuildNodeKind::Transform);
        let mut job = RemoteJob::new(&n, vec![sha256(b"texture")]);
        job.key = sha256(b"forged");
        assert_eq!(
            verify_result(&n, &job, job.key, &[sha256(b"x")]),
            Err(ResultError::InconsistentJob)
        );
    }

    #[test]
    fn retries_are_idempotent_because_keys_are_deterministic() {
        let n = node("tex", "texture-compress", BuildNodeKind::Transform);
        let a = RemoteJob::new(&n, vec![sha256(b"texture")]);
        let b = RemoteJob::new(&n, vec![sha256(b"texture")]);
        assert_eq!(a, b);
    }
}
