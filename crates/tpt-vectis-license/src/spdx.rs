// SPDX-License-Identifier: MIT OR Apache-2.0
//! SPDX license expression parser.
//!
//! Grammar (SPDX 2.3, simplified):
//! ```text
//! expr   := and ( "OR" and )*
//! and    := with ( "AND" with )*
//! with   := atom ( "WITH" exception )?
//! atom   := license-id | "(" expr ")"
//! ```
//! Operators are case-sensitive uppercase, as SPDX requires. Precedence: WITH > AND > OR.

use std::fmt;

/// A parsed expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    /// A single license id, for example `MIT` or `GPL-3.0-only`.
    License(String),
    /// A license with an exception, for example `Apache-2.0 WITH LLVM-exception`.
    WithException {
        /// License id.
        license: String,
        /// Exception id.
        exception: String,
    },
    /// All operands must be satisfied.
    And(Vec<Expr>),
    /// At least one operand must be satisfied.
    Or(Vec<Expr>),
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::License(id) => f.write_str(id),
            Self::WithException { license, exception } => write!(f, "{license} WITH {exception}"),
            Self::And(items) => join(f, items, " AND "),
            Self::Or(items) => join(f, items, " OR "),
        }
    }
}

fn join(f: &mut fmt::Formatter<'_>, items: &[Expr], sep: &str) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(sep)?;
        }
        match item {
            Expr::And(_) | Expr::Or(_) => write!(f, "({item})")?,
            other => write!(f, "{other}")?,
        }
    }
    Ok(())
}

/// Parse errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpdxError {
    /// The input is empty or only whitespace.
    #[error("empty license expression")]
    Empty,
    /// A token appeared where it is not allowed.
    #[error("unexpected `{token}` at token {position}")]
    Unexpected {
        /// The offending token.
        token: String,
        /// Zero-based token index.
        position: usize,
    },
    /// The expression ended too early.
    #[error("license expression ends unexpectedly")]
    UnexpectedEnd,
    /// `WITH` was applied to a compound expression.
    #[error("WITH may only follow a single license id")]
    WithOnCompound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    And,
    Or,
    With,
    Id(String),
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Self::Open => "(".into(),
            Self::Close => ")".into(),
            Self::And => "AND".into(),
            Self::Or => "OR".into(),
            Self::With => "WITH".into(),
            Self::Id(id) => id.clone(),
        }
    }
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, tokens: &mut Vec<Token>| {
        if !word.is_empty() {
            tokens.push(match word.as_str() {
                "AND" => Token::And,
                "OR" => Token::Or,
                "WITH" => Token::With,
                _ => Token::Id(std::mem::take(word)),
            });
            word.clear();
        }
    };
    for c in input.chars() {
        match c {
            '(' => {
                flush(&mut word, &mut tokens);
                tokens.push(Token::Open);
            }
            ')' => {
                flush(&mut word, &mut tokens);
                tokens.push(Token::Close);
            }
            c if c.is_whitespace() => flush(&mut word, &mut tokens),
            c => word.push(c),
        }
    }
    flush(&mut word, &mut tokens);
    tokens
}

/// Parse an SPDX expression.
pub fn parse(input: &str) -> Result<Expr, SpdxError> {
    let tokens = tokenize(input);
    if tokens.is_empty() {
        return Err(SpdxError::Empty);
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.or_expr()?;
    if let Some(token) = parser.peek() {
        return Err(SpdxError::Unexpected {
            token: token.describe(),
            position: parser.pos,
        });
    }
    Ok(expr)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Result<Token, SpdxError> {
        let token = self
            .tokens
            .get(self.pos)
            .cloned()
            .ok_or(SpdxError::UnexpectedEnd)?;
        self.pos += 1;
        Ok(token)
    }

    fn or_expr(&mut self) -> Result<Expr, SpdxError> {
        let mut items = vec![self.and_expr()?];
        while self.peek() == Some(&Token::Or) {
            self.pos += 1;
            items.push(self.and_expr()?);
        }
        Ok(if items.len() == 1 {
            items.pop().expect("one item")
        } else {
            Expr::Or(items)
        })
    }

    fn and_expr(&mut self) -> Result<Expr, SpdxError> {
        let mut items = vec![self.with_expr()?];
        while self.peek() == Some(&Token::And) {
            self.pos += 1;
            items.push(self.with_expr()?);
        }
        Ok(if items.len() == 1 {
            items.pop().expect("one item")
        } else {
            Expr::And(items)
        })
    }

    fn with_expr(&mut self) -> Result<Expr, SpdxError> {
        let atom = self.atom()?;
        if self.peek() == Some(&Token::With) {
            self.pos += 1;
            let exception = match self.next()? {
                Token::Id(id) => id,
                other => {
                    return Err(SpdxError::Unexpected {
                        token: other.describe(),
                        position: self.pos - 1,
                    })
                }
            };
            return match atom {
                Expr::License(license) => Ok(Expr::WithException { license, exception }),
                _ => Err(SpdxError::WithOnCompound),
            };
        }
        Ok(atom)
    }

    fn atom(&mut self) -> Result<Expr, SpdxError> {
        match self.next()? {
            Token::Id(id) => Ok(Expr::License(id)),
            Token::Open => {
                let inner = self.or_expr()?;
                match self.next()? {
                    Token::Close => Ok(inner),
                    other => Err(SpdxError::Unexpected {
                        token: other.describe(),
                        position: self.pos - 1,
                    }),
                }
            }
            other => Err(SpdxError::Unexpected {
                token: other.describe(),
                position: self.pos - 1,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_with_then_and_then_or() {
        let e = parse("MIT OR Apache-2.0 AND BSD-3-Clause").unwrap();
        assert_eq!(
            e,
            Expr::Or(vec![
                Expr::License("MIT".into()),
                Expr::And(vec![
                    Expr::License("Apache-2.0".into()),
                    Expr::License("BSD-3-Clause".into()),
                ]),
            ])
        );
    }

    #[test]
    fn parentheses_and_with() {
        let e = parse("(MIT OR Apache-2.0) AND Apache-2.0 WITH LLVM-exception").unwrap();
        assert!(matches!(e, Expr::And(ref v) if v.len() == 2));
        assert_eq!(
            e.to_string(),
            "(MIT OR Apache-2.0) AND Apache-2.0 WITH LLVM-exception"
        );
    }

    #[test]
    fn errors_are_specific() {
        assert_eq!(parse("   "), Err(SpdxError::Empty));
        assert_eq!(parse("MIT OR"), Err(SpdxError::UnexpectedEnd));
        assert!(matches!(parse("(MIT"), Err(SpdxError::UnexpectedEnd)));
        assert!(matches!(parse("MIT)"), Err(SpdxError::Unexpected { .. })));
        assert_eq!(
            parse("(MIT OR ISC) WITH LLVM-exception"),
            Err(SpdxError::WithOnCompound)
        );
        // Lowercase operators are not operators, so this is two ids side by side.
        assert!(matches!(
            parse("mit or isc"),
            Err(SpdxError::Unexpected { .. })
        ));
    }

    #[test]
    fn plus_suffix_and_refs_are_ids() {
        assert_eq!(parse("GPL-2.0+").unwrap(), Expr::License("GPL-2.0+".into()));
        assert_eq!(
            parse("LicenseRef-Acme").unwrap(),
            Expr::License("LicenseRef-Acme".into())
        );
    }
}
