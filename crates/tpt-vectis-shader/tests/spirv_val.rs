// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs Khronos's `spirv-val` on every sample program.
//!
//! `spirv-val` is the reference SPIR-V validator (from the Vulkan SDK). It is not a dependency.
//! The test needs the binary, found through the `VECTIS_SPIRV_VAL` environment variable, so it is
//! ignored by default:
//!
//!     VECTIS_SPIRV_VAL=C:\path\to\spirv-val.exe cargo test -p tpt-vectis-shader -- --ignored

use std::path::PathBuf;
use std::process::Command;

use tpt_vectis_shader::{compile, examples, spirv_bytes};

fn validator() -> PathBuf {
    PathBuf::from(
        std::env::var("VECTIS_SPIRV_VAL").expect("set VECTIS_SPIRV_VAL to the spirv-val binary"),
    )
}

#[test]
#[ignore = "needs VECTIS_SPIRV_VAL pointing at spirv-val"]
fn every_sample_passes_spirv_val_for_vulkan_1_1() {
    let tool = validator();
    let dir = tempfile::tempdir().unwrap();
    for (name, source) in examples::ALL {
        let words = compile(source).unwrap_or_else(|e| panic!("{name}: {e}"));
        let path = dir.path().join(format!("{name}.spv"));
        std::fs::write(&path, spirv_bytes(&words)).unwrap();
        let out = Command::new(&tool)
            .args(["--target-env", "vulkan1.1"])
            .arg(&path)
            .output()
            .expect("run spirv-val");
        assert!(
            out.status.success(),
            "spirv-val rejected {name}:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
