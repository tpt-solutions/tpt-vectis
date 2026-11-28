// SPDX-License-Identifier: MIT OR Apache-2.0
//! `execution = "wasm"` drivers: the module is loaded through the sandbox during the build.

use std::fs;

use tpt_vectis_driver::{build_driver, BuildContext, CheckStatus, DRIVER_MANIFEST};

const MANIFEST: &str = include_str!("fixtures/spring_joint.toml");

fn wasm_driver(module_wat: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = MANIFEST.replace("execution = \"sandbox\"", "execution = \"wasm\"");
    fs::write(dir.path().join(DRIVER_MANIFEST), manifest).unwrap();
    fs::create_dir_all(dir.path().join("wasm")).unwrap();
    let bytes = wat::parse_str(module_wat).unwrap();
    fs::write(dir.path().join("wasm/driver.wasm"), bytes).unwrap();
    dir
}

fn wasm_status(dir: &tempfile::TempDir) -> (CheckStatus, String) {
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    let check = build
        .report
        .checks
        .iter()
        .find(|c| c.name == "wasm_module")
        .expect("wasm check present");
    (check.status, check.detail.clone())
}

const STEP: &str = r#"(module
    (func (export "step") (param f32) (result f32)
        local.get 0
        f32.const 0.5
        f32.mul))"#;

#[test]
fn a_well_formed_module_passes_and_is_in_the_artifact() {
    let dir = wasm_driver(STEP);
    let (status, detail) = wasm_status(&dir);
    assert_eq!(status, CheckStatus::Passed, "{detail}");
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    assert!(
        build.artifact.windows(4).any(|w| w == b"\0asm"),
        "module bytes are part of the artifact"
    );
}

#[test]
fn an_imported_host_function_fails_the_build() {
    let dir = wasm_driver(
        r#"(module
            (import "env" "clock" (func (result i64)))
            (func (export "step") (param f32) (result f32) local.get 0))"#,
    );
    let (status, detail) = wasm_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
    assert!(detail.contains("env"), "{detail}");
}

#[test]
fn a_missing_module_fails_the_build() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = MANIFEST.replace("execution = \"sandbox\"", "execution = \"wasm\"");
    fs::write(dir.path().join(DRIVER_MANIFEST), manifest).unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    let check = build
        .report
        .checks
        .iter()
        .find(|c| c.name == "wasm_module")
        .unwrap();
    assert_eq!(check.status, CheckStatus::Failed);
    assert!(check.detail.contains("missing"), "{}", check.detail);
}

#[test]
fn a_runaway_step_fails_on_fuel() {
    let dir = wasm_driver(
        r#"(module
            (func (export "step") (param f32) (result f32)
                (loop $l (br $l))
                local.get 0))"#,
    );
    let (status, detail) = wasm_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
    assert!(detail.contains("fuel"), "{detail}");
}

#[test]
fn sandbox_only_checks_do_not_apply_to_wasm() {
    let dir = wasm_driver(STEP);
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    assert!(!build
        .report
        .checks
        .iter()
        .any(|c| c.name == "sandbox_no_unsafe"));
}
