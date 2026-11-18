# tpt-vectis TODO

Licensed `MIT OR Apache-2.0` (TPT Solutions). Dependencies must be satisfiable under MIT/BSD/ISC/Zlib/BSL-1.0 (no Apache-only).
Every crate is named `tpt-vectis` or `tpt-vectis-*`.

## 0. Project setup & licensing
- [ ] LICENSE-MIT (Copyright 2026 TPT Solutions)
- [ ] LICENSE-APACHE
- [ ] README.md (summary, naming rule, "MIT OR Apache-2.0, at your option", contribution clause)
- [ ] DESIGN.md (cleaned spec; fix `目录` -> `dir`, missing quote in `requires`, license header, BLAKE3 note)
- [ ] deny.toml (allow MIT/BSD-2/BSD-3/ISC/Zlib/BSL-1.0/Unicode; deny GPL/AGPL/LGPL/MPL/SSPL/BUSL/unknown)
- [ ] Cargo workspace (`resolver = "2"`, shared `[workspace.package]`, license + authors)
- [ ] Scaffold MVP crates: tpt-vectis, -core, -dag, -cas, -pack, -driver, -compat, -license, -cli
- [ ] CI: build, test, clippy, fmt, `cargo deny check`
- [ ] SPDX headers / license field on every crate
- [ ] CONTRIBUTING.md, SECURITY.md

## 1. MVP 1: Project manifest (`tpt-vectis-core`)
- [ ] Shared types: IDs, errors, config
- [ ] `vectis.toml` schema (Nova target versions, asset dirs, driver dirs, pack output)
- [ ] Domain manifest parser (`[domain]`, `[schemas]`, `[drivers]`, `[assets]`, `[compatibility]`)
- [ ] Version-range parsing for `nova = ">=x,<y"`
- [ ] Manifest validation + good error messages
- [ ] Tests with games / sim / viz example manifests

## 2. MVP 2: Content-addressed DAG (`tpt-vectis-dag`, `tpt-vectis-cas`)
- [ ] `ContentHasher` trait; `ContentId([u8; 32])`
- [ ] SHA-256 hasher via `sha2` (MIT OR Apache-2.0); BLAKE3 deferred (license)
- [ ] `BuildNode`, `BuildNodeKind`, `ToolId`, `BuildTarget`, `OutputSpec`
- [ ] Node key = input hashes + tool version + config hash + target + schema version
- [ ] CAS store: put / get / has, atomic writes, on-disk layout
- [ ] Cache lookup and output restore
- [ ] Graph construction + cycle detection
- [ ] Topological scheduler (parallel, local)
- [ ] Incremental rebuild: change one input, rebuild only its dependents
- [ ] Importer trait (no hardcoded formats)
- [ ] Determinism tests: clean-cache rebuild produces identical hashes
- [ ] Cache GC / pruning

## 3. MVP 3: Nova Pack writer (`tpt-vectis-pack`)
- [ ] Specify `.nvpk` binary layout (version, header, tables)
- [ ] Alignment guarantees, explicit endianness
- [ ] Manifest, SchemaTable, AssetTable, DriverTable, CompatibilityTable, SignatureTable
- [ ] Pack writer
- [ ] Pack reader (mmap, zero-copy)
- [ ] Partial loading and streaming
- [ ] Content-addressed patching (delta/hotfix packs)
- [ ] Optional debug symbols section
- [ ] Round-trip and fuzz tests
- [ ] Signing/verification (choose MIT-compatible crypto crate)

## 4. MVP 4: Driver manifest + validation (`tpt-vectis-driver`)
- [ ] Driver manifest TOML parser (id, version, component, schema_version, execution)
- [ ] `[capabilities]` read / write / emit / forbid
- [ ] `[compatibility]` nova range, `replaces`
- [ ] `[verification]` requires list
- [ ] Validate: ID, version, component schema, capabilities, Nova range, rollback target
- [ ] Capability checks: no undeclared capabilities
- [ ] Driver build pipeline (source -> artifact + manifest + report)
- [ ] Verification report format
- [ ] Rollback metadata

## 5. MVP 5: Compatibility scanner (`tpt-vectis-compat`)
- [ ] Graph nodes: schema, driver, asset format, Nova, domain ext, shader backend, platform profile
- [ ] Edges: requires, provides, replaces, migrates_to, adapts_to, conflicts_with, verified_for, shadow_tested_for
- [ ] Scan: schema mismatches
- [ ] Scan: driver ABI mismatches
- [ ] Scan: missing capabilities
- [ ] Scan: unsupported asset formats
- [ ] Scan: domain extension conflicts
- [ ] Scan: license violations
- [ ] Repair levels 0-3 model (config / adapter / recompile / engine patch)
- [ ] Repair planner (select known adapter; report Level 3 honestly as not hot-fixable)
- [ ] Fault + repair-plan JSON types
- [ ] Tests for the SpringJoint v1 -> v2 example

## 6. License policy (`tpt-vectis-license`)
- [ ] SPDX expression parsing and evaluation (OR satisfiable under allow-list)
- [ ] Policy config (allow / deny lists, no core exceptions)
- [ ] Check direct, transitive, build, dev, optional deps
- [ ] Check vendored code and bundled binaries
- [ ] Check redistributed shader/compiler toolchains
- [ ] Report output (human + JSON), CI exit codes

## 7. CLI (`tpt-vectis-cli`, binary `vectis`)
- [ ] `vectis init`
- [ ] `vectis build [--target] [--domain]`
- [ ] `vectis watch`
- [ ] `vectis pack --out`
- [ ] `vectis verify`
- [ ] `vectis doctor`
- [ ] `vectis graph`
- [ ] `vectis driver build` / `driver verify`
- [ ] `vectis compat scan` / `compat repair --fault --shadow`
- [ ] `vectis license check`
- [ ] Facade crate `tpt-vectis` re-exports

## 8. Post-MVP crates
### tpt-vectis-watch
- [ ] File watcher, rebuild changed nodes
- [ ] Local IPC (Unix socket; named pipe / localhost TCP elsewhere)
- [ ] Receive runtime fault reports, propose repairs, push hotfix packs
- [ ] Inspection API; no cloud, no accounts, no telemetry
### tpt-vectis-nova
- [ ] Nova schema + bundle integration; coordinate ABI with tpt-nova
### Driver execution
- [ ] NDR-IR spec (deterministic, bounded loops, fuel budget, capability-checked, no FS/net/pointers)
- [ ] NDR-IR compiler/validator
- [ ] Optional WASM, only via a runtime passing license policy (not wasmtime)
- [ ] Trusted native drivers (signature, ABI match, capability declaration, load-time validation, rollback)
### tpt-vectis-shader
- [ ] Shader compilation + backend translation (license-audited toolchain)
### tpt-vectis-tessera
- [ ] Distribute only deterministic, sandboxable, retry-safe, license-clean nodes
- [ ] Local offline builds always work; never distribute signing/key ops
### tpt-vectis-eve
- [ ] AI-assisted shaping/repair (optional): proposals only
- [ ] Record seeds/models for reproducibility
### tpt-vectis-studio
- [ ] Native editor/UI (later, if needed)
### Asset shaping (via importers/plugins)
- [ ] Texture compression, mesh cleanup, LODs, collision hulls
- [ ] Material normalization, audio preprocessing, animation baking
- [ ] Scene partitioning, spatial index generation

## 9. Hotfix flow & safety rules
- [ ] Fault -> graph -> adapter selection -> verify -> hotfix pack -> shadow test -> frame-safe swap -> report/rollback
- [ ] Unverified drivers never enter the live world
- [ ] No undeclared capabilities
- [ ] Reversible plan required for schema migrations
- [ ] Swaps only at scheduler safepoints
- [ ] Every hotfix has a rollback target
- [ ] Generated fixes content-addressed and logged
- [ ] Production hotfixes signed
- [ ] AI-generated fixes shadow-tested first
- [ ] Native dynamic drivers trusted-only unless isolated

## 10. Success criteria
- [ ] Reproducible Linux build from a clean cache
- [ ] Changing one asset rebuilds only dependent nodes
- [ ] A pack loads in tpt-nova without heavy runtime import logic
- [ ] Driver schema mismatch detected before runtime
- [ ] Known adapter packageable as a hotfix
- [ ] tpt-nova can shadow-test and hot-swap it via tpt-nova-drivers
- [ ] Default dependency graph passes the license policy
- [ ] Games, sim, and viz domains share the same core pipeline

## 11. Open questions / risks
- [ ] BLAKE3 license (CC0 OR Apache-2.0, no MIT option): exception, own implementation, or stay on SHA-256
- [ ] Choice of MIT-compatible WASM runtime
- [ ] `.nvpk` format versioning policy
- [ ] Nova ABI stability and coordination with tpt-nova
- [ ] Signing key management and algorithm choice

## Non-goals (v0.1)
Visual editor, Unreal/Unity importer replacement, arbitrary native hot patching, mandatory cloud builds, mandatory AI, kernel-level driver replacement, Proton-style compatibility, Apache-only runtime deps, domain-specific bloat in core.
