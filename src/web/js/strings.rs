//! String and Number methods for the MiniDesignOS JavaScript runtime.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::builtins::{arg, parse_index};
use super::interp::JsRuntime;
use super::value::*;
use super::JsError;

pub(crate) fn string_member(s: &Rc<String>, name: &str) -> Value {
    if name == "length" {
        return Value::Number(s.chars().count() as f64);
    }
    if let Some(idx) = parse_index(name) {
        if let Some(c) = s.chars().nth(idx) {
            return Value::str(c.to_string());
        }
        return Value::Undefined;
    }
    match name {
        "charAt" => native_fn("charAt", js_str_char_at),
        "charCodeAt" => native_fn("charCodeAt", js_str_char_code_at),
        "codePointAt" => native_fn("codePointAt", js_str_code_point_at),
        "at" => native_fn("at", js_str_at),
        "indexOf" => native_fn("indexOf", js_str_index_of),
        "lastIndexOf" => native_fn("lastIndexOf", js_str_last_index_of),
        "includes" => native_fn("includes", js_str_includes),
        "startsWith" => native_fn("startsWith", js_str_starts_with),
        "endsWith" => native_fn("endsWith", js_str_ends_with),
        "slice" => native_fn("slice", js_str_slice),
        "substring" => native_fn("substring", js_str_substring),
        "substr" => native_fn("substr", js_str_substr),
        "toUpperCase" | "toLocaleUpperCase" => native_fn("toUpperCase", js_str_to_upper),
        "toLowerCase" | "toLocaleLowerCase" => native_fn("toLowerCase", js_str_to_lower),
        "trim" => native_fn("trim", js_str_trim),
        "trimStart" | "trimLeft" => native_fn("trimStart", js_str_trim_start),
        "trimEnd" | "trimRight" => native_fn("trimEnd", js_str_trim_end),
        "split" => native_fn("split", js_str_split),
        "replace" => native_fn("replace", js_str_replace),
        "replaceAll" => native_fn("replaceAll", js_str_replace_all),
        "repeat" => native_fn("repeat", js_str_repeat),
        "concat" => native_fn("concat", js_str_concat),
        "padStart" => native_fn("padStart", js_str_pad_start),
        "padEnd" => native_fn("padEnd", js_str_pad_end),
        "toString" | "valueOf" => native_fn("toString", js_str_value_of),
        _ => Value::Undefined,
    }
}

pub(crate) fn number_member(name: &str) -> Value {
    match name {
        "toString" => native_fn("toString", js_num_to_string),
        "toFixed" => native_fn("toFixed", js_num_to_fixed),
        "valueOf" => native_fn("valueOf", js_num_value_of),
        _ => Value::Undefined,
    }
}

fn to_int(n: f64) -> i64 {
    if is_nan(n) {
        0
    } else {
        trunc_f64(n) as i64
    }
}

fn clamp_from(idx: i64, len: usize) -> usize {
    if idx < 0 {
        0
    } else if idx as usize > len {
        len
    } else {
        idx as usize
    }
}

fn clamp_slice_idx(idx: i64, len: usize) -> usize {
    if idx < 0 {
        let v = len as i64 + idx;
        if v < 0 {
            0
        } else {
            v as usize
        }
    } else if idx as usize > len {
        len
    } else {
        idx as usize
    }
}

fn chars_of(rt: &mut JsRuntime, this: &Value) -> Result<Vec<char>, JsError> {
    let s = rt.to_string_runtime(this)?;
    Ok(s.chars().collect())
}

fn find_chars(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return if from <= hay.len() {
            Some(from.min(hay.len()))
        } else {
            None
        };
    }
    if from > hay.len() || needle.len() > hay.len() {
        return None;
    }
    let mut i = from;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()] == *needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn js_str_char_at(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    Ok(Value::str(match chars.get(clamp_from(i, chars.len())).filter(|_| i >= 0) {
        Some(c) => c.to_string(),
        None => String::new(),
    }))
}

fn js_str_char_code_at(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    if i >= 0 {
        if let Some(c) = chars.get(i as usize) {
            return Ok(Value::Number(*c as u32 as f64));
        }
    }
    Ok(Value::Number(f64::NAN))
}

fn js_str_code_point_at(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    js_str_char_code_at(rt, this, args)
}

fn js_str_at(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    let idx = if i < 0 { chars.len() as i64 + i } else { i };
    if idx < 0 {
        return Ok(Value::Undefined);
    }
    Ok(match chars.get(idx as usize) {
        Some(c) => Value::str(c.to_string()),
        None => Value::Undefined,
    })
}

fn js_str_index_of(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let hays = rt.to_string_runtime(&this)?;
    let needle = rt.to_string_runtime(&arg(&args, 0))?;
    let from_val = arg(&args, 1);
    let from = if from_val.is_undefined() {
        0
    } else {
        to_int(rt.to_number_runtime(&from_val)?)
    };
    let hay: Vec<char> = hays.chars().collect();
    let nd: Vec<char> = needle.chars().collect();
    let start = clamp_from(from, hay.len());
    match find_chars(&hay, &nd, start) {
        Some(pos) => Ok(Value::Number(pos as f64)),
        None => Ok(Value::Number(-1.0)),
    }
}

fn js_str_last_index_of(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let hays = rt.to_string_runtime(&this)?;
    let needle = rt.to_string_runtime(&arg(&args, 0))?;
    let from_val = arg(&args, 1);
    let hay: Vec<char> = hays.chars().collect();
    let nd: Vec<char> = needle.chars().collect();
    let from = if from_val.is_undefined() {
        hay.len()
    } else {
        clamp_from(to_int(rt.to_number_runtime(&from_val)?), hay.len())
    };
    if nd.is_empty() {
        return Ok(Value::Number(from as f64));
    }
    if nd.len() > hay.len() {
        return Ok(Value::Number(-1.0));
    }
    let max_start = from.min(hay.len() - nd.len());
    let mut i = max_start as i64;
    while i >= 0 {
        let idx = i as usize;
        if hay[idx..idx + nd.len()] == nd[..] {
            return Ok(Value::Number(idx as f64));
        }
        i -= 1;
    }
    Ok(Value::Number(-1.0))
}

fn js_str_includes(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let r = js_str_index_of(rt, this, args)?;
    Ok(Value::Bool(matches!(r, Value::Number(n) if n >= 0.0)))
}

fn js_str_starts_with(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let hay: Vec<char> = chars_of(rt, &this)?;
    let nd: Vec<char> = rt.to_string_runtime(&arg(&args, 0))?.chars().collect();
    let pos_val = arg(&args, 1);
    let pos = if pos_val.is_undefined() {
        0
    } else {
        clamp_from(to_int(rt.to_number_runtime(&pos_val)?), hay.len())
    };
    let ok = pos + nd.len() <= hay.len() && hay[pos..pos + nd.len()] == nd[..];
    Ok(Value::Bool(ok))
}

fn js_str_ends_with(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let hay: Vec<char> = chars_of(rt, &this)?;
    let nd: Vec<char> = rt.to_string_runtime(&arg(&args, 0))?.chars().collect();
    let end_val = arg(&args, 1);
    let end = if end_val.is_undefined() {
        hay.len()
    } else {
        clamp_from(to_int(rt.to_number_runtime(&end_val)?), hay.len())
    };
    let ok = nd.len() <= end && hay[end - nd.len()..end] == nd[..];
    Ok(Value::Bool(ok))
}

fn js_str_slice(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let len = chars.len();
    let start_val = arg(&args, 0);
    let start_idx = if start_val.is_undefined() {
        0
    } else {
        clamp_slice_idx(to_int(rt.to_number_runtime(&start_val)?), len)
    };
    let end_val = arg(&args, 1);
    let end_idx = if end_val.is_undefined() {
        len
    } else {
        clamp_slice_idx(to_int(rt.to_number_runtime(&end_val)?), len)
    };
    if start_idx >= end_idx {
        return Ok(Value::str(""));
    }
    let out: String = chars[start_idx..end_idx].iter().collect();
    Ok(Value::str(out))
}

fn js_str_substring(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let len = chars.len();
    let start_val = arg(&args, 0);
    let mut start = if start_val.is_undefined() {
        0
    } else {
        clamp_from(to_int(rt.to_number_runtime(&start_val)?), len)
    };
    let end_val = arg(&args, 1);
    let mut end = if end_val.is_undefined() {
        len
    } else {
        clamp_from(to_int(rt.to_number_runtime(&end_val)?), len)
    };
    if start > end {
        core::mem::swap(&mut start, &mut end);
    }
    let out: String = chars[start..end].iter().collect();
    Ok(Value::str(out))
}

fn js_str_substr(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars = chars_of(rt, &this)?;
    let len = chars.len();
    let start_val = arg(&args, 0);
    let start = if start_val.is_undefined() {
        0
    } else {
        clamp_slice_idx(to_int(rt.to_number_runtime(&start_val)?), len)
    };
    let count_val = arg(&args, 1);
    let count = if count_val.is_undefined() {
        len - start
    } else {
        to_int(rt.to_number_runtime(&count_val)?).max(0) as usize
    };
    let end = (start + count).min(len);
    let out: String = chars[start..end].iter().collect();
    Ok(Value::str(out))
}

fn js_str_to_upper(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s.to_uppercase()))
}

fn js_str_to_lower(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s.to_lowercase()))
}

fn js_str_trim(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s.trim().to_string()))
}

fn js_str_trim_start(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s.trim_start().to_string()))
}

fn js_str_trim_end(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s.trim_end().to_string()))
}

fn js_str_split(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let chars: Vec<char> = chars_of(rt, &this)?;
    let mut limit = usize::MAX;
    let limit_val = arg(&args, 1);
    if !limit_val.is_undefined() {
        let n = to_int(rt.to_number_runtime(&limit_val)?);
        limit = if n <= 0 { 0 } else { n as usize };
    }
    let mut parts: Vec<String> = Vec::new();
    let sep_val = arg(&args, 0);
    if sep_val.is_undefined() {
        if limit > 0 {
            parts.push(chars.iter().collect());
        }
    } else {
        let sep: Vec<char> = rt.to_string_runtime(&sep_val)?.chars().collect();
        if sep.is_empty() {
            for c in &chars {
                if parts.len() >= limit {
                    break;
                }
                parts.push(c.to_string());
            }
        } else {
            let mut pos = 0usize;
            loop {
                if parts.len() >= limit {
                    break;
                }
                match find_chars(&chars, &sep, pos) {
                    Some(idx) => {
                        parts.push(chars[pos..idx].iter().collect());
                        pos = idx + sep.len();
                    }
                    None => {
                        parts.push(chars[pos..].iter().collect());
                        break;
                    }
                }
                if parts.len() >= 1000 {
                    break;
                }
            }
        }
    }
    if parts.len() > limit {
        parts.truncate(limit);
    }
    let values = parts.into_iter().map(Value::str).collect();
    Ok(Value::Object(Object::new(ObjKind::Array(values))))
}

fn replacement_string(
    rt: &mut JsRuntime,
    repl: &Value,
    matched: &str,
    index: usize,
    whole: &str,
) -> Result<String, JsError> {
    if matches!(repl, Value::Function(_)) {
        let r = rt.call_value(
            repl.clone(),
            Value::Undefined,
            vec![Value::str(matched), Value::Number(index as f64), Value::str(whole)],
        )?;
        return rt.to_string_runtime(&r);
    }
    rt.to_string_runtime(repl)
}

fn js_str_replace(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let whole_str = rt.to_string_runtime(&this)?;
    let chars: Vec<char> = whole_str.chars().collect();
    let search: Vec<char> = rt.to_string_runtime(&arg(&args, 0))?.chars().collect();
    let repl = arg(&args, 1);
    let Some(pos) = find_chars(&chars, &search, 0) else {
        return Ok(Value::str(whole_str));
    };
    let matched: String = search.iter().collect();
    let r = replacement_string(rt, &repl, &matched, pos, &whole_str)?;
    let mut out: String = chars[..pos].iter().collect();
    out.push_str(&r);
    out.extend(chars[pos + search.len()..].iter());
    Ok(Value::str(out))
}

fn js_str_replace_all(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let whole_str = rt.to_string_runtime(&this)?;
    let chars: Vec<char> = whole_str.chars().collect();
    let search: Vec<char> = rt.to_string_runtime(&arg(&args, 0))?.chars().collect();
    let repl = arg(&args, 1);
    let mut out = String::new();
    if search.is_empty() {
        for (i, c) in chars.iter().enumerate() {
            let r = replacement_string(rt, &repl, "", i, &whole_str)?;
            out.push_str(&r);
            out.push(*c);
        }
        let r = replacement_string(rt, &repl, "", chars.len(), &whole_str)?;
        out.push_str(&r);
        return Ok(Value::str(out));
    }
    let matched: String = search.iter().collect();
    let mut pos = 0usize;
    let mut count = 0usize;
    while let Some(idx) = find_chars(&chars, &search, pos) {
        out.extend(chars[pos..idx].iter());
        let r = replacement_string(rt, &repl, &matched, idx, &whole_str)?;
        out.push_str(&r);
        pos = idx + search.len();
        count += 1;
        if count > 2000 {
            break;
        }
    }
    out.extend(chars[pos..].iter());
    Ok(Value::str(out))
}

fn js_str_repeat(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    let n = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    if n < 0 || n > 1000 {
        return Err(JsError::runtime("RangeError: Invalid count value"));
    }
    let count = n as usize;
    if s.len().saturating_mul(count) > 100_000 {
        return Err(JsError::runtime("RangeError: repeat result too large"));
    }
    let mut out = String::new();
    for _ in 0..count {
        out.push_str(&s);
    }
    Ok(Value::str(out))
}

fn js_str_concat(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let mut out = rt.to_string_runtime(&this)?;
    for a in &args {
        out.push_str(&rt.to_string_runtime(a)?);
    }
    Ok(Value::str(out))
}

fn js_str_pad(rt: &mut JsRuntime, this: Value, args: Vec<Value>, start: bool) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    let chars: Vec<char> = s.chars().collect();
    let target = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    if target <= chars.len() as i64 {
        return Ok(Value::str(s));
    }
    if target > 10000 {
        return Err(JsError::runtime("RangeError: pad target too large"));
    }
    let pad_val = arg(&args, 1);
    let pad_str = if pad_val.is_undefined() {
        " ".to_string()
    } else {
        rt.to_string_runtime(&pad_val)?
    };
    let pad_chars: Vec<char> = pad_str.chars().collect();
    if pad_chars.is_empty() {
        return Ok(Value::str(s));
    }
    let need = target as usize - chars.len();
    let mut fill = String::new();
    for i in 0..need {
        fill.push(pad_chars[i % pad_chars.len()]);
    }
    let out = if start {
        format!("{}{}", fill, s)
    } else {
        format!("{}{}", s, fill)
    };
    Ok(Value::str(out))
}

fn js_str_pad_start(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    js_str_pad(rt, this, args, true)
}

fn js_str_pad_end(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    js_str_pad(rt, this, args, false)
}

fn js_str_value_of(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let s = rt.to_string_runtime(&this)?;
    Ok(Value::str(s))
}

// ---------------------------------------------------------------------------
// Number methods
// ---------------------------------------------------------------------------

fn js_num_to_string(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let n = rt.to_number_runtime(&this)?;
    let radix_val = arg(&args, 0);
    if radix_val.is_undefined() {
        return Ok(Value::str(number_to_string(n)));
    }
    let r = to_int(rt.to_number_runtime(&radix_val)?);
    if !(2..=36).contains(&r) {
        return Err(JsError::runtime("RangeError: toString() radix must be between 2 and 36"));
    }
    Ok(Value::str(number_to_radix(n, r as u32)))
}

fn number_to_radix(n: f64, radix: u32) -> String {
    if is_nan(n) {
        return "NaN".to_string();
    }
    if !is_finite(n) {
        return if n > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if n == 0.0 {
        return "0".to_string();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let neg = n < 0.0;
    let mut v = abs_f64(n);
    let mut int_part = trunc_f64(v);
    let mut frac = v - int_part;
    let mut int_digits: Vec<char> = Vec::new();
    if int_part == 0.0 {
        int_digits.push('0');
    } else {
        let mut guard = 0;
        while int_part >= 1.0 && guard < 128 {
            let d = fmod_f64(int_part, radix as f64) as usize;
            int_digits.push(DIGITS[d.min(35)] as char);
            int_part = floor_f64(int_part / radix as f64);
            guard += 1;
        }
        int_digits.reverse();
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.extend(int_digits);
    if frac > 0.0 {
        out.push('.');
        for _ in 0..12 {
            frac *= radix as f64;
            let d = floor_f64(frac) as usize;
            out.push(DIGITS[d.min(35)] as char);
            frac -= d as f64;
            if frac <= 0.0 {
                break;
            }
        }
        while out.ends_with('0') {
            out.pop();
        }
        if out.ends_with('.') {
            out.pop();
        }
    }
    let _ = &mut v;
    out
}

fn js_num_to_fixed(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let n = rt.to_number_runtime(&this)?;
    let digits_val = arg(&args, 0);
    let digits = if digits_val.is_undefined() {
        0
    } else {
        let d = to_int(rt.to_number_runtime(&digits_val)?);
        if !(0..=20).contains(&d) {
            return Err(JsError::runtime("RangeError: toFixed() digits argument out of range"));
        }
        d as usize
    };
    Ok(Value::str(number_to_fixed(n, digits)))
}

fn js_num_value_of(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    Ok(Value::Number(rt.to_number_runtime(&this)?))
}
