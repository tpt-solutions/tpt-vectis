// SPDX-License-Identifier: MIT OR Apache-2.0
//! Build graph: nodes, dependency edges, cycle detection, and topological levels.

use std::collections::{BTreeMap, BTreeSet};

use crate::node::{BuildNode, BuildNodeId};

/// Errors from graph construction and analysis.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GraphError {
    /// A node with this id already exists.
    #[error("duplicate node `{0}`")]
    Duplicate(BuildNodeId),
    /// An edge refers to a node that is not in the graph.
    #[error("unknown node `{0}`")]
    UnknownNode(BuildNodeId),
    /// An edge from a node to itself.
    #[error("node `{0}` depends on itself")]
    SelfEdge(BuildNodeId),
    /// The graph contains a cycle. The members are listed in sorted order.
    #[error("dependency cycle among: {}", .0.iter().map(BuildNodeId::as_str).collect::<Vec<_>>().join(", "))]
    Cycle(Vec<BuildNodeId>),
    /// The node id is empty.
    #[error("node ids must not be empty")]
    EmptyId,
}

/// A directed acyclic graph of build nodes. An edge `a -> b` means `b` depends on `a`.
#[derive(Debug, Default, Clone)]
pub struct BuildGraph {
    nodes: BTreeMap<BuildNodeId, BuildNode>,
    deps: BTreeMap<BuildNodeId, BTreeSet<BuildNodeId>>,
}

impl BuildGraph {
    /// Empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a node. Ids must be unique and non-empty.
    pub fn add_node(&mut self, node: BuildNode) -> Result<(), GraphError> {
        if node.id.as_str().is_empty() {
            return Err(GraphError::EmptyId);
        }
        if self.nodes.contains_key(&node.id) {
            return Err(GraphError::Duplicate(node.id));
        }
        self.deps.insert(node.id.clone(), BTreeSet::new());
        self.nodes.insert(node.id.clone(), node);
        Ok(())
    }

    /// Declare that `dependent` consumes the outputs of `dependency`.
    pub fn add_edge(
        &mut self,
        dependency: &BuildNodeId,
        dependent: &BuildNodeId,
    ) -> Result<(), GraphError> {
        if !self.nodes.contains_key(dependency) {
            return Err(GraphError::UnknownNode(dependency.clone()));
        }
        if !self.nodes.contains_key(dependent) {
            return Err(GraphError::UnknownNode(dependent.clone()));
        }
        if dependency == dependent {
            return Err(GraphError::SelfEdge(dependent.clone()));
        }
        self.deps
            .get_mut(dependent)
            .expect("every node has a dependency set")
            .insert(dependency.clone());
        Ok(())
    }

    /// Look up a node.
    pub fn node(&self, id: &BuildNodeId) -> Option<&BuildNode> {
        self.nodes.get(id)
    }

    /// All nodes, in id order.
    pub fn nodes(&self) -> impl Iterator<Item = &BuildNode> {
        self.nodes.values()
    }

    /// Number of nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the graph has no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Direct dependencies of `id`, in id order.
    pub fn dependencies(&self, id: &BuildNodeId) -> impl Iterator<Item = &BuildNodeId> {
        self.deps.get(id).into_iter().flatten()
    }

    /// Partition nodes into levels. Every node's dependencies lie in earlier levels, so each
    /// level can run in parallel. Returns [`GraphError::Cycle`] if no such order exists.
    pub fn levels(&self) -> Result<Vec<Vec<BuildNodeId>>, GraphError> {
        let mut remaining: BTreeSet<&BuildNodeId> = self.nodes.keys().collect();
        let mut done: BTreeSet<&BuildNodeId> = BTreeSet::new();
        let mut levels = Vec::new();
        while !remaining.is_empty() {
            let ready: Vec<&BuildNodeId> = remaining
                .iter()
                .copied()
                .filter(|id| self.deps[*id].iter().all(|d| done.contains(d)))
                .collect();
            if ready.is_empty() {
                return Err(GraphError::Cycle(
                    remaining.iter().map(|id| (*id).clone()).collect(),
                ));
            }
            for id in &ready {
                remaining.remove(id);
            }
            done.extend(ready.iter().copied());
            levels.push(ready.into_iter().cloned().collect());
        }
        Ok(levels)
    }

    /// `changed` plus every node that transitively depends on any of them. This is the set
    /// an incremental rebuild must revisit.
    pub fn dependents_closure(&self, changed: &[BuildNodeId]) -> BTreeSet<BuildNodeId> {
        let mut reverse: BTreeMap<&BuildNodeId, Vec<&BuildNodeId>> = BTreeMap::new();
        for (dependent, deps) in &self.deps {
            for dep in deps {
                reverse.entry(dep).or_default().push(dependent);
            }
        }
        let mut out: BTreeSet<BuildNodeId> = BTreeSet::new();
        let mut stack: Vec<&BuildNodeId> = changed
            .iter()
            .filter_map(|c| self.nodes.get_key_value(c).map(|(k, _)| k))
            .collect();
        while let Some(id) = stack.pop() {
            if out.insert(id.clone()) {
                if let Some(children) = reverse.get(id) {
                    stack.extend(children.iter().copied());
                }
            }
        }
        out
    }

    /// Render the graph in Graphviz DOT format.
    pub fn to_dot(&self) -> String {
        let mut out = String::from("digraph vectis {\n    rankdir=LR;\n");
        for node in self.nodes.values() {
            out.push_str(&format!(
                "    \"{}\" [label=\"{}\\n{}\"];\n",
                node.id,
                node.id,
                node.kind.tag()
            ));
        }
        for (dependent, deps) in &self.deps {
            for dep in deps {
                out.push_str(&format!("    \"{dep}\" -> \"{dependent}\";\n"));
            }
        }
        out.push_str("}\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{BuildNodeKind, BuildTarget, ToolId};

    fn n(name: &str) -> BuildNode {
        BuildNode::new(
            BuildNodeId::new(name),
            BuildNodeKind::Transform,
            ToolId::new("t", "1"),
            BuildTarget("linux".into()),
        )
    }

    fn id(name: &str) -> BuildNodeId {
        BuildNodeId::new(name)
    }

    #[test]
    fn levels_respect_dependencies() {
        let mut g = BuildGraph::new();
        for name in ["a", "b", "c", "d"] {
            g.add_node(n(name)).unwrap();
        }
        g.add_edge(&id("a"), &id("c")).unwrap();
        g.add_edge(&id("b"), &id("c")).unwrap();
        g.add_edge(&id("c"), &id("d")).unwrap();
        let levels = g.levels().unwrap();
        assert_eq!(
            levels,
            vec![vec![id("a"), id("b")], vec![id("c")], vec![id("d")]]
        );
    }

    #[test]
    fn cycles_are_detected_with_members() {
        let mut g = BuildGraph::new();
        for name in ["a", "b", "c"] {
            g.add_node(n(name)).unwrap();
        }
        g.add_edge(&id("a"), &id("b")).unwrap();
        g.add_edge(&id("b"), &id("c")).unwrap();
        g.add_edge(&id("c"), &id("a")).unwrap();
        match g.levels() {
            Err(GraphError::Cycle(members)) => assert_eq!(members, vec![id("a"), id("b"), id("c")]),
            other => panic!("expected cycle, got {other:?}"),
        }
    }

    #[test]
    fn structural_errors() {
        let mut g = BuildGraph::new();
        g.add_node(n("a")).unwrap();
        assert_eq!(g.add_node(n("a")), Err(GraphError::Duplicate(id("a"))));
        assert_eq!(
            g.add_edge(&id("a"), &id("zz")),
            Err(GraphError::UnknownNode(id("zz")))
        );
        assert_eq!(
            g.add_edge(&id("a"), &id("a")),
            Err(GraphError::SelfEdge(id("a")))
        );
        assert_eq!(g.add_node(n("")), Err(GraphError::EmptyId));
    }

    #[test]
    fn dependents_closure_is_transitive_and_minimal() {
        let mut g = BuildGraph::new();
        for name in ["tex", "mat", "bundle", "audio", "audio_bundle"] {
            g.add_node(n(name)).unwrap();
        }
        g.add_edge(&id("tex"), &id("mat")).unwrap();
        g.add_edge(&id("mat"), &id("bundle")).unwrap();
        g.add_edge(&id("audio"), &id("audio_bundle")).unwrap();
        let dirty = g.dependents_closure(&[id("tex")]);
        let expected: BTreeSet<_> = [id("tex"), id("mat"), id("bundle")].into_iter().collect();
        assert_eq!(dirty, expected);
    }
}
