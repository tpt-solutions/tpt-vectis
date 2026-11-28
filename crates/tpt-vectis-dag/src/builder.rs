// SPDX-License-Identifier: MIT OR Apache-2.0
//! Cache-aware, level-parallel scheduler.
//!
//! For each node, in dependency order:
//! 1. Gather its input hashes: external inputs, then the outputs of its dependencies in id order.
//! 2. Compute the node key. If the cache has outputs for that key, restore them (`cached`).
//! 3. Otherwise read the input bytes, call the executor, and store the outputs under the key.
//!
//! Nodes inside one level run on scoped threads. Results are collected into ordered maps,
//! so the report is identical no matter how many threads ran.

use std::collections::{BTreeMap, BTreeSet};
use std::thread;

use tpt_vectis_cas::{BuildCache, CachedOutput, CasError, ContentId};

use crate::graph::{BuildGraph, GraphError};
use crate::node::{BuildNode, BuildNodeId};

/// Runs one node. Implementations must be deterministic.
pub trait NodeExecutor: Sync {
    /// Given the node and its input bytes (external inputs, then dependency outputs in
    /// order), return one byte vector per declared output.
    fn execute(&self, node: &BuildNode, inputs: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String>;
}

/// Errors from a build run.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// The graph is malformed or cyclic.
    #[error(transparent)]
    Graph(#[from] GraphError),
    /// Cache or object store failure.
    #[error(transparent)]
    Cas(#[from] CasError),
    /// The executor failed for a node.
    #[error("node `{node}` failed: {message}")]
    Exec {
        /// Failing node.
        node: BuildNodeId,
        /// Executor message.
        message: String,
    },
    /// The executor returned the wrong number of outputs.
    #[error("node `{node}` declared {expected} outputs but produced {got}")]
    OutputArity {
        /// Offending node.
        node: BuildNodeId,
        /// Declared count.
        expected: usize,
        /// Produced count.
        got: usize,
    },
    /// An external input is not in the object store.
    #[error("node `{node}` input {input} is not in the object store")]
    MissingInput {
        /// Node that needs the input.
        node: BuildNodeId,
        /// The missing object.
        input: ContentId,
    },
}

/// Outcome for one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeResult {
    /// Cache key the node resolved to.
    pub key: ContentId,
    /// Output objects, in declared order.
    pub outputs: Vec<CachedOutput>,
    /// Whether the outputs came from the cache rather than from executing the node.
    pub cached: bool,
}

/// Results for a whole graph.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BuildReport {
    /// Per-node results, in id order.
    pub results: BTreeMap<BuildNodeId, NodeResult>,
}

impl BuildReport {
    /// Nodes that were executed in this run.
    pub fn executed(&self) -> Vec<&BuildNodeId> {
        self.results
            .iter()
            .filter(|(_, r)| !r.cached)
            .map(|(id, _)| id)
            .collect()
    }

    /// Nodes whose outputs were restored from the cache.
    pub fn cached(&self) -> Vec<&BuildNodeId> {
        self.results
            .iter()
            .filter(|(_, r)| r.cached)
            .map(|(id, _)| id)
            .collect()
    }

    /// Every key this build resolved to. Pass to [`BuildCache::gc`] as the live set.
    pub fn live_keys(&self) -> BTreeSet<ContentId> {
        self.results.values().map(|r| r.key).collect()
    }
}

/// Drives a [`BuildGraph`] against a [`BuildCache`].
#[derive(Debug)]
pub struct Builder<'a> {
    cache: &'a BuildCache,
    threads: usize,
}

impl<'a> Builder<'a> {
    /// Builder that uses up to the machine's available parallelism.
    pub fn new(cache: &'a BuildCache) -> Self {
        let threads = thread::available_parallelism().map_or(1, usize::from);
        Self { cache, threads }
    }

    /// Cap the number of worker threads. Values below 1 are treated as 1.
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Run every node in `graph`.
    pub fn build(
        &self,
        graph: &BuildGraph,
        executor: &dyn NodeExecutor,
    ) -> Result<BuildReport, BuildError> {
        let levels = graph.levels()?;
        let mut report = BuildReport::default();
        for level in levels {
            let outcomes = self.run_level(graph, &level, &report, executor);
            for (id, outcome) in level.iter().cloned().zip(outcomes) {
                report.results.insert(id, outcome?);
            }
        }
        Ok(report)
    }

    fn run_level(
        &self,
        graph: &BuildGraph,
        level: &[BuildNodeId],
        done: &BuildReport,
        executor: &dyn NodeExecutor,
    ) -> Vec<Result<NodeResult, BuildError>> {
        let workers = self.threads.min(level.len()).max(1);
        if workers == 1 {
            return level
                .iter()
                .map(|id| self.run_node(graph, id, done, executor))
                .collect();
        }
        let chunk = level.len().div_ceil(workers);
        let mut out = Vec::with_capacity(level.len());
        thread::scope(|scope| {
            let handles: Vec<_> = level
                .chunks(chunk)
                .map(|ids| {
                    scope.spawn(move || {
                        ids.iter()
                            .map(|id| self.run_node(graph, id, done, executor))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            for handle in handles {
                out.extend(handle.join().expect("worker thread panicked"));
            }
        });
        out
    }

    fn run_node(
        &self,
        graph: &BuildGraph,
        id: &BuildNodeId,
        done: &BuildReport,
        executor: &dyn NodeExecutor,
    ) -> Result<NodeResult, BuildError> {
        let node = graph.node(id).expect("level contains only graph nodes");
        let store = self.cache.store();

        // Upstream outputs, in dependency-id order.
        let mut upstream: Vec<CachedOutput> = Vec::new();
        for dep in graph.dependencies(id) {
            let dep_result = done
                .results
                .get(dep)
                .expect("dependencies finish in earlier levels");
            upstream.extend(dep_result.outputs.iter().cloned());
        }

        let mut input_hashes = node.inputs.clone();
        input_hashes.extend(upstream.iter().map(|o| o.id));
        let key = node.key(&input_hashes);

        if let Some(outputs) = self.cache.lookup(&key)? {
            if outputs.iter().all(|o| store.has(&o.id)) {
                return Ok(NodeResult {
                    key,
                    outputs,
                    cached: true,
                });
            }
            // Index points at missing objects (for example after manual deletion): rebuild.
        }

        let mut inputs = Vec::with_capacity(input_hashes.len());
        for input in &node.inputs {
            let bytes = store.get(input)?.ok_or(BuildError::MissingInput {
                node: id.clone(),
                input: *input,
            })?;
            inputs.push(bytes);
        }
        for output in &upstream {
            inputs.push(self.cache.restore(output)?);
        }

        let produced = executor
            .execute(node, &inputs)
            .map_err(|message| BuildError::Exec {
                node: id.clone(),
                message,
            })?;
        if produced.len() != node.outputs.len() {
            return Err(BuildError::OutputArity {
                node: id.clone(),
                expected: node.outputs.len(),
                got: produced.len(),
            });
        }
        let named: Vec<(String, Vec<u8>)> = node
            .outputs
            .iter()
            .map(|spec| spec.name.clone())
            .zip(produced)
            .collect();
        let outputs = self.cache.store_outputs(&key, &named)?;
        Ok(NodeResult {
            key,
            outputs,
            cached: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::node::{BuildNodeKind, BuildTarget, OutputSpec, ToolId};

    /// Executor that delegates to a closure and records which nodes ran.
    struct Recorder<F> {
        f: F,
        ran: Mutex<Vec<String>>,
    }

    impl<F> NodeExecutor for Recorder<F>
    where
        F: Fn(&BuildNode, &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> + Sync,
    {
        fn execute(&self, node: &BuildNode, inputs: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> {
            self.ran.lock().unwrap().push(node.id.to_string());
            (self.f)(node, inputs)
        }
    }

    fn recorder<F>(f: F) -> Recorder<F>
    where
        F: Fn(&BuildNode, &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> + Sync,
    {
        Recorder {
            f,
            ran: Mutex::new(Vec::new()),
        }
    }

    fn node(name: &str, inputs: Vec<ContentId>) -> BuildNode {
        let mut n = BuildNode::new(
            BuildNodeId::new(name),
            BuildNodeKind::Transform,
            ToolId::new("upper", "1"),
            BuildTarget("linux-x86_64".into()),
        );
        n.inputs = inputs;
        n.outputs.push(OutputSpec::new("out"));
        n
    }

    fn id(name: &str) -> BuildNodeId {
        BuildNodeId::new(name)
    }

    /// texture -> material -> bundle, plus an unrelated audio chain.
    fn pipeline(texture_input: ContentId, audio_input: ContentId) -> BuildGraph {
        let mut g = BuildGraph::new();
        g.add_node(node("texture", vec![texture_input])).unwrap();
        g.add_node(node("material", vec![])).unwrap();
        g.add_node(node("bundle", vec![])).unwrap();
        g.add_node(node("audio", vec![audio_input])).unwrap();
        g.add_node(node("audio_bundle", vec![])).unwrap();
        g.add_edge(&id("texture"), &id("material")).unwrap();
        g.add_edge(&id("material"), &id("bundle")).unwrap();
        g.add_edge(&id("audio"), &id("audio_bundle")).unwrap();
        g
    }

    /// Uppercases its first input; every node passes its inputs through, joined.
    fn upper_exec(node: &BuildNode, inputs: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> {
        let mut out = Vec::new();
        for input in inputs {
            out.extend_from_slice(input);
        }
        let mut tagged = node.id.as_str().as_bytes().to_vec();
        tagged.push(b':');
        tagged.extend(out.iter().map(u8::to_ascii_uppercase));
        Ok(vec![tagged])
    }

    #[test]
    fn incremental_rebuild_touches_only_dependents() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let store = cache.store();
        let tex_v1 = store.put(b"texture v1").unwrap();
        let tex_v2 = store.put(b"texture v2").unwrap();
        let audio = store.put(b"music").unwrap();
        let builder = Builder::new(&cache).with_threads(4);

        let first = builder
            .build(&pipeline(tex_v1, audio), &recorder(upper_exec))
            .unwrap();
        assert_eq!(first.executed().len(), 5);

        let exec = recorder(upper_exec);
        let second = builder.build(&pipeline(tex_v2, audio), &exec).unwrap();
        let ran: BTreeSet<String> = exec.ran.lock().unwrap().iter().cloned().collect();
        let expected: BTreeSet<String> = ["texture", "material", "bundle"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(ran, expected, "only the changed chain re-executes");
        assert_eq!(second.cached(), vec![&id("audio"), &id("audio_bundle")]);
    }

    #[test]
    fn early_cutoff_stops_propagation_when_output_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let store = cache.store();
        let tex_v1 = store.put(b"texture v1").unwrap();
        let tex_v2 = store.put(b"texture v2").unwrap();
        let audio = store.put(b"music").unwrap();
        let builder = Builder::new(&cache).with_threads(1);

        // "Normalize" maps every texture to the same canonical bytes.
        let normalize = |node: &BuildNode, inputs: &[Vec<u8>]| {
            if node.id.as_str() == "texture" {
                Ok(vec![b"canonical".to_vec()])
            } else {
                upper_exec(node, inputs)
            }
        };
        builder
            .build(&pipeline(tex_v1, audio), &recorder(normalize))
            .unwrap();

        let exec = recorder(normalize);
        let report = builder.build(&pipeline(tex_v2, audio), &exec).unwrap();
        assert_eq!(exec.ran.lock().unwrap().as_slice(), ["texture"]);
        assert!(report.cached().contains(&&id("material")));
        assert!(report.cached().contains(&&id("bundle")));
    }

    #[test]
    fn clean_cache_rebuild_produces_identical_hashes() {
        let build_in = |threads: usize| {
            let dir = tempfile::tempdir().unwrap();
            let cache = BuildCache::open(dir.path()).unwrap();
            let audio = cache.store().put(b"music").unwrap();
            let tex = cache.store().put(b"texture").unwrap();
            let report = Builder::new(&cache)
                .with_threads(threads)
                .build(&pipeline(tex, audio), &recorder(upper_exec))
                .unwrap();
            report
                .results
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.key,
                        v.outputs.iter().map(|o| o.id).collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let serial = build_in(1);
        let parallel = build_in(8);
        assert_eq!(serial, parallel, "thread count must not change any hash");
        assert_eq!(serial, build_in(1), "clean cache, same inputs, same hashes");
    }

    #[test]
    fn cycles_fail_before_any_execution() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let mut g = BuildGraph::new();
        g.add_node(node("a", vec![])).unwrap();
        g.add_node(node("b", vec![])).unwrap();
        g.add_edge(&id("a"), &id("b")).unwrap();
        g.add_edge(&id("b"), &id("a")).unwrap();
        let exec = recorder(upper_exec);
        let err = Builder::new(&cache).build(&g, &exec).unwrap_err();
        assert!(matches!(err, BuildError::Graph(GraphError::Cycle(_))));
        assert!(exec.ran.lock().unwrap().is_empty());
    }

    #[test]
    fn executor_arity_mismatch_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let input = cache.store().put(b"x").unwrap();
        let mut g = BuildGraph::new();
        g.add_node(node("a", vec![input])).unwrap();
        let err = Builder::new(&cache)
            .build(&g, &recorder(|_, _| Ok(vec![])))
            .unwrap_err();
        assert!(matches!(
            err,
            BuildError::OutputArity {
                expected: 1,
                got: 0,
                ..
            }
        ));
    }

    #[test]
    fn gc_after_build_keeps_only_live_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let audio = cache.store().put(b"music").unwrap();
        let tex_v1 = cache.store().put(b"texture v1").unwrap();
        let tex_v2 = cache.store().put(b"texture v2").unwrap();
        let builder = Builder::new(&cache).with_threads(1);
        builder
            .build(&pipeline(tex_v1, audio), &recorder(upper_exec))
            .unwrap();
        let live = builder
            .build(&pipeline(tex_v2, audio), &recorder(upper_exec))
            .unwrap()
            .live_keys();
        let report = cache.gc(&live).unwrap();
        // texture, material, bundle from v1 are dead. The audio chain keeps its keys across both builds.
        assert_eq!(
            report.index_entries_removed, 3,
            "only the stale texture chain is dead"
        );
        assert!(report.objects_removed > 0);
    }
}
