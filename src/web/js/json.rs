//! `Math` and `JSON` builtins for the MiniDesignOS JavaScript runtime.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use super::builtins::arg;
use super::interp::JsRuntime;
use super::value::*;
use super::JsError;

// ---------------------------------------------------------------------------
// Math
// ---------------------------------------------------------------------------

pub(crate) fn math_member(name: &str) -> Option<Value> {
    Some(match name {
        "PI" => Value::Number(3.141_592_653_589_793),
        "E" => Value::Number(2.718_281_828_459_045),
        "LN2" => Value::Number(0.693_147_180_559_945_3),
        "LN10" => Value::Number(2.302_585_092_994_046),
        "LOG2E" => Value::Number(1.442_695_040_888_963_4),
        "LOG10E" => Value::Number(0.434_294_481_903_251_8),
        "SQRT2" => Value::Number(1.414_213_562_373_095_1),
        "SQRT1_2" => Value::Number(0.707_106_781_186_547_6),
        "floor" => native_fn("floor", js_math_floor),
        "ceil" => native_fn("ceil", js_math_ceil),
        "round" => native_fn("round", js_math_round),
        "abs" => native_fn("abs", js_math_abs),
        "trunc" => native_fn("trunc", js_math_trunc),
        "sign" => native_fn("sign", js_math_sign),
        "sqrt" => native_fn("sqrt", js_math_sqrt),
        "pow" => native_fn("pow", js_math_pow),
        "min" => native_fn("min", js_math_min),
        "max" => native_fn("max", js_math_max),
        "random" => native_fn("random", js_math_random),
        "imul" => native_fn("imul", js_math_imul),
        "clz32" => native_fn("clz32", js_math_clz32),
        _ => return None,
    })
}

fn math_arg(rt: &mut JsRuntime, args: &[Value]) -> Result<f64, JsError> {
    let v = arg(args, 0);
    rt.to_number_runtime(&v)
}

fn js_math_floor(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(floor_f64(math_arg(rt, &args)?)))
}

fn js_math_ceil(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(ceil_f64(math_arg(rt, &args)?)))
}

fn js_math_round(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(round_f64(math_arg(rt, &args)?)))
}

fn js_math_abs(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(abs_f64(math_arg(rt, &args)?)))
}

fn js_math_trunc(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(trunc_f64(math_arg(rt, &args)?)))
}

fn js_math_sign(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let n = math_arg(rt, &args)?;
    let r = if is_nan(n) || n == 0.0 {
        n
    } else if n > 0.0 {
        1.0
    } else {
        -1.0
    };
    Ok(Value::Number(r))
}

fn js_math_sqrt(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(sqrt_f64(math_arg(rt, &args)?)))
}

fn js_math_pow(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let a = math_arg(rt, &args)?;
    let b = rt.to_number_runtime(&arg(&args, 1))?;
    Ok(Value::Number(pow_f64(a, b)))
}

fn js_math_min(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let mut best = f64::INFINITY;
    for v in &args {
        let n = rt.to_number_runtime(v)?;
        if is_nan(n) {
            return Ok(Value::Number(f64::NAN));
        }
        if n < best {
            best = n;
        }
    }
    Ok(Value::Number(best))
}

fn js_math_max(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let mut best = f64::NEG_INFINITY;
    for v in &args {
        let n = rt.to_number_runtime(v)?;
        if is_nan(n) {
            return Ok(Value::Number(f64::NAN));
        }
        if n > best {
            best = n;
        }
    }
    Ok(Value::Number(best))
}

fn js_math_random(rt: &mut JsRuntime, _this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let mut x = rt.rng_state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    rt.rng_state = x;
    let val = ((x >> 11) as f64) / 9_007_199_254_740_992.0;
    Ok(Value::Number(val))
}

fn js_math_imul(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let a = to_int32(rt.to_number_runtime(&arg(&args, 0))?);
    let b = to_int32(rt.to_number_runtime(&arg(&args, 1))?);
    Ok(Value::Number(a.wrapping_mul(b) as f64))
}

fn js_math_clz32(rt: &mut JsRuntime, _this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let a = to_uint32(rt.to_number_runtime(&arg(&args, 0))?);
    Ok(Value::Number(a.leading_zeros() as f64))
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

pub(crate) fn js_json_stringify(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let v = arg(&args, 0);
    let mut out = String::new();
    let mut stack: Vec<usize> = Vec::new();
    match stringify_into(rt, &v, &mut out, &mut stack, 0)? {
        true => Ok(Value::str(out)),
        false => Ok(Value::Undefined),
    }
}

fn json_quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn stringify_into(
    rt: &mut JsRuntime,
    v: &Value,
    out: &mut String,
    stack: &mut Vec<usize>,
    depth: usize,
) -> Result<bool, JsError> {
    let _ = rt;
    if depth > 32 {
        return Err(JsError::runtime("RangeError: JSON nesting too deep"));
    }
    match v {
        Value::Undefined | Value::Function(_) => Ok(false),
        Value::Null => {
            out.push_str("null");
            Ok(true)
        }
        Value::Bool(b) => {
            out.push_str(if *b { "true" } else { "false" });
            Ok(true)
        }
        Value::Number(n) => {
            if is_finite(*n) {
                out.push_str(&number_to_string(*n));
            } else {
                out.push_str("null");
            }
            Ok(true)
        }
        Value::Str(s) => {
            json_quote(s, out);
            Ok(true)
        }
        Value::Object(o) => {
            let ptr = Rc::as_ptr(o) as usize;
            if stack.contains(&ptr) {
                return Err(JsError::runtime(
                    "TypeError: Converting circular structure to JSON",
                ));
            }
            stack.push(ptr);
            let kind_info = {
                let b = o.borrow();
                match &b.kind {
                    ObjKind::Array(items) => (0u8, items.clone(), Vec::new()),
                    ObjKind::Plain => (1u8, Vec::new(), b.props.clone()),
                    _ => (2u8, Vec::new(), Vec::new()),
                }
            };
            let res = match kind_info.0 {
                0 => {
                    out.push('[');
                    for (i, item) in kind_info.1.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        let mut tmp = String::new();
                        if stringify_into(rt, item, &mut tmp, stack, depth + 1)? {
                            out.push_str(&tmp);
                        } else {
                            out.push_str("null");
                        }
                    }
                    out.push(']');
                    Ok(true)
                }
                1 => {
                    out.push('{');
                    let mut first = true;
                    for (k, val) in &kind_info.2 {
                        let mut tmp = String::new();
                        if !stringify_into(rt, val, &mut tmp, stack, depth + 1)? {
                            continue;
                        }
                        if !first {
                            out.push(',');
                        }
                        first = false;
                        json_quote(k, out);
                        out.push(':');
                        out.push_str(&tmp);
                    }
                    out.push('}');
                    Ok(true)
                }
                _ => {
                    out.push_str("{}");
                    Ok(true)
                }
            };
            stack.pop();
            res
        }
    }
}

pub(crate) fn js_json_parse(
    rt: &mut JsRuntime,
    _this: Value,
    args: Vec<Value>,
) -> Result<Value, JsError> {
    let text = rt.to_string_runtime(&arg(&args, 0))?;
    let mut p = JsonParser {
        src: &text,
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let v = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(JsError::runtime("SyntaxError: Unexpected trailing JSON data"));
    }
    Ok(v)
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<Value, JsError> {
        self.skip_ws();
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(JsError::runtime("SyntaxError: Unexpected end of JSON input"));
        };
        match b {
            b'"' => Ok(Value::str(self.parse_string()?)),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b't' => self.expect_word("true", Value::Bool(true)),
            b'f' => self.expect_word("false", Value::Bool(false)),
            b'n' => self.expect_word("null", Value::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(JsError::runtime("SyntaxError: Unexpected token in JSON")),
        }
    }

    fn expect_word(&mut self, word: &str, val: Value) -> Result<Value, JsError> {
        if self.src[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(val)
        } else {
            Err(JsError::runtime("SyntaxError: Invalid JSON literal"))
        }
    }

    fn parse_number(&mut self) -> Result<Value, JsError> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(JsError::runtime("SyntaxError: Invalid JSON number"));
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(JsError::runtime("SyntaxError: Invalid JSON number"));
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(JsError::runtime("SyntaxError: Invalid JSON number"));
            }
        }
        let slice = &self.src[start..self.pos];
        let n = slice
            .parse::<f64>()
            .map_err(|_| JsError::runtime("SyntaxError: Invalid JSON number"))?;
        Ok(Value::Number(n))
    }

    fn parse_hex4(&mut self) -> Result<u32, JsError> {
        let mut v = 0u32;
        for _ in 0..4 {
            let Some(&b) = self.bytes.get(self.pos) else {
                return Err(JsError::runtime("SyntaxError: Bad unicode escape in JSON"));
            };
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                b'A'..=b'F' => (b - b'A' + 10) as u32,
                _ => return Err(JsError::runtime("SyntaxError: Bad unicode escape in JSON")),
            };
            v = (v << 4) | d;
            self.pos += 1;
        }
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, JsError> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(JsError::runtime("SyntaxError: Expected string in JSON"));
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err(JsError::runtime("SyntaxError: Unterminated JSON string"));
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{8}'),
                    b'f' => out.push('\u{c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hi = self.parse_hex4()?;
                        let cp = if (0xd800..=0xdbff).contains(&hi) {
                            if self.src[self.pos..].starts_with("\\u") {
                                self.pos += 2;
                                let lo = self.parse_hex4()?;
                                if (0xdc00..=0xdfff).contains(&lo) {
                                    0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                                } else {
                                    0xfffd
                                }
                            } else {
                                0xfffd
                            }
                        } else if (0xdc00..=0xdfff).contains(&hi) {
                            0xfffd
                        } else {
                            hi
                        };
                        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                    }
                    _ => return Err(JsError::runtime("SyntaxError: Bad escape in JSON string")),
                }
                continue;
            }
            if b < 0x20 {
                return Err(JsError::runtime("SyntaxError: Control character in JSON string"));
            }
            if b < 0x80 {
                out.push(b as char);
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().unwrap_or('\u{fffd}');
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(JsError::runtime("SyntaxError: Unterminated JSON string"))
    }

    fn parse_object(&mut self) -> Result<Value, JsError> {
        self.depth += 1;
        if self.depth > 64 {
            return Err(JsError::runtime("RangeError: JSON nesting too deep"));
        }
        self.pos += 1; // {
        let obj = Object::new(ObjKind::Plain);
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Value::Object(obj));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(JsError::runtime("SyntaxError: Expected ':' in JSON object"));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            obj.borrow_mut().set_prop(&key, val);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(JsError::runtime("SyntaxError: Expected ',' or '}' in JSON object")),
            }
        }
        self.depth -= 1;
        Ok(Value::Object(obj))
    }

    fn parse_array(&mut self) -> Result<Value, JsError> {
        self.depth += 1;
        if self.depth > 64 {
            return Err(JsError::runtime("RangeError: JSON nesting too deep"));
        }
        self.pos += 1; // [
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(Value::Object(Object::new(ObjKind::Array(items))));
        }
        loop {
            let val = self.parse_value()?;
            items.push(val);
            if items.len() > 5000 {
                return Err(JsError::runtime("RangeError: JSON array too large"));
            }
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(JsError::runtime("SyntaxError: Expected ',' or ']' in JSON array")),
            }
        }
        self.depth -= 1;
        Ok(Value::Object(Object::new(ObjKind::Array(items))))
    }
}
