use super::ast::{BinOp, Expr, ObjectProp, Stmt, SwitchCase};
use super::es6_parse::desugar_pattern_decls;
use super::lexer::Token;
use super::parser::Parser;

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
            Token::Class => "class".into(),
            Token::Extends => "extends".into(),
            Token::Super => "super".into(),
            Token::Static => "static".into(),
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

    pub(super) fn parse_for_stmt(&mut self) -> Result<Stmt, String> {
        self.advance(); // 'for'
        self.expect(&Token::LParen)?;

        let saved_pos = self.pos;
        let saved_tmp = self.tmp_seq;
        let has_decl = matches!(self.peek(), Token::Let | Token::Const | Token::Var);
        if has_decl {
            self.advance();
        }
        if let Some(stmt) = self.try_parse_for_of_or_in(has_decl)? {
            return Ok(stmt);
        }
        self.pos = saved_pos;
        self.tmp_seq = saved_tmp;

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
            if self.eat(&Token::Ellipsis) {
                props.push(ObjectProp::Spread(self.parse_expr()?));
                if !self.eat(&Token::Comma) {
                    break;
                }
                continue;
            }
            let is_async_method = self.peek() == &Token::Async
                && !matches!(self.peek_at(1), Token::Colon | Token::Comma | Token::RBrace);
            if is_async_method {
                self.advance();
            }
            if self.eat(&Token::LBracket) {
                let k_expr = self.parse_expr()?;
                self.expect(&Token::RBracket)?;
                let val = if !is_async_method && self.eat(&Token::Colon) {
                    self.parse_expr()?
                } else {
                    let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                    Expr::Func {
                        name: None,
                        params,
                        rest_param,
                        body,
                        is_async: is_async_method,
                        is_arrow: false,
                    }
                };
                props.push(ObjectProp::Computed(k_expr, val));
            } else {
                let key = self.parse_prop_name()?;
                let val = if is_async_method {
                    let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                    Expr::Func {
                        name: Some(key.clone()),
                        params,
                        rest_param,
                        body,
                        is_async: true,
                        is_arrow: false,
                    }
                } else if self.eat(&Token::Colon) {
                    self.parse_expr()?
                } else if matches!(self.peek(), Token::LParen) {
                    let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                    Expr::Func {
                        name: Some(key.clone()),
                        params,
                        rest_param,
                        body,
                        is_async: false,
                        is_arrow: false,
                    }
                } else {
                    Expr::Ident(key.clone())
                };
                props.push(ObjectProp::KeyVal(key, val));
            }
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
