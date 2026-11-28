#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Reproducibility check: build and pack the example project twice, each time from a clean
# cache in a fresh copy, and require byte-identical packs.
#
# Usage: scripts/repro-check.sh            (uses target/debug/vectis)
#        VECTIS=/path/to/vectis scripts/repro-check.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VECTIS="${VECTIS:-$ROOT/target/debug/vectis}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

for run in 1 2; do
    proj="$WORK/project-$run"
    cp -r "$ROOT/examples/minimal" "$proj"
    rm -rf "$proj/.vectis"
    (cd "$proj" && "$VECTIS" build && "$VECTIS" pack --out "$WORK/pack-$run.nvpk")
done

cmp "$WORK/pack-1.nvpk" "$WORK/pack-2.nvpk"
echo "reproducible: both clean-cache builds produced the same pack"
echo "sha256 $(sha256sum "$WORK/pack-1.nvpk" | cut -d' ' -f1)"
