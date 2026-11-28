// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asset shaping (DESIGN.md section 5.2): turn raw inputs into runtime-ready forms.
//!
//! Every shaper is deterministic: the same bytes in give the same bytes out. The importers
//! implement [`tpt_vectis_dag::Importer`], so they plug into the build graph and cache like any
//! other importer.
//!
//! Provided:
//! * OBJ mesh cleanup (merge duplicate vertices, drop degenerate triangles) and an optional
//!   vertex-clustering LOD. Only positions and faces are kept. Normals and UVs are not supported.
//! * Collision bounds (axis-aligned box) and convex hulls.
//! * WAV peak normalization for 16-bit PCM.
//! * BC1 (DXT1) texture compression of a documented raw RGBA format ([`texture`]).
//! * Animation baking: keyframes sampled at a fixed rate ([`anim`]).
//! * Spatial grid partitioning, for scene partitioning and spatial indexes.
//!
//! * Material normalization of a small JSON material format ([`material`]).
//!
//! Not provided: general texture formats (PNG and the like) and animation authoring tools.

pub mod anim;
pub mod hull;
pub mod material;
pub mod mesh;
pub mod spatial;
pub mod texture;
pub mod wav;

pub use anim::AnimBaker;
pub use hull::convex_hull;
pub use material::MaterialNormalizer;
pub use mesh::{
    cleanup, cluster_lod, collision_bounds, parse_obj, write_obj, Aabb, Mesh, ObjShaper,
};
pub use spatial::{grid_partition, CellIndex};
pub use texture::Bc1Compressor;
pub use wav::WavNormalizer;
