use std::cell::RefCell;
use std::rc::Rc;

use super::vm::{HostContext, JsValue, JsVm, ListenerTarget};
use crate::engine::arena::NodeId;
use crate::engine::dom::NodeKind;
use crate::engine::layout::{collect_select_options, is_non_text_input_type, FormFieldState};
use crate::engine::style::query_selector_dom;

pub fn eval_dom_member(
    vm: &JsVm,
    target: &JsValue,
    prop: &str,
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match *target {
        JsValue::Document => match prop {
            "body" => Ok(Some(
                host.dom.find_first_tag(host.dom.root, "body").map(JsValue::Element).unwrap_or(JsValue::Null),
            )),
            "documentElement" => Ok(Some(
                host.dom.find_first_tag(host.dom.root, "html").map(JsValue::Element).unwrap_or(JsValue::Null),
            )),
            "title" => Ok(Some(JsValue::Str(host.dom.extract_title()))),
            "onclick" | "oninput" | "onchange" | "onsubmit" => Ok(Some(
                vm.prop_listeners
                    .get(&(ListenerTarget::Document, prop[2..].to_owned()))
                    .copied()
                    .map(JsValue::Function)
                    .unwrap_or(JsValue::Null),
            )),
            _ => Ok(None),
        },
        JsValue::Element(nid) => {
            let Some(node) = host.dom.get(nid) else {
                return Ok(Some(JsValue::Null));
            };
            match prop {
                "textContent" | "innerText" => Ok(Some(JsValue::Str(host.dom.collect_text(nid)))),
                "innerHTML" => Ok(Some(JsValue::Str(host.dom.inner_html(nid)))),
                "parentElement" | "parentNode" => {
                    let p = node.parent.filter(|&pid| host.dom.get(pid).is_some_and(|pn| pn.as_element().is_some()));
                    Ok(Some(p.map(JsValue::Element).unwrap_or(JsValue::Null)))
                }
                "firstElementChild" => {
                    let mut c = node.first_child;
                    while let Some(cid) = c {
                        if host.dom.node(cid).as_element().is_some() {
                            return Ok(Some(JsValue::Element(cid)));
                        }
                        c = host.dom.node(cid).next_sibling;
                    }
                    Ok(Some(JsValue::Null))
                }
                "lastElementChild" => {
                    let mut c = node.last_child;
                    while let Some(cid) = c {
                        if host.dom.node(cid).as_element().is_some() {
                            return Ok(Some(JsValue::Element(cid)));
                        }
                        c = host.dom.node(cid).prev_sibling;
                    }
                    Ok(Some(JsValue::Null))
                }
                "nextElementSibling" => Ok(Some(host.dom.next_element_sibling(nid).map(JsValue::Element).unwrap_or(JsValue::Null))),
                "previousElementSibling" => Ok(Some(host.dom.prev_element_sibling(nid).map(JsValue::Element).unwrap_or(JsValue::Null))),
                "children" | "childNodes" => {
                    let mut vec = Vec::new();
                    let mut c = node.first_child;
                    while let Some(cid) = c {
                        if prop == "childNodes" || host.dom.node(cid).as_element().is_some() {
                            vec.push(JsValue::Element(cid));
                        }
                        c = host.dom.node(cid).next_sibling;
                    }
                    Ok(Some(JsValue::Array(Rc::new(RefCell::new(vec)))))
                }
                "style" => Ok(Some(JsValue::StyleRef(nid))),
                "classList" => Ok(Some(JsValue::ClassListRef(nid))),
                "dataset" => Ok(Some(JsValue::DatasetRef(nid))),
                "checked" => Ok(Some(JsValue::Bool(host.checked_nodes.contains(&nid)))),
                "value" => {
                    if let Some(st) = host.form_values.get(&nid) {
                        return Ok(Some(JsValue::Str(st.value.clone())));
                    }
                    if let Some(el) = node.as_element() {
                        if el.tag == "select" {
                            let (opts, init_idx) = collect_select_options(host.dom, nid);
                            let idx = host.select_values.get(&nid).copied().unwrap_or(init_idx);
                            let val = opts.get(idx).map(|(v, _)| v.clone()).unwrap_or_default();
                            return Ok(Some(JsValue::Str(val)));
                        }
                        return Ok(Some(JsValue::Str(el.attr("value").unwrap_or("").to_owned())));
                    }
                    Ok(Some(JsValue::Str(String::new())))
                }
                "disabled" => Ok(Some(JsValue::Bool(node.as_element().is_some_and(|el| el.attr("disabled").is_some())))),
                "id" => Ok(Some(JsValue::Str(node.as_element().and_then(|el| el.id.clone()).unwrap_or_default()))),
                "className" => Ok(Some(JsValue::Str(node.as_element().map(|el| el.classes.join(" ")).unwrap_or_default()))),
                "tagName" | "nodeName" => Ok(Some(JsValue::Str(match &node.kind {
                    NodeKind::Element(el) => el.tag.to_ascii_uppercase(),
                    NodeKind::Text(_) => "#TEXT".to_owned(),
                    NodeKind::Document => "#DOCUMENT".to_owned(),
                    NodeKind::Comment(_) => "#COMMENT".to_owned(),
                }))),
                "href" | "src" | "type" | "name" | "placeholder" => Ok(Some(JsValue::Str(
                    node.as_element().and_then(|el| el.attr(prop)).unwrap_or("").to_owned(),
                ))),
                "onclick" | "oninput" | "onchange" | "onsubmit" => Ok(Some(
                    vm.prop_listeners
                        .get(&(ListenerTarget::Element(nid), prop[2..].to_owned()))
                        .copied()
                        .map(JsValue::Function)
                        .unwrap_or(JsValue::Null),
                )),
                _ => Ok(None),
            }
        }
        JsValue::StyleRef(nid) => {
            let Some(el) = host.dom.get(nid).and_then(|n| n.as_element()) else {
                return Ok(Some(JsValue::Str(String::new())));
            };
            if prop == "cssText" {
                return Ok(Some(JsValue::Str(el.inline_style().unwrap_or("").to_owned())));
            }
            Ok(Some(JsValue::Str(el.get_style_prop(&camel_to_kebab(prop)))))
        }
        JsValue::ClassListRef(nid) if prop == "length" => {
            let n = host.dom.get(nid).and_then(|n| n.as_element()).map(|el| el.classes.len()).unwrap_or(0);
            Ok(Some(JsValue::Number(n as f64)))
        }
        JsValue::DatasetRef(nid) => {
            let attr_name = format!("data-{}", camel_to_kebab(prop));
            let val = host
                .dom
                .get(nid)
                .and_then(|n| n.as_element())
                .and_then(|el| el.attr(&attr_name))
                .map(|s| JsValue::Str(s.to_owned()))
                .unwrap_or(JsValue::Undefined);
            Ok(Some(val))
        }
        _ => Ok(None),
    }
}

pub fn set_dom_member(
    vm: &mut JsVm,
    target: &JsValue,
    prop: &str,
    val: JsValue,
    host: &mut HostContext<'_>,
) -> Result<bool, String> {
    match *target {
        JsValue::Document => match prop {
            "title" => {
                let s = val.to_js_string();
                if let Some(tid) = host.dom.find_first_tag(host.dom.root, "title") {
                    host.dom.set_text_content(tid, s);
                } else {
                    let parent = host
                        .dom
                        .find_first_tag(host.dom.root, "head")
                        .or_else(|| host.dom.find_first_tag(host.dom.root, "html"))
                        .unwrap_or(host.dom.root);
                    let tid = host.dom.create_element("title".into(), Vec::new());
                    host.dom.set_text_content(tid, s);
                    host.dom.append_child_checked(parent, tid);
                }
                host.dom_mutated = true;
                Ok(true)
            }
            "onclick" | "oninput" | "onchange" | "onsubmit" => {
                bind_prop_listener(vm, ListenerTarget::Document, &prop[2..], &val);
                Ok(true)
            }
            _ => Ok(false),
        },
        JsValue::Element(nid) => {
            if nid.0 >= host.dom.node_count() {
                return Ok(true);
            }
            match prop {
                "textContent" | "innerText" => {
                    host.dom.set_text_content(nid, val.to_js_string());
                    host.dom_mutated = true;
                    Ok(true)
                }
                "innerHTML" => {
                    host.dom.set_inner_html(nid, &val.to_js_string());
                    sync_controls_under(host, nid);
                    host.dom_mutated = true;
                    Ok(true)
                }
                "value" => {
                    set_element_value(host, nid, val.to_js_string());
                    host.dom_mutated = true;
                    Ok(true)
                }
                "checked" => {
                    set_element_checked(host, nid, val.is_truthy());
                    host.dom_mutated = true;
                    Ok(true)
                }
                "disabled" => {
                    if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
                        if val.is_truthy() {
                            el.set_attr("disabled", String::new());
                        } else {
                            el.remove_attr("disabled");
                        }
                        host.dom_mutated = true;
                    }
                    Ok(true)
                }
                "id" | "href" | "src" | "type" | "name" | "placeholder" => {
                    if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
                        el.set_attr(prop, val.to_js_string());
                        host.dom_mutated = true;
                    }
                    Ok(true)
                }
                "className" => {
                    if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
                        el.set_attr("class", val.to_js_string());
                        host.dom_mutated = true;
                    }
                    Ok(true)
                }
                "onclick" | "oninput" | "onchange" | "onsubmit" => {
                    bind_prop_listener(vm, ListenerTarget::Element(nid), &prop[2..], &val);
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
        JsValue::StyleRef(nid) => {
            if let Some(el_mut) = host.dom.get_mut_element_safe(nid) {
                if prop == "cssText" {
                    el_mut.set_attr("style", val.to_js_string());
                } else {
                    el_mut.set_style_prop(&camel_to_kebab(prop), &val.to_js_string());
                }
                host.dom_mutated = true;
            }
            Ok(true)
        }
        JsValue::DatasetRef(nid) => {
            if let Some(el) = host.dom.get_mut_element_safe(nid) {
                el.set_attr(&format!("data-{}", camel_to_kebab(prop)), val.to_js_string());
                host.dom_mutated = true;
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub fn call_dom_method(
    vm: &mut JsVm,
    receiver: &JsValue,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    match *receiver {
        JsValue::Document => call_document_method(vm, method, args, host),
        JsValue::Element(nid) => call_element_method(vm, nid, method, args, host),
        JsValue::StyleRef(nid) => call_style_method(nid, method, args, host),
        JsValue::ClassListRef(nid) => call_class_list_method(nid, method, args, host),
        _ => Ok(None),
    }
}

fn query_dom_value(host: &mut HostContext<'_>, root: NodeId, sel: &str, first_only: bool) -> JsValue {
    let hits = query_selector_dom(host.dom, root, sel, first_only, host.checked_nodes, *host.focused_node);
    if first_only {
        hits.first().copied().map(JsValue::Element).unwrap_or(JsValue::Null)
    } else {
        JsValue::Array(Rc::new(RefCell::new(hits.into_iter().map(JsValue::Element).collect())))
    }
}

fn call_document_method(
    vm: &mut JsVm,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    let arg0 = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "getElementById" => Ok(Some(host.dom.find_by_id(&arg0).map(JsValue::Element).unwrap_or(JsValue::Null))),
        "querySelector" => Ok(Some(query_dom_value(host, host.dom.root, &arg0, true))),
        "querySelectorAll" => Ok(Some(query_dom_value(host, host.dom.root, &arg0, false))),
        "getElementsByClassName" => Ok(Some(query_dom_value(host, host.dom.root, &format!(".{}", arg0.trim()), false))),
        "getElementsByTagName" => Ok(Some(query_dom_value(host, host.dom.root, arg0.trim(), false))),
        "createElement" => {
            let tag = arg0.trim().to_ascii_lowercase();
            let nid = host.dom.create_element(tag.clone(), Vec::new());
            if tag == "input" || tag == "textarea" {
                host.form_values.insert(
                    nid,
                    FormFieldState {
                        value: String::new(),
                        cursor: 0,
                        is_textarea: tag == "textarea",
                        is_password: false,
                        placeholder: String::new(),
                    },
                );
            }
            Ok(Some(JsValue::Element(nid)))
        }
        "createTextNode" => Ok(Some(JsValue::Element(host.dom.create_text(arg0)))),
        "addEventListener" => {
            if let Some(JsValue::Function(fid)) = args.get(1) {
                vm.listeners.entry((ListenerTarget::Document, arg0)).or_default().push(*fid);
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

fn call_element_method(
    vm: &mut JsVm,
    nid: NodeId,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    if nid.0 >= host.dom.node_count() {
        return Ok(Some(JsValue::Undefined));
    }
    let arg0 = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "getAttribute" => Ok(Some(
            host.dom.node(nid).as_element().and_then(|el| el.attr(&arg0)).map(|s| JsValue::Str(s.to_owned())).unwrap_or(JsValue::Null),
        )),
        "setAttribute" => {
            let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
                el.set_attr(&arg0, val.clone());
            }
            if arg0.eq_ignore_ascii_case("value") {
                set_element_value(host, nid, val);
            } else if arg0.eq_ignore_ascii_case("checked") {
                set_element_checked(host, nid, true);
            }
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "removeAttribute" => {
            if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
                el.remove_attr(&arg0);
            }
            if arg0.eq_ignore_ascii_case("checked") {
                host.checked_nodes.remove(&nid);
            }
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "hasAttribute" => Ok(Some(JsValue::Bool(
            host.dom.node(nid).as_element().is_some_and(|el| el.attr(&arg0).is_some()),
        ))),
        "appendChild" => {
            if let Some(JsValue::Element(child_id)) = args.first() {
                if !host.dom.append_child_checked(nid, *child_id) {
                    return Err("HierarchyRequestError: Cannot append ancestor or invalid node".to_owned());
                }
                sync_controls_under(host, *child_id);
                host.dom_mutated = true;
                return Ok(Some(JsValue::Element(*child_id)));
            }
            Ok(Some(JsValue::Null))
        }
        "removeChild" => {
            if let Some(JsValue::Element(child_id)) = args.first() {
                if host.dom.remove_child(nid, *child_id) {
                    host.dom_mutated = true;
                    return Ok(Some(JsValue::Element(*child_id)));
                }
            }
            Ok(Some(JsValue::Null))
        }
        "remove" => {
            if host.dom.detach_node(nid) {
                host.dom_mutated = true;
            }
            Ok(Some(JsValue::Undefined))
        }
        "replaceChildren" => {
            host.dom.clear_children(nid);
            for arg in args {
                let cid = match arg {
                    JsValue::Element(c) => *c,
                    other => host.dom.create_text(other.to_js_string()),
                };
                host.dom.append_child_checked(nid, cid);
            }
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "querySelector" => Ok(Some(query_dom_value(host, nid, &arg0, true))),
        "querySelectorAll" => Ok(Some(query_dom_value(host, nid, &arg0, false))),
        "focus" => {
            *host.focused_node = Some(nid);
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "blur" => {
            if *host.focused_node == Some(nid) {
                *host.focused_node = None;
                host.dom_mutated = true;
            }
            Ok(Some(JsValue::Undefined))
        }
        "addEventListener" => {
            if let Some(JsValue::Function(fid)) = args.get(1) {
                vm.listeners.entry((ListenerTarget::Element(nid), arg0)).or_default().push(*fid);
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

fn call_style_method(
    nid: NodeId,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    let prop = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "getPropertyValue" => {
            let v = host.dom.get(nid).and_then(|n| n.as_element()).map(|el| el.get_style_prop(&camel_to_kebab(&prop))).unwrap_or_default();
            Ok(Some(JsValue::Str(v)))
        }
        "setProperty" => {
            let val = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            if let Some(el) = host.dom.get_mut_element_safe(nid) {
                el.set_style_prop(&camel_to_kebab(&prop), &val);
                host.dom_mutated = true;
            }
            Ok(Some(JsValue::Undefined))
        }
        "removeProperty" => {
            if let Some(el) = host.dom.get_mut_element_safe(nid) {
                el.set_style_prop(&camel_to_kebab(&prop), "");
                host.dom_mutated = true;
            }
            Ok(Some(JsValue::Undefined))
        }
        _ => Ok(None),
    }
}

fn call_class_list_method(
    nid: NodeId,
    method: &str,
    args: &[JsValue],
    host: &mut HostContext<'_>,
) -> Result<Option<JsValue>, String> {
    let Some(el) = host.dom.get_mut_element_safe(nid) else {
        return Ok(Some(JsValue::Undefined));
    };
    match method {
        "add" => {
            for a in args {
                let s = a.to_js_string();
                let ct = s.trim();
                if !ct.is_empty() && !el.classes.iter().any(|x| x == ct) {
                    el.classes.push(ct.to_owned());
                }
            }
            el.sync_class_attr();
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "remove" => {
            for a in args {
                let s = a.to_js_string();
                el.classes.retain(|x| x != s.trim());
            }
            el.sync_class_attr();
            host.dom_mutated = true;
            Ok(Some(JsValue::Undefined))
        }
        "toggle" => {
            let cls = args.first().map(JsValue::to_js_string).unwrap_or_default();
            let ct = cls.trim();
            if ct.is_empty() {
                return Ok(Some(JsValue::Bool(false)));
            }
            let exists = el.classes.iter().any(|x| x == ct);
            let should_have = args.get(1).map(JsValue::is_truthy).unwrap_or(!exists);
            if should_have && !exists {
                el.classes.push(ct.to_owned());
            } else if !should_have && exists {
                el.classes.retain(|x| x != ct);
            }
            el.sync_class_attr();
            host.dom_mutated = true;
            Ok(Some(JsValue::Bool(should_have)))
        }
        "contains" => {
            let cls = args.first().map(JsValue::to_js_string).unwrap_or_default();
            Ok(Some(JsValue::Bool(el.has_class(cls.trim()))))
        }
        _ => Ok(None),
    }
}

impl crate::engine::dom::DomTree {
    #[inline]
    pub(crate) fn get_mut_element_safe(&mut self, nid: NodeId) -> Option<&mut crate::engine::dom::ElementData> {
        if nid.0 < self.node_count() {
            self.node_mut(nid).as_element_mut()
        } else {
            None
        }
    }
}

fn bind_prop_listener(vm: &mut JsVm, target: ListenerTarget, ev: &str, val: &JsValue) {
    if let JsValue::Function(fid) = val {
        vm.prop_listeners.insert((target, ev.to_owned()), *fid);
    } else {
        vm.prop_listeners.remove(&(target, ev.to_owned()));
    }
}

fn set_element_value(host: &mut HostContext<'_>, nid: NodeId, value: String) {
    let Some((tag, ty, placeholder)) = host.dom.node(nid).as_element().map(|el| {
        (
            el.tag.clone(),
            el.attr("type").unwrap_or("text").to_owned(),
            el.attr("placeholder").unwrap_or("").to_owned(),
        )
    }) else {
        return;
    };
    if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
        el.set_attr("value", value.clone());
    }
    if tag == "select" {
        let (opts, _) = collect_select_options(host.dom, nid);
        if let Some(pos) = opts.iter().position(|(v, l)| v == &value || l == &value) {
            host.select_values.insert(nid, pos);
        }
    } else if tag == "textarea" || (tag == "input" && !is_non_text_input_type(&ty)) {
        let cursor = value.chars().count();
        host.form_values.insert(
            nid,
            FormFieldState {
                value,
                cursor,
                is_textarea: tag == "textarea",
                is_password: ty.eq_ignore_ascii_case("password"),
                placeholder,
            },
        );
    }
}

fn set_element_checked(host: &mut HostContext<'_>, nid: NodeId, checked: bool) {
    if checked {
        host.checked_nodes.insert(nid);
        if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
            el.set_attr("checked", String::new());
        }
    } else {
        host.checked_nodes.remove(&nid);
        if let Some(el) = host.dom.node_mut(nid).as_element_mut() {
            el.remove_attr("checked");
        }
    }
}

fn sync_controls_under(host: &mut HostContext<'_>, root: NodeId) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let Some(el) = host.dom.node(id).as_element() {
            let tag = el.tag.clone();
            let ty = el.attr("type").unwrap_or("text").to_owned();
            let val = el.attr("value").unwrap_or("").to_owned();
            let placeholder = el.attr("placeholder").unwrap_or("").to_owned();
            let is_checked = el.attr("checked").is_some();
            if tag == "textarea" {
                let text = host.dom.collect_text(id);
                let cursor = text.chars().count();
                host.form_values.entry(id).or_insert(FormFieldState {
                    value: text,
                    cursor,
                    is_textarea: true,
                    is_password: false,
                    placeholder,
                });
            } else if tag == "input" {
                if (ty.eq_ignore_ascii_case("checkbox") || ty.eq_ignore_ascii_case("radio")) && is_checked {
                    host.checked_nodes.insert(id);
                } else if !is_non_text_input_type(&ty) {
                    let cursor = val.chars().count();
                    host.form_values.entry(id).or_insert(FormFieldState {
                        value: val,
                        cursor,
                        is_textarea: false,
                        is_password: ty.eq_ignore_ascii_case("password"),
                        placeholder,
                    });
                }
            } else if tag == "select" {
                let (opts, init_idx) = collect_select_options(host.dom, id);
                if !opts.is_empty() {
                    host.select_values.entry(id).or_insert(init_idx);
                }
            }
        }
        let mut c = host.dom.node(id).last_child;
        while let Some(cid) = c {
            stack.push(cid);
            c = host.dom.node(cid).prev_sibling;
        }
    }
}

pub fn camel_to_kebab(s: &str) -> String {
    if s == "cssFloat" {
        return "float".to_owned();
    }
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}
