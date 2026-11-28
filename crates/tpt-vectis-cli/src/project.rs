// SPDX-License-Identifier: MIT OR Apache-2.0
//! Project loading, the incremental asset build, driver builds, and `.nvpk` writing.
//!
//! Layout inside a project:
//! ```text
//! vectis.toml            project manifest
//! vectis-license.toml    optional license policy
//! assets/                source assets (any dir listed in [assets].dirs)
//! drivers/<name>/        driver sources, each with driver.toml and src/
//! .vectis/cache/         content-addressed cache (cas/ objects, index/ entries)
//! .vectis/build/         last build's asset manifest
//! dist/world.nvpk        default pack output
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ed25519_dalek::SigningKey;
use tpt_vectis_cas::{sha256, BuildCache, ContentId};
use tpt_vectis_core::{DomainManifest, ProjectConfig};
use tpt_vectis_dag::{
    BuildGraph, BuildNode, BuildNodeId, BuildNodeKind, BuildTarget, Builder, ImportError, Importer,
    ImporterRegistry, NodeExecutor, OutputSpec, RawImporter, ToolId,
};
use tpt_vectis_driver::{build_driver, BuildContext, DriverBuild, DRIVER_MANIFEST};
use tpt_vectis_pack::{generate_signing_key_from_seed, PackReader, PackWriter, SectionKind, Table};
use tpt_vectis_shape::{AnimBaker, Bc1Compressor, MaterialNormalizer, ObjShaper, WavNormalizer};

/// Project manifest file name.
pub const CONFIG_FILE: &str = "vectis.toml";
/// Optional license policy file name.
pub const LICENSE_POLICY_FILE: &str = "vectis-license.toml";

/// Extensions the built-in identity importer accepts.
pub const RAW_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "ktx2", "gltf", "glb", "ogg", "ttf", "otf", "txt", "json", "toml", "bin",
    "svg",
];

/// Version of the built-in importers. Bump it when their output changes, so cached outputs are
/// rebuilt.
pub const IMPORTER_VERSION: &str = "1";

/// A loaded project.
pub struct Project {
    /// Project root (the directory containing `vectis.toml`).
    pub root: PathBuf,
    /// Parsed `vectis.toml`.
    pub config: ProjectConfig,
}

impl Project {
    /// Load `root/vectis.toml`.
    pub fn load(root: &Path) -> Result<Self, String> {
        let config = ProjectConfig::load(&root.join(CONFIG_FILE)).map_err(|e| e.to_string())?;
        Ok(Self {
            root: root.to_path_buf(),
            config,
        })
    }

    /// Asset directories, absolute.
    pub fn asset_dirs(&self) -> Vec<PathBuf> {
        self.config
            .assets
            .dirs
            .iter()
            .map(|d| self.root.join(d))
            .collect()
    }

    /// Driver directories: every child of a configured drivers directory that has a `driver.toml`,
    /// plus any `extra` directories (for example from a domain manifest). Sorted.
    pub fn driver_dirs(&self, extra: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for dir in &self.config.drivers.dirs {
            let base = self.root.join(dir);
            if !base.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&base).map_err(|e| format!("{}: {e}", base.display()))? {
                let path = entry.map_err(|e| e.to_string())?.path();
                if path.join(DRIVER_MANIFEST).is_file() {
                    out.push(path);
                }
            }
        }
        for dir in extra {
            if dir.join(DRIVER_MANIFEST).is_file() {
                out.push(dir.clone());
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Cache root: `.vectis/cache`.
    pub fn cache_root(&self) -> PathBuf {
        self.root.join(".vectis").join("cache")
    }
}

/// The built-in importer registry.
pub fn default_registry() -> Result<ImporterRegistry, String> {
    let mut registry = ImporterRegistry::new();
    // Each extension has one importer, so registration order does not change any choice.
    let importers: Vec<Box<dyn Importer>> = vec![
        Box::new(ObjShaper::cleanup("obj-clean")),
        Box::new(WavNormalizer::new("wav-normalize", 0.891)),
        Box::new(MaterialNormalizer::new("mat-normalize")),
        Box::new(AnimBaker::new("anim-bake")),
        Box::new(Bc1Compressor::new("bc1-compress")),
        Box::new(ShaderImporter),
        Box::new(RawImporter::new("raw", RAW_EXTENSIONS)),
    ];
    for importer in importers {
        registry.register(importer).map_err(|e| e.to_string())?;
    }
    Ok(registry)
}

/// Compiles VSL shaders (`.vsl`) to SPIR-V. The compiler validates its output, so a shader that
/// builds has passed the validator.
struct ShaderImporter;

impl Importer for ShaderImporter {
    fn name(&self) -> &str {
        "vsl-compile"
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "vsl"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        let fail = |reason: String| ImportError {
            path: path.to_owned(),
            reason,
        };
        let text = std::str::from_utf8(bytes).map_err(|_| fail("shader must be UTF-8".into()))?;
        let words = tpt_vectis_shader::compile(text).map_err(|e| fail(e.to_string()))?;
        Ok(tpt_vectis_shader::spirv_bytes(&words))
    }
}

/// One built asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltAsset {
    /// Project-relative path with `/` separators.
    pub rel: String,
    /// Object id of the output.
    pub id: ContentId,
    /// Output bytes.
    pub bytes: Vec<u8>,
}

/// One built driver, with its source directory.
#[derive(Debug, Clone)]
pub struct BuiltDriver {
    /// Source directory.
    pub dir: PathBuf,
    /// The build result.
    pub build: DriverBuild,
}

/// Everything a build produced.
#[derive(Debug, Default)]
pub struct BuildOutput {
    /// Assets, sorted by path.
    pub assets: Vec<BuiltAsset>,
    /// Drivers, sorted by directory.
    pub drivers: Vec<BuiltDriver>,
    /// Asset nodes executed in this run.
    pub executed: usize,
    /// Asset nodes restored from the cache.
    pub cached: usize,
}

/// Recursively collect `(project-relative path, absolute path)` for every visible file under `dir`.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .map(|e| e.map(|e| e.path()).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Runs each asset node's importer on its input bytes.
struct AssetExecutor {
    registry: ImporterRegistry,
    paths: BTreeMap<BuildNodeId, String>,
}

impl NodeExecutor for AssetExecutor {
    fn execute(&self, node: &BuildNode, inputs: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> {
        let path = self
            .paths
            .get(&node.id)
            .ok_or_else(|| format!("no source path for {}", node.id))?;
        let importer = self
            .registry
            .find(path)
            .ok_or_else(|| format!("no importer for {path}"))?;
        let bytes = inputs.first().ok_or("node has no input")?;
        let out = importer.import(path, bytes).map_err(|e| e.to_string())?;
        Ok(vec![out])
    }
}

/// The asset graph, the input bytes to store (hash, bytes), and the source path of each node.
type PlannedAssets = (
    BuildGraph,
    Vec<(ContentId, Vec<u8>)>,
    BTreeMap<BuildNodeId, String>,
);

/// Plan the asset graph without executing anything.
fn plan_assets(project: &Project, target: &str) -> Result<PlannedAssets, String> {
    let registry = default_registry()?;
    let mut files = Vec::new();
    for dir in project.asset_dirs() {
        collect_files(&project.root, &dir, &mut files)?;
    }
    files.sort();

    let mut graph = BuildGraph::new();
    let mut inputs = Vec::new();
    let mut paths = BTreeMap::new();
    let mut unsupported = Vec::new();
    for (rel, abs) in files {
        let Some(importer) = registry.find(&rel) else {
            unsupported.push(rel);
            continue;
        };
        let bytes = fs::read(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
        let input = sha256(&bytes);
        let id = BuildNodeId::new(format!("asset:{rel}"));
        // The tool is the importer itself. Keying on its name means switching importers cannot
        // reuse a cache entry produced by a different one.
        let mut node = BuildNode::new(
            id.clone(),
            BuildNodeKind::Import,
            ToolId::new(importer.name(), IMPORTER_VERSION),
            BuildTarget(target.to_owned()),
        );
        node.inputs = vec![input];
        node.outputs = vec![OutputSpec::new("asset")];
        graph.add_node(node).map_err(|e| e.to_string())?;
        inputs.push((input, bytes));
        paths.insert(id, rel);
    }
    if !unsupported.is_empty() {
        return Err(format!(
            "unsupported asset formats (no importer registered): {}",
            unsupported.join(", ")
        ));
    }
    Ok((graph, inputs, paths))
}

/// Build everything: assets (incremental, cache-aware) and drivers (must pass static checks).
pub fn build(
    project: &Project,
    target: &str,
    extra_driver_dirs: &[PathBuf],
) -> Result<BuildOutput, String> {
    let (graph, inputs, paths) = plan_assets(project, target)?;
    let cache = BuildCache::open(project.cache_root()).map_err(|e| e.to_string())?;
    for (_, bytes) in &inputs {
        cache.store().put(bytes).map_err(|e| e.to_string())?;
    }

    let executor = AssetExecutor {
        registry: default_registry()?,
        paths: paths.clone(),
    };
    let report = Builder::new(&cache)
        .build(&graph, &executor)
        .map_err(|e| e.to_string())?;

    let mut assets = Vec::new();
    let mut manifest_text = String::new();
    for (id, result) in &report.results {
        let output = result
            .outputs
            .first()
            .ok_or_else(|| format!("{id} produced no output"))?;
        let bytes = cache.restore(output).map_err(|e| e.to_string())?;
        let rel = paths[id].clone();
        manifest_text.push_str(&format!("{rel}\t{}\n", output.id.to_hex()));
        assets.push(BuiltAsset {
            rel,
            id: output.id,
            bytes,
        });
    }
    assets.sort_by(|a, b| a.rel.cmp(&b.rel));

    let build_dir = project.root.join(".vectis").join("build");
    fs::create_dir_all(&build_dir).map_err(|e| e.to_string())?;
    fs::write(build_dir.join("assets.txt"), manifest_text).map_err(|e| e.to_string())?;
    // The keys this build used. `vectis cache gc` keeps exactly these and removes the rest.
    let live: String = report
        .live_keys()
        .iter()
        .map(|k| format!("{}\n", k.to_hex()))
        .collect();
    fs::write(build_dir.join("live-keys.txt"), live).map_err(|e| e.to_string())?;

    let mut drivers = Vec::new();
    for dir in project.driver_dirs(extra_driver_dirs)? {
        let build = build_driver(&dir, &BuildContext::default()).map_err(|e| e.to_string())?;
        if !build.report.static_passed {
            let details: Vec<String> = build
                .report
                .failures()
                .map(|c| format!("{}: {}", c.name, c.detail))
                .collect();
            return Err(format!(
                "driver `{}` failed static checks; refusing to pack it:\n  {}",
                build.report.driver,
                details.join("\n  ")
            ));
        }
        drivers.push(BuiltDriver { dir, build });
    }

    Ok(BuildOutput {
        assets,
        drivers,
        executed: report.executed().len(),
        cached: report.cached().len(),
    })
}

/// The asset dependency graph in DOT form, without executing anything.
pub fn graph_dot(project: &Project, target: &str) -> Result<String, String> {
    let (graph, _, _) = plan_assets(project, target)?;
    Ok(graph.to_dot())
}

/// Read a 64-character hex ed25519 seed from a file.
pub fn read_seed(path: &Path) -> Result<[u8; 32], String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let id = ContentId::from_hex(text.trim()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(id.0)
}

/// Load a signing key from a seed file.
pub fn read_signing_key(path: &Path) -> Result<SigningKey, String> {
    Ok(generate_signing_key_from_seed(&read_seed(path)?))
}

/// Write a `.nvpk` for `output`. Signs when a key is given. Re-reads and verifies the bytes it wrote.
pub fn write_pack(
    project: &Project,
    output: &BuildOutput,
    target: &str,
    domain: Option<&DomainManifest>,
    out: &Path,
    signing: Option<&SigningKey>,
) -> Result<String, String> {
    let err = |e: tpt_vectis_pack::PackError| e.to_string();
    let mut writer = PackWriter::new();

    let mut manifest = Table::new();
    manifest
        .push("name", project.config.project.name.clone())
        .map_err(err)?;
    manifest
        .push("nova", project.config.nova.version.to_string())
        .map_err(err)?;
    manifest.push("target", target).map_err(err)?;
    manifest.push("hash", "sha256").map_err(err)?;
    manifest.push("format", "nvpk-1").map_err(err)?;
    let config_text = fs::read(project.root.join(CONFIG_FILE)).map_err(|e| e.to_string())?;
    manifest.push("project.toml", config_text).map_err(err)?;
    writer
        .set_table(SectionKind::Manifest, &manifest)
        .map_err(err)?;

    let mut assets = Table::new();
    for asset in &output.assets {
        assets
            .push(asset.rel.clone(), asset.bytes.clone())
            .map_err(err)?;
    }
    writer
        .set_table(SectionKind::Assets, &assets)
        .map_err(err)?;

    let mut drivers = Table::new();
    let mut compat = Table::new();
    for driver in &output.drivers {
        let id = &driver.build.manifest.driver.id;
        let version = &driver.build.manifest.driver.version;
        let key = format!("{id}@{version}");
        drivers
            .push(format!("{key}/bundle"), driver.build.artifact.clone())
            .map_err(err)?;
        let manifest_bytes =
            fs::read(driver.dir.join(DRIVER_MANIFEST)).map_err(|e| e.to_string())?;
        drivers
            .push(format!("{key}/driver.toml"), manifest_bytes)
            .map_err(err)?;
        let rollback =
            serde_json::to_vec_pretty(&driver.build.rollback).map_err(|e| e.to_string())?;
        compat
            .push(format!("rollback/{id}"), rollback)
            .map_err(err)?;
        let report = serde_json::to_vec_pretty(&driver.build.report).map_err(|e| e.to_string())?;
        compat.push(format!("report/{id}"), report).map_err(err)?;
    }
    writer
        .set_table(SectionKind::Drivers, &drivers)
        .map_err(err)?;
    writer
        .set_table(SectionKind::Compatibility, &compat)
        .map_err(err)?;

    let mut schemas = Table::new();
    if let Some(domain) = domain {
        for (name, rel) in &domain.schemas {
            let bytes = fs::read(project.root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
            schemas
                .push(format!("{}/{name}", domain.domain.name), bytes)
                .map_err(err)?;
        }
    }
    writer
        .set_table(SectionKind::Schemas, &schemas)
        .map_err(err)?;

    let bytes = match signing {
        Some(key) => writer.build_signed(key),
        None => writer.build(),
    };

    // Self-check before publishing: the bytes we are about to write must verify.
    let reader = PackReader::parse(&bytes).map_err(err)?;
    let trusted = signing.map(SigningKey::verifying_key);
    let report = reader.verify(trusted.as_ref()).map_err(err)?;

    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = out.with_extension("nvpk.part");
    fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(report.root.to_hex())
}

/// Modification times of every file the watcher cares about. Polling avoids a `notify`
/// dependency, which would bring in CC0-licensed code (see DESIGN.md section 13).
pub fn snapshot(project: &Project) -> BTreeMap<PathBuf, SystemTime> {
    let mut out = BTreeMap::new();
    let mut roots = project.asset_dirs();
    if let Ok(drivers) = project.driver_dirs(&[]) {
        roots.extend(drivers);
    }
    roots.push(project.root.join(CONFIG_FILE));
    for root in roots {
        record(&root, &mut out);
    }
    out
}

fn record(path: &Path, out: &mut BTreeMap<PathBuf, SystemTime>) {
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                record(&entry.path(), out);
            }
        }
    } else if let Ok(meta) = fs::metadata(path) {
        if let Ok(modified) = meta.modified() {
            out.insert(path.to_path_buf(), modified);
        }
    }
}

/// Starter `vectis.toml` written by `vectis init`.
pub fn template_config(name: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\n\n[nova]\nversion = \">=0.4.0,<0.6.0\"\n\n[assets]\ndirs = [\"assets\"]\n\n[drivers]\ndirs = [\"drivers\"]\n\n[pack]\noutput = \"dist/world.nvpk\"\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_round_trips_through_the_parser() {
        let cfg = ProjectConfig::from_toml_str(&template_config("demo")).unwrap();
        assert_eq!(cfg.project.name, "demo");
        assert_eq!(cfg.pack.output, "dist/world.nvpk");
    }
}
