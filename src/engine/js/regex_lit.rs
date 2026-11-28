use std::cell::RefCell;
use std::rc::Rc;

use super::value::{JsValue, MAX_JS_ARRAY_LEN, MAX_JS_STRING_BYTES};

const MAX_REGEX_STEPS: usize = 50_000;
const MAX_REGEX_DEPTH: usize = 32;

#[derive(Debug, Clone)]
pub struct JsRegExpObj {
    pub pattern: String,
    pub flags: String,
    pub global: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    pub last_index: usize,
}

impl JsRegExpObj {
    pub fn new(pattern: String, flags: String) -> Self {
        let global = flags.contains('g');
        let ignore_case = flags.contains('i');
        let multiline = flags.contains('m');
        Self {
            pattern,
            flags,
            global,
            ignore_case,
            multiline,
            last_index: 0,
        }
    }
}

pub fn eval_regexp_member(rx: &Rc<RefCell<JsRegExpObj>>, prop: &str) -> Option<JsValue> {
    let r = rx.borrow();
    Some(match prop {
        "source" => JsValue::Str(r.pattern.clone()),
        "flags" => JsValue::Str(r.flags.clone()),
        "global" => JsValue::Bool(r.global),
        "ignoreCase" => JsValue::Bool(r.ignore_case),
        "multiline" => JsValue::Bool(r.multiline),
        "lastIndex" => JsValue::Number(r.last_index as f64),
        _ => return None,
    })
}

pub fn call_regexp_method(
    rx: &Rc<RefCell<JsRegExpObj>>,
    method: &str,
    args: &[JsValue],
) -> Option<JsValue> {
    let input = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "test" => Some(JsValue::Bool(run_regexp_once(rx, &input).is_some())),
        "exec" => match run_regexp_once(rx, &input) {
            Some((s_b, e_b)) => Some(JsValue::Array(Rc::new(RefCell::new(vec![
                JsValue::Str(input[s_b..e_b].to_owned()),
            ])))),
            None => Some(JsValue::Null),
        },
        "toString" => {
            let r = rx.borrow();
            Some(JsValue::Str(format!("/{}/{}", r.pattern, r.flags)))
        }
        _ => None,
    }
}

fn run_regexp_once(rx: &Rc<RefCell<JsRegExpObj>>, input: &str) -> Option<(usize, usize)> {
    let mut r = rx.borrow_mut();
    let start = if r.global { char_to_byte(input, r.last_index) } else { 0 };
    let m = find_match(&r.pattern, r.ignore_case, r.multiline, input, start);
    if r.global {
        r.last_index = m.map(|(_, end_b)| input[..end_b].chars().count()).unwrap_or(0);
    }
    m
}

pub fn call_string_regex_method(
    s: &str,
    method: &str,
    args: &[JsValue],
) -> Result<Option<JsValue>, String> {
    let first = args.first().cloned().unwrap_or(JsValue::Undefined);
    let rx_rc = match &first {
        JsValue::RegExp(r) => Rc::clone(r),
        _ => return Ok(None),
    };
    let rx = rx_rc.borrow().clone();
    match method {
        "match" => {
            if rx.global {
                let mut matches = Vec::new();
                let mut pos = 0usize;
                while let Some((sb, eb)) =
                    find_match(&rx.pattern, rx.ignore_case, rx.multiline, s, pos)
                {
                    if matches.len() >= MAX_JS_ARRAY_LEN {
                        break;
                    }
                    matches.push(JsValue::Str(s[sb..eb].to_owned()));
                    pos = advance_past(s, sb, eb)?;
                }
                if matches.is_empty() {
                    Ok(Some(JsValue::Null))
                } else {
                    Ok(Some(JsValue::Array(Rc::new(RefCell::new(matches)))))
                }
            } else {
                match find_match(&rx.pattern, rx.ignore_case, rx.multiline, s, 0) {
                    Some((sb, eb)) => Ok(Some(JsValue::Array(Rc::new(RefCell::new(vec![
                        JsValue::Str(s[sb..eb].to_owned()),
                    ]))))),
                    None => Ok(Some(JsValue::Null)),
                }
            }
        }
        "search" => {
            let idx = find_match(&rx.pattern, rx.ignore_case, rx.multiline, s, 0)
                .map(|(sb, _)| s[..sb].chars().count() as f64)
                .unwrap_or(-1.0);
            Ok(Some(JsValue::Number(idx)))
        }
        "replace" | "replaceAll" => {
            let rep = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            let do_all = rx.global || method == "replaceAll";
            let mut out = String::with_capacity(s.len().min(MAX_JS_STRING_BYTES));
            let mut copy_from = 0usize;
            let mut search_from = 0usize;
            while let Some((sb, eb)) =
                find_match(&rx.pattern, rx.ignore_case, rx.multiline, s, search_from)
            {
                let repl_expanded = expand_replacement(&rep, &s[sb..eb]);
                if out.len() + (sb - copy_from) + repl_expanded.len() > MAX_JS_STRING_BYTES {
                    return Err("RangeError: String length exceeds limit".to_owned());
                }
                out.push_str(&s[copy_from..sb]);
                out.push_str(&repl_expanded);
                copy_from = eb;
                if !do_all {
                    break;
                }
                if eb > sb {
                    search_from = eb;
                } else if eb < s.len() {
                    let next_len = s[eb..].chars().next().map(char::len_utf8).unwrap_or(1);
                    search_from = eb + next_len;
                } else {
                    break;
                }
            }
            if out.len() + (s.len() - copy_from) > MAX_JS_STRING_BYTES {
                return Err("RangeError: String length exceeds limit".to_owned());
            }
            out.push_str(&s[copy_from..]);
            Ok(Some(JsValue::Str(out)))
        }
        "split" => {
            let mut parts = Vec::new();
            let mut last = 0usize;
            let mut pos = 0usize;
            while pos <= s.len() {
                if parts.len() >= MAX_JS_ARRAY_LEN {
                    break;
                }
                let Some((sb, eb)) =
                    find_match(&rx.pattern, rx.ignore_case, rx.multiline, s, pos)
                else {
                    break;
                };
                parts.push(JsValue::Str(s[last..sb].to_owned()));
                last = eb;
                pos = advance_past(s, sb, eb)?;
            }
            if last <= s.len() {
                parts.push(JsValue::Str(s[last..].to_owned()));
            }
            Ok(Some(JsValue::Array(Rc::new(RefCell::new(parts)))))
        }
        _ => Ok(None),
    }
}

fn expand_replacement(rep: &str, matched: &str) -> String {
    if !rep.contains('$') {
        return rep.to_owned();
    }
    let mut out = String::with_capacity(rep.len());
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            match chars.peek() {
                Some('$') => {
                    chars.next();
                    out.push('$');
                }
                Some('&') => {
                    chars.next();
                    out.push_str(matched);
                }
                _ => out.push('$'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn advance_past(s: &str, sb: usize, eb: usize) -> Result<usize, String> {
    if eb > sb {
        return Ok(eb);
    }
    if eb >= s.len() {
        return Err("done".to_owned());
    }
    let next = s[eb..].chars().next().map(char::len_utf8).unwrap_or(1);
    Ok(eb + next)
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

// ============================================================================
// Compact Zero-Crate NFA Backtracking Engine
// ============================================================================

#[derive(Clone)]
enum Atom {
    Any,
    Lit(char),
    Digit(bool),
    Word(bool),
    Space(bool),
    Class { negated: bool, items: Vec<ClassItem> },
    Group(Vec<Branch>),
    Lookahead { neg: bool, branches: Vec<Branch> },
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
}

#[derive(Clone)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

#[derive(Clone)]
struct Piece {
    atom: Atom,
    min: usize,
    max: Option<usize>,
    lazy: bool,
}

type Branch = Vec<Piece>;

pub fn find_match(
    pattern: &str,
    ignore_case: bool,
    multiline: bool,
    input: &str,
    from_byte: usize,
) -> Option<(usize, usize)> {
    let branches = parse_alt(pattern).ok()?;
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let start_idx = chars
        .iter()
        .position(|&(b, _)| b >= from_byte)
        .unwrap_or(chars.len());
    let mut steps = 0usize;
    for pos in start_idx..=chars.len() {
        if let Some(end_pos) = match_alt(&branches, &chars, pos, ignore_case, multiline, &mut steps, 0) {
            let start_b = chars.get(pos).map(|&(b, _)| b).unwrap_or(input.len());
            let end_b = chars.get(end_pos).map(|&(b, _)| b).unwrap_or(input.len());
            return Some((start_b, end_b));
        }
        if steps > MAX_REGEX_STEPS {
            return None;
        }
    }
    None
}

fn parse_alt(pat: &str) -> Result<Vec<Branch>, ()> {
    let cs: Vec<char> = pat.chars().collect();
    let mut i = 0usize;
    parse_alt_chars(&cs, &mut i, false, 0)
}

fn parse_alt_chars(
    cs: &[char],
    i: &mut usize,
    stop_rparen: bool,
    depth: usize,
) -> Result<Vec<Branch>, ()> {
    if depth > MAX_REGEX_DEPTH {
        return Err(());
    }
    let mut branches = vec![Vec::new()];
    while *i < cs.len() {
        let ch = cs[*i];
        if stop_rparen && ch == ')' {
            *i += 1;
            return Ok(branches);
        }
        if ch == '|' {
            *i += 1;
            branches.push(Vec::new());
            continue;
        }
        let atom = match ch {
            '^' => { *i += 1; Atom::AnchorStart }
            '$' => { *i += 1; Atom::AnchorEnd }
            '.' => { *i += 1; Atom::Any }
            '(' => {
                *i += 1;
                if cs.get(*i) == Some(&'?') && cs.get(*i + 1) == Some(&':') {
                    *i += 2;
                    Atom::Group(parse_alt_chars(cs, i, true, depth + 1)?)
                } else if cs.get(*i) == Some(&'?') && matches!(cs.get(*i + 1), Some('=' | '!')) {
                    let neg = cs[*i + 1] == '!';
                    *i += 2;
                    let branches = parse_alt_chars(cs, i, true, depth + 1)?;
                    Atom::Lookahead { neg, branches }
                } else {
                    Atom::Group(parse_alt_chars(cs, i, true, depth + 1)?)
                }
            }
            '[' => parse_char_class(cs, i)?,
            '\\' => {
                *i += 1;
                let esc = *cs.get(*i).ok_or(())?;
                *i += 1;
                match esc {
                    'd' => Atom::Digit(false),
                    'D' => Atom::Digit(true),
                    'w' => Atom::Word(false),
                    'W' => Atom::Word(true),
                    's' => Atom::Space(false),
                    'S' => Atom::Space(true),
                    'b' => Atom::WordBoundary(false),
                    'B' => Atom::WordBoundary(true),
                    'n' => Atom::Lit('\n'),
                    'r' => Atom::Lit('\r'),
                    't' => Atom::Lit('\t'),
                    other => Atom::Lit(other),
                }
            }
            _ => { *i += 1; Atom::Lit(ch) }
        };
        let (min, max, lazy) = parse_quantifier(cs, i);
        branches.last_mut().unwrap().push(Piece { atom, min, max, lazy });
    }
    if stop_rparen { Err(()) } else { Ok(branches) }
}

fn parse_quantifier(cs: &[char], i: &mut usize) -> (usize, Option<usize>, bool) {
    let mut out = match cs.get(*i).copied() {
        Some('*') => { *i += 1; (0, None) }
        Some('+') => { *i += 1; (1, None) }
        Some('?') => { *i += 1; (0, Some(1)) }
        Some('{') => parse_brace_quant(cs, i).unwrap_or((1, Some(1))),
        _ => return (1, Some(1), false),
    };
    let lazy = if cs.get(*i) == Some(&'?') {
        *i += 1;
        true
    } else {
        false
    };
    if let Some(m) = out.1 {
        out.1 = Some(m.max(out.0));
    }
    (out.0, out.1, lazy)
}

fn parse_brace_quant(cs: &[char], i: &mut usize) -> Option<(usize, Option<usize>)> {
    let saved = *i;
    *i += 1;
    let start = *i;
    while *i < cs.len() && cs[*i].is_ascii_digit() {
        *i += 1;
    }
    let min: usize = cs[start..*i].iter().collect::<String>().parse().ok()?;
    match cs.get(*i).copied() {
        Some('}') => { *i += 1; Some((min, Some(min))) }
        Some(',') => {
            *i += 1;
            if cs.get(*i) == Some(&'}') {
                *i += 1;
                return Some((min, None));
            }
            let s2 = *i;
            while *i < cs.len() && cs[*i].is_ascii_digit() {
                *i += 1;
            }
            let max: usize = cs[s2..*i].iter().collect::<String>().parse().ok()?;
            if cs.get(*i) == Some(&'}') {
                *i += 1;
                Some((min, Some(max)))
            } else {
                *i = saved;
                None
            }
        }
        _ => {
            *i = saved;
            None
        }
    }
}

fn parse_char_class(cs: &[char], i: &mut usize) -> Result<Atom, ()> {
    *i += 1; // skip '['
    let negated = if cs.get(*i) == Some(&'^') {
        *i += 1;
        true
    } else {
        false
    };
    let mut items = Vec::new();
    let mut first = true;
    while *i < cs.len() {
        if cs[*i] == ']' && !first {
            *i += 1;
            return Ok(Atom::Class { negated, items });
        }
        first = false;
        if cs[*i] == '\\' && *i + 1 < cs.len() {
            *i += 1;
            let esc = cs[*i];
            *i += 1;
            match esc {
                'd' => items.push(ClassItem::Digit(false)),
                'D' => items.push(ClassItem::Digit(true)),
                'w' => items.push(ClassItem::Word(false)),
                'W' => items.push(ClassItem::Word(true)),
                's' => items.push(ClassItem::Space(false)),
                'S' => items.push(ClassItem::Space(true)),
                'n' => items.push(ClassItem::Single('\n')),
                'r' => items.push(ClassItem::Single('\r')),
                't' => items.push(ClassItem::Single('\t')),
                other => push_class_char_or_range(other, cs, i, &mut items),
            }
            continue;
        }
        let c = cs[*i];
        *i += 1;
        push_class_char_or_range(c, cs, i, &mut items);
    }
    Err(())
}

fn push_class_char_or_range(c: char, cs: &[char], i: &mut usize, items: &mut Vec<ClassItem>) {
    if cs.get(*i) == Some(&'-') && cs.get(*i + 1).is_some_and(|&n| n != ']') {
        *i += 1;
        let end = if cs[*i] == '\\' && *i + 1 < cs.len() {
            *i += 1;
            let e = cs[*i];
            *i += 1;
            e
        } else {
            let e = cs[*i];
            *i += 1;
            e
        };
        items.push(ClassItem::Range(c, end));
    } else {
        items.push(ClassItem::Single(c));
    }
}

fn match_alt(
    branches: &[Branch],
    chars: &[(usize, char)],
    pos: usize,
    ci: bool,
    ml: bool,
    steps: &mut usize,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_REGEX_DEPTH * 2 {
        return None;
    }
    for br in branches {
        *steps += 1;
        if *steps > MAX_REGEX_STEPS {
            return None;
        }
        if let Some(end) = match_seq(br, 0, chars, pos, ci, ml, steps, depth) {
            return Some(end);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn match_seq(
    seq: &[Piece],
    mut idx: usize,
    chars: &[(usize, char)],
    mut pos: usize,
    ci: bool,
    ml: bool,
    steps: &mut usize,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_REGEX_DEPTH * 2 {
        return None;
    }
    while idx < seq.len() {
        *steps += 1;
        if *steps > MAX_REGEX_STEPS {
            return None;
        }
        let piece = &seq[idx];
        if piece.min == 1 && piece.max == Some(1) {
            pos = match_atom(&piece.atom, chars, pos, ci, ml, steps, depth)?;
            idx += 1;
            continue;
        }
        let mut positions = Vec::with_capacity(16);
        positions.push(pos);
        let mut cur = pos;
        let limit = piece.max.unwrap_or(chars.len() + 1).min(chars.len() + 1);
        while positions.len() - 1 < limit {
            *steps += 1;
            if *steps > MAX_REGEX_STEPS {
                return None;
            }
            let Some(next_pos) = match_atom(&piece.atom, chars, cur, ci, ml, steps, depth) else {
                break;
            };
            positions.push(next_pos);
            if next_pos == cur && positions.len() > piece.min {
                break;
            }
            cur = next_pos;
        }
        let valid_start = piece.min;
        if valid_start >= positions.len() {
            return None;
        }
        let cand = &positions[valid_start..];
        let count = cand.len();
        for k in 0..count {
            let p = cand[if piece.lazy { k } else { count - 1 - k }];
            if let Some(end) = match_seq(seq, idx + 1, chars, p, ci, ml, steps, depth + 1) {
                return Some(end);
            }
        }
        return None;
    }
    Some(pos)
}

fn match_atom(
    atom: &Atom,
    chars: &[(usize, char)],
    pos: usize,
    ci: bool,
    ml: bool,
    steps: &mut usize,
    depth: usize,
) -> Option<usize> {
    match atom {
        Atom::AnchorStart => {
            let at_start = pos == 0 || (ml && chars[pos - 1].1 == '\n');
            at_start.then_some(pos)
        }
        Atom::AnchorEnd => {
            let at_end = pos == chars.len() || (ml && chars[pos].1 == '\n');
            at_end.then_some(pos)
        }
        Atom::WordBoundary(neg) => {
            let left = pos > 0 && is_word_ch(chars[pos - 1].1);
            let right = pos < chars.len() && is_word_ch(chars[pos].1);
            ((left != right) != *neg).then_some(pos)
        }
        Atom::Group(branches) => match_alt(branches, chars, pos, ci, ml, steps, depth + 1),
        Atom::Lookahead { neg, branches } => {
            let matched = match_alt(branches, chars, pos, ci, ml, steps, depth + 1).is_some();
            (matched != *neg).then_some(pos)
        }
        Atom::Any => chars.get(pos).filter(|&&(_, c)| c != '\n' && c != '\r').map(|_| pos + 1),
        Atom::Lit(target) => chars
            .get(pos)
            .filter(|&&(_, c)| eq_char(c, *target, ci))
            .map(|_| pos + 1),
        Atom::Digit(neg) => chars
            .get(pos)
            .filter(|&&(_, c)| c.is_ascii_digit() != *neg)
            .map(|_| pos + 1),
        Atom::Word(neg) => chars
            .get(pos)
            .filter(|&&(_, c)| is_word_ch(c) != *neg)
            .map(|_| pos + 1),
        Atom::Space(neg) => chars
            .get(pos)
            .filter(|&&(_, c)| c.is_whitespace() != *neg)
            .map(|_| pos + 1),
        Atom::Class { negated, items } => {
            let &(_, c) = chars.get(pos)?;
            let matched = items.iter().any(|it| match it {
                ClassItem::Single(t) => eq_char(c, *t, ci),
                ClassItem::Range(a, b) => {
                    if ci {
                        let cl = c.to_ascii_lowercase();
                        cl >= a.to_ascii_lowercase() && cl <= b.to_ascii_lowercase()
                    } else {
                        c >= *a && c <= *b
                    }
                }
                ClassItem::Digit(neg) => c.is_ascii_digit() != *neg,
                ClassItem::Word(neg) => is_word_ch(c) != *neg,
                ClassItem::Space(neg) => c.is_whitespace() != *neg,
            });
            (matched != *negated).then_some(pos + 1)
        }
    }
}

#[inline]
fn is_word_ch(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[inline]
fn eq_char(a: char, b: char, ci: bool) -> bool {
    if ci {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}
