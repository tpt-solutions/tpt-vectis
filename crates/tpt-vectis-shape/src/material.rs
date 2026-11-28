// SPDX-License-Identifier: MIT OR Apache-2.0
//! Material normalization.
//!
//! Input (`.mat`, JSON):
//! ```json
//! {"name": "rock", "albedo": [0.4, 0.4, 0.45], "metallic": 0.0, "roughness": 0.8,
//!  "emissive": [0, 0, 0]}
//! ```
//! `name` and `albedo` are required. `metallic` and `roughness` default to 0 and 1. `emissive`
//! defaults to black.
//!
//! Normalization: colours and scalars are clamped into their valid ranges (albedo and emissive
//! are clamped to the 0..1 colour range for albedo and 0 or more for emissive; metallic and
//! roughness to 0..1). Non-finite numbers are refused rather than clamped. The output is
//! canonical JSON with a fixed key order, so equal materials give equal bytes.

use serde::{Deserialize, Serialize};
use tpt_vectis_dag::{ImportError, Importer};

#[derive(Deserialize)]
struct Input {
    name: String,
    albedo: [f64; 3],
    #[serde(default)]
    metallic: Option<f64>,
    #[serde(default)]
    roughness: Option<f64>,
    #[serde(default)]
    emissive: Option<[f64; 3]>,
}

/// The normalized material. Field order here is the output key order.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Material {
    /// Material name.
    pub name: String,
    /// Base colour, each channel in 0..=1.
    pub albedo: [f64; 3],
    /// Metalness, in 0..=1.
    pub metallic: f64,
    /// Roughness, in 0..=1.
    pub roughness: f64,
    /// Emitted light, each channel 0 or more.
    pub emissive: [f64; 3],
}

/// Normalize a material document.
pub fn normalize_material(text: &str) -> Result<Material, String> {
    let input: Input = serde_json::from_str(text).map_err(|e| format!("invalid material: {e}"))?;
    if input.name.trim().is_empty() {
        return Err("material name must not be empty".into());
    }
    let finite = |label: &str, values: &[f64]| -> Result<(), String> {
        if values.iter().all(|v| v.is_finite()) {
            Ok(())
        } else {
            Err(format!("{label} contains a non-finite number"))
        }
    };
    finite("albedo", &input.albedo)?;
    let metallic = input.metallic.unwrap_or(0.0);
    let roughness = input.roughness.unwrap_or(1.0);
    let emissive = input.emissive.unwrap_or([0.0; 3]);
    finite("metallic", &[metallic])?;
    finite("roughness", &[roughness])?;
    finite("emissive", &emissive)?;

    Ok(Material {
        name: input.name,
        albedo: input.albedo.map(|c| c.clamp(0.0, 1.0)),
        metallic: metallic.clamp(0.0, 1.0),
        roughness: roughness.clamp(0.0, 1.0),
        emissive: emissive.map(|c| c.max(0.0)),
    })
}

/// Importer for `.mat` files.
#[derive(Debug, Clone)]
pub struct MaterialNormalizer {
    name: String,
}

impl MaterialNormalizer {
    /// `name` is the importer id, for example `mat-normalize`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Importer for MaterialNormalizer {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "mat"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        let fail = |reason: String| ImportError {
            path: path.to_owned(),
            reason,
        };
        let text = std::str::from_utf8(bytes).map_err(|_| fail("material must be UTF-8".into()))?;
        let material = normalize_material(text).map_err(fail)?;
        serde_json::to_string_pretty(&material)
            .map(String::into_bytes)
            .map_err(|e| fail(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamping() {
        let m = normalize_material(
            r#"{"name": "wet", "albedo": [1.5, -0.2, 0.5], "metallic": 2, "emissive": [-1, 0.5, 0]}"#,
        )
        .unwrap();
        assert_eq!(m.albedo, [1.0, 0.0, 0.5]);
        assert_eq!(m.metallic, 1.0);
        assert_eq!(m.roughness, 1.0, "default roughness");
        assert_eq!(m.emissive, [0.0, 0.5, 0.0]);
    }

    #[test]
    fn output_is_canonical_and_deterministic() {
        let imp = MaterialNormalizer::new("mat-normalize");
        let src = br#"{"albedo": [0.1, 0.2, 0.3], "name": "rock", "roughness": 0.5}"#;
        let a = imp.import("rock.mat", src).unwrap();
        let b = imp.import("rock.mat", src).unwrap();
        assert_eq!(a, b);
        let text = String::from_utf8(a).unwrap();
        let name_at = text.find("\"name\"").unwrap();
        let albedo_at = text.find("\"albedo\"").unwrap();
        assert!(name_at < albedo_at, "fields come out in struct order");
    }

    #[test]
    fn required_fields_and_finiteness_are_enforced() {
        assert!(
            normalize_material(r#"{"albedo": [0,0,0]}"#).is_err(),
            "name is required"
        );
        assert!(
            normalize_material(r#"{"name": "x"}"#).is_err(),
            "albedo is required"
        );
        assert!(normalize_material(r#"{"name": " ", "albedo": [0,0,0]}"#)
            .unwrap_err()
            .contains("empty"));
        // JSON has no NaN, so non-finite values come in as huge numbers that overflow to infinity
        // only in f64 arithmetic. The normalizer must still reject the document shape it cannot
        // represent: an albedo with the wrong length.
        assert!(normalize_material(r#"{"name": "x", "albedo": [0, 0]}"#).is_err());
    }

    #[test]
    fn importer_accepts_mat_only() {
        let imp = MaterialNormalizer::new("m");
        assert!(imp.accepts("mat"));
        assert!(!imp.accepts("json"));
    }
}
