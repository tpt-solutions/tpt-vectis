// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sample VSL programs. They cover the language features and are used by the tests in this crate,
//! by the external `spirv-val` check (`tests/spirv_val.rs`), and by the GPU tests.

/// Guarded element-wise doubling.
pub const DOUBLE: &str = "buffer data: f32[];
buffer out: f32[];
workgroup 1;
fn main(id: u32) {
    if id < len(data) {
        out[id] = data[id] * 2.0;
    }
}";

/// Prefix sums by a bounded loop.
pub const LOOPS: &str = "buffer data: f32[];
buffer out: f32[];
workgroup 1;
fn main(id: u32) {
    let acc = 0.0;
    for k in 0..id {
        acc = acc + data[k];
    }
    out[id] = acc;
}";

/// Integer arithmetic with an if/else.
pub const INTEGER_BRANCH: &str = "buffer out: u32[];
workgroup 1;
fn main(id: u32) {
    let v = id * 3 + 1;
    if v > 20 {
        out[id] = v;
    } else {
        out[id] = 0;
    }
}";

/// Nested loops with a branch inside the inner loop.
pub const NESTED: &str = "buffer out: u32[];
workgroup 1;
fn main(id: u32) {
    let count = 0;
    for j in 0..id {
        if j - (j / 2) * 2 == 0 {
            count = count + 1;
        }
    }
    out[id] = count;
}";

/// Float expressions, unary minus and not, and compound conditions.
pub const FLOATS: &str = "buffer data: f32[];
buffer out: f32[];
workgroup 1;
fn main(id: u32) {
    let x = data[id];
    if !(x < 2.0) && x <= 10.0 {
        out[id] = 1.0 + 2.0 * x - -x / 2.0;
    } else {
        out[id] = 0.0 - x;
    }
}";

/// The length of a buffer.
pub const LENGTH: &str = "buffer data: u32[];
buffer out: u32[];
workgroup 1;
fn main(id: u32) {
    out[id] = len(data) + id;
}";

/// Every sample, with a name for reports.
pub const ALL: &[(&str, &str)] = &[
    ("double", DOUBLE),
    ("loops", LOOPS),
    ("integer_branch", INTEGER_BRANCH),
    ("nested", NESTED),
    ("floats", FLOATS),
    ("length", LENGTH),
];
