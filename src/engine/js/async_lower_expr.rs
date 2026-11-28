use super::ast::{AssignOp, BinOp, Expr, Stmt, TemplateExprPart, UnaryOp};
use super::async_lower::{bind_tmp, expr_contains_await, fresh_tmp};

pub(super) fn lower_expr_list(exprs: &[Expr], out: &mut Vec<Stmt>, seq: &mut usize) -> Vec<Expr> {
    let last_await = exprs.iter().rposition(expr_contains_await);
    let mut lowered = Vec::with_capacity(exprs.len());
    for (i, e) in exprs.iter().enumerate() {
        let ce = lower_expr_into(e, out, seq);
        if last_await.is_some_and(|la| i < la) {
            lowered.push(bind_tmp(out, ce, seq));
        } else {
            lowered.push(ce);
        }
    }
    lowered
}

pub(super) fn lower_expr_into(expr: &Expr, out: &mut Vec<Stmt>, seq: &mut usize) -> Expr {
    if !expr_contains_await(expr) {
        return expr.clone();
    }
    match expr {
        Expr::Await(inner) => {
            let clean = lower_expr_into(inner, out, seq);
            bind_tmp(out, Expr::Await(Box::new(clean)), seq)
        }
        Expr::Template(parts) => {
            let last_await = parts.iter().rposition(|p| match p {
                TemplateExprPart::Lit(_) => false,
                TemplateExprPart::Expr(e) => expr_contains_await(e),
            });
            let mut new_parts = Vec::with_capacity(parts.len());
            for (i, p) in parts.iter().enumerate() {
                match p {
                    TemplateExprPart::Lit(s) => new_parts.push(TemplateExprPart::Lit(s.clone())),
                    TemplateExprPart::Expr(e) => {
                        let ce = lower_expr_into(e, out, seq);
                        let pushed = if last_await.is_some_and(|la| i < la) {
                            bind_tmp(out, ce, seq)
                        } else {
                            ce
                        };
                        new_parts.push(TemplateExprPart::Expr(Box::new(pushed)));
                    }
                }
            }
            Expr::Template(new_parts)
        }
        Expr::Array(items) => Expr::Array(lower_expr_list(items, out, seq)),
        Expr::Object(props) => {
            let exprs: Vec<Expr> = props.iter().map(|(_, v)| v.clone()).collect();
            let lowered = lower_expr_list(&exprs, out, seq);
            Expr::Object(
                props
                    .iter()
                    .map(|(k, _)| k.clone())
                    .zip(lowered)
                    .collect(),
            )
        }
        Expr::Member { obj, prop, optional } => Expr::Member {
            obj: Box::new(lower_expr_into(obj, out, seq)),
            prop: prop.clone(),
            optional: *optional,
        },
        Expr::Index { obj, index, optional } => {
            let o = lower_expr_into(obj, out, seq);
            if expr_contains_await(index) {
                let o_tmp = bind_tmp(out, o, seq);
                let i = lower_expr_into(index, out, seq);
                Expr::Index {
                    obj: Box::new(o_tmp),
                    index: Box::new(i),
                    optional: *optional,
                }
            } else {
                Expr::Index {
                    obj: Box::new(o),
                    index: index.clone(),
                    optional: *optional,
                }
            }
        }
        Expr::Call { callee, args } => lower_call_expr(callee, args, false, out, seq),
        Expr::New { callee, args } => lower_call_expr(callee, args, true, out, seq),
        Expr::Unary { op, expr: inner } => Expr::Unary {
            op: *op,
            expr: Box::new(lower_expr_into(inner, out, seq)),
        },
        Expr::Update { op, target, prefix } => {
            let clean_t = lower_expr_into(target, out, seq);
            Expr::Update {
                op: *op,
                target: Box::new(clean_t),
                prefix: *prefix,
            }
        }
        Expr::Binary { op, left, right } => lower_binary_expr(*op, left, right, out, seq),
        Expr::Assign { op, target, value } => lower_assign_expr(*op, target, value, out, seq),
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => lower_ternary_expr(cond, then_expr, else_expr, out, seq),
        Expr::Number(_)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Null
        | Expr::Undefined
        | Expr::This
        | Expr::Ident(_)
        | Expr::Regex { .. }
        | Expr::Func { .. } => expr.clone(),
    }
}

fn lower_binary_expr(
    op: BinOp,
    left: &Expr,
    right: &Expr,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    if expr_contains_await(right) && matches!(op, BinOp::And | BinOp::Or | BinOp::Nullish) {
        let l = lower_expr_into(left, out, seq);
        let res = fresh_tmp(seq);
        out.push(Stmt::VarDecl {
            decls: vec![(res.clone(), Some(l))],
        });
        let cond = match op {
            BinOp::And => Expr::Ident(res.clone()),
            BinOp::Or => Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(Expr::Ident(res.clone())),
            },
            BinOp::Nullish => Expr::Binary {
                op: BinOp::Or,
                left: Box::new(Expr::Binary {
                    op: BinOp::StrictEq,
                    left: Box::new(Expr::Ident(res.clone())),
                    right: Box::new(Expr::Null),
                }),
                right: Box::new(Expr::Binary {
                    op: BinOp::StrictEq,
                    left: Box::new(Expr::Ident(res.clone())),
                    right: Box::new(Expr::Undefined),
                }),
            },
            _ => unreachable!(),
        };
        let mut r_stmts = Vec::new();
        let r_clean = lower_expr_into(right, &mut r_stmts, seq);
        r_stmts.push(Stmt::Expr(Expr::Assign {
            op: AssignOp::Assign,
            target: Box::new(Expr::Ident(res.clone())),
            value: Box::new(r_clean),
        }));
        out.push(Stmt::If {
            cond,
            then_branch: Box::new(Stmt::Block(r_stmts)),
            else_branch: None,
        });
        return Expr::Ident(res);
    }
    let l = lower_expr_into(left, out, seq);
    if expr_contains_await(right) {
        let lt = bind_tmp(out, l, seq);
        let r = lower_expr_into(right, out, seq);
        Expr::Binary {
            op,
            left: Box::new(lt),
            right: Box::new(r),
        }
    } else {
        Expr::Binary {
            op,
            left: Box::new(l),
            right: Box::new(right.clone()),
        }
    }
}

fn lower_assign_expr(
    op: AssignOp,
    target: &Expr,
    value: &Expr,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    let t = lower_expr_into(target, out, seq);
    let t_held = match t {
        Expr::Member { obj, prop, optional } if expr_contains_await(value) => Expr::Member {
            obj: Box::new(bind_tmp(out, *obj, seq)),
            prop,
            optional,
        },
        Expr::Index { obj, index, optional } if expr_contains_await(value) => Expr::Index {
            obj: Box::new(bind_tmp(out, *obj, seq)),
            index: Box::new(bind_tmp(out, *index, seq)),
            optional,
        },
        other => other,
    };
    if op != AssignOp::Assign && expr_contains_await(value) {
        let lhs = bind_tmp(out, t_held.clone(), seq);
        let rhs = lower_expr_into(value, out, seq);
        let bin_op = match op {
            AssignOp::AddAssign => BinOp::Add,
            AssignOp::SubAssign => BinOp::Sub,
            AssignOp::MulAssign => BinOp::Mul,
            AssignOp::DivAssign => BinOp::Div,
            AssignOp::RemAssign => BinOp::Rem,
            AssignOp::BitAndAssign => BinOp::BitAnd,
            AssignOp::BitOrAssign => BinOp::BitOr,
            AssignOp::BitXorAssign => BinOp::BitXor,
            AssignOp::ShlAssign => BinOp::Shl,
            AssignOp::ShrAssign => BinOp::Shr,
            AssignOp::UShrAssign => BinOp::UShr,
            AssignOp::Assign => unreachable!(),
        };
        Expr::Assign {
            op: AssignOp::Assign,
            target: Box::new(t_held),
            value: Box::new(Expr::Binary {
                op: bin_op,
                left: Box::new(lhs),
                right: Box::new(rhs),
            }),
        }
    } else {
        let v = lower_expr_into(value, out, seq);
        Expr::Assign {
            op,
            target: Box::new(t_held),
            value: Box::new(v),
        }
    }
}

fn lower_ternary_expr(
    cond: &Expr,
    then_expr: &Expr,
    else_expr: &Expr,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    let c = lower_expr_into(cond, out, seq);
    if !expr_contains_await(then_expr) && !expr_contains_await(else_expr) {
        return Expr::Ternary {
            cond: Box::new(c),
            then_expr: Box::new(then_expr.clone()),
            else_expr: Box::new(else_expr.clone()),
        };
    }
    let res = fresh_tmp(seq);
    out.push(Stmt::VarDecl {
        decls: vec![(res.clone(), None)],
    });
    let mut t_stmts = Vec::new();
    let tc = lower_expr_into(then_expr, &mut t_stmts, seq);
    t_stmts.push(Stmt::Expr(Expr::Assign {
        op: AssignOp::Assign,
        target: Box::new(Expr::Ident(res.clone())),
        value: Box::new(tc),
    }));
    let mut e_stmts = Vec::new();
    let ec = lower_expr_into(else_expr, &mut e_stmts, seq);
    e_stmts.push(Stmt::Expr(Expr::Assign {
        op: AssignOp::Assign,
        target: Box::new(Expr::Ident(res.clone())),
        value: Box::new(ec),
    }));
    out.push(Stmt::If {
        cond: c,
        then_branch: Box::new(Stmt::Block(t_stmts)),
        else_branch: Some(Box::new(Stmt::Block(e_stmts))),
    });
    Expr::Ident(res)
}

fn lower_call_expr(
    callee: &Expr,
    args: &[Expr],
    is_new: bool,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    let args_await = args.iter().any(expr_contains_await);
    let clean_callee = if !is_new {
        if let Expr::Member { obj, prop, optional } = callee {
            let o = lower_expr_into(obj, out, seq);
            let o_expr = if args_await { bind_tmp(out, o, seq) } else { o };
            Expr::Member {
                obj: Box::new(o_expr),
                prop: prop.clone(),
                optional: *optional,
            }
        } else {
            let c = lower_expr_into(callee, out, seq);
            if args_await { bind_tmp(out, c, seq) } else { c }
        }
    } else {
        let c = lower_expr_into(callee, out, seq);
        if args_await { bind_tmp(out, c, seq) } else { c }
    };
    let clean_args = if args_await {
        lower_expr_list(args, out, seq)
    } else {
        args.to_vec()
    };
    if is_new {
        Expr::New {
            callee: Box::new(clean_callee),
            args: clean_args,
        }
    } else {
        Expr::Call {
            callee: Box::new(clean_callee),
            args: clean_args,
        }
    }
}
