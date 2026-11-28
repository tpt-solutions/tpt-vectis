// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs VSL programs on a real Vulkan device and checks the results against the CPU reference
//! interpreter. These tests need a compute-capable GPU, so they are ignored by default:
//!
//!     cargo test -p tpt-vectis-gpu -- --ignored --nocapture

use tpt_vectis_gpu::{Gpu, GpuError};
use tpt_vectis_shader::{compile, run_compute, Data};

fn gpu() -> Gpu {
    Gpu::open().expect("open a Vulkan compute device (run on a machine with a GPU)")
}

/// Run the program on the CPU reference and on the GPU, then compare.
fn check(source: &str, inputs: Vec<Data>, invocations: u32) {
    let mut cpu = inputs.clone();
    let spirv = compile(source).expect("program compiles");
    run_compute(&spirv, &mut cpu, invocations).expect("reference run");

    let device = gpu();
    let mut gpu_bufs = inputs;
    device
        .run_vsl(source, &mut gpu_bufs, invocations)
        .unwrap_or_else(|e| panic!("GPU run failed on {}: {e}", device.name()));

    for (i, (g, c)) in gpu_bufs.iter().zip(&cpu).enumerate() {
        assert_same(g, c, i);
    }
}

/// Integers must match exactly. Floats must match within a small relative tolerance, because a
/// driver may fuse a multiply and an add, which changes the last bit.
fn assert_same(gpu: &Data, cpu: &Data, buffer: usize) {
    match (gpu, cpu) {
        (Data::U32(g), Data::U32(c)) => assert_eq!(g, c, "buffer {buffer}"),
        (Data::F32(g), Data::F32(c)) => {
            assert_eq!(g.len(), c.len(), "buffer {buffer} length");
            for (i, (x, y)) in g.iter().zip(c).enumerate() {
                let tol = 1e-6 * y.abs().max(1.0);
                assert!(
                    (x - y).abs() <= tol,
                    "buffer {buffer}[{i}]: GPU {x} vs CPU {y}"
                );
            }
        }
        _ => panic!("buffer {buffer}: element types differ"),
    }
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn device_opens_and_has_a_name() {
    let device = gpu();
    println!("GPU: {}", device.name());
    assert!(!device.name().is_empty());
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn double_with_a_guard() {
    check(
        "buffer data: f32[];
         buffer out: f32[];
         workgroup 1;
         fn main(id: u32) {
             if id < len(data) {
                 out[id] = data[id] * 2.0;
             }
         }",
        vec![Data::F32(vec![1.0, 2.0, 3.0, 4.0]), Data::F32(vec![0.0; 8])],
        8,
    );
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn loops_accumulate() {
    check(
        "buffer data: f32[];
         buffer out: f32[];
         workgroup 1;
         fn main(id: u32) {
             let acc = 0.0;
             for k in 0..id {
                 acc = acc + data[k];
             }
             out[id] = acc;
         }",
        vec![
            Data::F32((1..=16).map(|x| x as f32).collect()),
            Data::F32(vec![0.0; 16]),
        ],
        16,
    );
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn integer_arithmetic_and_branches() {
    check(
        "buffer out: u32[];
         workgroup 1;
         fn main(id: u32) {
             let v = id * 3 + 1;
             if v > 20 {
                 out[id] = v;
             } else {
                 out[id] = 0;
             }
         }",
        vec![Data::U32(vec![9; 32])],
        32,
    );
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn nested_loops_with_branches() {
    check(
        "buffer out: u32[];
         workgroup 1;
         fn main(id: u32) {
             let count = 0;
             for j in 0..id {
                 if j - (j / 2) * 2 == 0 {
                     count = count + 1;
                 }
             }
             out[id] = count;
         }",
        vec![Data::U32(vec![0; 64])],
        64,
    );
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn float_expressions_and_conditions() {
    check(
        "buffer data: f32[];
         buffer out: f32[];
         workgroup 1;
         fn main(id: u32) {
             let x = data[id];
             if !(x < 2.0) && x <= 10.0 {
                 out[id] = 1.0 + 2.0 * x - -x / 2.0;
             } else {
                 out[id] = 0.0 - x;
             }
         }",
        vec![
            Data::F32((0..32).map(|i| i as f32 * 0.37).collect()),
            Data::F32(vec![0.0; 32]),
        ],
        32,
    );
}

#[test]
#[ignore = "needs a Vulkan compute device"]
fn invocation_count_must_fill_whole_workgroups() {
    let device = gpu();
    let mut bufs = vec![Data::U32(vec![0; 4])];
    let err = device
        .run_vsl(
            "buffer out: u32[];\nworkgroup 4;\nfn main(id: u32) { out[id] = id; }",
            &mut bufs,
            3,
        )
        .unwrap_err();
    assert!(
        matches!(
            err,
            GpuError::Dispatch {
                invocations: 3,
                workgroup: 4
            }
        ),
        "{err:?}"
    );
}
