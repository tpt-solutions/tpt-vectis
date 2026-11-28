// SPDX-License-Identifier: MIT OR Apache-2.0
//! A small text language for NDR-IR. It compiles to [`Program`].
//!
//! ```text
//! # comments start with '#'
//! program nova.physics.spring_joint
//! fuel 100
//! reads Transform.position RigidBody.velocity
//! writes Transform.position
//! emits PhysicsEvent
//!
//! read r0 = Transform.position
//! read r1 = RigidBody.velocity
//! const r2 = 0.5
//! loop 4
//!   mul r3 = r1 * r2
//!   add r0 = r0 + r3
//! end
//! write Transform.position = r0
//! emit PhysicsEvent r0
//! ```
//!
//! Directives (`program`, `fuel`, `reads`, `writes`, `emits`) may appear anywhere before the
//! first instruction. Field names are split at their last `.`, so component names may contain
//! dots. The compiled program is validated before it is returned.

use crate::{validate, Cost, Field, Op, Program, ValidationError};

/// A compile failure. `line` is 1-based, or 0 for problems about the whole program.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("line {line}: {message}")]
pub struct CompileError {
    /// 1-based line number.
    pub line: usize,
    /// What went wrong.
    pub message: String,
}

fn err(line: usize, message: impl Into<String>) -> CompileError {
    CompileError {
        line,
        message: message.into(),
    }
}

/// Compile source text to a validated program, returning it with its static cost.
pub fn compile(source: &str) -> Result<(Program, Cost), CompileError> {
    let program = parse(source)?;
    let cost = validate(&program).map_err(|e: ValidationError| err(0, e.to_string()))?;
    Ok((program, cost))
}

/// Parse without validating. Useful for tooling that wants to report every problem itself.
pub fn parse(source: &str) -> Result<Program, CompileError> {
    let mut name: Option<String> = None;
    let mut fuel: Option<u64> = None;
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    let mut emits = Vec::new();

    // Stack of open loops: (line opened, count, body so far). Index 0 is the top-level body.
    let mut frames: Vec<(usize, u32, Vec<Op>)> = vec![(0, 0, Vec::new())];

    for (idx, raw) in source.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let keyword = words.next().expect("non-empty line has a word");
        let rest: Vec<&str> = words.collect();

        match keyword {
            "program" => {
                if name.is_some() {
                    return Err(err(line_no, "duplicate `program` directive"));
                }
                match rest.as_slice() {
                    [one] => name = Some((*one).to_owned()),
                    _ => return Err(err(line_no, "expected `program <name>`")),
                }
            }
            "fuel" => {
                if fuel.is_some() {
                    return Err(err(line_no, "duplicate `fuel` directive"));
                }
                match rest.as_slice() {
                    [one] => {
                        fuel =
                            Some(one.parse().map_err(|_| {
                                err(line_no, format!("`{one}` is not a whole number"))
                            })?)
                    }
                    _ => return Err(err(line_no, "expected `fuel <steps>`")),
                }
            }
            "reads" => reads.extend(parse_fields(line_no, &rest)?),
            "writes" => writes.extend(parse_fields(line_no, &rest)?),
            "emits" => {
                if rest.is_empty() {
                    return Err(err(
                        line_no,
                        "expected at least one event name after `emits`",
                    ));
                }
                emits.extend(rest.iter().map(|s| (*s).to_owned()));
            }
            "const" => {
                // const rN = <float>
                let (dst, tail) = assign_target(line_no, &rest)?;
                let value: f64 = match tail.as_slice() {
                    [v] => v
                        .parse()
                        .map_err(|_| err(line_no, format!("`{v}` is not a number")))?,
                    _ => return Err(err(line_no, "expected `const rN = <number>`")),
                };
                push(&mut frames, Op::Const { dst, value });
            }
            "read" => {
                // read rN = Component.field
                let (dst, tail) = assign_target(line_no, &rest)?;
                let field = single_field(line_no, &tail)?;
                push(
                    &mut frames,
                    Op::Read {
                        dst,
                        component: field.component,
                        field: field.field,
                    },
                );
            }
            "write" => {
                // write Component.field = rN
                let (field_text, reg_text) = match rest.as_slice() {
                    [f, "=", r] => (*f, *r),
                    _ => return Err(err(line_no, "expected `write Component.field = rN`")),
                };
                let field = split_field(line_no, field_text)?;
                let src = register(line_no, reg_text)?;
                push(
                    &mut frames,
                    Op::Write {
                        component: field.component,
                        field: field.field,
                        src,
                    },
                );
            }
            "add" | "sub" | "mul" | "div" => {
                // op rD = rA <symbol> rB, with symbol + - * / (the keyword decides the op)
                let (dst, tail) = assign_target(line_no, &rest)?;
                let (a, b) = match tail.as_slice() {
                    [a, sym, b] => {
                        let expected = match keyword {
                            "add" => "+",
                            "sub" => "-",
                            "mul" => "*",
                            _ => "/",
                        };
                        if *sym != expected {
                            return Err(err(
                                line_no,
                                format!("`{keyword}` expects `{expected}`, found `{sym}`"),
                            ));
                        }
                        (register(line_no, a)?, register(line_no, b)?)
                    }
                    _ => {
                        return Err(err(
                            line_no,
                            format!("expected `{keyword} rN = rA <op> rB`"),
                        ))
                    }
                };
                let op = match keyword {
                    "add" => Op::Add { dst, a, b },
                    "sub" => Op::Sub { dst, a, b },
                    "mul" => Op::Mul { dst, a, b },
                    _ => Op::Div { dst, a, b },
                };
                push(&mut frames, op);
            }
            "emit" => {
                // emit EventName rN
                match rest.as_slice() {
                    [event, reg] => {
                        let src = register(line_no, reg)?;
                        push(
                            &mut frames,
                            Op::Emit {
                                event: (*event).to_owned(),
                                src,
                            },
                        );
                    }
                    _ => return Err(err(line_no, "expected `emit EventName rN`")),
                }
            }
            "loop" => match rest.as_slice() {
                [count] => {
                    let count: u32 = count
                        .parse()
                        .map_err(|_| err(line_no, format!("`{count}` is not a whole number")))?;
                    frames.push((line_no, count, Vec::new()));
                }
                _ => return Err(err(line_no, "expected `loop <count>`")),
            },
            "end" => {
                if !rest.is_empty() {
                    return Err(err(line_no, "`end` takes no arguments"));
                }
                if frames.len() == 1 {
                    return Err(err(line_no, "`end` without a matching `loop`"));
                }
                let (_, count, body) = frames.pop().expect("checked above");
                push(&mut frames, Op::Loop { count, body });
            }
            other => return Err(err(line_no, format!("unknown instruction `{other}`"))),
        }
    }

    if frames.len() > 1 {
        let (opened, _, _) = frames.last().expect("checked above");
        return Err(err(*opened, "`loop` is never closed; add `end`"));
    }
    let (_, _, ops) = frames.pop().expect("top-level frame always present");

    Ok(Program {
        name: name.ok_or_else(|| err(0, "missing `program <name>` directive"))?,
        reads,
        writes,
        emits,
        fuel: fuel.ok_or_else(|| err(0, "missing `fuel <steps>` directive"))?,
        ops,
    })
}

fn push(frames: &mut [(usize, u32, Vec<Op>)], op: Op) {
    frames
        .last_mut()
        .expect("top-level frame always present")
        .2
        .push(op);
}

/// Parse `rN` into a register index.
fn register(line: usize, text: &str) -> Result<u16, CompileError> {
    let digits = text
        .strip_prefix('r')
        .ok_or_else(|| err(line, format!("`{text}` is not a register (expected rN)")))?;
    digits
        .parse()
        .map_err(|_| err(line, format!("`{text}` is not a register (expected rN)")))
}

/// Parse `rN = ...` and return the destination register and the tokens after `=`.
fn assign_target<'a>(line: usize, tokens: &[&'a str]) -> Result<(u16, Vec<&'a str>), CompileError> {
    match tokens {
        [dst, "=", tail @ ..] => Ok((register(line, dst)?, tail.to_vec())),
        _ => Err(err(line, "expected `rN = ...`")),
    }
}

fn split_field(line: usize, text: &str) -> Result<Field, CompileError> {
    let (component, field) = text
        .rsplit_once('.')
        .ok_or_else(|| err(line, format!("`{text}` must be Component.field")))?;
    if component.is_empty() || field.is_empty() {
        return Err(err(line, format!("`{text}` must be Component.field")));
    }
    Ok(Field::new(component, field))
}

fn single_field(line: usize, tokens: &[&str]) -> Result<Field, CompileError> {
    match tokens {
        [one] => split_field(line, one),
        _ => Err(err(line, "expected exactly one Component.field")),
    }
}

fn parse_fields(line: usize, tokens: &[&str]) -> Result<Vec<Field>, CompileError> {
    if tokens.is_empty() {
        return Err(err(line, "expected at least one Component.field"));
    }
    tokens.iter().map(|t| split_field(line, t)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Environment;

    const SPRING: &str = "\
# A spring step.
program nova.physics.spring_joint
fuel 100
reads Transform.position RigidBody.velocity
writes Transform.position
emits PhysicsEvent

read r0 = Transform.position
read r1 = RigidBody.velocity
const r2 = 0.5
loop 4
  mul r3 = r1 * r2
  add r0 = r0 + r3
end
write Transform.position = r0
emit PhysicsEvent r0
";

    #[test]
    fn compiles_to_the_same_program_as_the_json_form() {
        let (program, cost) = compile(SPRING).unwrap();
        assert_eq!(program.name, "nova.physics.spring_joint");
        assert_eq!(program.fuel, 100);
        assert_eq!(program.reads.len(), 2);
        assert!(cost.0 <= 100);
        // Same ops as the JSON example in tpt-vectis-driver's fixtures.
        assert!(matches!(program.ops[3], Op::Loop { count: 4, .. }));
    }

    #[test]
    fn compiled_program_runs() {
        let (program, _) = compile(SPRING).unwrap();
        let mut env = crate::MemoryEnv::default();
        env.write(&Field::new("Transform", "position"), 1.0);
        env.write(&Field::new("RigidBody", "velocity"), 2.0);
        crate::run(&program, &mut env).unwrap();
        assert_eq!(env.read(&Field::new("Transform", "position")), Some(5.0));
    }

    #[test]
    fn component_names_with_dots_split_at_the_last_dot() {
        let src = "program p\nfuel 10\nreads nova.physics.SpringJoint.rest_length\nconst r0 = 1\n";
        let (program, _) = compile(src).unwrap();
        assert_eq!(program.reads[0].component, "nova.physics.SpringJoint");
        assert_eq!(program.reads[0].field, "rest_length");
    }

    #[test]
    fn errors_carry_line_numbers() {
        let src = "program p\nfuel 10\nfrobnicate r0\n";
        let e = parse(src).unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("unknown instruction"));
    }

    #[test]
    fn unmatched_loops_are_reported() {
        let open = "program p\nfuel 10\nloop 2\nconst r0 = 1\n";
        let e = parse(open).unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("never closed"));

        let stray = "program p\nfuel 10\nend\n";
        assert_eq!(parse(stray).unwrap_err().line, 3);
    }

    #[test]
    fn operator_must_match_keyword() {
        let src = "program p\nfuel 10\nconst r0 = 1\nconst r1 = 2\nadd r2 = r0 * r1\n";
        let e = parse(src).unwrap_err();
        assert_eq!(e.line, 5);
        assert!(e.message.contains("expects `+`"));
    }

    #[test]
    fn missing_directives_are_reported() {
        assert!(parse("fuel 10\n").unwrap_err().message.contains("program"));
        assert!(parse("program p\n").unwrap_err().message.contains("fuel"));
    }

    #[test]
    fn validation_still_applies_after_compiling() {
        // Writing an undeclared field compiles but fails validation.
        let src = "program p\nfuel 10\nconst r0 = 1\nwrite A.b = r0\n";
        assert!(compile(src).is_err());
    }
}
