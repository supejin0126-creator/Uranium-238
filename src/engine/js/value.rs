use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::ast::{BinOp, Expr, Stmt};
use super::fetch_api::JsResponseObj;
use super::regex_lit::JsRegExpObj;
use super::web_apis::JsUrlObj;
use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;
use crate::engine::layout::{FormFieldState, LayoutBox};
use crate::engine::style::ComputedStyle;
use crate::engine::ConsoleEntry;

pub const MAX_JS_STEPS: usize = 100_000;
pub const MAX_JS_CALL_DEPTH: usize = 64;
pub const MAX_JS_STRING_BYTES: usize = 1_048_576;
pub const MAX_JS_ARRAY_LEN: usize = 65_536;
pub const MAX_JS_CONSOLE_LOGS: usize = 512;
pub const MAX_MICROTASKS_PER_TURN: usize = 4_096;
pub const MAX_TIMERS_PER_TICK: usize = 64;
pub const MAX_ACTIVE_TIMERS: usize = 4_096;
pub const MAX_RAF_QUEUE: usize = 4_096;
pub const MAX_PENDING_FETCHES: usize = 64;
pub const RAF_FRAME_MS: u64 = 16;

pub type EnvRef = Rc<RefCell<HashMap<String, JsValue>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListenerTarget {
    Document,
    Window,
    Element(NodeId),
}

#[derive(Debug, Clone)]
pub struct JsEventObj {
    pub event_type: String,
    pub target: Option<NodeId>,
    pub current_target: ListenerTarget,
    pub default_prevented: bool,
    pub propagation_stopped: bool,
}

#[derive(Debug, Clone)]
pub struct JsFunc {
    pub params: Vec<String>,
    pub rest_param: Option<String>,
    pub body: Vec<Stmt>,
    pub captured_env: Vec<EnvRef>,
    pub is_async: bool,
    pub super_class: Option<usize>,
    pub bound_this: Option<JsValue>,
}

#[derive(Debug, Clone)]
pub struct JsClass {
    pub name: String,
    pub super_class: Option<usize>,
    pub constructor_fid: Option<usize>,
    pub methods: Vec<(String, usize)>,
    pub getters: Vec<(String, usize)>,
    pub setters: Vec<(String, usize)>,
    pub static_methods: Vec<(String, usize)>,
    pub static_getters: Vec<(String, usize)>,
    pub static_setters: Vec<(String, usize)>,
    pub static_fields: Vec<(String, JsValue)>,
    pub instance_fields: Vec<(String, Option<Expr>)>,
    pub captured_env: Vec<EnvRef>,
}

#[derive(Debug, Clone)]
pub struct JsInstance {
    pub class_id: Option<usize>,
    pub ctor_fid: Option<usize>,
    pub fields: Vec<(String, JsValue)>,
}

#[derive(Debug, Clone)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Rc<RefCell<Vec<JsValue>>>),
    Object(Rc<RefCell<Vec<(String, JsValue)>>>),
    Function(usize),
    Class(usize),
    Instance(Rc<RefCell<JsInstance>>),
    Map(Rc<RefCell<Vec<(JsValue, JsValue)>>>),
    Set(Rc<RefCell<Vec<JsValue>>>),
    MapNamespace,
    SetNamespace,
    GlobalFn(&'static str),
    Document,
    Window,
    Element(NodeId),
    StyleRef(NodeId),
    ClassListRef(NodeId),
    DatasetRef(NodeId),
    StorageRef(bool), // true = localStorage, false = sessionStorage
    Console,
    Math,
    Json,
    Performance,
    Date,
    PromiseNamespace,
    ArrayNamespace,
    ObjectNamespace,
    Event(Rc<RefCell<JsEventObj>>),
    Promise(usize),
    PromiseResolver(usize, bool),
    Response(Rc<RefCell<JsResponseObj>>),
    Headers(Rc<RefCell<Vec<(String, String)>>>),
    RegExp(Rc<RefCell<JsRegExpObj>>),
    Url(Rc<RefCell<JsUrlObj>>),
    UrlSearchParams(Rc<RefCell<Vec<(String, String)>>>),
}

impl JsValue {
    #[inline]
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            _ => true,
        }
    }

    #[inline]
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    pub fn to_number(&self) -> f64 {
        match self {
            Self::Undefined => f64::NAN,
            Self::Null | Self::Bool(false) => 0.0,
            Self::Bool(true) => 1.0,
            Self::Number(n) => *n,
            Self::Str(s) => {
                let t = s.trim();
                if t.is_empty() {
                    0.0
                } else {
                    t.parse::<f64>().unwrap_or(f64::NAN)
                }
            }
            _ => f64::NAN,
        }
    }

    pub fn to_js_string(&self) -> String {
        let mut seen = Vec::new();
        self.to_js_string_inner(&mut seen)
    }

    fn to_js_string_inner(&self, seen: &mut Vec<usize>) -> String {
        match self {
            Self::Undefined => "undefined".to_owned(),
            Self::Null => "null".to_owned(),
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => {
                if n.is_nan() {
                    "NaN".to_owned()
                } else if n.is_infinite() {
                    if *n > 0.0 {
                        "Infinity".to_owned()
                    } else {
                        "-Infinity".to_owned()
                    }
                } else if *n == 0.0 {
                    "0".to_owned()
                } else if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{:.0}", n)
                } else {
                    n.to_string()
                }
            }
            Self::Str(s) => s.clone(),
            Self::Array(arr) => {
                let ptr = Rc::as_ptr(arr) as usize;
                if seen.contains(&ptr) || seen.len() >= MAX_JS_CALL_DEPTH {
                    return String::new();
                }
                seen.push(ptr);
                let mut out = String::new();
                for (i, v) in arr.borrow().iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if !v.is_nullish() {
                        let part = v.to_js_string_inner(seen);
                        if out.len().saturating_add(part.len()) > MAX_JS_STRING_BYTES {
                            break;
                        }
                        out.push_str(&part);
                    }
                }
                seen.pop();
                out
            }
            Self::Object(_) | Self::Instance(_) => "[object Object]".to_owned(),
            Self::Map(_) => "[object Map]".to_owned(),
            Self::Set(_) => "[object Set]".to_owned(),
            Self::Function(_)
            | Self::Class(_)
            | Self::GlobalFn(_)
            | Self::PromiseResolver(_, _)
            | Self::PromiseNamespace
            | Self::ArrayNamespace
            | Self::ObjectNamespace
            | Self::MapNamespace
            | Self::SetNamespace
            | Self::Date => "function() { [code] }".to_owned(),
            Self::Document => "[object HTMLDocument]".to_owned(),
            Self::Window => "[object Window]".to_owned(),
            Self::Element(_) => "[object HTMLElement]".to_owned(),
            Self::StyleRef(_) => "[object CSSStyleDeclaration]".to_owned(),
            Self::ClassListRef(_) => "[object DOMTokenList]".to_owned(),
            Self::DatasetRef(_) => "[object DOMStringMap]".to_owned(),
            Self::StorageRef(_) => "[object Storage]".to_owned(),
            Self::Console => "[object Console]".to_owned(),
            Self::Math => "[object Math]".to_owned(),
            Self::Json => "[object JSON]".to_owned(),
            Self::Performance => "[object Performance]".to_owned(),
            Self::Event(_) => "[object Event]".to_owned(),
            Self::Promise(_) => "[object Promise]".to_owned(),
            Self::Response(_) => "[object Response]".to_owned(),
            Self::Headers(_) => "[object Headers]".to_owned(),
            Self::RegExp(r) => {
                let r = r.borrow();
                format!("/{}/{}", r.pattern, r.flags)
            }
            Self::Url(_) => "[object URL]".to_owned(),
            Self::UrlSearchParams(_) => "[object URLSearchParams]".to_owned(),
        }
    }

    pub fn typeof_str(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Null => "object",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::Str(_) => "string",
            Self::Function(_)
            | Self::Class(_)
            | Self::GlobalFn(_)
            | Self::PromiseResolver(_, _)
            | Self::PromiseNamespace
            | Self::ArrayNamespace
            | Self::ObjectNamespace
            | Self::MapNamespace
            | Self::SetNamespace
            | Self::Date => "function",
            _ => "object",
        }
    }

    pub fn strict_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::Element(a), Self::Element(b)) => a == b,
            (Self::Document, Self::Document) | (Self::Window, Self::Window) => true,
            (Self::Function(a), Self::Function(b)) => a == b,
            (Self::Class(a), Self::Class(b)) => a == b,
            (Self::MapNamespace, Self::MapNamespace)
            | (Self::SetNamespace, Self::SetNamespace)
            | (Self::ArrayNamespace, Self::ArrayNamespace)
            | (Self::ObjectNamespace, Self::ObjectNamespace)
            | (Self::PromiseNamespace, Self::PromiseNamespace) => true,
            (Self::Promise(a), Self::Promise(b)) => a == b,
            (Self::PromiseResolver(a1, b1), Self::PromiseResolver(a2, b2)) => a1 == a2 && b1 == b2,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Instance(a), Self::Instance(b)) => Rc::ptr_eq(a, b),
            (Self::Map(a), Self::Map(b)) => Rc::ptr_eq(a, b),
            (Self::Set(a), Self::Set(b)) => Rc::ptr_eq(a, b),
            (Self::Response(a), Self::Response(b)) => Rc::ptr_eq(a, b),
            (Self::Headers(a), Self::Headers(b)) => Rc::ptr_eq(a, b),
            (Self::RegExp(a), Self::RegExp(b)) => Rc::ptr_eq(a, b),
            (Self::Url(a), Self::Url(b)) => Rc::ptr_eq(a, b),
            (Self::UrlSearchParams(a), Self::UrlSearchParams(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    pub fn loose_eq(&self, other: &Self) -> bool {
        if self.strict_eq(other) {
            return true;
        }
        match (self, other) {
            (Self::Null, Self::Undefined) | (Self::Undefined, Self::Null) => true,
            (Self::Number(a), Self::Str(_)) => *a == other.to_number(),
            (Self::Str(_), Self::Number(b)) => self.to_number() == *b,
            (Self::Bool(_), _) => Self::Number(self.to_number()).loose_eq(other),
            (_, Self::Bool(_)) => self.loose_eq(&Self::Number(other.to_number())),
            _ => false,
        }
    }
}

pub struct HostContext<'a> {
    pub dom: &'a mut DomTree,
    pub form_values: &'a mut HashMap<NodeId, FormFieldState>,
    pub checked_nodes: &'a mut HashSet<NodeId>,
    pub select_values: &'a mut HashMap<NodeId, usize>,
    pub focused_node: &'a mut Option<NodeId>,
    pub local_storage: &'a mut HashMap<String, String>,
    pub session_storage: &'a mut HashMap<String, String>,
    pub storage_dirty: &'a mut bool,
    pub console_logs: &'a mut Vec<ConsoleEntry>,
    pub dom_mutated: bool,
    pub dirty_nodes: Vec<NodeId>,
    pub dirty_full: bool,
    pub force_layout: bool,
    pub layout_root: Option<&'a LayoutBox>,
    pub styles: Option<&'a [ComputedStyle]>,
    pub scroll_offsets: Option<&'a HashMap<NodeId, f32>>,
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub page_scroll_y: f32,
    pub pending_scroll_y: Option<f32>,
    pub document_url: &'a str,
}

impl<'a> HostContext<'a> {
    #[inline]
    pub fn mark_node_dirty(&mut self, nid: NodeId, needs_layout: bool) {
        self.dom_mutated = true;
        if needs_layout {
            self.force_layout = true;
        }
        if self.dirty_full {
            return;
        }
        if self.dirty_nodes.len() >= 64 {
            self.dirty_full = true;
            self.dirty_nodes.clear();
        } else if !self.dirty_nodes.contains(&nid) {
            self.dirty_nodes.push(nid);
        }
    }

    #[inline]
    pub fn mark_full_dirty(&mut self) {
        self.dom_mutated = true;
        self.dirty_full = true;
        self.force_layout = true;
        self.dirty_nodes.clear();
    }
}

pub fn add_js_values(l: &JsValue, r: &JsValue) -> Result<JsValue, String> {
    if matches!(l, JsValue::Str(_)) || matches!(r, JsValue::Str(_)) {
        let mut s = l.to_js_string();
        let rs = r.to_js_string();
        if s.len() + rs.len() > MAX_JS_STRING_BYTES {
            return Err("RangeError: Maximum JS string length exceeded".to_owned());
        }
        s.push_str(&rs);
        Ok(JsValue::Str(s))
    } else {
        Ok(JsValue::Number(l.to_number() + r.to_number()))
    }
}

pub fn eval_binary_eager(op: BinOp, l: &JsValue, r: &JsValue) -> Result<JsValue, String> {
    Ok(match op {
        BinOp::Add => add_js_values(l, r)?,
        BinOp::Sub => JsValue::Number(l.to_number() - r.to_number()),
        BinOp::Mul => JsValue::Number(l.to_number() * r.to_number()),
        BinOp::Div => JsValue::Number(l.to_number() / r.to_number()),
        BinOp::Rem => JsValue::Number(l.to_number() % r.to_number()),
        BinOp::Pow => JsValue::Number(l.to_number().powf(r.to_number())),
        BinOp::BitAnd => JsValue::Number((js_to_i32(l.to_number()) & js_to_i32(r.to_number())) as f64),
        BinOp::BitOr => JsValue::Number((js_to_i32(l.to_number()) | js_to_i32(r.to_number())) as f64),
        BinOp::BitXor => JsValue::Number((js_to_i32(l.to_number()) ^ js_to_i32(r.to_number())) as f64),
        BinOp::Shl => {
            let s = js_to_u32(r.to_number()) & 0x1f;
            JsValue::Number(js_to_i32(l.to_number()).wrapping_shl(s) as f64)
        }
        BinOp::Shr => {
            let s = js_to_u32(r.to_number()) & 0x1f;
            JsValue::Number(js_to_i32(l.to_number()).wrapping_shr(s) as f64)
        }
        BinOp::UShr => {
            let s = js_to_u32(r.to_number()) & 0x1f;
            JsValue::Number(js_to_u32(l.to_number()).wrapping_shr(s) as f64)
        }
        BinOp::Eq => JsValue::Bool(l.loose_eq(r)),
        BinOp::StrictEq => JsValue::Bool(l.strict_eq(r)),
        BinOp::Ne => JsValue::Bool(!l.loose_eq(r)),
        BinOp::StrictNe => JsValue::Bool(!l.strict_eq(r)),
        BinOp::Lt => JsValue::Bool(cmp_lt(l, r)),
        BinOp::Le => JsValue::Bool(cmp_le(l, r)),
        BinOp::Gt => JsValue::Bool(cmp_lt(r, l)),
        BinOp::Ge => JsValue::Bool(cmp_le(r, l)),
        BinOp::In => {
            let k = l.to_js_string();
            let has = match r {
                JsValue::Object(m) => m.borrow().iter().any(|(ek, _)| ek == &k),
                JsValue::Array(a) => k.parse::<usize>().is_ok_and(|i| i < a.borrow().len()),
                _ => false,
            };
            JsValue::Bool(has)
        }
        BinOp::Instanceof => JsValue::Bool(false),
        BinOp::And | BinOp::Or | BinOp::Nullish => unreachable!(),
    })
}

fn cmp_lt(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(sa), JsValue::Str(sb)) => sa < sb,
        _ => a.to_number() < b.to_number(),
    }
}

fn cmp_le(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(sa), JsValue::Str(sb)) => sa <= sb,
        _ => a.to_number() <= b.to_number(),
    }
}

#[inline]
pub fn js_to_i32(n: f64) -> i32 {
    js_to_u32(n) as i32
}

#[inline]
pub fn js_to_u32(n: f64) -> u32 {
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    let two32 = 4294967296.0_f64;
    let t = n.trunc().rem_euclid(two32);
    t as u32
}
