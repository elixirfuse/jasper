//! Lexer + recursive-descent parser: formula expression string -> [`Expr`]
//! tree. Precedence low->high: or, and, equality, comparison, additive,
//! multiplicative, unary, postfix (property/method/index access), primary.

use crate::bases::BaseParseError;

use super::ast::{BinOp, Expr, UnOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum P {
    And,
    Or,
    Eq,
    Ne,
    Le,
    Ge,
    Lt,
    Gt,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Not,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Dot,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    True,
    False,
    Null,
    P(P),
}

fn lex(input: &str) -> Result<Vec<Tok>, BaseParseError> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        // Checked before lexing the next token: a formula that is still going
        // at this point is not a real one, and finishing the scan would build
        // the oversized tree this cap exists to prevent.
        if out.len() >= MAX_FORMULA_TOKENS {
            return Err(BaseParseError::Formula(format!(
                "formula exceeds the maximum of {MAX_FORMULA_TOKENS} tokens"
            )));
        }
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            // Scan to the closing quote, honoring backslash escapes so `\"`
            // (and `\\`) don't terminate the string early. The runtime value
            // is the UNESCAPED text: `\"`->`"`, `\\`->`\`. Any other `\x` is
            // kept verbatim (backslash + char) since frontmatter comparison
            // uses the literal text.
            let mut s = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if next == '"' || next == '\\' {
                        s.push(next);
                    } else {
                        s.push(chars[i]);
                        s.push(next);
                    }
                    i += 2;
                } else {
                    s.push(chars[i]);
                    i += 1;
                }
            }
            if i >= chars.len() {
                return Err(BaseParseError::Formula(
                    "unterminated string literal".to_string(),
                ));
            }
            out.push(Tok::Str(s));
            i += 1; // skip closing quote
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < chars.len()
                && chars[i] == '.'
                && i + 1 < chars.len()
                && chars[i + 1].is_ascii_digit()
            {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let s: String = chars[start..i].iter().collect();
            let n: f64 = s
                .parse()
                .map_err(|_| BaseParseError::Formula(format!("bad number literal '{s}'")))?;
            out.push(Tok::Num(n));
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(match s.as_str() {
                "true" => Tok::True,
                "false" => Tok::False,
                "null" => Tok::Null,
                _ => Tok::Ident(s),
            });
            continue;
        }
        let c2 = chars.get(i + 1).copied();
        let (tok, adv) = match (c, c2) {
            ('&', Some('&')) => (Tok::P(P::And), 2),
            ('|', Some('|')) => (Tok::P(P::Or), 2),
            ('=', Some('=')) => (Tok::P(P::Eq), 2),
            ('!', Some('=')) => (Tok::P(P::Ne), 2),
            ('<', Some('=')) => (Tok::P(P::Le), 2),
            ('>', Some('=')) => (Tok::P(P::Ge), 2),
            ('<', _) => (Tok::P(P::Lt), 1),
            ('>', _) => (Tok::P(P::Gt), 1),
            ('+', _) => (Tok::P(P::Plus), 1),
            ('-', _) => (Tok::P(P::Minus), 1),
            ('*', _) => (Tok::P(P::Star), 1),
            ('/', _) => (Tok::P(P::Slash), 1),
            ('%', _) => (Tok::P(P::Percent), 1),
            ('!', _) => (Tok::P(P::Not), 1),
            ('(', _) => (Tok::P(P::LParen), 1),
            (')', _) => (Tok::P(P::RParen), 1),
            ('[', _) => (Tok::P(P::LBracket), 1),
            (']', _) => (Tok::P(P::RBracket), 1),
            (',', _) => (Tok::P(P::Comma), 1),
            ('.', _) => (Tok::P(P::Dot), 1),
            (other, _) => {
                return Err(BaseParseError::Formula(format!(
                    "unexpected character '{other}'"
                )))
            }
        };
        out.push(tok);
        i += adv;
    }
    Ok(out)
}

/// Maximum nesting depth for formula parse/eval recursion. A `.base` file
/// is untrusted input (a vault is often a synced folder), and the recursive-
/// descent parser + tree-walking evaluator would stack-overflow (uncatchable
/// abort) on deeply nested `!`/`(` chains without a cap. Reuses the same
/// constant as [`super::MAX_NESTING_DEPTH`].
const MAX_NESTING_DEPTH: usize = 128;

/// Maximum tokens in one formula. [`MAX_NESTING_DEPTH`] bounds *recursive
/// parsing*, but a flat operator chain (`1+1+1+…`) is parsed iteratively into
/// a left-nested tree whose DROP is still recursive — measured: 5,000 terms
/// drop fine, 20,000 overflow the stack (uncatchable abort). Every token
/// yields at most one AST node, so this bounds the tree, and every recursive
/// walk over it, to a size any thread stack handles.
const MAX_FORMULA_TOKENS: usize = 4096;

struct Parser<'t> {
    toks: &'t [Tok],
    pos: usize,
    depth: usize,
}

impl<'t> Parser<'t> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn advance(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn eat_punct(&mut self, p: P) -> bool {
        if matches!(self.peek(), Some(Tok::P(x)) if *x == p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, p: P, what: &str) -> Result<(), BaseParseError> {
        if self.eat_punct(p) {
            Ok(())
        } else {
            Err(BaseParseError::Formula(format!("expected '{what}'")))
        }
    }

    fn check_depth(&self) -> Result<(), BaseParseError> {
        if self.depth > MAX_NESTING_DEPTH {
            Err(BaseParseError::Formula(
                "maximum nesting depth exceeded".to_string(),
            ))
        } else {
            Ok(())
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, BaseParseError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_and()?;
        while self.eat_punct(P::Or) {
            let rhs = self.parse_and()?;
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_equality()?;
        while self.eat_punct(P::And) {
            let rhs = self.parse_equality()?;
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_comparison()?;
        loop {
            let op = if self.eat_punct(P::Eq) {
                BinOp::Eq
            } else if self.eat_punct(P::Ne) {
                BinOp::Ne
            } else {
                break;
            };
            let rhs = self.parse_comparison()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_additive()?;
        loop {
            let op = if self.eat_punct(P::Le) {
                BinOp::Le
            } else if self.eat_punct(P::Ge) {
                BinOp::Ge
            } else if self.eat_punct(P::Lt) {
                BinOp::Lt
            } else if self.eat_punct(P::Gt) {
                BinOp::Gt
            } else {
                break;
            };
            let rhs = self.parse_additive()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            let op = if self.eat_punct(P::Plus) {
                BinOp::Add
            } else if self.eat_punct(P::Minus) {
                BinOp::Sub
            } else {
                break;
            };
            let rhs = self.parse_multiplicative()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, BaseParseError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.eat_punct(P::Star) {
                BinOp::Mul
            } else if self.eat_punct(P::Slash) {
                BinOp::Div
            } else if self.eat_punct(P::Percent) {
                BinOp::Mod
            } else {
                break;
            };
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, BaseParseError> {
        if self.eat_punct(P::Not) {
            self.depth += 1;
            self.check_depth()?;
            let inner = self.parse_unary()?;
            self.depth -= 1;
            return Ok(Expr::Unary(UnOp::Not, Box::new(inner)));
        }
        if self.eat_punct(P::Minus) {
            self.depth += 1;
            self.check_depth()?;
            let inner = self.parse_unary()?;
            self.depth -= 1;
            return Ok(Expr::Unary(UnOp::Neg, Box::new(inner)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, BaseParseError> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat_punct(P::Dot) {
                let name = match self.advance() {
                    Some(Tok::Ident(s)) => s,
                    other => {
                        return Err(BaseParseError::Formula(format!(
                            "expected a property/method name after '.', found {other:?}"
                        )))
                    }
                };
                if self.eat_punct(P::LParen) {
                    // Both postfix branches recurse into `parse_expr`, so both
                    // count as a nesting level like the calls in
                    // `parse_primary`. A plain property access (`.name`) does
                    // not recurse and needs no increment.
                    self.depth += 1;
                    self.check_depth()?;
                    let args = self.parse_args()?;
                    self.depth -= 1;
                    expr = Expr::MethodCall(Box::new(expr), name, args);
                } else {
                    expr = Expr::Property(Box::new(expr), name);
                }
            } else if self.eat_punct(P::LBracket) {
                self.depth += 1;
                self.check_depth()?;
                let idx = self.parse_expr()?;
                self.depth -= 1;
                self.expect_punct(P::RBracket, "]")?;
                expr = Expr::Index(Box::new(expr), Box::new(idx));
            } else {
                break;
            }
        }
        Ok(expr)
    }

    /// Consume `args...)` — the caller has already eaten the opening `(`.
    fn parse_args(&mut self) -> Result<Vec<Expr>, BaseParseError> {
        let mut args = Vec::new();
        if self.eat_punct(P::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_expr()?);
            if self.eat_punct(P::Comma) {
                continue;
            }
            self.expect_punct(P::RParen, ")")?;
            break;
        }
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, BaseParseError> {
        match self.advance() {
            Some(Tok::Num(n)) => Ok(Expr::Number(n)),
            Some(Tok::Str(s)) => Ok(Expr::Str(s)),
            Some(Tok::True) => Ok(Expr::Bool(true)),
            Some(Tok::False) => Ok(Expr::Bool(false)),
            Some(Tok::Null) => Ok(Expr::Null),
            Some(Tok::Ident(name)) => {
                if self.eat_punct(P::LParen) {
                    self.depth += 1;
                    self.check_depth()?;
                    let args = self.parse_args()?;
                    self.depth -= 1;
                    Ok(Expr::FnCall(name, args))
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            Some(Tok::P(P::LParen)) => {
                self.depth += 1;
                self.check_depth()?;
                let inner = self.parse_expr()?;
                self.depth -= 1;
                self.expect_punct(P::RParen, ")")?;
                Ok(inner)
            }
            Some(Tok::P(P::LBracket)) => {
                self.depth += 1;
                self.check_depth()?;
                let mut items = Vec::new();
                if !self.eat_punct(P::RBracket) {
                    loop {
                        items.push(self.parse_expr()?);
                        if self.eat_punct(P::Comma) {
                            continue;
                        }
                        self.expect_punct(P::RBracket, "]")?;
                        break;
                    }
                }
                self.depth -= 1;
                Ok(Expr::List(items))
            }
            other => Err(BaseParseError::Formula(format!(
                "unexpected token {other:?} in formula"
            ))),
        }
    }
}

/// Parse a formula expression string (e.g. a `.base` filter leaf, formula,
/// or summary expression) into an [`Expr`] tree.
pub fn parse_formula(text: &str) -> Result<Expr, BaseParseError> {
    let toks = lex(text)?;
    let mut p = Parser {
        toks: &toks,
        pos: 0,
        depth: 0,
    };
    let expr = p.parse_expr()?;
    if p.pos != p.toks.len() {
        return Err(BaseParseError::Formula(format!(
            "unexpected trailing tokens after position {}",
            p.pos
        )));
    }
    Ok(expr)
}
