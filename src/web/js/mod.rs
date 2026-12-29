//! Minimal zero-dependency JavaScript interpreter for the built-in browser.
//!
//! Supported subset: `var`/`let`/`const`, functions, closures, arrow
//! functions, objects/arrays, `if`/`else`, `while`, `do..while`, `for`,
//! `for..of`, `for..in`, `try`/`catch`/`finally`, `throw`, template-free
//! strings, the usual operators, and a DOM/event API (`document`, element
//! queries, `textContent`, `innerHTML`, attributes, `style`, `classList`,
//! `addEventListener`, inline `on*` handlers, `console`, `Math`, `JSON`).
//!
//! Deliberately absent: timers, network `fetch`, modules, prototypes/classes,
//! getters/setters, regular expressions, canvas and external script loading.
//! Execution is bounded by a step budget so runaway loops cannot hang the
//! desktop.

#![allow(dead_code)]

pub mod ast;
mod arrays;
mod builtins;
mod dom_api;
mod dom_methods;
mod interp;
mod json;
pub mod lexer;
pub mod parser;
mod strings;
#[cfg(test)]
mod tests;
pub mod value;

pub use dom_api::{DispatchResult, ScriptReport};
pub use interp::JsRuntime;

use alloc::string::String;
use value::Value;

/// Error raised while parsing/executing a script. Non-fatal errors behave like
/// JavaScript exceptions (catchable by `try`/`catch`); fatal errors (step or
/// call-depth limits) cannot be caught and abort the current script.
#[derive(Clone)]
pub struct JsError {
    pub message: String,
    pub value: Option<Value>,
    pub fatal: bool,
}

impl JsError {
    pub fn throw(value: Value) -> Self {
        let message = value.to_string_val();
        Self {
            message,
            value: Some(value),
            fatal: false,
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            value: None,
            fatal: false,
        }
    }

    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            value: None,
            fatal: true,
        }
    }

    pub fn to_value(&self) -> Value {
        if let Some(v) = &self.value {
            return v.clone();
        }
        Value::Object(value::Object::new(value::ObjKind::Error(
            self.message.clone(),
        )))
    }
}

impl core::fmt::Debug for JsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "JsError({})", self.message)
    }
}

pub(crate) fn format_join(args: &[Value], sep: &str, rt: &mut JsRuntime) -> String {
    let mut out = String::new();
    for (i, v) in args.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        match rt.value_to_display_string(v) {
            Ok(s) => out.push_str(&s),
            Err(_) => out.push_str(&v.to_string_val()),
        }
    }
    out
}
