use super::ast::{
    AssignTarget, BinOp, ClassDef, ClassField, ClassMethod, ClassMethodKind, Expr, ObjPatKey, Stmt,
};
use super::lexer::Token;
use super::parser::{Parser, MAX_PARSE_DEPTH};

#[derive(Debug)]
pub(super) enum VarPattern {
    Ident(String),
    Array {
        items: Vec<Option<(VarPattern, Option<Expr>)>>,
        rest: Option<Box<VarPattern>>,
    },
    Object {
        props: Vec<(ObjPatKey, VarPattern, Option<Expr>)>,
        rest: Option<Box<VarPattern>>,
    },
}

pub(super) fn prepend_stmts(leading: Vec<Stmt>, mut body: Vec<Stmt>) -> Vec<Stmt> {
    if leading.is_empty() {
        body
    } else {
        let mut out = leading;
        out.append(&mut body);
        out
    }
}

pub(super) type ParsedFuncSig = (Vec<String>, Option<String>, Vec<Stmt>);

impl Parser {
    pub(super) fn parse_func_sig_and_body(&mut self) -> Result<ParsedFuncSig, String> {
        let (params, rest_param, leading) = self.parse_param_list_desugared()?;
        let body = prepend_stmts(leading, self.parse_block()?);
        Ok((params, rest_param, body))
    }

    pub(super) fn parse_param_list_desugared(&mut self) -> Result<ParsedFuncSig, String> {
        self.expect(&Token::LParen)?;
        let mut params = Vec::new();
        let mut rest_param = None;
        let mut decls = Vec::new();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            if self.eat(&Token::Ellipsis) {
                let pat = self.parse_var_pattern()?;
                match pat {
                    VarPattern::Ident(name) => rest_param = Some(name),
                    other => {
                        let tmp = format!("__rest_{}", self.tmp_seq);
                        self.tmp_seq += 1;
                        rest_param = Some(tmp.clone());
                        desugar_pattern_decls(other, Expr::Ident(tmp), &mut decls, &mut self.tmp_seq);
                    }
                }
                break;
            }
            let pat = self.parse_var_pattern()?;
            let def = if self.eat(&Token::Eq) {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            match (pat, def) {
                (VarPattern::Ident(name), None) => params.push(name),
                (pat, def_opt) => {
                    let tmp = format!("__p_{}", self.tmp_seq);
                    self.tmp_seq += 1;
                    params.push(tmp.clone());
                    let init = apply_pattern_default(
                        Expr::Ident(tmp),
                        def_opt,
                        &mut self.tmp_seq,
                        &mut decls,
                    );
                    desugar_pattern_decls(pat, init, &mut decls, &mut self.tmp_seq);
                }
            }
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.expect(&Token::RParen)?;
        let leading = if decls.is_empty() {
            Vec::new()
        } else {
            vec![Stmt::VarDecl { decls }]
        };
        Ok((params, rest_param, leading))
    }

    pub(super) fn try_parse_arrow_params_es6(&mut self) -> Option<ParsedFuncSig> {
        let saved_pos = self.pos;
        let saved_tmp = self.tmp_seq;
        if let Ok(parsed) = self.parse_param_list_desugared() {
            if self.eat(&Token::Arrow) {
                return Some(parsed);
            }
        }
        self.pos = saved_pos;
        self.tmp_seq = saved_tmp;
        None
    }

    pub(super) fn parse_var_pattern(&mut self) -> Result<VarPattern, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err("Maximum JS parse recursion depth exceeded".to_owned());
        }
        let res = match self.peek() {
            Token::LBracket => {
                self.advance();
                let mut items = Vec::new();
                let mut rest = None;
                while !matches!(self.peek(), Token::RBracket | Token::Eof) {
                    if self.eat(&Token::Comma) {
                        items.push(None);
                        continue;
                    }
                    if self.eat(&Token::Ellipsis) {
                        rest = Some(Box::new(self.parse_var_pattern()?));
                        break;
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
                Ok(VarPattern::Array { items, rest })
            }
            Token::LBrace => {
                self.advance();
                let mut props = Vec::new();
                let mut rest = None;
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    if self.eat(&Token::Ellipsis) {
                        rest = Some(Box::new(self.parse_var_pattern()?));
                        break;
                    }
                    let (key, default_ident) = if self.eat(&Token::LBracket) {
                        let k_expr = self.parse_expr()?;
                        self.expect(&Token::RBracket)?;
                        self.expect(&Token::Colon)?;
                        (ObjPatKey::Computed(k_expr), None)
                    } else {
                        let name = self.parse_prop_name()?;
                        (ObjPatKey::Named(name.clone()), Some(name))
                    };
                    let sub = match default_ident {
                        Some(name) if !self.eat(&Token::Colon) => VarPattern::Ident(name),
                        _ => self.parse_var_pattern()?,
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
                Ok(VarPattern::Object { props, rest })
            }
            _ => Ok(VarPattern::Ident(self.expect_ident_name()?)),
        };
        self.depth -= 1;
        res
    }

    pub(super) fn try_parse_for_of_or_in(&mut self, has_decl: bool) -> Result<Option<Stmt>, String> {
        if let Token::Ident(var_name) = self.peek().clone() {
            if matches!(self.peek_at(1), Token::Of | Token::In) {
                self.advance();
                let is_in = self.advance() == Token::In;
                let iterable = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                let body = Box::new(self.parse_stmt()?);
                return Ok(Some(Stmt::ForOf {
                    var_name,
                    iterable,
                    body,
                    is_in,
                }));
            }
            return Ok(None);
        }
        if !matches!(self.peek(), Token::LBracket | Token::LBrace) {
            return Ok(None);
        }
        if has_decl {
            let Ok(pat) = self.parse_var_pattern() else {
                return Ok(None);
            };
            if !matches!(self.peek(), Token::Of | Token::In) {
                return Ok(None);
            }
            let is_in = self.advance() == Token::In;
            let iterable = self.parse_expr()?;
            self.expect(&Token::RParen)?;
            let raw_body = self.parse_stmt()?;
            let synth = format!("__for_{}", self.tmp_seq);
            self.tmp_seq += 1;
            let mut decls = Vec::new();
            desugar_pattern_decls(pat, Expr::Ident(synth.clone()), &mut decls, &mut self.tmp_seq);
            let head = Stmt::VarDecl { decls };
            return Ok(Some(Stmt::ForOf {
                var_name: synth,
                iterable,
                body: Box::new(prepend_to_loop_body(head, raw_body)),
                is_in,
            }));
        }
        let Ok(target) = self.parse_assign_target() else {
            return Ok(None);
        };
        if !matches!(self.peek(), Token::Of | Token::In) {
            return Ok(None);
        }
        let is_in = self.advance() == Token::In;
        let iterable = self.parse_expr()?;
        self.expect(&Token::RParen)?;
        let raw_body = self.parse_stmt()?;
        let synth = format!("__for_{}", self.tmp_seq);
        self.tmp_seq += 1;
        let head = Stmt::Expr(Expr::DestructAssign {
            target: Box::new(target),
            value: Box::new(Expr::Ident(synth.clone())),
        });
        Ok(Some(Stmt::ForOf {
            var_name: synth,
            iterable,
            body: Box::new(prepend_to_loop_body(head, raw_body)),
            is_in,
        }))
    }

    pub(super) fn try_parse_destruct_assign(&mut self) -> Result<Option<Expr>, String> {
        let saved_pos = self.pos;
        let saved_tmp = self.tmp_seq;
        if let Ok(target) = self.parse_assign_target() {
            if self.eat(&Token::Eq) {
                let value = self.with_depth(|p| p.parse_assignment())?;
                return Ok(Some(Expr::DestructAssign {
                    target: Box::new(target),
                    value: Box::new(value),
                }));
            }
        }
        self.pos = saved_pos;
        self.tmp_seq = saved_tmp;
        Ok(None)
    }

    fn parse_assign_target(&mut self) -> Result<AssignTarget, String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err("Maximum JS parse recursion depth exceeded".to_owned());
        }
        let res = match self.peek() {
            Token::LBracket => {
                self.advance();
                let mut items = Vec::new();
                let mut rest = None;
                while !matches!(self.peek(), Token::RBracket | Token::Eof) {
                    if self.eat(&Token::Comma) {
                        items.push(None);
                        continue;
                    }
                    if self.eat(&Token::Ellipsis) {
                        rest = Some(Box::new(self.parse_assign_target()?));
                        break;
                    }
                    let sub = self.parse_assign_target()?;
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
                Ok(AssignTarget::Array { items, rest })
            }
            Token::LBrace => {
                self.advance();
                let mut props = Vec::new();
                let mut rest = None;
                while !matches!(self.peek(), Token::RBrace | Token::Eof) {
                    if self.eat(&Token::Ellipsis) {
                        rest = Some(Box::new(self.parse_assign_target()?));
                        break;
                    }
                    let (key, default_ident) = if self.eat(&Token::LBracket) {
                        let k_expr = self.parse_expr()?;
                        self.expect(&Token::RBracket)?;
                        self.expect(&Token::Colon)?;
                        (ObjPatKey::Computed(k_expr), None)
                    } else {
                        let name = self.parse_prop_name()?;
                        (ObjPatKey::Named(name.clone()), Some(name))
                    };
                    let sub = match default_ident {
                        Some(name) if !self.eat(&Token::Colon) => {
                            AssignTarget::Expr(Expr::Ident(name))
                        }
                        _ => self.parse_assign_target()?,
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
                Ok(AssignTarget::Object { props, rest })
            }
            _ => {
                let expr = self.parse_postfix()?;
                if matches!(
                    expr,
                    Expr::Ident(_) | Expr::Member { .. } | Expr::Index { .. }
                ) {
                    Ok(AssignTarget::Expr(expr))
                } else {
                    Err("Invalid destructuring assignment target".to_owned())
                }
            }
        };
        self.depth -= 1;
        res
    }

    pub(super) fn parse_class_decl(&mut self) -> Result<Stmt, String> {
        self.advance(); // 'class'
        let name = self.expect_ident_name()?;
        Ok(Stmt::ClassDecl(Box::new(self.parse_class_tail(Some(name))?)))
    }

    pub(super) fn parse_class_expr(&mut self) -> Result<Expr, String> {
        self.advance(); // 'class'
        let name = if !matches!(self.peek(), Token::Extends | Token::LBrace) {
            Some(self.expect_ident_name()?)
        } else {
            None
        };
        Ok(Expr::Class(Box::new(self.parse_class_tail(name)?)))
    }

    fn parse_class_tail(&mut self, name: Option<String>) -> Result<ClassDef, String> {
        let super_class = if self.eat(&Token::Extends) {
            Some(Box::new(self.parse_expr()?))
        } else {
            None
        };
        self.expect(&Token::LBrace)?;
        let mut constructor = None;
        let mut methods = Vec::new();
        let mut fields = Vec::new();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            if self.eat(&Token::Semi) {
                continue;
            }
            let is_static = self.peek() == &Token::Static
                && !matches!(
                    self.peek_at(1),
                    Token::LParen | Token::Eq | Token::Semi | Token::RBrace
                );
            if is_static {
                self.advance();
            }
            let is_async = self.peek() == &Token::Async
                && !matches!(
                    self.peek_at(1),
                    Token::LParen | Token::Eq | Token::Semi | Token::RBrace
                );
            if is_async {
                self.advance();
            }
            let kind = if !is_async
                && matches!(self.peek(), Token::Ident(s) if s == "get" || s == "set")
                && !matches!(
                    self.peek_at(1),
                    Token::LParen | Token::Eq | Token::Semi | Token::RBrace
                ) {
                match self.advance() {
                    Token::Ident(s) if s == "get" => ClassMethodKind::Getter,
                    _ => ClassMethodKind::Setter,
                }
            } else {
                ClassMethodKind::Method
            };
            let member_name = self.parse_prop_name()?;
            if matches!(self.peek(), Token::LParen) {
                let (params, rest_param, body) = self.parse_func_sig_and_body()?;
                let m = ClassMethod {
                    name: member_name.clone(),
                    kind,
                    is_static,
                    is_async,
                    params,
                    rest_param,
                    body,
                };
                if member_name == "constructor" && !is_static && kind == ClassMethodKind::Method {
                    constructor = Some(m);
                } else {
                    methods.push(m);
                }
            } else {
                if is_async || kind != ClassMethodKind::Method {
                    return Err("SyntaxError: Unexpected class field modifier".to_owned());
                }
                let init = if self.eat(&Token::Eq) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                self.eat(&Token::Semi);
                fields.push(ClassField {
                    name: member_name,
                    init,
                    is_static,
                });
            }
        }
        self.expect(&Token::RBrace)?;
        Ok(ClassDef {
            name,
            super_class,
            constructor,
            methods,
            fields,
        })
    }
}

fn prepend_to_loop_body(head: Stmt, body: Stmt) -> Stmt {
    match body {
        Stmt::Block(mut stmts) => {
            stmts.insert(0, head);
            Stmt::Block(stmts)
        }
        other => Stmt::Block(vec![head, other]),
    }
}

pub(super) fn desugar_pattern_decls(
    pat: VarPattern,
    init: Expr,
    out: &mut Vec<(String, Option<Expr>)>,
    tmp_seq: &mut usize,
) {
    match pat {
        VarPattern::Ident(name) => out.push((name, Some(init))),
        VarPattern::Array { items, rest } => {
            let tmp = format!("__destr_{}", *tmp_seq);
            *tmp_seq += 1;
            let iter_arr = Expr::Array(vec![Expr::Spread(Box::new(init))]);
            out.push((tmp.clone(), Some(iter_arr)));
            let item_count = items.len();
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
            if let Some(rest_pat) = rest {
                let slice_expr = Expr::Call {
                    callee: Box::new(Expr::Member {
                        obj: Box::new(Expr::Ident(tmp)),
                        prop: "slice".to_owned(),
                        optional: false,
                    }),
                    args: vec![Expr::Number(item_count as f64)],
                };
                desugar_pattern_decls(*rest_pat, slice_expr, out, tmp_seq);
            }
        }
        VarPattern::Object { props, rest } => {
            let tmp = format!("__destr_{}", *tmp_seq);
            *tmp_seq += 1;
            out.push((tmp.clone(), Some(init)));
            let mut excluded = Vec::with_capacity(props.len());
            for (key, sub_pat, default_expr) in props {
                let access = match key {
                    ObjPatKey::Named(k) => {
                        excluded.push(Expr::Str(k.clone()));
                        Expr::Member {
                            obj: Box::new(Expr::Ident(tmp.clone())),
                            prop: k,
                            optional: false,
                        }
                    }
                    ObjPatKey::Computed(k_expr) => {
                        let k_tmp = format!("__dk_{}", *tmp_seq);
                        *tmp_seq += 1;
                        out.push((k_tmp.clone(), Some(k_expr)));
                        excluded.push(Expr::Ident(k_tmp.clone()));
                        Expr::Index {
                            obj: Box::new(Expr::Ident(tmp.clone())),
                            index: Box::new(Expr::Ident(k_tmp)),
                            optional: false,
                        }
                    }
                };
                let val_expr = apply_pattern_default(access, default_expr, tmp_seq, out);
                desugar_pattern_decls(sub_pat, val_expr, out, tmp_seq);
            }
            if let Some(rest_pat) = rest {
                let mut rest_args = Vec::with_capacity(1 + excluded.len());
                rest_args.push(Expr::Ident(tmp));
                rest_args.extend(excluded);
                let rest_expr = Expr::Call {
                    callee: Box::new(Expr::Ident("__uranium_obj_rest".to_owned())),
                    args: rest_args,
                };
                desugar_pattern_decls(*rest_pat, rest_expr, out, tmp_seq);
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
