// SPDX-License-Identifier: MIT OR Apache-2.0
//! Compatibility graph.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// What a node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// A component schema version.
    Schema,
    /// A driver version.
    Driver,
    /// An asset format version.
    AssetFormat,
    /// A Nova runtime version.
    Nova,
    /// A domain extension version.
    DomainExtension,
    /// A shader backend version.
    ShaderBackend,
    /// A platform capability profile.
    PlatformProfile,
}

/// A node identity: kind, name, and version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeRef {
    /// Node kind.
    pub kind: NodeKind,
    /// Name, for example `nova.physics.SpringJoint`.
    pub name: String,
    /// Version string.
    pub version: String,
}

impl NodeRef {
    /// Construct a node reference.
    pub fn new(kind: NodeKind, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            version: version.into(),
        }
    }
}

impl fmt::Display for NodeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}

/// Relationship between two nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// `from` needs `to` to function.
    Requires,
    /// `from` supplies what `to` needs.
    Provides,
    /// `from` supersedes `to`.
    Replaces,
    /// Data or code in `from` can be migrated to `to`.
    MigratesTo,
    /// `from` adapts `to` for use.
    AdaptsTo,
    /// `from` and `to` must not be used together.
    ConflictsWith,
    /// `from` has been verified to work with `to`.
    VerifiedFor,
    /// `from` has passed a shadow test against `to`.
    ShadowTestedFor,
}

/// A directed, typed edge.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Edge {
    /// Source node.
    pub from: NodeRef,
    /// Target node.
    pub to: NodeRef,
    /// Relationship.
    pub kind: EdgeKind,
}

/// Errors from graph operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompatError {
    /// An edge refers to a node that was never added.
    #[error("unknown node {0}")]
    UnknownNode(NodeRef),
}

/// The compatibility graph.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CompatGraph {
    nodes: BTreeSet<NodeRef>,
    edges: BTreeSet<Edge>,
}

impl CompatGraph {
    /// Empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a node. Adding an existing node is a no-op.
    pub fn add_node(&mut self, node: NodeRef) -> &NodeRef {
        self.nodes.insert(node.clone());
        self.nodes.get(&node).expect("just inserted")
    }

    /// Add an edge. Both endpoints must already exist.
    pub fn add_edge(
        &mut self,
        from: &NodeRef,
        to: &NodeRef,
        kind: EdgeKind,
    ) -> Result<(), CompatError> {
        if !self.nodes.contains(from) {
            return Err(CompatError::UnknownNode(from.clone()));
        }
        if !self.nodes.contains(to) {
            return Err(CompatError::UnknownNode(to.clone()));
        }
        self.edges.insert(Edge {
            from: from.clone(),
            to: to.clone(),
            kind,
        });
        Ok(())
    }

    /// Whether the edge exists.
    pub fn has_edge(&self, from: &NodeRef, to: &NodeRef, kind: EdgeKind) -> bool {
        self.edges
            .iter()
            .any(|e| e.kind == kind && e.from == *from && e.to == *to)
    }

    /// Edges leaving `node`, optionally filtered by kind.
    pub fn edges_from<'g>(
        &'g self,
        node: &'g NodeRef,
        kind: Option<EdgeKind>,
    ) -> impl Iterator<Item = &'g Edge> + 'g {
        self.edges
            .iter()
            .filter(move |e| e.from == *node && kind.is_none_or(|k| k == e.kind))
    }

    /// All nodes, in order.
    pub fn nodes(&self) -> impl Iterator<Item = &NodeRef> {
        self.nodes.iter()
    }

    /// All edges, in order.
    pub fn edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.iter()
    }

    /// Nodes of one kind and name, sorted by version.
    pub fn versions_of(&self, kind: NodeKind, name: &str) -> Vec<&NodeRef> {
        self.nodes
            .iter()
            .filter(|n| n.kind == kind && n.name == name)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_need_known_endpoints() {
        let mut g = CompatGraph::new();
        let a = g
            .add_node(NodeRef::new(NodeKind::Schema, "SpringJoint", "1"))
            .clone();
        let b = NodeRef::new(NodeKind::Schema, "SpringJoint", "2");
        assert_eq!(
            g.add_edge(&a, &b, EdgeKind::MigratesTo),
            Err(CompatError::UnknownNode(b.clone()))
        );
        g.add_node(b.clone());
        g.add_edge(&a, &b, EdgeKind::MigratesTo).unwrap();
        assert!(g.has_edge(&a, &b, EdgeKind::MigratesTo));
        assert!(!g.has_edge(&b, &a, EdgeKind::MigratesTo));
        assert_eq!(g.edges_from(&a, Some(EdgeKind::MigratesTo)).count(), 1);
        assert_eq!(g.edges_from(&a, Some(EdgeKind::Requires)).count(), 0);
    }
}
