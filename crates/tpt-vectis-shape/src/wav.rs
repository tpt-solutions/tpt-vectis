// SPDX-License-Identifier: MIT OR Apache-2.0
//! Peak normalization for 16-bit PCM WAV files.
//!
//! Only the sample data changes. Headers and chunk sizes are copied unchanged, so a normalized
//! file has exactly the same layout as its input.

use tpt_vectis_dag::{ImportError, Importer};

/// Scales a WAV so its loudest sample reaches `target_peak` of full scale.
#[derive(Debug, Clone)]
pub struct WavNormalizer {
    name: String,
    target_peak: f64,
}

impl WavNormalizer {
    /// `target_peak` is a fraction of full scale, in `(0, 1]`. For example `0.891` is about -1 dBFS.
    pub fn new(name: impl Into<String>, target_peak: f64) -> Self {
        assert!(
            target_peak > 0.0 && target_peak <= 1.0,
            "target peak must be in (0, 1]"
        );
        Self {
            name: name.into(),
            target_peak,
        }
    }

    /// Normalize a WAV file given as bytes. A silent file is returned unchanged.
    pub fn normalize(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let layout = locate(bytes)?;
        let mut out = bytes.to_vec();
        let samples = &mut out[layout.data_start..layout.data_start + layout.data_len];

        let peak = samples
            .chunks_exact(2)
            .map(|c| i32::from(i16::from_le_bytes([c[0], c[1]])).abs())
            .max()
            .unwrap_or(0);
        if peak == 0 {
            return Ok(bytes.to_vec());
        }

        let gain = self.target_peak * f64::from(i16::MAX) / f64::from(peak);
        for pair in samples.chunks_exact_mut(2) {
            let sample = f64::from(i16::from_le_bytes([pair[0], pair[1]]));
            let scaled = (sample * gain)
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX));
            pair.copy_from_slice(&(scaled as i16).to_le_bytes());
        }
        Ok(out)
    }
}

struct Layout {
    data_start: usize,
    data_len: usize,
}

/// Find the PCM data chunk and check the format is 16-bit PCM.
fn locate(bytes: &[u8]) -> Result<Layout, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12;
    let mut format_ok = false;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = pos + 8;
        let end = body
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .ok_or("chunk runs past the end of the file")?;
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err("fmt chunk too short".into());
                }
                let format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
                let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
                if format != 1 {
                    return Err(format!("format tag {format} is not PCM"));
                }
                if bits != 16 {
                    return Err(format!(
                        "{bits}-bit audio is not supported; only 16-bit PCM"
                    ));
                }
                format_ok = true;
            }
            b"data" => {
                if !format_ok {
                    return Err("data chunk appears before fmt".into());
                }
                return Ok(Layout {
                    data_start: body,
                    data_len: size - size % 2,
                });
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        pos = end + (size % 2);
    }
    Err("no data chunk".into())
}

impl Importer for WavNormalizer {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "wav"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        self.normalize(bytes).map_err(|reason| ImportError {
            path: path.to_owned(),
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(samples: &[i16], bits: u16) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn peak(bytes: &[u8]) -> i32 {
        let layout = locate(bytes).unwrap();
        bytes[layout.data_start..layout.data_start + layout.data_len]
            .chunks_exact(2)
            .map(|c| i32::from(i16::from_le_bytes([c[0], c[1]])).abs())
            .max()
            .unwrap()
    }

    #[test]
    fn peak_reaches_the_target_and_the_layout_is_unchanged() {
        let input = wav(&[100, -200, 50, 0], 16);
        let out = WavNormalizer::new("wav-norm", 0.5)
            .normalize(&input)
            .unwrap();
        assert_eq!(out.len(), input.len());
        assert_eq!(&out[..44], &input[..44], "header is untouched");
        let expected = (0.5 * f64::from(i16::MAX)).round() as i32;
        assert!(
            (peak(&out) - expected).abs() <= 1,
            "peak {} vs {expected}",
            peak(&out)
        );
    }

    #[test]
    fn silence_is_returned_unchanged() {
        let input = wav(&[0, 0, 0], 16);
        assert_eq!(
            WavNormalizer::new("n", 0.9).normalize(&input).unwrap(),
            input
        );
    }

    #[test]
    fn normalizing_twice_changes_nothing() {
        let n = WavNormalizer::new("n", 0.8);
        let once = n.normalize(&wav(&[1000, -3000, 2000], 16)).unwrap();
        assert_eq!(n.normalize(&once).unwrap(), once);
    }

    #[test]
    fn unsupported_inputs_are_refused() {
        let n = WavNormalizer::new("n", 0.9);
        assert!(n.normalize(&wav(&[1, 2], 8)).unwrap_err().contains("8-bit"));
        assert!(n.normalize(b"not audio at all").is_err());
        let mut truncated = wav(&[1, 2, 3, 4], 16);
        truncated.truncate(50);
        assert!(n.normalize(&truncated).is_err());
    }

    #[test]
    fn importer_wraps_errors_with_the_path() {
        let err = WavNormalizer::new("n", 0.9)
            .import("bad.wav", b"junk")
            .unwrap_err();
        assert_eq!(err.path, "bad.wav");
    }
}
