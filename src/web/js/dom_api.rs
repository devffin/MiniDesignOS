//! DOM bindings, script loading and event dispatch for the JavaScript runtime.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::builtins::parse_index;
use super::dom_methods::*;
use super::interp::{JsRuntime, DEFAULT_STEP_LIMIT};
use super::value::*;
use super::JsError;
use crate::web::dom::{NodeId, NodeKind};

#[derive(Clone, Default)]
pub struct ScriptReport {
    pub scripts: usize,
    pub skipped: usize,
    pub errors: usize,
}

#[derive(Clone, Default)]
pub struct DispatchResult {
    pub invoked: usize,
    pub default_prevented: bool,
    pub errors: usize,
    pub error_messages: Vec<String>,
}

pub(crate) struct Listener {
    pub node: NodeId,
    pub event: String,
    pub handler: Value,
    pub is_prop: bool,
}

impl JsRuntime {
    pub(crate) fn node_value(&mut self, id: NodeId) -> Value {
        if id == 0 {
            return Value::Object(self.document_obj.clone());
        }
        if let Some((_, o)) = self.node_wrappers.iter().find(|(n, _)| *n == id) {
            return Value::Object(o.clone());
        }
        let o = Object::new(ObjKind::Node(id));
        self.node_wrappers.push((id, o.clone()));
        Value::Object(o)
    }

    fn style_value(&mut self, id: NodeId) -> Value {
        if let Some((_, o)) = self.style_wrappers.iter().find(|(n, _)| *n == id) {
            return Value::Object(o.clone());
        }
        let o = Object::new(ObjKind::Style(id));
        self.style_wrappers.push((id, o.clone()));
        Value::Object(o)
    }

    fn classlist_value(&mut self, id: NodeId) -> Value {
        if let Some((_, o)) = self.class_wrappers.iter().find(|(n, _)| *n == id) {
            return Value::Object(o.clone());
        }
        let o = Object::new(ObjKind::ClassList(id));
        self.class_wrappers.push((id, o.clone()));
        Value::Object(o)
    }

    fn attr_or_empty(&self, id: NodeId, name: &str) -> String {
        self.dom
            .borrow()
            .nodes
            .get(id)
            .and_then(|n| n.attr(name))
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    fn has_attr(&self, id: NodeId, name: &str) -> bool {
        self.dom
            .borrow()
            .nodes
            .get(id)
            .and_then(|n| n.attr(name))
            .is_some()
    }

    fn class_list_of(&self, id: NodeId) -> Vec<String> {
        self.dom
            .borrow()
            .nodes
            .get(id)
            .and_then(|n| n.attr("class"))
            .map(|s| s.split_whitespace().map(|c| c.to_string()).collect())
            .unwrap_or_default()
    }

    fn prop_listener_value(&self, node: NodeId, name: &str) -> Value {
        if name.len() <= 2 || !name.starts_with("on") {
            return Value::Null;
        }
        let ev = &name[2..];
        for l in self.listeners.iter().rev() {
            if l.node == node && l.event == ev && l.is_prop {
                return l.handler.clone();
            }
        }
        Value::Null
    }

    fn set_prop_listener(&mut self, node: NodeId, event: &str, value: Value) {
        self.listeners
            .retain(|l| !(l.node == node && l.event == event && l.is_prop));
        if matches!(value, Value::Function(_)) {
            if self.listeners.len() >= 256 {
                self.listeners.remove(0);
            }
            self.listeners.push(Listener {
                node,
                event: event.to_string(),
                handler: value,
                is_prop: true,
            });
        }
    }

    fn sibling_of(
        &self,
        parent: Option<NodeId>,
        id: NodeId,
        next: bool,
        element_only: bool,
    ) -> Option<NodeId> {
        let p = parent?;
        let d = self.dom.borrow();
        let sibs = &d.nodes.get(p)?.children;
        let pos = sibs.iter().position(|&c| c == id)?;
        let is_el = |c: NodeId| {
            matches!(
                d.nodes.get(c).map(|n| &n.kind),
                Some(NodeKind::Element(_))
            )
        };
        if next {
            for &c in sibs.iter().skip(pos + 1) {
                if !element_only || is_el(c) {
                    return Some(c);
                }
            }
        } else {
            for &c in sibs.iter().take(pos).rev() {
                if !element_only || is_el(c) {
                    return Some(c);
                }
            }
        }
        None
    }

    fn element_child(&self, id: NodeId, first: bool) -> Option<NodeId> {
        let d = self.dom.borrow();
        let children = &d.nodes.get(id)?.children;
        let it = children.iter().copied();
        if first {
            it.filter(|&c| matches!(d.nodes.get(c).map(|n| &n.kind), Some(NodeKind::Element(_))))
                .next()
        } else {
            it.rev()
                .filter(|&c| matches!(d.nodes.get(c).map(|n| &n.kind), Some(NodeKind::Element(_))))
                .next()
        }
    }

    fn uid(&self, id: NodeId) -> String {
        self.attr_or_empty(id, "id")
    }

    pub(crate) fn dom_get_member(
        &mut self,
        o: &Rc<RefCell<Object>>,
        name: &str,
    ) -> Result<Option<Value>, JsError> {
        enum K {
            Node(NodeId),
            Doc,
            NodeList(Vec<NodeId>),
            Style(NodeId),
            ClassList(NodeId),
            Event(Rc<RefCell<EventData>>),
        }
        let k = {
            let b = o.borrow();
            match &b.kind {
                ObjKind::Node(id) => K::Node(*id),
                ObjKind::Document => K::Doc,
                ObjKind::NodeList(ids) => K::NodeList(ids.clone()),
                ObjKind::Style(id) => K::Style(*id),
                ObjKind::ClassList(id) => K::ClassList(*id),
                ObjKind::Event(ev) => K::Event(ev.clone()),
                _ => return Ok(None),
            }
        };
        match k {
            K::Node(id) => self.node_get_member(id, name),
            K::Doc => self.document_get_member(name),
            K::NodeList(ids) => Ok(self.nodelist_get_member(&ids, o, name)),
            K::Style(id) => self.style_get_member(id, name),
            K::ClassList(id) => self.classlist_get_member(id, name),
            K::Event(ev) => self.event_get_member(&ev, name),
        }
    }

    fn node_get_member(&mut self, id: NodeId, name: &str) -> Result<Option<Value>, JsError> {
        let info = {
            let d = self.dom.borrow();
            match d.nodes.get(id) {
                Some(n) => Some((n.kind.clone(), n.parent, n.children.clone())),
                None => None,
            }
        };
        let Some((kind, parent, children)) = info else {
            return Ok(None);
        };
        match kind {
            NodeKind::Text(text) => match name {
                "nodeType" => Ok(Some(Value::Number(3.0))),
                "nodeName" => Ok(Some(Value::str("#text"))),
                "nodeValue" | "data" | "textContent" => Ok(Some(Value::str(text))),
                "parentNode" => Ok(Some(match parent {
                    Some(p) => self.node_value(p),
                    None => Value::Null,
                })),
                "parentElement" => {
                    let pe = parent.filter(|&p| {
                        matches!(
                            self.dom.borrow().nodes.get(p).map(|n| &n.kind),
                            Some(NodeKind::Element(_))
                        )
                    });
                    Ok(Some(match pe {
                        Some(p) => self.node_value(p),
                        None => Value::Null,
                    }))
                }
                "remove" => Ok(Some(native_fn("remove", js_node_remove))),
                "nextSibling" => {
                    let s = self.sibling_of(parent, id, true, false);
                    Ok(Some(match s {
                        Some(x) => self.node_value(x),
                        None => Value::Null,
                    }))
                }
                "previousSibling" => {
                    let s = self.sibling_of(parent, id, false, false);
                    Ok(Some(match s {
                        Some(x) => self.node_value(x),
                        None => Value::Null,
                    }))
                }
                _ => {
                    if name.starts_with("on") {
                        Ok(Some(self.prop_listener_value(id, name)))
                    } else {
                        Ok(None)
                    }
                }
            },
            NodeKind::Element(tag) => {
                match name {
                    "nodeType" => return Ok(Some(Value::Number(1.0))),
                    "tagName" | "nodeName" => {
                        return Ok(Some(Value::str(tag.to_ascii_uppercase())))
                    }
                    "id" => return Ok(Some(Value::str(self.uid(id)))),
                    "className" => return Ok(Some(Value::str(self.attr_or_empty(id, "class")))),
                    "title" | "href" | "src" | "alt" | "type" | "name" | "value"
                    | "placeholder" | "action" | "target" | "rel" | "media" | "lang" | "role" => {
                        return Ok(Some(Value::str(self.attr_or_empty(id, name))))
                    }
                    "checked" => return Ok(Some(Value::Bool(self.has_attr(id, "checked")))),
                    "disabled" => return Ok(Some(Value::Bool(self.has_attr(id, "disabled")))),
                    "selected" => return Ok(Some(Value::Bool(self.has_attr(id, "selected")))),
                    "hidden" => return Ok(Some(Value::Bool(self.has_attr(id, "hidden")))),
                    "required" => return Ok(Some(Value::Bool(self.has_attr(id, "required")))),
                    "readOnly" => return Ok(Some(Value::Bool(self.has_attr(id, "readonly")))),
                    "textContent" | "innerText" => {
                        let t = self.dom.borrow().text_content(id);
                        return Ok(Some(Value::str(t)));
                    }
                    "innerHTML" => {
                        let h = self.dom.borrow().inner_html(id);
                        return Ok(Some(Value::str(h)));
                    }
                    "parentNode" => {
                        return Ok(Some(match parent {
                            Some(p) => self.node_value(p),
                            None => Value::Null,
                        }))
                    }
                    "parentElement" => {
                        let pe = parent.filter(|&p| {
                            matches!(
                                self.dom.borrow().nodes.get(p).map(|n| &n.kind),
                                Some(NodeKind::Element(_))
                            )
                        });
                        return Ok(Some(match pe {
                            Some(p) => self.node_value(p),
                            None => Value::Null,
                        }));
                    }
                    "children" => {
                        let ids: Vec<NodeId> = children
                            .iter()
                            .copied()
                            .filter(|&c| {
                                matches!(
                                    self.dom.borrow().nodes.get(c).map(|n| &n.kind),
                                    Some(NodeKind::Element(_))
                                )
                            })
                            .collect();
                        return Ok(Some(Value::Object(Object::new(ObjKind::NodeList(ids)))));
                    }
                    "childNodes" => {
                        return Ok(Some(Value::Object(Object::new(ObjKind::NodeList(
                            children,
                        )))))
                    }
                    "childElementCount" => {
                        let n = children
                            .iter()
                            .filter(|&&c| {
                                matches!(
                                    self.dom.borrow().nodes.get(c).map(|n| &n.kind),
                                    Some(NodeKind::Element(_))
                                )
                            })
                            .count();
                        return Ok(Some(Value::Number(n as f64)));
                    }
                    "firstChild" => {
                        return Ok(Some(match children.first().copied() {
                            Some(c) => self.node_value(c),
                            None => Value::Null,
                        }))
                    }
                    "lastChild" => {
                        return Ok(Some(match children.last().copied() {
                            Some(c) => self.node_value(c),
                            None => Value::Null,
                        }))
                    }
                    "firstElementChild" => {
                        let c = self.element_child(id, true);
                        return Ok(Some(match c {
                            Some(c) => self.node_value(c),
                            None => Value::Null,
                        }));
                    }
                    "lastElementChild" => {
                        let c = self.element_child(id, false);
                        return Ok(Some(match c {
                            Some(c) => self.node_value(c),
                            None => Value::Null,
                        }));
                    }
                    "nextSibling" | "previousSibling" | "nextElementSibling"
                    | "previousElementSibling" => {
                        let next = name.starts_with("next");
                        let elem = name.ends_with("ElementSibling");
                        let s = self.sibling_of(parent, id, next, elem);
                        return Ok(Some(match s {
                            Some(x) => self.node_value(x),
                            None => Value::Null,
                        }));
                    }
                    "isConnected" => {
                        return Ok(Some(Value::Bool(self.dom.borrow().is_ancestor(0, id))))
                    }
                    "style" => return Ok(Some(self.style_value(id))),
                    "classList" => return Ok(Some(self.classlist_value(id))),
                    _ => {}
                }
                if name.starts_with("on") && name.len() > 2 {
                    return Ok(Some(self.prop_listener_value(id, name)));
                }
                let f = match name {
                    "getAttribute" => Some(native_fn("getAttribute", js_node_get_attribute)),
                    "setAttribute" => Some(native_fn("setAttribute", js_node_set_attribute)),
                    "removeAttribute" => {
                        Some(native_fn("removeAttribute", js_node_remove_attribute))
                    }
                    "hasAttribute" => Some(native_fn("hasAttribute", js_node_has_attribute)),
                    "appendChild" => Some(native_fn("appendChild", js_node_append_child)),
                    "removeChild" => Some(native_fn("removeChild", js_node_remove_child)),
                    "insertBefore" => Some(native_fn("insertBefore", js_node_insert_before)),
                    "remove" => Some(native_fn("remove", js_node_remove)),
                    "append" => Some(native_fn("append", js_node_append)),
                    "addEventListener" => {
                        Some(native_fn("addEventListener", js_add_event_listener))
                    }
                    "removeEventListener" => {
                        Some(native_fn("removeEventListener", js_remove_event_listener))
                    }
                    "querySelector" => Some(native_fn("querySelector", js_node_query_selector)),
                    "querySelectorAll" => {
                        Some(native_fn("querySelectorAll", js_node_query_selector_all))
                    }
                    "getElementsByClassName" => Some(native_fn(
                        "getElementsByClassName",
                        js_node_get_elements_by_class,
                    )),
                    "getElementsByTagName" => Some(native_fn(
                        "getElementsByTagName",
                        js_node_get_elements_by_tag,
                    )),
                    "matches" => Some(native_fn("matches", js_node_matches)),
                    "closest" => Some(native_fn("closest", js_node_closest)),
                    "contains" => Some(native_fn("contains", js_node_contains)),
                    "click" => Some(native_fn("click", js_node_click)),
                    _ => None,
                };
                Ok(f)
            }
            _ => Ok(None),
        }
    }

    fn document_get_member(&mut self, name: &str) -> Result<Option<Value>, JsError> {
        match name {
            "nodeType" => Ok(Some(Value::Number(9.0))),
            "nodeName" => Ok(Some(Value::str("#document"))),
            "title" => {
                let t = self.dom.borrow().title.clone();
                Ok(Some(Value::str(t)))
            }
            "body" => {
                let b = self.dom.borrow().body();
                Ok(Some(self.node_value(b)))
            }
            "head" => {
                let h = self.dom.borrow().find_first("head");
                Ok(Some(match h {
                    Some(x) => self.node_value(x),
                    None => Value::Null,
                }))
            }
            "documentElement" => {
                let h = self.dom.borrow().find_first("html");
                Ok(Some(match h {
                    Some(x) => self.node_value(x),
                    None => Value::Null,
                }))
            }
            "URL" | "documentURI" => Ok(Some(Value::str(self.current_url.clone()))),
            "readyState" => Ok(Some(Value::str("complete"))),
            "cookie" => Ok(Some(Value::str(""))),
            "charset" | "characterSet" => Ok(Some(Value::str("UTF-8"))),
            "getElementById" => Ok(Some(native_fn(
                "getElementById",
                js_document_get_element_by_id,
            ))),
            "querySelector" => Ok(Some(native_fn("querySelector", js_node_query_selector))),
            "querySelectorAll" => Ok(Some(native_fn(
                "querySelectorAll",
                js_node_query_selector_all,
            ))),
            "getElementsByClassName" => Ok(Some(native_fn(
                "getElementsByClassName",
                js_node_get_elements_by_class,
            ))),
            "getElementsByTagName" => Ok(Some(native_fn(
                "getElementsByTagName",
                js_node_get_elements_by_tag,
            ))),
            "createElement" => Ok(Some(native_fn(
                "createElement",
                js_document_create_element,
            ))),
            "createTextNode" => Ok(Some(native_fn(
                "createTextNode",
                js_document_create_text_node,
            ))),
            "addEventListener" => Ok(Some(native_fn("addEventListener", js_add_event_listener))),
            "removeEventListener" => {
                Ok(Some(native_fn("removeEventListener", js_remove_event_listener)))
            }
            _ => {
                if name.starts_with("on") && name.len() > 2 {
                    Ok(Some(self.prop_listener_value(0, name)))
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn nodelist_get_member(
        &mut self,
        ids: &[NodeId],
        o: &Rc<RefCell<Object>>,
        name: &str,
    ) -> Option<Value> {
        let _ = o;
        if name == "length" {
            return Some(Value::Number(ids.len() as f64));
        }
        if let Some(idx) = parse_index(name) {
            return Some(match ids.get(idx) {
                Some(&id) => self.node_value(id),
                None => Value::Undefined,
            });
        }
        match name {
            "item" => Some(native_fn("item", js_nodelist_item)),
            "forEach" => Some(native_fn("forEach", js_nodelist_for_each)),
            _ => None,
        }
    }

    fn style_get_member(&mut self, id: NodeId, name: &str) -> Result<Option<Value>, JsError> {
        match name {
            "cssText" => Ok(Some(Value::str(self.attr_or_empty(id, "style")))),
            "setProperty" => Ok(Some(native_fn("setProperty", js_style_set_property))),
            "getPropertyValue" => Ok(Some(native_fn(
                "getPropertyValue",
                js_style_get_property_value,
            ))),
            "removeProperty" => Ok(Some(native_fn(
                "removeProperty",
                js_style_remove_property,
            ))),
            "toString" | "valueOf" => Ok(None),
            _ => {
                let prop = camel_to_kebab(name);
                let val = get_style_prop(&self.dom.borrow(), id, &prop);
                Ok(Some(Value::str(val)))
            }
        }
    }

    fn classlist_get_member(&mut self, id: NodeId, name: &str) -> Result<Option<Value>, JsError> {
        match name {
            "length" => {
                let n = self.class_list_of(id).len();
                Ok(Some(Value::Number(n as f64)))
            }
            "value" => Ok(Some(Value::str(self.attr_or_empty(id, "class")))),
            "contains" => Ok(Some(native_fn("contains", js_classlist_contains))),
            "add" => Ok(Some(native_fn("add", js_classlist_add))),
            "remove" => Ok(Some(native_fn("remove", js_classlist_remove))),
            "toggle" => Ok(Some(native_fn("toggle", js_classlist_toggle))),
            "replace" => Ok(Some(native_fn("replace", js_classlist_replace))),
            "item" => Ok(Some(native_fn("item", js_classlist_item))),
            "toString" => Ok(Some(native_fn("toString", js_classlist_to_string))),
            _ => {
                if let Some(idx) = parse_index(name) {
                    let classes = self.class_list_of(id);
                    return Ok(Some(match classes.get(idx) {
                        Some(c) => Value::str(c.clone()),
                        None => Value::Undefined,
                    }));
                }
                Ok(None)
            }
        }
    }

    fn event_get_member(
        &mut self,
        ev: &Rc<RefCell<EventData>>,
        name: &str,
    ) -> Result<Option<Value>, JsError> {
        let data = ev.borrow();
        let val = match name {
            "type" => Value::str(data.kind.clone()),
            "target" | "srcElement" => data.target.clone(),
            "currentTarget" => data.current_target.clone(),
            "defaultPrevented" => Value::Bool(data.default_prevented),
            "bubbles" => Value::Bool(data.bubbles),
            "cancelable" => Value::Bool(data.cancelable),
            "clientX" | "pageX" | "screenX" | "x" => Value::Number(data.client_x as f64),
            "clientY" | "pageY" | "screenY" | "y" => Value::Number(data.client_y as f64),
            "returnValue" => Value::Bool(!data.default_prevented),
            "isTrusted" => Value::Bool(true),
            "preventDefault" => native_fn("preventDefault", js_event_prevent_default),
            "stopPropagation" => native_fn("stopPropagation", js_event_stop_propagation),
            "stopImmediatePropagation" => {
                native_fn("stopImmediatePropagation", js_event_stop_immediate)
            }
            _ => return Ok(None),
        };
        Ok(Some(val))
    }

    pub(crate) fn dom_set_member(
        &mut self,
        o: &Rc<RefCell<Object>>,
        name: &str,
        value: Value,
    ) -> Result<bool, JsError> {
        enum K {
            Node(NodeId),
            Doc,
            Style(NodeId),
            ClassList,
            Event(Rc<RefCell<EventData>>),
            Other,
        }
        let k = {
            let b = o.borrow();
            match &b.kind {
                ObjKind::Node(id) => K::Node(*id),
                ObjKind::Document => K::Doc,
                ObjKind::Style(id) => K::Style(*id),
                ObjKind::ClassList(_) => K::ClassList,
                ObjKind::Event(ev) => K::Event(ev.clone()),
                _ => K::Other,
            }
        };
        match k {
            K::Node(id) => self.node_set_member(id, name, value),
            K::Doc => match name {
                "title" => {
                    let s = self.to_string_runtime(&value)?;
                    let mut d = self.dom.borrow_mut();
                    d.title = s.clone();
                    let t = d.find_first("title");
                    if let Some(t) = t {
                        d.set_text_content(t, &s);
                    }
                    Ok(true)
                }
                _ => {
                    if let Some(ev) = name.strip_prefix("on") {
                        self.set_prop_listener(0, ev, value);
                        Ok(true)
                    } else {
                        Ok(false)
                    }
                }
            },
            K::Style(id) => match name {
                "cssText" => {
                    let s = self.to_string_runtime(&value)?;
                    let mut d = self.dom.borrow_mut();
                    if s.trim().is_empty() {
                        d.remove_attribute(id, "style");
                    } else {
                        d.set_attribute(id, "style", &s);
                    }
                    Ok(true)
                }
                "setProperty" | "getPropertyValue" | "removeProperty" => Ok(true),
                _ => {
                    let prop = camel_to_kebab(name);
                    let val = if value.is_nullish() {
                        None
                    } else {
                        let s = self.to_string_runtime(&value)?;
                        if s.trim().is_empty() {
                            None
                        } else {
                            Some(s)
                        }
                    };
                    let mut d = self.dom.borrow_mut();
                    set_style_prop(&mut d, id, &prop, val.as_deref());
                    Ok(true)
                }
            },
            K::ClassList => Ok(true),
            K::Event(ev) => {
                match name {
                    "returnValue" => {
                        if matches!(value, Value::Bool(false)) {
                            let mut e = ev.borrow_mut();
                            if e.cancelable {
                                e.default_prevented = true;
                            }
                        }
                        Ok(true)
                    }
                    "cancelBubble" => {
                        if value.truthy() {
                            ev.borrow_mut().propagation_stopped = true;
                        }
                        Ok(true)
                    }
                    "defaultPrevented" | "currentTarget" | "target" | "type" => Ok(true),
                    _ => Ok(false),
                }
            }
            K::Other => Ok(false),
        }
    }

    fn node_set_member(
        &mut self,
        id: NodeId,
        name: &str,
        value: Value,
    ) -> Result<bool, JsError> {
        let is_text = matches!(
            self.dom.borrow().nodes.get(id).map(|n| &n.kind),
            Some(NodeKind::Text(_))
        );
        if is_text {
            if matches!(name, "textContent" | "nodeValue" | "data") {
                let s = if value.is_nullish() {
                    String::new()
                } else {
                    self.to_string_runtime(&value)?
                };
                let mut d = self.dom.borrow_mut();
                if let Some(n) = d.nodes.get_mut(id) {
                    if let NodeKind::Text(t) = &mut n.kind {
                        *t = s;
                    }
                }
                return Ok(true);
            }
            if let Some(ev) = name.strip_prefix("on") {
                self.set_prop_listener(id, ev, value);
                return Ok(true);
            }
            return Ok(false);
        }
        match name {
            "textContent" | "innerText" => {
                let s = if value.is_nullish() {
                    String::new()
                } else {
                    self.to_string_runtime(&value)?
                };
                self.dom.borrow_mut().set_text_content(id, &s);
                Ok(true)
            }
            "innerHTML" => {
                let s = if value.is_nullish() {
                    String::new()
                } else {
                    self.to_string_runtime(&value)?
                };
                self.dom.borrow_mut().set_inner_html(id, &s);
                Ok(true)
            }
            "id" | "title" | "href" | "src" | "alt" | "type" | "name" | "value"
            | "placeholder" | "action" | "target" | "rel" | "media" | "lang" | "role" => {
                let s = self.to_string_runtime(&value)?;
                self.dom.borrow_mut().set_attribute(id, name, &s);
                Ok(true)
            }
            "className" => {
                let s = self.to_string_runtime(&value)?;
                self.dom.borrow_mut().set_attribute(id, "class", &s);
                Ok(true)
            }
            "checked" | "disabled" | "selected" | "hidden" | "required" | "readOnly" => {
                let attr = if name == "readOnly" { "readonly" } else { name };
                let mut d = self.dom.borrow_mut();
                if value.truthy() {
                    d.set_attribute(id, attr, "");
                } else {
                    d.remove_attribute(id, attr);
                }
                Ok(true)
            }
            "style" => {
                if let Value::Str(s) = &value {
                    self.dom.borrow_mut().set_attribute(id, "style", s);
                } else if value.is_nullish() {
                    self.dom.borrow_mut().remove_attribute(id, "style");
                }
                Ok(true)
            }
            "classList" => Ok(true),
            "tagName" | "nodeName" | "nodeType" | "children" | "childNodes" | "parentNode"
            | "parentElement" | "firstChild" | "lastChild" | "firstElementChild"
            | "lastElementChild" | "nextSibling" | "previousSibling" | "nextElementSibling"
            | "previousElementSibling" => Ok(true),
            _ => {
                if let Some(ev) = name.strip_prefix("on") {
                    self.set_prop_listener(id, ev, value);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Script loading and events
    // ------------------------------------------------------------------

    pub fn run_document_scripts(&mut self) -> ScriptReport {
        let sources: Vec<(NodeId, String)> = self.dom.borrow().script_sources.clone();
        let mut report = ScriptReport::default();
        for (node, src) in sources {
            let meta = {
                let d = self.dom.borrow();
                d.nodes
                    .get(node)
                    .filter(|n| n.tag() == Some("script"))
                    .map(|n| {
                        (
                            n.attr("src").is_some(),
                            n.attr("type").map(|t| t.to_ascii_lowercase()),
                        )
                    })
            };
            let Some((has_src, ty)) = meta else {
                report.skipped += 1;
                continue;
            };
            if has_src {
                report.skipped += 1;
                continue;
            }
            if let Some(t) = ty {
                if !t.is_empty()
                    && !matches!(
                        t.as_str(),
                        "text/javascript"
                            | "application/javascript"
                            | "application/ecmascript"
                            | "text/ecmascript"
                    )
                {
                    report.skipped += 1;
                    continue;
                }
            }
            if src.trim().is_empty() {
                continue;
            }
            report.scripts += 1;
            match self.run_source(&src) {
                Ok(_) => {}
                Err(e) => {
                    report.errors += 1;
                    self.record_error(&e);
                    if e.fatal {
                        break;
                    }
                }
            }
        }
        let d1 = self.dispatch_event(0, "DOMContentLoaded", 0, 0);
        let d2 = self.dispatch_event(0, "load", 0, 0);
        report.errors += d1.errors + d2.errors;
        report
    }

    pub fn dispatch_event(
        &mut self,
        target: NodeId,
        kind: &str,
        client_x: i32,
        client_y: i32,
    ) -> DispatchResult {
        self.steps = DEFAULT_STEP_LIMIT;
        let target_val = self.node_value(target);
        let ev = Rc::new(RefCell::new(EventData {
            kind: kind.to_string(),
            target: target_val.clone(),
            current_target: target_val.clone(),
            default_prevented: false,
            propagation_stopped: false,
            immediate_stopped: false,
            client_x,
            client_y,
            bubbles: kind == "click",
            cancelable: kind == "click",
        }));
        let ev_val = Value::Object(Object::new(ObjKind::Event(ev.clone())));
        let old_event = self.current_event.replace(ev_val.clone());
        let mut path: Vec<NodeId> = Vec::new();
        {
            let d = self.dom.borrow();
            let mut cur = Some(target);
            let mut guard = 0usize;
            while let Some(n) = cur {
                path.push(n);
                guard += 1;
                if guard > 128 {
                    break;
                }
                cur = d.nodes.get(n).and_then(|x| x.parent);
            }
        }
        if path.is_empty() {
            path.push(0);
        }
        let mut invoked = 0usize;
        let mut errors = 0usize;
        let mut messages: Vec<String> = Vec::new();
        let mut fatal = false;
        'outer: for node in path {
            if ev.borrow().propagation_stopped {
                break;
            }
            let cur_val = self.node_value(node);
            ev.borrow_mut().current_target = cur_val.clone();
            let inline_src = {
                let d = self.dom.borrow();
                d.nodes
                    .get(node)
                    .filter(|n| matches!(n.kind, NodeKind::Element(_)))
                    .and_then(|n| {
                        let attr = format!("on{}", kind);
                        n.attr(&attr).map(|s| s.to_string())
                    })
            };
            if let Some(src) = inline_src {
                if !src.trim().is_empty() {
                    match self.run_inline_handler(&src, cur_val, ev_val.clone()) {
                        Ok(v) => {
                            invoked += 1;
                            if matches!(v, Value::Bool(false)) && ev.borrow().cancelable {
                                ev.borrow_mut().default_prevented = true;
                            }
                        }
                        Err(e) => {
                            errors += 1;
                            if messages.len() < 8 {
                                messages.push(e.message.clone());
                            }
                            self.record_error(&e);
                            if e.fatal {
                                fatal = true;
                            }
                        }
                    }
                }
            }
            if fatal {
                break 'outer;
            }
            if !ev.borrow().immediate_stopped {
                let handlers: Vec<Value> = self
                    .listeners
                    .iter()
                    .filter(|l| l.node == node && l.event == kind)
                    .map(|l| l.handler.clone())
                    .collect();
                for h in handlers {
                    if ev.borrow().immediate_stopped || fatal {
                        break;
                    }
                    let cur_val = self.node_value(node);
                    match self.call_value(h, cur_val, vec![ev_val.clone()]) {
                        Ok(_) => invoked += 1,
                        Err(e) => {
                            errors += 1;
                            if messages.len() < 8 {
                                messages.push(e.message.clone());
                            }
                            self.record_error(&e);
                            if e.fatal {
                                fatal = true;
                            }
                        }
                    }
                }
            }
            if fatal {
                break 'outer;
            }
        }
        self.current_event = old_event;
        DispatchResult {
            invoked,
            default_prevented: ev.borrow().default_prevented,
            errors,
            error_messages: messages,
        }
    }
}
