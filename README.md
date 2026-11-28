# tpt-vectis

tpt-vectis is the development-time factory for the Nova ecosystem. It imports and
shapes assets, compiles drivers, packs `.nvpk` bundles, scans for compatibility
faults, and proposes verified repairs. tpt-nova runs worlds; tpt-vectis builds,
validates, packages, and repairs them.

Status: MVP complete, plus hotfix packs and the local IPC daemon. Not started: nova,
tessera, eve, shader, studio, and NDR-IR. See [todo.md](todo.md). Design: [DESIGN.md](DESIGN.md).

## Crates

| Crate | Purpose |
|---|---|
| `tpt-vectis` | Facade crate re-exporting the MVP crates |
| `tpt-vectis-core` | IDs, errors, `vectis.toml`, domain manifests, version ranges |
| `tpt-vectis-cas` | SHA-256 content addressing, atomic CAS store, build cache |
| `tpt-vectis-dag` | Deterministic build graph, cycle detection, parallel scheduler, importers |
| `tpt-vectis-pack` | `.nvpk` writer/reader, zero-copy mmap, streaming, signing, patches |
| `tpt-vectis-driver` | Driver manifests, capability checks, driver build, verification reports |
| `tpt-vectis-compat` | Compatibility graph, scanner, fault and repair-plan types, repair planner, hotfix packs |
| `tpt-vectis-license` | SPDX expression evaluation, license policy, `cargo metadata` checks |
| `tpt-vectis-watch` | Localhost IPC: receives runtime faults and returns repair plans (loopback only); file-watch poller |
| `tpt-vectis-ndr` | NDR-IR: bounded, capability-checked driver language with a validator, interpreter, and text compiler |
| `tpt-vectis-shape` | Asset shaping: OBJ cleanup and LODs, convex hulls, BC1 textures, animation baking, WAV normalization, grid partitioning |
| `tpt-vectis-wasm` | Sandboxed WebAssembly drivers (wasmi): no imports, fuel metered |
| `tpt-vectis-shader` | VSL: a small compute language compiled to SPIR-V, with a CPU reference interpreter. No dependencies |
| `tpt-vectis-gpu` | Runs VSL shaders on a Vulkan device (ash). GPU tests are `#[ignore]`: `cargo test -p tpt-vectis-gpu -- --ignored` |
| `tpt-vectis-nova` | Nova integration: component schemas and the compatibility world model |
| `tpt-vectis-tessera` | Distributed-compute rules: remote eligibility and result verification (no transport) |
| `tpt-vectis-eve` | AI-assisted repair records: provenance and shadow-test admission (no model calls) |
| `tpt-vectis-cli` | The `vectis` binary |

## Naming rule

Every crate in this workspace starts with `tpt-vectis-`. The only exception is the
root facade crate, `tpt-vectis`.

## Quick start

```sh
cargo build --workspace
cargo test --workspace
cargo run -p tpt-vectis-cli -- init
cargo run -p tpt-vectis-cli -- build
cargo run -p tpt-vectis-cli -- pack --out dist/world.nvpk
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Dependencies must be satisfiable under the allow-list in [deny.toml](deny.toml).
Apache-only dependencies are rejected.

## Contributing

Bug reports and feature requests are welcome as GitHub issues. Pull requests are not accepted. See [CONTRIBUTING.md](CONTRIBUTING.md).

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual
licensed as above, without any additional terms or conditions.
