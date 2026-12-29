//! Built-in globals, property dispatch and constructor functions for the
//! MiniDesignOS JavaScript runtime.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::arrays;
use super::dom_api::Listener;
use super::dom_methods::{js_add_event_listener, js_remove_event_listener};
use super::interp::JsRuntime;
use super::json;
use super::strings;
use super::value::*;
use super::JsError;
use crate::net::http::parse_url;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Array,
    Plain,
    Node,
    NodeList,
    Style,
    ClassList,
    Console,
    Math,
    Json,
    Window,
    Document,
    Location,
    Event,
    Error,
}

pub(crate) fn class_of(kind: &ObjKind) -> Class {
    match kind {
        ObjKind::Array(_) => Class::Array,
        ObjKind::Plain => Class::Plain,
        ObjKind::Node(_) => Class::Node,
        ObjKind::NodeList(_) => Class::NodeList,
        ObjKind::Style(_) => Class::Style,
        ObjKind::ClassList(_) => Class::ClassList,
        ObjKind::Console => Class::Console,
        ObjKind::Math => Class::Math,
        ObjKind::Json => Class::Json,
        ObjKind::Window => Class::Window,
        ObjKind::Document => Class::Document,
        ObjKind::Location => Class::Location,
        ObjKind::Event(_) => Class::Event,
        ObjKind::Error(_) => Class::Error,
    }
}

pub(crate) fn parse_index(name: &str) -> Option<usize> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if name.len() > 1 && name.starts_with('0') {
        return None;
    }
    name.parse::<usize>().ok()
}

// ---------------------------------------------------------------------------
// Global installation
// ---------------------------------------------------------------------------

pub(crate) fn install_globals(rt: &mut JsRuntime) {
    rt.declare_global("undefined", Value::Undefined, true);
    rt.declare_global("NaN", Value::Number(f64::NAN), true);
    rt.declare_global("Infinity", Value::Number(f64::INFINITY), true);
    rt.declare_global("window", Value::Object(rt.window_obj.clone()), false);
    rt.declare_global("self", Value::Object(rt.window_obj.clone()), false);
    rt.declare_global("document", Value::Object(rt.document_obj.clone()), false);
    rt.declare_global("console", Value::Object(rt.console_obj.clone()), false);
    rt.declare_global("Math", Value::Object(rt.math_obj.clone()), false);
    rt.declare_global("JSON", Value::Object(rt.json_obj.clone()), false);
    rt.declare_global("location", Value::Object(rt.location_obj.clone()), false);

    rt.declare_global("parseInt", native_fn("parseInt", js_parse_int), false);
    rt.declare_global("parseFloat", native_fn("parseFloat", js_parse_float), false);
    rt.declare_global("isNaN", native_fn("isNaN", js_is_nan), false);
    rt.declare_global("isFinite", native_fn("isFinite", js_is_finite), false);
    rt.declare_global("alert", native_fn("alert", js_alert), false);

    let number = native_fn("Number", js_number_ctor);
    if let Value::Function(f) = &number {
        f.set_prop("isNaN", native_fn("isNaN", js_number_is_nan));
        f.set_prop("isFinite", native_fn("isFinite", js_number_is_finite));
        f.set_prop("isInteger", native_fn("isInteger", js_number_is_integer));
        f.set_prop("MAX_SAFE_INTEGER", Value::Number(9_007_199_254_740_991.0));
        f.set_prop("MIN_SAFE_INTEGER", Value::Number(-9_007_199_254_740_991.0));
        f.set_prop("MAX_VALUE", Value::Number(f64::MAX));
        f.set_prop("MIN_VALUE", Value::Number(5e-324));
        f.set_prop("EPSILON", Value::Number(f64::EPSILON));
        f.set_prop("NaN", Value::Number(f64::NAN));
        f.set_prop("POSITIVE_INFINITY", Value::Number(f64::INFINITY));
        f.set_prop("NEGATIVE_INFINITY", Value::Number(f64::NEG_INFINITY));
    }
    rt.declare_global("Number", number, false);
    rt.declare_global("String", native_fn("String", js_string_ctor), false);
    rt.declare_global("Boolean", native_fn("Boolean", js_boolean_ctor), false);

    let array = native_fn("Array", js_array_ctor);
    if let Value::Function(f) = &array {
        f.set_prop("isArray", native_fn("isArray", js_array_is_array));
    }
    rt.declare_global("Array", array, false);

    let object = native_fn("Object", js_object_ctor);
    if let Value::Function(f) = &object {
        f.set_prop("keys", native_fn("keys", js_object_keys));
    }
    rt.declare_global("Object", object, false);
    rt.declare_global("Error", native_fn("Error", js_error_ctor), false);
    rt.declare_global("TypeError", native_fn("TypeError", js_error_ctor), false);
    rt.declare_global("RangeError", native_fn("RangeError", js_error_ctor), false);
}

// ---------------------------------------------------------------------------
// Property access dispatch
// ---------------------------------------------------------------------------

pub(crate) fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::Undefined)
}

impl JsRuntime {
    pub(crate) fn get_member(&mut self, base: &Value, name: &str) -> Result<Value, JsError> {
        match base {
            Value::Undefined | Value::Null => Err(JsError::runtime(format!(
                "TypeError: Cannot read properties of {} (reading '{}')",
                base.to_string_val(),
                name
            ))),
            Value::Bool(_) => Ok(match name {
                "toString" => native_fn("toString", js_bool_to_string),
                "valueOf" => native_fn("valueOf", js_identity),
                _ => Value::Undefined,
            }),
            Value::Number(_) => Ok(strings::number_member(name)),
            Value::Str(s) => Ok(strings::string_member(s, name)),
            Value::Function(f) => self.function_member(f, name),
            Value::Object(o) => self.object_member(base.clone(), o.clone(), name),
        }
    }

    fn function_member(&mut self, f: &Rc<Function>, name: &str) -> Result<Value, JsError> {
        match name {
            "name" => Ok(Value::str(f.name.clone())),
            "length" => Ok(Value::Number(f.params.len() as f64)),
            "call" => Ok(native_fn("call", js_function_call)),
            "apply" => Ok(native_fn("apply", js_function_apply)),
            _ => Ok(f.prop(name).unwrap_or(Value::Undefined)),
        }
    }

    fn default_object_member(&self, name: &str) -> Value {
        match name {
            "toString" => native_fn("toString", js_object_to_string),
            "valueOf" => native_fn("valueOf", js_identity),
            "hasOwnProperty" => native_fn("hasOwnProperty", js_has_own_property),
            _ => Value::Undefined,
        }
    }

    fn array_member(&mut self, o: &Rc<RefCell<Object>>, name: &str) -> Value {
        if name == "length" {
            let len = match &o.borrow().kind {
                ObjKind::Array(items) => items.len(),
                _ => 0,
            };
            return Value::Number(len as f64);
        }
        if let Some(idx) = parse_index(name) {
            let item = match &o.borrow().kind {
                ObjKind::Array(items) => items.get(idx).cloned(),
                _ => None,
            };
            if let Some(v) = item {
                return v;
            }
        }
        if let Some(v) = o.borrow().prop(name) {
            return v;
        }
        arrays::array_member(name).unwrap_or(Value::Undefined)
    }

    fn object_member(
        &mut self,
        base: Value,
        o: Rc<RefCell<Object>>,
        name: &str,
    ) -> Result<Value, JsError> {
        let _ = &base;
        let class = class_of(&o.borrow().kind);
        match class {
            Class::Array => Ok(self.array_member(&o, name)),
            Class::Plain => {
                if let Some(v) = o.borrow().prop(name) {
                    return Ok(v);
                }
                Ok(self.default_object_member(name))
            }
            Class::Error => {
                let msg = match &o.borrow().kind {
                    ObjKind::Error(m) => m.clone(),
                    _ => String::new(),
                };
                match name {
                    "message" => return Ok(Value::str(msg)),
                    "name" => return Ok(Value::str("Error")),
                    _ => {}
                }
                if let Some(v) = o.borrow().prop(name) {
                    return Ok(v);
                }
                Ok(self.default_object_member(name))
            }
            Class::Node
            | Class::Document
            | Class::NodeList
            | Class::Style
            | Class::ClassList
            | Class::Event => {
                if let Some(v) = self.dom_get_member(&o, name)? {
                    return Ok(v);
                }
                if let Some(v) = o.borrow().prop(name) {
                    return Ok(v);
                }
                Ok(self.default_object_member(name))
            }
            Class::Console => {
                let f = match name {
                    "log" | "info" | "debug" | "warn" | "error" => {
                        Some(native_fn("log", js_console_log))
                    }
                    "clear" => Some(native_fn("clear", js_console_clear)),
                    _ => None,
                };
                if let Some(f) = f {
                    return Ok(f);
                }
                Ok(o.borrow().prop(name).unwrap_or(Value::Undefined))
            }
            Class::Math => {
                if let Some(v) = json::math_member(name) {
                    return Ok(v);
                }
                Ok(o.borrow().prop(name).unwrap_or(Value::Undefined))
            }
            Class::Json => {
                match name {
                    "stringify" => return Ok(native_fn("stringify", json::js_json_stringify)),
                    "parse" => return Ok(native_fn("parse", json::js_json_parse)),
                    _ => {}
                }
                Ok(o.borrow().prop(name).unwrap_or(Value::Undefined))
            }
            Class::Window => self.window_member(name),
            Class::Location => self.location_member(name),
        }
    }

    pub(crate) fn set_member(
        &mut self,
        base: &Value,
        name: &str,
        value: Value,
    ) -> Result<(), JsError> {
        match base {
            Value::Object(o) => {
                let class = class_of(&o.borrow().kind);
                match class {
                    Class::Array => {
                        if name == "length" {
                            let n = self.to_number_runtime(&value)?;
                            let new_len = if is_nan(n) || n < 0.0 {
                                return Err(JsError::runtime("RangeError: Invalid array length"));
                            } else if n > 10000.0 {
                                return Err(JsError::runtime("RangeError: Invalid array length"));
                            } else {
                                trunc_f64(n) as usize
                            };
                            let mut b = o.borrow_mut();
                            if let ObjKind::Array(items) = &mut b.kind {
                                items.resize(new_len, Value::Undefined);
                            }
                        } else if let Some(idx) = parse_index(name) {
                            let mut b = o.borrow_mut();
                            if let ObjKind::Array(items) = &mut b.kind {
                                if idx < 10000 {
                                    if idx >= items.len() {
                                        items.resize(idx + 1, Value::Undefined);
                                    }
                                    items[idx] = value;
                                }
                            }
                        } else {
                            o.borrow_mut().set_prop(name, value);
                        }
                    }
                    Class::Plain => {
                        o.borrow_mut().set_prop(name, value);
                    }
                    Class::Window => {
                        self.window_set_member(name, value)?;
                    }
                    Class::Location => {
                        if name == "href" {
                            let s = self.to_string_runtime(&value)?;
                            self.pending_navigation = Some(s);
                        } else {
                            o.borrow_mut().set_prop(name, value);
                        }
                    }
                    Class::Node
                    | Class::Document
                    | Class::NodeList
                    | Class::Style
                    | Class::ClassList
                    | Class::Event => {
                        let handled = self.dom_set_member(&o, name, value.clone())?;
                        if !handled {
                            o.borrow_mut().set_prop(name, value);
                        }
                    }
                    _ => {
                        o.borrow_mut().set_prop(name, value);
                    }
                }
                Ok(())
            }
            Value::Function(f) => {
                f.set_prop(name, value);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn delete_member(&mut self, base: &Value, name: &str) -> Result<(), JsError> {
        match base {
            Value::Object(o) => {
                let class = class_of(&o.borrow().kind);
                if class == Class::Array {
                    if let Some(idx) = parse_index(name) {
                        let mut b = o.borrow_mut();
                        if let ObjKind::Array(items) = &mut b.kind {
                            if idx < items.len() {
                                items[idx] = Value::Undefined;
                            }
                        }
                        return Ok(());
                    }
                }
                o.borrow_mut().remove_prop(name);
            }
            Value::Function(f) => {
                f.props.borrow_mut().retain(|(k, _)| k != name);
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn has_property(&mut self, base: &Value, name: &str) -> Result<bool, JsError> {
        match base {
            Value::Object(o) => {
                let class = class_of(&o.borrow().kind);
                match class {
                    Class::Array => {
                        if name == "length" {
                            return Ok(true);
                        }
                        if let Some(idx) = parse_index(name) {
                            let len = match &o.borrow().kind {
                                ObjKind::Array(items) => items.len(),
                                _ => 0,
                            };
                            if idx < len {
                                return Ok(true);
                            }
                        }
                        if o.borrow().prop(name).is_some() {
                            return Ok(true);
                        }
                        Ok(arrays::array_member(name).is_some())
                    }
                    Class::Plain => {
                        if o.borrow().prop(name).is_some() {
                            return Ok(true);
                        }
                        Ok(matches!(name, "toString" | "valueOf" | "hasOwnProperty"))
                    }
                    Class::Node => {
                        let has_attr = {
                            let d = self.dom.borrow();
                            match &o.borrow().kind {
                                ObjKind::Node(id) => d
                                    .nodes
                                    .get(*id)
                                    .and_then(|n| n.attr(name))
                                    .is_some(),
                                _ => false,
                            }
                        };
                        if has_attr {
                            return Ok(true);
                        }
                        Ok(!matches!(self.get_member(base, name)?, Value::Undefined))
                    }
                    _ => Ok(!matches!(self.get_member(base, name)?, Value::Undefined)),
                }
            }
            Value::Function(f) => {
                if matches!(name, "name" | "length" | "call" | "apply") {
                    return Ok(true);
                }
                Ok(f.prop(name).is_some())
            }
            _ => Err(JsError::runtime(
                "TypeError: Cannot use 'in' operator on a non-object",
            )),
        }
    }

    // ------------------------------------------------------------------
    // window / location
    // ------------------------------------------------------------------

    fn window_member(&mut self, name: &str) -> Result<Value, JsError> {
        match name {
            "document" => Ok(Value::Object(self.document_obj.clone())),
            "console" => Ok(Value::Object(self.console_obj.clone())),
            "Math" => Ok(Value::Object(self.math_obj.clone())),
            "JSON" => Ok(Value::Object(self.json_obj.clone())),
            "location" => Ok(Value::Object(self.location_obj.clone())),
            "window" | "self" | "globalThis" | "top" | "parent" => {
                Ok(Value::Object(self.window_obj.clone()))
            }
            "innerWidth" => Ok(Value::Number(self.viewport_w as f64)),
            "innerHeight" => Ok(Value::Number(self.viewport_h as f64)),
            "event" => Ok(self.current_event.clone().unwrap_or(Value::Null)),
            "alert" => Ok(native_fn("alert", js_alert)),
            "addEventListener" => Ok(native_fn("addEventListener", js_add_event_listener)),
            "removeEventListener" => {
                Ok(native_fn("removeEventListener", js_remove_event_listener))
            }
            _ => {
                if let Some(ev) = name.strip_prefix("on") {
                    for l in self.listeners.iter().rev() {
                        if l.node == 0 && l.event == ev && l.is_prop {
                            return Ok(l.handler.clone());
                        }
                    }
                    return Ok(Value::Null);
                }
                Ok(self.lookup_var(name).unwrap_or(Value::Undefined))
            }
        }
    }

    fn window_set_member(&mut self, name: &str, value: Value) -> Result<(), JsError> {
        match name {
            "location" => {
                match &value {
                    Value::Object(o) if matches!(o.borrow().kind, ObjKind::Location) => {}
                    Value::Undefined | Value::Null => {}
                    _ => {
                        let s = self.to_string_runtime(&value)?;
                        self.pending_navigation = Some(s);
                    }
                }
                return Ok(());
            }
            "document" | "console" | "Math" | "JSON" | "window" | "self" | "innerWidth"
            | "innerHeight" => return Ok(()),
            _ => {}
        }
        if let Some(ev) = name.strip_prefix("on") {
            self.listeners
                .retain(|l| !(l.node == 0 && l.event == ev && l.is_prop));
            if matches!(value, Value::Function(_)) {
                self.listeners.push(Listener {
                    node: 0,
                    event: ev.to_string(),
                    handler: value,
                    is_prop: true,
                });
            }
            return Ok(());
        }
        let mut g = self.global.borrow_mut();
        if let Some(entry) = g.vars.iter_mut().find(|(k, _)| k == name) {
            if entry.1.is_const {
                return Err(JsError::runtime("TypeError: Assignment to constant variable."));
            }
            entry.1.value = value;
        } else {
            g.vars.push((
                name.to_string(),
                Binding {
                    value,
                    is_const: false,
                },
            ));
        }
        Ok(())
    }

    fn location_member(&mut self, name: &str) -> Result<Value, JsError> {
        let parsed = parse_url(&self.current_url).ok();
        match name {
            "href" => Ok(Value::str(self.current_url.clone())),
            "protocol" => Ok(Value::str(format!(
                "{}:",
                parsed.as_ref().map(|u| u.scheme()).unwrap_or("http")
            ))),
            "host" => Ok(Value::str(
                parsed.as_ref().map(|u| u.authority()).unwrap_or_default(),
            )),
            "hostname" => Ok(Value::str(
                parsed.as_ref().map(|u| u.host.clone()).unwrap_or_default(),
            )),
            "port" => {
                let port = parsed.as_ref().map(|u| {
                    let default = if u.tls { 443u16 } else { 80u16 };
                    if u.port == default {
                        String::new()
                    } else {
                        format!("{}", u.port)
                    }
                });
                Ok(Value::str(port.unwrap_or_default()))
            }
            "pathname" | "search" => {
                let path = parsed.as_ref().map(|u| u.path.clone()).unwrap_or_default();
                let (pathname, search) = match path.find('?') {
                    Some(i) => (&path[..i], &path[i..]),
                    None => (path.as_str(), ""),
                };
                Ok(Value::str(if name == "pathname" {
                    pathname
                } else {
                    search
                }))
            }
            "hash" => Ok(Value::str("")),
            "origin" => Ok(Value::str(match &parsed {
                Some(u) => format!("{}://{}", u.scheme(), u.authority()),
                None => String::new(),
            })),
            "assign" => Ok(native_fn("assign", js_location_assign)),
            "replace" => Ok(native_fn("replace", js_location_replace)),
            "reload" => Ok(native_fn("reload", js_location_reload)),
            "toString" => Ok(native_fn("toString", js_location_to_string)),
            "valueOf" => Ok(native_fn("valueOf", js_identity)),
            _ => Ok(Value::Undefined),
        }
    }
}

// ---------------------------------------------------------------------------
// Simple native functions
// ---------------------------------------------------------------------------

fn js_identity(_rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    Ok(this)
}

fn js_bool_to_string(
    _rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    Ok(Value::str(this.to_string_val()))
}

fn js_object_to_string(
    _rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    Ok(Value::str(this.to_string_val()))
}

fn js_has_own_property(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let key = rt.to_property_key(&arg(&args, 0))?;
    let has = match &this {
        Value::Object(o) => {
            let b = o.borrow();
            match &b.kind {
                ObjKind::Array(items) => {
                    key == "length"
                        || parse_index(&key).map(|i| i < items.len()).unwrap_or(false)
                        || b.prop(&key).is_some()
                }
                ObjKind::Node(id) => {
                    let attrs = rt
                        .dom
                        .borrow()
                        .nodes
                        .get(*id)
                        .and_then(|n| n.attr(&key).map(|_| ()))
                        .is_some();
                    attrs || b.prop(&key).is_some()
                }
                _ => b.prop(&key).is_some(),
            }
        }
        Value::Function(f) => f.prop(&key).is_some(),
        _ => false,
    };
    Ok(Value::Bool(has))
}

fn js_function_call(
    rt: &mut JsRuntime,
    this_fn: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let this_arg = arg(&args, 0);
    let call_args = if args.len() > 1 {
        args[1..].to_vec()
    } else {
        Vec::new()
    };
    rt.call_value(this_fn, this_arg, call_args)
}

fn js_function_apply(
    rt: &mut JsRuntime,
    this_fn: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let this_arg = arg(&args, 0);
    let arr = arg(&args, 1);
    let mut call_args = Vec::new();
    match arr {
        Value::Undefined | Value::Null => {}
        Value::Object(o) => {
            let items = match &o.borrow().kind {
                ObjKind::Array(items) => Some(items.clone()),
                ObjKind::NodeList(ids) => Some(ids.iter().map(|id| rt.node_value(*id)).collect()),
                _ => None,
            };
            match items {
                Some(items) => call_args = items,
                None => return Err(JsError::runtime("TypeError: apply arguments must be an array")),
            }
        }
        _ => return Err(JsError::runtime("TypeError: apply arguments must be an array")),
    }
    rt.call_value(this_fn, this_arg, call_args)
}

fn js_parse_int(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&arg(&args, 0))?;
    let radix_val = arg(&args, 1);
    let radix = if radix_val.is_undefined() {
        0
    } else {
        let n = rt.to_number_runtime(&radix_val)?;
        to_int32(n) as u32
    };
    Ok(Value::Number(parse_int_radix(&s, radix)))
}

fn js_parse_float(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&arg(&args, 0))?;
    Ok(Value::Number(parse_float_prefix(&s)))
}

fn js_is_nan(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let n = rt.to_number_runtime(&arg(&args, 0))?;
    Ok(Value::Bool(is_nan(n)))
}

fn js_is_finite(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let n = rt.to_number_runtime(&arg(&args, 0))?;
    Ok(Value::Bool(is_finite(n)))
}

fn js_number_is_nan(_rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Bool(matches!(arg(&args, 0), Value::Number(n) if is_nan(n))))
}

fn js_number_is_finite(
    _rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    Ok(Value::Bool(matches!(arg(&args, 0), Value::Number(n) if is_finite(n))))
}

fn js_number_is_integer(
    _rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    Ok(Value::Bool(match arg(&args, 0) {
        Value::Number(n) => is_finite(n) && trunc_f64(n) == n,
        _ => false,
    }))
}

fn js_number_ctor(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    if args.is_empty() {
        return Ok(Value::Number(0.0));
    }
    let n = rt.to_number_runtime(&args[0])?;
    Ok(Value::Number(n))
}

fn js_string_ctor(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    if args.is_empty() {
        return Ok(Value::str(""));
    }
    let s = rt.to_string_runtime(&args[0])?;
    Ok(Value::str(s))
}

fn js_boolean_ctor(_rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Bool(arg(&args, 0).truthy()))
}

fn js_array_ctor(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    if args.len() == 1 {
        if let Value::Number(n) = args[0] {
            if !is_finite(n) || n < 0.0 || trunc_f64(n) != n || n > 10000.0 {
                return Err(JsError::runtime("RangeError: Invalid array length"));
            }
            let len = n as usize;
            return Ok(Value::Object(Object::new(ObjKind::Array(vec![
                Value::Undefined;
                len
            ]))));
        }
        let _ = rt;
    }
    Ok(Value::Object(Object::new(ObjKind::Array(args))))
}

fn js_array_is_array(
    _rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let is_arr = matches!(&arg(&args, 0), Value::Object(o) if matches!(o.borrow().kind, ObjKind::Array(_)));
    Ok(Value::Bool(is_arr))
}

fn js_object_ctor(_rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let first = arg(&args, 0);
    if first.is_nullish() {
        Ok(Value::Object(Object::new(ObjKind::Plain)))
    } else {
        Ok(first)
    }
}

fn js_object_keys(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let mut keys: Vec<Value> = Vec::new();
    if let Value::Object(o) = arg(&args, 0) {
        let b = o.borrow();
        match &b.kind {
            ObjKind::Array(items) => {
                for i in 0..items.len() {
                    keys.push(Value::str(format!("{}", i)));
                }
            }
            ObjKind::NodeList(ids) => {
                for i in 0..ids.len() {
                    keys.push(Value::str(format!("{}", i)));
                }
            }
            _ => {
                for (k, _) in &b.props {
                    keys.push(Value::str(k.clone()));
                }
            }
        }
    }
    let _ = rt;
    Ok(Value::Object(Object::new(ObjKind::Array(keys))))
}

fn js_error_ctor(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let msg = if arg(&args, 0).is_undefined() {
        String::new()
    } else {
        rt.to_string_runtime(&arg(&args, 0))?
    };
    Ok(Value::Object(Object::new(ObjKind::Error(msg))))
}

fn js_alert(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let msg = super::format_join(&args, " ", rt);
    push_console(rt, format!("alert: {}", msg));
    Ok(Value::Undefined)
}

// ---------------------------------------------------------------------------
// Console
// ---------------------------------------------------------------------------

pub(crate) fn push_console(rt: &mut JsRuntime, line: String) {
    if rt.console_logs.len() >= 64 {
        rt.console_logs.remove(0);
    }
    rt.console_logs.push(line);
}

fn js_console_log(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let msg = super::format_join(&args, " ", rt);
    push_console(rt, msg);
    Ok(Value::Undefined)
}

fn js_console_clear(rt: &mut JsRuntime, _this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    rt.console_logs.clear();
    Ok(Value::Undefined)
}

// ---------------------------------------------------------------------------
// location methods
// ---------------------------------------------------------------------------

fn js_location_assign(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&arg(&args, 0))?;
    rt.pending_navigation = Some(s);
    Ok(Value::Undefined)
}

fn js_location_replace(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&arg(&args, 0))?;
    rt.pending_navigation = Some(s);
    Ok(Value::Undefined)
}

fn js_location_reload(rt: &mut JsRuntime, _this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let url = rt.current_url.clone();
    rt.pending_navigation = Some(url);
    Ok(Value::Undefined)
}

fn js_location_to_string(
    rt: &mut JsRuntime,
    _this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    Ok(Value::str(rt.current_url.clone()))
}
