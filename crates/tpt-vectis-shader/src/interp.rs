// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reference interpreter for the SPIR-V that [`crate::compile`] emits.
//!
//! It runs `main` once per invocation on the CPU, with the same semantics the generated code
//! relies on. It has two jobs:
//! * Testing: it checks what the emitted code computes, not just its shape.
//! * CPU fallback: a shader can run where no GPU is available.
//!
//! It implements only the opcodes the code generator emits. Any other opcode is an error, so a
//! construct the interpreter does not understand cannot pass silently.
//!
//! Out-of-range buffer indices are an error here. SPIR-V leaves them undefined, so the
//! interpreter reports them rather than guessing.

use std::collections::HashMap;

use crate::codegen::{OP_ACCESS_CHAIN, OP_ARRAY_LENGTH};

/// Contents of one storage buffer.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// `f32[]`.
    F32(Vec<f32>),
    /// `u32[]`.
    U32(Vec<u32>),
}

impl Data {
    /// Number of elements.
    pub fn len(&self) -> usize {
        match self {
            Data::F32(v) => v.len(),
            Data::U32(v) => v.len(),
        }
    }

    /// Whether the buffer has no elements.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Why a run failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InterpError {
    /// The words are not a well-formed SPIR-V module.
    #[error("malformed SPIR-V: {0}")]
    Malformed(String),
    /// An opcode the interpreter does not implement.
    #[error("opcode {0} is not supported by the reference interpreter")]
    Unsupported(u16),
    /// A buffer index is outside the buffer.
    #[error("buffer {binding} index {index} is out of range (length {len})")]
    OutOfBounds {
        /// Buffer binding.
        binding: u32,
        /// Index used.
        index: u32,
        /// Buffer length.
        len: usize,
    },
    /// Integer division by zero.
    #[error("integer division by zero")]
    DivideByZero,
    /// The step limit was reached, which usually means a loop that never ends.
    #[error("step limit of {0} reached")]
    StepLimit(u64),
    /// The buffers do not match the module's declarations.
    #[error("buffer setup does not match the module: {0}")]
    BufferMismatch(String),
}

/// Upper bound on executed instructions per invocation.
pub const STEP_LIMIT: u64 = 50_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    F(f32),
    U(u32),
    B(bool),
    V3([u32; 3]),
    Ptr(Ptr),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ptr {
    Local(u32),
    Element { binding: u32, index: u32 },
    Input(u32),
}

#[derive(Clone, Copy)]
struct Inst<'a> {
    op: u16,
    ops: &'a [u32],
}

fn decode(words: &[u32]) -> Result<Vec<Inst<'_>>, InterpError> {
    if words.len() < 5 || words[0] != crate::codegen::MAGIC {
        return Err(InterpError::Malformed("missing SPIR-V magic".into()));
    }
    let mut out = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = (words[i] & 0xffff) as u16;
        if count == 0 || i + count > words.len() {
            return Err(InterpError::Malformed(format!(
                "bad instruction length at word {i}"
            )));
        }
        out.push(Inst {
            op,
            ops: &words[i + 1..i + count],
        });
        i += count;
    }
    Ok(out)
}

/// Scalar kinds of type ids, from the module's type declarations.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Float,
    Int,
    Bool,
}

struct Module<'a> {
    body: Vec<Inst<'a>>,
    labels: HashMap<u32, usize>,
    consts: HashMap<u32, Val>,
    buffer_vars: HashMap<u32, u32>,
    input_var: Option<u32>,
}

fn analyze<'a>(insts: &[Inst<'a>]) -> Result<Module<'a>, InterpError> {
    let mut kinds: HashMap<u32, Kind> = HashMap::new();
    let mut bindings: HashMap<u32, u32> = HashMap::new();
    let mut consts: HashMap<u32, Val> = HashMap::new();
    let mut buffer_vars = HashMap::new();
    let mut input_var = None;
    let mut body_start = None;

    for (idx, inst) in insts.iter().enumerate() {
        let ops = inst.ops;
        match inst.op {
            crate::codegen::OP_TYPE_FLOAT => {
                kinds.insert(ops[0], Kind::Float);
            }
            crate::codegen::OP_TYPE_INT => {
                kinds.insert(ops[0], Kind::Int);
            }
            crate::codegen::OP_TYPE_BOOL => {
                kinds.insert(ops[0], Kind::Bool);
            }
            crate::codegen::OP_DECORATE
                if ops.len() == 3 && ops[1] == crate::codegen::DEC_BINDING =>
            {
                bindings.insert(ops[0], ops[2]);
            }
            crate::codegen::OP_CONSTANT => {
                let val = match kinds.get(&ops[0]) {
                    Some(Kind::Float) => Val::F(f32::from_bits(ops[2])),
                    Some(Kind::Int) => Val::U(ops[2]),
                    _ => {
                        return Err(InterpError::Malformed(format!(
                            "constant {} has an unsupported type",
                            ops[1]
                        )))
                    }
                };
                consts.insert(ops[1], val);
            }
            crate::codegen::OP_CONSTANT_TRUE => {
                consts.insert(ops[1], Val::B(true));
            }
            crate::codegen::OP_CONSTANT_FALSE => {
                consts.insert(ops[1], Val::B(false));
            }
            crate::codegen::OP_VARIABLE if body_start.is_none() => {
                // Module-level variable: ops are [type, id, storage class].
                match ops[2] {
                    crate::codegen::SC_STORAGE_BUFFER => {
                        let binding = *bindings.get(&ops[1]).ok_or_else(|| {
                            InterpError::Malformed(format!(
                                "buffer variable {} has no binding",
                                ops[1]
                            ))
                        })?;
                        buffer_vars.insert(ops[1], binding);
                    }
                    crate::codegen::SC_INPUT => input_var = Some(ops[1]),
                    _ => return Err(InterpError::Unsupported(inst.op)),
                }
            }
            crate::codegen::OP_FUNCTION if body_start.is_none() => body_start = Some(idx + 1),
            _ => {}
        }
    }

    let start = body_start.ok_or_else(|| InterpError::Malformed("no function".into()))?;
    let end = insts[start..]
        .iter()
        .position(|i| i.op == crate::codegen::OP_FUNCTION_END)
        .map(|p| start + p)
        .ok_or_else(|| InterpError::Malformed("function is not terminated".into()))?;
    let body: Vec<Inst<'a>> = insts[start..end].to_vec();
    let mut labels = HashMap::new();
    for (i, inst) in body.iter().enumerate() {
        if inst.op == crate::codegen::OP_LABEL {
            labels.insert(inst.ops[0], i);
        }
    }
    Ok(Module {
        body,
        labels,
        consts,
        buffer_vars,
        input_var,
    })
}

struct Machine<'m, 'b> {
    module: &'m Module<'m>,
    buffers: &'b mut [Data],
    bindings: Vec<u32>,
    values: HashMap<u32, Val>,
    locals: HashMap<u32, Val>,
    steps: u64,
}

impl Machine<'_, '_> {
    fn get(&self, id: u32) -> Result<Val, InterpError> {
        if let Some(v) = self.values.get(&id) {
            return Ok(*v);
        }
        if let Some(v) = self.module.consts.get(&id) {
            return Ok(*v);
        }
        Err(InterpError::Malformed(format!("id {id} has no value")))
    }

    fn u(&self, id: u32) -> Result<u32, InterpError> {
        match self.get(id)? {
            Val::U(v) => Ok(v),
            other => Err(InterpError::Malformed(format!(
                "expected u32, found {other:?}"
            ))),
        }
    }

    fn f(&self, id: u32) -> Result<f32, InterpError> {
        match self.get(id)? {
            Val::F(v) => Ok(v),
            other => Err(InterpError::Malformed(format!(
                "expected f32, found {other:?}"
            ))),
        }
    }

    fn b(&self, id: u32) -> Result<bool, InterpError> {
        match self.get(id)? {
            Val::B(v) => Ok(v),
            other => Err(InterpError::Malformed(format!(
                "expected bool, found {other:?}"
            ))),
        }
    }

    fn buffer_index(&self, binding: u32) -> Result<usize, InterpError> {
        self.bindings
            .iter()
            .position(|b| *b == binding)
            .ok_or_else(|| InterpError::BufferMismatch(format!("no buffer at binding {binding}")))
    }

    fn load(&self, ptr: Ptr) -> Result<Val, InterpError> {
        Ok(match ptr {
            Ptr::Local(id) => *self
                .locals
                .get(&id)
                .ok_or_else(|| InterpError::Malformed(format!("local {id} read before write")))?,
            Ptr::Input(_) => Val::V3(self.input_value()?),
            Ptr::Element { binding, index } => {
                let b = self.buffer_index(binding)?;
                let len = self.buffers[b].len();
                let i = index as usize;
                if i >= len {
                    return Err(InterpError::OutOfBounds {
                        binding,
                        index,
                        len,
                    });
                }
                match &self.buffers[b] {
                    Data::F32(v) => Val::F(v[i]),
                    Data::U32(v) => Val::U(v[i]),
                }
            }
        })
    }

    fn input_value(&self) -> Result<[u32; 3], InterpError> {
        match self.values.get(&INPUT_SENTINEL) {
            Some(Val::V3(v)) => Ok(*v),
            _ => Err(InterpError::Malformed(
                "input read outside an invocation".into(),
            )),
        }
    }

    fn store(&mut self, ptr: Ptr, value: Val) -> Result<(), InterpError> {
        match ptr {
            Ptr::Local(id) => {
                self.locals.insert(id, value);
                Ok(())
            }
            Ptr::Element { binding, index } => {
                let b = self.buffer_index(binding)?;
                let len = self.buffers[b].len();
                let i = index as usize;
                if i >= len {
                    return Err(InterpError::OutOfBounds {
                        binding,
                        index,
                        len,
                    });
                }
                match (&mut self.buffers[b], value) {
                    (Data::F32(v), Val::F(x)) => v[i] = x,
                    (Data::U32(v), Val::U(x)) => v[i] = x,
                    (_, other) => {
                        return Err(InterpError::BufferMismatch(format!(
                            "stored {other:?} into a buffer of another element type"
                        )))
                    }
                }
                Ok(())
            }
            Ptr::Input(_) => Err(InterpError::Malformed(
                "store to the read-only invocation id".into(),
            )),
        }
    }

    fn pointer(&self, id: u32) -> Result<Ptr, InterpError> {
        match self.get(id)? {
            Val::Ptr(p) => Ok(p),
            other => Err(InterpError::Malformed(format!(
                "expected a pointer, found {other:?}"
            ))),
        }
    }

    /// Run the body for one invocation. Returns when `OpReturn` executes.
    fn run(&mut self) -> Result<(), InterpError> {
        let mut pc = 0usize;
        loop {
            self.steps += 1;
            if self.steps > STEP_LIMIT {
                return Err(InterpError::StepLimit(STEP_LIMIT));
            }
            let inst =
                *self.module.body.get(pc).ok_or_else(|| {
                    InterpError::Malformed("ran off the end of the function".into())
                })?;
            pc += 1;
            let o = inst.ops;
            match inst.op {
                crate::codegen::OP_LABEL
                | crate::codegen::OP_SELECTION_MERGE
                | crate::codegen::OP_LOOP_MERGE => {}
                crate::codegen::OP_VARIABLE => {
                    self.values.insert(o[1], Val::Ptr(Ptr::Local(o[1])));
                    self.locals.entry(o[1]).or_insert(Val::U(0));
                }
                crate::codegen::OP_LOAD => {
                    let ptr = self.pointer(o[2])?;
                    let v = if Some(o[2]) == self.module.input_var {
                        Val::V3(self.input_value()?)
                    } else {
                        self.load(ptr)?
                    };
                    self.values.insert(o[1], v);
                }
                crate::codegen::OP_STORE => {
                    let ptr = self.pointer(o[0])?;
                    let value = self.get(o[1])?;
                    self.store(ptr, value)?;
                }
                OP_ACCESS_CHAIN => {
                    // [type, result, base, member 0, element index]
                    let base = self.module.buffer_vars.get(&o[2]).copied().ok_or_else(|| {
                        InterpError::Malformed("access chain on a non-buffer".into())
                    })?;
                    let index = self.u(o[4])?;
                    self.values.insert(
                        o[1],
                        Val::Ptr(Ptr::Element {
                            binding: base,
                            index,
                        }),
                    );
                }
                OP_ARRAY_LENGTH => {
                    let binding =
                        self.module.buffer_vars.get(&o[2]).copied().ok_or_else(|| {
                            InterpError::Malformed("length of a non-buffer".into())
                        })?;
                    let b = self.buffer_index(binding)?;
                    let len = self.buffers[b].len() as u32;
                    self.values.insert(o[1], Val::U(len));
                }
                crate::codegen::OP_COMPOSITE_EXTRACT => {
                    let v = match self.get(o[2])? {
                        Val::V3(v) => v[o[3] as usize],
                        other => {
                            return Err(InterpError::Malformed(format!("extract from {other:?}")))
                        }
                    };
                    self.values.insert(o[1], Val::U(v));
                }
                crate::codegen::OP_FNEGATE => {
                    let v = -self.f(o[2])?;
                    self.values.insert(o[1], Val::F(v));
                }
                crate::codegen::OP_LOGICAL_NOT => {
                    let v = !self.b(o[2])?;
                    self.values.insert(o[1], Val::B(v));
                }
                crate::codegen::OP_FADD
                | crate::codegen::OP_FSUB
                | crate::codegen::OP_FMUL
                | crate::codegen::OP_FDIV => {
                    let (a, b) = (self.f(o[2])?, self.f(o[3])?);
                    let v = match inst.op {
                        crate::codegen::OP_FADD => a + b,
                        crate::codegen::OP_FSUB => a - b,
                        crate::codegen::OP_FMUL => a * b,
                        _ => a / b,
                    };
                    self.values.insert(o[1], Val::F(v));
                }
                crate::codegen::OP_IADD
                | crate::codegen::OP_ISUB
                | crate::codegen::OP_IMUL
                | crate::codegen::OP_UDIV => {
                    let (a, b) = (self.u(o[2])?, self.u(o[3])?);
                    let v = match inst.op {
                        crate::codegen::OP_IADD => a.wrapping_add(b),
                        crate::codegen::OP_ISUB => a.wrapping_sub(b),
                        crate::codegen::OP_IMUL => a.wrapping_mul(b),
                        _ => {
                            if b == 0 {
                                return Err(InterpError::DivideByZero);
                            }
                            a / b
                        }
                    };
                    self.values.insert(o[1], Val::U(v));
                }
                crate::codegen::OP_FORD_LT
                | crate::codegen::OP_FORD_LE
                | crate::codegen::OP_FORD_GT
                | crate::codegen::OP_FORD_GE
                | crate::codegen::OP_FORD_EQ
                | crate::codegen::OP_FORD_NE => {
                    let (a, b) = (self.f(o[2])?, self.f(o[3])?);
                    let v = match inst.op {
                        crate::codegen::OP_FORD_LT => a < b,
                        crate::codegen::OP_FORD_LE => a <= b,
                        crate::codegen::OP_FORD_GT => a > b,
                        crate::codegen::OP_FORD_GE => a >= b,
                        crate::codegen::OP_FORD_EQ => a == b,
                        _ => a != b,
                    };
                    self.values.insert(o[1], Val::B(v));
                }
                crate::codegen::OP_ULESS
                | crate::codegen::OP_ULESS_EQ
                | crate::codegen::OP_UGREATER
                | crate::codegen::OP_UGREATER_EQ
                | crate::codegen::OP_IEQUAL
                | crate::codegen::OP_INOT_EQUAL => {
                    let (a, b) = (self.u(o[2])?, self.u(o[3])?);
                    let v = match inst.op {
                        crate::codegen::OP_ULESS => a < b,
                        crate::codegen::OP_ULESS_EQ => a <= b,
                        crate::codegen::OP_UGREATER => a > b,
                        crate::codegen::OP_UGREATER_EQ => a >= b,
                        crate::codegen::OP_IEQUAL => a == b,
                        _ => a != b,
                    };
                    self.values.insert(o[1], Val::B(v));
                }
                crate::codegen::OP_LOGICAL_AND | crate::codegen::OP_LOGICAL_OR => {
                    let (a, b) = (self.b(o[2])?, self.b(o[3])?);
                    let v = if inst.op == crate::codegen::OP_LOGICAL_AND {
                        a && b
                    } else {
                        a || b
                    };
                    self.values.insert(o[1], Val::B(v));
                }
                crate::codegen::OP_BRANCH => {
                    pc = self.jump(o[0])?;
                }
                crate::codegen::OP_BRANCH_CONDITIONAL => {
                    let cond = self.b(o[0])?;
                    pc = self.jump(if cond { o[1] } else { o[2] })?;
                }
                crate::codegen::OP_RETURN => return Ok(()),
                other => return Err(InterpError::Unsupported(other)),
            }
        }
    }

    fn jump(&self, label: u32) -> Result<usize, InterpError> {
        self.module
            .labels
            .get(&label)
            .copied()
            .ok_or_else(|| InterpError::Malformed(format!("branch to unknown label {label}")))
    }
}

/// Stand-in id under which the invocation's GlobalInvocationId is stored in `values`.
const INPUT_SENTINEL: u32 = u32::MAX;

/// Run a compiled compute module once per invocation, `0..invocations`, against `buffers`.
///
/// `buffers` are given in binding order, which is the declaration order in the source.
pub fn run_compute(
    spirv: &[u32],
    buffers: &mut [Data],
    invocations: u32,
) -> Result<(), InterpError> {
    let insts = decode(spirv)?;
    let module = analyze(&insts)?;
    let bindings = {
        let mut b: Vec<u32> = module.buffer_vars.values().copied().collect();
        b.sort_unstable();
        b
    };
    if bindings.len() != buffers.len() || bindings.iter().enumerate().any(|(i, b)| *b != i as u32) {
        return Err(InterpError::BufferMismatch(format!(
            "module declares {} buffers; {} were supplied",
            bindings.len(),
            buffers.len()
        )));
    }
    let input = module.input_var;
    let module_ref = &module;
    for i in 0..invocations {
        let mut machine = Machine {
            module: module_ref,
            buffers: &mut *buffers,
            bindings: bindings.clone(),
            values: HashMap::new(),
            locals: HashMap::new(),
            steps: 0,
        };
        machine.values.insert(INPUT_SENTINEL, Val::V3([i, 0, 0]));
        if let Some(var) = input {
            machine.values.insert(var, Val::Ptr(Ptr::Input(var)));
        }
        machine.run()?;
    }
    Ok(())
}
