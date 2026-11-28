// SPDX-License-Identifier: MIT OR Apache-2.0
//! `vectis`: build, pack, verify, and repair Nova worlds.
//!
//! Exit codes: 0 success, 1 check failed (verification, policy, compatibility), 2 usage or I/O error.

mod project;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode};
use std::time::Duration;

use clap::{Parser, Subcommand};
use ed25519_dalek::VerifyingKey;
use tpt_vectis_compat::{
    build_hotfix_pack, plan_repair, scan, Adapter, Fault, HotfixMode, HotfixRequest, RepairOptions,
    WorldModel,
};
use tpt_vectis_core::range::parse_version;
use tpt_vectis_core::DomainManifest;
use tpt_vectis_driver::{
    build_driver, verify_driver, BuildContext, DriverManifest, DRIVER_MANIFEST,
};
use tpt_vectis_license::bundled::{check_redistributed, scan_bundled};
use tpt_vectis_license::cargo::packages_from_metadata;
use tpt_vectis_license::{check_packages, LicensePolicy, PolicyFile};
use tpt_vectis_pack::MappedPack;

use project::{Project, CONFIG_FILE, LICENSE_POLICY_FILE};

#[derive(Parser)]
#[command(
    name = "vectis",
    version,
    about = "Build, pack, verify, and repair Nova worlds"
)]
struct Cli {
    /// Project directory containing vectis.toml.
    #[arg(long, short = 'C', global = true, default_value = ".")]
    project: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create vectis.toml and the default directories.
    Init {
        /// Overwrite an existing vectis.toml.
        #[arg(long)]
        force: bool,
    },
    /// Build assets and drivers. Only changed nodes are executed.
    Build {
        #[arg(long, default_value = "linux-x86_64")]
        target: String,
        /// Domain name. Reads domains/<name>.toml.
        #[arg(long)]
        domain: Option<String>,
    },
    /// Rebuild when assets or drivers change.
    Watch {
        #[arg(long, default_value = "linux-x86_64")]
        target: String,
        /// Poll interval in milliseconds.
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        /// Stop after this many builds. Unlimited by default.
        #[arg(long)]
        max_cycles: Option<u32>,
    },
    /// Build and write a .nvpk bundle.
    Pack {
        #[arg(long, default_value = "linux-x86_64")]
        target: String,
        #[arg(long)]
        domain: Option<String>,
        /// Output path. Defaults to [pack].output in vectis.toml.
        #[arg(long)]
        out: Option<PathBuf>,
        /// File with a 64-character hex ed25519 seed. Signs the pack when given.
        #[arg(long)]
        sign_key: Option<PathBuf>,
    },
    /// Verify a .nvpk bundle: section hashes, and the signature if present.
    Verify {
        pack: PathBuf,
        /// File with a 64-character hex ed25519 public key. Requires the pack to be signed by it.
        #[arg(long)]
        trusted_key: Option<PathBuf>,
    },
    /// Check the project setup.
    Doctor,
    /// Print the asset build graph in Graphviz DOT format.
    Graph {
        #[arg(long, default_value = "linux-x86_64")]
        target: String,
    },
    /// Driver commands.
    Driver {
        #[command(subcommand)]
        command: DriverCommand,
    },
    /// Compatibility commands.
    Compat {
        #[command(subcommand)]
        command: CompatCommand,
    },
    /// License policy commands.
    License {
        #[command(subcommand)]
        command: LicenseCommand,
    },
    /// Hotfix pack commands.
    Hotfix {
        #[command(subcommand)]
        command: HotfixCommand,
    },
    /// Signing key commands (ed25519).
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },
    /// Shader commands (VSL, compiled to SPIR-V).
    Shader {
        #[command(subcommand)]
        command: ShaderCommand,
    },
    /// GPU commands (Vulkan).
    Gpu {
        #[command(subcommand)]
        command: GpuCommand,
    },
    /// NDR-IR driver language commands.
    Ndr {
        #[command(subcommand)]
        command: NdrCommand,
    },
    /// Cache maintenance.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    /// Local IPC daemon: receive runtime faults, return repair plans. Loopback only.
    Serve {
        /// Address to bind. Must be a loopback address.
        #[arg(long, default_value = "127.0.0.1:7878")]
        addr: std::net::SocketAddr,
        /// JSON list of known adapters.
        #[arg(long)]
        adapters: Option<PathBuf>,
        /// Stop after this many connections. Runs until killed by default.
        #[arg(long)]
        max_connections: Option<usize>,
    },
}

#[derive(Subcommand)]
enum HotfixCommand {
    /// Plan a repair for a fault and package it as a hotfix pack.
    Pack {
        /// JSON fault report from Nova.
        #[arg(long)]
        fault: PathBuf,
        /// JSON list of known adapters.
        #[arg(long)]
        adapters: Option<PathBuf>,
        /// Rollback target, for example `nova.physics.spring_joint@0.2.0`. Required.
        #[arg(long)]
        rollback: Option<String>,
        /// Replacement driver directory, if the plan installs one.
        #[arg(long)]
        driver: Option<PathBuf>,
        /// Bytes of the adapter the plan loads.
        #[arg(long)]
        adapter_bundle: Option<PathBuf>,
        /// Build a shadow pack. It must be shadow-tested and is never live.
        #[arg(long)]
        shadow: bool,
        /// Seed file. Required for live packs and for native drivers.
        #[arg(long)]
        sign_key: Option<PathBuf>,
        /// Output path for the .nvpk.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum DriverCommand {
    /// Build a driver directory. Writes artifacts when --out is given.
    Build {
        dir: PathBuf,
        /// Nova version the driver will run on.
        #[arg(long)]
        nova: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run the static checks and print the verification report.
    Verify {
        dir: PathBuf,
        #[arg(long)]
        nova: Option<String>,
    },
}

#[derive(Subcommand)]
enum CompatCommand {
    /// Scan a world description against driver manifests.
    Scan {
        /// JSON world model (see WorldModel).
        #[arg(long)]
        world: PathBuf,
        /// Driver directory. Repeatable. Defaults to the project's driver directories.
        #[arg(long = "driver")]
        drivers: Vec<PathBuf>,
        /// License policy file. Defaults to vectis-license.toml in the project, if present.
        #[arg(long)]
        policy: Option<PathBuf>,
    },
    /// Plan a repair for a runtime fault.
    Repair {
        /// JSON fault report from Nova.
        #[arg(long)]
        fault: PathBuf,
        /// JSON list of known adapters.
        #[arg(long)]
        adapters: Option<PathBuf>,
        /// Rollback target, for example `nova.physics.spring_joint@0.2.0`.
        #[arg(long)]
        rollback: Option<String>,
        /// Plan for shadow testing only. Nothing is swapped.
        #[arg(long)]
        shadow: bool,
    },
}

#[derive(Subcommand)]
enum LicenseCommand {
    /// Check dependency, bundled, and redistributed licenses against the policy.
    Check {
        /// Policy file. Defaults to vectis-license.toml in the project, if present.
        #[arg(long)]
        policy: Option<PathBuf>,
        /// Use a saved `cargo metadata --format-version 1` file instead of running cargo.
        #[arg(long)]
        metadata: Option<PathBuf>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => ExitCode::from(code as u8),
        Err(message) => {
            eprintln!("vectis: {message}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<i32, String> {
    let root = cli.project;
    match cli.command {
        Command::Init { force } => init(&root, force),
        Command::Build { target, domain } => {
            let project = Project::load(&root)?;
            let domain = load_domain(&project, domain.as_deref())?;
            let extra = domain_driver_dirs(&project, domain.as_ref());
            let out = project::build(&project, &target, &extra)?;
            println!(
                "built {} assets ({} executed, {} from cache) and {} drivers",
                out.assets.len(),
                out.executed,
                out.cached,
                out.drivers.len()
            );
            Ok(0)
        }
        Command::Watch {
            target,
            interval_ms,
            max_cycles,
        } => watch(&root, &target, interval_ms, max_cycles),
        Command::Pack {
            target,
            domain,
            out,
            sign_key,
        } => {
            let project = Project::load(&root)?;
            let domain = load_domain(&project, domain.as_deref())?;
            let extra = domain_driver_dirs(&project, domain.as_ref());
            let build = project::build(&project, &target, &extra)?;
            let key = sign_key
                .map(|p| project::read_signing_key(&p))
                .transpose()?;
            let out = out.unwrap_or_else(|| project.root.join(&project.config.pack.output));
            let root_hex = project::write_pack(
                &project,
                &build,
                &target,
                domain.as_ref(),
                &out,
                key.as_ref(),
            )?;
            println!(
                "wrote {} (root {root_hex}{})",
                out.display(),
                if key.is_some() {
                    ", signed"
                } else {
                    ", unsigned"
                }
            );
            Ok(0)
        }
        Command::Verify { pack, trusted_key } => verify_pack(&pack, trusted_key.as_deref()),
        Command::Doctor => doctor(&root),
        Command::Graph { target } => {
            let project = Project::load(&root)?;
            print!("{}", project::graph_dot(&project, &target)?);
            Ok(0)
        }
        Command::Driver { command } => match command {
            DriverCommand::Build { dir, nova, out } => {
                driver_build(&dir, nova.as_deref(), out.as_deref())
            }
            DriverCommand::Verify { dir, nova } => driver_verify(&dir, nova.as_deref()),
        },
        Command::Compat { command } => match command {
            CompatCommand::Scan {
                world,
                drivers,
                policy,
            } => compat_scan(&root, &world, &drivers, policy.as_deref()),
            CompatCommand::Repair {
                fault,
                adapters,
                rollback,
                shadow,
            } => compat_repair(&fault, adapters.as_deref(), rollback, shadow),
        },
        Command::License { command } => match command {
            LicenseCommand::Check {
                policy,
                metadata,
                json,
            } => license_check(&root, policy.as_deref(), metadata.as_deref(), json),
        },
        Command::Key { command } => match command {
            KeyCommand::Generate { out, force } => key_generate(&out, force),
            KeyCommand::Public { seed } => key_public(&seed),
        },
        Command::Shader { command } => match command {
            ShaderCommand::Compile { file, out } => shader_compile(&file, out.as_deref()),
        },
        Command::Gpu { command } => match command {
            GpuCommand::Info => gpu_info(),
        },
        Command::Ndr { command } => match command {
            NdrCommand::Compile { file, out } => ndr_compile(&file, out.as_deref()),
        },
        Command::Cache { command } => match command {
            CacheCommand::Gc => cache_gc(&root),
        },
        Command::Serve {
            addr,
            adapters,
            max_connections,
        } => {
            let adapters: Vec<Adapter> = match adapters {
                Some(p) => read_json(&p)?,
                None => Vec::new(),
            };
            let listener = tpt_vectis_watch::bind_loopback(addr).map_err(|e| e.to_string())?;
            println!(
                "vectis serve listening on {}",
                listener.local_addr().map_err(|e| e.to_string())?
            );
            let mut state = tpt_vectis_watch::ServerState::new(adapters);
            tpt_vectis_watch::serve(&listener, &mut state, max_connections)
                .map_err(|e| e.to_string())?;
            Ok(0)
        }
        Command::Hotfix { command } => match command {
            HotfixCommand::Pack {
                fault,
                adapters,
                rollback,
                driver,
                adapter_bundle,
                shadow,
                sign_key,
                out,
            } => hotfix_pack(HotfixPackArgs {
                fault,
                adapters,
                rollback,
                driver,
                adapter_bundle,
                shadow,
                sign_key,
                out,
            }),
        },
    }
}

struct HotfixPackArgs {
    fault: PathBuf,
    adapters: Option<PathBuf>,
    rollback: Option<String>,
    driver: Option<PathBuf>,
    adapter_bundle: Option<PathBuf>,
    shadow: bool,
    sign_key: Option<PathBuf>,
    out: PathBuf,
}

fn hotfix_pack(args: HotfixPackArgs) -> Result<i32, String> {
    let fault: Fault = read_json(&args.fault)?;
    let adapters: Vec<Adapter> = match &args.adapters {
        Some(p) => read_json(p)?,
        None => Vec::new(),
    };
    let plan = plan_repair(
        &fault,
        &adapters,
        &RepairOptions {
            rollback_to: args.rollback.clone(),
            shadow: args.shadow,
        },
    )
    .map_err(|e| e.to_string())?;
    let adapter = plan
        .adapter
        .as_ref()
        .and_then(|id| adapters.iter().find(|a| &a.id == id));
    let driver = args
        .driver
        .as_deref()
        .map(|d| build_driver(d, &BuildContext::default()).map_err(|e| e.to_string()))
        .transpose()?;
    let adapter_bundle = args
        .adapter_bundle
        .as_deref()
        .map(|p| fs::read(p).map_err(|e| format!("{}: {e}", p.display())))
        .transpose()?;
    let key = args
        .sign_key
        .as_deref()
        .map(project::read_signing_key)
        .transpose()?;
    let mode = if args.shadow {
        HotfixMode::Shadow
    } else {
        HotfixMode::Live
    };

    let bytes = build_hotfix_pack(&HotfixRequest {
        fault: &fault,
        plan: &plan,
        driver: driver.as_ref(),
        adapter,
        adapter_bundle: adapter_bundle.as_deref(),
        mode,
        signing: key.as_ref(),
    })
    .map_err(|e| e.to_string())?;

    if let Some(parent) = args.out.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = args.out.with_extension("nvpk.part");
    fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &args.out).map_err(|e| e.to_string())?;
    println!(
        "wrote {} ({} pack, plan level {}, hot_swap_allowed {}, rollback {})",
        args.out.display(),
        mode_label(mode),
        plan.repair_level,
        plan.hot_swap_allowed,
        plan.rollback_to.as_deref().unwrap_or("none"),
    );
    Ok(0)
}

#[derive(Subcommand)]
enum ShaderCommand {
    /// Compile a VSL shader to SPIR-V.
    Compile {
        file: PathBuf,
        /// Write the SPIR-V binary here.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum GpuCommand {
    /// Open the Vulkan device and print its name.
    Info,
}

fn shader_compile(file: &Path, out: Option<&Path>) -> Result<i32, String> {
    let source = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    match tpt_vectis_shader::compile(&source) {
        Ok(words) => {
            if let Some(out) = out {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::write(out, tpt_vectis_shader::spirv_bytes(&words))
                    .map_err(|e| e.to_string())?;
            }
            println!("ok: {} words of SPIR-V (bound {})", words.len(), words[3]);
            Ok(0)
        }
        Err(e) => {
            println!("{}:{}: {}", file.display(), e.line, e.message);
            Ok(1)
        }
    }
}

#[derive(Subcommand)]
enum CacheCommand {
    /// Remove cache entries and objects that the last build did not use.
    Gc,
}

/// Keep only what the last `vectis build` used. Refuses to run before any build, so an
/// unbuilt project never loses its cache.
fn cache_gc(root: &Path) -> Result<i32, String> {
    let live_path = root.join(".vectis").join("build").join("live-keys.txt");
    let text = fs::read_to_string(&live_path).map_err(|_| {
        format!(
            "no record of a previous build at {}; run `vectis build` first",
            live_path.display()
        )
    })?;
    let live: std::collections::BTreeSet<tpt_vectis_cas::ContentId> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| tpt_vectis_cas::ContentId::from_hex(l.trim()).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let cache = tpt_vectis_cas::BuildCache::open(root.join(".vectis").join("cache"))
        .map_err(|e| e.to_string())?;
    let report = cache.gc(&live).map_err(|e| e.to_string())?;
    println!(
        "kept {} objects; removed {} objects and {} index entries",
        report.objects_kept, report.objects_removed, report.index_entries_removed
    );
    Ok(0)
}

#[derive(Subcommand)]
enum KeyCommand {
    /// Generate a new signing seed (64 hex characters) from the operating system's randomness.
    Generate {
        /// Where to write the seed. Keep this file secret.
        #[arg(long)]
        out: PathBuf,
        /// Overwrite the file if it exists. Overwriting a key you use loses it.
        #[arg(long)]
        force: bool,
    },
    /// Print the public key for a seed. This is the file to pass as `--trusted-key`.
    Public {
        /// Seed file from `vectis key generate`.
        #[arg(long)]
        seed: PathBuf,
    },
}

fn key_generate(out: &Path, force: bool) -> Result<i32, String> {
    if out.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to overwrite it)",
            out.display()
        ));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no operating system randomness: {e}"))?;
    let hex: String = seed.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(out, format!("{hex}\n")).map_err(|e| format!("{}: {e}", out.display()))?;
    // Only the owner may read the seed. On Unix that is mode 0600. On Windows, the file's ACL is
    // reset to the current user alone, with inherited rules removed (icacls, built into Windows).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(out, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", out.display()))?;
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").map_err(|_| "USERNAME is not set".to_owned())?;
        let status = Process::new("icacls")
            .arg(out)
            .args(["/inheritance:r", "/grant:r"])
            .arg(format!("{user}:F"))
            .status()
            .map_err(|e| format!("cannot run icacls: {e}"))?;
        if !status.success() {
            return Err(format!("icacls could not restrict {}", out.display()));
        }
    }
    println!("wrote seed to {} (keep it secret)", out.display());
    Ok(0)
}

fn key_public(seed_path: &Path) -> Result<i32, String> {
    let seed = project::read_seed(seed_path)?;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    println!("{}", hex_bytes(key.verifying_key().as_bytes()));
    Ok(0)
}

fn gpu_info() -> Result<i32, String> {
    let gpu = tpt_vectis_gpu::Gpu::open().map_err(|e| e.to_string())?;
    println!("{}", gpu.name());
    Ok(0)
}

#[derive(Subcommand)]
enum NdrCommand {
    /// Compile an NDR-IR text file, validate it, and optionally write the JSON program.
    Compile {
        file: PathBuf,
        /// Write the compiled program as JSON here (for example ndr/program.json).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn ndr_compile(file: &Path, out: Option<&Path>) -> Result<i32, String> {
    let source = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    match tpt_vectis_ndr::text::compile(&source) {
        Ok((program, cost)) => {
            let json = serde_json::to_string_pretty(&program).map_err(|e| e.to_string())?;
            if let Some(out) = out {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::write(out, json + "\n").map_err(|e| e.to_string())?;
            }
            println!(
                "ok: {} ({} reads, {} writes, {} emits; static cost {} of fuel {})",
                program.name,
                program.reads.len(),
                program.writes.len(),
                program.emits.len(),
                cost.0,
                program.fuel
            );
            Ok(0)
        }
        Err(e) => {
            println!("{}:{}: {}", file.display(), e.line, e.message);
            Ok(1)
        }
    }
}

fn mode_label(mode: HotfixMode) -> &'static str {
    match mode {
        HotfixMode::Live => "live",
        HotfixMode::Shadow => "shadow",
    }
}

fn init(root: &Path, force: bool) -> Result<i32, String> {
    let config_path = root.join(CONFIG_FILE);
    if config_path.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to overwrite)",
            config_path.display()
        ));
    }
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let name = root
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "world".into());
    fs::write(&config_path, project::template_config(&name)).map_err(|e| e.to_string())?;
    for dir in ["assets", "drivers"] {
        fs::create_dir_all(root.join(dir)).map_err(|e| e.to_string())?;
    }
    println!("initialized {}", config_path.display());
    Ok(0)
}

fn load_domain(project: &Project, name: Option<&str>) -> Result<Option<DomainManifest>, String> {
    let Some(name) = name else {
        return Ok(None);
    };
    let path = project.root.join("domains").join(format!("{name}.toml"));
    let domain = DomainManifest::load(&path).map_err(|e| e.to_string())?;
    if domain.domain.name != name {
        return Err(format!(
            "{} declares domain `{}`, expected `{name}`",
            path.display(),
            domain.domain.name
        ));
    }
    println!(
        "domain {} ({}): importers {:?} are resolved by the domain crate at runtime",
        domain.domain.name, domain.domain.crate_name, domain.assets.importers
    );
    Ok(Some(domain))
}

fn domain_driver_dirs(project: &Project, domain: Option<&DomainManifest>) -> Vec<PathBuf> {
    domain
        .map(|d| vec![project.root.join(&d.drivers.dir)])
        .unwrap_or_default()
}

fn watch(
    root: &Path,
    target: &str,
    interval_ms: u64,
    max_cycles: Option<u32>,
) -> Result<i32, String> {
    let project = Project::load(root)?;
    let mut cycles = 0u32;
    loop {
        let out = project::build(&project, target, &[])?;
        cycles += 1;
        println!(
            "[watch {cycles}] built {} assets ({} executed, {} cached)",
            out.assets.len(),
            out.executed,
            out.cached
        );
        if max_cycles.is_some_and(|max| cycles >= max) {
            return Ok(0);
        }
        let baseline = project::snapshot(&project);
        tpt_vectis_watch::wait_for_change(
            || project::snapshot(&project),
            &baseline,
            Duration::from_millis(interval_ms.max(10)),
            None,
        );
        println!("[watch] change detected; rebuilding");
    }
}

fn verify_pack(path: &Path, trusted_key: Option<&Path>) -> Result<i32, String> {
    let trusted: Option<VerifyingKey> = match trusted_key {
        Some(p) => {
            let bytes = project::read_seed(p)?;
            Some(VerifyingKey::from_bytes(&bytes).map_err(|e| format!("{}: {e}", p.display()))?)
        }
        None => None,
    };
    // A missing or unreadable file is a usage error (exit 2). A file that is not a valid
    // pack is a failed verification (exit 1).
    let mapped = match MappedPack::open(path) {
        Ok(m) => m,
        Err(tpt_vectis_pack::PackError::Io(e)) => {
            return Err(format!("{}: {e}", path.display()));
        }
        Err(other) => {
            println!("FAIL {}: {other}", path.display());
            return Ok(1);
        }
    };
    let reader = match mapped.reader() {
        Ok(r) => r,
        Err(e) => {
            println!("FAIL {}: {e}", path.display());
            return Ok(1);
        }
    };
    match reader.verify(trusted.as_ref()) {
        Ok(report) => {
            let signer = report.signer.map_or("unsigned".to_owned(), |k| {
                format!("signed by {}", hex_bytes(&k))
            });
            println!(
                "OK {}: {} sections, root {}, {signer}",
                path.display(),
                report.sections,
                report.root
            );
            if report.signer.is_some() && trusted.is_none() {
                println!(
                    "warning: the signature is consistent, but the signer is not pinned, so this does not show who signed it. Pass --trusted-key to check the signer."
                );
            }
            Ok(0)
        }
        Err(e) => {
            println!("FAIL {}: {e}", path.display());
            Ok(1)
        }
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn doctor(root: &Path) -> Result<i32, String> {
    let mut failed = false;
    let mut line = |status: &str, text: String| {
        println!("[{status}] {text}");
        if status == "fail" {
            failed = true;
        }
    };

    let project = match Project::load(root) {
        Ok(p) => {
            line(
                "ok",
                format!(
                    "{CONFIG_FILE} is valid (project `{}`)",
                    p.config.project.name
                ),
            );
            Some(p)
        }
        Err(e) => {
            line("fail", format!("{CONFIG_FILE}: {e}"));
            None
        }
    };

    match Process::new("cargo").arg("--version").output() {
        Ok(out) if out.status.success() => {
            line("ok", String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        _ => line(
            "warn",
            "cargo not found on PATH (only needed for `vectis license check`)".into(),
        ),
    }

    if let Some(project) = &project {
        for dir in project.asset_dirs() {
            if dir.is_dir() {
                line("ok", format!("asset directory {}", dir.display()));
            } else {
                line(
                    "warn",
                    format!("asset directory {} does not exist", dir.display()),
                );
            }
        }
        match project.driver_dirs(&[]) {
            Ok(dirs) => {
                line("ok", format!("{} driver directories", dirs.len()));
                for dir in dirs {
                    match DriverManifest::load(&dir.join(DRIVER_MANIFEST)) {
                        Ok(m) => line("ok", format!("driver {} {}", m.driver.id, m.driver.version)),
                        Err(e) => line("fail", format!("{}: {e}", dir.display())),
                    }
                }
            }
            Err(e) => line("fail", e),
        }
        let cache = project.cache_root();
        let probe = cache.join(".doctor-probe");
        match fs::create_dir_all(&cache).and_then(|_| fs::write(&probe, b"ok")) {
            Ok(()) => {
                let _ = fs::remove_file(&probe);
                line(
                    "ok",
                    format!("cache directory {} is writable", cache.display()),
                );
            }
            Err(e) => line(
                "fail",
                format!("cache directory {} is not writable: {e}", cache.display()),
            ),
        }
        let policy = project.root.join(LICENSE_POLICY_FILE);
        line(
            if policy.is_file() { "ok" } else { "warn" },
            if policy.is_file() {
                format!("license policy {LICENSE_POLICY_FILE} found")
            } else {
                "no license policy file; using the default policy".into()
            },
        );
    }
    Ok(if failed { 1 } else { 0 })
}

fn driver_build(dir: &Path, nova: Option<&str>, out: Option<&Path>) -> Result<i32, String> {
    let ctx = nova_context(nova)?;
    let build = build_driver(dir, &ctx).map_err(|e| e.to_string())?;
    if let Some(out) = out {
        fs::create_dir_all(out).map_err(|e| e.to_string())?;
        fs::write(out.join("artifact.bundle"), &build.artifact).map_err(|e| e.to_string())?;
        fs::copy(dir.join(DRIVER_MANIFEST), out.join("driver.toml")).map_err(|e| e.to_string())?;
        fs::write(
            out.join("report.json"),
            serde_json::to_string_pretty(&build.report).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::write(
            out.join("rollback.json"),
            serde_json::to_string_pretty(&build.rollback).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    println!(
        "driver {} {}: artifact sha256 {}",
        build.report.driver, build.report.version, build.artifact_hash
    );
    println!(
        "static checks: {}; live_eligible: {}; runtime checks pending: {}",
        if build.report.static_passed {
            "passed"
        } else {
            "FAILED"
        },
        build.report.live_eligible,
        build.report.runtime_pending.len()
    );
    for failure in build.report.failures() {
        println!("  FAILED {}: {}", failure.name, failure.detail);
    }
    Ok(if build.report.static_passed { 0 } else { 1 })
}

fn driver_verify(dir: &Path, nova: Option<&str>) -> Result<i32, String> {
    let report = verify_driver(dir, &nova_context(nova)?).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(if report.static_passed { 0 } else { 1 })
}

fn nova_context(nova: Option<&str>) -> Result<BuildContext, String> {
    Ok(BuildContext {
        nova_version: nova
            .map(parse_version)
            .transpose()
            .map_err(|e| e.to_string())?,
    })
}

fn compat_scan(
    root: &Path,
    world_path: &Path,
    drivers: &[PathBuf],
    policy: Option<&Path>,
) -> Result<i32, String> {
    let world: WorldModel = read_json(world_path)?;
    let dirs = if drivers.is_empty() {
        Project::load(root)?.driver_dirs(&[])?
    } else {
        drivers.to_vec()
    };
    let manifests = dirs
        .iter()
        .map(|d| {
            DriverManifest::load(&d.join(DRIVER_MANIFEST))
                .map_err(|e| format!("{}: {e}", d.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let policy = load_policy(root, policy)?
        .policy()
        .map_err(|e| e.to_string())?;
    let findings = scan(&world, &manifests, &policy);
    let passed = findings.is_empty();
    let out = serde_json::json!({ "passed": passed, "findings": findings });
    println!(
        "{}",
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
    );
    Ok(if passed { 0 } else { 1 })
}

fn compat_repair(
    fault_path: &Path,
    adapters: Option<&Path>,
    rollback: Option<String>,
    shadow: bool,
) -> Result<i32, String> {
    let fault: Fault = read_json(fault_path)?;
    let adapters: Vec<Adapter> = match adapters {
        Some(p) => read_json(p)?,
        None => Vec::new(),
    };
    let options = RepairOptions {
        rollback_to: rollback,
        shadow,
    };
    let plan = plan_repair(&fault, &adapters, &options).map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
    );
    Ok(0)
}

fn license_check(
    root: &Path,
    policy: Option<&Path>,
    metadata: Option<&Path>,
    json: bool,
) -> Result<i32, String> {
    let policy_file = load_policy(root, policy)?;
    let policy: LicensePolicy = policy_file.policy().map_err(|e| e.to_string())?;

    let metadata_text = match metadata {
        Some(path) => fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
        None => {
            let out = Process::new("cargo")
                .args(["metadata", "--format-version", "1"])
                .current_dir(root)
                .output()
                .map_err(|e| format!("cannot run cargo: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "cargo metadata failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            String::from_utf8(out.stdout).map_err(|e| e.to_string())?
        }
    };
    let packages = packages_from_metadata(&metadata_text).map_err(|e| e.to_string())?;
    let mut report = check_packages(&policy, &packages);

    let bundled = scan_bundled(root, &policy).map_err(|e| e.to_string())?;
    let redistributed = check_redistributed(&policy, &policy_file.redistributed);
    report.checked += bundled.len() + redistributed.len();
    report.violations.extend(bundled);
    report.violations.extend(redistributed);
    report
        .violations
        .sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    report.passed = report.violations.is_empty();

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", report.render_text());
    }
    Ok(report.exit_code())
}

/// The policy file given, or `vectis-license.toml` in the project, or the default policy.
fn load_policy(root: &Path, explicit: Option<&Path>) -> Result<PolicyFile, String> {
    let path = match explicit {
        Some(p) => Some(p.to_path_buf()),
        None => {
            let candidate = root.join(LICENSE_POLICY_FILE);
            candidate.is_file().then_some(candidate)
        }
    };
    match path {
        Some(p) => {
            let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            PolicyFile::from_toml_str(&text).map_err(|e| format!("{}: {e}", p.display()))
        }
        None => Ok(PolicyFile::default()),
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
