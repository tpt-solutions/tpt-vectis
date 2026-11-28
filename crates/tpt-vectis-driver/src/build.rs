// SPDX-License-Identifier: MIT OR Apache-2.0
//! Driver build pipeline: source directory -> deterministic bundle + manifest + report.

use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use tpt_vectis_cas::{sha256, ContentId, Encoder};
use tpt_vectis_core::CoreError;

use crate::capability::forbidden_tokens;
use crate::manifest::{DriverManifest, Execution};
use crate::report::{Check, CheckStatus, RollbackMetadata, VerificationReport};

/// File name of the manifest inside a driver directory.
pub const DRIVER_MANIFEST: &str = "driver.toml";
const BUNDLE_DOMAIN: &str = "tpt-vectis/driver-bundle/v1";

/// Context supplied by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildContext {
    /// Nova version the driver will run on. When `None`, the Nova range check is deferred.
    pub nova_version: Option<Version>,
}

/// Output of a successful driver build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverBuild {
    /// Parsed manifest.
    pub manifest: DriverManifest,
    /// Deterministic source bundle (the artifact).
    pub artifact: Vec<u8>,
    /// SHA-256 of `artifact`.
    pub artifact_hash: ContentId,
    /// Verification report.
    pub report: VerificationReport,
    /// Rollback metadata.
    pub rollback: RollbackMetadata,
}

/// Errors from a driver build. Failed checks are not errors. They appear in the report.
#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    /// Manifest is missing, malformed, or invalid.
    #[error(transparent)]
    Manifest(#[from] CoreError),
    /// Filesystem failure.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// Path involved.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The driver has no `src/` files to build.
    #[error("driver directory {} has no files under src/", .0.display())]
    NoSources(PathBuf),
}

/// Build a driver from `dir`. Expects `dir/driver.toml` and `dir/src/**`.
pub fn build_driver(dir: &Path, ctx: &BuildContext) -> Result<DriverBuild, DriverError> {
    let manifest = DriverManifest::load(&dir.join(DRIVER_MANIFEST))?;
    let sources = collect_sources(dir)?;
    if sources.is_empty() {
        return Err(DriverError::NoSources(dir.to_path_buf()));
    }

    let artifact = bundle(&sources);
    let artifact_hash = sha256(&artifact);
    let checks = run_checks(&manifest, &sources, ctx);
    let runtime_pending = manifest.verification.requires.clone();
    let static_passed = checks.iter().all(|c| c.status != CheckStatus::Failed);
    let trusted_only = manifest.driver.execution == Execution::Native;
    let report = VerificationReport {
        driver: manifest.driver.id.to_string(),
        version: manifest.driver.version.to_string(),
        artifact_hash: artifact_hash.to_hex(),
        checks,
        // Runtime evidence is not produced by a static build, so this is always false here.
        live_eligible: false,
        static_passed,
        runtime_pending,
        trusted_only,
    };
    let rollback = rollback_for(&manifest);

    Ok(DriverBuild {
        manifest,
        artifact,
        artifact_hash,
        report,
        rollback,
    })
}

/// Run the build and return only the report. Writes nothing.
pub fn verify_driver(dir: &Path, ctx: &BuildContext) -> Result<VerificationReport, DriverError> {
    build_driver(dir, ctx).map(|b| b.report)
}

fn rollback_for(manifest: &DriverManifest) -> RollbackMetadata {
    let rollback_to = manifest
        .compatibility
        .replaces
        .iter()
        .max()
        .map(|v| format!("{}@{v}", manifest.driver.id));
    RollbackMetadata {
        driver: manifest.driver.id.to_string(),
        current_version: manifest.driver.version.to_string(),
        rollback_to,
    }
}

/// Path of the NDR-IR program inside a driver directory.
pub const NDR_PROGRAM: &str = "ndr/program.json";
/// Path of the WebAssembly module for `execution = "wasm"` drivers.
pub const WASM_MODULE: &str = "wasm/driver.wasm";

/// `(path relative to the driver directory, contents)`, sorted by path. `src/` and `ndr/` are
/// included, so paths look like `src/lib.rs` or `ndr/program.json`.
fn collect_sources(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, DriverError> {
    let mut files = Vec::new();
    for sub in ["src", "ndr", "wasm"] {
        let path = dir.join(sub);
        if path.is_dir() {
            walk(dir, &path, &mut files)?;
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Collect files under `current`, recording paths relative to `root`.
fn walk(root: &Path, current: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), DriverError> {
    let entries = fs::read_dir(current).map_err(|source| DriverError::Io {
        path: current.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| DriverError::Io {
            path: current.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .expect("walk stays under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = fs::read(&path).map_err(|source| DriverError::Io {
                path: path.clone(),
                source,
            })?;
            out.push((rel, bytes));
        }
    }
    Ok(())
}

/// Length-prefixed, domain-separated encoding of `(path, bytes)` pairs.
fn bundle(sources: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.put_str(BUNDLE_DOMAIN).put_u64(sources.len() as u64);
    for (path, bytes) in sources {
        enc.put_str(path).put_bytes(bytes);
    }
    enc.finish()
}

fn run_checks(
    manifest: &DriverManifest,
    sources: &[(String, Vec<u8>)],
    ctx: &BuildContext,
) -> Vec<Check> {
    let mut checks = Vec::new();

    checks.push(Check {
        name: "manifest_valid".into(),
        status: CheckStatus::Passed,
        detail: "driver.toml parsed and validated".into(),
    });

    if let Some((_, bytes)) = sources.iter().find(|(path, _)| path == NDR_PROGRAM) {
        checks.push(ndr_check(manifest, bytes));
    }

    if manifest.driver.execution == Execution::Wasm {
        checks.push(wasm_check(sources));
    }

    // Effect scan for each forbidden effect.
    for effect in &manifest.capabilities.forbid {
        let hit = find_token(sources, forbidden_tokens(effect));
        checks.push(match hit {
            None => Check {
                name: format!("forbid_{effect}"),
                status: CheckStatus::Passed,
                detail: format!("no `{effect}` tokens found in src/"),
            },
            Some((path, line, token)) => Check {
                name: format!("forbid_{effect}"),
                status: CheckStatus::Failed,
                detail: format!("{path}:{line} uses `{token}`, but `{effect}` is forbidden"),
            },
        });
    }

    if manifest.driver.execution == Execution::Sandbox {
        checks.push(match find_token(sources, &["unsafe "]) {
            None => Check {
                name: "sandbox_no_unsafe".into(),
                status: CheckStatus::Passed,
                detail: "no unsafe blocks in sandbox driver".into(),
            },
            Some((path, line, _)) => Check {
                name: "sandbox_no_unsafe".into(),
                status: CheckStatus::Failed,
                detail: format!("{path}:{line} contains unsafe code in a sandbox driver"),
            },
        });
    }

    checks.push(match &ctx.nova_version {
        Some(nova) if manifest.compatibility.nova.contains(nova) => Check {
            name: "nova_range".into(),
            status: CheckStatus::Passed,
            detail: format!("Nova {nova} is within {}", manifest.compatibility.nova),
        },
        Some(nova) => Check {
            name: "nova_range".into(),
            status: CheckStatus::Failed,
            detail: format!("Nova {nova} is outside {}", manifest.compatibility.nova),
        },
        None => Check {
            name: "nova_range".into(),
            status: CheckStatus::Deferred,
            detail: "no Nova version supplied; range not checked".into(),
        },
    });

    checks.push(if manifest.compatibility.replaces.is_empty() {
        Check {
            name: "rollback_target".into(),
            status: CheckStatus::Passed,
            detail: "first release; nothing to roll back to".into(),
        }
    } else {
        let target = manifest
            .compatibility
            .replaces
            .iter()
            .max()
            .expect("non-empty");
        Check {
            name: "rollback_target".into(),
            status: CheckStatus::Passed,
            detail: format!("rolls back to {}@{target}", manifest.driver.id),
        }
    });

    for requirement in &manifest.verification.requires {
        checks.push(Check {
            name: format!("runtime_{requirement}"),
            status: CheckStatus::Deferred,
            detail: "needs runtime evidence from a shadow test".into(),
        });
    }
    checks
}

/// Load the WebAssembly module through the sandbox and run one step under a fuel budget. The
/// sandbox refuses imports and a wrong `step` signature, so a module that passes has no host access.
fn wasm_check(sources: &[(String, Vec<u8>)]) -> Check {
    let fail = |detail: String| Check {
        name: "wasm_module".into(),
        status: CheckStatus::Failed,
        detail,
    };
    let Some((_, bytes)) = sources.iter().find(|(path, _)| path == WASM_MODULE) else {
        return fail(format!("missing {WASM_MODULE}"));
    };
    let driver = match tpt_vectis_wasm::SandboxedDriver::load(bytes) {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };
    match driver.run_step(1.0, WASM_CHECK_FUEL) {
        Ok(r) => Check {
            name: "wasm_module".into(),
            status: CheckStatus::Passed,
            detail: format!(
                "no imports; one step used {} of {WASM_CHECK_FUEL} fuel",
                r.fuel_used
            ),
        },
        Err(e) => fail(format!("test step failed: {e}")),
    }
}

/// Fuel budget for the build-time test step of a WebAssembly driver.
const WASM_CHECK_FUEL: u64 = 100_000;

/// Validate the NDR-IR program and check that everything it touches is declared in the manifest.
fn ndr_check(manifest: &DriverManifest, bytes: &[u8]) -> Check {
    let fail = |detail: String| Check {
        name: "ndr_program".into(),
        status: CheckStatus::Failed,
        detail,
    };
    let program: tpt_vectis_ndr::Program = match serde_json::from_slice(bytes) {
        Ok(p) => p,
        Err(e) => return fail(format!("{NDR_PROGRAM} is not a valid program: {e}")),
    };
    let cost = match tpt_vectis_ndr::validate(&program) {
        Ok(cost) => cost,
        Err(e) => return fail(e.to_string()),
    };

    let mut undeclared = Vec::new();
    let caps = &manifest.capabilities;
    for field in &program.reads {
        if !caps.read.iter().any(|c| c.as_str() == field.component) {
            undeclared.push(format!("read {}.{}", field.component, field.field));
        }
    }
    for field in &program.writes {
        if !caps.write.iter().any(|c| c.as_str() == field.component) {
            undeclared.push(format!("write {}.{}", field.component, field.field));
        }
    }
    for event in &program.emits {
        if !caps.emit.iter().any(|c| c.as_str() == event) {
            undeclared.push(format!("emit {event}"));
        }
    }
    if undeclared.is_empty() {
        Check {
            name: "ndr_program".into(),
            status: CheckStatus::Passed,
            detail: format!(
                "program valid; static cost {} of {} steps",
                cost.0, program.fuel
            ),
        }
    } else {
        fail(format!(
            "program uses undeclared capabilities: {}",
            undeclared.join(", ")
        ))
    }
}

/// First `(path, line, token)` where any token appears in any source file.
fn find_token(sources: &[(String, Vec<u8>)], tokens: &[&str]) -> Option<(String, usize, String)> {
    for (path, bytes) in sources {
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            // Comment lines are skipped so that documentation about a forbidden effect does not
            // fail the build. Code on the same line as a comment is still scanned.
            if line.trim_start().starts_with("//") {
                continue;
            }
            for token in tokens {
                if line.contains(token) {
                    return Some((path.clone(), i + 1, (*token).to_owned()));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = include_str!("../tests/fixtures/spring_joint.toml");

    fn make_driver(manifest: &str, source: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(DRIVER_MANIFEST), manifest).unwrap();
        fs::create_dir_all(dir.path().join("src/nested")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), source).unwrap();
        fs::write(dir.path().join("src/nested/util.rs"), "pub fn u() {}\n").unwrap();
        dir
    }

    const CLEAN: &str = "pub fn step(x: f32) -> f32 { x * 0.5 }\n";

    fn nova(v: &str) -> BuildContext {
        BuildContext {
            nova_version: Some(Version::parse(v).unwrap()),
        }
    }

    #[test]
    fn clean_driver_builds_and_is_deterministic() {
        let a = make_driver(MANIFEST, CLEAN);
        let b = make_driver(MANIFEST, CLEAN);
        let ba = build_driver(a.path(), &nova("0.4.1")).unwrap();
        let bb = build_driver(b.path(), &nova("0.4.1")).unwrap();
        assert_eq!(ba.artifact, bb.artifact, "same sources, same bundle bytes");
        assert_eq!(ba.artifact_hash, bb.artifact_hash);
        assert!(ba.report.static_passed);
        assert!(
            !ba.report.live_eligible,
            "static builds are never live-eligible"
        );
        assert_eq!(ba.report.runtime_pending.len(), 3);
    }

    #[test]
    fn forbidden_effect_fails_the_build_report_with_location() {
        let dir = make_driver(MANIFEST, "use std::net::TcpStream;\npub fn f() {}\n");
        let build = build_driver(dir.path(), &nova("0.4.1")).unwrap();
        assert!(!build.report.static_passed);
        let failure = build.report.failures().next().unwrap();
        assert_eq!(failure.name, "forbid_network");
        assert!(
            failure.detail.contains("src/lib.rs:1"),
            "{}",
            failure.detail
        );
    }

    #[test]
    fn unsafe_in_sandbox_is_rejected_but_native_allows_the_check_to_be_skipped() {
        let sandbox = make_driver(MANIFEST, "pub unsafe fn raw() {}\n");
        let build = build_driver(sandbox.path(), &nova("0.4.1")).unwrap();
        assert!(build
            .report
            .failures()
            .any(|c| c.name == "sandbox_no_unsafe"));

        let native = MANIFEST.replace("execution = \"sandbox\"", "execution = \"native\"");
        // Native drivers may use unsafe, so this check does not run for them.
        let dir = make_driver(&native, "pub unsafe fn raw() {}\n");
        let build = build_driver(dir.path(), &nova("0.4.1")).unwrap();
        assert!(!build
            .report
            .checks
            .iter()
            .any(|c| c.name == "sandbox_no_unsafe"));
        assert!(build.report.trusted_only);
    }

    #[test]
    fn nova_range_is_checked_or_deferred() {
        let dir = make_driver(MANIFEST, CLEAN);
        let outside = build_driver(dir.path(), &nova("0.6.0")).unwrap();
        assert!(outside.report.failures().any(|c| c.name == "nova_range"));

        let unknown = build_driver(dir.path(), &BuildContext::default()).unwrap();
        let range = unknown
            .report
            .checks
            .iter()
            .find(|c| c.name == "nova_range")
            .unwrap();
        assert_eq!(range.status, CheckStatus::Deferred);
    }

    #[test]
    fn rollback_target_is_the_newest_replaced_version() {
        let dir = make_driver(MANIFEST, CLEAN);
        let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
        assert_eq!(
            build.rollback.rollback_to.as_deref(),
            Some("nova.physics.spring_joint@0.2.1")
        );
        assert_eq!(build.rollback.current_version, "0.3.0");
    }

    #[test]
    fn first_release_has_no_rollback_target() {
        let first = MANIFEST.replace("replaces = [\"0.2.0\", \"0.2.1\"]", "");
        let dir = make_driver(&first, CLEAN);
        let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
        assert_eq!(build.rollback.rollback_to, None);
    }

    #[test]
    fn missing_sources_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(DRIVER_MANIFEST), MANIFEST).unwrap();
        assert!(matches!(
            build_driver(dir.path(), &BuildContext::default()),
            Err(DriverError::NoSources(_))
        ));
    }

    #[test]
    fn report_serializes_to_json() {
        let dir = make_driver(MANIFEST, CLEAN);
        let report = verify_driver(dir.path(), &nova("0.4.1")).unwrap();
        let json = serde_json::to_string_pretty(&report).unwrap();
        assert!(json.contains("\"live_eligible\": false"));
        let back: VerificationReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
    }
}
