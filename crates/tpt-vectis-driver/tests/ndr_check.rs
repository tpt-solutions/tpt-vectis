// SPDX-License-Identifier: MIT OR Apache-2.0
//! The NDR-IR program in `ndr/program.json` is validated and checked against the manifest.

use std::fs;

use tpt_vectis_driver::{build_driver, BuildContext, CheckStatus, DRIVER_MANIFEST};

const MANIFEST: &str = include_str!("fixtures/spring_joint.toml");

fn driver_with_program(program: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(DRIVER_MANIFEST), MANIFEST).unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn step() {}\n").unwrap();
    fs::create_dir_all(dir.path().join("ndr")).unwrap();
    fs::write(dir.path().join("ndr/program.json"), program).unwrap();
    dir
}

fn ndr_status(dir: &tempfile::TempDir) -> (CheckStatus, String) {
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    let check = build
        .report
        .checks
        .iter()
        .find(|c| c.name == "ndr_program")
        .expect("ndr check present");
    (check.status, check.detail.clone())
}

const GOOD: &str = r#"{
  "name": "nova.physics.spring_joint",
  "reads": [{"component": "Transform", "field": "position"}],
  "writes": [{"component": "SpringJoint", "field": "rest_length"}],
  "emits": ["PhysicsEvent"],
  "fuel": 50,
  "ops": [
    {"op": "read", "dst": 0, "component": "Transform", "field": "position"},
    {"op": "const", "dst": 1, "value": 2.0},
    {"op": "mul", "dst": 2, "a": 0, "b": 1},
    {"op": "write", "component": "SpringJoint", "field": "rest_length", "src": 2},
    {"op": "emit", "event": "PhysicsEvent", "src": 2}
  ]
}"#;

#[test]
fn valid_program_within_declared_capabilities_passes() {
    let dir = driver_with_program(GOOD);
    let (status, detail) = ndr_status(&dir);
    assert_eq!(status, CheckStatus::Passed, "{detail}");
    assert!(detail.contains("static cost"));
}

#[test]
fn program_writing_an_undeclared_component_fails() {
    // Declare and write a field on a component the manifest does not grant. Validation passes
    // (the program is internally consistent), so the capability check is what refuses it.
    let text = GOOD.replace(
        "\"component\": \"SpringJoint\", \"field\": \"rest_length\"",
        "\"component\": \"Camera\", \"field\": \"fov\"",
    );
    let dir = driver_with_program(&text);
    let (status, detail) = ndr_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
    assert!(detail.contains("write Camera.fov"), "{detail}");
}

#[test]
fn undeclared_emit_is_reported_as_a_capability_failure() {
    let text = GOOD
        .replace(
            "\"emits\": [\"PhysicsEvent\"]",
            "\"emits\": [\"Explosion\"]",
        )
        .replace("\"event\": \"PhysicsEvent\"", "\"event\": \"Explosion\"");
    let dir = driver_with_program(&text);
    let (status, detail) = ndr_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
    assert!(detail.contains("emit Explosion"), "{detail}");
}

#[test]
fn malformed_program_fails_the_build_report() {
    let dir = driver_with_program("{ not json");
    let (status, _) = ndr_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
}

#[test]
fn unbounded_loop_fails_validation() {
    let text = GOOD.replace(
        "\"ops\": [",
        "\"ops\": [{\"op\": \"loop\", \"count\": 999999, \"body\": []},",
    );
    let dir = driver_with_program(&text);
    let (status, detail) = ndr_status(&dir);
    assert_eq!(status, CheckStatus::Failed);
    assert!(detail.contains("loop count"), "{detail}");
}
