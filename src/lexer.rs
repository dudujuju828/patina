//! Turns source text into tokens. Newlines end statements, except inside brackets, after an operator,
//! or before a line that starts with `|` (so pipes can continue onto the next line).

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Num(f32),
    Str(String),
    Op(char),
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

pub fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(s) => format!("string \"{s}\""),
        Tok::Op(c) => format!("'{c}'"),
        Tok::Newline => "end of line".into(),
        Tok::Eof => "end of file".into(),
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut raw = Vec::new();
    let (mut i, mut line, mut depth) = (0usize, 1usize, 0i32);
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                if depth == 0 {
                    raw.push(Token { tok: Tok::Newline, line });
                }
                line += 1;
                i += 1;
            }
            ' ' | '\t' | '\r' => i += 1,
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '"' => {
                let start = i + 1;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\n' {
                        return Err(format!("line {line}: string is not closed (missing \")"));
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(format!("line {line}: string is not closed (missing \")"));
                }
                let s: String = chars[start..i].iter().collect();
                i += 1;
                raw.push(Token { tok: Tok::Str(s), line });
            }
            c if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                let v: f32 = s.parse().map_err(|_| format!("line {line}: '{s}' is not a number"))?;
                raw.push(Token { tok: Tok::Num(v), line });
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                raw.push(Token { tok: Tok::Ident(chars[start..i].iter().collect()), line });
            }
            '(' => {
                depth += 1;
                raw.push(Token { tok: Tok::Op(c), line });
                i += 1;
            }
            ')' => {
                depth -= 1;
                raw.push(Token { tok: Tok::Op(c), line });
                i += 1;
            }
            '+' | '-' | '*' | '/' | ',' | '=' | '|' => {
                raw.push(Token { tok: Tok::Op(c), line });
                i += 1;
            }
            _ => return Err(format!("line {line}: unexpected character '{c}'")),
        }
    }

    // Drop newlines that don't end a statement: blank lines, after an operator, before a `|` line.
    let mut out: Vec<Token> = Vec::with_capacity(raw.len() + 1);
    for (idx, t) in raw.iter().enumerate() {
        if t.tok == Tok::Newline {
            let after_op = matches!(out.last().map(|x| &x.tok), Some(Tok::Op(c)) if "+-*/|=,(".contains(*c));
            let blank = matches!(out.last().map(|x| &x.tok), None | Some(Tok::Newline));
            let next = raw[idx + 1..].iter().find(|x| x.tok != Tok::Newline);
            let before_pipe = matches!(next.map(|x| &x.tok), Some(Tok::Op('|')));
            if after_op || blank || before_pipe {
                continue;
            }
        }
        out.push(t.clone());
    }
    out.push(Token { tok: Tok::Eof, line });
    Ok(out)
}
