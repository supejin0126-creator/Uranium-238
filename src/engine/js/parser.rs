use super::ast::{AssignOp, Expr, Stmt, TemplateExprPart, UnaryOp, UpdateOp};
use super::es6_parse::prepend_stmts;
use super::lexer::{tokenize, RawTemplatePart, Token};
use super::parser_helpers::bin_op_info;

pub(super) const MAX_PARSE_DEPTH: usize = 64;

pub fn parse_program(src: &str) -> Result<Vec<Stmt>, String> {
    let tokens = tokenize(src)?;
    let mut parser = Parser { tokens, pos: 0, depth: 0, tmp_seq: 0 };
    let mut stmts = Vec::new();
    while !parser.is_eof() {
        stmts.push(parser.parse_stmt()?);
    }
    Ok(stmts)
}

pub fn parse_expression_str(src: &str) -> Result<Expr, String> {
    parse_expression_str_with_depth(src, 0)
}

pub fn parse_expression_str_with_depth(src: &str, base_depth: usize) -> Result<Expr, String> {
    if base_depth >= MAX_PARSE_DEPTH {
        return Err("Maximum JS expression depth exceeded".to_owned());
    }
    let tokens = tokenize(src)?;
    let mut parser = Parser { tokens, pos: 0, depth: base_depth, tmp_seq: 0 };
    if parser.is_eof() {
        return Ok(Expr::Undefined);
    }
    let expr = parser.parse_expr()?;
    if !parser.is_eof() {
        return Err(format!("Unexpected trailing token {:?}", parser.peek()));
    }
    Ok(expr)
}

pub(super) struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) depth: usize,
    pub(super) tmp_seq: usize,
}

impl Parser {
    #[inline]
    pub(super) fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    #[inline]
    pub(super) fn peek_at(&self, offset: usize) -> &Token {
        self.tokens.get(self.pos + offset).unwrap_or(&Token::Eof)
    }

    #[inline]
    pub(super) fn is_eof(&self) -> bool {
        matches!(self.peek(), Token::Eof)
    }

    pub(super) fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(super) fn eat(&mut self, expected: &Token) -> bool {
        if self.peek() == expected {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn expect(&mut self, expected: &Token) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!("Expected {:?}, found {:?}", expected, self.peek()))
        }
    }

    fn eat_semi(&mut self) {
        while self.eat(&Token::Semi) {}
    }

    pub(super) fn expect_ident_name(&mut self) -> Result<String, String> {
        match self.advance() {
            Token::Ident(s) => Ok(s),
            Token::Of => Ok("of".to_owned()),
            Token::In => Ok("in".to_owned()),
            Token::Async => Ok("async".to_owned()),
            other => Err(format!("Expected identifier, found {:?}", other)),
        }
    }

    pub(super) fn parse_stmt(&mut self) -> Result<Stmt, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err("Maximum JS parse recursion depth exceeded".to_owned());
        }
        let res = self.parse_stmt_inner();
        self.depth -= 1;
        res
    }

    fn parse_stmt_inner(&mut self) -> Result<Stmt, String> {
        match self.peek() {
            Token::Semi => {
                self.advance();
                Ok(Stmt::Empty)
            }
            Token::LBrace => Ok(Stmt::Block(self.parse_block()?)),
            Token::Let | Token::Const | Token::Var => {
                self.advance();
                let decl = self.parse_var_decl_list()?;
                self.eat_semi();
                Ok(decl)
            }
            Token::Async if self.peek_at(1) == &Token::Function => {
                self.advance();
                self.advance();
                let name = self.expect_ident_name()?;
                let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                Ok(Stmt::FuncDecl { name, params, rest_param, body, is_async: true })
            }
            Token::Function => {
                self.advance();
                let name = self.expect_ident_name()?;
                let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                Ok(Stmt::FuncDecl { name, params, rest_param, body, is_async: false })
            }
            Token::Class => self.parse_class_decl(),
            Token::If => {
                self.advance();
                self.expect(&Token::LParen)?;
                let cond = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                let then_branch = Box::new(self.parse_stmt()?);
                let else_branch = if self.eat(&Token::Else) {
                    Some(Box::new(self.parse_stmt()?))
                } else {
                    None
                };
                Ok(Stmt::If { cond, then_branch, else_branch })
            }
            Token::While => {
                self.advance();
                self.expect(&Token::LParen)?;
                let cond = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                let body = Box::new(self.parse_stmt()?);
                Ok(Stmt::While { cond, body })
            }
            Token::Do => self.parse_do_while_stmt(),
            Token::Switch => self.parse_switch_stmt(),
            Token::For => self.parse_for_stmt(),
            Token::Return => {
                self.advance();
                if matches!(self.peek(), Token::Semi | Token::RBrace | Token::Eof) {
                    self.eat_semi();
                    Ok(Stmt::Return(None))
                } else {
                    let expr = self.parse_expr()?;
                    self.eat_semi();
                    Ok(Stmt::Return(Some(expr)))
                }
            }
            Token::Break => {
                self.advance();
                self.eat_semi();
                Ok(Stmt::Break)
            }
            Token::Continue => {
                self.advance();
                self.eat_semi();
                Ok(Stmt::Continue)
            }
            Token::Try => {
                self.advance();
                let try_body = self.parse_block()?;
                let mut catch_param = None;
                let catch_body = if self.eat(&Token::Catch) {
                    if self.eat(&Token::LParen) {
                        catch_param = Some(self.expect_ident_name()?);
                        self.expect(&Token::RParen)?;
                    }
                    Some(self.parse_block()?)
                } else {
                    None
                };
                let finally_body = if self.eat(&Token::Finally) {
                    Some(self.parse_block()?)
                } else {
                    None
                };
                Ok(Stmt::TryCatch { try_body, catch_param, catch_body, finally_body })
            }
            Token::Throw => {
                self.advance();
                let expr = self.parse_expr()?;
                self.eat_semi();
                Ok(Stmt::Throw(expr))
            }
            _ => {
                let expr = self.parse_expr()?;
                self.eat_semi();
                Ok(Stmt::Expr(expr))
            }
        }
    }

    pub(super) fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect(&Token::LBrace)?;
        let mut stmts = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&Token::RBrace)?;
        Ok(stmts)
    }

    fn parse_arrow_body(&mut self) -> Result<Vec<Stmt>, String> {
        if matches!(self.peek(), Token::LBrace) {
            self.parse_block()
        } else {
            Ok(vec![Stmt::Return(Some(self.parse_assignment()?))])
        }
    }

    pub(super) fn parse_expr(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err("Maximum JS expression depth exceeded".to_owned());
        }
        let res = self.parse_assignment();
        self.depth -= 1;
        res
    }

    pub(super) fn with_depth<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err("Maximum JS expression depth exceeded".to_owned());
        }
        let res = f(self);
        self.depth -= 1;
        res
    }

    pub(super) fn parse_assignment(&mut self) -> Result<Expr, String> {
        if self.peek() == &Token::Async {
            if let Token::Ident(param) = self.peek_at(1).clone() {
                if self.peek_at(2) == &Token::Arrow {
                    self.pos += 3;
                    let body = self.with_depth(|p| p.parse_arrow_body())?;
                    return Ok(Expr::Func {
                        name: None,
                        params: vec![param],
                        rest_param: None,
                        body,
                        is_async: true,
                        is_arrow: true,
                    });
                }
            }
            if self.peek_at(1) == &Token::LParen {
                let saved = self.pos;
                self.pos += 1;
                if let Some((params, rest_param, leading)) = self.try_parse_arrow_params_es6() {
                    let body = self.with_depth(|p| p.parse_arrow_body())?;
                    return Ok(Expr::Func {
                        name: None,
                        params,
                        rest_param,
                        body: prepend_stmts(leading, body),
                        is_async: true,
                        is_arrow: true,
                    });
                }
                self.pos = saved;
            }
        }
        if let Token::Ident(param) = self.peek().clone() {
            if self.peek_at(1) == &Token::Arrow {
                self.pos += 2;
                let body = self.with_depth(|p| p.parse_arrow_body())?;
                return Ok(Expr::Func {
                    name: None,
                    params: vec![param],
                    rest_param: None,
                    body,
                    is_async: false,
                    is_arrow: true,
                });
            }
        }
        if matches!(self.peek(), Token::LBracket | Token::LBrace) {
            if let Some(destr) = self.try_parse_destruct_assign()? {
                return Ok(destr);
            }
        }

        let left = self.parse_ternary()?;
        let op = match self.peek() {
            Token::Eq => Some(AssignOp::Assign),
            Token::PlusEq => Some(AssignOp::AddAssign),
            Token::MinusEq => Some(AssignOp::SubAssign),
            Token::StarEq => Some(AssignOp::MulAssign),
            Token::SlashEq => Some(AssignOp::DivAssign),
            Token::PercentEq => Some(AssignOp::RemAssign),
            Token::BitAndEq => Some(AssignOp::BitAndAssign),
            Token::BitOrEq => Some(AssignOp::BitOrAssign),
            Token::BitXorEq => Some(AssignOp::BitXorAssign),
            Token::ShlEq => Some(AssignOp::ShlAssign),
            Token::ShrEq => Some(AssignOp::ShrAssign),
            Token::UShrEq => Some(AssignOp::UShrAssign),
            _ => None,
        };
        if let Some(op) = op {
            self.advance();
            let value = self.with_depth(|p| p.parse_assignment())?;
            return Ok(Expr::Assign { op, target: Box::new(left), value: Box::new(value) });
        }
        Ok(left)
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_binary(1)?;
        if self.eat(&Token::Question) {
            let then_expr = self.with_depth(|p| p.parse_assignment())?;
            self.expect(&Token::Colon)?;
            let else_expr = self.with_depth(|p| p.parse_assignment())?;
            return Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            });
        }
        Ok(cond)
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        while let Some((op, prec, right_assoc)) = bin_op_info(self.peek()) {
            if prec < min_prec {
                break;
            }
            self.advance();
            let next_min = if right_assoc { prec } else { prec + 1 };
            let right = self.with_depth(|p| p.parse_binary(next_min))?;
            left = Expr::Binary { op, left: Box::new(left), right: Box::new(right) };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat(&Token::Await) {
            let inner = self.with_depth(|p| p.parse_unary())?;
            return Ok(Expr::Await(Box::new(inner)));
        }
        let unary_op = match self.peek() {
            Token::Bang => Some(UnaryOp::Not),
            Token::Tilde => Some(UnaryOp::BitNot),
            Token::Minus => Some(UnaryOp::Neg),
            Token::Plus => Some(UnaryOp::Pos),
            Token::Typeof => Some(UnaryOp::Typeof),
            Token::Void => Some(UnaryOp::Void),
            _ => None,
        };
        if let Some(op) = unary_op {
            self.advance();
            return Ok(Expr::Unary { op, expr: Box::new(self.with_depth(|p| p.parse_unary())?) });
        }
        match self.peek() {
            Token::PlusPlus => {
                self.advance();
                Ok(Expr::Update {
                    op: UpdateOp::Inc,
                    target: Box::new(self.with_depth(|p| p.parse_unary())?),
                    prefix: true,
                })
            }
            Token::MinusMinus => {
                self.advance();
                Ok(Expr::Update {
                    op: UpdateOp::Dec,
                    target: Box::new(self.with_depth(|p| p.parse_unary())?),
                    prefix: true,
                })
            }
            _ => self.parse_postfix(),
        }
    }

    pub(super) fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                Token::Dot | Token::QuestionDot => {
                    let optional = self.advance() == Token::QuestionDot;
                    let prop = self.parse_prop_name()?;
                    expr = Expr::Member { obj: Box::new(expr), prop, optional };
                }
                Token::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    self.expect(&Token::RBracket)?;
                    expr = Expr::Index { obj: Box::new(expr), index: Box::new(index), optional: false };
                }
                Token::LParen => {
                    let args = self.parse_arg_list()?;
                    expr = Expr::Call { callee: Box::new(expr), args };
                }
                Token::PlusPlus => {
                    self.advance();
                    expr = Expr::Update { op: UpdateOp::Inc, target: Box::new(expr), prefix: false };
                }
                Token::MinusMinus => {
                    self.advance();
                    expr = Expr::Update { op: UpdateOp::Dec, target: Box::new(expr), prefix: false };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, String> {
        self.expect(&Token::LParen)?;
        let mut args = Vec::new();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            if self.eat(&Token::Ellipsis) {
                args.push(Expr::Spread(Box::new(self.parse_expr()?)));
            } else {
                args.push(self.parse_expr()?);
            }
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::RParen)?;
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.peek().clone() {
            Token::Number(n) => {
                self.advance();
                Ok(Expr::Number(n))
            }
            Token::Str(s) => {
                self.advance();
                Ok(Expr::Str(s))
            }
            Token::Regex(pattern, flags) => {
                self.advance();
                Ok(Expr::Regex { pattern, flags })
            }
            Token::Template(raw_parts) => {
                self.advance();
                let mut parts = Vec::with_capacity(raw_parts.len());
                for p in raw_parts {
                    match p {
                        RawTemplatePart::Lit(s) => parts.push(TemplateExprPart::Lit(s)),
                        RawTemplatePart::ExprSrc(src) => {
                            let inner = parse_expression_str_with_depth(&src, self.depth)?;
                            parts.push(TemplateExprPart::Expr(Box::new(inner)));
                        }
                    }
                }
                Ok(Expr::Template(parts))
            }
            Token::True => { self.advance(); Ok(Expr::Bool(true)) }
            Token::False => { self.advance(); Ok(Expr::Bool(false)) }
            Token::Null => { self.advance(); Ok(Expr::Null) }
            Token::Undefined => { self.advance(); Ok(Expr::Undefined) }
            Token::This => { self.advance(); Ok(Expr::This) }
            Token::Super => {
                self.advance();
                if matches!(self.peek(), Token::LParen) {
                    Ok(Expr::SuperCall(self.parse_arg_list()?))
                } else if self.eat(&Token::Dot) {
                    Ok(Expr::SuperMember(self.parse_prop_name()?))
                } else {
                    Err("SyntaxError: 'super' keyword unexpected here".to_owned())
                }
            }
            Token::Class => self.parse_class_expr(),
            Token::Ident(name) => { self.advance(); Ok(Expr::Ident(name)) }
            Token::Async if self.peek_at(1) == &Token::Function => {
                self.advance();
                self.advance();
                let name = if let Token::Ident(n) = self.peek().clone() {
                    self.advance();
                    Some(n)
                } else {
                    None
                };
                let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                Ok(Expr::Func { name, params, rest_param, body, is_async: true, is_arrow: false })
            }
            Token::Async => {
                self.advance();
                Ok(Expr::Ident("async".to_owned()))
            }
            Token::Function => {
                self.advance();
                let name = if let Token::Ident(n) = self.peek().clone() {
                    self.advance();
                    Some(n)
                } else {
                    None
                };
                let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                Ok(Expr::Func { name, params, rest_param, body, is_async: false, is_arrow: false })
            }
            Token::New => {
                self.advance();
                let mut callee = self.parse_primary()?;
                while matches!(self.peek(), Token::Dot) {
                    self.advance();
                    let prop = self.parse_prop_name()?;
                    callee = Expr::Member { obj: Box::new(callee), prop, optional: false };
                }
                let args = if matches!(self.peek(), Token::LParen) {
                    self.parse_arg_list()?
                } else {
                    Vec::new()
                };
                Ok(Expr::New { callee: Box::new(callee), args })
            }
            Token::LParen => {
                if let Some((params, rest_param, leading)) = self.try_parse_arrow_params_es6() {
                    let body = self.parse_arrow_body()?;
                    return Ok(Expr::Func {
                        name: None,
                        params,
                        rest_param,
                        body: prepend_stmts(leading, body),
                        is_async: false,
                        is_arrow: true,
                    });
                }
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(expr)
            }
            Token::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while !matches!(self.peek(), Token::RBracket | Token::Eof) {
                    if self.eat(&Token::Comma) {
                        items.push(Expr::Undefined);
                        continue;
                    }
                    if self.eat(&Token::Ellipsis) {
                        items.push(Expr::Spread(Box::new(self.parse_expr()?)));
                    } else {
                        items.push(self.parse_expr()?);
                    }
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(Expr::Array(items))
            }
            Token::LBrace => self.parse_object_literal(),
            other => Err(format!("Unexpected token in JS expression: {:?}", other)),
        }
    }
}
