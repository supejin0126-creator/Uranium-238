use super::ast::{BinOp, Expr, Stmt, SwitchCase};
use super::lexer::Token;
use super::parser::{Parser, MAX_PARSE_DEPTH};

#[derive(Debug)]
enum VarPattern {
    Ident(String),
    Array(Vec<Option<(VarPattern, Option<Expr>)>>),
    Object(Vec<(String, VarPattern, Option<Expr>)>),
}

impl Parser {
    pub(super) fn parse_prop_name(&mut self) -> Result<String, String> {
        let tok = self.advance();
        Ok(match tok {
            Token::Ident(s) | Token::Str(s) => s,
            Token::Number(n) => n.to_string(),
            Token::Let => "let".into(),
            Token::Const => "const".into(),
            Token::Var => "var".into(),
            Token::Function => "function".into(),
            Token::Async => "async".into(),
            Token::Await => "await".into(),
            Token::Return => "return".into(),
            Token::If => "if".into(),
            Token::Else => "else".into(),
            Token::For => "for".into(),
            Token::While => "while".into(),
            Token::Do => "do".into(),
            Token::Switch => "switch".into(),
            Token::Case => "case".into(),
            Token::Default => "default".into(),
            Token::Of => "of".into(),
            Token::In => "in".into(),
            Token::Break => "break".into(),
            Token::Continue => "continue".into(),
            Token::Try => "try".into(),
            Token::Catch => "catch".into(),
            Token::Finally => "finally".into(),
            Token::Throw => "throw".into(),
            Token::Typeof => "typeof".into(),
            Token::Void => "void".into(),
            Token::Instanceof => "instanceof".into(),
            Token::New => "new".into(),
            Token::This => "this".into(),
            Token::True => "true".into(),
            Token::False => "false".into(),
            Token::Null => "null".into(),
            Token::Undefined => "undefined".into(),
            other => return Err(format!("Expected property name, found {:?}", other)),
        })
    }

    pub(super) fn parse_var_decl_list(&mut self) -> Result<Stmt, String> {
        let mut decls = Vec::new();
        loop {
            match self.peek() {
                Token::LBracket | Token::LBrace => {
                    let pat = self.parse_var_pattern()?;
                    self.expect(&Token::Eq)?;
                    let init = self.parse_expr()?;
                    desugar_pattern_decls(pat, init, &mut decls, &mut self.tmp_seq);
                }
                _ => {
                    let name = self.expect_ident_name()?;
                    let init = if self.eat(&Token::Eq) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    decls.push((name, init));
                }
            }
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        Ok(Stmt::VarDecl { decls })
    }

    fn parse_var_pattern(&mut self) -> Result<VarPattern, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err("Maximum JS parse recursion depth exceeded".to_owned());
        }
        let res = match self.peek() {
            Token::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while !matches!(self.peek(), Token::RBracket | Token::Eof) {
                    if self.eat(&Token::Comma) {
                        items.push(None);
                        continue;
                    }
                    let sub = self.parse_var_pattern()?;
                    let def = if self.eat(&Token::Eq) {
                        Some(self.parse_assignment()?)
                    } else {
                        None
                    };
                    items.push(Some((sub, def)));
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(VarPattern::Array(items))
            }
            Token::LBrace => {
                self.advance();
                let mut props = Vec::new();
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    let key = self.parse_prop_name()?;
                    let sub = if self.eat(&Token::Colon) {
                        self.parse_var_pattern()?
                    } else {
                        VarPattern::Ident(key.clone())
                    };
                    let def = if self.eat(&Token::Eq) {
                        Some(self.parse_assignment()?)
                    } else {
                        None
                    };
                    props.push((key, sub, def));
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                }
                self.expect(&Token::RBrace)?;
                Ok(VarPattern::Object(props))
            }
            _ => Ok(VarPattern::Ident(self.expect_ident_name()?)),
        };
        self.depth -= 1;
        res
    }

    pub(super) fn parse_for_stmt(&mut self) -> Result<Stmt, String> {
        self.advance(); // 'for'
        self.expect(&Token::LParen)?;

        let saved = self.pos;
        if matches!(self.peek(), Token::Let | Token::Const | Token::Var) {
            self.advance();
        }
        if let Token::Ident(var_name) = self.peek().clone() {
            self.advance();
            if matches!(self.peek(), Token::Of | Token::In) {
                let is_in = self.advance() == Token::In;
                let iterable = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                let body = Box::new(self.parse_stmt()?);
                return Ok(Stmt::ForOf {
                    var_name,
                    iterable,
                    body,
                    is_in,
                });
            }
        }
        self.pos = saved;

        let init = if self.eat(&Token::Semi) {
            None
        } else if matches!(self.peek(), Token::Let | Token::Const | Token::Var) {
            self.advance();
            let d = self.parse_var_decl_list()?;
            self.expect(&Token::Semi)?;
            Some(Box::new(d))
        } else {
            let e = self.parse_expr()?;
            self.expect(&Token::Semi)?;
            Some(Box::new(Stmt::Expr(e)))
        };

        let cond = if self.eat(&Token::Semi) {
            None
        } else {
            let c = self.parse_expr()?;
            self.expect(&Token::Semi)?;
            Some(c)
        };

        let step = if self.eat(&Token::RParen) {
            None
        } else {
            let s = self.parse_expr()?;
            self.expect(&Token::RParen)?;
            Some(s)
        };

        let body = Box::new(self.parse_stmt()?);
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
        })
    }

    pub(super) fn parse_object_literal(&mut self) -> Result<Expr, String> {
        self.advance(); // '{'
        let mut props = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            let is_async_method =
                self.peek() == &Token::Async && !matches!(self.peek_at(1), Token::Colon | Token::Comma | Token::RBrace);
            if is_async_method {
                self.advance();
            }
            let key = self.parse_prop_name()?;
            let val = if is_async_method {
                let params = self.parse_param_list()?;
                let body = self.parse_block()?;
                Expr::Func {
                    name: Some(key.clone()),
                    params,
                    body,
                    is_async: true,
                }
            } else if self.eat(&Token::Colon) {
                self.parse_expr()?
            } else if matches!(self.peek(), Token::LParen) {
                let params = self.parse_param_list()?;
                let body = self.parse_block()?;
                Expr::Func {
                    name: Some(key.clone()),
                    params,
                    body,
                    is_async: false,
                }
            } else {
                Expr::Ident(key.clone())
            };
            props.push((key, val));
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::RBrace)?;
        Ok(Expr::Object(props))
    }

    pub(super) fn parse_do_while_stmt(&mut self) -> Result<Stmt, String> {
        self.advance(); // 'do'
        let body = Box::new(self.parse_stmt()?);
        self.expect(&Token::While)?;
        self.expect(&Token::LParen)?;
        let cond = self.parse_expr()?;
        self.expect(&Token::RParen)?;
        while self.eat(&Token::Semi) {}
        Ok(Stmt::DoWhile { body, cond })
    }

    pub(super) fn parse_switch_stmt(&mut self) -> Result<Stmt, String> {
        self.advance(); // 'switch'
        self.expect(&Token::LParen)?;
        let disc = self.parse_expr()?;
        self.expect(&Token::RParen)?;
        self.expect(&Token::LBrace)?;
        let mut cases = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            let test = if self.eat(&Token::Case) {
                Some(self.parse_expr()?)
            } else if self.eat(&Token::Default) {
                None
            } else {
                return Err(format!("Expected case/default in switch, found {:?}", self.peek()));
            };
            self.expect(&Token::Colon)?;
            let mut body = Vec::new();
            while !matches!(
                self.peek(),
                Token::Case | Token::Default | Token::RBrace | Token::Eof
            ) {
                body.push(self.parse_stmt()?);
            }
            cases.push(SwitchCase { test, body });
        }
        self.expect(&Token::RBrace)?;
        Ok(Stmt::Switch { disc, cases })
    }
}

pub(super) fn bin_op_info(tok: &Token) -> Option<(BinOp, u8, bool)> {
    Some(match tok {
        Token::QuestionQuestion => (BinOp::Nullish, 1, false),
        Token::PipePipe => (BinOp::Or, 2, false),
        Token::AmpAmp => (BinOp::And, 3, false),
        Token::BitOr => (BinOp::BitOr, 4, false),
        Token::BitXor => (BinOp::BitXor, 5, false),
        Token::BitAnd => (BinOp::BitAnd, 6, false),
        Token::EqEq => (BinOp::Eq, 7, false),
        Token::EqEqEq => (BinOp::StrictEq, 7, false),
        Token::BangEq => (BinOp::Ne, 7, false),
        Token::BangEqEq => (BinOp::StrictNe, 7, false),
        Token::Lt => (BinOp::Lt, 8, false),
        Token::LtEq => (BinOp::Le, 8, false),
        Token::Gt => (BinOp::Gt, 8, false),
        Token::GtEq => (BinOp::Ge, 8, false),
        Token::In => (BinOp::In, 8, false),
        Token::Instanceof => (BinOp::Instanceof, 8, false),
        Token::Shl => (BinOp::Shl, 9, false),
        Token::Shr => (BinOp::Shr, 9, false),
        Token::UShr => (BinOp::UShr, 9, false),
        Token::Plus => (BinOp::Add, 10, false),
        Token::Minus => (BinOp::Sub, 10, false),
        Token::Star => (BinOp::Mul, 11, false),
        Token::Slash => (BinOp::Div, 11, false),
        Token::Percent => (BinOp::Rem, 11, false),
        Token::StarStar => (BinOp::Pow, 12, true),
        _ => return None,
    })
}

fn desugar_pattern_decls(
    pat: VarPattern,
    init: Expr,
    out: &mut Vec<(String, Option<Expr>)>,
    tmp_seq: &mut usize,
) {
    match pat {
        VarPattern::Ident(name) => out.push((name, Some(init))),
        VarPattern::Array(items) => {
            let tmp = format!("__destr_{}", *tmp_seq);
            *tmp_seq += 1;
            out.push((tmp.clone(), Some(init)));
            for (idx, entry) in items.into_iter().enumerate() {
                let Some((sub_pat, default_expr)) = entry else {
                    continue;
                };
                let access = Expr::Index {
                    obj: Box::new(Expr::Ident(tmp.clone())),
                    index: Box::new(Expr::Number(idx as f64)),
                    optional: false,
                };
                let val_expr = apply_pattern_default(access, default_expr, tmp_seq, out);
                desugar_pattern_decls(sub_pat, val_expr, out, tmp_seq);
            }
        }
        VarPattern::Object(props) => {
            let tmp = format!("__destr_{}", *tmp_seq);
            *tmp_seq += 1;
            out.push((tmp.clone(), Some(init)));
            for (key, sub_pat, default_expr) in props {
                let access = Expr::Member {
                    obj: Box::new(Expr::Ident(tmp.clone())),
                    prop: key,
                    optional: false,
                };
                let val_expr = apply_pattern_default(access, default_expr, tmp_seq, out);
                desugar_pattern_decls(sub_pat, val_expr, out, tmp_seq);
            }
        }
    }
}

fn apply_pattern_default(
    access: Expr,
    default_expr: Option<Expr>,
    tmp_seq: &mut usize,
    out: &mut Vec<(String, Option<Expr>)>,
) -> Expr {
    let Some(def) = default_expr else {
        return access;
    };
    let val_tmp = format!("__dv_{}", *tmp_seq);
    *tmp_seq += 1;
    out.push((val_tmp.clone(), Some(access)));
    Expr::Ternary {
        cond: Box::new(Expr::Binary {
            op: BinOp::StrictEq,
            left: Box::new(Expr::Ident(val_tmp.clone())),
            right: Box::new(Expr::Undefined),
        }),
        then_expr: Box::new(def),
        else_expr: Box::new(Expr::Ident(val_tmp)),
    }
}
