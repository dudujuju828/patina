//! Parses tokens into statements. Grammar, lowest precedence first:
//!   stmt  := ident '=' expr | 'def' ident '(' params ')' '=' expr
//!   expr  := sum ('|' ident ['(' args ')'])*        a | f(x)  means  f(a, x)
//!   sum   := prod (('+' | '-') prod)*
//!   prod  := unary (('*' | '/') unary)*
//!   unary := '-' unary | atom
//!   atom  := number | string | ident | ident '(' args ')' | '(' expr ')'

use crate::lexer::{describe, Tok, Token};

#[derive(Debug, Clone)]
pub enum Expr {
    Num(f32),
    Str(String),
    Var(String, usize),
    Call { name: String, args: Vec<Arg>, line: usize },
    Bin { op: char, l: Box<Expr>, r: Box<Expr>, line: usize },
    Neg(Box<Expr>, usize),
}

#[derive(Debug, Clone)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Assign { name: String, expr: Expr },
    Def { name: String, params: Vec<Param>, body: Expr, line: usize },
}

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// How deep the expression being parsed is (brackets, calls and chained operators). Evaluation
    /// recurses as deep as this, so it is capped.
    depth: usize,
}

/// Deeper expressions are refused with a hint; real scripts stay far below this.
const MAX_DEPTH: usize = 1000;

impl Parser {
    pub fn new(toks: Vec<Token>) -> Self {
        Parser { toks, pos: 0, depth: 0 }
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("line {}: expression nested or chained more than {MAX_DEPTH} deep; split it into named steps", self.line()));
        }
        Ok(())
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek2(&self) -> &Tok {
        &self.toks[(self.pos + 1).min(self.toks.len() - 1)].tok
    }
    fn line(&self) -> usize {
        self.toks[self.pos].line
    }
    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn expect_op(&mut self, c: char) -> Result<(), String> {
        let line = self.line();
        match self.next().tok {
            Tok::Op(x) if x == c => Ok(()),
            t => Err(format!("line {line}: expected '{c}', found {}", describe(&t))),
        }
    }
    fn ident(&mut self, what: &str) -> Result<String, String> {
        let line = self.line();
        match self.next().tok {
            Tok::Ident(s) => Ok(s),
            t => Err(format!("line {line}: expected {what}, found {}", describe(&t))),
        }
    }

    pub fn program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Tok::Eof => break,
                Tok::Newline => {
                    self.next();
                }
                _ => {
                    out.push(self.stmt()?);
                    match self.peek() {
                        Tok::Newline => {
                            self.next();
                        }
                        Tok::Eof => {}
                        t => {
                            return Err(format!(
                                "line {}: expected the end of the line, found {} (one statement per line; continue a line with | or an operator)",
                                self.line(),
                                describe(t)
                            ))
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn stmt(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let name = self.ident("a statement like `name = ...` or `def name(...) = ...`")?;
        if name == "def" {
            let fname = self.ident("a recipe name after 'def'")?;
            self.expect_op('(')?;
            let mut params = Vec::new();
            while *self.peek() != Tok::Op(')') {
                let p = self.ident("a parameter name")?;
                let default = if *self.peek() == Tok::Op('=') {
                    self.next();
                    Some(self.expr()?)
                } else {
                    None
                };
                params.push(Param { name: p, default });
                if *self.peek() == Tok::Op(',') {
                    self.next();
                } else {
                    break;
                }
            }
            self.expect_op(')')?;
            self.expect_op('=')?;
            let body = self.expr()?;
            return Ok(Stmt::Def { name: fname, params, body, line });
        }
        self.expect_op('=')?;
        let expr = self.expr()?;
        Ok(Stmt::Assign { name, expr })
    }

    pub fn expr(&mut self) -> Result<Expr, String> {
        let base = self.depth;
        let r = self.expr_inner();
        self.depth = base;
        r
    }

    fn expr_inner(&mut self) -> Result<Expr, String> {
        let mut e = self.sum()?;
        while *self.peek() == Tok::Op('|') {
            self.deeper()?;
            self.next();
            let line = self.line();
            let f = self.ident("a function name after '|'")?;
            let mut args = vec![Arg { name: None, value: e }];
            if *self.peek() == Tok::Op('(') {
                self.next();
                args.extend(self.args()?);
            }
            e = Expr::Call { name: f, args, line };
        }
        Ok(e)
    }

    fn sum(&mut self) -> Result<Expr, String> {
        let mut l = self.prod()?;
        while let Tok::Op(c @ ('+' | '-')) = *self.peek() {
            self.deeper()?;
            let line = self.line();
            self.next();
            let r = self.prod()?;
            l = Expr::Bin { op: c, l: Box::new(l), r: Box::new(r), line };
        }
        Ok(l)
    }

    fn prod(&mut self) -> Result<Expr, String> {
        let mut l = self.unary()?;
        while let Tok::Op(c @ ('*' | '/')) = *self.peek() {
            self.deeper()?;
            let line = self.line();
            self.next();
            let r = self.unary()?;
            l = Expr::Bin { op: c, l: Box::new(l), r: Box::new(r), line };
        }
        Ok(l)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if *self.peek() == Tok::Op('-') {
            let line = self.line();
            self.next();
            self.deeper()?;
            let r = self.unary();
            self.depth -= 1;
            return Ok(Expr::Neg(Box::new(r?), line));
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let line = self.line();
        match self.next().tok {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => {
                if *self.peek() == Tok::Op('(') {
                    self.next();
                    self.deeper()?;
                    let args = self.args();
                    self.depth -= 1;
                    Ok(Expr::Call { name, args: args?, line })
                } else {
                    Ok(Expr::Var(name, line))
                }
            }
            Tok::Op('(') => {
                self.deeper()?;
                let e = self.expr();
                self.depth -= 1;
                let e = e?;
                self.expect_op(')')?;
                Ok(e)
            }
            t => Err(format!("line {line}: expected a value, found {}", describe(&t))),
        }
    }

    /// Arguments after '(' up to and including ')'. `name=value` is a keyword argument.
    fn args(&mut self) -> Result<Vec<Arg>, String> {
        let mut out = Vec::new();
        while *self.peek() != Tok::Op(')') {
            let named = matches!(self.peek(), Tok::Ident(_)) && *self.peek2() == Tok::Op('=');
            let name = if named {
                let n = self.ident("an argument name")?;
                self.next();
                Some(n)
            } else {
                None
            };
            out.push(Arg { name, value: self.expr()? });
            if *self.peek() == Tok::Op(',') {
                self.next();
            } else {
                break;
            }
        }
        self.expect_op(')')?;
        Ok(out)
    }
}
