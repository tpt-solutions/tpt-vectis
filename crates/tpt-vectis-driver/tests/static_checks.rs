// SPDX-License-Identifier: MIT OR Apache-2.0
//! Static source checks ignore comment lines but still catch real code.

use std::fs;

use tpt_vectis_driver::{build_driver, BuildContext, CheckStatus, DRIVER_MANIFEST};

const MANIFEST: &str = include_str!("fixtures/spring_joint.toml");

fn status_of(source: &str, check: &str) -> CheckStatus {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(DRIVER_MANIFEST), MANIFEST).unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), source).unwrap();
    let build = build_driver(dir.path(), &BuildContext::default()).unwrap();
    build
        .report
        .checks
        .iter()
        .find(|c| c.name == check)
        .unwrap_or_else(|| panic!("no check named {check}"))
        .status
}

#[test]
fn forbidden_words_in_comments_do_not_fail_the_build() {
    let source = "// This driver never uses std::net or unsafe blocks.\n/// std::process is not used.\npub fn f() {}\n";
    assert_eq!(status_of(source, "forbid_network"), CheckStatus::Passed);
    assert_eq!(status_of(source, "forbid_process"), CheckStatus::Passed);
}

#[test]
fn forbidden_code_is_still_caught() {
    let source = "use std::net::TcpStream;\npub fn f() {}\n";
    assert_eq!(status_of(source, "forbid_network"), CheckStatus::Failed);
}

#[test]
fn unsafe_code_is_still_caught_in_sandbox_drivers() {
    let source = "pub unsafe fn raw() {}\n";
    assert_eq!(status_of(source, "sandbox_no_unsafe"), CheckStatus::Failed);
}
