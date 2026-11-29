# tpt-vectis TODO

Licensed `MIT OR Apache-2.0` (TPT Solutions). Dependencies must be satisfiable under MIT/BSD/ISC/Zlib/BSL-1.0 (no Apache-only).
Every crate is named `tpt-vectis` or `tpt-vectis-*`.

Status: sections 0 to 7 are implemented and tested (`cargo test --workspace` with 245 tests, plus 7 GPU tests that need a device, run with `--ignored`, and `vectis build` runs every shaping importer (`.obj`, `.wav`, `.mat`, `.anim`, `.rgba`, `.vsl`) through the cache, `cargo clippy -D warnings`, `cargo fmt --check`, and `cargo deny check` all pass locally). Also implemented from sections 8 and 9: hotfix packs, the localhost IPC daemon and file-watch poller (`tpt-vectis-watch`), the NDR-IR validator, interpreter, and text compiler (`tpt-vectis-ndr`), the trusted native driver gate, the tessera distribution rules (`tpt-vectis-tessera`), and eve proposal records (`tpt-vectis-eve`). Also `tpt-vectis-shape` (mesh cleanup and LODs, WAV normalization, grid partitioning) and `tpt-vectis-nova` (component schemas and the scan world model). Also `tpt-vectis-wasm` (sandboxed WebAssembly drivers, wasmi), BC1 texture compression, animation baking, and convex hulls. Shader: VSL, our own compiler with no third-party dependencies (`tpt-vectis-shader`), replacing the naga plan. Deferred by the spec: studio. Blocked on tpt-nova: the ABI. The rest of section 8 (NDR-IR, WASM, shader, tessera, eve, studio, Nova integration, asset shaping) is not started. Items still unchecked are partial or need work outside this repo. Notes in parentheses say what is missing.

## 0. Project setup & licensing
- [x] LICENSE-MIT (Copyright 2026 TPT Solutions)
- [x] LICENSE-APACHE
- [x] README.md (summary, naming rule, "MIT OR Apache-2.0, at your option", contribution clause)
- [x] DESIGN.md (cleaned spec; fix `目录` -> `dir`, missing quote in `requires`, license header, BLAKE3 note)
- [x] deny.toml (allow MIT/BSD-2/BSD-3/ISC/Zlib/BSL-1.0/Unicode; deny GPL/AGPL/LGPL/MPL/SSPL/BUSL/unknown) (verified with cargo-deny 0.21: advisories, bans, licenses, sources all ok)
- [x] Cargo workspace (`resolver = "2"`, shared `[workspace.package]`, license + authors)
- [x] Scaffold MVP crates: tpt-vectis, -core, -dag, -cas, -pack, -driver, -compat, -license, -cli
- [x] CI: build, test, clippy, fmt, `cargo deny check`, the license policy, the reproducibility job, and the `spirv-val` job (`.github/workflows/ci.yml`; all green on GitHub)
- [x] SPDX headers / license field on every crate
- [x] CONTRIBUTING.md, SECURITY.md

## 1. MVP 1: Project manifest (`tpt-vectis-core`)
- [x] Shared types: IDs, errors, config
- [x] `vectis.toml` schema (Nova target versions, asset dirs, driver dirs, pack output)
- [x] Domain manifest parser (`[domain]`, `[schemas]`, `[drivers]`, `[assets]`, `[compatibility]`)
- [x] Version-range parsing for `nova = ">=x,<y"` (bare versions are rejected: they would mean a caret range)
- [x] Manifest validation + good error messages
- [x] Tests with games / sim / viz example manifests

## 2. MVP 2: Content-addressed DAG (`tpt-vectis-dag`, `tpt-vectis-cas`)
- [x] `ContentHasher` trait; `ContentId([u8; 32])`
- [x] SHA-256 hasher via `sha2` (MIT OR Apache-2.0); BLAKE3 deferred (license, see section 11)
- [x] `BuildNode`, `BuildNodeKind`, `ToolId`, `BuildTarget`, `OutputSpec`
- [x] Node key = input hashes + tool version + config hash + target + schema version
- [x] CAS store: put / get / has, atomic writes, on-disk layout
- [x] Cache lookup and output restore
- [x] Graph construction + cycle detection
- [x] Topological scheduler (parallel, local) (one scoped-thread pool per level; no rayon)
- [x] Incremental rebuild: change one input, rebuild only its dependents (also early cutoff when outputs are unchanged)
- [x] Importer trait (no hardcoded formats) (the CLI registers only an identity importer; real importers come from domain crates)
- [x] Determinism tests: clean-cache rebuild produces identical hashes
- [x] Cache GC / pruning (`vectis cache gc` keeps only what the last build used; each build records its keys in `.vectis/build/live-keys.txt`)

## 3. MVP 3: Nova Pack writer (`tpt-vectis-pack`)
- [x] Specify `.nvpk` binary layout (version, header, tables) (DESIGN.md section 7.3)
- [x] Alignment guarantees, explicit endianness (8-byte aligned sections, little-endian throughout)
- [x] Manifest, SchemaTable, AssetTable, DriverTable, CompatibilityTable, SignatureTable
- [x] Pack writer
- [x] Pack reader (mmap, zero-copy)
- [x] Partial loading and streaming (`StreamReader`; a test proves only the requested section is read)
- [x] Content-addressed patching (delta/hotfix packs)
- [x] Optional debug symbols section (the section kind exists; the CLI does not emit it yet)
- [x] Round-trip and fuzz tests (deterministic mutation sweep covering every covered byte and every truncation; no cargo-fuzz harness yet)
- [x] Signing/verification (ed25519-dalek, BSD-3-Clause)

## 4. MVP 4: Driver manifest + validation (`tpt-vectis-driver`)
- [x] Driver manifest TOML parser (id, version, component, schema_version, execution)
- [x] `[capabilities]` read / write / emit / forbid
- [x] `[compatibility]` nova range, `replaces`
- [x] `[verification]` requires list
- [x] Validate: ID, version, component schema, capabilities, Nova range, rollback target
- [x] Capability checks: no undeclared capabilities (`check_access`; forbidden effects are scanned in source)
- [x] Driver build pipeline (source -> artifact + manifest + report) (the artifact is a deterministic source bundle; compiling to native or NDR-IR is not implemented)
- [x] Verification report format
- [x] Rollback metadata

## 5. MVP 5: Compatibility scanner (`tpt-vectis-compat`)
- [x] Graph nodes: schema, driver, asset format, Nova, domain ext, shader backend, platform profile
- [x] Edges: requires, provides, replaces, migrates_to, adapts_to, conflicts_with, verified_for, shadow_tested_for
- [x] Scan: schema mismatches
- [x] Scan: driver ABI mismatches
- [x] Scan: missing capabilities (a component the driver reads or writes is absent from the world)
- [x] Scan: unsupported asset formats
- [x] Scan: domain extension conflicts
- [x] Scan: license violations
- [x] Repair levels 0-3 model (config / adapter / recompile / engine patch)
- [x] Repair planner (select known adapter; report Level 3 honestly as not hot-fixable)
- [x] Fault + repair-plan JSON types
- [x] Tests for the SpringJoint v1 -> v2 example

## 6. License policy (`tpt-vectis-license`)
- [x] SPDX expression parsing and evaluation (OR satisfiable under allow-list)
- [x] Policy config (allow / deny lists, no core exceptions) (`vectis-license.toml`)
- [x] Check direct, transitive, build, dev, optional deps (scopes come from `cargo metadata`)
- [x] Check vendored code and bundled binaries (heuristic: binaries need a `.license` sidecar; `vendor/*` needs a LICENSE file)
- [x] Check redistributed shader/compiler toolchains (policy-listed entries only; no automatic detection)
- [x] Report output (human + JSON), CI exit codes

## 7. CLI (`tpt-vectis-cli`, binary `vectis`)
- [x] `vectis init`
- [x] `vectis build [--target] [--domain]`
- [x] `vectis watch` (polls modification times; `notify` is CC0-1.0 and not allowed)
- [x] `vectis pack --out`
- [x] `vectis verify`
- [x] `vectis doctor`
- [x] `vectis graph`
- [x] `vectis driver build` / `driver verify`
- [x] `vectis compat scan` / `compat repair --fault --shadow`
- [x] `vectis license check`
- [x] Facade crate `tpt-vectis` re-exports

## 8. Post-MVP crates
### tpt-vectis-watch
- [x] File watcher, rebuild changed nodes (`wait_for_change` polls any snapshot; `vectis watch` uses it and rebuilds through the cache. The file snapshot itself still lives in the CLI)
- [x] Local IPC (localhost TCP on every platform; Unix socket and named pipe are not implemented; loopback-only bind is enforced)
- [ ] Receive runtime fault reports, propose repairs, push hotfix packs (faults are received and plans proposed; pushing packs to Nova is not implemented)
- [x] Inspection API; no cloud, no accounts, no telemetry (`status` and `adapters` requests; no telemetry code exists)
### tpt-vectis-nova
- [ ] Nova schema + bundle integration; coordinate ABI with tpt-nova (`tpt-vectis-nova` loads component schemas and builds the compatibility world model, using a provisional, versioned format. Coordination with tpt-nova's ABI is still open)
### Driver execution
- [x] NDR-IR spec (deterministic, bounded loops, fuel budget, capability-checked, no FS/net/pointers) (`crates/tpt-vectis-ndr`; DESIGN.md section 11, phase 1)
- [x] NDR-IR compiler/validator (text language compiled by `vectis ndr compile`, with line-numbered errors; validator and metered interpreter; `ndr/program.json` in a driver is validated and checked against its manifest)
- [x] Optional WASM, only via a runtime passing license policy (not wasmtime) (`tpt-vectis-wasm` runs wasmi, refuses any import, meters fuel, and checks the `step` signature. Wired into driver manifests as `execution = "wasm"`: the build loads `wasm/driver.wasm` through the sandbox and runs one step under a fuel budget. Imports fail the build.)
- [x] Trusted native drivers (signature, ABI match, capability declaration, load-time validation, rollback) (`tpt-vectis-driver::trust::verify_native_trust` checks ABI, rollback target, and an ed25519 signature from a trusted key; no runtime loader consumes it yet)
### tpt-vectis-shader
- [x] Shader compilation + backend translation (VSL, Vectis-owned, no dependencies: compiles to SPIR-V 1.0 GLCompute. Checked four ways: Khronos's reference validator `spirv-val` (v2026.4, Vulkan 1.1 target) accepts every sample program. Run it with `VECTIS_SPIRV_VAL=<path> cargo test -p tpt-vectis-shader -- --ignored`. Running it found a real problem: SPIR-V 1.0 needs an extension for storage buffers, which the drivers had been accepting anyway, so the output is now SPIR-V 1.3. Also a structural and type validator that every compiled module passes (`validate`; it covers ids, operand and result types, block structure, and merges), the CPU reference interpreter (`interp`), and real GPUs. `tpt-vectis-gpu` runs the modules through Vulkan (ash). The 7 GPU tests pass on an NVIDIA GeForce RTX 3050 and on an Intel UHD 770, where the drivers accept the SPIR-V and their results match the interpreter. Select a device with `VECTIS_GPU=<name substring>`. Run them with `cargo test -p tpt-vectis-gpu -- --ignored`. CI runs them in the `gpu-tests` job on a self-hosted runner with the `gpu` label. That job starts once the runner is registered; until then it waits in the queue.)
- [ ] Backend translation beyond SPIR-V (for example, to other shading languages) is not implemented
### tpt-vectis-tessera
- [x] Distribute only deterministic, sandboxable, retry-safe, license-clean nodes (`classify` allow-lists tools; results are verified against the job's key, so retries are idempotent. No transport yet)
- [x] Local offline builds always work; never distribute signing/key ops (local is the default; signing and driver nodes are classified local)
### tpt-vectis-eve
- [x] AI-assisted shaping/repair (optional): proposals only (`tpt-vectis-eve` defines proposal records and admission rules; it calls no model)
- [x] Record seeds/models for reproducibility (provenance requires model, seed, and prompt hash; the digest covers all of them)
### tpt-vectis-studio
- [ ] Native editor/UI (later, if needed)
### Asset shaping (via importers/plugins)
- [x] Texture compression (BC1 for a documented raw RGBA input, with bounding-box endpoints. No PNG decoding yet; the format is in `texture.rs`)
- [x] Mesh cleanup and LODs (`tpt-vectis-shape`: OBJ cleanup runs in every build; vertex-clustering LODs are a library function, not yet a build option)
- [x] Collision hulls (3D convex hull by deterministic incremental construction, plus axis-aligned bounds)
- [x] Material normalization (documented `.mat` JSON format; clamps values, refuses non-finite numbers, and writes canonical JSON)
- [x] Audio preprocessing (16-bit PCM WAV peak normalization, in every build)
- [x] Animation baking (documented keyframe JSON in `.anim` files, sampled at a fixed rate with linear interpolation)
- [x] Scene partitioning, spatial index generation (uniform grid partition; a library function)

## 9. Hotfix flow & safety rules
- [ ] Fault -> graph -> adapter selection -> verify -> hotfix pack -> shadow test -> frame-safe swap -> report/rollback (planning and hotfix packs are implemented; the runtime shadow test, the swap, and the report/rollback loop are not)
- [x] Unverified drivers never enter the live world (reports are never live-eligible without runtime evidence; the planner refuses to swap unverified adapters)
- [ ] No undeclared capabilities (API check and forbidden-effect scan exist; read/write access in source is not verified)
- [x] Reversible plan required for schema migrations (every driver swap requires a rollback target)
- [ ] Swaps only at scheduler safepoints (plans carry `frame_boundary`; enforcement belongs to Nova)
- [x] Every hotfix has a rollback target
- [x] Generated fixes content-addressed and logged (artifact SHA-256 in each report; reports stored in the pack's compatibility table)
- [x] Production hotfixes signed (`build_hotfix_pack` refuses a live pack without a signing key; a test covers it)
- [x] AI-generated fixes shadow-tested first (no AI generator yet; the planner never swaps a regenerated fix)
- [x] Native dynamic drivers trusted-only unless isolated (`verify_native_trust` is the gate and refuses unsigned, untrusted, or ABI-mismatched native drivers; hotfix packs also require a signature for native drivers. No loader calls the gate yet)

## 10. Success criteria
- [x] Reproducible Linux build from a clean cache (CI job `reproducible-linux` runs `scripts/repro-check.sh` on ubuntu-latest and is green on GitHub; the same script also passes locally on Windows)
- [x] Changing one asset rebuilds only dependent nodes (verified end to end: one changed asset gives 1 executed and 1 cached)
- [ ] A pack loads in tpt-nova without heavy runtime import logic (tpt-nova is not in this repo)
- [x] Driver schema mismatch detected before runtime
- [x] Known adapter packageable as a hotfix (`vectis hotfix pack`; the pack holds the plan, adapter, driver, rollback target, and verification report)
- [ ] tpt-nova can shadow-test and hot-swap it via tpt-nova-drivers (external to this repo)
- [x] Default dependency graph passes the license policy (`vectis license check`: 78 packages, PASS; `cargo deny check` also passes)
- [x] Games, sim, and viz domains share the same core pipeline (their manifests parse through the same core code; not yet built end to end)

- [ ] GPU tests run in CI on a self-hosted runner with a Vulkan device (job `gpu-tests` is in ci.yml and runs on master pushes; the runner must be registered with the `gpu` label, and only trusted code may reach it)

## 11. Open questions / risks
- [ ] BLAKE3 license (CC0 OR Apache-2.0, no MIT option): exception, own implementation, or stay on SHA-256 (current choice: SHA-256)
- [x] Choice of MIT-compatible WASM runtime (decided: wasmi, MIT/Apache-2.0; wasmtime is excluded)
- [x] `.nvpk` format versioning policy (DESIGN.md section 7.4: readers reject unknown versions, reserved fields must be zero, and each new version needs a migration note and a test on the old bytes)
- [ ] Nova ABI stability and coordination with tpt-nova
- [ ] Signing key management and algorithm choice (ed25519 via ed25519-dalek. Windows code signing (certificates, Authenticode, signed installers) is out of scope by decision. `vectis key generate` makes a seed from OS randomness, `vectis key public` prints the key to pin with `--trusted-key`, and seed files are 0600 on Unix and owner-only (icacls) on Windows. Still missing: key storage, rotation, and revocation. `verify` says so when a signer is not pinned)

## Non-goals (v0.1)
Visual editor, Unreal/Unity importer replacement, arbitrary native hot patching, mandatory cloud builds, mandatory AI, kernel-level driver replacement, Proton-style compatibility, Apache-only runtime deps, domain-specific bloat in core.
