// SPDX-License-Identifier: MIT OR Apache-2.0
//! Animation baking: keyframes in, fixed-rate samples out.
//!
//! Input (`.anim`, JSON):
//! ```json
//! {
//!   "fps": 30,
//!   "channels": [
//!     {"node": "arm", "property": "translation",
//!      "keys": [{"t": 0.0, "v": [0, 0, 0]}, {"t": 1.0, "v": [1, 0, 0]}]}
//!   ]
//! }
//! ```
//! Output (JSON): the same channels, each with one sample per frame. Frame `k` is at time
//! `k / fps`, for `k` in `0..=floor(duration * fps)`. Values are linearly interpolated between
//! keys, and held constant before the first key and after the last.
//!
//! Rules: `fps` is positive and finite. Each channel has at least one key. Key times are finite
//! and strictly increasing. Every key in a channel has the same number of values, and every value
//! is finite. Duration is the latest key time over all channels.

use serde::{Deserialize, Serialize};
use tpt_vectis_dag::{ImportError, Importer};

#[derive(Deserialize)]
struct Input {
    fps: f64,
    channels: Vec<InChannel>,
}

#[derive(Deserialize)]
struct InChannel {
    node: String,
    property: String,
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    t: f64,
    v: Vec<f64>,
}

#[derive(Serialize)]
struct Output {
    fps: f64,
    frames: usize,
    channels: Vec<OutChannel>,
}

#[derive(Serialize)]
struct OutChannel {
    node: String,
    property: String,
    samples: Vec<Vec<f64>>,
}

/// Bake keyframed animation into fixed-rate samples.
#[derive(Debug, Clone)]
pub struct AnimBaker {
    name: String,
}

impl AnimBaker {
    /// `name` is the importer id, for example `anim-bake`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// Bake one `.anim` document.
    pub fn bake(&self, text: &str) -> Result<String, String> {
        let input: Input =
            serde_json::from_str(text).map_err(|e| format!("invalid animation: {e}"))?;
        if !(input.fps.is_finite() && input.fps > 0.0) {
            return Err("fps must be a positive, finite number".into());
        }
        if input.channels.is_empty() {
            return Err("animation has no channels".into());
        }

        let mut duration = 0.0f64;
        for ch in &input.channels {
            let label = format!("{}/{}", ch.node, ch.property);
            if ch.keys.is_empty() {
                return Err(format!("channel {label} has no keys"));
            }
            let width = ch.keys[0].v.len();
            let mut prev: Option<f64> = None;
            for key in &ch.keys {
                if !key.t.is_finite() {
                    return Err(format!("channel {label} has a non-finite key time"));
                }
                if let Some(p) = prev {
                    if key.t <= p {
                        return Err(format!("channel {label}: key times must strictly increase"));
                    }
                }
                if key.v.len() != width || width == 0 {
                    return Err(format!(
                        "channel {label}: every key needs the same non-zero number of values"
                    ));
                }
                if key.v.iter().any(|v| !v.is_finite()) {
                    return Err(format!("channel {label} has a non-finite value"));
                }
                prev = Some(key.t);
            }
            duration = duration.max(prev.expect("keys is non-empty"));
        }

        let frames = (duration * input.fps).floor() as usize + 1;
        let channels = input
            .channels
            .iter()
            .map(|ch| OutChannel {
                node: ch.node.clone(),
                property: ch.property.clone(),
                samples: (0..frames)
                    .map(|k| sample(&ch.keys, k as f64 / input.fps))
                    .collect(),
            })
            .collect();
        let out = Output {
            fps: input.fps,
            frames,
            channels,
        };
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())
    }
}

/// Linear interpolation at time `t`, held at the ends.
fn sample(keys: &[Key], t: f64) -> Vec<f64> {
    if t <= keys[0].t {
        return keys[0].v.clone();
    }
    let last = keys.last().expect("non-empty");
    if t >= last.t {
        return last.v.clone();
    }
    let i = keys.partition_point(|k| k.t <= t) - 1;
    let (a, b) = (&keys[i], &keys[i + 1]);
    let alpha = (t - a.t) / (b.t - a.t);
    a.v.iter()
        .zip(&b.v)
        .map(|(x, y)| x + (y - x) * alpha)
        .collect()
}

impl Importer for AnimBaker {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "anim"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        let fail = |reason: String| ImportError {
            path: path.to_owned(),
            reason,
        };
        let text =
            std::str::from_utf8(bytes).map_err(|_| fail("animation must be UTF-8".into()))?;
        self.bake(text).map(String::into_bytes).map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARM: &str = r#"{
      "fps": 4,
      "channels": [
        {"node": "arm", "property": "translation",
         "keys": [{"t": 0.0, "v": [0, 0, 0]}, {"t": 1.0, "v": [1, 2, 0]}]}
      ]
    }"#;

    fn baked(text: &str) -> serde_json::Value {
        serde_json::from_str(&AnimBaker::new("anim-bake").bake(text).unwrap()).unwrap()
    }

    #[test]
    fn samples_are_linear_and_at_the_fixed_rate() {
        let out = baked(ARM);
        assert_eq!(out["frames"], 5, "t = 0, 0.25, 0.5, 0.75, 1.0");
        let samples = out["channels"][0]["samples"].as_array().unwrap();
        assert_eq!(samples[0], serde_json::json!([0.0, 0.0, 0.0]));
        assert_eq!(samples[2], serde_json::json!([0.5, 1.0, 0.0]));
        assert_eq!(samples[4], serde_json::json!([1.0, 2.0, 0.0]));
    }

    #[test]
    fn values_are_held_outside_the_key_range() {
        let text = r#"{"fps": 2, "channels": [{"node": "n", "property": "p",
            "keys": [{"t": 1.0, "v": [5]}, {"t": 2.0, "v": [7]}]}]}"#;
        let out = baked(text);
        let samples = out["channels"][0]["samples"].as_array().unwrap();
        assert_eq!(samples[0], serde_json::json!([5.0]), "before the first key");
        assert_eq!(
            samples.last().unwrap(),
            &serde_json::json!([7.0]),
            "at the last key"
        );
    }

    #[test]
    fn baking_is_deterministic() {
        let a = AnimBaker::new("a").bake(ARM).unwrap();
        let b = AnimBaker::new("a").bake(ARM).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn malformed_animations_are_refused() {
        let baker = AnimBaker::new("a");
        let unordered = r#"{"fps": 1, "channels": [{"node": "n", "property": "p",
            "keys": [{"t": 1.0, "v": [0]}, {"t": 0.5, "v": [0]}]}]}"#;
        assert!(baker
            .bake(unordered)
            .unwrap_err()
            .contains("strictly increase"));
        let ragged = r#"{"fps": 1, "channels": [{"node": "n", "property": "p",
            "keys": [{"t": 0.0, "v": [0]}, {"t": 1.0, "v": [0, 1]}]}]}"#;
        assert!(baker
            .bake(ragged)
            .unwrap_err()
            .contains("same non-zero number"));
        assert!(baker
            .bake(&ARM.replace("\"fps\": 4", "\"fps\": 0"))
            .unwrap_err()
            .contains("fps"));
    }

    #[test]
    fn importer_accepts_anim_only() {
        let imp = AnimBaker::new("anim-bake");
        assert!(imp.accepts("anim"));
        assert!(!imp.accepts("json"));
        assert!(imp.import("walk.anim", ARM.as_bytes()).is_ok());
    }
}
