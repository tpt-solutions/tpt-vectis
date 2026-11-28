// SPDX-License-Identifier: MIT OR Apache-2.0
//! Nova Driver IR (NDR-IR), DESIGN.md section 11, phase 1.
//!
//! A driver program is a small, deliberately limited language:
//! * Registers are f64 values. There are no pointers, no strings-as-code, and no I/O.
//! * Components are touched only through declared `reads`, `writes`, and `emits`.
//! * Loops have constant bounds, so every program terminates.
//! * Execution is metered. A static cost bound must fit the declared fuel budget, and the
//!   interpreter enforces the same budget at run time.
//! * Written values must be finite.
//!
//! The validator refuses anything outside these rules. The interpreter validates before it runs.
//!
//! Programs can be written as JSON (the [`Program`] serde form) or in the text language in
//! [`text`], which compiles to the same form.

pub mod text;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Largest allowed loop count.
pub const MAX_LOOP_COUNT: u32 = 1024;
/// Deepest allowed loop nesting.
pub const MAX_NESTING: usize = 4;
/// Number of registers a program may use (indices `0..MAX_REGISTERS`).
pub const MAX_REGISTERS: u16 = 64;

/// A component field, for example `Transform.position`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Component name.
    pub component: String,
    /// Field name within the component.
    pub field: String,
}

impl Field {
    /// Construct a field reference.
    pub fn new(component: impl Into<String>, field: impl Into<String>) -> Self {
        Self {
            component: component.into(),
            field: field.into(),
        }
    }
}

impl std::fmt::Display for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.component, self.field)
    }
}

/// One instruction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// `dst = value`.
    Const { dst: u16, value: f64 },
    /// `dst = component.field`. The field must be declared in `reads`.
    Read {
        dst: u16,
        component: String,
        field: String,
    },
    /// `component.field = src`. The field must be declared in `writes`. The value must be finite.
    Write {
        component: String,
        field: String,
        src: u16,
    },
    /// `dst = a + b`.
    Add { dst: u16, a: u16, b: u16 },
    /// `dst = a - b`.
    Sub { dst: u16, a: u16, b: u16 },
    /// `dst = a * b`.
    Mul { dst: u16, a: u16, b: u16 },
    /// `dst = a / b`. A zero divisor is a run-time error.
    Div { dst: u16, a: u16, b: u16 },
    /// Run `body` exactly `count` times. `count` is a constant, so the loop is bounded.
    Loop { count: u32, body: Vec<Op> },
    /// Emit `src` as the event `event`. The event must be declared in `emits`.
    Emit { event: String, src: u16 },
}

/// A complete driver program with its declared capabilities and budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// Program name, usually the driver id.
    pub name: String,
    /// Fields the program may read.
    #[serde(default)]
    pub reads: Vec<Field>,
    /// Fields the program may write.
    #[serde(default)]
    pub writes: Vec<Field>,
    /// Event names the program may emit.
    #[serde(default)]
    pub emits: Vec<String>,
    /// Maximum number of metered steps for one run.
    pub fuel: u64,
    /// Instructions, executed in order.
    pub ops: Vec<Op>,
}

/// Static cost estimate, in metered steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost(pub u64);

/// Validation failures. All problems found are reported together.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid NDR program: {}", .0.join("; "))]
pub struct ValidationError(pub Vec<String>);

/// Check a program against the NDR-IR rules. Returns its static cost when valid.
pub fn validate(program: &Program) -> Result<Cost, ValidationError> {
    let mut issues = Vec::new();
    if program.name.trim().is_empty() {
        issues.push("program name must not be empty".to_owned());
    }
    if program.fuel == 0 {
        issues.push("fuel budget must be at least 1".to_owned());
    }
    let reads: BTreeSet<&Field> = program.reads.iter().collect();
    let writes: BTreeSet<&Field> = program.writes.iter().collect();
    let emits: BTreeSet<&str> = program.emits.iter().map(String::as_str).collect();

    let mut defined = BTreeSet::new();
    check_ops(
        &program.ops,
        0,
        &mut defined,
        &reads,
        &writes,
        &emits,
        &mut issues,
    );

    let cost = static_cost(&program.ops);
    if cost > program.fuel {
        issues.push(format!(
            "static cost {cost} exceeds the fuel budget {}",
            program.fuel
        ));
    }
    if issues.is_empty() {
        Ok(Cost(cost))
    } else {
        Err(ValidationError(issues))
    }
}

fn check_ops(
    ops: &[Op],
    depth: usize,
    defined: &mut BTreeSet<u16>,
    reads: &BTreeSet<&Field>,
    writes: &BTreeSet<&Field>,
    emits: &BTreeSet<&str>,
    issues: &mut Vec<String>,
) {
    if depth > MAX_NESTING {
        issues.push(format!("loops nested deeper than {MAX_NESTING}"));
        return;
    }
    let use_reg = |r: u16, defined: &BTreeSet<u16>, issues: &mut Vec<String>| {
        if r >= MAX_REGISTERS {
            issues.push(format!(
                "register r{r} is out of range (max {})",
                MAX_REGISTERS - 1
            ));
        } else if !defined.contains(&r) {
            issues.push(format!("register r{r} is read before it is set"));
        }
    };
    for op in ops {
        match op {
            Op::Const { dst, .. } => {
                if *dst >= MAX_REGISTERS {
                    issues.push(format!("register r{dst} is out of range"));
                }
                defined.insert(*dst);
            }
            Op::Read {
                dst,
                component,
                field,
            } => {
                if !reads.contains(&Field::new(component, field)) {
                    issues.push(format!("read of {component}.{field} is not declared"));
                }
                if *dst >= MAX_REGISTERS {
                    issues.push(format!("register r{dst} is out of range"));
                }
                defined.insert(*dst);
            }
            Op::Write {
                component,
                field,
                src,
            } => {
                if !writes.contains(&Field::new(component, field)) {
                    issues.push(format!("write to {component}.{field} is not declared"));
                }
                use_reg(*src, defined, issues);
            }
            Op::Add { dst, a, b }
            | Op::Sub { dst, a, b }
            | Op::Mul { dst, a, b }
            | Op::Div { dst, a, b } => {
                use_reg(*a, defined, issues);
                use_reg(*b, defined, issues);
                if *dst >= MAX_REGISTERS {
                    issues.push(format!("register r{dst} is out of range"));
                }
                defined.insert(*dst);
            }
            Op::Loop { count, body } => {
                if *count > MAX_LOOP_COUNT {
                    issues.push(format!(
                        "loop count {count} exceeds the limit {MAX_LOOP_COUNT}"
                    ));
                }
                // Registers set inside a loop body are not visible after the loop.
                let mut inner = defined.clone();
                check_ops(body, depth + 1, &mut inner, reads, writes, emits, issues);
            }
            Op::Emit { event, src } => {
                if !emits.contains(event.as_str()) {
                    issues.push(format!("emit of `{event}` is not declared"));
                }
                use_reg(*src, defined, issues);
            }
        }
    }
}

/// Worst-case metered steps: one per op, and a loop costs its count times its body plus one.
fn static_cost(ops: &[Op]) -> u64 {
    ops.iter()
        .map(|op| match op {
            Op::Loop { count, body } => u64::from(*count) * (static_cost(body) + 1) + 1,
            _ => 1,
        })
        .sum()
}

/// Values the program can observe and change during a run.
pub trait Environment {
    /// Current value of a field, or `None` if the world does not have it.
    fn read(&self, field: &Field) -> Option<f64>;
    /// Set a field.
    fn write(&mut self, field: &Field, value: f64);
    /// Emit an event.
    fn emit(&mut self, event: &str, value: f64);
}

/// In-memory environment for tests and dry runs.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MemoryEnv {
    /// Field values.
    pub fields: BTreeMap<Field, f64>,
    /// Emitted events, in order.
    pub events: Vec<(String, f64)>,
}

impl Environment for MemoryEnv {
    fn read(&self, field: &Field) -> Option<f64> {
        self.fields.get(field).copied()
    }

    fn write(&mut self, field: &Field, value: f64) {
        self.fields.insert(field.clone(), value);
    }

    fn emit(&mut self, event: &str, value: f64) {
        self.events.push((event.to_owned(), value));
    }
}

/// Run-time failures.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RunError {
    /// The program did not validate.
    #[error(transparent)]
    Invalid(#[from] ValidationError),
    /// The step budget ran out.
    #[error("fuel exhausted after {0} steps")]
    OutOfFuel(u64),
    /// A declared field is missing from the environment.
    #[error("field {0} is missing from the environment")]
    MissingField(Field),
    /// Division by zero.
    #[error("division by zero")]
    DivideByZero,
    /// A write would store a NaN or infinity.
    #[error("non-finite value written to {0}")]
    NonFinite(Field),
}

/// What a successful run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// Metered steps used.
    pub steps: u64,
}

/// Validate, then run `program` against `env`.
pub fn run(program: &Program, env: &mut dyn Environment) -> Result<RunReport, RunError> {
    validate(program)?;
    let mut machine = Machine {
        regs: [0.0; MAX_REGISTERS as usize],
        fuel_left: program.fuel,
        used: 0,
    };
    machine.exec(&program.ops, env)?;
    Ok(RunReport {
        steps: machine.used,
    })
}

struct Machine {
    regs: [f64; MAX_REGISTERS as usize],
    fuel_left: u64,
    used: u64,
}

impl Machine {
    fn tick(&mut self) -> Result<(), RunError> {
        if self.fuel_left == 0 {
            return Err(RunError::OutOfFuel(self.used));
        }
        self.fuel_left -= 1;
        self.used += 1;
        Ok(())
    }

    fn exec(&mut self, ops: &[Op], env: &mut dyn Environment) -> Result<(), RunError> {
        for op in ops {
            self.tick()?;
            match op {
                Op::Const { dst, value } => self.regs[*dst as usize] = *value,
                Op::Read {
                    dst,
                    component,
                    field,
                } => {
                    let f = Field::new(component, field);
                    self.regs[*dst as usize] = env.read(&f).ok_or(RunError::MissingField(f))?;
                }
                Op::Write {
                    component,
                    field,
                    src,
                } => {
                    let f = Field::new(component, field);
                    let v = self.regs[*src as usize];
                    if !v.is_finite() {
                        return Err(RunError::NonFinite(f));
                    }
                    env.write(&f, v);
                }
                Op::Add { dst, a, b } => {
                    self.regs[*dst as usize] = self.regs[*a as usize] + self.regs[*b as usize]
                }
                Op::Sub { dst, a, b } => {
                    self.regs[*dst as usize] = self.regs[*a as usize] - self.regs[*b as usize]
                }
                Op::Mul { dst, a, b } => {
                    self.regs[*dst as usize] = self.regs[*a as usize] * self.regs[*b as usize]
                }
                Op::Div { dst, a, b } => {
                    let divisor = self.regs[*b as usize];
                    if divisor == 0.0 {
                        return Err(RunError::DivideByZero);
                    }
                    self.regs[*dst as usize] = self.regs[*a as usize] / divisor;
                }
                Op::Loop { count, body } => {
                    for _ in 0..*count {
                        self.tick()?;
                        self.exec(body, env)?;
                    }
                }
                Op::Emit { event, src } => env.emit(event, self.regs[*src as usize]),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spring() -> Program {
        // position += velocity * dt, repeated `substeps` times.
        Program {
            name: "nova.physics.spring_joint".into(),
            reads: vec![
                Field::new("Transform", "position"),
                Field::new("RigidBody", "velocity"),
            ],
            writes: vec![Field::new("Transform", "position")],
            emits: vec!["PhysicsEvent".into()],
            fuel: 100,
            ops: vec![
                Op::Read {
                    dst: 0,
                    component: "Transform".into(),
                    field: "position".into(),
                },
                Op::Read {
                    dst: 1,
                    component: "RigidBody".into(),
                    field: "velocity".into(),
                },
                Op::Const { dst: 2, value: 0.5 },
                Op::Loop {
                    count: 4,
                    body: vec![
                        Op::Mul { dst: 3, a: 1, b: 2 },
                        Op::Add { dst: 0, a: 0, b: 3 },
                    ],
                },
                Op::Write {
                    component: "Transform".into(),
                    field: "position".into(),
                    src: 0,
                },
                Op::Emit {
                    event: "PhysicsEvent".into(),
                    src: 0,
                },
            ],
        }
    }

    fn env() -> MemoryEnv {
        let mut e = MemoryEnv::default();
        e.write(&Field::new("Transform", "position"), 1.0);
        e.write(&Field::new("RigidBody", "velocity"), 2.0);
        e
    }

    #[test]
    fn valid_program_runs_and_is_deterministic() {
        let p = spring();
        let cost = validate(&p).unwrap();
        assert!(cost.0 <= p.fuel);
        let mut a = env();
        let mut b = env();
        let ra = run(&p, &mut a).unwrap();
        let rb = run(&p, &mut b).unwrap();
        assert_eq!(a, b, "same program and inputs give identical state");
        assert_eq!(ra, rb);
        // 1.0 + 4 * (2.0 * 0.5) = 5.0
        assert_eq!(a.read(&Field::new("Transform", "position")), Some(5.0));
        assert_eq!(a.events, vec![("PhysicsEvent".to_owned(), 5.0)]);
    }

    #[test]
    fn undeclared_access_is_refused_before_running() {
        let mut p = spring();
        p.writes.clear();
        let err = validate(&p).unwrap_err();
        assert!(err
            .0
            .iter()
            .any(|m| m.contains("write to Transform.position is not declared")));
        let mut e = env();
        assert!(matches!(run(&p, &mut e), Err(RunError::Invalid(_))));
        assert_eq!(e, env(), "nothing was written");
    }

    #[test]
    fn unbounded_or_oversized_loops_are_refused() {
        let mut p = spring();
        p.ops.push(Op::Loop {
            count: MAX_LOOP_COUNT + 1,
            body: vec![],
        });
        assert!(validate(&p)
            .unwrap_err()
            .0
            .iter()
            .any(|m| m.contains("loop count")));
    }

    #[test]
    fn static_cost_over_budget_is_refused() {
        let mut p = spring();
        p.fuel = 3;
        assert!(validate(&p)
            .unwrap_err()
            .0
            .iter()
            .any(|m| m.contains("exceeds the fuel budget")));
    }

    #[test]
    fn excessive_nesting_is_refused() {
        let mut body = vec![Op::Const { dst: 0, value: 1.0 }];
        for _ in 0..=MAX_NESTING {
            body = vec![Op::Loop { count: 1, body }];
        }
        let p = Program {
            name: "deep".into(),
            reads: vec![],
            writes: vec![],
            emits: vec![],
            fuel: 1000,
            ops: body,
        };
        assert!(validate(&p)
            .unwrap_err()
            .0
            .iter()
            .any(|m| m.contains("nested")));
    }

    #[test]
    fn register_use_before_set_is_refused() {
        let p = Program {
            name: "x".into(),
            reads: vec![],
            writes: vec![],
            emits: vec!["E".into()],
            fuel: 10,
            ops: vec![Op::Emit {
                event: "E".into(),
                src: 5,
            }],
        };
        assert!(validate(&p)
            .unwrap_err()
            .0
            .iter()
            .any(|m| m.contains("read before it is set")));
    }

    #[test]
    fn loop_locals_are_not_visible_after_the_loop() {
        let p = Program {
            name: "x".into(),
            reads: vec![],
            writes: vec![],
            emits: vec!["E".into()],
            fuel: 20,
            ops: vec![
                Op::Loop {
                    count: 1,
                    body: vec![Op::Const { dst: 0, value: 1.0 }],
                },
                Op::Emit {
                    event: "E".into(),
                    src: 0,
                },
            ],
        };
        assert!(validate(&p).is_err());
    }

    #[test]
    fn runtime_steps_match_the_static_cost() {
        // The static bound is exact for loop-based programs, so the runtime meter never
        // needs to trip for a validated program.
        let p = spring();
        let cost = validate(&p).unwrap().0;
        let report = run(&p, &mut env()).unwrap();
        assert_eq!(report.steps, cost);
    }

    #[test]
    fn budget_below_cost_is_refused() {
        let mut p = spring();
        let cost = validate(&p).unwrap().0;
        p.fuel = cost - 1;
        assert!(matches!(run(&p, &mut env()), Err(RunError::Invalid(_))));
    }

    #[test]
    fn non_finite_and_divide_by_zero_are_runtime_errors() {
        let p = Program {
            name: "x".into(),
            reads: vec![],
            writes: vec![Field::new("A", "b")],
            emits: vec![],
            fuel: 10,
            ops: vec![
                Op::Const { dst: 0, value: 1.0 },
                Op::Const { dst: 1, value: 0.0 },
                Op::Div { dst: 2, a: 0, b: 1 },
            ],
        };
        assert_eq!(
            run(&p, &mut MemoryEnv::default()),
            Err(RunError::DivideByZero)
        );

        let q = Program {
            ops: vec![
                Op::Const {
                    dst: 0,
                    value: f64::INFINITY,
                },
                Op::Write {
                    component: "A".into(),
                    field: "b".into(),
                    src: 0,
                },
            ],
            ..p
        };
        assert!(matches!(
            run(&q, &mut MemoryEnv::default()),
            Err(RunError::NonFinite(_))
        ));
    }

    #[test]
    fn program_round_trips_through_json() {
        let p = spring();
        let text = serde_json::to_string(&p).unwrap();
        let back: Program = serde_json::from_str(&text).unwrap();
        assert_eq!(back, p);
    }
}
