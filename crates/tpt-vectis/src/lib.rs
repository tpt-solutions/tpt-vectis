// SPDX-License-Identifier: MIT OR Apache-2.0
//! Facade crate for tpt-vectis. Re-exports the MVP library crates under short module names.
//!
//! The `vectis` command-line tool lives in `tpt-vectis-cli`.

pub use tpt_vectis_cas as cas;
pub use tpt_vectis_compat as compat;
pub use tpt_vectis_core as core;
pub use tpt_vectis_dag as dag;
pub use tpt_vectis_driver as driver;
pub use tpt_vectis_eve as eve;
pub use tpt_vectis_license as license;
pub use tpt_vectis_ndr as ndr;
pub use tpt_vectis_nova as nova;
pub use tpt_vectis_pack as pack;
pub use tpt_vectis_shader as shader;
pub use tpt_vectis_shape as shape;
pub use tpt_vectis_tessera as tessera;
pub use tpt_vectis_wasm as wasm;
pub use tpt_vectis_watch as watch;
