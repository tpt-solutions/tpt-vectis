// SPDX-License-Identifier: MIT OR Apache-2.0
//! Example sandboxed driver. It has no forbidden effects and no unsafe code.

pub fn step(x: f32, dt: f32) -> f32 {
    x + dt * 0.5
}
