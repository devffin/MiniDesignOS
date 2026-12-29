//! Native DOM/style/classList/event-listener functions for the JavaScript
//! runtime.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::builtins::arg;
use super::dom_api::Listener;
use super::interp::JsRuntime;
use super::value::*;
use super::JsError;
use crate::web::dom::{NodeId, NodeKind};

pub(crate) fn this_node_id(this: &Value) -> Option<NodeId> {
    match this {
        Value::Object(o) => match &o.borrow().kind {
            ObjKind::Node(id) => Some(*id),
            ObjKind::Document => Some(0),
            _ => None,
        },
        _ => None,
    }
}

fn require_node(this: &Value) -> Result<NodeId, JsError> {
    this_node_id(this).ok_or_else(|| JsError::runtime("TypeError: illegal invocation"))
}

pub(crate) fn arg_node(args: &[Value], i: usize) -> Option<NodeId> {
    match args.get(i) {
        Some(Value::Object(o)) => match &o.borrow().kind {
            ObjKind::Node(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

fn style_id(this: &Value) -> Result<NodeId, JsError> {
    match this {
        Value::Object(o) => match &o.borrow().kind {
            ObjKind::Style(id) => Ok(*id),
            _ => Err(JsError::runtime("TypeError: illegal invocation")),
        },
        _ => Err(JsError::runtime("TypeError: illegal invocation")),
    }
}

fn classlist_id(this: &Value) -> Result<NodeId, JsError> {
    match this {
        Value::Object(o) => match &o.borrow().kind {
            ObjKind::ClassList(id) => Ok(*id),
            _ => Err(JsError::runtime("TypeError: illegal invocation")),
        },
        _ => Err(JsError::runtime("TypeError: illegal invocation")),
    }
}

fn to_int(n: f64) -> i64 {
    if is_nan(n) {
        0
    } else {
        trunc_f64(n) as i64
    }
}

// ---------------------------------------------------------------------------
// Attributes
// ---------------------------------------------------------------------------

pub(crate) fn js_node_get_attribute(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?.to_ascii_lowercase();
    let val = rt.dom.borrow().attr(id, &name).map(Value::str);
    Ok(val.unwrap_or(Value::Null))
}

pub(crate) fn js_node_set_attribute(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?.to_ascii_lowercase();
    let value = rt.to_string_runtime(&arg(&args, 1))?;
    rt.dom.borrow_mut().set_attribute(id, &name, &value);
    Ok(Value::Undefined)
}

pub(crate) fn js_node_remove_attribute(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?.to_ascii_lowercase();
    rt.dom.borrow_mut().remove_attribute(id, &name);
    Ok(Value::Undefined)
}

pub(crate) fn js_node_has_attribute(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?.to_ascii_lowercase();
    let has = rt.dom.borrow().attr(id, &name).is_some();
    Ok(Value::Bool(has))
}

// ---------------------------------------------------------------------------
// Tree mutation / queries
// ---------------------------------------------------------------------------

pub(crate) fn js_node_append_child(
    _rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let parent = require_node(&this)?;
    let child_val = arg(&args, 0);
    let Some(child) = arg_node(&args, 0) else {
        return Err(JsError::runtime("TypeError: appendChild requires a Node"));
    };
    let ok = _rt.dom.borrow_mut().append_child(parent, child);
    if !ok {
        return Err(JsError::runtime("TypeError: appendChild failed"));
    }
    Ok(child_val)
}

pub(crate) fn js_node_remove_child(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let parent = require_node(&this)?;
    let child_val = arg(&args, 0);
    let Some(child) = arg_node(&args, 0) else {
        return Err(JsError::runtime("TypeError: removeChild requires a Node"));
    };
    let ok = rt.dom.borrow_mut().remove_child(parent, child);
    if !ok {
        return Err(JsError::runtime("NotFoundError: child not found"));
    }
    Ok(child_val)
}

pub(crate) fn js_node_insert_before(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let parent = require_node(&this)?;
    let new_val = arg(&args, 0);
    let Some(new_child) = arg_node(&args, 0) else {
        return Err(JsError::runtime("TypeError: insertBefore requires a Node"));
    };
    let ref_val = arg(&args, 1);
    let ok = if ref_val.is_nullish() {
        rt.dom.borrow_mut().append_child(parent, new_child)
    } else if let Some(reference) = arg_node(&args, 1) {
        rt.dom.borrow_mut().insert_before(parent, new_child, reference)
    } else {
        return Err(JsError::runtime("TypeError: invalid reference node"));
    };
    if !ok {
        return Err(JsError::runtime("TypeError: insertBefore failed"));
    }
    Ok(new_val)
}

pub(crate) fn js_node_remove(
    rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let parent = rt.dom.borrow().parent_of(id);
    if let Some(p) = parent {
        rt.dom.borrow_mut().remove_child(p, id);
    }
    Ok(Value::Undefined)
}

pub(crate) fn js_node_append(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let parent = require_node(&this)?;
    for a in args {
        if let Some(child) = arg_node(&[a.clone()], 0) {
            if !rt.dom.borrow_mut().append_child(parent, child) {
                return Err(JsError::runtime("TypeError: append failed"));
            }
            continue;
        }
        let text = rt.to_string_runtime(&a)?;
        let tid = rt.dom.borrow_mut().create_text_node(&text);
        if let Some(tid) = tid {
            rt.dom.borrow_mut().append_child(parent, tid);
        }
    }
    Ok(Value::Undefined)
}

pub(crate) fn js_node_query_selector(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let root = require_node(&this)?;
    let sel = rt.to_string_runtime(&arg(&args, 0))?;
    let found = rt.dom.borrow().query_selector(root, &sel);
    Ok(match found {
        Some(id) => rt.node_value(id),
        None => Value::Null,
    })
}

pub(crate) fn js_node_query_selector_all(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let root = require_node(&this)?;
    let sel = rt.to_string_runtime(&arg(&args, 0))?;
    let ids = rt.dom.borrow().query_selector_all(root, &sel);
    Ok(Value::Object(Object::new(ObjKind::NodeList(ids))))
}

pub(crate) fn js_node_get_elements_by_class(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let class = rt.to_string_runtime(&arg(&args, 0))?;
    let ids = rt.dom.borrow().elements_by_class(&class);
    Ok(Value::Object(Object::new(ObjKind::NodeList(ids))))
}

pub(crate) fn js_node_get_elements_by_tag(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let tag = rt.to_string_runtime(&arg(&args, 0))?;
    let ids = rt.dom.borrow().elements_by_tag(&tag);
    Ok(Value::Object(Object::new(ObjKind::NodeList(ids))))
}

pub(crate) fn js_node_matches(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let sel = rt.to_string_runtime(&arg(&args, 0))?;
    let ok = rt.dom.borrow().matches_selector(id, &sel);
    Ok(Value::Bool(ok))
}

pub(crate) fn js_node_closest(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let sel = rt.to_string_runtime(&arg(&args, 0))?;
    let mut cur = Some(id);
    let mut guard = 0;
    while let Some(n) = cur {
        guard += 1;
        if guard > 256 {
            break;
        }
        let (is_el, matches, parent) = {
            let d = rt.dom.borrow();
            let node = d.nodes.get(n);
            let is_el = matches!(node.map(|x| &x.kind), Some(NodeKind::Element(_)));
            let matches = is_el && d.matches_selector(n, &sel);
            let parent = node.and_then(|x| x.parent);
            (is_el, matches, parent)
        };
        if is_el && matches {
            return Ok(rt.node_value(n));
        }
        cur = parent;
    }
    Ok(Value::Null)
}

pub(crate) fn js_node_contains(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    let Some(other) = arg_node(&args, 0) else {
        return Ok(Value::Bool(false));
    };
    let ok = rt.dom.borrow().is_ancestor(id, other);
    Ok(Value::Bool(ok))
}

pub(crate) fn js_node_click(
    rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = require_node(&this)?;
    rt.dispatch_event(id, "click", 0, 0);
    Ok(Value::Undefined)
}

// ---------------------------------------------------------------------------
// Document creation
// ---------------------------------------------------------------------------

pub(crate) fn js_document_get_element_by_id(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let want = rt.to_string_runtime(&arg(&args, 0))?;
    let found = rt.dom.borrow().get_element_by_id(&want);
    Ok(match found {
        Some(id) => rt.node_value(id),
        None => Value::Null,
    })
}

pub(crate) fn js_document_create_element(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let tag = rt.to_string_runtime(&arg(&args, 0))?;
    let id = rt.dom.borrow_mut().create_element(&tag);
    match id {
        Some(id) => Ok(rt.node_value(id)),
        None => Err(JsError::runtime("RangeError: DOM node limit exceeded")),
    }
}

pub(crate) fn js_document_create_text_node(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let text = rt.to_string_runtime(&arg(&args, 0))?;
    let id = rt.dom.borrow_mut().create_text_node(&text);
    match id {
        Some(id) => Ok(rt.node_value(id)),
        None => Err(JsError::runtime("RangeError: DOM node limit exceeded")),
    }
}

// ---------------------------------------------------------------------------
// NodeList
// ---------------------------------------------------------------------------

fn nodelist_ids(this: &Value) -> Result<Vec<NodeId>, JsError> {
    match this {
        Value::Object(o) => match &o.borrow().kind {
            ObjKind::NodeList(ids) => Ok(ids.clone()),
            _ => Err(JsError::runtime("TypeError: illegal invocation")),
        },
        _ => Err(JsError::runtime("TypeError: illegal invocation")),
    }
}

pub(crate) fn js_nodelist_item(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let ids = nodelist_ids(&this)?;
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    if i < 0 || i as usize >= ids.len() {
        return Ok(Value::Undefined);
    }
    Ok(rt.node_value(ids[i as usize]))
}

pub(crate) fn js_nodelist_for_each(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let ids = nodelist_ids(&this)?;
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    for (i, id) in ids.into_iter().enumerate() {
        let item = rt.node_value(id);
        rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item, Value::Number(i as f64), this.clone()],
        )?;
    }
    Ok(Value::Undefined)
}

// ---------------------------------------------------------------------------
// Style helper functions
// ---------------------------------------------------------------------------

pub(crate) fn camel_to_kebab(name: &str) -> String {
    if name.starts_with("--") {
        return name.to_string();
    }
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn get_style_prop(dom: &crate::web::dom::Dom, id: NodeId, prop: &str) -> String {
    let Some(style) = dom.attr(id, "style") else {
        return String::new();
    };
    for decl in style.split(';') {
        let d = decl.trim();
        if d.is_empty() {
            continue;
        }
        if let Some(colon) = d.find(':') {
            let name = d[..colon].trim();
            if name.eq_ignore_ascii_case(prop) {
                return d[colon + 1..].trim().to_string();
            }
        }
    }
    String::new()
}

pub(crate) fn set_style_prop(
    dom: &mut crate::web::dom::Dom,
    id: NodeId,
    prop: &str,
    value: Option<&str>,
) {
    let existing = dom.attr(id, "style").unwrap_or("").to_string();
    let mut parts: Vec<String> = Vec::new();
    let mut found = false;
    for decl in existing.split(';') {
        let d = decl.trim();
        if d.is_empty() {
            continue;
        }
        if let Some(colon) = d.find(':') {
            let name = d[..colon].trim();
            let val = d[colon + 1..].trim();
            if name.eq_ignore_ascii_case(prop) {
                found = true;
                if let Some(v) = value {
                    let v = v.trim();
                    if !v.is_empty() {
                        parts.push(format!("{}: {}", name, v));
                    }
                }
            } else {
                parts.push(format!("{}: {}", name, val));
            }
        } else {
            parts.push(d.to_string());
        }
    }
    if !found {
        if let Some(v) = value {
            let v = v.trim();
            if !v.is_empty() {
                parts.push(format!("{}: {}", prop, v));
            }
        }
    }
    let joined = parts.join("; ");
    if joined.is_empty() {
        dom.remove_attribute(id, "style");
    } else {
        dom.set_attribute(id, "style", &joined);
    }
}

fn style_value_arg(rt: &mut JsRuntime, v: &Value) -> Result<Option<String>, JsError> {
    if v.is_nullish() {
        return Ok(None);
    }
    let s = rt.to_string_runtime(v)?;
    if s.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(s))
    }
}

pub(crate) fn js_style_set_property(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = style_id(&this)?;
    let prop = rt.to_string_runtime(&arg(&args, 0))?;
    let val = style_value_arg(rt, &arg(&args, 1))?;
    let mut d = rt.dom.borrow_mut();
    set_style_prop(&mut d, id, &prop, val.as_deref());
    Ok(Value::Undefined)
}

pub(crate) fn js_style_get_property_value(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = style_id(&this)?;
    let prop = rt.to_string_runtime(&arg(&args, 0))?;
    let val = get_style_prop(&rt.dom.borrow(), id, &prop);
    Ok(Value::str(val))
}

pub(crate) fn js_style_remove_property(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = style_id(&this)?;
    let prop = rt.to_string_runtime(&arg(&args, 0))?;
    let old = get_style_prop(&rt.dom.borrow(), id, &prop);
    let mut d = rt.dom.borrow_mut();
    set_style_prop(&mut d, id, &prop, None);
    Ok(Value::str(old))
}

// ---------------------------------------------------------------------------
// classList
// ---------------------------------------------------------------------------

fn class_list(rt: &mut JsRuntime, id: NodeId) -> Vec<String> {
    rt.dom
        .borrow()
        .attr(id, "class")
        .map(|s| s.split_whitespace().map(|c| c.to_string()).collect())
        .unwrap_or_default()
}

fn store_classes(rt: &mut JsRuntime, id: NodeId, classes: &[String]) {
    let joined = classes.join(" ");
    let mut d = rt.dom.borrow_mut();
    if joined.is_empty() {
        d.remove_attribute(id, "class");
    } else {
        d.set_attribute(id, "class", &joined);
    }
}

pub(crate) fn js_classlist_contains(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?;
    let has = class_list(rt, id).iter().any(|c| *c == name);
    Ok(Value::Bool(has))
}

pub(crate) fn js_classlist_add(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let mut classes = class_list(rt, id);
    for a in &args {
        let name = rt.to_string_runtime(a)?;
        if !name.is_empty() && !classes.iter().any(|c| *c == name) && classes.len() < 64 {
            classes.push(name);
        }
    }
    store_classes(rt, id, &classes);
    Ok(Value::Undefined)
}

pub(crate) fn js_classlist_remove(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let mut classes = class_list(rt, id);
    for a in &args {
        let name = rt.to_string_runtime(a)?;
        classes.retain(|c| *c != name);
    }
    store_classes(rt, id, &classes);
    Ok(Value::Undefined)
}

pub(crate) fn js_classlist_toggle(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let name = rt.to_string_runtime(&arg(&args, 0))?;
    let mut classes = class_list(rt, id);
    let present = classes.iter().any(|c| *c == name);
    let force_val = arg(&args, 1);
    let should_add = if force_val.is_undefined() {
        !present
    } else {
        force_val.truthy()
    };
    if should_add && !present && !name.is_empty() && classes.len() < 64 {
        classes.push(name);
    } else if !should_add {
        classes.retain(|c| *c != name);
    }
    store_classes(rt, id, &classes);
    Ok(Value::Bool(should_add))
}

pub(crate) fn js_classlist_replace(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let old = rt.to_string_runtime(&arg(&args, 0))?;
    let new = rt.to_string_runtime(&arg(&args, 1))?;
    let mut classes = class_list(rt, id);
    let Some(pos) = classes.iter().position(|c| *c == old) else {
        return Ok(Value::Bool(false));
    };
    if old == new {
        return Ok(Value::Bool(true));
    }
    classes.retain(|c| *c != old && *c != new);
    let insert_at = pos.min(classes.len());
    if !new.is_empty() {
        classes.insert(insert_at, new);
    }
    store_classes(rt, id, &classes);
    Ok(Value::Bool(true))
}

pub(crate) fn js_classlist_item(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    let classes = class_list(rt, id);
    if i < 0 || i as usize >= classes.len() {
        return Ok(Value::Null);
    }
    Ok(Value::str(classes[i as usize].clone()))
}

pub(crate) fn js_classlist_to_string(
    rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    let id = classlist_id(&this)?;
    let classes = class_list(rt, id);
    Ok(Value::str(classes.join(" ")))
}

// ---------------------------------------------------------------------------
// Event listeners and event object methods
// ---------------------------------------------------------------------------

fn listener_target_node(this: &Value) -> Option<NodeId> {
    match this {
        Value::Object(o) => match &o.borrow().kind {
            ObjKind::Node(id) => Some(*id),
            ObjKind::Document | ObjKind::Window => Some(0),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn js_add_event_listener(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let event = rt.to_string_runtime(&arg(&args, 0))?;
    let handler = arg(&args, 1);
    if !matches!(handler, Value::Function(_)) {
        return Ok(Value::Undefined);
    }
    let Some(node) = listener_target_node(&this) else {
        return Err(JsError::runtime("TypeError: illegal invocation"));
    };
    let dup = rt
        .listeners
        .iter()
        .any(|l| l.node == node && l.event == event && !l.is_prop && l.handler.strict_eq(&handler));
    if !dup {
        if rt.listeners.len() >= 256 {
            rt.listeners.remove(0);
        }
        rt.listeners.push(Listener {
            node,
            event,
            handler,
            is_prop: false,
        });
    }
    Ok(Value::Undefined)
}

pub(crate) fn js_remove_event_listener(
    rt: &mut JsRuntime,
    this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let event = rt.to_string_runtime(&arg(&args, 0))?;
    let handler = arg(&args, 1);
    let Some(node) = listener_target_node(&this) else {
        return Err(JsError::runtime("TypeError: illegal invocation"));
    };
    rt.listeners
        .retain(|l| !(l.node == node && l.event == event && !l.is_prop && l.handler.strict_eq(&handler)));
    Ok(Value::Undefined)
}

pub(crate) fn js_event_prevent_default(
    _rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    if let Value::Object(o) = this {
        if let ObjKind::Event(ev) = &o.borrow().kind {
            let mut e = ev.borrow_mut();
            if e.cancelable {
                e.default_prevented = true;
            }
        }
    }
    Ok(Value::Undefined)
}

pub(crate) fn js_event_stop_propagation(
    _rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    if let Value::Object(o) = this {
        if let ObjKind::Event(ev) = &o.borrow().kind {
            ev.borrow_mut().propagation_stopped = true;
        }
    }
    Ok(Value::Undefined)
}

pub(crate) fn js_event_stop_immediate(
    _rt: &mut JsRuntime,
    this: Value,
    _args: Vec<Value>,
) -> Result<Value, JsError> {
    if let Value::Object(o) = this {
        if let ObjKind::Event(ev) = &o.borrow().kind {
            let mut e = ev.borrow_mut();
            e.propagation_stopped = true;
            e.immediate_stopped = true;
        }
    }
    Ok(Value::Undefined)
}

// Dummy import usage guards for crates compiled with warnings denied.
#[allow(dead_code)]
fn _unused(_: Rc<RefCell<Object>>) {}
