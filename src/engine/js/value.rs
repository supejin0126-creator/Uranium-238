use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::ast::Stmt;
use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;
use crate::engine::layout::FormFieldState;
use crate::engine::ConsoleEntry;

pub const MAX_JS_STEPS: usize = 100_000;
pub const MAX_JS_CALL_DEPTH: usize = 64;
pub const MAX_JS_STRING_BYTES: usize = 1_048_576;
pub const MAX_JS_ARRAY_LEN: usize = 65_536;
pub const MAX_JS_CONSOLE_LOGS: usize = 512;

pub type EnvRef = Rc<RefCell<HashMap<String, JsValue>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListenerTarget {
    Document,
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
    pub body: Vec<Stmt>,
    pub captured_env: Vec<EnvRef>,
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
    GlobalFn(&'static str),
    Document,
    Element(NodeId),
    StyleRef(NodeId),
    ClassListRef(NodeId),
    DatasetRef(NodeId),
    StorageRef(bool), // true = localStorage, false = sessionStorage
    Console,
    Math,
    Json,
    Event(Rc<RefCell<JsEventObj>>),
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
                    if *n > 0.0 { "Infinity".to_owned() } else { "-Infinity".to_owned() }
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
            Self::Object(_) => "[object Object]".to_owned(),
            Self::Function(_) | Self::GlobalFn(_) => "function() { [code] }".to_owned(),
            Self::Document => "[object HTMLDocument]".to_owned(),
            Self::Element(_) => "[object HTMLElement]".to_owned(),
            Self::StyleRef(_) => "[object CSSStyleDeclaration]".to_owned(),
            Self::ClassListRef(_) => "[object DOMTokenList]".to_owned(),
            Self::DatasetRef(_) => "[object DOMStringMap]".to_owned(),
            Self::StorageRef(_) => "[object Storage]".to_owned(),
            Self::Console => "[object Console]".to_owned(),
            Self::Math => "[object Math]".to_owned(),
            Self::Json => "[object JSON]".to_owned(),
            Self::Event(_) => "[object Event]".to_owned(),
        }
    }

    pub fn typeof_str(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Null => "object",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::Str(_) => "string",
            Self::Function(_) | Self::GlobalFn(_) => "function",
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
            (Self::Document, Self::Document) => true,
            (Self::Function(a), Self::Function(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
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
}
