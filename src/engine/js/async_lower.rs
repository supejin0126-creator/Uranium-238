use super::ast::{
    AssignOp, AssignTarget, ClassDef, Expr, ObjPatKey, ObjectProp, Stmt, TemplateExprPart, UnaryOp,
};
use super::async_lower_expr::{lower_class_def_into, lower_expr_into};

pub fn class_def_contains_await(def: &ClassDef) -> bool {
    def.super_class.as_deref().is_some_and(expr_contains_await)
        || def
            .fields
            .iter()
            .any(|f| f.is_static && f.init.as_ref().is_some_and(expr_contains_await))
}

pub fn assign_target_contains_await(target: &AssignTarget) -> bool {
    match target {
        AssignTarget::Expr(e) => expr_contains_await(e),
        AssignTarget::Array { items, rest } => {
            items.iter().flatten().any(|(t, d)| {
                assign_target_contains_await(t) || d.as_ref().is_some_and(expr_contains_await)
            }) || rest.as_deref().is_some_and(assign_target_contains_await)
        }
        AssignTarget::Object { props, rest } => {
            props.iter().any(|(k, t, d)| {
                matches!(k, ObjPatKey::Computed(ke) if expr_contains_await(ke))
                    || assign_target_contains_await(t)
                    || d.as_ref().is_some_and(expr_contains_await)
            }) || rest.as_deref().is_some_and(assign_target_contains_await)
        }
    }
}

fn assign_target_has_closure(target: &AssignTarget) -> bool {
    match target {
        AssignTarget::Expr(e) => expr_has_closure(e),
        AssignTarget::Array { items, rest } => {
            items.iter().flatten().any(|(t, d)| {
                assign_target_has_closure(t) || d.as_ref().is_some_and(expr_has_closure)
            }) || rest.as_deref().is_some_and(assign_target_has_closure)
        }
        AssignTarget::Object { props, rest } => {
            props.iter().any(|(k, t, d)| {
                matches!(k, ObjPatKey::Computed(ke) if expr_has_closure(ke))
                    || assign_target_has_closure(t)
                    || d.as_ref().is_some_and(expr_has_closure)
            }) || rest.as_deref().is_some_and(assign_target_has_closure)
        }
    }
}

pub fn stmts_contain_await(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_contains_await)
}

pub fn stmt_contains_await(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Empty | Stmt::Break | Stmt::Continue | Stmt::FuncDecl { .. } => false,
        Stmt::ClassDecl(def) => class_def_contains_await(def),
        Stmt::Block(s) => stmts_contain_await(s),
        Stmt::VarDecl { decls } => decls
            .iter()
            .any(|(_, init)| init.as_ref().is_some_and(expr_contains_await)),
        Stmt::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_contains_await(cond)
                || stmt_contains_await(then_branch)
                || else_branch.as_deref().is_some_and(stmt_contains_await)
        }
        Stmt::While { cond, body } | Stmt::DoWhile { cond, body } => {
            expr_contains_await(cond) || stmt_contains_await(body)
        }
        Stmt::Switch { disc, cases } => {
            expr_contains_await(disc)
                || cases.iter().any(|c| {
                    c.test.as_ref().is_some_and(expr_contains_await) || stmts_contain_await(&c.body)
                })
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            init.as_deref().is_some_and(stmt_contains_await)
                || cond.as_ref().is_some_and(expr_contains_await)
                || step.as_ref().is_some_and(expr_contains_await)
                || stmt_contains_await(body)
        }
        Stmt::ForOf { iterable, body, .. } => {
            expr_contains_await(iterable) || stmt_contains_await(body)
        }
        Stmt::Return(e) => e.as_ref().is_some_and(expr_contains_await),
        Stmt::Throw(e) | Stmt::Expr(e) => expr_contains_await(e),
        Stmt::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            stmts_contain_await(try_body)
                || catch_body.as_deref().is_some_and(stmts_contain_await)
                || finally_body.as_deref().is_some_and(stmts_contain_await)
        }
    }
}

pub fn expr_contains_await(expr: &Expr) -> bool {
    match expr {
        Expr::Await(_) => true,
        Expr::Number(_)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Null
        | Expr::Undefined
        | Expr::This
        | Expr::Ident(_)
        | Expr::Regex { .. }
        | Expr::Func { .. }
        | Expr::SuperMember(_) => false,
        Expr::Class(def) => class_def_contains_await(def),
        Expr::Spread(e) => expr_contains_await(e),
        Expr::SuperCall(args) => args.iter().any(expr_contains_await),
        Expr::DestructAssign { target, value } => {
            assign_target_contains_await(target) || expr_contains_await(value)
        }
        Expr::Template(parts) => parts.iter().any(|p| match p {
            TemplateExprPart::Lit(_) => false,
            TemplateExprPart::Expr(e) => expr_contains_await(e),
        }),
        Expr::Array(items) => items.iter().any(expr_contains_await),
        Expr::Object(props) => props.iter().any(|p| match p {
            ObjectProp::KeyVal(_, v) | ObjectProp::Spread(v) => expr_contains_await(v),
            ObjectProp::Computed(k, v) => expr_contains_await(k) || expr_contains_await(v),
        }),
        Expr::Member { obj, .. } => expr_contains_await(obj),
        Expr::Index { obj, index, .. } => expr_contains_await(obj) || expr_contains_await(index),
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            expr_contains_await(callee) || args.iter().any(expr_contains_await)
        }
        Expr::Unary { expr, .. } => expr_contains_await(expr),
        Expr::Update { target, .. } => expr_contains_await(target),
        Expr::Binary { left, right, .. } => expr_contains_await(left) || expr_contains_await(right),
        Expr::Assign { target, value, .. } => {
            expr_contains_await(target) || expr_contains_await(value)
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_contains_await(cond)
                || expr_contains_await(then_expr)
                || expr_contains_await(else_expr)
        }
    }
}

pub fn stmt_has_closure(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Empty | Stmt::Break | Stmt::Continue => false,
        Stmt::FuncDecl { .. } | Stmt::ClassDecl(_) => true,
        Stmt::Block(s) => s.iter().any(stmt_has_closure),
        Stmt::VarDecl { decls } => decls
            .iter()
            .any(|(_, init)| init.as_ref().is_some_and(expr_has_closure)),
        Stmt::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_has_closure(cond)
                || stmt_has_closure(then_branch)
                || else_branch.as_deref().is_some_and(stmt_has_closure)
        }
        Stmt::While { cond, body } | Stmt::DoWhile { cond, body } => {
            expr_has_closure(cond) || stmt_has_closure(body)
        }
        Stmt::Switch { disc, cases } => {
            expr_has_closure(disc)
                || cases.iter().any(|c| {
                    c.test.as_ref().is_some_and(expr_has_closure)
                        || c.body.iter().any(stmt_has_closure)
                })
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            init.as_deref().is_some_and(stmt_has_closure)
                || cond.as_ref().is_some_and(expr_has_closure)
                || step.as_ref().is_some_and(expr_has_closure)
                || stmt_has_closure(body)
        }
        Stmt::ForOf { iterable, body, .. } => {
            expr_has_closure(iterable) || stmt_has_closure(body)
        }
        Stmt::Return(e) => e.as_ref().is_some_and(expr_has_closure),
        Stmt::Throw(e) | Stmt::Expr(e) => expr_has_closure(e),
        Stmt::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            try_body.iter().any(stmt_has_closure)
                || catch_body.as_deref().is_some_and(|s| s.iter().any(stmt_has_closure))
                || finally_body.as_deref().is_some_and(|s| s.iter().any(stmt_has_closure))
        }
    }
}

fn expr_has_closure(expr: &Expr) -> bool {
    match expr {
        Expr::Func { .. } | Expr::Class(_) => true,
        Expr::Number(_)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Null
        | Expr::Undefined
        | Expr::This
        | Expr::Ident(_)
        | Expr::Regex { .. }
        | Expr::SuperMember(_) => false,
        Expr::Await(e) | Expr::Unary { expr: e, .. } | Expr::Member { obj: e, .. } | Expr::Spread(e) => {
            expr_has_closure(e)
        }
        Expr::SuperCall(args) => args.iter().any(expr_has_closure),
        Expr::DestructAssign { target, value } => {
            assign_target_has_closure(target) || expr_has_closure(value)
        }
        Expr::Update { target, .. } => expr_has_closure(target),
        Expr::Index { obj, index, .. } => expr_has_closure(obj) || expr_has_closure(index),
        Expr::Template(parts) => parts.iter().any(|p| matches!(p, TemplateExprPart::Expr(e) if expr_has_closure(e))),
        Expr::Array(items) => items.iter().any(expr_has_closure),
        Expr::Object(props) => props.iter().any(|p| match p {
            ObjectProp::KeyVal(_, v) | ObjectProp::Spread(v) => expr_has_closure(v),
            ObjectProp::Computed(k, v) => expr_has_closure(k) || expr_has_closure(v),
        }),
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            expr_has_closure(callee) || args.iter().any(expr_has_closure)
        }
        Expr::Binary { left, right, .. } => expr_has_closure(left) || expr_has_closure(right),
        Expr::Assign { target, value, .. } => {
            expr_has_closure(target) || expr_has_closure(value)
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_has_closure(cond) || expr_has_closure(then_expr) || expr_has_closure(else_expr)
        }
    }
}

pub fn lower_async_stmts(stmts: &[Stmt]) -> Vec<Stmt> {
    if !stmts_contain_await(stmts) {
        return stmts.to_vec();
    }
    let mut seq = 0usize;
    lower_stmt_list(stmts, &mut seq)
}

pub(super) fn fresh_tmp(seq: &mut usize) -> String {
    let name = format!("__aw_{}", *seq);
    *seq += 1;
    name
}

pub(super) fn bind_tmp(out: &mut Vec<Stmt>, expr: Expr, seq: &mut usize) -> Expr {
    let t = fresh_tmp(seq);
    out.push(Stmt::VarDecl {
        decls: vec![(t.clone(), Some(expr))],
    });
    Expr::Ident(t)
}

fn lower_stmt_list(stmts: &[Stmt], seq: &mut usize) -> Vec<Stmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        lower_one_stmt(stmt, &mut out, seq);
    }
    out
}

fn lower_stmt_boxed(stmt: &Stmt, seq: &mut usize) -> Box<Stmt> {
    if !stmt_contains_await(stmt) {
        return Box::new(stmt.clone());
    }
    let mut out = Vec::new();
    lower_one_stmt(stmt, &mut out, seq);
    if out.len() == 1 {
        Box::new(out.pop().unwrap())
    } else {
        Box::new(Stmt::Block(out))
    }
}

fn lower_one_stmt(stmt: &Stmt, out: &mut Vec<Stmt>, seq: &mut usize) {
    if !stmt_contains_await(stmt) {
        out.push(stmt.clone());
        return;
    }
    match stmt {
        Stmt::Block(stmts) => out.push(Stmt::Block(lower_stmt_list(stmts, seq))),
        Stmt::VarDecl { decls } => {
            for (name, init_opt) in decls {
                match init_opt {
                    Some(Expr::Await(inner)) => {
                        let clean = lower_expr_into(inner, out, seq);
                        out.push(Stmt::VarDecl {
                            decls: vec![(name.clone(), Some(Expr::Await(Box::new(clean))))],
                        });
                    }
                    Some(init) => {
                        let clean = lower_expr_into(init, out, seq);
                        out.push(Stmt::VarDecl {
                            decls: vec![(name.clone(), Some(clean))],
                        });
                    }
                    None => out.push(Stmt::VarDecl {
                        decls: vec![(name.clone(), None)],
                    }),
                }
            }
        }
        Stmt::If {
            cond,
            then_branch,
            else_branch,
        } => {
            let clean_cond = lower_expr_into(cond, out, seq);
            out.push(Stmt::If {
                cond: clean_cond,
                then_branch: lower_stmt_boxed(then_branch, seq),
                else_branch: else_branch.as_deref().map(|eb| lower_stmt_boxed(eb, seq)),
            });
        }
        Stmt::While { cond, body } => {
            if expr_contains_await(cond) {
                let mut loop_stmts = Vec::new();
                let clean_cond = lower_expr_into(cond, &mut loop_stmts, seq);
                loop_stmts.push(Stmt::If {
                    cond: Expr::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(clean_cond),
                    },
                    then_branch: Box::new(Stmt::Break),
                    else_branch: None,
                });
                lower_one_stmt(body, &mut loop_stmts, seq);
                out.push(Stmt::While {
                    cond: Expr::Bool(true),
                    body: Box::new(Stmt::Block(loop_stmts)),
                });
            } else {
                out.push(Stmt::While {
                    cond: cond.clone(),
                    body: lower_stmt_boxed(body, seq),
                });
            }
        }
        Stmt::DoWhile { body, cond } => {
            if expr_contains_await(cond) {
                let first_flag = fresh_tmp(seq);
                out.push(Stmt::VarDecl {
                    decls: vec![(first_flag.clone(), Some(Expr::Bool(true)))],
                });
                let mut loop_stmts = Vec::new();
                let mut cond_stmts = Vec::new();
                let clean_cond = lower_expr_into(cond, &mut cond_stmts, seq);
                cond_stmts.push(Stmt::If {
                    cond: Expr::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(clean_cond),
                    },
                    then_branch: Box::new(Stmt::Break),
                    else_branch: None,
                });
                loop_stmts.push(Stmt::If {
                    cond: Expr::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(Expr::Ident(first_flag.clone())),
                    },
                    then_branch: Box::new(Stmt::Block(cond_stmts)),
                    else_branch: None,
                });
                loop_stmts.push(Stmt::Expr(Expr::Assign {
                    op: AssignOp::Assign,
                    target: Box::new(Expr::Ident(first_flag)),
                    value: Box::new(Expr::Bool(false)),
                }));
                lower_one_stmt(body, &mut loop_stmts, seq);
                out.push(Stmt::While {
                    cond: Expr::Bool(true),
                    body: Box::new(Stmt::Block(loop_stmts)),
                });
            } else {
                out.push(Stmt::DoWhile {
                    body: lower_stmt_boxed(body, seq),
                    cond: cond.clone(),
                });
            }
        }
        Stmt::Switch { disc, cases } => {
            let clean_disc = lower_expr_into(disc, out, seq);
            let lowered_cases = cases
                .iter()
                .map(|c| super::ast::SwitchCase {
                    test: c.test.clone(),
                    body: lower_stmt_list(&c.body, seq),
                })
                .collect();
            out.push(Stmt::Switch {
                disc: clean_disc,
                cases: lowered_cases,
            });
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            let cond_await = cond.as_ref().is_some_and(expr_contains_await);
            let step_await = step.as_ref().is_some_and(expr_contains_await);
            if cond_await || step_await {
                let mut block = Vec::new();
                if let Some(i) = init {
                    lower_one_stmt(i, &mut block, seq);
                }
                let first_flag = fresh_tmp(seq);
                block.push(Stmt::VarDecl {
                    decls: vec![(first_flag.clone(), Some(Expr::Bool(true)))],
                });
                let mut loop_body = Vec::new();
                if let Some(s) = step {
                    let mut step_stmts = Vec::new();
                    let clean_s = lower_expr_into(s, &mut step_stmts, seq);
                    step_stmts.push(Stmt::Expr(clean_s));
                    loop_body.push(Stmt::If {
                        cond: Expr::Unary {
                            op: UnaryOp::Not,
                            expr: Box::new(Expr::Ident(first_flag.clone())),
                        },
                        then_branch: Box::new(Stmt::Block(step_stmts)),
                        else_branch: None,
                    });
                }
                loop_body.push(Stmt::Expr(Expr::Assign {
                    op: AssignOp::Assign,
                    target: Box::new(Expr::Ident(first_flag)),
                    value: Box::new(Expr::Bool(false)),
                }));
                if let Some(c) = cond {
                    let clean_c = lower_expr_into(c, &mut loop_body, seq);
                    loop_body.push(Stmt::If {
                        cond: Expr::Unary {
                            op: UnaryOp::Not,
                            expr: Box::new(clean_c),
                        },
                        then_branch: Box::new(Stmt::Break),
                        else_branch: None,
                    });
                }
                lower_one_stmt(body, &mut loop_body, seq);
                block.push(Stmt::While {
                    cond: Expr::Bool(true),
                    body: Box::new(Stmt::Block(loop_body)),
                });
                out.push(Stmt::Block(block));
            } else {
                let mut clean_init = None;
                if let Some(i) = init {
                    if stmt_contains_await(i) {
                        if let Stmt::VarDecl { decls } = i.as_ref() {
                            let mut rebound = Vec::with_capacity(decls.len());
                            for (name, init_opt) in decls {
                                if let Some(e) = init_opt {
                                    let clean_e = lower_expr_into(e, out, seq);
                                    let tmp = fresh_tmp(seq);
                                    out.push(Stmt::VarDecl {
                                        decls: vec![(tmp.clone(), Some(clean_e))],
                                    });
                                    rebound.push((name.clone(), Some(Expr::Ident(tmp))));
                                } else {
                                    rebound.push((name.clone(), None));
                                }
                            }
                            clean_init = Some(Box::new(Stmt::VarDecl { decls: rebound }));
                        } else {
                            lower_one_stmt(i, out, seq);
                        }
                    } else {
                        clean_init = Some(i.clone());
                    }
                }
                out.push(Stmt::For {
                    init: clean_init,
                    cond: cond.clone(),
                    step: step.clone(),
                    body: lower_stmt_boxed(body, seq),
                });
            }
        }
        Stmt::ForOf {
            var_name,
            iterable,
            body,
            is_in,
        } => {
            let clean_iter = lower_expr_into(iterable, out, seq);
            out.push(Stmt::ForOf {
                var_name: var_name.clone(),
                iterable: clean_iter,
                body: lower_stmt_boxed(body, seq),
                is_in: *is_in,
            });
        }
        Stmt::Return(Some(Expr::Await(inner))) => {
            let clean = lower_expr_into(inner, out, seq);
            let tmp = fresh_tmp(seq);
            out.push(Stmt::VarDecl {
                decls: vec![(tmp.clone(), Some(Expr::Await(Box::new(clean))))],
            });
            out.push(Stmt::Return(Some(Expr::Ident(tmp))));
        }
        Stmt::Return(Some(e)) => {
            let clean = lower_expr_into(e, out, seq);
            out.push(Stmt::Return(Some(clean)));
        }
        Stmt::Throw(e) => {
            let clean = lower_expr_into(e, out, seq);
            out.push(Stmt::Throw(clean));
        }
        Stmt::Expr(Expr::Await(inner)) => {
            let clean = lower_expr_into(inner, out, seq);
            out.push(Stmt::Expr(Expr::Await(Box::new(clean))));
        }
        Stmt::Expr(e) => {
            let clean = lower_expr_into(e, out, seq);
            out.push(Stmt::Expr(clean));
        }
        Stmt::TryCatch {
            try_body,
            catch_param,
            catch_body,
            finally_body,
        } => out.push(Stmt::TryCatch {
            try_body: lower_stmt_list(try_body, seq),
            catch_param: catch_param.clone(),
            catch_body: catch_body.as_ref().map(|c| lower_stmt_list(c, seq)),
            finally_body: finally_body.as_ref().map(|f| lower_stmt_list(f, seq)),
        }),
        Stmt::ClassDecl(def) => {
            let clean = lower_class_def_into(def, out, seq);
            out.push(Stmt::ClassDecl(Box::new(clean)));
        }
        Stmt::Empty | Stmt::Break | Stmt::Continue | Stmt::FuncDecl { .. } | Stmt::Return(None) => {
            out.push(stmt.clone());
        }
    }
}
