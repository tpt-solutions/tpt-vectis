// SPDX-License-Identifier: MIT OR Apache-2.0
//! Lexer and parser for VSL, the Vectis Shader Language.
//!
//! ```text
//! buffer data: f32[];           // storage buffers, bound in declaration order
//! buffer out: f32[];
//! workgroup 64;                 // local size of the compute workgroup
//! fn main(id: u32) {            // runs once per invocation; id is the global invocation index
//!     if id < len(data) {
//!         out[id] = data[id] * 2.0;
//!     }
//! }
//! ```
//!
//! Statements: `let`, assignment, buffer store, `if`/`else`, and `for i in a..b { }` (a and b are
//! u32, the range is half-open). Expressions use `+ - * /` on numbers, comparisons, `&& || !`,
//! unary `-`, `len(buffer)`, and `buffer[index]`.

use crate::ShaderError;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(u32),
    Float(f32),
    Sym(&'static str),
}

/// Scalar element type of a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elem {
    /// 32-bit float.
    F32,
    /// 32-bit unsigned integer.
    U32,
}

/// Binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `&&`
    And,
    /// `||`
    Or,
}

/// Expressions.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// Float literal.
    Float(f32),
    /// Unsigned integer literal.
    Uint(u32),
    /// Boolean literal.
    Bool(bool),
    /// Local variable or the invocation index.
    Var(String),
    /// `buffer[index]`.
    Index(String, Box<Expr>),
    /// `len(buffer)`.
    Len(String),
    /// Unary minus.
    Neg(Box<Expr>),
    /// Logical not.
    Not(Box<Expr>),
    /// Binary operation.
    Bin(BinOp, Box<Expr>, Box<Expr>),
}

/// Statement kinds.
#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `let name = expr;`
    Let(String, Expr),
    /// `name = expr;`
    Assign(String, Expr),
    /// `buffer[index] = expr;`
    Store(String, Expr, Expr),
    /// `if cond { } else { }`
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    /// `for name in start..end { }`
    For(String, Expr, Expr, Vec<Stmt>),
}

/// A statement with its source line.
#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    /// 1-based source line.
    pub line: usize,
    /// What the statement does.
    pub kind: StmtKind,
}

/// A parsed shader.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// Buffers in binding order.
    pub buffers: Vec<(String, Elem)>,
    /// Workgroup local size (x).
    pub workgroup: u32,
    /// Name of the invocation-index parameter of `main`.
    pub id_name: String,
    /// Body of `main`.
    pub body: Vec<Stmt>,
}

const SYMS2: &[&str] = &["==", "!=", "<=", ">=", "&&", "||", ".."];
const SYMS1: &[&str] = &[
    "(", ")", "{", "}", "[", "]", ",", ";", ":", "=", "<", ">", "+", "-", "*", "/", "!",
];

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, ShaderError> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push((Tok::Ident(chars[start..i].iter().collect()), line));
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            // A `.` followed by a digit makes a float. `..` is a range operator, not a float.
            if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                let v: f32 = text
                    .parse()
                    .map_err(|_| err(line, format!("bad float `{text}`")))?;
                out.push((Tok::Float(v), line));
            } else {
                let text: String = chars[start..i].iter().collect();
                let v: u32 = text
                    .parse()
                    .map_err(|_| err(line, format!("integer `{text}` does not fit in u32")))?;
                out.push((Tok::Int(v), line));
            }
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if let Some(sym) = SYMS2.iter().find(|s| **s == two) {
            out.push((Tok::Sym(sym), line));
            i += 2;
            continue;
        }
        let one = c.to_string();
        if let Some(sym) = SYMS1.iter().find(|s| **s == one) {
            out.push((Tok::Sym(sym), line));
            i += 1;
            continue;
        }
        return Err(err(line, format!("unexpected character `{c}`")));
    }
    Ok(out)
}

fn err(line: usize, message: impl Into<String>) -> ShaderError {
    ShaderError::new(line, message)
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
}

impl Parser {
    fn line(&self) -> usize {
        self.toks
            .get(self.pos)
            .or_else(|| self.toks.last())
            .map_or(1, |t| t.1)
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.0)
    }

    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }

    fn is_kw(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(x)) if x == s)
    }

    fn expect_sym(&mut self, s: &str) -> Result<(), ShaderError> {
        if self.is_sym(s) {
            self.pos += 1;
            Ok(())
        } else {
            Err(err(
                self.line(),
                format!("expected `{s}`, found {}", self.describe()),
            ))
        }
    }

    fn expect_kw(&mut self, s: &str) -> Result<(), ShaderError> {
        if self.is_kw(s) {
            self.pos += 1;
            Ok(())
        } else {
            Err(err(
                self.line(),
                format!("expected `{s}`, found {}", self.describe()),
            ))
        }
    }

    fn ident(&mut self) -> Result<String, ShaderError> {
        match self.peek().cloned() {
            Some(Tok::Ident(name)) if !is_keyword(&name) => {
                self.pos += 1;
                Ok(name)
            }
            _ => Err(err(
                self.line(),
                format!("expected a name, found {}", self.describe()),
            )),
        }
    }

    fn describe(&self) -> String {
        match self.peek() {
            None => "end of file".into(),
            Some(Tok::Ident(s)) => format!("`{s}`"),
            Some(Tok::Int(v)) => format!("`{v}`"),
            Some(Tok::Float(v)) => format!("`{v}`"),
            Some(Tok::Sym(s)) => format!("`{s}`"),
        }
    }

    fn program(&mut self) -> Result<Program, ShaderError> {
        let mut buffers: Vec<(String, Elem)> = Vec::new();
        let mut workgroup: Option<u32> = None;
        let mut main: Option<(String, Vec<Stmt>)> = None;
        while self.peek().is_some() {
            if self.is_kw("buffer") {
                self.pos += 1;
                let line = self.line();
                let name = self.ident()?;
                if buffers.iter().any(|(n, _)| *n == name) {
                    return Err(err(line, format!("buffer `{name}` is declared twice")));
                }
                self.expect_sym(":")?;
                let elem = if self.is_kw("f32") {
                    Elem::F32
                } else if self.is_kw("u32") {
                    Elem::U32
                } else {
                    return Err(err(self.line(), "buffer element type must be f32 or u32"));
                };
                self.pos += 1;
                self.expect_sym("[")?;
                self.expect_sym("]")?;
                self.expect_sym(";")?;
                buffers.push((name, elem));
            } else if self.is_kw("workgroup") {
                let line = self.line();
                self.pos += 1;
                match self.peek() {
                    Some(Tok::Int(v)) if *v >= 1 => {
                        workgroup = Some(*v);
                        self.pos += 1;
                    }
                    _ => {
                        return Err(err(
                            line,
                            "workgroup size must be a whole number of at least 1",
                        ))
                    }
                }
                self.expect_sym(";")?;
            } else if self.is_kw("fn") {
                let line = self.line();
                self.pos += 1;
                self.expect_kw("main")?;
                if main.is_some() {
                    return Err(err(line, "`main` is declared twice"));
                }
                self.expect_sym("(")?;
                let id_name = self.ident()?;
                self.expect_sym(":")?;
                self.expect_kw("u32")?;
                self.expect_sym(")")?;
                self.expect_sym("{")?;
                let body = self.block()?;
                main = Some((id_name, body));
            } else {
                return Err(err(
                    self.line(),
                    format!(
                        "expected `buffer`, `workgroup`, or `fn`, found {}",
                        self.describe()
                    ),
                ));
            }
        }
        let workgroup = workgroup.ok_or_else(|| err(1, "missing `workgroup <size>;`"))?;
        let (id_name, body) = main.ok_or_else(|| err(1, "missing `fn main(id: u32) { }`"))?;
        Ok(Program {
            buffers,
            workgroup,
            id_name,
            body,
        })
    }

    /// Statements up to and including the closing `}`.
    fn block(&mut self) -> Result<Vec<Stmt>, ShaderError> {
        let mut stmts = Vec::new();
        while !self.is_sym("}") {
            if self.peek().is_none() {
                return Err(err(self.line(), "missing `}`"));
            }
            stmts.push(self.stmt()?);
        }
        self.pos += 1;
        Ok(stmts)
    }

    fn stmt(&mut self) -> Result<Stmt, ShaderError> {
        let line = self.line();
        let kind = if self.is_kw("let") {
            self.pos += 1;
            let name = self.ident()?;
            self.expect_sym("=")?;
            let e = self.expr()?;
            self.expect_sym(";")?;
            StmtKind::Let(name, e)
        } else if self.is_kw("if") {
            self.pos += 1;
            self.if_rest()?
        } else if self.is_kw("for") {
            self.pos += 1;
            let var = self.ident()?;
            self.expect_kw("in")?;
            let start = self.expr()?;
            self.expect_sym("..")?;
            let end = self.expr()?;
            self.expect_sym("{")?;
            let body = self.block()?;
            StmtKind::For(var, start, end, body)
        } else {
            let name = self.ident()?;
            if self.is_sym("[") {
                self.pos += 1;
                let index = self.expr()?;
                self.expect_sym("]")?;
                self.expect_sym("=")?;
                let value = self.expr()?;
                self.expect_sym(";")?;
                StmtKind::Store(name, index, value)
            } else {
                self.expect_sym("=")?;
                let value = self.expr()?;
                self.expect_sym(";")?;
                StmtKind::Assign(name, value)
            }
        };
        Ok(Stmt { line, kind })
    }

    /// After `if`: condition, then-block, optional else (a block, or another `if`).
    fn if_rest(&mut self) -> Result<StmtKind, ShaderError> {
        let cond = self.expr()?;
        self.expect_sym("{")?;
        let then = self.block()?;
        let els = if self.is_kw("else") {
            self.pos += 1;
            if self.is_kw("if") {
                let line = self.line();
                self.pos += 1;
                vec![Stmt {
                    line,
                    kind: self.if_rest()?,
                }]
            } else {
                self.expect_sym("{")?;
                self.block()?
            }
        } else {
            Vec::new()
        };
        Ok(StmtKind::If(cond, then, els))
    }

    fn expr(&mut self) -> Result<Expr, ShaderError> {
        self.binary(0)
    }

    /// Precedence climbing over the binary operators.
    fn binary(&mut self, min: u8) -> Result<Expr, ShaderError> {
        let mut lhs = self.unary()?;
        while let Some((op, prec)) = self.peek_binop() {
            if prec < min {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(prec + 1)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn peek_binop(&self) -> Option<(BinOp, u8)> {
        let Some(Tok::Sym(s)) = self.peek() else {
            return None;
        };
        Some(match *s {
            "||" => (BinOp::Or, 1),
            "&&" => (BinOp::And, 2),
            "==" => (BinOp::Eq, 3),
            "!=" => (BinOp::Ne, 3),
            "<" => (BinOp::Lt, 4),
            "<=" => (BinOp::Le, 4),
            ">" => (BinOp::Gt, 4),
            ">=" => (BinOp::Ge, 4),
            "+" => (BinOp::Add, 5),
            "-" => (BinOp::Sub, 5),
            "*" => (BinOp::Mul, 6),
            "/" => (BinOp::Div, 6),
            _ => return None,
        })
    }

    fn unary(&mut self) -> Result<Expr, ShaderError> {
        if self.is_sym("-") {
            self.pos += 1;
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.is_sym("!") {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, ShaderError> {
        let line = self.line();
        match self.peek().cloned() {
            Some(Tok::Float(v)) => {
                self.pos += 1;
                Ok(Expr::Float(v))
            }
            Some(Tok::Int(v)) => {
                self.pos += 1;
                Ok(Expr::Uint(v))
            }
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                let e = self.expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            Some(Tok::Ident(name)) if name == "true" || name == "false" => {
                self.pos += 1;
                Ok(Expr::Bool(name == "true"))
            }
            Some(Tok::Ident(name)) if name == "len" => {
                self.pos += 1;
                self.expect_sym("(")?;
                let buf = self.ident()?;
                self.expect_sym(")")?;
                Ok(Expr::Len(buf))
            }
            Some(Tok::Ident(_)) => {
                let name = self.ident()?;
                if self.is_sym("[") {
                    self.pos += 1;
                    let index = self.expr()?;
                    self.expect_sym("]")?;
                    Ok(Expr::Index(name, Box::new(index)))
                } else {
                    Ok(Expr::Var(name))
                }
            }
            _ => Err(err(
                line,
                format!("expected an expression, found {}", self.describe()),
            )),
        }
    }
}

fn is_keyword(s: &str) -> bool {
    matches!(
        s,
        "buffer"
            | "workgroup"
            | "fn"
            | "let"
            | "if"
            | "else"
            | "for"
            | "in"
            | "true"
            | "false"
            | "len"
            | "f32"
            | "u32"
    )
}

/// Parse VSL source into a [`Program`].
pub fn parse(src: &str) -> Result<Program, ShaderError> {
    let toks = lex(src)?;
    let mut p = Parser { toks, pos: 0 };
    p.program()
}
