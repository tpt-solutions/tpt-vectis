// SPDX-License-Identifier: MIT OR Apache-2.0
//! Build node definitions and cache-key computation.

use std::fmt;

use tpt_vectis_cas::{sha256, ContentId, Encoder};

/// Domain separator mixed into every node key. Bump it if the key layout changes.
const KEY_DOMAIN: &str = "tpt-vectis/node-key/v1";

/// Unique name of a node within a graph, for example `asset:textures/rock.png`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BuildNodeId(String);

impl BuildNodeId {
    /// Wrap a name. Empty names are rejected by [`crate::BuildGraph::add_node`].
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BuildNodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What kind of step a node performs. Part of the cache key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BuildNodeKind {
    /// Imports a raw source file.
    Import,
    /// Transforms one or more inputs into derived artifacts.
    Transform,
    /// Assembles outputs into a bundle.
    Bundle,
    /// Compiles a driver.
    Driver,
    /// A domain-defined kind.
    Custom(String),
}

impl BuildNodeKind {
    /// Stable tag used in cache keys.
    pub fn tag(&self) -> &str {
        match self {
            Self::Import => "import",
            Self::Transform => "transform",
            Self::Bundle => "bundle",
            Self::Driver => "driver",
            Self::Custom(name) => name,
        }
    }
}

/// The tool that performs a node, with its version. Bump the version to invalidate its outputs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ToolId {
    /// Tool name, for example `raw-import`.
    pub name: String,
    /// Tool version string.
    pub version: String,
}

impl ToolId {
    /// Construct a tool identifier.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }
}

/// Target platform or profile, for example `linux-x86_64`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BuildTarget(pub String);

/// A named output of a node.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutputSpec {
    /// Output name. Must not contain tabs or newlines.
    pub name: String,
}

impl OutputSpec {
    /// Construct an output spec.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// One deterministic build step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildNode {
    /// Unique node name.
    pub id: BuildNodeId,
    /// Step kind.
    pub kind: BuildNodeKind,
    /// External inputs, already stored in the CAS. Upstream outputs are appended by the builder.
    pub inputs: Vec<ContentId>,
    /// Tool that runs the step.
    pub tool: ToolId,
    /// Hash of the node's configuration (options, flags).
    pub config_hash: ContentId,
    /// Target platform or profile.
    pub target: BuildTarget,
    /// Declared outputs, in order.
    pub outputs: Vec<OutputSpec>,
    /// Domain schema version this node was written against.
    pub schema_version: u32,
}

impl BuildNode {
    /// Build a node with no external inputs, an empty config, and schema version 1.
    pub fn new(id: BuildNodeId, kind: BuildNodeKind, tool: ToolId, target: BuildTarget) -> Self {
        Self {
            id,
            kind,
            inputs: Vec::new(),
            tool,
            config_hash: sha256(b""),
            target,
            outputs: Vec::new(),
            schema_version: 1,
        }
    }

    /// Cache key for this node, given the complete ordered list of input hashes
    /// (external inputs followed by upstream output hashes).
    ///
    /// The key covers the node's identity, kind, input hashes, tool name and version,
    /// config hash, target, output names, and schema version. Changing any of them
    /// produces a different key.
    pub fn key(&self, input_hashes: &[ContentId]) -> ContentId {
        let mut enc = Encoder::new();
        enc.put_str(KEY_DOMAIN)
            .put_str(self.id.as_str())
            .put_str(self.kind.tag())
            .put_u64(input_hashes.len() as u64);
        for input in input_hashes {
            enc.put_id(input);
        }
        enc.put_str(&self.tool.name)
            .put_str(&self.tool.version)
            .put_id(&self.config_hash)
            .put_str(&self.target.0)
            .put_u32(self.schema_version)
            .put_u64(self.outputs.len() as u64);
        for output in &self.outputs {
            enc.put_str(&output.name);
        }
        sha256(&enc.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> BuildNode {
        let mut n = BuildNode::new(
            BuildNodeId::new("asset:a.png"),
            BuildNodeKind::Import,
            ToolId::new("raw-import", "1"),
            BuildTarget("linux-x86_64".into()),
        );
        n.outputs.push(OutputSpec::new("asset"));
        n
    }

    #[test]
    fn key_is_stable_for_identical_inputs() {
        let input = [sha256(b"x")];
        assert_eq!(node().key(&input), node().key(&input));
    }

    #[test]
    fn every_key_component_participates() {
        let base = node();
        let input = [sha256(b"x")];
        let k = base.key(&input);

        let mut changed = base.clone();
        changed.tool.version = "2".into();
        assert_ne!(changed.key(&input), k, "tool version");

        let mut changed = base.clone();
        changed.config_hash = sha256(b"cfg");
        assert_ne!(changed.key(&input), k, "config hash");

        let mut changed = base.clone();
        changed.target = BuildTarget("windows-x86_64".into());
        assert_ne!(changed.key(&input), k, "target");

        let mut changed = base.clone();
        changed.schema_version = 2;
        assert_ne!(changed.key(&input), k, "schema version");

        assert_ne!(base.key(&[sha256(b"y")]), k, "input hash");
        assert_ne!(base.key(&[]), k, "input count");
    }
}
