# Contributing to tpt-vectis

Contributions are accepted through GitHub issues only. Please open an issue to report
a bug, request a feature, or propose a change. Pull requests are not accepted.

## Before you open an issue

- Read [DESIGN.md](DESIGN.md) and [todo.md](todo.md). Scope is MVP-first.
- Keep the core domain-agnostic. Do not add game, sim, or viz concepts to core crates.
- Proposed new crates must be named `tpt-vectis-*` and carry `license.workspace = true`.

## Dependency policy

- No Apache-only dependencies. Dual licenses are fine when one option is MIT, BSD, ISC, Zlib, BSL-1.0, or Unicode.
- Adding a dependency requires checking its license and updating the table in DESIGN.md if the choice is architectural.
- No `notify` (CC0-1.0 is not on the allow-list). The watcher polls modification times.

## Determinism

Build outputs must be byte-identical across clean-cache rebuilds. Tests in
`tpt-vectis-dag` and `tpt-vectis-pack` guard this. Do not introduce timestamps,
absolute paths, or HashMap iteration order into hashed data.

## Contribution licensing

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual
licensed under MIT OR Apache-2.0, without any additional terms or conditions.
