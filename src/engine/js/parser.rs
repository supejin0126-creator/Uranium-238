use super::ast::{AssignOp, BinOp, Expr, Stmt, TemplateExprPart, UnaryOp, UpdateOp};
use super::lexer::{tokenize, RawTemplatePart, Token};

const MAX_PARSE_DEPTH: usize = 64;

pub fn parse_program(src: &str) -> Result<Vec<Stmt>, String> {
    let tokens = tokenize(src)?;
    let mut parser = Parser { tokens, pos: 0, depth: 0 };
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
    let mut parser = Parser { tokens, pos: 0, depth: base_depth };
    if parser.is_eof() {
        return Ok(Expr::Undefined);
    }
    let expr = parser.parse_expr()?;
    if !parser.is_eof() {
        return Err(format!("Unexpected trailing token {:?}", parser.peek()));
    }
    Ok(expr)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    #[inline]
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    #[inline]
    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens.get(self.pos + offset).unwrap_or(&Token::Eof)
    }

    #[inline]
    fn is_eof(&self) -> bool {
        matches!(self.peek(), Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &Token) -> bool {
        if self.peek() == expected {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!("Expected {:?}, found {:?}", expected, self.peek()))
        }
    }

    fn eat_semi(&mut self) {
        while self.eat(&Token::Semi) {}
    }

    fn expect_ident_name(&mut self) -> Result<String, String> {
        match self.advance() {
            Token::Ident(s) => Ok(s),
            Token::Of => Ok("of".to_owned()),
            Token::In => Ok("in".to_owned()),
            other => Err(format!("Expected identifier, found {:?}", other)),
        }
    }

    fn parse_prop_name(&mut self) -> Result<String, String> {
        Ok(match self.advance() {
            Token::Ident(s) | Token::Str(s) => s,
            Token::Number(n) => n.to_string(),
            Token::Let => "let".into(),
            Token::Const => "const".into(),
            Token::Var => "var".into(),
            Token::Function => "function".into(),
            Token::Return => "return".into(),
            Token::If => "if".into(),
            Token::Else => "else".into(),
            Token::For => "for".into(),
            Token::While => "while".into(),
            Token::Of => "of".into(),
            Token::In => "in".into(),
            Token::Try => "try".into(),
            Token::Catch => "catch".into(),
            Token::Finally => "finally".into(),
            Token::Throw => "throw".into(),
            Token::Typeof => "typeof".into(),
            Token::New => "new".into(),
            Token::This => "this".into(),
            Token::True => "true".into(),
            Token::False => "false".into(),
            Token::Null => "null".into(),
            Token::Undefined => "undefined".into(),
            other => return Err(format!("Expected property name, found {:?}", other)),
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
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
            Token::Function => {
                self.advance();
                let name = self.expect_ident_name()?;
                let params = self.parse_param_list()?;
                let body = self.parse_block()?;
                Ok(Stmt::FuncDecl { name, params, body })
            }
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
                let mut catch_body = Vec::new();
                if self.eat(&Token::Catch) {
                    if self.eat(&Token::LParen) {
                        catch_param = Some(self.expect_ident_name()?);
                        self.expect(&Token::RParen)?;
                    }
                    catch_body = self.parse_block()?;
                }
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

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect(&Token::LBrace)?;
        let mut stmts = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&Token::RBrace)?;
        Ok(stmts)
    }

    fn parse_var_decl_list(&mut self) -> Result<Stmt, String> {
        let mut decls = Vec::new();
        loop {
            let name = self.expect_ident_name()?;
            let init = if self.eat(&Token::Eq) { Some(self.parse_expr()?) } else { None };
            decls.push((name, init));
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        Ok(Stmt::VarDecl { decls })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, String> {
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
                return Ok(Stmt::ForOf { var_name, iterable, body, is_in });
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
        Ok(Stmt::For { init, cond, step, body })
    }

    fn parse_param_list(&mut self) -> Result<Vec<String>, String> {
        self.expect(&Token::LParen)?;
        let mut params = Vec::new();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            params.push(self.expect_ident_name()?);
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::RParen)?;
        Ok(params)
    }

    fn parse_arrow_body(&mut self) -> Result<Vec<Stmt>, String> {
        if matches!(self.peek(), Token::LBrace) {
            self.parse_block()
        } else {
            Ok(vec![Stmt::Return(Some(self.parse_assignment()?))])
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err("Maximum JS expression depth exceeded".to_owned());
        }
        let res = self.parse_assignment();
        self.depth -= 1;
        res
    }

    fn with_depth<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err("Maximum JS expression depth exceeded".to_owned());
        }
        let res = f(self);
        self.depth -= 1;
        res
    }

    fn parse_assignment(&mut self) -> Result<Expr, String> {
        if let Token::Ident(param) = self.peek().clone() {
            if self.peek_at(1) == &Token::Arrow {
                self.pos += 2;
                let body = self.with_depth(|p| p.parse_arrow_body())?;
                return Ok(Expr::Func { name: None, params: vec![param], body });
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
        let unary_op = match self.peek() {
            Token::Bang => Some(UnaryOp::Not),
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

    fn parse_postfix(&mut self) -> Result<Expr, String> {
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
            args.push(self.parse_expr()?);
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::RParen)?;
        Ok(args)
    }

    fn try_parse_arrow_params(&mut self) -> Option<Vec<String>> {
        let saved = self.pos;
        self.pos += 1; // skip '('
        let mut params = Vec::new();
        if !self.eat(&Token::RParen) {
            loop {
                match self.advance() {
                    Token::Ident(s) => params.push(s),
                    _ => {
                        self.pos = saved;
                        return None;
                    }
                }
                if self.eat(&Token::Comma) {
                    if self.eat(&Token::RParen) {
                        break;
                    }
                } else if self.eat(&Token::RParen) {
                    break;
                } else {
                    self.pos = saved;
                    return None;
                }
            }
        }
        if self.eat(&Token::Arrow) {
            Some(params)
        } else {
            self.pos = saved;
            None
        }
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
            Token::Ident(name) => { self.advance(); Ok(Expr::Ident(name)) }
            Token::Function => {
                self.advance();
                let name = if let Token::Ident(n) = self.peek().clone() {
                    self.advance();
                    Some(n)
                } else {
                    None
                };
                let params = self.parse_param_list()?;
                let body = self.parse_block()?;
                Ok(Expr::Func { name, params, body })
            }
            Token::New => {
                self.advance();
                let callee = self.parse_primary()?;
                let args = if matches!(self.peek(), Token::LParen) {
                    self.parse_arg_list()?
                } else {
                    Vec::new()
                };
                Ok(Expr::New { callee: Box::new(callee), args })
            }
            Token::LParen => {
                if let Some(params) = self.try_parse_arrow_params() {
                    let body = self.parse_arrow_body()?;
                    return Ok(Expr::Func { name: None, params, body });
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
                    items.push(self.parse_expr()?);
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(Expr::Array(items))
            }
            Token::LBrace => {
                self.advance();
                let mut props = Vec::new();
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    let key = self.parse_prop_name()?;
                    let val = if self.eat(&Token::Colon) {
                        self.parse_expr()?
                    } else if matches!(self.peek(), Token::LParen) {
                        let params = self.parse_param_list()?;
                        let body = self.parse_block()?;
                        Expr::Func { name: Some(key.clone()), params, body }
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
            other => Err(format!("Unexpected token in JS expression: {:?}", other)),
        }
    }
}

fn bin_op_info(tok: &Token) -> Option<(BinOp, u8, bool)> {
    Some(match tok {
        Token::QuestionQuestion => (BinOp::Nullish, 1, false),
        Token::PipePipe => (BinOp::Or, 2, false),
        Token::AmpAmp => (BinOp::And, 3, false),
        Token::EqEq => (BinOp::Eq, 4, false),
        Token::EqEqEq => (BinOp::StrictEq, 4, false),
        Token::BangEq => (BinOp::Ne, 4, false),
        Token::BangEqEq => (BinOp::StrictNe, 4, false),
        Token::Lt => (BinOp::Lt, 5, false),
        Token::LtEq => (BinOp::Le, 5, false),
        Token::Gt => (BinOp::Gt, 5, false),
        Token::GtEq => (BinOp::Ge, 5, false),
        Token::In => (BinOp::In, 5, false),
        Token::Instanceof => (BinOp::Instanceof, 5, false),
        Token::Plus => (BinOp::Add, 6, false),
        Token::Minus => (BinOp::Sub, 6, false),
        Token::Star => (BinOp::Mul, 7, false),
        Token::Slash => (BinOp::Div, 7, false),
        Token::Percent => (BinOp::Rem, 7, false),
        Token::StarStar => (BinOp::Pow, 8, true),
        _ => return None,
    })
}
