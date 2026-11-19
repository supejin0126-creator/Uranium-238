use super::values::strip_suffix_ci;

const MAX_CALC_DEPTH: usize = 32;
const MAX_CALC_TOKENS: usize = 256;

/// Linear combination of CSS length units produced by evaluating a `calc(...)` expression.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CalcLength {
    pub px: f32,
    pub percent: f32,
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
}

impl CalcLength {
    #[inline]
    pub const fn zero() -> Self {
        Self {
            px: 0.0,
            percent: 0.0,
            em: 0.0,
            rem: 0.0,
            vw: 0.0,
            vh: 0.0,
        }
    }

    #[inline]
    pub fn resolve_units(self, font_size: f32, root_font_size: f32, vw: f32, vh: f32) -> Self {
        let px = self.px
            + self.em * font_size
            + self.rem * root_font_size
            + vw * (self.vw / 100.0)
            + vh * (self.vh / 100.0);
        Self {
            px: if px.is_finite() { px } else { 0.0 },
            percent: self.percent,
            em: 0.0,
            rem: 0.0,
            vw: 0.0,
            vh: 0.0,
        }
    }

    #[inline]
    pub fn eval(self, pct_base: f32, vw: f32, vh: f32) -> f32 {
        let val = self.px
            + pct_base * (self.percent / 100.0)
            + self.em * 16.0
            + self.rem * 16.0
            + vw * (self.vw / 100.0)
            + vh * (self.vh / 100.0);
        if val.is_finite() {
            val
        } else {
            0.0
        }
    }

    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self {
            px: self.px + rhs.px,
            percent: self.percent + rhs.percent,
            em: self.em + rhs.em,
            rem: self.rem + rhs.rem,
            vw: self.vw + rhs.vw,
            vh: self.vh + rhs.vh,
        }
    }

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self {
            px: self.px - rhs.px,
            percent: self.percent - rhs.percent,
            em: self.em - rhs.em,
            rem: self.rem - rhs.rem,
            vw: self.vw - rhs.vw,
            vh: self.vh - rhs.vh,
        }
    }

    #[inline]
    fn scale(self, s: f32) -> Option<Self> {
        let out = Self {
            px: self.px * s,
            percent: self.percent * s,
            em: self.em * s,
            rem: self.rem * s,
            vw: self.vw * s,
            vh: self.vh * s,
        };
        if out.is_finite() {
            Some(out)
        } else {
            None
        }
    }

    #[inline]
    fn is_finite(self) -> bool {
        self.px.is_finite()
            && self.percent.is_finite()
            && self.em.is_finite()
            && self.rem.is_finite()
            && self.vw.is_finite()
            && self.vh.is_finite()
    }
}

#[derive(Debug, Clone, Copy)]
enum CalcTok {
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Number(f32),
    Dim(CalcLength),
}

#[derive(Debug, Clone, Copy)]
enum CalcVal {
    Scalar(f32),
    Length(CalcLength),
}

impl CalcVal {
    fn as_len(self) -> Option<CalcLength> {
        match self {
            CalcVal::Length(l) => Some(l),
            CalcVal::Scalar(0.0) => Some(CalcLength::zero()),
            CalcVal::Scalar(_) => None,
        }
    }
}

/// Parses and evaluates a CSS `calc(...)` expression (without requiring layout percentage base).
pub fn parse_calc(input: &str) -> Option<CalcLength> {
    let trimmed = input.trim();
    if trimmed.len() < 6 || !trimmed[..5].eq_ignore_ascii_case("calc(") || !trimmed.ends_with(')')
    {
        return None;
    }
    let inner = &trimmed[5..trimmed.len() - 1];
    let toks = tokenize_calc(inner)?;
    if toks.is_empty() || toks.len() > MAX_CALC_TOKENS {
        return None;
    }
    let mut p = CalcParser { toks: &toks, pos: 0 };
    let val = p.parse_expr(0)?;
    if p.pos != p.toks.len() {
        return None;
    }
    let out = val.as_len()?;
    if out.is_finite() {
        Some(out)
    } else {
        None
    }
}

fn tokenize_calc(input: &str) -> Option<Vec<CalcTok>> {
    let mut toks = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if toks.len() >= MAX_CALC_TOKENS {
            return None;
        }
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'+' => {
                toks.push(CalcTok::Plus);
                i += 1;
            }
            b'-' => {
                let prev_is_op = toks.is_empty()
                    || matches!(
                        toks.last(),
                        Some(
                            CalcTok::Plus
                                | CalcTok::Minus
                                | CalcTok::Star
                                | CalcTok::Slash
                                | CalcTok::LParen
                        )
                    );
                if prev_is_op
                    && i + 1 < bytes.len()
                    && (bytes[i + 1].is_ascii_digit() || bytes[i + 1] == b'.')
                {
                    let (tok, next_i) = read_num_or_dim(input, i)?;
                    toks.push(tok);
                    i = next_i;
                } else {
                    toks.push(CalcTok::Minus);
                    i += 1;
                }
            }
            b'*' => {
                toks.push(CalcTok::Star);
                i += 1;
            }
            b'/' => {
                toks.push(CalcTok::Slash);
                i += 1;
            }
            b'(' => {
                toks.push(CalcTok::LParen);
                i += 1;
            }
            b')' => {
                toks.push(CalcTok::RParen);
                i += 1;
            }
            _ if b.is_ascii_digit() || b == b'.' => {
                let (tok, next_i) = read_num_or_dim(input, i)?;
                toks.push(tok);
                i = next_i;
            }
            _ => return None,
        }
    }
    Some(toks)
}

fn read_num_or_dim(input: &str, start: usize) -> Option<(CalcTok, usize)> {
    let bytes = input.as_bytes();
    let mut i = start;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            seen_digit = true;
            i += 1;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    let num: f32 = input[start..i].parse().ok()?;
    if !num.is_finite() {
        return None;
    }
    let unit_start = i;
    if i < bytes.len() && bytes[i] == b'%' {
        i += 1;
        let len = CalcLength {
            percent: num,
            ..CalcLength::zero()
        };
        return Some((CalcTok::Dim(len), i));
    }
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == unit_start {
        return Some((CalcTok::Number(num), i));
    }
    let unit = &input[unit_start..i];
    let len = if unit.eq_ignore_ascii_case("px") {
        CalcLength {
            px: num,
            ..CalcLength::zero()
        }
    } else if unit.eq_ignore_ascii_case("em") {
        CalcLength {
            em: num,
            ..CalcLength::zero()
        }
    } else if unit.eq_ignore_ascii_case("rem") {
        CalcLength {
            rem: num,
            ..CalcLength::zero()
        }
    } else if unit.eq_ignore_ascii_case("vw") {
        CalcLength {
            vw: num,
            ..CalcLength::zero()
        }
    } else if unit.eq_ignore_ascii_case("vh") {
        CalcLength {
            vh: num,
            ..CalcLength::zero()
        }
    } else if unit.eq_ignore_ascii_case("pt") {
        CalcLength {
            px: num * (4.0 / 3.0),
            ..CalcLength::zero()
        }
    } else {
        return None;
    };
    let _ = strip_suffix_ci(unit, "");
    Some((CalcTok::Dim(len), i))
}

struct CalcParser<'a> {
    toks: &'a [CalcTok],
    pos: usize,
}

impl<'a> CalcParser<'a> {
    fn peek(&self) -> Option<CalcTok> {
        self.toks.get(self.pos).copied()
    }

    fn parse_expr(&mut self, depth: usize) -> Option<CalcVal> {
        if depth > MAX_CALC_DEPTH {
            return None;
        }
        let mut lhs = self.parse_term(depth)?;
        while let Some(op) = self.peek() {
            match op {
                CalcTok::Plus => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth)?;
                    lhs = combine_add_sub(lhs, rhs, true)?;
                }
                CalcTok::Minus => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth)?;
                    lhs = combine_add_sub(lhs, rhs, false)?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Option<CalcVal> {
        let mut lhs = self.parse_unary(depth)?;
        while let Some(op) = self.peek() {
            match op {
                CalcTok::Star => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = match (lhs, rhs) {
                        (CalcVal::Scalar(a), CalcVal::Scalar(b)) => {
                            let v = a * b;
                            if v.is_finite() {
                                CalcVal::Scalar(v)
                            } else {
                                return None;
                            }
                        }
                        (CalcVal::Length(l), CalcVal::Scalar(s))
                        | (CalcVal::Scalar(s), CalcVal::Length(l)) => {
                            CalcVal::Length(l.scale(s)?)
                        }
                        (CalcVal::Length(_), CalcVal::Length(_)) => return None,
                    };
                }
                CalcTok::Slash => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = match (lhs, rhs) {
                        (CalcVal::Scalar(a), CalcVal::Scalar(b)) => {
                            if b == 0.0 || !b.is_finite() {
                                return None;
                            }
                            let v = a / b;
                            if v.is_finite() {
                                CalcVal::Scalar(v)
                            } else {
                                return None;
                            }
                        }
                        (CalcVal::Length(l), CalcVal::Scalar(b)) => {
                            if b == 0.0 || !b.is_finite() {
                                return None;
                            }
                            CalcVal::Length(l.scale(1.0 / b)?)
                        }
                        (_, CalcVal::Length(_)) => return None,
                    };
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Option<CalcVal> {
        match self.peek()? {
            CalcTok::Plus => {
                self.pos += 1;
                self.parse_unary(depth)
            }
            CalcTok::Minus => {
                self.pos += 1;
                match self.parse_unary(depth)? {
                    CalcVal::Scalar(s) => Some(CalcVal::Scalar(-s)),
                    CalcVal::Length(l) => Some(CalcVal::Length(l.scale(-1.0)?)),
                }
            }
            _ => self.parse_primary(depth),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Option<CalcVal> {
        match self.peek()? {
            CalcTok::LParen => {
                self.pos += 1;
                let v = self.parse_expr(depth + 1)?;
                match self.peek()? {
                    CalcTok::RParen => {
                        self.pos += 1;
                        Some(v)
                    }
                    _ => None,
                }
            }
            CalcTok::Number(n) => {
                self.pos += 1;
                Some(CalcVal::Scalar(n))
            }
            CalcTok::Dim(l) => {
                self.pos += 1;
                Some(CalcVal::Length(l))
            }
            _ => None,
        }
    }
}

fn combine_add_sub(lhs: CalcVal, rhs: CalcVal, is_add: bool) -> Option<CalcVal> {
    match (lhs, rhs) {
        (CalcVal::Scalar(a), CalcVal::Scalar(b)) => {
            let v = if is_add { a + b } else { a - b };
            if v.is_finite() {
                Some(CalcVal::Scalar(v))
            } else {
                None
            }
        }
        (CalcVal::Length(a), CalcVal::Length(b)) => {
            Some(CalcVal::Length(if is_add { a.add(b) } else { a.sub(b) }))
        }
        (CalcVal::Length(l), CalcVal::Scalar(0.0)) => Some(CalcVal::Length(l)),
        (CalcVal::Scalar(0.0), CalcVal::Length(l)) => {
            let out = if is_add { l } else { l.scale(-1.0)? };
            Some(CalcVal::Length(out))
        }
        (CalcVal::Length(_), CalcVal::Scalar(_)) | (CalcVal::Scalar(_), CalcVal::Length(_)) => None,
    }
}
