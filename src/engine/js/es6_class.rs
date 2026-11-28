use std::cell::RefCell;
use std::rc::Rc;

use super::ast::{ClassDef, ClassMethod, ClassMethodKind};
use super::es6::{is_object_like, set_obj_prop};
use super::value::{HostContext, JsClass, JsInstance, JsValue};
use super::vm::JsVm;

fn alloc_class_method(vm: &mut JsVm, m: &ClassMethod, super_class: Option<usize>) -> usize {
    vm.alloc_func_full(
        m.params.clone(),
        m.rest_param.clone(),
        m.body.clone(),
        m.is_async,
        super_class,
        None,
    )
}

fn insert_method_slot(list: &mut Vec<(String, usize)>, name: String, fid: usize) {
    if let Some((_, existing)) = list.iter_mut().find(|(n, _)| n == &name) {
        *existing = fid;
    } else {
        list.push((name, fid));
    }
}

pub fn define_class(
    vm: &mut JsVm,
    def: &ClassDef,
    is_decl: bool,
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let super_class = if let Some(sc_expr) = &def.super_class {
        match vm.eval_expr(sc_expr, host)? {
            JsValue::Class(scid) => Some(scid),
            JsValue::Null => None,
            _ => return Err("TypeError: Class extends value is not a constructor".to_owned()),
        }
    } else {
        None
    };

    let cid = vm.classes.len();
    let class_name = def.name.clone().unwrap_or_default();
    vm.classes.push(JsClass {
        name: class_name.clone(),
        super_class,
        constructor_fid: None,
        methods: Vec::new(),
        getters: Vec::new(),
        setters: Vec::new(),
        static_methods: Vec::new(),
        static_getters: Vec::new(),
        static_setters: Vec::new(),
        static_fields: Vec::new(),
        instance_fields: Vec::new(),
        captured_env: Vec::new(),
    });

    if is_decl {
        vm.define_var(class_name.clone(), JsValue::Class(cid));
    } else if def.name.is_some() {
        let mut inner = std::collections::HashMap::with_capacity(1);
        inner.insert(class_name, JsValue::Class(cid));
        vm.env_stack.push(Rc::new(RefCell::new(inner)));
    }

    let constructor_fid = def
        .constructor
        .as_ref()
        .map(|c| alloc_class_method(vm, c, super_class));
    let mut methods = Vec::new();
    let mut getters = Vec::new();
    let mut setters = Vec::new();
    let mut static_methods = Vec::new();
    let mut static_getters = Vec::new();
    let mut static_setters = Vec::new();
    for m in &def.methods {
        let fid = alloc_class_method(vm, m, super_class);
        let slot = match (m.is_static, m.kind) {
            (false, ClassMethodKind::Method) => &mut methods,
            (false, ClassMethodKind::Getter) => &mut getters,
            (false, ClassMethodKind::Setter) => &mut setters,
            (true, ClassMethodKind::Method) => &mut static_methods,
            (true, ClassMethodKind::Getter) => &mut static_getters,
            (true, ClassMethodKind::Setter) => &mut static_setters,
        };
        insert_method_slot(slot, m.name.clone(), fid);
    }

    let instance_fields: Vec<_> = def
        .fields
        .iter()
        .filter(|f| !f.is_static)
        .map(|f| (f.name.clone(), f.init.clone()))
        .collect();
    let captured_env = vm.env_stack.clone();

    if !is_decl && def.name.is_some() {
        vm.env_stack.pop();
    }

    {
        let cls = &mut vm.classes[cid];
        cls.constructor_fid = constructor_fid;
        cls.methods = methods;
        cls.getters = getters;
        cls.setters = setters;
        cls.static_methods = static_methods;
        cls.static_getters = static_getters;
        cls.static_setters = static_setters;
        cls.instance_fields = instance_fields;
        cls.captured_env = captured_env;
    }

    let static_field_defs: Vec<_> = def
        .fields
        .iter()
        .filter(|f| f.is_static)
        .map(|f| (f.name.clone(), f.init.clone()))
        .collect();
    if !static_field_defs.is_empty() {
        vm.this_stack.push(JsValue::Class(cid));
        let res: Result<(), String> = (|| {
            for (fname, init_opt) in static_field_defs {
                let v = match init_opt {
                    Some(e) => vm.eval_expr(&e, host)?,
                    None => JsValue::Undefined,
                };
                set_obj_prop(&mut vm.classes[cid].static_fields, fname, v);
            }
            Ok(())
        })();
        vm.this_stack.pop();
        res?;
    }

    Ok(JsValue::Class(cid))
}

pub fn construct_class(
    vm: &mut JsVm,
    cid: usize,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let inst = JsValue::Instance(Rc::new(RefCell::new(JsInstance {
        class_id: Some(cid),
        ctor_fid: None,
        fields: Vec::new(),
    })));
    run_class_ctor(vm, cid, inst, args, host)
}

pub fn construct_user_fn(
    vm: &mut JsVm,
    fid: usize,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let inst = JsValue::Instance(Rc::new(RefCell::new(JsInstance {
        class_id: None,
        ctor_fid: Some(fid),
        fields: Vec::new(),
    })));
    let ret = vm.call_func_id(fid, inst.clone(), args, host)?;
    Ok(if is_object_like(&ret) { ret } else { inst })
}

fn run_class_ctor(
    vm: &mut JsVm,
    cid: usize,
    inst: JsValue,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let (super_class, ctor_fid) = vm
        .classes
        .get(cid)
        .map(|c| (c.super_class, c.constructor_fid))
        .ok_or_else(|| "TypeError: Invalid class constructor".to_owned())?;

    if let Some(cfid) = ctor_fid {
        if super_class.is_none() {
            init_instance_fields(vm, cid, &inst, host)?;
        }
        vm.ctor_class_stack.push(cid);
        let res = vm.call_func_id(cfid, inst.clone(), args, host);
        vm.ctor_class_stack.pop();
        let ret = res?;
        Ok(if is_object_like(&ret) { ret } else { inst })
    } else {
        let base_ret = if let Some(scid) = super_class {
            run_class_ctor(vm, scid, inst, args, host)?
        } else {
            inst
        };
        init_instance_fields(vm, cid, &base_ret, host)?;
        Ok(base_ret)
    }
}

fn init_instance_fields(
    vm: &mut JsVm,
    cid: usize,
    inst: &JsValue,
    host: &mut HostContext<'_>,
) -> Result<(), String> {
    let Some(cls) = vm.classes.get(cid) else {
        return Ok(());
    };
    if cls.instance_fields.is_empty() {
        return Ok(());
    }
    let fields = cls.instance_fields.clone();
    let captured = cls.captured_env.clone();
    let prev_env = std::mem::replace(&mut vm.env_stack, captured);
    vm.this_stack.push(inst.clone());
    let res: Result<(), String> = (|| {
        for (fname, init_opt) in fields {
            let val = match init_opt {
                Some(e) => vm.eval_expr(&e, host)?,
                None => JsValue::Undefined,
            };
            if let JsValue::Instance(rc) = inst {
                set_obj_prop(&mut rc.borrow_mut().fields, fname, val);
            }
        }
        Ok(())
    })();
    vm.this_stack.pop();
    vm.env_stack = prev_env;
    res
}

pub fn eval_super_call(
    vm: &mut JsVm,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let Some(scid) = vm.super_class_stack.last().copied().flatten() else {
        return Err("SyntaxError: 'super' keyword unexpected here".to_owned());
    };
    let this_val = vm.this_stack.last().cloned().unwrap_or(JsValue::Undefined);
    let ret = run_class_ctor(vm, scid, this_val, args, host)?;
    if let Some(cur_cid) = vm.ctor_class_stack.last().copied() {
        init_instance_fields(vm, cur_cid, &ret, host)?;
    }
    Ok(ret)
}

fn lookup_class_member(
    vm: &JsVm,
    start_cid: usize,
    prop: &str,
    is_static: bool,
) -> Option<(bool, usize)> {
    let mut cur = Some(start_cid);
    while let Some(cid) = cur {
        let cls = vm.classes.get(cid)?;
        let (getters, methods) = if is_static {
            (&cls.static_getters, &cls.static_methods)
        } else {
            (&cls.getters, &cls.methods)
        };
        if let Some((_, gfid)) = getters.iter().find(|(n, _)| n == prop) {
            return Some((true, *gfid));
        }
        if let Some((_, mfid)) = methods.iter().find(|(n, _)| n == prop) {
            return Some((false, *mfid));
        }
        cur = cls.super_class;
    }
    None
}

fn lookup_class_setter(vm: &JsVm, start_cid: usize, prop: &str, is_static: bool) -> Option<usize> {
    let mut cur = Some(start_cid);
    while let Some(cid) = cur {
        let cls = vm.classes.get(cid)?;
        let setters = if is_static {
            &cls.static_setters
        } else {
            &cls.setters
        };
        if let Some((_, sfid)) = setters.iter().find(|(n, _)| n == prop) {
            return Some(*sfid);
        }
        cur = cls.super_class;
    }
    None
}

pub fn eval_super_member(
    vm: &mut JsVm,
    prop: &str,
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let Some(scid) = vm.super_class_stack.last().copied().flatten() else {
        return Err("SyntaxError: 'super' keyword unexpected here".to_owned());
    };
    let this_val = vm.this_stack.last().cloned().unwrap_or(JsValue::Undefined);
    let is_static = matches!(this_val, JsValue::Class(_));
    if is_static {
        let mut cur = Some(scid);
        while let Some(cid) = cur {
            let Some(cls) = vm.classes.get(cid) else {
                break;
            };
            if let Some((_, v)) = cls.static_fields.iter().find(|(n, _)| n == prop) {
                return Ok(v.clone());
            }
            if let Some((_, gfid)) = cls.static_getters.iter().find(|(n, _)| n == prop) {
                return vm.call_func_id(*gfid, this_val, &[], host);
            }
            if let Some((_, mfid)) = cls.static_methods.iter().find(|(n, _)| n == prop) {
                return Ok(JsValue::Function(*mfid));
            }
            cur = cls.super_class;
        }
        return Ok(JsValue::Undefined);
    }
    match lookup_class_member(vm, scid, prop, false) {
        Some((true, gfid)) => vm.call_func_id(gfid, this_val, &[], host),
        Some((false, mfid)) => Ok(JsValue::Function(mfid)),
        None => Ok(JsValue::Undefined),
    }
}

pub fn call_super_method(
    vm: &mut JsVm,
    prop: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let callable = eval_super_member(vm, prop, host)?;
    let this_val = vm.this_stack.last().cloned().unwrap_or(JsValue::Undefined);
    vm.invoke_callable(&callable, this_val, args, host)
}

pub fn set_super_member(
    vm: &mut JsVm,
    prop: &str,
    val: JsValue,
    host: &mut HostContext<'_>,
) -> Result<JsValue, String> {
    let Some(scid) = vm.super_class_stack.last().copied().flatten() else {
        return Err("SyntaxError: 'super' keyword unexpected here".to_owned());
    };
    let this_val = vm.this_stack.last().cloned().unwrap_or(JsValue::Undefined);
    let is_static = matches!(this_val, JsValue::Class(_));
    if let Some(sfid) = lookup_class_setter(vm, scid, prop, is_static) {
        vm.call_func_id(sfid, this_val, std::slice::from_ref(&val), host)?;
        return Ok(val);
    }
    vm.set_property_or_index(&this_val, prop, val, host)
}

pub fn get_instance_or_class_prop(
    vm: &mut JsVm,
    target: &JsValue,
    prop: &str,
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match target {
        JsValue::Instance(inst) => {
            if let Some((_, v)) = inst.borrow().fields.iter().find(|(k, _)| k == prop) {
                return Ok(Some(v.clone()));
            }
            let cid_opt = inst.borrow().class_id;
            if let Some(cid) = cid_opt {
                if let Some((is_getter, fid)) = lookup_class_member(vm, cid, prop, false) {
                    let val = if is_getter {
                        vm.call_func_id(fid, target.clone(), &[], host)?
                    } else {
                        JsValue::Function(fid)
                    };
                    return Ok(Some(val));
                }
            }
            Ok(None)
        }
        JsValue::Class(cid) => {
            let mut cur = Some(*cid);
            while let Some(id) = cur {
                let Some(cls) = vm.classes.get(id) else {
                    break;
                };
                if let Some((_, v)) = cls.static_fields.iter().find(|(k, _)| k == prop) {
                    return Ok(Some(v.clone()));
                }
                if let Some((_, gfid)) = cls.static_getters.iter().find(|(k, _)| k == prop) {
                    return Ok(Some(vm.call_func_id(*gfid, target.clone(), &[], host)?));
                }
                if let Some((_, mfid)) = cls.static_methods.iter().find(|(k, _)| k == prop) {
                    return Ok(Some(JsValue::Function(*mfid)));
                }
                cur = cls.super_class;
            }
            if prop == "name" {
                if let Some(cls) = vm.classes.get(*cid) {
                    return Ok(Some(JsValue::Str(cls.name.clone())));
                }
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

pub fn set_instance_or_class_prop(
    vm: &mut JsVm,
    target: &JsValue,
    prop: &str,
    val: JsValue,
    host: &mut HostContext<'_>,
) -> Result<bool, String> {
    match target {
        JsValue::Instance(inst) => {
            let cid_opt = inst.borrow().class_id;
            if let Some(cid) = cid_opt {
                if let Some(sfid) = lookup_class_setter(vm, cid, prop, false) {
                    vm.call_func_id(sfid, target.clone(), &[val], host)?;
                    return Ok(true);
                }
            }
            set_obj_prop(&mut inst.borrow_mut().fields, prop.to_owned(), val);
            Ok(true)
        }
        JsValue::Class(cid) => {
            if let Some(sfid) = lookup_class_setter(vm, *cid, prop, true) {
                vm.call_func_id(sfid, target.clone(), &[val], host)?;
                return Ok(true);
            }
            if let Some(cls) = vm.classes.get_mut(*cid) {
                set_obj_prop(&mut cls.static_fields, prop.to_owned(), val);
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub fn eval_in_op(vm: &JsVm, key: &JsValue, obj: &JsValue) -> bool {
    let k = key.to_js_string();
    match obj {
        JsValue::Object(m) => m.borrow().iter().any(|(ek, _)| ek == &k),
        JsValue::Array(a) => k.parse::<usize>().is_ok_and(|i| i < a.borrow().len()),
        JsValue::Instance(inst) => {
            let b = inst.borrow();
            if b.fields.iter().any(|(ek, _)| ek == &k) {
                return true;
            }
            let mut cur = b.class_id;
            while let Some(cid) = cur {
                let Some(cls) = vm.classes.get(cid) else {
                    break;
                };
                if cls.methods.iter().any(|(n, _)| n == &k)
                    || cls.getters.iter().any(|(n, _)| n == &k)
                    || cls.setters.iter().any(|(n, _)| n == &k)
                {
                    return true;
                }
                cur = cls.super_class;
            }
            false
        }
        JsValue::Class(cid) => {
            let mut cur = Some(*cid);
            while let Some(id) = cur {
                let Some(cls) = vm.classes.get(id) else {
                    break;
                };
                if cls.static_fields.iter().any(|(n, _)| n == &k)
                    || cls.static_methods.iter().any(|(n, _)| n == &k)
                    || cls.static_getters.iter().any(|(n, _)| n == &k)
                    || cls.static_setters.iter().any(|(n, _)| n == &k)
                {
                    return true;
                }
                cur = cls.super_class;
            }
            k == "name"
        }
        _ => false,
    }
}

pub fn eval_instanceof(vm: &JsVm, lhs: &JsValue, rhs: &JsValue) -> Result<bool, String> {
    if !is_object_like(lhs) {
        return match rhs {
            JsValue::Class(_)
            | JsValue::Function(_)
            | JsValue::ArrayNamespace
            | JsValue::MapNamespace
            | JsValue::SetNamespace
            | JsValue::ObjectNamespace
            | JsValue::PromiseNamespace
            | JsValue::GlobalFn(_) => Ok(false),
            _ => Err("TypeError: Right-hand side of 'instanceof' is not callable".to_owned()),
        };
    }
    match rhs {
        JsValue::Class(target_cid) => {
            let JsValue::Instance(inst) = lhs else {
                return Ok(false);
            };
            let mut cur = inst.borrow().class_id;
            while let Some(cid) = cur {
                if cid == *target_cid {
                    return Ok(true);
                }
                cur = vm.classes.get(cid).and_then(|c| c.super_class);
            }
            Ok(false)
        }
        JsValue::Function(target_fid) => Ok(matches!(
            lhs,
            JsValue::Instance(inst) if inst.borrow().ctor_fid == Some(*target_fid)
        )),
        JsValue::ArrayNamespace => Ok(matches!(lhs, JsValue::Array(_))),
        JsValue::MapNamespace => Ok(matches!(lhs, JsValue::Map(_))),
        JsValue::SetNamespace => Ok(matches!(lhs, JsValue::Set(_))),
        JsValue::PromiseNamespace => Ok(matches!(lhs, JsValue::Promise(_))),
        JsValue::ObjectNamespace => Ok(true),
        JsValue::GlobalFn("RegExp") => Ok(matches!(lhs, JsValue::RegExp(_))),
        JsValue::GlobalFn("URL") => Ok(matches!(lhs, JsValue::Url(_))),
        JsValue::GlobalFn("URLSearchParams") => Ok(matches!(lhs, JsValue::UrlSearchParams(_))),
        JsValue::GlobalFn("Event") => Ok(matches!(lhs, JsValue::Event(_))),
        JsValue::GlobalFn(_) => Ok(false),
        _ => Err("TypeError: Right-hand side of 'instanceof' is not callable".to_owned()),
    }
}
