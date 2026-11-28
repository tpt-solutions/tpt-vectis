// SPDX-License-Identifier: MIT OR Apache-2.0
//! VSL, the Vectis Shader Language (DESIGN.md sections 5.2 and 13).
//!
//! Vectis compiles its own shaders. The language is a small compute subset (see [`parse`] for
//! the grammar), compiled straight to SPIR-V words by [`compile`]. The crate has no dependencies,
//! so its license is our own, and it adds nothing to the dependency policy.
//!
//! [`interp::run_compute`] runs the emitted SPIR-V on the CPU. The tests use it to check what the
//! generated code computes. It is also a fallback for machines without a GPU.
//!
//! Scope: scalar `f32` and `u32`, `bool` conditions, storage buffers of `f32` or `u32`, `let`,
//! assignment, `if`/`else`, bounded `for`, `len`, and the invocation index. There are no
//! functions, no structs, no workgroup memory, and no images. Those are the next steps if
//! shaders need them.
//!
//! Limitations of the output: it is SPIR-V 1.3 for GLCompute, and no external validator
//! (spirv-val) was available for testing here. The reference interpreter is the check that the
//! code computes what the source says. Running the module on a GPU is not yet verified.

use std::fmt;

pub mod codegen;
pub mod examples;
pub mod interp;
pub mod parse;
pub mod validate;

pub use interp::{run_compute, Data, InterpError};
pub use parse::{parse, Program};
pub use validate::{validate, ValidationError};

/// A compile error, with the 1-based line it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderError {
    /// 1-based source line.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl ShaderError {
    /// Build an error for `line`.
    pub fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ShaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ShaderError {}

/// Compile VSL source to SPIR-V words.
pub fn compile(source: &str) -> Result<Vec<u32>, ShaderError> {
    let program = parse::parse(source)?;
    let words = codegen::generate(&program)?;
    // Every module leaves the compiler validated. A failure here is a compiler bug, not a user
    // error, so it is reported as such.
    validate::validate(&words).map_err(|e| {
        ShaderError::new(
            0,
            format!("internal error: generated SPIR-V is invalid: {e}"),
        )
    })?;
    Ok(words)
}

/// Encode SPIR-V words as little-endian bytes, the form stored in assets and packs.
pub fn spirv_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// SPIR-V magic number, the first word of every module.
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile, run, and return the buffers after the run.
    fn run(source: &str, buffers: Vec<Data>, invocations: u32) -> Vec<Data> {
        let spirv = compile(source).unwrap();
        let mut bufs = buffers;
        run_compute(&spirv, &mut bufs, invocations).unwrap();
        bufs
    }

    const DOUBLE: &str = "
        buffer data: f32[];
        buffer out: f32[];
        workgroup 64;
        fn main(id: u32) {
            if id < len(data) {
                out[id] = data[id] * 2.0;
            }
        }";

    #[test]
    fn double_with_a_bounds_guard() {
        let out = run(
            DOUBLE,
            vec![Data::F32(vec![1.0, 2.0, 3.0, 4.0]), Data::F32(vec![0.0; 4])],
            6,
        );
        assert_eq!(out[1], Data::F32(vec![2.0, 4.0, 6.0, 8.0]));
    }

    #[test]
    fn spirv_header_is_well_formed() {
        let words = compile(DOUBLE).unwrap();
        assert_eq!(words[0], SPIRV_MAGIC);
        assert_eq!(words[1], 0x0001_0300, "SPIR-V 1.3");
        assert!(words[3] > 0, "bound is set");
        assert_eq!(spirv_bytes(&words).len(), words.len() * 4);
    }

    #[test]
    fn compilation_is_deterministic() {
        assert_eq!(compile(DOUBLE).unwrap(), compile(DOUBLE).unwrap());
    }

    #[test]
    fn loops_accumulate_in_order() {
        // out[i] = data[0] + ... + data[i-1]
        let src = "
            buffer data: f32[];
            buffer out: f32[];
            workgroup 1;
            fn main(id: u32) {
                let acc = 0.0;
                for k in 0..id {
                    acc = acc + data[k];
                }
                out[id] = acc;
            }";
        let out = run(
            src,
            vec![Data::F32(vec![1.0, 2.0, 3.0, 4.0]), Data::F32(vec![0.0; 4])],
            4,
        );
        assert_eq!(out[1], Data::F32(vec![0.0, 1.0, 3.0, 6.0]));
    }

    #[test]
    fn integer_arithmetic_and_if_else() {
        let src = "
            buffer out: u32[];
            workgroup 1;
            fn main(id: u32) {
                let v = id * 3 + 1;
                if v > 5 {
                    out[id] = v;
                } else {
                    out[id] = 0;
                }
            }";
        let out = run(src, vec![Data::U32(vec![9; 5])], 5);
        assert_eq!(out[0], Data::U32(vec![0, 0, 7, 10, 13]));
    }

    #[test]
    fn precedence_and_unary_operators() {
        let src = "
            buffer data: f32[];
            buffer out: f32[];
            workgroup 1;
            fn main(id: u32) {
                let x = data[id];
                out[id] = 1.0 + 2.0 * x - -x / 2.0;
            }";
        // 1 + 2x - (-x / 2) = 1 + 2x + x/2 = 1 + 2.5x
        let out = run(
            src,
            vec![Data::F32(vec![2.0, 4.0]), Data::F32(vec![0.0; 2])],
            2,
        );
        assert_eq!(out[1], Data::F32(vec![6.0, 11.0]));
    }

    #[test]
    fn conditions_with_not_and_and_or() {
        let src = "
            buffer data: f32[];
            buffer out: f32[];
            workgroup 1;
            fn main(id: u32) {
                let x = data[id];
                if !(x < 2.0) && x <= 10.0 {
                    out[id] = -x;
                } else {
                    out[id] = 0.0;
                }
            }";
        let out = run(
            src,
            vec![Data::F32(vec![1.0, 3.0, 12.0]), Data::F32(vec![0.0; 3])],
            3,
        );
        assert_eq!(out[1], Data::F32(vec![0.0, -3.0, 0.0]));
    }

    #[test]
    fn nested_loops_and_if_inside_loop() {
        // out[i] = number of j in 0..i that are even.
        let src = "
            buffer out: u32[];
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
        let out = run(src, vec![Data::U32(vec![0; 6])], 6);
        assert_eq!(out[0], Data::U32(vec![0, 1, 1, 2, 2, 3]));
    }

    #[test]
    fn len_reports_the_buffer_length() {
        let src = "
            buffer data: u32[];
            buffer out: u32[];
            workgroup 1;
            fn main(id: u32) {
                out[id] = len(data) + id;
            }";
        let out = run(src, vec![Data::U32(vec![0; 3]), Data::U32(vec![0; 3])], 3);
        assert_eq!(out[1], Data::U32(vec![3, 4, 5]));
    }

    #[test]
    fn out_of_range_access_is_reported_not_guessed() {
        let src = "
            buffer data: f32[];
            buffer out: f32[];
            workgroup 1;
            fn main(id: u32) {
                out[id] = data[id];
            }";
        let spirv = compile(src).unwrap();
        let mut bufs = vec![Data::F32(vec![1.0]), Data::F32(vec![0.0])];
        let err = run_compute(&spirv, &mut bufs, 2).unwrap_err();
        assert!(
            matches!(err, InterpError::OutOfBounds { index: 1, .. }),
            "{err:?}"
        );
    }

    #[test]
    fn buffer_setup_must_match_the_declarations() {
        let spirv = compile(DOUBLE).unwrap();
        let mut bufs = vec![Data::F32(vec![1.0])];
        assert!(matches!(
            run_compute(&spirv, &mut bufs, 1),
            Err(InterpError::BufferMismatch(_))
        ));
    }

    fn error_of(src: &str) -> ShaderError {
        compile(src).unwrap_err()
    }

    #[test]
    fn errors_point_at_the_line() {
        let src = "buffer out: f32[];\nworkgroup 1;\nfn main(id: u32) {\n    out[id] = 1;\n}";
        let e = error_of(src);
        assert_eq!(e.line, 4);
        assert!(e.message.contains("holds f32 values, found u32"), "{e}");
    }

    #[test]
    fn unknown_names_and_types_are_refused() {
        let unknown_var =
            "buffer out: u32[];\nworkgroup 1;\nfn main(id: u32) {\n    out[id] = nope;\n}";
        assert!(error_of(unknown_var)
            .message
            .contains("unknown variable `nope`"));
        let unknown_buf = "workgroup 1;\nfn main(id: u32) {\n    let x = missing[id];\n}";
        assert!(error_of(unknown_buf)
            .message
            .contains("unknown buffer `missing`"));
        let mixed =
            "buffer out: f32[];\nworkgroup 1;\nfn main(id: u32) {\n    out[id] = 1.0 + id;\n}";
        assert!(error_of(mixed).message.contains("same type"));
    }

    #[test]
    fn syntax_problems_are_reported() {
        assert!(error_of("workgroup 1;\nfn main(id: u32) {")
            .message
            .contains("missing `}`"));
        assert!(error_of("fn main(id: u32) { }")
            .message
            .contains("workgroup"));
        assert!(error_of("workgroup 1;\nfn main(id: u32) { $ }")
            .message
            .contains("unexpected character"));
        assert!(error_of("workgroup 0;\nfn main(id: u32) { }")
            .message
            .contains("at least 1"));
    }

    #[test]
    fn a_missing_workgroup_or_main_is_refused() {
        assert!(error_of("fn main(id: u32) { }")
            .message
            .contains("workgroup"));
        assert!(error_of("workgroup 1;").message.contains("main"));
    }
}
