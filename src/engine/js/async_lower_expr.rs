use super::ast::{
    AssignOp, AssignTarget, BinOp, ClassDef, ClassField, Expr, ObjPatKey, ObjectProp, Stmt,
    TemplateExprPart, UnaryOp,
};
use super::async_lower::{
    assign_target_contains_await, bind_tmp, class_def_contains_await, expr_contains_await,
    fresh_tmp,
};

pub(super) fn lower_expr_list(exprs: &[Expr], out: &mut Vec<Stmt>, seq: &mut usize) -> Vec<Expr> {
    let last_await = exprs.iter().rposition(expr_contains_await);
    let mut lowered = Vec::with_capacity(exprs.len());
    for (i, e) in exprs.iter().enumerate() {
        let needs_tmp = last_await.is_some_and(|la| i < la);
        if let Expr::Spread(inner) = e {
            let ce = lower_expr_into(inner, out, seq);
            let inner_expr = if needs_tmp { bind_tmp(out, ce, seq) } else { ce };
            lowered.push(Expr::Spread(Box::new(inner_expr)));
        } else {
            let ce = lower_expr_into(e, out, seq);
            lowered.push(if needs_tmp { bind_tmp(out, ce, seq) } else { ce });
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
        Expr::Object(props) => lower_object_props(props, out, seq),
        Expr::Spread(inner) => Expr::Spread(Box::new(lower_expr_into(inner, out, seq))),
        Expr::Class(def) => Expr::Class(Box::new(lower_class_def_into(def, out, seq))),
        Expr::SuperCall(args) => Expr::SuperCall(lower_expr_list(args, out, seq)),
        Expr::DestructAssign { target, value } => {
            if !assign_target_contains_await(target) {
                Expr::DestructAssign {
                    target: target.clone(),
                    value: Box::new(lower_expr_into(value, out, seq)),
                }
            } else {
                lower_destruct_assign_into(target, value, out, seq)
            }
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
        | Expr::Func { .. }
        | Expr::SuperMember(_) => expr.clone(),
    }
}

fn lower_object_props(props: &[ObjectProp], out: &mut Vec<Stmt>, seq: &mut usize) -> Expr {
    let mut flat = Vec::with_capacity(props.len());
    for p in props {
        match p {
            ObjectProp::KeyVal(_, v) | ObjectProp::Spread(v) => flat.push(v.clone()),
            ObjectProp::Computed(k, v) => {
                flat.push(k.clone());
                flat.push(v.clone());
            }
        }
    }
    let mut it = lower_expr_list(&flat, out, seq).into_iter();
    let rebuilt = props
        .iter()
        .map(|p| match p {
            ObjectProp::KeyVal(k, _) => ObjectProp::KeyVal(k.clone(), it.next().unwrap()),
            ObjectProp::Spread(_) => ObjectProp::Spread(it.next().unwrap()),
            ObjectProp::Computed(_, _) => ObjectProp::Computed(it.next().unwrap(), it.next().unwrap()),
        })
        .collect();
    Expr::Object(rebuilt)
}

pub(super) fn lower_class_def_into(
    def: &ClassDef,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> ClassDef {
    if !class_def_contains_await(def) {
        return def.clone();
    }
    let has_static_await = def
        .fields
        .iter()
        .any(|f| f.is_static && f.init.as_ref().is_some_and(expr_contains_await));
    let super_class = def.super_class.as_ref().map(|sc| {
        let ce = lower_expr_into(sc, out, seq);
        Box::new(if has_static_await {
            bind_tmp(out, ce, seq)
        } else {
            ce
        })
    });
    let last_static = def
        .fields
        .iter()
        .rposition(|f| f.is_static && f.init.as_ref().is_some_and(expr_contains_await));
    let fields = def
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            if !f.is_static {
                return f.clone();
            }
            let init = f.init.as_ref().map(|e| {
                let ce = lower_expr_into(e, out, seq);
                if last_static.is_some_and(|la| i < la) {
                    bind_tmp(out, ce, seq)
                } else {
                    ce
                }
            });
            ClassField {
                name: f.name.clone(),
                init,
                is_static: true,
            }
        })
        .collect();
    ClassDef {
        name: def.name.clone(),
        super_class,
        constructor: def.constructor.clone(),
        methods: def.methods.clone(),
        fields,
    }
}

fn lower_destruct_assign_into(
    target: &AssignTarget,
    value: &Expr,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    let clean_val = lower_expr_into(value, out, seq);
    let rhs_tmp = bind_tmp(out, clean_val, seq);
    emit_assign_target_stmts(target, rhs_tmp.clone(), out, seq);
    rhs_tmp
}

fn emit_assign_target_stmts(
    target: &AssignTarget,
    val_expr: Expr,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) {
    match target {
        AssignTarget::Expr(lhs) => {
            let clean_assign = lower_assign_expr(AssignOp::Assign, lhs, &val_expr, out, seq);
            out.push(Stmt::Expr(clean_assign));
        }
        AssignTarget::Array { items, rest } => {
            let arr_tmp = bind_tmp(out, Expr::Array(vec![Expr::Spread(Box::new(val_expr))]), seq);
            for (idx, entry) in items.iter().enumerate() {
                let Some((sub, def_opt)) = entry else {
                    continue;
                };
                let elem = Expr::Index {
                    obj: Box::new(arr_tmp.clone()),
                    index: Box::new(Expr::Number(idx as f64)),
                    optional: false,
                };
                let v = lower_target_default(elem, def_opt.as_ref(), out, seq);
                emit_assign_target_stmts(sub, v, out, seq);
            }
            if let Some(rest_t) = rest {
                let slice_call = Expr::Call {
                    callee: Box::new(Expr::Member {
                        obj: Box::new(arr_tmp),
                        prop: "slice".to_owned(),
                        optional: false,
                    }),
                    args: vec![Expr::Number(items.len() as f64)],
                };
                emit_assign_target_stmts(rest_t, slice_call, out, seq);
            }
        }
        AssignTarget::Object { props, rest } => {
            let obj_tmp = bind_tmp(out, val_expr, seq);
            let mut excluded = Vec::with_capacity(props.len());
            for (key, sub, def_opt) in props {
                let access = match key {
                    ObjPatKey::Named(k) => {
                        excluded.push(Expr::Str(k.clone()));
                        Expr::Member {
                            obj: Box::new(obj_tmp.clone()),
                            prop: k.clone(),
                            optional: false,
                        }
                    }
                    ObjPatKey::Computed(ke) => {
                        let ck = lower_expr_into(ke, out, seq);
                        let kt = bind_tmp(out, ck, seq);
                        excluded.push(kt.clone());
                        Expr::Index {
                            obj: Box::new(obj_tmp.clone()),
                            index: Box::new(kt),
                            optional: false,
                        }
                    }
                };
                let v = lower_target_default(access, def_opt.as_ref(), out, seq);
                emit_assign_target_stmts(sub, v, out, seq);
            }
            if let Some(rest_t) = rest {
                let mut r_args = Vec::with_capacity(1 + excluded.len());
                r_args.push(obj_tmp);
                r_args.extend(excluded);
                let rest_call = Expr::Call {
                    callee: Box::new(Expr::Ident("__uranium_obj_rest".to_owned())),
                    args: r_args,
                };
                emit_assign_target_stmts(rest_t, rest_call, out, seq);
            }
        }
    }
}

fn lower_target_default(
    access: Expr,
    def_opt: Option<&Expr>,
    out: &mut Vec<Stmt>,
    seq: &mut usize,
) -> Expr {
    let Some(def) = def_opt else {
        return access;
    };
    if !expr_contains_await(def) {
        let vt = bind_tmp(out, access, seq);
        return Expr::Ternary {
            cond: Box::new(Expr::Binary {
                op: BinOp::StrictEq,
                left: Box::new(vt.clone()),
                right: Box::new(Expr::Undefined),
            }),
            then_expr: Box::new(def.clone()),
            else_expr: Box::new(vt),
        };
    }
    let vt = bind_tmp(out, access, seq);
    let mut def_stmts = Vec::new();
    let cd = lower_expr_into(def, &mut def_stmts, seq);
    def_stmts.push(Stmt::Expr(Expr::Assign {
        op: AssignOp::Assign,
        target: Box::new(vt.clone()),
        value: Box::new(cd),
    }));
    out.push(Stmt::If {
        cond: Expr::Binary {
            op: BinOp::StrictEq,
            left: Box::new(vt.clone()),
            right: Box::new(Expr::Undefined),
        },
        then_branch: Box::new(Stmt::Block(def_stmts)),
        else_branch: None,
    });
    vt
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
