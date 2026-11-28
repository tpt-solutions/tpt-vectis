// SPDX-License-Identifier: MIT OR Apache-2.0
//! VSL to SPIR-V code generation.
//!
//! The output is a SPIR-V 1.3 compute module (the version Vulkan 1.1 uses, where storage buffers are
//! core and need no extension) for the GLCompute model with the Shader capability,
//! the GLSL.std.450 memory model, and the Logical addressing model. Every local is a function-scope
//! variable, so no phi nodes are needed. Buffers are storage buffers at descriptor set 0, bindings
//! in declaration order. The invocation index comes from the GlobalInvocationId built-in.
//!
//! Type checking happens during generation, and every error carries the line it came from.

use std::collections::HashMap;

use crate::parse::{BinOp, Elem, Expr, Program, Stmt, StmtKind};
use crate::ShaderError;

/// SPIR-V magic number.
pub(crate) const MAGIC: u32 = 0x0723_0203;
/// SPIR-V 1.3, the first version where StorageBuffer is core. Vulkan 1.0 needs an extension for it.
pub(crate) const VERSION: u32 = 0x0001_0300;

// Opcodes (SPIR-V 1.0 specification, section 3).
pub(crate) const OP_MEMORY_MODEL: u16 = 14;
pub(crate) const OP_ENTRY_POINT: u16 = 15;
pub(crate) const OP_EXECUTION_MODE: u16 = 16;
pub(crate) const OP_CAPABILITY: u16 = 17;
pub(crate) const OP_DECORATE: u16 = 71;
pub(crate) const OP_MEMBER_DECORATE: u16 = 72;
pub(crate) const OP_TYPE_VOID: u16 = 19;
pub(crate) const OP_TYPE_BOOL: u16 = 20;
pub(crate) const OP_TYPE_INT: u16 = 21;
pub(crate) const OP_TYPE_FLOAT: u16 = 22;
pub(crate) const OP_TYPE_VECTOR: u16 = 23;
pub(crate) const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
pub(crate) const OP_TYPE_STRUCT: u16 = 30;
pub(crate) const OP_TYPE_POINTER: u16 = 32;
pub(crate) const OP_TYPE_FUNCTION: u16 = 33;
pub(crate) const OP_CONSTANT_TRUE: u16 = 41;
pub(crate) const OP_CONSTANT_FALSE: u16 = 42;
pub(crate) const OP_CONSTANT: u16 = 43;
pub(crate) const OP_FUNCTION: u16 = 54;
pub(crate) const OP_FUNCTION_END: u16 = 56;
pub(crate) const OP_VARIABLE: u16 = 59;
pub(crate) const OP_LOAD: u16 = 61;
pub(crate) const OP_STORE: u16 = 62;
pub(crate) const OP_ACCESS_CHAIN: u16 = 65;
pub(crate) const OP_ARRAY_LENGTH: u16 = 68;
pub(crate) const OP_COMPOSITE_EXTRACT: u16 = 81;
pub(crate) const OP_FNEGATE: u16 = 127;
pub(crate) const OP_IADD: u16 = 128;
pub(crate) const OP_FADD: u16 = 129;
pub(crate) const OP_ISUB: u16 = 130;
pub(crate) const OP_FSUB: u16 = 131;
pub(crate) const OP_IMUL: u16 = 132;
pub(crate) const OP_FMUL: u16 = 133;
pub(crate) const OP_UDIV: u16 = 134;
pub(crate) const OP_FDIV: u16 = 136;
pub(crate) const OP_IEQUAL: u16 = 170;
pub(crate) const OP_INOT_EQUAL: u16 = 171;
pub(crate) const OP_UGREATER: u16 = 172;
pub(crate) const OP_UGREATER_EQ: u16 = 174;
pub(crate) const OP_ULESS: u16 = 176;
pub(crate) const OP_ULESS_EQ: u16 = 178;
pub(crate) const OP_FORD_EQ: u16 = 180;
pub(crate) const OP_FORD_NE: u16 = 182;
pub(crate) const OP_FORD_LT: u16 = 184;
pub(crate) const OP_FORD_GT: u16 = 186;
pub(crate) const OP_FORD_LE: u16 = 188;
pub(crate) const OP_FORD_GE: u16 = 190;
pub(crate) const OP_LOGICAL_OR: u16 = 166;
pub(crate) const OP_LOGICAL_AND: u16 = 167;
pub(crate) const OP_LOGICAL_NOT: u16 = 168;
pub(crate) const OP_LABEL: u16 = 248;
pub(crate) const OP_BRANCH: u16 = 249;
pub(crate) const OP_BRANCH_CONDITIONAL: u16 = 250;
pub(crate) const OP_SELECTION_MERGE: u16 = 247;
pub(crate) const OP_LOOP_MERGE: u16 = 246;
pub(crate) const OP_RETURN: u16 = 253;

// Enumerants.
pub(crate) const CAP_SHADER: u32 = 1;
pub(crate) const ADDRESSING_LOGICAL: u32 = 0;
pub(crate) const MEMORY_GLSL450: u32 = 1;
pub(crate) const EXEC_GL_COMPUTE: u32 = 5;
pub(crate) const EXEC_MODE_LOCAL_SIZE: u32 = 17;
pub(crate) const SC_INPUT: u32 = 1;
pub(crate) const SC_FUNCTION: u32 = 7;
pub(crate) const SC_STORAGE_BUFFER: u32 = 12;
pub(crate) const DEC_BLOCK: u32 = 2;
pub(crate) const DEC_ARRAY_STRIDE: u32 = 6;
pub(crate) const DEC_BUILTIN: u32 = 11;
pub(crate) const DEC_BINDING: u32 = 33;
pub(crate) const DEC_DESCRIPTOR_SET: u32 = 34;
pub(crate) const DEC_OFFSET: u32 = 35;
pub(crate) const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;

/// Scalar types of the language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Ty {
    F32,
    U32,
    Bool,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::F32 => "f32",
            Ty::U32 => "u32",
            Ty::Bool => "bool",
        }
    }
}

impl From<Elem> for Ty {
    fn from(e: Elem) -> Self {
        match e {
            Elem::F32 => Ty::F32,
            Elem::U32 => Ty::U32,
        }
    }
}

struct Local {
    name: String,
    ptr: u32,
    ty: Ty,
}

struct Buffer {
    name: String,
    elem: Ty,
    var: u32,
}

struct Gen {
    next_id: u32,
    annotations: Vec<u32>,
    /// Types, constants, and global variables, in creation order (which respects dependencies).
    globals: Vec<u32>,
    memo: HashMap<String, u32>,
    body: Vec<u32>,
    var_decls: Vec<u32>,
    locals: Vec<Local>,
    buffers: Vec<Buffer>,
    input_var: u32,
    line: usize,
    hidden: usize,
}

fn push_instr(out: &mut Vec<u32>, op: u16, operands: &[u32]) {
    out.push((((operands.len() + 1) as u32) << 16) | u32::from(op));
    out.extend_from_slice(operands);
}

/// A nul-terminated UTF-8 string padded to whole words, as SPIR-V literal strings require.
fn string_words(s: &str) -> Vec<u32> {
    let mut bytes = s.as_bytes().to_vec();
    bytes.push(0);
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

impl Gen {
    fn fresh(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn err(&self, message: impl Into<String>) -> ShaderError {
        ShaderError::new(self.line, message)
    }

    /// Declare a type, constant, or global once. Later requests return the same id.
    fn decl(&mut self, key: String, op: u16, typed: Option<u32>, rest: &[u32]) -> u32 {
        if let Some(&id) = self.memo.get(&key) {
            return id;
        }
        let id = self.fresh();
        let mut ops = Vec::new();
        if let Some(t) = typed {
            ops.push(t);
        }
        ops.push(id);
        ops.extend_from_slice(rest);
        push_instr(&mut self.globals, op, &ops);
        self.memo.insert(key, id);
        id
    }

    fn scalar(&mut self, t: Ty) -> u32 {
        match t {
            Ty::F32 => self.decl("f32".into(), OP_TYPE_FLOAT, None, &[32]),
            Ty::U32 => self.decl("u32".into(), OP_TYPE_INT, None, &[32, 0]),
            Ty::Bool => self.decl("bool".into(), OP_TYPE_BOOL, None, &[]),
        }
    }

    fn void(&mut self) -> u32 {
        self.decl("void".into(), OP_TYPE_VOID, None, &[])
    }

    fn pointer(&mut self, class: u32, pointee: u32) -> u32 {
        self.decl(
            format!("ptr{class}:{pointee}"),
            OP_TYPE_POINTER,
            None,
            &[class, pointee],
        )
    }

    fn vec3u(&mut self) -> u32 {
        let u = self.scalar(Ty::U32);
        self.decl("v3u".into(), OP_TYPE_VECTOR, None, &[u, 3])
    }

    fn u32_const(&mut self, value: u32) -> u32 {
        let t = self.scalar(Ty::U32);
        self.decl(format!("cu{value}"), OP_CONSTANT, Some(t), &[value])
    }

    fn f32_const(&mut self, value: f32) -> u32 {
        let t = self.scalar(Ty::F32);
        let bits = value.to_bits();
        self.decl(format!("cf{bits}"), OP_CONSTANT, Some(t), &[bits])
    }

    fn bool_const(&mut self, value: bool) -> u32 {
        let t = self.scalar(Ty::Bool);
        if value {
            self.decl("true".into(), OP_CONSTANT_TRUE, Some(t), &[])
        } else {
            self.decl("false".into(), OP_CONSTANT_FALSE, Some(t), &[])
        }
    }

    /// The block struct wrapping a runtime array of `elem`. Decorated once, on creation.
    fn block(&mut self, elem: Ty) -> u32 {
        let key = format!("block:{}", elem.name());
        if let Some(&id) = self.memo.get(&key) {
            return id;
        }
        let e = self.scalar(elem);
        let array = self.fresh();
        push_instr(&mut self.globals, OP_TYPE_RUNTIME_ARRAY, &[array, e]);
        push_instr(
            &mut self.annotations,
            OP_DECORATE,
            &[array, DEC_ARRAY_STRIDE, 4],
        );
        let strct = self.fresh();
        push_instr(&mut self.globals, OP_TYPE_STRUCT, &[strct, array]);
        push_instr(&mut self.annotations, OP_DECORATE, &[strct, DEC_BLOCK]);
        push_instr(
            &mut self.annotations,
            OP_MEMBER_DECORATE,
            &[strct, 0, DEC_OFFSET, 0],
        );
        self.memo.insert(key, strct);
        strct
    }

    /// A function-scope variable, declared at the top of `main`.
    fn local_var(&mut self, ty: Ty) -> u32 {
        let t = self.scalar(ty);
        let ptr = self.pointer(SC_FUNCTION, t);
        let id = self.fresh();
        push_instr(&mut self.var_decls, OP_VARIABLE, &[ptr, id, SC_FUNCTION]);
        id
    }

    fn new_local(&mut self, name: &str, ty: Ty) -> usize {
        let ptr = self.local_var(ty);
        self.locals.push(Local {
            name: name.to_owned(),
            ptr,
            ty,
        });
        self.locals.len() - 1
    }

    fn body_instr(&mut self, op: u16, operands: &[u32]) {
        push_instr(&mut self.body, op, operands);
    }

    /// An instruction with a result type. Returns the new result id.
    fn body_typed(&mut self, op: u16, result_type: u32, operands: &[u32]) -> u32 {
        let id = self.fresh();
        let mut ops = vec![result_type, id];
        ops.extend_from_slice(operands);
        push_instr(&mut self.body, op, &ops);
        id
    }

    fn place_label(&mut self, label: u32) {
        push_instr(&mut self.body, OP_LABEL, &[label]);
    }

    fn load(&mut self, ptr: u32, ty: Ty) -> u32 {
        let t = self.scalar(ty);
        self.body_typed(OP_LOAD, t, &[ptr])
    }

    fn store(&mut self, ptr: u32, value: u32) {
        self.body_instr(OP_STORE, &[ptr, value]);
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        self.locals.iter().rposition(|l| l.name == name)
    }

    fn find_buffer(&self, name: &str) -> Result<usize, ShaderError> {
        self.buffers
            .iter()
            .position(|b| b.name == name)
            .ok_or_else(|| self.err(format!("unknown buffer `{name}`")))
    }

    /// Pointer to `buffers[b][index]`.
    fn element_ptr(&mut self, b: usize, index: u32) -> u32 {
        let elem = self.buffers[b].elem;
        let var = self.buffers[b].var;
        let elem_t = self.scalar(elem);
        let ptr_t = self.pointer(SC_STORAGE_BUFFER, elem_t);
        let zero = self.u32_const(0);
        self.body_typed(OP_ACCESS_CHAIN, ptr_t, &[var, zero, index])
    }

    fn expect(&self, got: Ty, want: Ty, what: &str) -> Result<(), ShaderError> {
        if got == want {
            Ok(())
        } else {
            Err(self.err(format!(
                "{what} must be {}, found {}",
                want.name(),
                got.name()
            )))
        }
    }

    fn expr(&mut self, e: &Expr) -> Result<(u32, Ty), ShaderError> {
        match e {
            Expr::Float(v) => Ok((self.f32_const(*v), Ty::F32)),
            Expr::Uint(v) => Ok((self.u32_const(*v), Ty::U32)),
            Expr::Bool(v) => Ok((self.bool_const(*v), Ty::Bool)),
            Expr::Var(name) => {
                let i = self
                    .find_local(name)
                    .ok_or_else(|| self.err(format!("unknown variable `{name}`")))?;
                let (ptr, ty) = (self.locals[i].ptr, self.locals[i].ty);
                Ok((self.load(ptr, ty), ty))
            }
            Expr::Index(name, index) => {
                let b = self.find_buffer(name)?;
                let (idx, ity) = self.expr(index)?;
                self.expect(ity, Ty::U32, "buffer index")?;
                let ptr = self.element_ptr(b, idx);
                let ty = self.buffers[b].elem;
                Ok((self.load(ptr, ty), ty))
            }
            Expr::Len(name) => {
                let b = self.find_buffer(name)?;
                let var = self.buffers[b].var;
                let t = self.scalar(Ty::U32);
                Ok((self.body_typed(OP_ARRAY_LENGTH, t, &[var, 0]), Ty::U32))
            }
            Expr::Neg(inner) => {
                let (v, ty) = self.expr(inner)?;
                self.expect(ty, Ty::F32, "operand of unary `-`")?;
                let t = self.scalar(Ty::F32);
                Ok((self.body_typed(OP_FNEGATE, t, &[v]), Ty::F32))
            }
            Expr::Not(inner) => {
                let (v, ty) = self.expr(inner)?;
                self.expect(ty, Ty::Bool, "operand of `!`")?;
                let t = self.scalar(Ty::Bool);
                Ok((self.body_typed(OP_LOGICAL_NOT, t, &[v]), Ty::Bool))
            }
            Expr::Bin(op, lhs, rhs) => {
                let (a, ta) = self.expr(lhs)?;
                let (b, tb) = self.expr(rhs)?;
                if ta != tb {
                    return Err(self.err(format!(
                        "operands of this operator must have the same type, found {} and {}",
                        ta.name(),
                        tb.name()
                    )));
                }
                self.binary(*op, a, b, ta)
            }
        }
    }

    fn binary(&mut self, op: BinOp, a: u32, b: u32, ty: Ty) -> Result<(u32, Ty), ShaderError> {
        let bad = |g: &Gen| g.err(format!("operator not supported for {}", ty.name()));
        let arith = |g: &mut Gen, code: u16| -> (u32, Ty) {
            let t = g.scalar(ty);
            (g.body_typed(code, t, &[a, b]), ty)
        };
        let compare = |g: &mut Gen, code: u16| -> (u32, Ty) {
            let t = g.scalar(Ty::Bool);
            (g.body_typed(code, t, &[a, b]), Ty::Bool)
        };
        Ok(match (ty, op) {
            (Ty::F32, BinOp::Add) => arith(self, OP_FADD),
            (Ty::F32, BinOp::Sub) => arith(self, OP_FSUB),
            (Ty::F32, BinOp::Mul) => arith(self, OP_FMUL),
            (Ty::F32, BinOp::Div) => arith(self, OP_FDIV),
            (Ty::U32, BinOp::Add) => arith(self, OP_IADD),
            (Ty::U32, BinOp::Sub) => arith(self, OP_ISUB),
            (Ty::U32, BinOp::Mul) => arith(self, OP_IMUL),
            (Ty::U32, BinOp::Div) => arith(self, OP_UDIV),
            (Ty::F32, BinOp::Lt) => compare(self, OP_FORD_LT),
            (Ty::F32, BinOp::Le) => compare(self, OP_FORD_LE),
            (Ty::F32, BinOp::Gt) => compare(self, OP_FORD_GT),
            (Ty::F32, BinOp::Ge) => compare(self, OP_FORD_GE),
            (Ty::F32, BinOp::Eq) => compare(self, OP_FORD_EQ),
            (Ty::F32, BinOp::Ne) => compare(self, OP_FORD_NE),
            (Ty::U32, BinOp::Lt) => compare(self, OP_ULESS),
            (Ty::U32, BinOp::Le) => compare(self, OP_ULESS_EQ),
            (Ty::U32, BinOp::Gt) => compare(self, OP_UGREATER),
            (Ty::U32, BinOp::Ge) => compare(self, OP_UGREATER_EQ),
            (Ty::U32, BinOp::Eq) => compare(self, OP_IEQUAL),
            (Ty::U32, BinOp::Ne) => compare(self, OP_INOT_EQUAL),
            (Ty::Bool, BinOp::And) => compare(self, OP_LOGICAL_AND),
            (Ty::Bool, BinOp::Or) => compare(self, OP_LOGICAL_OR),
            _ => return Err(bad(self)),
        })
    }

    fn block_stmts(&mut self, stmts: &[Stmt]) -> Result<(), ShaderError> {
        let mark = self.locals.len();
        for s in stmts {
            self.stmt(s)?;
        }
        self.locals.truncate(mark);
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), ShaderError> {
        self.line = s.line;
        match &s.kind {
            StmtKind::Let(name, e) => {
                let (v, ty) = self.expr(e)?;
                let i = self.new_local(name, ty);
                let ptr = self.locals[i].ptr;
                self.store(ptr, v);
            }
            StmtKind::Assign(name, e) => {
                let (v, ty) = self.expr(e)?;
                let i = self
                    .find_local(name)
                    .ok_or_else(|| self.err(format!("unknown variable `{name}`")))?;
                let (ptr, want) = (self.locals[i].ptr, self.locals[i].ty);
                if want != ty {
                    return Err(self.err(format!(
                        "`{name}` is {} and cannot take a {} value",
                        want.name(),
                        ty.name()
                    )));
                }
                self.store(ptr, v);
            }
            StmtKind::Store(name, index, e) => {
                let b = self.find_buffer(name)?;
                let (idx, ity) = self.expr(index)?;
                self.expect(ity, Ty::U32, "buffer index")?;
                let (v, vty) = self.expr(e)?;
                let elem = self.buffers[b].elem;
                if vty != elem {
                    return Err(self.err(format!(
                        "`{name}` holds {} values, found {}",
                        elem.name(),
                        vty.name()
                    )));
                }
                let ptr = self.element_ptr(b, idx);
                self.store(ptr, v);
            }
            StmtKind::If(cond, then, els) => {
                let (c, cty) = self.expr(cond)?;
                self.expect(cty, Ty::Bool, "`if` condition")?;
                let then_l = self.fresh();
                let else_l = self.fresh();
                let merge = self.fresh();
                self.body_instr(OP_SELECTION_MERGE, &[merge, 0]);
                self.body_instr(OP_BRANCH_CONDITIONAL, &[c, then_l, else_l]);
                self.place_label(then_l);
                self.block_stmts(then)?;
                self.body_instr(OP_BRANCH, &[merge]);
                self.place_label(else_l);
                self.block_stmts(els)?;
                self.body_instr(OP_BRANCH, &[merge]);
                self.place_label(merge);
            }
            StmtKind::For(name, start, end, body) => {
                let (s0, sty) = self.expr(start)?;
                self.expect(sty, Ty::U32, "loop start")?;
                let (e0, ety) = self.expr(end)?;
                self.expect(ety, Ty::U32, "loop end")?;

                let mark = self.locals.len();
                // The end is evaluated once, into a hidden local the source cannot name.
                self.hidden += 1;
                let hidden_name = format!("%end{}", self.hidden);
                let end_i = self.new_local(&hidden_name, Ty::U32);
                let end_ptr = self.locals[end_i].ptr;
                self.store(end_ptr, e0);
                let var_i = self.new_local(name, Ty::U32);
                let var_ptr = self.locals[var_i].ptr;
                self.store(var_ptr, s0);

                let header = self.fresh();
                let check = self.fresh();
                let body_l = self.fresh();
                let cont = self.fresh();
                let merge = self.fresh();
                self.body_instr(OP_BRANCH, &[header]);

                self.place_label(header);
                self.body_instr(OP_LOOP_MERGE, &[merge, cont, 0]);
                self.body_instr(OP_BRANCH, &[check]);

                self.place_label(check);
                let i = self.load(var_ptr, Ty::U32);
                let n = self.load(end_ptr, Ty::U32);
                let bt = self.scalar(Ty::Bool);
                let more = self.body_typed(OP_ULESS, bt, &[i, n]);
                self.body_instr(OP_BRANCH_CONDITIONAL, &[more, body_l, merge]);

                self.place_label(body_l);
                self.block_stmts(body)?;
                self.body_instr(OP_BRANCH, &[cont]);

                self.place_label(cont);
                let i2 = self.load(var_ptr, Ty::U32);
                let one = self.u32_const(1);
                let ut = self.scalar(Ty::U32);
                let next = self.body_typed(OP_IADD, ut, &[i2, one]);
                self.store(var_ptr, next);
                self.body_instr(OP_BRANCH, &[header]);

                self.place_label(merge);
                self.locals.truncate(mark);
            }
        }
        Ok(())
    }

    fn assemble(&mut self, program: &Program, main_id: u32, entry: u32) -> Vec<u32> {
        let void = self.void();
        let fn_type = self.decl("fn-void".into(), OP_TYPE_FUNCTION, None, &[void]);

        // Header: magic, version, generator (0), bound (patched at the end), schema (0).
        let mut m = vec![MAGIC, VERSION, 0, 0, 0];
        push_instr(&mut m, OP_CAPABILITY, &[CAP_SHADER]);
        push_instr(
            &mut m,
            OP_MEMORY_MODEL,
            &[ADDRESSING_LOGICAL, MEMORY_GLSL450],
        );
        let mut entry_ops = vec![EXEC_GL_COMPUTE, main_id];
        entry_ops.extend(string_words("main"));
        entry_ops.push(self.input_var);
        push_instr(&mut m, OP_ENTRY_POINT, &entry_ops);
        push_instr(
            &mut m,
            OP_EXECUTION_MODE,
            &[main_id, EXEC_MODE_LOCAL_SIZE, program.workgroup, 1, 1],
        );
        m.extend_from_slice(&self.annotations);
        m.extend_from_slice(&self.globals);
        push_instr(&mut m, OP_FUNCTION, &[void, main_id, 0, fn_type]);
        push_instr(&mut m, OP_LABEL, &[entry]);
        m.extend_from_slice(&self.var_decls);
        m.extend_from_slice(&self.body);
        push_instr(&mut m, OP_RETURN, &[]);
        push_instr(&mut m, OP_FUNCTION_END, &[]);
        m[3] = self.next_id;
        m
    }
}

/// Compile a parsed program to SPIR-V words.
pub(crate) fn generate(program: &Program) -> Result<Vec<u32>, ShaderError> {
    let mut g = Gen {
        next_id: 1,
        annotations: Vec::new(),
        globals: Vec::new(),
        memo: HashMap::new(),
        body: Vec::new(),
        var_decls: Vec::new(),
        locals: Vec::new(),
        buffers: Vec::new(),
        input_var: 0,
        line: 1,
        hidden: 0,
    };

    // Buffers: one storage buffer per declaration, bound in order.
    for (binding, (name, elem)) in program.buffers.iter().enumerate() {
        let elem = Ty::from(*elem);
        let strct = g.block(elem);
        let ptr = g.pointer(SC_STORAGE_BUFFER, strct);
        let var = g.fresh();
        push_instr(&mut g.globals, OP_VARIABLE, &[ptr, var, SC_STORAGE_BUFFER]);
        push_instr(
            &mut g.annotations,
            OP_DECORATE,
            &[var, DEC_DESCRIPTOR_SET, 0],
        );
        push_instr(
            &mut g.annotations,
            OP_DECORATE,
            &[var, DEC_BINDING, binding as u32],
        );
        g.buffers.push(Buffer {
            name: name.clone(),
            elem,
            var,
        });
    }

    // The invocation id built-in.
    let v3 = g.vec3u();
    let input_ptr = g.pointer(SC_INPUT, v3);
    let input_var = g.fresh();
    push_instr(
        &mut g.globals,
        OP_VARIABLE,
        &[input_ptr, input_var, SC_INPUT],
    );
    push_instr(
        &mut g.annotations,
        OP_DECORATE,
        &[input_var, DEC_BUILTIN, BUILTIN_GLOBAL_INVOCATION_ID],
    );
    g.input_var = input_var;

    let main_id = g.fresh();
    let entry = g.fresh();

    // Prologue: the invocation index, from component 0 of GlobalInvocationId.
    let id_local = g.new_local(&program.id_name, Ty::U32);
    let gid = g.body_typed(OP_LOAD, v3, &[input_var]);
    let u = g.scalar(Ty::U32);
    let x = g.body_typed(OP_COMPOSITE_EXTRACT, u, &[gid, 0]);
    let id_ptr = g.locals[id_local].ptr;
    g.store(id_ptr, x);

    for stmt in &program.body {
        g.stmt(stmt)?;
    }
    Ok(g.assemble(program, main_id, entry))
}
