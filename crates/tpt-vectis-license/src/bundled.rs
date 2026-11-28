// SPDX-License-Identifier: MIT OR Apache-2.0
//! Checks for code and binaries that are not visible to `cargo metadata`:
//! bundled binaries, vendored directories, and redistributed toolchains.

use std::fs;
use std::path::{Path, PathBuf};

use crate::check::DepScope;
use crate::check::Violation;
use crate::policy::{LicensePolicy, Redistributed};
use crate::LicenseError;

/// Extensions treated as binaries that must carry a license record.
pub const BINARY_EXTENSIONS: &[&str] = &["dll", "so", "dylib", "exe", "a", "lib", "o", "wasm"];

/// Suffix of the sidecar file that records a binary's license, for example `libfoo.so.license`.
pub const SIDECAR_SUFFIX: &str = ".license";

/// Scan `root` for bundled binaries and vendored directories.
///
/// * A binary needs a sidecar `<file>.license` whose first line is an allowed SPDX expression.
/// * Each directory named `vendor` must hold one subdirectory per package, and each of those
///   must contain a file whose name starts with `LICENSE` or `COPYING`.
pub fn scan_bundled(root: &Path, policy: &LicensePolicy) -> Result<Vec<Violation>, LicenseError> {
    let mut violations = Vec::new();
    walk(root, policy, &mut violations)?;
    violations.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(violations)
}

fn walk(dir: &Path, policy: &LicensePolicy, out: &mut Vec<Violation>) -> Result<(), LicenseError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_dir() {
            if name == "target" || name == ".git" {
                continue;
            }
            if name == "vendor" {
                check_vendor(&path, out)?;
            }
            walk(&path, policy, out)?;
        } else if is_binary(&path) {
            check_binary(&path, policy, out)?;
        }
    }
    Ok(())
}

fn is_binary(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| BINARY_EXTENSIONS.contains(&e.as_str()))
}

fn check_binary(
    path: &Path,
    policy: &LicensePolicy,
    out: &mut Vec<Violation>,
) -> Result<(), LicenseError> {
    let name = path.display().to_string();
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(SIDECAR_SUFFIX);
    let sidecar = PathBuf::from(sidecar);
    let (license, reason) = if sidecar.is_file() {
        let text = fs::read_to_string(&sidecar)?;
        let line = text.lines().next().unwrap_or("").trim().to_owned();
        match policy.check_str(&line) {
            Ok(true) => return Ok(()),
            Ok(false) => (line, "bundled binary license is not allowed".to_owned()),
            Err(e) => (
                line,
                format!("bundled binary license is not a valid SPDX expression: {e}"),
            ),
        }
    } else {
        (
            "<none>".to_owned(),
            "bundled binary has no license record (write `<file>.license`)".to_owned(),
        )
    };
    out.push(Violation {
        name,
        version: "bundled".into(),
        scope: DepScope::Direct,
        license,
        reason,
    });
    Ok(())
}

fn check_vendor(vendor: &Path, out: &mut Vec<Violation>) -> Result<(), LicenseError> {
    for entry in fs::read_dir(vendor)? {
        let pkg = entry?.path();
        if !pkg.is_dir() {
            continue;
        }
        let has_license = fs::read_dir(&pkg)?.any(|e| {
            e.ok()
                .map(|e| e.file_name().to_string_lossy().to_ascii_uppercase())
                .is_some_and(|n| n.starts_with("LICENSE") || n.starts_with("COPYING"))
        });
        if !has_license {
            out.push(Violation {
                name: pkg.display().to_string(),
                version: "vendored".into(),
                scope: DepScope::Direct,
                license: "<none>".into(),
                reason: "vendored code has no LICENSE or COPYING file".into(),
            });
        }
    }
    Ok(())
}

/// Check redistributed components listed in the policy file.
pub fn check_redistributed(policy: &LicensePolicy, items: &[Redistributed]) -> Vec<Violation> {
    items
        .iter()
        .filter_map(|item| match policy.check_str(&item.license) {
            Ok(true) => None,
            Ok(false) => Some(Violation {
                name: item.name.clone(),
                version: "redistributed".into(),
                scope: DepScope::Direct,
                license: item.license.clone(),
                reason: "redistributed component license is not allowed".into(),
            }),
            Err(e) => Some(Violation {
                name: item.name.clone(),
                version: "redistributed".into(),
                scope: DepScope::Direct,
                license: item.license.clone(),
                reason: format!("invalid SPDX expression: {e}"),
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binaries_need_an_allowed_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let policy = LicensePolicy::default();
        fs::write(dir.path().join("ok.so"), b"x").unwrap();
        fs::write(dir.path().join("ok.so.license"), "MIT OR Apache-2.0\n").unwrap();
        fs::write(dir.path().join("bare.dll"), b"x").unwrap();
        fs::write(dir.path().join("gpl.exe"), b"x").unwrap();
        fs::write(dir.path().join("gpl.exe.license"), "GPL-3.0-only\n").unwrap();

        let v = scan_bundled(dir.path(), &policy).unwrap();
        let names: Vec<String> = v.iter().map(|x| x.name.clone()).collect();
        assert_eq!(v.len(), 2, "{names:?}");
        assert!(v
            .iter()
            .any(|x| x.name.ends_with("bare.dll") && x.license == "<none>"));
        assert!(v
            .iter()
            .any(|x| x.name.ends_with("gpl.exe") && x.license == "GPL-3.0-only"));
    }

    #[test]
    fn vendored_code_needs_license_file() {
        let dir = tempfile::tempdir().unwrap();
        let policy = LicensePolicy::default();
        let good = dir.path().join("vendor/good");
        let bad = dir.path().join("vendor/bad");
        fs::create_dir_all(&good).unwrap();
        fs::create_dir_all(&bad).unwrap();
        fs::write(good.join("LICENSE-MIT"), "MIT").unwrap();
        fs::write(bad.join("lib.c"), "int x;").unwrap();

        let v = scan_bundled(dir.path(), &policy).unwrap();
        assert_eq!(v.len(), 1);
        assert!(v[0].name.ends_with("bad"));
        assert_eq!(v[0].version, "vendored");
    }

    #[test]
    fn redistributed_toolchains_are_checked() {
        let policy = LicensePolicy::default();
        let items = vec![
            Redistributed {
                name: "shader-compiler".into(),
                license: "MIT OR Apache-2.0".into(),
            },
            Redistributed {
                name: "closed-tool".into(),
                license: "proprietary".into(),
            },
        ];
        let v = check_redistributed(&policy, &items);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "closed-tool");
    }
}
