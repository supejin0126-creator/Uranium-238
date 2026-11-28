#[derive(Debug, Clone, PartialEq)]
pub enum RawTemplatePart {
    Lit(String),
    ExprSrc(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Str(String),
    Regex(String, String),
    Template(Vec<RawTemplatePart>),
    Ident(String),
    // Keywords
    Let,
    Const,
    Var,
    Function,
    Async,
    Await,
    Return,
    If,
    Else,
    While,
    Do,
    Switch,
    Case,
    Default,
    For,
    Of,
    In,
    Break,
    Continue,
    Try,
    Catch,
    Finally,
    Throw,
    Typeof,
    Void,
    Instanceof,
    New,
    This,
    Class,
    Extends,
    Super,
    Static,
    True,
    False,
    Null,
    Undefined,
    // Punctuation & operators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Dot,
    Ellipsis,
    QuestionDot,
    Colon,
    Question,
    QuestionQuestion,
    Arrow,
    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    Percent,
    PlusPlus,
    MinusMinus,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    EqEq,
    EqEqEq,
    Bang,
    BangEq,
    BangEqEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AmpAmp,
    PipePipe,
    BitAnd,
    BitOr,
    BitXor,
    Tilde,
    Shl,
    Shr,
    UShr,
    BitAndEq,
    BitOrEq,
    BitXorEq,
    ShlEq,
    ShrEq,
    UShrEq,
    Eof,
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut lexer = Lexer {
        chars: src.chars().collect(),
        pos: 0,
    };
    lexer.lex_all()
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn next_ch(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn lex_all(&mut self) -> Result<Vec<Token>, String> {
        let mut tokens = Vec::with_capacity(self.chars.len() / 3 + 8);
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.pos += 1;
                continue;
            }
            if ch == '/' && self.peek_at(1) == Some('/') {
                self.pos += 2;
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }
            if ch == '/' && self.peek_at(1) == Some('*') {
                self.pos += 2;
                while self.pos < self.chars.len() {
                    if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                        self.pos += 2;
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }
            if ch == '/' && !prev_tok_ends_expr(tokens.last()) {
                let (pat, flags) = self.read_regex_literal()?;
                tokens.push(Token::Regex(pat, flags));
                continue;
            }
            if ch == '\'' || ch == '"' {
                tokens.push(Token::Str(self.read_string(ch)?));
                continue;
            }
            if ch == '`' {
                tokens.push(Token::Template(self.read_template()?));
                continue;
            }
            if ch.is_ascii_digit()
                || (ch == '.' && self.peek_at(1).is_some_and(|d| d.is_ascii_digit()))
            {
                tokens.push(Token::Number(self.read_number()?));
                continue;
            }
            if is_ident_start(ch) {
                tokens.push(self.read_ident_or_kw());
                continue;
            }
            tokens.push(self.read_punct()?);
        }
        tokens.push(Token::Eof);
        Ok(tokens)
    }

    fn read_string(&mut self, quote: char) -> Result<String, String> {
        self.pos += 1; // skip opening quote
        let mut out = String::new();
        while let Some(ch) = self.next_ch() {
            if ch == quote {
                return Ok(out);
            }
            if ch == '\\' {
                let esc = self
                    .next_ch()
                    .ok_or_else(|| "Unterminated string escape".to_owned())?;
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '"' => out.push('"'),
                    '`' => out.push('`'),
                    '0' => out.push('\0'),
                    'u' => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            if let Some(h) = self.next_ch() {
                                hex.push(h);
                            }
                        }
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(c) = char::from_u32(code) {
                                out.push(c);
                            }
                        }
                    }
                    other => out.push(other),
                }
            } else {
                out.push(ch);
            }
        }
        Err("Unterminated string literal".to_owned())
    }

    fn read_template(&mut self) -> Result<Vec<RawTemplatePart>, String> {
        self.pos += 1; // skip opening `
        let mut parts = Vec::new();
        let mut lit = String::new();

        while let Some(ch) = self.next_ch() {
            if ch == '`' {
                if !lit.is_empty() || parts.is_empty() {
                    parts.push(RawTemplatePart::Lit(lit));
                }
                return Ok(parts);
            }
            if ch == '\\' {
                let esc = self
                    .next_ch()
                    .ok_or_else(|| "Unterminated template escape".to_owned())?;
                match esc {
                    'n' => lit.push('\n'),
                    'r' => lit.push('\r'),
                    't' => lit.push('\t'),
                    '\\' => lit.push('\\'),
                    '`' => lit.push('`'),
                    '$' => lit.push('$'),
                    other => lit.push(other),
                }
                continue;
            }
            if ch == '$' && self.peek() == Some('{') {
                self.pos += 1; // consume '{'
                if !lit.is_empty() {
                    parts.push(RawTemplatePart::Lit(std::mem::take(&mut lit)));
                }
                let expr_src = self.read_template_expr()?;
                parts.push(RawTemplatePart::ExprSrc(expr_src));
                continue;
            }
            lit.push(ch);
        }
        Err("Unterminated template literal".to_owned())
    }

    fn read_template_expr(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut depth = 1usize;
        let mut quote: Option<char> = None;

        while let Some(ch) = self.next_ch() {
            if let Some(q) = quote {
                out.push(ch);
                if ch == '\\' {
                    if let Some(next) = self.next_ch() {
                        out.push(next);
                    }
                } else if ch == q {
                    quote = None;
                }
                continue;
            }
            if ch == '\'' || ch == '"' || ch == '`' {
                quote = Some(ch);
                out.push(ch);
                continue;
            }
            if ch == '{' {
                depth += 1;
                out.push(ch);
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    return Ok(out);
                }
                out.push(ch);
            } else {
                out.push(ch);
            }
        }
        Err("Unterminated ${...} in template literal".to_owned())
    }

    fn read_number(&mut self) -> Result<f64, String> {
        let mut s = String::new();
        if self.peek() == Some('0') {
            let radix = match self.peek_at(1) {
                Some('x' | 'X') => Some(16),
                Some('b' | 'B') => Some(2),
                Some('o' | 'O') => Some(8),
                _ => None,
            };
            if let Some(r) = radix {
                self.pos += 2;
                while let Some(ch) = self.peek() {
                    if ch == '_' {
                        self.pos += 1;
                    } else if ch.is_digit(r) {
                        s.push(ch);
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let val = u64::from_str_radix(&s, r).map_err(|e| e.to_string())?;
                return Ok(val as f64);
            }
        }
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || ch == '.' || ch == '_' {
                if ch != '_' {
                    s.push(ch);
                }
                self.pos += 1;
            } else if (ch == 'e' || ch == 'E') && !s.contains(['e', 'E']) {
                s.push(ch);
                self.pos += 1;
                if matches!(self.peek(), Some('+' | '-')) {
                    s.push(self.next_ch().unwrap());
                }
            } else {
                break;
            }
        }
        s.parse::<f64>()
            .map_err(|_| format!("Invalid number literal: {s}"))
    }

    fn read_ident_or_kw(&mut self) -> Token {
        let mut s = String::new();
        while let Some(ch) = self.peek() {
            if is_ident_continue(ch) {
                s.push(ch);
                self.pos += 1;
            } else {
                break;
            }
        }
        match s.as_str() {
            "let" => Token::Let,
            "const" => Token::Const,
            "var" => Token::Var,
            "function" => Token::Function,
            "async" => Token::Async,
            "await" => Token::Await,
            "return" => Token::Return,
            "if" => Token::If,
            "else" => Token::Else,
            "while" => Token::While,
            "do" => Token::Do,
            "switch" => Token::Switch,
            "case" => Token::Case,
            "default" => Token::Default,
            "for" => Token::For,
            "of" => Token::Of,
            "in" => Token::In,
            "break" => Token::Break,
            "continue" => Token::Continue,
            "try" => Token::Try,
            "catch" => Token::Catch,
            "finally" => Token::Finally,
            "throw" => Token::Throw,
            "typeof" => Token::Typeof,
            "void" => Token::Void,
            "instanceof" => Token::Instanceof,
            "new" => Token::New,
            "this" => Token::This,
            "class" => Token::Class,
            "extends" => Token::Extends,
            "super" => Token::Super,
            "static" => Token::Static,
            "true" => Token::True,
            "false" => Token::False,
            "null" => Token::Null,
            "undefined" => Token::Undefined,
            _ => Token::Ident(s),
        }
    }

    fn read_punct(&mut self) -> Result<Token, String> {
        let ch = self.next_ch().unwrap();
        let next = self.peek();
        let next2 = self.peek_at(1);
        let tok = match (ch, next, next2) {
            ('(', _, _) => Token::LParen,
            (')', _, _) => Token::RParen,
            ('{', _, _) => Token::LBrace,
            ('}', _, _) => Token::RBrace,
            ('[', _, _) => Token::LBracket,
            (']', _, _) => Token::RBracket,
            (';', _, _) => Token::Semi,
            (',', _, _) => Token::Comma,
            ('.', Some('.'), Some('.')) => {
                self.pos += 2;
                Token::Ellipsis
            }
            ('.', _, _) => Token::Dot,
            (':', _, _) => Token::Colon,
            ('?', Some('.'), _) => {
                self.pos += 1;
                Token::QuestionDot
            }
            ('?', Some('?'), _) => {
                self.pos += 1;
                Token::QuestionQuestion
            }
            ('?', _, _) => Token::Question,
            ('=', Some('>'), _) => {
                self.pos += 1;
                Token::Arrow
            }
            ('=', Some('='), Some('=')) => {
                self.pos += 2;
                Token::EqEqEq
            }
            ('=', Some('='), _) => {
                self.pos += 1;
                Token::EqEq
            }
            ('=', _, _) => Token::Eq,
            ('!', Some('='), Some('=')) => {
                self.pos += 2;
                Token::BangEqEq
            }
            ('!', Some('='), _) => {
                self.pos += 1;
                Token::BangEq
            }
            ('!', _, _) => Token::Bang,
            ('+', Some('+'), _) => {
                self.pos += 1;
                Token::PlusPlus
            }
            ('+', Some('='), _) => {
                self.pos += 1;
                Token::PlusEq
            }
            ('+', _, _) => Token::Plus,
            ('-', Some('-'), _) => {
                self.pos += 1;
                Token::MinusMinus
            }
            ('-', Some('='), _) => {
                self.pos += 1;
                Token::MinusEq
            }
            ('-', _, _) => Token::Minus,
            ('*', Some('*'), _) => {
                self.pos += 1;
                Token::StarStar
            }
            ('*', Some('='), _) => {
                self.pos += 1;
                Token::StarEq
            }
            ('*', _, _) => Token::Star,
            ('/', Some('='), _) => {
                self.pos += 1;
                Token::SlashEq
            }
            ('/', _, _) => Token::Slash,
            ('%', Some('='), _) => {
                self.pos += 1;
                Token::PercentEq
            }
            ('%', _, _) => Token::Percent,
            ('<', Some('<'), Some('=')) => {
                self.pos += 2;
                Token::ShlEq
            }
            ('<', Some('<'), _) => {
                self.pos += 1;
                Token::Shl
            }
            ('<', Some('='), _) => {
                self.pos += 1;
                Token::LtEq
            }
            ('<', _, _) => Token::Lt,
            ('>', Some('>'), Some('>')) => {
                self.pos += 2;
                if self.peek() == Some('=') {
                    self.pos += 1;
                    Token::UShrEq
                } else {
                    Token::UShr
                }
            }
            ('>', Some('>'), Some('=')) => {
                self.pos += 2;
                Token::ShrEq
            }
            ('>', Some('>'), _) => {
                self.pos += 1;
                Token::Shr
            }
            ('>', Some('='), _) => {
                self.pos += 1;
                Token::GtEq
            }
            ('>', _, _) => Token::Gt,
            ('&', Some('&'), _) => {
                self.pos += 1;
                Token::AmpAmp
            }
            ('&', Some('='), _) => {
                self.pos += 1;
                Token::BitAndEq
            }
            ('&', _, _) => Token::BitAnd,
            ('|', Some('|'), _) => {
                self.pos += 1;
                Token::PipePipe
            }
            ('|', Some('='), _) => {
                self.pos += 1;
                Token::BitOrEq
            }
            ('|', _, _) => Token::BitOr,
            ('^', Some('='), _) => {
                self.pos += 1;
                Token::BitXorEq
            }
            ('^', _, _) => Token::BitXor,
            ('~', _, _) => Token::Tilde,
            (other, _, _) => return Err(format!("Unexpected character in JS: '{other}'")),
        };
        Ok(tok)
    }

    fn read_regex_literal(&mut self) -> Result<(String, String), String> {
        self.pos += 1; // skip opening '/'
        let mut pat = String::new();
        let mut in_class = false;
        while let Some(ch) = self.next_ch() {
            if ch == '\\' {
                pat.push('\\');
                let esc = self
                    .next_ch()
                    .ok_or_else(|| "Unterminated regex escape".to_owned())?;
                pat.push(esc);
                continue;
            }
            if ch == '[' {
                in_class = true;
            } else if ch == ']' {
                in_class = false;
            } else if ch == '/' && !in_class {
                let mut flags = String::new();
                while let Some(fc) = self.peek() {
                    if fc.is_ascii_alphabetic() {
                        flags.push(fc);
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                return Ok((pat, flags));
            } else if ch == '\n' || ch == '\r' {
                return Err("Unterminated regular expression literal".to_owned());
            }
            pat.push(ch);
        }
        Err("Unterminated regular expression literal".to_owned())
    }
}

fn prev_tok_ends_expr(tok: Option<&Token>) -> bool {
    matches!(
        tok,
        Some(
            Token::Number(_)
                | Token::Str(_)
                | Token::Template(_)
                | Token::Regex(_, _)
                | Token::Ident(_)
                | Token::This
                | Token::True
                | Token::False
                | Token::Null
                | Token::Undefined
                | Token::RParen
                | Token::RBracket
                | Token::PlusPlus
                | Token::MinusMinus
        )
    )
}

#[inline]
fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || (!ch.is_ascii() && ch.is_alphabetic())
}

#[inline]
fn is_ident_continue(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit()
}
