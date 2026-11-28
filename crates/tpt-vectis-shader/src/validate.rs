// SPDX-License-Identifier: MIT OR Apache-2.0
//! Structural and type validation of the SPIR-V that [`crate::compile`] emits.
//!
//! This checks the rules the code generator must follow, independently of the reference
//! interpreter (which executes code without checking types):
//! * the header is well formed, and every id is defined exactly once and below the bound;
//! * every value use refers to an earlier definition, except in decorations and entry points;
//! * typed instructions have operands and results of the types the spec requires;
//! * each basic block ends in exactly one terminator, and merge instructions sit directly before
//!   their branch;
//! * function-local variables appear at the top of the entry block;
//! * every branch target is a label in the same function.
//!
//! It handles only the opcodes the code generator emits. An unknown opcode is an error.

use std::collections::{HashMap, HashSet};

use crate::codegen::*;

/// What a type id denotes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ty {
    Void,
    Bool,
    Int,
    Float,
    Vector { component: u32, count: u32 },
    Pointer { class: u32, pointee: u32 },
    RuntimeArray { elem: u32 },
    Struct { members: Vec<u32> },
    Function { ret: u32, params: Vec<u32> },
}

/// Why a module is invalid. `word` is the index of the offending instruction's first word.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid SPIR-V at word {word}: {message}")]
pub struct ValidationError {
    /// Index of the offending instruction's first word.
    pub word: usize,
    /// What is wrong.
    pub message: String,
}

/// One decoded instruction.
#[derive(Clone, Copy)]
struct Inst<'a> {
    at: usize,
    op: u16,
    ops: &'a [u32],
}

fn decode(words: &[u32]) -> Result<Vec<Inst<'_>>, ValidationError> {
    if words.len() < 5 {
        return Err(err(0, "shorter than the five-word header"));
    }
    let mut out = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = (words[i] & 0xffff) as u16;
        if count == 0 || i + count > words.len() {
            return Err(err(i, "instruction length runs past the end of the module"));
        }
        out.push(Inst {
            at: i,
            op,
            ops: &words[i + 1..i + count],
        });
        i += count;
    }
    Ok(out)
}

fn err(word: usize, message: impl Into<String>) -> ValidationError {
    ValidationError {
        word,
        message: message.into(),
    }
}

/// Which operands of an instruction are value or type uses that must already be defined.
/// Returns `(result id index, result type index)` for the instruction's own results, if any.
struct Shape {
    result: Option<usize>,
}

fn shape(op: u16) -> Option<Shape> {
    let s = |_result_type: Option<usize>, r: Option<usize>| Some(Shape { result: r });
    match op {
        OP_TYPE_VOID
        | OP_TYPE_BOOL
        | OP_TYPE_INT
        | OP_TYPE_FLOAT
        | OP_TYPE_VECTOR
        | OP_TYPE_RUNTIME_ARRAY
        | OP_TYPE_STRUCT
        | OP_TYPE_POINTER
        | OP_TYPE_FUNCTION => s(None, Some(0)),
        OP_CONSTANT | OP_VARIABLE | OP_LOAD | OP_ACCESS_CHAIN | OP_ARRAY_LENGTH
        | OP_COMPOSITE_EXTRACT | OP_FNEGATE | OP_IADD | OP_FADD | OP_ISUB | OP_FSUB | OP_IMUL
        | OP_FMUL | OP_UDIV | OP_FDIV | OP_IEQUAL | OP_INOT_EQUAL | OP_UGREATER
        | OP_UGREATER_EQ | OP_ULESS | OP_ULESS_EQ | OP_FORD_EQ | OP_FORD_NE | OP_FORD_LT
        | OP_FORD_GT | OP_FORD_LE | OP_FORD_GE | OP_LOGICAL_OR | OP_LOGICAL_AND
        | OP_LOGICAL_NOT | OP_FUNCTION => s(Some(0), Some(1)),
        OP_CONSTANT_TRUE | OP_CONSTANT_FALSE => s(Some(0), Some(1)),
        OP_LABEL => s(None, Some(0)),
        OP_CAPABILITY
        | OP_MEMORY_MODEL
        | OP_ENTRY_POINT
        | OP_EXECUTION_MODE
        | OP_DECORATE
        | OP_MEMBER_DECORATE
        | OP_STORE
        | OP_BRANCH
        | OP_BRANCH_CONDITIONAL
        | OP_SELECTION_MERGE
        | OP_LOOP_MERGE
        | OP_RETURN
        | OP_FUNCTION_END => s(None, None),
        _ => None,
    }
}

/// Validate a SPIR-V module emitted by this crate. Returns the first problem found.
pub fn validate(words: &[u32]) -> Result<(), ValidationError> {
    if words[0..1] != [MAGIC] {
        return Err(err(0, "missing SPIR-V magic number"));
    }
    if words[1] != VERSION {
        return Err(err(1, "not SPIR-V 1.3"));
    }
    let bound = words[3];
    if bound == 0 {
        return Err(err(3, "bound is zero"));
    }
    let insts = decode(words)?;

    // Pass 1: collect definitions and types, check ids are unique and below the bound.
    let mut types: HashMap<u32, Ty> = HashMap::new();
    let mut value_type: HashMap<u32, u32> = HashMap::new();
    let mut defined: HashSet<u32> = HashSet::new();
    let mut constants: HashMap<u32, u32> = HashMap::new(); // constant id -> its value (u32 consts)
    for inst in &insts {
        let Some(sh) = shape(inst.op) else {
            return Err(err(
                inst.at,
                format!("opcode {} is not one this validator knows", inst.op),
            ));
        };
        if let Some(r) = sh.result {
            let id = inst.ops[r];
            if id == 0 || id >= bound {
                return Err(err(
                    inst.at,
                    format!("result id {id} is outside the bound {bound}"),
                ));
            }
            if !defined.insert(id) {
                return Err(err(inst.at, format!("id {id} is defined twice")));
            }
        }
        match inst.op {
            OP_TYPE_VOID => {
                types.insert(inst.ops[0], Ty::Void);
            }
            OP_TYPE_BOOL => {
                types.insert(inst.ops[0], Ty::Bool);
            }
            OP_TYPE_INT => {
                if inst.ops[1] != 32 {
                    return Err(err(inst.at, "only 32-bit integers are used"));
                }
                types.insert(inst.ops[0], Ty::Int);
            }
            OP_TYPE_FLOAT => {
                if inst.ops[1] != 32 {
                    return Err(err(inst.at, "only 32-bit floats are used"));
                }
                types.insert(inst.ops[0], Ty::Float);
            }
            OP_TYPE_VECTOR => {
                let component = inst.ops[1];
                let count = inst.ops[2];
                require_type(&types, component, inst.at, "vector component")?;
                types.insert(inst.ops[0], Ty::Vector { component, count });
            }
            OP_TYPE_POINTER => {
                let pointee = inst.ops[2];
                require_type(&types, pointee, inst.at, "pointer target")?;
                types.insert(
                    inst.ops[0],
                    Ty::Pointer {
                        class: inst.ops[1],
                        pointee,
                    },
                );
            }
            OP_TYPE_RUNTIME_ARRAY => {
                require_type(&types, inst.ops[1], inst.at, "array element")?;
                types.insert(inst.ops[0], Ty::RuntimeArray { elem: inst.ops[1] });
            }
            OP_TYPE_STRUCT => {
                let members = inst.ops[1..].to_vec();
                for m in &members {
                    require_type(&types, *m, inst.at, "struct member")?;
                }
                types.insert(inst.ops[0], Ty::Struct { members });
            }
            OP_TYPE_FUNCTION => {
                let ret = inst.ops[1];
                require_type(&types, ret, inst.at, "function return")?;
                types.insert(
                    inst.ops[0],
                    Ty::Function {
                        ret,
                        params: inst.ops[2..].to_vec(),
                    },
                );
            }
            OP_CONSTANT => {
                require_type(&types, inst.ops[0], inst.at, "constant type")?;
                value_type.insert(inst.ops[1], inst.ops[0]);
                constants.insert(inst.ops[1], inst.ops[2]);
            }
            OP_CONSTANT_TRUE | OP_CONSTANT_FALSE => {
                value_type.insert(inst.ops[1], inst.ops[0]);
            }
            _ => {}
        }
    }

    // Pass 2: operands, result types, and per-opcode type rules, in instruction order.
    let mut labels_in_fn: HashSet<u32> = HashSet::new();
    let mut branch_targets: Vec<(usize, u32)> = Vec::new();
    let mut fn_ret: Option<u32> = None;
    let mut in_fn = false;
    let mut block_open = false;
    let mut first_block = false;
    let mut seen_non_var = false;
    let mut pending_merge: Option<usize> = None;

    for inst in &insts {
        let at = inst.at;
        let ops = inst.ops;
        // A merge must be followed directly by a branch.
        if let Some(m) = pending_merge.take() {
            if !matches!(inst.op, OP_BRANCH | OP_BRANCH_CONDITIONAL) {
                return Err(err(
                    m,
                    "merge instruction is not directly followed by a branch",
                ));
            }
        }
        match inst.op {
            OP_FUNCTION => {
                if in_fn {
                    return Err(err(at, "nested function"));
                }
                in_fn = true;
                let fty = ops[3];
                match types.get(&fty) {
                    Some(Ty::Function { ret, .. }) => fn_ret = Some(*ret),
                    _ => return Err(err(at, "function type is not a function type")),
                }
                value_type.insert(ops[1], ops[0]);
                labels_in_fn.clear();
                branch_targets.clear();
                block_open = false;
                first_block = false;
                seen_non_var = false;
            }
            OP_FUNCTION_END => {
                if block_open {
                    return Err(err(at, "function ends inside a block"));
                }
                for (w, t) in &branch_targets {
                    if !labels_in_fn.contains(t) {
                        return Err(err(
                            *w,
                            format!("branch to {t}, which is not a label in this function"),
                        ));
                    }
                }
                in_fn = false;
            }
            OP_LABEL => {
                if !in_fn {
                    return Err(err(at, "label outside a function"));
                }
                if block_open {
                    return Err(err(
                        at,
                        "block does not end with a terminator before this label",
                    ));
                }
                labels_in_fn.insert(ops[0]);
                block_open = true;
                first_block = !labels_in_fn.is_empty() && labels_in_fn.len() == 1;
                if first_block {
                    seen_non_var = false;
                }
            }
            _ if !in_fn => {
                // Global declarations: no block structure applies.
            }
            _ => {
                if !block_open {
                    return Err(err(at, "instruction outside a block"));
                }
                let is_var = inst.op == OP_VARIABLE;
                if is_var && first_block && seen_non_var {
                    return Err(err(
                        at,
                        "function variable declared after other instructions in the entry block",
                    ));
                }
                if !is_var && first_block {
                    seen_non_var = true;
                }
            }
        }

        match inst.op {
            OP_VARIABLE => {
                let ptr_ty = ops[0];
                let Some(Ty::Pointer { class, .. }) = types.get(&ptr_ty) else {
                    return Err(err(at, "variable type is not a pointer"));
                };
                if *class != ops[2] {
                    return Err(err(
                        at,
                        "variable storage class does not match its pointer type",
                    ));
                }
                value_type.insert(ops[1], ptr_ty);
            }
            OP_LOAD => {
                let pointee = match types.get(&value_type_of_ptr(&value_type, ops[2], at)?) {
                    Some(Ty::Pointer { pointee, .. }) => *pointee,
                    _ => return Err(err(at, "load from a non-pointer")),
                };
                if pointee != ops[0] {
                    return Err(err(at, "load result type differs from the pointee type"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_STORE => {
                let want = match types.get(&value_type_of_ptr(&value_type, ops[0], at)?) {
                    Some(Ty::Pointer { pointee, .. }) => *pointee,
                    _ => return Err(err(at, "store to a non-pointer")),
                };
                let have = check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[1],
                    &|_| true,
                    "stored value",
                )?;
                if have != want {
                    return Err(err(at, "stored value type differs from the pointee type"));
                }
            }
            OP_ACCESS_CHAIN => {
                // Base must be a pointer; result is a pointer to the element type.
                let base_ptr = value_type_of_ptr(&value_type, ops[2], at)?;
                let (class, pointee) = match types.get(&base_ptr) {
                    Some(Ty::Pointer { class, pointee }) => (*class, *pointee),
                    _ => return Err(err(at, "access chain base is not a pointer")),
                };
                // Walk struct -> runtime array -> element for the given indices.
                let mut current = pointee;
                for idx in &ops[3..] {
                    current = match types.get(&current) {
                        Some(Ty::Struct { members }) => {
                            let member = constants
                                .get(idx)
                                .ok_or_else(|| err(at, "struct access needs a constant index"))?;
                            *members
                                .get(*member as usize)
                                .ok_or_else(|| err(at, "struct member index out of range"))?
                        }
                        Some(Ty::RuntimeArray { elem }) => *elem,
                        _ => return Err(err(at, "access chain steps into a scalar")),
                    };
                }
                let result_ptr_ty = ops[0];
                match types.get(&result_ptr_ty) {
                    Some(Ty::Pointer {
                        class: rc,
                        pointee: rp,
                    }) if *rc == class && *rp == current => {}
                    _ => {
                        return Err(err(
                            at,
                            "access chain result type does not match the element",
                        ))
                    }
                }
                value_type.insert(ops[1], result_ptr_ty);
            }
            OP_ARRAY_LENGTH => {
                let ptr = value_type_of_ptr(&value_type, ops[2], at)?;
                let Some(Ty::Pointer { pointee, .. }) = types.get(&ptr) else {
                    return Err(err(at, "array length of a non-pointer"));
                };
                match types.get(pointee) {
                    Some(Ty::Struct { members }) => {
                        let arr = members.get(ops[3] as usize).copied().unwrap_or(u32::MAX);
                        if !matches!(types.get(&arr), Some(Ty::RuntimeArray { .. })) {
                            return Err(err(at, "array length member is not a runtime array"));
                        }
                    }
                    _ => return Err(err(at, "array length of something that is not a struct")),
                }
                if !matches!(types.get(&ops[0]), Some(Ty::Int)) {
                    return Err(err(at, "array length result is not an integer"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_COMPOSITE_EXTRACT => {
                let comp_ty = check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| matches!(t, Ty::Vector { .. }),
                    "extract source",
                )?;
                let Some(Ty::Vector { component, count }) = types.get(&comp_ty) else {
                    unreachable!("checked above");
                };
                if ops[3] >= *count {
                    return Err(err(at, "extract index is out of range"));
                }
                if *component != ops[0] {
                    return Err(err(
                        at,
                        "extract result type differs from the component type",
                    ));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_FNEGATE => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Float,
                    "negated value",
                )?;
                value_type.insert(ops[1], ops[0]);
            }
            OP_LOGICAL_NOT => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Bool,
                    "logical operand",
                )?;
                value_type.insert(ops[1], ops[0]);
            }
            OP_FADD | OP_FSUB | OP_FMUL | OP_FDIV => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Float,
                    "float operand",
                )?;
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[3],
                    &|t| *t == Ty::Float,
                    "float operand",
                )?;
                if !matches!(types.get(&ops[0]), Some(Ty::Float)) {
                    return Err(err(at, "float operation result is not a float"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_IADD | OP_ISUB | OP_IMUL | OP_UDIV => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Int,
                    "integer operand",
                )?;
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[3],
                    &|t| *t == Ty::Int,
                    "integer operand",
                )?;
                if !matches!(types.get(&ops[0]), Some(Ty::Int)) {
                    return Err(err(at, "integer operation result is not an integer"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_FORD_EQ | OP_FORD_NE | OP_FORD_LT | OP_FORD_GT | OP_FORD_LE | OP_FORD_GE => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Float,
                    "float comparison",
                )?;
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[3],
                    &|t| *t == Ty::Float,
                    "float comparison",
                )?;
                if !matches!(types.get(&ops[0]), Some(Ty::Bool)) {
                    return Err(err(at, "comparison result is not a bool"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_IEQUAL | OP_INOT_EQUAL | OP_UGREATER | OP_UGREATER_EQ | OP_ULESS | OP_ULESS_EQ => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Int,
                    "integer comparison",
                )?;
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[3],
                    &|t| *t == Ty::Int,
                    "integer comparison",
                )?;
                if !matches!(types.get(&ops[0]), Some(Ty::Bool)) {
                    return Err(err(at, "comparison result is not a bool"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_LOGICAL_AND | OP_LOGICAL_OR => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[2],
                    &|t| *t == Ty::Bool,
                    "logical operand",
                )?;
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[3],
                    &|t| *t == Ty::Bool,
                    "logical operand",
                )?;
                if !matches!(types.get(&ops[0]), Some(Ty::Bool)) {
                    return Err(err(at, "logical result is not a bool"));
                }
                value_type.insert(ops[1], ops[0]);
            }
            OP_LABEL => {}
            OP_BRANCH => {
                branch_targets.push((at, ops[0]));
                block_open = false;
            }
            OP_BRANCH_CONDITIONAL => {
                check_value(
                    &defined,
                    &value_type,
                    &types,
                    at,
                    ops[0],
                    &|t| *t == Ty::Bool,
                    "branch condition",
                )?;
                branch_targets.push((at, ops[1]));
                branch_targets.push((at, ops[2]));
                block_open = false;
            }
            OP_RETURN => {
                if fn_ret != Some(types_void_id(&types)) {
                    return Err(err(at, "return in a function that does not return void"));
                }
                block_open = false;
            }
            OP_SELECTION_MERGE | OP_LOOP_MERGE => {
                pending_merge = Some(at);
            }
            _ => {}
        }
    }
    if let Some(m) = pending_merge {
        return Err(err(m, "merge instruction at the end of the module"));
    }
    if in_fn {
        return Err(err(words.len(), "function is not closed"));
    }
    Ok(())
}

fn require_type(
    types: &HashMap<u32, Ty>,
    id: u32,
    at: usize,
    what: &str,
) -> Result<(), ValidationError> {
    if types.contains_key(&id) {
        Ok(())
    } else {
        Err(err(
            at,
            format!("{what} {id} is not a type defined before use"),
        ))
    }
}

fn value_type_of_ptr(
    values: &HashMap<u32, u32>,
    id: u32,
    at: usize,
) -> Result<u32, ValidationError> {
    values
        .get(&id)
        .copied()
        .ok_or_else(|| err(at, format!("pointer id {id} is not a value of known type")))
}

fn types_void_id(types: &HashMap<u32, Ty>) -> u32 {
    types
        .iter()
        .find(|(_, t)| **t == Ty::Void)
        .map_or(u32::MAX, |(id, _)| *id)
}

/// A value use: the id must be defined, be a value, and have a type that `want` accepts.
fn check_value(
    defined: &HashSet<u32>,
    value_type: &HashMap<u32, u32>,
    types: &HashMap<u32, Ty>,
    at: usize,
    id: u32,
    want: &dyn Fn(&Ty) -> bool,
    what: &str,
) -> Result<u32, ValidationError> {
    if !defined.contains(&id) {
        return Err(err(
            at,
            format!("{what} id {id} is used before it is defined"),
        ));
    }
    let ty = value_type
        .get(&id)
        .ok_or_else(|| err(at, format!("{what} id {id} is not a value")))?;
    let t = types
        .get(ty)
        .ok_or_else(|| err(at, format!("{what} has no type")))?;
    if !want(t) {
        return Err(err(at, format!("{what} has the wrong type")));
    }
    Ok(*ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile;

    const DOUBLE: &str = "buffer data: f32[];
        buffer out: f32[];
        workgroup 1;
        fn main(id: u32) {
            if id < len(data) {
                out[id] = data[id] * 2.0;
            }
        }";

    const LOOPS: &str = "buffer data: f32[];
        buffer out: f32[];
        workgroup 1;
        fn main(id: u32) {
            let acc = 0.0;
            for k in 0..id {
                acc = acc + data[k];
            }
            out[id] = acc;
        }";

    /// Index of the first instruction with opcode `op`.
    fn find(words: &[u32], op: u16) -> usize {
        let insts = decode(words).unwrap();
        insts
            .iter()
            .find(|i| i.op == op)
            .expect("opcode present")
            .at
    }

    #[test]
    fn every_compiled_program_validates() {
        for src in [DOUBLE, LOOPS] {
            let words = compile(src).unwrap();
            validate(&words).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    #[test]
    fn a_float_op_on_integers_is_rejected() {
        // DOUBLE multiplies two floats with OpFMul. Turn it into OpIMul, which needs integers.
        let mut words = compile(DOUBLE).unwrap();
        let at = find(&words, OP_FMUL);
        words[at] = (words[at] & 0xffff_0000) | u32::from(OP_IMUL);
        let e = validate(&words).unwrap_err();
        assert!(e.message.contains("integer operand"), "{e}");
    }

    #[test]
    fn a_branch_to_a_missing_label_is_rejected() {
        let mut words = compile(DOUBLE).unwrap();
        let at = find(&words, OP_BRANCH);
        words[at + 1] = words[3] - 1; // the bound minus one is never a label here
        let e = validate(&words).unwrap_err();
        assert!(
            e.message.contains("not a label")
                || e.message.contains("outside the bound")
                || e.message.contains("not defined"),
            "{e}"
        );
    }

    #[test]
    fn a_store_of_the_wrong_type_is_rejected() {
        // Store the pointer itself as the value: a pointer is not the element type.
        let mut words = compile(DOUBLE).unwrap();
        let at = find(&words, OP_STORE);
        words[at + 2] = words[at + 1];
        let e = validate(&words).unwrap_err();
        assert!(e.message.contains("stored value"), "{e}");
    }

    #[test]
    fn an_undefined_id_is_rejected() {
        let mut words = compile(DOUBLE).unwrap();
        let at = find(&words, OP_LOAD);
        words[at + 3] = words[3] - 1;
        assert!(validate(&words).is_err());
    }

    #[test]
    fn an_unknown_opcode_is_rejected() {
        let mut words = compile(DOUBLE).unwrap();
        let at = find(&words, OP_FUNCTION_END);
        words[at] = (words[at] & 0xffff_0000) | 0x7fff;
        let e = validate(&words).unwrap_err();
        assert!(e.message.contains("not one this validator knows"), "{e}");
    }

    #[test]
    fn a_truncated_module_is_rejected() {
        let words = compile(DOUBLE).unwrap();
        assert!(validate(&words[..words.len() - 1]).is_err());
        assert!(validate(&words[..4]).is_err());
    }
}
