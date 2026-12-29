//! Array methods for the MiniDesignOS JavaScript runtime.

use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::builtins::arg;
use super::interp::JsRuntime;
use super::value::*;
use super::JsError;

pub(crate) fn array_member(name: &str) -> Option<Value> {
    Some(match name {
        "push" => native_fn("push", js_arr_push),
        "pop" => native_fn("pop", js_arr_pop),
        "shift" => native_fn("shift", js_arr_shift),
        "unshift" => native_fn("unshift", js_arr_unshift),
        "slice" => native_fn("slice", js_arr_slice),
        "splice" => native_fn("splice", js_arr_splice),
        "join" => native_fn("join", js_arr_join),
        "toString" => native_fn("toString", js_arr_to_string),
        "valueOf" => native_fn("valueOf", js_arr_value_of),
        "indexOf" => native_fn("indexOf", js_arr_index_of),
        "lastIndexOf" => native_fn("lastIndexOf", js_arr_last_index_of),
        "includes" => native_fn("includes", js_arr_includes),
        "at" => native_fn("at", js_arr_at),
        "forEach" => native_fn("forEach", js_arr_for_each),
        "map" => native_fn("map", js_arr_map),
        "filter" => native_fn("filter", js_arr_filter),
        "reduce" => native_fn("reduce", js_arr_reduce),
        "find" => native_fn("find", js_arr_find),
        "findIndex" => native_fn("findIndex", js_arr_find_index),
        "some" => native_fn("some", js_arr_some),
        "every" => native_fn("every", js_arr_every),
        "concat" => native_fn("concat", js_arr_concat),
        "reverse" => native_fn("reverse", js_arr_reverse),
        "sort" => native_fn("sort", js_arr_sort),
        "fill" => native_fn("fill", js_arr_fill),
        _ => return None,
    })
}

fn array_obj(this: &Value) -> Result<Rc<RefCell<Object>>, JsError> {
    match this {
        Value::Object(o) if matches!(o.borrow().kind, ObjKind::Array(_)) => Ok(o.clone()),
        _ => Err(JsError::runtime(
            "TypeError: Array method called on a non-array receiver",
        )),
    }
}

fn clone_items(o: &Rc<RefCell<Object>>) -> Vec<Value> {
    match &o.borrow().kind {
        ObjKind::Array(items) => items.clone(),
        _ => Vec::new(),
    }
}

fn write_items(o: &Rc<RefCell<Object>>, items: Vec<Value>) {
    if let ObjKind::Array(slot) = &mut o.borrow_mut().kind {
        *slot = items;
    }
}

fn to_int(n: f64) -> i64 {
    if is_nan(n) {
        0
    } else {
        trunc_f64(n) as i64
    }
}

fn rel_index(n: i64, len: usize) -> usize {
    if n < 0 {
        let v = len as i64 + n;
        if v < 0 {
            0
        } else {
            v as usize
        }
    } else if n as usize > len {
        len
    } else {
        n as usize
    }
}

fn start_index(rt: &mut JsRuntime, args: &[Value], i: usize, len: usize) -> Result<usize, JsError> {
    let v = arg(args, i);
    if v.is_undefined() {
        return Ok(0);
    }
    Ok(rel_index(to_int(rt.to_number_runtime(&v)?), len))
}

fn same_value_zero(a: &Value, b: &Value) -> bool {
    if let (Value::Number(x), Value::Number(y)) = (a, b) {
        if is_nan(*x) && is_nan(*y) {
            return true;
        }
    }
    a.strict_eq(b)
}

fn js_arr_push(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let _ = rt;
    let o = array_obj(&this)?;
    let mut b = o.borrow_mut();
    match &mut b.kind {
        ObjKind::Array(items) => {
            if items.len() + args.len() > 10000 {
                return Err(JsError::runtime("RangeError: array too large"));
            }
            items.extend(args);
            Ok(Value::Number(items.len() as f64))
        }
        _ => Ok(Value::Undefined),
    }
}

fn js_arr_pop(_rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut b = o.borrow_mut();
    match &mut b.kind {
        ObjKind::Array(items) => Ok(items.pop().unwrap_or(Value::Undefined)),
        _ => Ok(Value::Undefined),
    }
}

fn js_arr_shift(_rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut b = o.borrow_mut();
    match &mut b.kind {
        ObjKind::Array(items) => {
            if items.is_empty() {
                Ok(Value::Undefined)
            } else {
                Ok(items.remove(0))
            }
        }
        _ => Ok(Value::Undefined),
    }
}

fn js_arr_unshift(_rt: &mut JsRuntime, this: Value, mut args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut b = o.borrow_mut();
    match &mut b.kind {
        ObjKind::Array(items) => {
            let mut next = Vec::with_capacity(items.len() + args.len());
            next.append(&mut args);
            next.append(items);
            *items = next;
            Ok(Value::Number(items.len() as f64))
        }
        _ => Ok(Value::Undefined),
    }
}

fn js_arr_slice(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let len = items.len();
    let start = start_index(rt, &args, 0, len)?;
    let end = if arg(&args, 1).is_undefined() {
        len
    } else {
        rel_index(to_int(rt.to_number_runtime(&arg(&args, 1))?), len)
    };
    let out = if start < end {
        items[start..end].to_vec()
    } else {
        Vec::new()
    };
    Ok(Value::Object(Object::new(ObjKind::Array(out))))
}

fn js_arr_splice(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut items = clone_items(&o);
    let len = items.len();
    let start = start_index(rt, &args, 0, len)?;
    let delete_count = if args.len() < 2 || arg(&args, 1).is_undefined() {
        len - start
    } else {
        let n = to_int(rt.to_number_runtime(&arg(&args, 1))?);
        if n < 0 {
            0
        } else {
            (n as usize).min(len - start)
        }
    };
    let removed: Vec<Value> = items
        .splice(start..start + delete_count, args.iter().skip(2).cloned())
        .collect();
    write_items(&o, items);
    Ok(Value::Object(Object::new(ObjKind::Array(removed))))
}

fn js_arr_join(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let sep_val = arg(&args, 0);
    let sep = if sep_val.is_undefined() {
        ",".to_string()
    } else {
        rt.to_string_runtime(&sep_val)?
    };
    Ok(Value::str(array_join(&items, &sep)))
}

fn js_arr_to_string(rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    js_arr_join(rt, this, Vec::new())
}

fn js_arr_value_of(_rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    Ok(this)
}

fn js_arr_index_of(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let search = arg(&args, 0);
    let from = if arg(&args, 1).is_undefined() {
        0
    } else {
        let n = to_int(rt.to_number_runtime(&arg(&args, 1))?);
        if n < 0 {
            let v = items.len() as i64 + n;
            if v < 0 {
                0
            } else {
                v as usize
            }
        } else if n as usize > items.len() {
            items.len()
        } else {
            n as usize
        }
    };
    for (i, item) in items.iter().enumerate().skip(from) {
        if item.strict_eq(&search) {
            return Ok(Value::Number(i as f64));
        }
    }
    Ok(Value::Number(-1.0))
}

fn js_arr_last_index_of(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    if items.is_empty() {
        return Ok(Value::Number(-1.0));
    }
    let search = arg(&args, 0);
    let from: i64 = if arg(&args, 1).is_undefined() {
        items.len() as i64 - 1
    } else {
        let n = to_int(rt.to_number_runtime(&arg(&args, 1))?);
        if n < 0 {
            items.len() as i64 + n
        } else if n as usize >= items.len() {
            items.len() as i64 - 1
        } else {
            n
        }
    };
    let mut i = from;
    while i >= 0 {
        if items[i as usize].strict_eq(&search) {
            return Ok(Value::Number(i as f64));
        }
        i -= 1;
    }
    Ok(Value::Number(-1.0))
}

fn js_arr_includes(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let search = arg(&args, 0);
    let from = if arg(&args, 1).is_undefined() {
        0
    } else {
        let n = to_int(rt.to_number_runtime(&arg(&args, 1))?);
        if n < 0 {
            let v = items.len() as i64 + n;
            if v < 0 {
                0
            } else {
                v as usize
            }
        } else if n as usize > items.len() {
            items.len()
        } else {
            n as usize
        }
    };
    for item in items.iter().skip(from) {
        if same_value_zero(item, &search) {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn js_arr_at(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let i = to_int(rt.to_number_runtime(&arg(&args, 0))?);
    let idx = if i < 0 {
        items.len() as i64 + i
    } else {
        i
    };
    if idx < 0 || idx as usize >= items.len() {
        return Ok(Value::Undefined);
    }
    Ok(items[idx as usize].clone())
}

fn js_arr_for_each(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    for (i, item) in items.iter().enumerate() {
        rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
    }
    Ok(Value::Undefined)
}

fn js_arr_map(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        out.push(r);
    }
    Ok(Value::Object(Object::new(ObjKind::Array(out))))
}

fn js_arr_filter(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        if r.truthy() {
            out.push(item.clone());
        }
    }
    Ok(Value::Object(Object::new(ObjKind::Array(out))))
}

fn js_arr_reduce(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let arr_val = Value::Object(o.clone());
    let (mut acc, start) = if args.len() >= 2 {
        (args[1].clone(), 0usize)
    } else if items.is_empty() {
        return Err(JsError::runtime(
            "TypeError: Reduce of empty array with no initial value",
        ));
    } else {
        (items[0].clone(), 1usize)
    };
    for (i, item) in items.iter().enumerate().skip(start) {
        acc = rt.call_value(
            cb.clone(),
            Value::Undefined,
            vec![
                acc,
                item.clone(),
                Value::Number(i as f64),
                arr_val.clone(),
            ],
        )?;
    }
    Ok(acc)
}

fn js_arr_find(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        if r.truthy() {
            return Ok(item.clone());
        }
    }
    Ok(Value::Undefined)
}

fn js_arr_find_index(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        if r.truthy() {
            return Ok(Value::Number(i as f64));
        }
    }
    Ok(Value::Number(-1.0))
}

fn js_arr_some(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        if r.truthy() {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn js_arr_every(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let items = clone_items(&o);
    let cb = arg(&args, 0);
    let this_arg = arg(&args, 1);
    let arr_val = Value::Object(o.clone());
    for (i, item) in items.iter().enumerate() {
        let r = rt.call_value(
            cb.clone(),
            this_arg.clone(),
            vec![item.clone(), Value::Number(i as f64), arr_val.clone()],
        )?;
        if !r.truthy() {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

fn js_arr_concat(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let _ = rt;
    let o = array_obj(&this)?;
    let mut out = clone_items(&o);
    for a in args {
        match a {
            Value::Object(inner) => {
                let items = match &inner.borrow().kind {
                    ObjKind::Array(items) => Some(items.clone()),
                    _ => None,
                };
                match items {
                    Some(items) => out.extend(items),
                    None => out.push(Value::Object(inner)),
                }
            }
            other => out.push(other),
        }
        if out.len() > 10000 {
            return Err(JsError::runtime("RangeError: array too large"));
        }
    }
    Ok(Value::Object(Object::new(ObjKind::Array(out))))
}

fn js_arr_reverse(_rt: &mut JsRuntime, this: Value, _args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    {
        let mut b = o.borrow_mut();
        if let ObjKind::Array(items) = &mut b.kind {
            items.reverse();
        }
    }
    Ok(Value::Object(o))
}

fn js_arr_sort(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut items = clone_items(&o);
    let cmp = arg(&args, 0);
    if !cmp.is_undefined() && !matches!(cmp, Value::Function(_)) {
        return Err(JsError::runtime("TypeError: sort comparator must be a function"));
    }
    let mut i = 1usize;
    while i < items.len() {
        let mut j = i;
        while j > 0 {
            let ord = if cmp.is_undefined() {
                let a = items[j - 1].to_string_val();
                let b = items[j].to_string_val();
                if a > b {
                    1
                } else if a < b {
                    -1
                } else {
                    0
                }
            } else {
                let r = rt.call_value(
                    cmp.clone(),
                    Value::Undefined,
                    vec![items[j - 1].clone(), items[j].clone()],
                )?;
                let n = rt.to_number_runtime(&r)?;
                if is_nan(n) || n == 0.0 {
                    0
                } else if n > 0.0 {
                    1
                } else {
                    -1
                }
            };
            if ord > 0 {
                items.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
        i += 1;
        if i > 10000 {
            break;
        }
    }
    write_items(&o, items);
    Ok(Value::Object(o))
}

fn js_arr_fill(rt: &mut JsRuntime, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
    let o = array_obj(&this)?;
    let mut items = clone_items(&o);
    let len = items.len();
    let value = arg(&args, 0);
    let start = start_index(rt, &args, 1, len)?;
    let end = if arg(&args, 2).is_undefined() {
        len
    } else {
        rel_index(to_int(rt.to_number_runtime(&arg(&args, 2))?), len)
    };
    if start < end {
        for slot in items.iter_mut().take(end).skip(start) {
            *slot = value.clone();
        }
    }
    write_items(&o, items);
    Ok(Value::Object(o))
}
