# tpt-vectis Design (cleaned from spec.txt, Draft v0.2)

License: MIT OR Apache-2.0 (TPT Solutions). Primary target: Linux-first, cross-platform by construction.

Dependency policy: no Apache-only dependencies. Dual-licensed dependencies are
acceptable only when an MIT/BSD/ISC-equivalent option is available.

## 1. Summary

tpt-vectis is the factory layer for the Nova ecosystem. It is a general-purpose
build, packaging, verification, and compatibility toolchain for tpt-nova, a
real-time simulation runtime.

    tpt-nova runs worlds.
    tpt-vectis builds, shapes, validates, packages, and repairs those worlds.

Supported use cases: games, simulations, robotics, digital twins, scientific
visualization, AI training environments, CAD/BIM/industrial visualization, and
interactive AI-generated media.

Nova stays lean at runtime. Vectis does the heavy development-time work:
importing, baking, compiling, verifying, distributing, and hotfixing.

## 2. Naming rule

Every crate in the repository starts with `tpt-vectis-`. The root facade crate may be
`tpt-vectis`.

Valid: `tpt-vectis`, `tpt-vectis-core`, `tpt-vectis-dag`, `tpt-vectis-cas`,
`tpt-vectis-pack`, `tpt-vectis-driver`, `tpt-vectis-compat`, `tpt-vectis-license`,
`tpt-vectis-tessera`, `tpt-vectis-eve`, `tpt-vectis-cli`, `tpt-vectis-watch`,
`tpt-vectis-nova`.

Invalid: `vectis-dag`, `vectis-pack`, `nova-pack`, `tpt-driver`, `tpt-compat`.

## 3. Architectural position

| Component | Role |
|---|---|
| tpt-vectis | Development-time factory. Builds assets, drivers, schemas, compatibility packs, runtime bundles. |
| tpt-nova | Core real-time runtime: ECS, scheduler, world model, rendering abstraction, physics integration, dynamic driver loading, safety boundaries. |
| tpt-nova-games | Game extensions: input, animation, audio, UI, multiplayer conventions, game components. |
| tpt-nova-sim | Simulation extensions: sensors, replay, deterministic time, robotics, datasets, agent training. |
| tpt-nova-viz | Visualization extensions: CAD/BIM, point clouds, volume rendering, measurement, annotation. |

Vectis is not a runtime dependency of shipped Nova apps by default. Nova consumes
Vectis outputs, not Vectis itself. Apps may optionally include a small hotfix
client; the full build pipeline stays outside the engine.

## 4. Core principle: Nova is not just a game engine

Core pipeline concepts are generic: worlds, entities, components, systems, drivers,
resources, schemas, assets, simulation contracts, domain packs. Domain repos supply
their own schemas (for example `tpt-nova-sim` defines `LidarSensor`, `RobotJoint`).
tpt-vectis builds all of them without knowing which domain they belong to.

## 5. Responsibilities

1. **Asset ingestion.** Importer traits; no hardcoded formats. Optional adapters for CAD/BIM and datasets.
2. **Asset shaping.** Texture compression, mesh cleanup, LODs, collision hulls, material normalization, shader compilation, audio preprocessing, animation baking, scene partitioning, spatial indexes.
3. **Deterministic build DAG.** Every build step is a deterministic node in a content-addressed DAG. If nothing meaningful changes, nothing rebuilds.
4. **Driver compilation.** Hot-swappable behavior modules for tpt-nova-drivers. Outputs: trusted native libraries, sandboxed bytecode, optional WASM (only if the runtime passes license policy), manifests, schema migrations, capability declarations, verification reports, rollback metadata.
5. **Compatibility repair.** Detect mismatches (schemas, driver versions, asset formats, shader backends, platform capabilities, domain extensions, Nova versions), select or generate a safe adapter, verify it, package it, and hot-swap at a frame boundary.
6. **Packaging.** `.nvpk` (Nova Pack) bundles. Runtime loading should be zero-copy where possible.
7. **Distributed compute.** Optional, delegated through tpt-tessera. Local builds always work offline.

## 6. Repository layout

```
tpt-vectis/
  Cargo.toml  README.md  DESIGN.md  LICENSE-MIT  LICENSE-APACHE  deny.toml  todo.md
  crates/
    tpt-vectis/          facade
    tpt-vectis-core/     shared types, IDs, errors, manifests, config
    tpt-vectis-dag/      deterministic build graph and scheduler
    tpt-vectis-cas/      content-addressed storage and cache
    tpt-vectis-pack/     Nova Pack writer/reader, zero-copy layout
    tpt-vectis-driver/   driver compilation, manifests, capability validation
    tpt-vectis-compat/   compatibility graph, adapter selection, repair planning
    tpt-vectis-license/  dependency and license policy enforcement
    tpt-vectis-cli/      command-line entrypoint (binary: vectis)
  optional later:
    tpt-vectis-watch/  tpt-vectis-nova/  tpt-vectis-tessera/
    tpt-vectis-eve/    tpt-vectis-shader/  tpt-vectis-studio/
```

## 7. Core data model

**Content address.** `ContentId([u8; 32])`. The MVP hash is SHA-256 (`sha2`, MIT OR Apache-2.0).
BLAKE3 is deferred: its license is CC0-1.0 OR Apache-2.0 with no MIT option, which fails
the policy (see todo.md, section 11).

**Build node.** Fields: id, kind, inputs (content ids), tool (name and version),
config hash, target, outputs, and a schema version. A node is deterministic,
cacheable, replayable, isolatable, and license-auditable.

**Node key.** Hash of a canonical, length-prefixed encoding of: input hashes (in order),
tool name and version, config hash, target, and domain schema version.

**Nova Pack.** Logical contents: manifest, schemas, assets, drivers, compatibility table,
signatures. Optional debug symbols. The binary layout is in section 7.3 below.

**Driver manifest (TOML):**

```toml
[driver]
id = "nova.physics.spring_joint"
version = "0.3.0"
component = "nova.physics.SpringJoint"
schema_version = "2"
execution = "sandbox"          # "sandbox" or "native"

[capabilities]
read = ["Transform", "RigidBody"]
write = ["SpringJoint"]
emit = ["PhysicsEvent"]
forbid = ["filesystem", "network", "process"]

[compatibility]
nova = ">=0.4.0,<0.6.0"
replaces = ["0.2.0", "0.2.1"]

[verification]
requires = ["finite_position", "finite_velocity", "bounded_energy"]
```

### 7.3 `.nvpk` binary layout (format version 1)

All integers are **little-endian**, explicitly.

```
offset 0   magic            [u8; 4] = "NVPK"
offset 4   format_version   u16 = 1
offset 6   flags            u16 = 0 (reserved)
offset 8   section_count    u32
offset 12  reserved         u32 = 0
offset 16  TOC              section_count x 56-byte entries:
             kind     u32
             reserved u32 = 0
             offset   u64   (8-byte aligned, absolute from file start)
             length   u64
             hash     [u8; 32]  SHA-256 of the section bytes
  ...      section bodies, each 8-byte aligned, zero padded
```

Section kinds: `1` Manifest, `2` Schemas, `3` Assets, `4` Drivers, `5` Compatibility,
`6` Signatures, `7` DebugSymbols (optional), `8` Patch (delta packs only).

Table body encoding (every section except Signatures uses it):
`u32 entry_count`, then per entry `u32 name_len, name bytes, u64 data_len, data bytes`.

**Root hash** = SHA-256 over the canonical encoding of `(kind, hash)` for every section
except Signatures. The signature (ed25519) covers the root hash. Signatures section body:
`[u8; 32] public key` then `[u8; 64] signature`.

**Patches.** A delta pack carries a Patch section (`base_root`, `target_root`, and the
list of section kinds it replaces) plus the changed sections. Applying it verifies the
base root first and the result root last.

### 7.4 Format versioning policy

- The version is the `format_version` field. Version 1 is the only one defined.
- Readers reject any version they do not implement, and a reader never guesses at a newer layout.
- A change that alters the meaning of an existing field, the header, or the TOC entry layout needs a new version.
- Adding a new section kind is allowed within a version only if old readers can ignore it. The current readers reject unknown kinds, so a new kind means a new version as well.
- Reserved fields must be zero. Readers reject non-zero reserved bytes, which keeps them available for future use.
- Each new version comes with a migration note and a test that reads the old version's bytes.

## 8. Compatibility system

`tpt-vectis-compat` keeps a graph:

- Nodes: schema versions, driver versions, asset format versions, Nova versions, domain extension versions, shader backends, platform profiles.
- Edges: requires, provides, replaces, migrates_to, adapts_to, conflicts_with, verified_for, shadow_tested_for.

### 8.2 Repair levels

- **Level 0, configuration repair.** Enable fallback backend, disable unsupported capability, change precision, select alternate shader path, remap binding. Immediate or next-frame. No code generation.
- **Level 1, adapter driver repair.** Old component calls new driver through an adapter; migration shim; emulated capability. Hot-swap at a frame boundary. Requires a preverified or newly verified adapter.
- **Level 2, driver recompile or regeneration.** AI-generated or symbolic patch, shader or driver retarget, schema migration code. Seconds, not a full rebuild. Requires sandbox testing and verification.
- **Level 3, engine or core patch.** Nova ABI change, scheduler contract change, renderer bug, core memory layout bug. Requires an engine rebuild or app update. This cannot honestly be fixed immediately in the general case, and the tool reports it as such.

## 9. Dynamic compatibility hotfix flow

1. Nova detects incompatibility and emits a structured fault.
2. Vectis receives the fault over local dev IPC.
3. Vectis checks the compatibility graph.
4. Vectis selects a known adapter or generates a candidate fix.
5. Vectis verifies schema, capabilities, and invariants.
6. Vectis builds a small hotfix pack.
7. Nova shadow-tests the driver or adapter.
8. Nova swaps it at a safe frame boundary.
9. Nova reports success or rolls back.

Fault example:

```json
{
  "kind": "driver_schema_mismatch",
  "component": "nova.physics.SpringJoint",
  "expected_schema": "2",
  "found_schema": "1",
  "driver": "nova.physics.spring_joint",
  "driver_version": "0.3.0",
  "nova_version": "0.4.1",
  "entity_sample": [1042, 1043, 1044],
  "trace_id": "trace_..."
}
```

Repair plan example:

```json
{
  "repair_level": 1,
  "action": "load_adapter_driver",
  "adapter": "nova.physics.spring_joint.v1_to_v2",
  "requires_migration": true,
  "verification": "passed",
  "rollback_to": "nova.physics.spring_joint@0.2.0"
}
```

## 10. Safety rules

Mandatory:

- No unverified driver enters the live world.
- No driver receives capabilities it did not declare.
- No schema migration runs without a reversible plan.
- No hot-swap occurs mid-system execution. All swaps happen at scheduler safepoints.
- Every hotfix has a rollback target.
- Every generated fix is content-addressed and logged.
- Production hotfixes are signed.
- AI-generated fixes run in shadow mode first.
- Native dynamic drivers are trusted-only unless isolated.

## 11. Driver execution strategy

`wasmtime` is not a core dependency: it is not MIT-compatible in the simple sense.

- **Phase 1, Nova Driver IR (NDR-IR).** Deterministic execution, capability checking, bounded loops, no filesystem, no network, no raw pointers, explicit component reads and writes, fuel/time budget, portable.
- **Phase 2, optional WASM.** Only through a runtime that passes the license policy, after audit. No Apache-only WASM runtime in the default build.
- **Phase 3, trusted native drivers.** Require signature, ABI version match, capability declaration, load-time validation, rollback metadata.

## 12. Domain extension model

Domain repos provide a Vectis domain manifest:

```toml
[domain]
name = "games"
crate = "tpt-nova-games"
version = "0.1.0"

[schemas]
components = "schemas/components.nova.json"
events = "schemas/events.nova.json"

[drivers]
dir = "drivers"

[assets]
importers = ["texture", "audio", "animation"]

[compatibility]
nova = ">=0.4.0,<0.6.0"
```

Vectis reads these manifests and builds accordingly, so the core stays domain-agnostic.

## 13. License policy

Project license: MIT OR Apache-2.0 (see todo.md; this supersedes the single-MIT wording in the original spec).

Accepted dependency licenses: MIT, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, BSL-1.0, Unicode-DFS-2016, Unicode-3.0.

Dual licenses are allowed when they can be satisfied under an acceptable option, for example `MIT OR Apache-2.0`.

Rejected: `Apache-2.0` alone, `Apache-2.0 WITH LLVM-exception`, and by default GPL, AGPL, LGPL, MPL, SSPL, BUSL, proprietary, and unknown. No exceptions in core.

CI checks direct, transitive, build, dev, and optional dependencies, generated vendored code, bundled binaries, and any redistributed shader or compiler toolchains.

## 14. CLI

Binary `vectis`, crate `tpt-vectis-cli`.

```
vectis init | build | watch | pack | verify | doctor | graph
vectis driver build | driver verify
vectis compat scan | compat repair
vectis license check
```

## 15. Local dev server (post-MVP: tpt-vectis-watch)

Responsibilities: watch sources, rebuild changed nodes, maintain local cache, receive
runtime fault reports, propose repairs, push hotfix packs, expose an inspection API.
Transport: Unix domain socket on Linux; named pipe or localhost TCP elsewhere. No cloud,
no accounts, no telemetry by default.

The MVP `vectis watch` polls modification times and rebuilds changed sources. It does
not use a file-notification crate, because `notify` is CC0-1.0, which is outside the
allow-list.

## 16. Distributed compute (tpt-tessera, post-MVP)

Local deterministic build first; distributed acceleration second. Distribute only nodes
that are deterministic, sandboxable, content-addressed, safe to retry, license-clean, and
free of private local state unless encrypted.

Never distribute signing, private-key operations, local project config mutation, or
non-deterministic AI steps without recorded seeds and models.

## 17. AI integration (post-MVP: tpt-vectis-eve)

AI is optional and assists rather than gates. **AI proposes. Vectis verifies. Nova only loads approved artifacts.**

## 18. MVP scope

1. Project manifest (`vectis.toml`, domain manifests).
2. Content-addressed DAG (hash inputs, schedule nodes, cache outputs, rebuild only changed nodes).
3. Nova Pack writer.
4. Driver manifest and validation.
5. Compatibility scanner.

Do not start with full AI repair or distributed compute.

## 19. Success criteria

- A Nova project builds reproducibly on Linux from a clean cache.
- Changing one asset rebuilds only the dependent graph nodes.
- A pack loads in tpt-nova without parsing-heavy import logic.
- A driver schema mismatch is detected before runtime.
- A known compatibility adapter can be packaged as a hotfix.
- Nova can shadow-test and hot-swap that adapter through tpt-nova-drivers.
- The default dependency graph passes the license policy.
- Games, simulation, and visualization domains use the same core pipeline.

## 20. Non-goals (v0.1)

Full visual editor; full Unreal/Unity importer replacement; arbitrary native hot patching;
mandatory cloud builds; mandatory AI generation; kernel-level driver replacement;
Proton-style compatibility; Apache-only runtime dependencies; domain-specific bloat in core.

## 21. Verdict

Nova runs real-time worlds. Nova drivers hot-swap behavior safely inside those worlds.
Vectis builds assets, drivers, schemas, packs, and compatibility repairs. Domain repos
define application-specific meaning.

The core innovation is this loop:

    runtime fault -> compatibility graph -> verified adapter/driver -> hotfix pack
    -> shadow test -> frame-safe hot swap

That is a development toolchain that repairs component compatibility without rebuilding
the whole application.
