//! Values, objects, environments and numeric/string conversions for the
//! MiniDesignOS JavaScript subset.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt::Write as _;

use super::ast::Stmt;
use super::{JsError, JsRuntime};
use crate::web::dom::NodeId;

pub type Env = Rc<RefCell<Scope>>;
pub type NativeFn = fn(&mut JsRuntime, Value, Vec<Value>) -> Result<Value, JsError>;

#[derive(Clone)]
pub struct Binding {
    pub value: Value,
    pub is_const: bool,
}

pub struct Scope {
    pub vars: Vec<(String, Binding)>,
    pub parent: Option<Env>,
    pub is_function: bool,
    pub is_global: bool,
}

impl Scope {
    pub fn new(parent: Option<Env>, is_function: bool, is_global: bool) -> Env {
        Rc::new(RefCell::new(Self {
            vars: Vec::new(),
            parent,
            is_function,
            is_global,
        }))
    }
}

#[derive(Clone)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(Rc<String>),
    Object(Rc<RefCell<Object>>),
    Function(Rc<Function>),
}

pub struct Object {
    pub props: Vec<(String, Value)>,
    pub kind: ObjKind,
}

pub enum ObjKind {
    Plain,
    Array(Vec<Value>),
    Node(NodeId),
    NodeList(Vec<NodeId>),
    Style(NodeId),
    ClassList(NodeId),
    Console,
    Math,
    Json,
    Window,
    Document,
    Location,
    Event(Rc<RefCell<EventData>>),
    Error(String),
}

pub struct EventData {
    pub kind: String,
    pub target: Value,
    pub current_target: Value,
    pub default_prevented: bool,
    pub propagation_stopped: bool,
    pub immediate_stopped: bool,
    pub client_x: i32,
    pub client_y: i32,
    pub bubbles: bool,
    pub cancelable: bool,
}

pub struct Function {
    pub name: String,
    pub params: Vec<String>,
    pub body: Rc<Vec<Stmt>>,
    pub env: Option<Env>,
    pub is_arrow: bool,
    pub lexical_this: Option<Value>,
    pub native: Option<NativeFn>,
    pub props: RefCell<Vec<(String, Value)>>,
}

impl Function {
    pub fn prop(&self, name: &str) -> Option<Value> {
        self.props
            .borrow()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    pub fn set_prop(&self, name: &str, value: Value) {
        let mut props = self.props.borrow_mut();
        if let Some(entry) = props.iter_mut().find(|(k, _)| k == name) {
            entry.1 = value;
        } else {
            props.push((name.to_string(), value));
        }
    }
}

impl Object {
    pub fn new(kind: ObjKind) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            props: Vec::new(),
            kind,
        }))
    }

    pub fn prop(&self, name: &str) -> Option<Value> {
        self.props
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    pub fn set_prop(&mut self, name: &str, value: Value) {
        if let Some(entry) = self.props.iter_mut().find(|(k, _)| k == name) {
            entry.1 = value;
        } else {
            self.props.push((name.to_string(), value));
        }
    }

    pub fn remove_prop(&mut self, name: &str) -> bool {
        let before = self.props.len();
        self.props.retain(|(k, _)| k != name);
        self.props.len() != before
    }
}

impl Value {
    pub fn str(s: impl Into<String>) -> Self {
        Value::Str(Rc::new(s.into()))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }

    pub fn is_nullish(&self) -> bool {
        matches!(self, Value::Undefined | Value::Null)
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !is_nan(*n),
            Value::Str(s) => !s.is_empty(),
            Value::Object(_) | Value::Function(_) => true,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Null => "object",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Object(o) => match o.borrow().kind {
                ObjKind::Array(_) => "object",
                ObjKind::Event(_) => "object",
                _ => "object",
            },
            Value::Function(_) => "function",
        }
    }

    pub fn to_number(&self) -> f64 {
        match self {
            Value::Undefined => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Number(n) => *n,
            Value::Str(s) => string_to_number(s),
            Value::Object(_) | Value::Function(_) => string_to_number(&self.to_string_val()),
        }
    }

    pub fn to_string_val(&self) -> String {
        match self {
            Value::Undefined => "undefined".to_string(),
            Value::Null => "null".to_string(),
            Value::Bool(b) => {
                if *b {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            Value::Number(n) => number_to_string(*n),
            Value::Str(s) => (**s).clone(),
            Value::Function(f) => {
                if f.native.is_some() {
                    format!("function {}() {{ [native code] }}", f.name)
                } else if f.name.is_empty() {
                    "function () { ... }".to_string()
                } else {
                    format!("function {}() {{ ... }}", f.name)
                }
            }
            Value::Object(o) => {
                let obj = o.borrow();
                match &obj.kind {
                    ObjKind::Array(items) => array_join(items, ","),
                    ObjKind::Error(msg) => format!("Error: {}", msg),
                    ObjKind::Node(id) => {
                        let _ = id;
                        "[object HTMLElement]".to_string()
                    }
                    ObjKind::Document => "[object HTMLDocument]".to_string(),
                    ObjKind::Window => "[object Window]".to_string(),
                    ObjKind::Location => "[object Location]".to_string(),
                    ObjKind::Event(ev) => format!("[object Event: {}]", ev.borrow().kind),
                    ObjKind::NodeList(ids) => {
                        let mut out = String::new();
                        out.push('[');
                        for (i, id) in ids.iter().enumerate() {
                            if i > 0 {
                                out.push(',');
                            }
                            let _ = write!(out, "HTMLNode({})", id);
                        }
                        out.push(']');
                        out
                    }
                    _ => "[object Object]".to_string(),
                }
            }
        }
    }

    pub fn strict_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Undefined) => true,
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Object(a), Value::Object(b)) => Rc::ptr_eq(a, b),
            (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    pub fn loose_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undefined, Value::Null) | (Value::Null, Value::Undefined) => true,
            (Value::Bool(a), _) => Value::Number(if *a { 1.0 } else { 0.0 }).loose_eq(other),
            (_, Value::Bool(b)) => self.loose_eq(&Value::Number(if *b { 1.0 } else { 0.0 })),
            (Value::Number(a), Value::Str(b)) => *a == string_to_number(b),
            (Value::Str(a), Value::Number(b)) => string_to_number(a) == *b,
            (Value::Null | Value::Undefined, _) | (_, Value::Null | Value::Undefined) => false,
            (Value::Number(_), Value::Object(_))
            | (Value::Number(_), Value::Function(_))
            | (Value::Str(_), Value::Object(_))
            | (Value::Str(_), Value::Function(_)) => {
                if matches!(self, Value::Number(_)) {
                    self.to_number() == other.to_number()
                } else {
                    self.loose_eq(&Value::str(other.to_string_val()))
                }
            }
            (Value::Object(_), Value::Number(_))
            | (Value::Function(_), Value::Number(_))
            | (Value::Object(_), Value::Str(_))
            | (Value::Function(_), Value::Str(_)) => other.loose_eq(self),
            _ => self.strict_eq(other),
        }
    }
}

pub fn array_join(items: &[Value], sep: &str) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        if item.is_nullish() {
            continue;
        }
        out.push_str(&item.to_string_val());
    }
    out
}

// ---------------------------------------------------------------------------
// f64 helpers (no libm: these run in a no_std soft-float kernel).
// ---------------------------------------------------------------------------

pub fn is_nan(n: f64) -> bool {
    n != n
}

pub fn is_finite(n: f64) -> bool {
    (n.to_bits() & 0x7ff0_0000_0000_0000) != 0x7ff0_0000_0000_0000
}

pub fn abs_f64(n: f64) -> f64 {
    f64::from_bits(n.to_bits() & 0x7fff_ffff_ffff_ffff)
}

pub fn trunc_f64(n: f64) -> f64 {
    if !is_finite(n) || abs_f64(n) >= 9_007_199_254_740_992.0 {
        return n;
    }
    (n as i64) as f64
}

pub fn floor_f64(n: f64) -> f64 {
    let t = trunc_f64(n);
    if n < 0.0 && t != n {
        t - 1.0
    } else {
        t
    }
}

pub fn ceil_f64(n: f64) -> f64 {
    let t = trunc_f64(n);
    if n > 0.0 && t != n {
        t + 1.0
    } else {
        t
    }
}

pub fn round_f64(n: f64) -> f64 {
    if !is_finite(n) {
        return n;
    }
    let f = floor_f64(n + 0.5);
    if f == 0.0 && n < 0.0 {
        -0.0
    } else {
        f
    }
}

pub fn sqrt_f64(n: f64) -> f64 {
    if is_nan(n) || n < 0.0 {
        return f64::NAN;
    }
    if n == 0.0 || n.to_bits() & 0x7ff0_0000_0000_0000 == 0x7ff0_0000_0000_0000 {
        return n;
    }
    let mut x = f64::from_bits((n.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
    if !is_finite(x) || x <= 0.0 {
        x = n;
    }
    for _ in 0..8 {
        x = 0.5 * (x + n / x);
    }
    x
}

pub fn pow_f64(base: f64, exp: f64) -> f64 {
    if is_nan(exp) {
        return f64::NAN;
    }
    if exp == 0.0 {
        return 1.0;
    }
    if exp == 0.5 {
        return sqrt_f64(base);
    }
    if exp == -0.5 {
        return 1.0 / sqrt_f64(base);
    }
    if is_nan(base) {
        return f64::NAN;
    }
    if !is_finite(exp) {
        let a = abs_f64(base);
        if a == 1.0 {
            return f64::NAN;
        }
        if (a > 1.0) == (exp > 0.0) {
            return f64::INFINITY;
        }
        return 0.0;
    }
    if trunc_f64(exp) != exp || abs_f64(exp) > 4096.0 {
        // Fractional exponents need libm; keep the subset predictable.
        return f64::NAN;
    }
    let mut e = exp as i64;
    let negative = e < 0;
    if negative {
        e = -e;
    }
    let mut result = 1.0f64;
    let mut factor = base;
    while e > 0 {
        if e & 1 == 1 {
            result *= factor;
        }
        factor *= factor;
        e >>= 1;
    }
    if negative {
        1.0 / result
    } else {
        result
    }
}

pub fn fmod_f64(a: f64, b: f64) -> f64 {
    if is_nan(a) || is_nan(b) || !is_finite(a) || b == 0.0 {
        return f64::NAN;
    }
    if !is_finite(b) {
        return a;
    }
    a - trunc_f64(a / b) * b
}

pub fn to_int32(n: f64) -> i32 {
    if !is_finite(n) || n == 0.0 {
        return 0;
    }
    let t = trunc_f64(n);
    let m = fmod_f64(t, 4_294_967_296.0);
    let m = if m < 0.0 { m + 4_294_967_296.0 } else { m };
    (m as u32) as i32
}

pub fn to_uint32(n: f64) -> u32 {
    to_int32(n) as u32
}

pub fn number_to_string(n: f64) -> String {
    if is_nan(n) {
        return "NaN".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if !is_finite(n) {
        return if n > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if trunc_f64(n) == n && abs_f64(n) < 9_007_199_254_740_992.0 {
        return format!("{}", n as i64);
    }
    let mut out = String::new();
    let _ = write!(out, "{}", n);
    out
}

pub fn number_to_fixed(n: f64, digits: usize) -> String {
    if is_nan(n) {
        return "NaN".to_string();
    }
    if !is_finite(n) {
        return number_to_string(n);
    }
    let d = digits.min(20);
    let mut out = String::new();
    let value = if abs_f64(n) < 10_000_000_000_000_000.0 {
        // Round ourselves so -0.0 never prints a sign.
        let scale = pow10(d);
        let scaled = round_f64(n * scale);
        let adjusted = if scaled == 0.0 { 0.0 } else { scaled / scale };
        adjusted
    } else {
        n
    };
    let _ = write!(out, "{:.*}", d, value);
    if out.starts_with("-0") && out[1..].chars().all(|c| c == '0' || c == '.') {
        out.remove(0);
    }
    out
}

pub fn pow10(n: usize) -> f64 {
    let mut r = 1.0f64;
    for _ in 0..n.min(22) {
        r *= 10.0;
    }
    r
}

pub fn string_to_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return u64::from_str_radix(hex, 16)
                .map(|v| v as f64)
                .unwrap_or(f64::NAN);
        }
        return f64::NAN;
    }
    if let Some(bin) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        if !bin.is_empty() && bin.bytes().all(|b| b == b'0' || b == b'1') {
            return u64::from_str_radix(bin, 2)
                .map(|v| v as f64)
                .unwrap_or(f64::NAN);
        }
        return f64::NAN;
    }
    if let Some(oct) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        if !oct.is_empty() && oct.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return u64::from_str_radix(oct, 8)
                .map(|v| v as f64)
                .unwrap_or(f64::NAN);
        }
        return f64::NAN;
    }
    // Reject Rust-specific spellings such as "inf" / "NaN" mixed with junk.
    let lower = t.to_ascii_lowercase();
    if lower == "nan" || lower == "+nan" || lower == "-nan" {
        return f64::NAN;
    }
    if lower.contains("inf") || lower.contains("nan") || t.contains('_') {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// Parse a leading numeric prefix for `parseFloat`.
pub fn parse_float_prefix(s: &str) -> f64 {
    let t = s.trim_start();
    if t.starts_with("Infinity") || t.starts_with("+Infinity") {
        return f64::INFINITY;
    }
    if t.starts_with("-Infinity") {
        return f64::NEG_INFINITY;
    }
    let bytes = t.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let start_digits = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let mut has_digits = i > start_digits;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_digits = has_digits || i > frac_start;
    }
    if !has_digits {
        return f64::NAN;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let save = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            i = save;
        }
    }
    t[..i].parse::<f64>().unwrap_or(f64::NAN)
}

pub fn parse_int_radix(s: &str, radix: u32) -> f64 {
    let mut t = s.trim_start();
    let mut negative = false;
    if let Some(rest) = t.strip_prefix('-') {
        negative = true;
        t = rest;
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest;
    }
    let mut radix = radix;
    if radix == 0 {
        if t.starts_with("0x") || t.starts_with("0X") {
            radix = 16;
            t = &t[2..];
        } else if t.starts_with("0b") || t.starts_with("0B") {
            radix = 2;
            t = &t[2..];
        } else if t.starts_with("0o") || t.starts_with("0O") {
            radix = 8;
            t = &t[2..];
        } else {
            radix = 10;
        }
    } else if (radix == 16) && (t.starts_with("0x") || t.starts_with("0X")) {
        t = &t[2..];
    }
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let mut value = 0.0f64;
    let mut count = 0usize;
    for ch in t.chars() {
        let Some(digit) = ch.to_digit(radix) else { break };
        value = value * radix as f64 + digit as f64;
        count += 1;
        if count > 512 {
            break;
        }
    }
    if count == 0 {
        return f64::NAN;
    }
    if negative {
        -value
    } else {
        value
    }
}

pub fn truthy(v: &Value) -> bool {
    v.truthy()
}

pub fn empty_function(name: &str, native: NativeFn) -> Value {
    Value::Function(Rc::new(Function {
        name: name.to_string(),
        params: Vec::new(),
        body: Rc::new(Vec::new()),
        env: None,
        is_arrow: false,
        lexical_this: None,
        native: Some(native),
        props: RefCell::new(Vec::new()),
    }))
}

pub fn native_fn(name: &str, native: NativeFn) -> Value {
    empty_function(name, native)
}

pub fn make_native(name: &str, params: &[&str], native: NativeFn) -> Value {
    Value::Function(Rc::new(Function {
        name: name.to_string(),
        params: params.iter().map(|s| s.to_string()).collect(),
        body: Rc::new(Vec::new()),
        env: None,
        is_arrow: false,
        lexical_this: None,
        native: Some(native),
        props: RefCell::new(Vec::new()),
    }))
}
