//! Tree-walking interpreter for the MiniDesignOS JavaScript subset.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::ast::*;
use super::builtins::install_globals;
use super::dom_api::Listener;
use super::parser::parse_program;
use super::value::*;
use super::JsError;
use crate::web::dom::{DomHandle, NodeId};

pub(crate) const DEFAULT_STEP_LIMIT: u64 = 250_000;
pub(crate) const MAX_CALL_DEPTH: u32 = 48;

pub(crate) enum Flow {
    Normal(Value),
    Return(Value),
    Break,
    Continue,
}

pub struct JsRuntime {
    pub(crate) dom: DomHandle,
    pub(crate) env: Env,
    pub(crate) global: Env,
    pub(crate) window_obj: Rc<RefCell<Object>>,
    pub(crate) document_obj: Rc<RefCell<Object>>,
    pub(crate) console_obj: Rc<RefCell<Object>>,
    pub(crate) math_obj: Rc<RefCell<Object>>,
    pub(crate) json_obj: Rc<RefCell<Object>>,
    pub(crate) location_obj: Rc<RefCell<Object>>,
    pub(crate) node_wrappers: Vec<(NodeId, Rc<RefCell<Object>>)>,
    pub(crate) style_wrappers: Vec<(NodeId, Rc<RefCell<Object>>)>,
    pub(crate) class_wrappers: Vec<(NodeId, Rc<RefCell<Object>>)>,
    pub(crate) listeners: Vec<Listener>,
    pub(crate) current_url: String,
    pub(crate) pending_navigation: Option<String>,
    pub(crate) steps: u64,
    pub(crate) call_depth: u32,
    pub(crate) current_this: Value,
    pub(crate) current_event: Option<Value>,
    pub(crate) viewport_w: i32,
    pub(crate) viewport_h: i32,
    pub(crate) rng_state: u64,
    pub(crate) console_logs: Vec<String>,
    pub(crate) errors: Vec<String>,
}

impl JsRuntime {
    pub fn new(dom: DomHandle, url: &str) -> Self {
        let global = Scope::new(None, true, true);
        let window_obj = Object::new(ObjKind::Window);
        let document_obj = Object::new(ObjKind::Document);
        let console_obj = Object::new(ObjKind::Console);
        let math_obj = Object::new(ObjKind::Math);
        let json_obj = Object::new(ObjKind::Json);
        let location_obj = Object::new(ObjKind::Location);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for b in url.bytes() {
            seed ^= b as u64;
            seed = seed.wrapping_mul(0x100_0000_01b3);
        }
        let mut rt = Self {
            dom,
            env: global.clone(),
            global,
            window_obj,
            document_obj,
            console_obj,
            math_obj,
            json_obj,
            location_obj,
            node_wrappers: Vec::new(),
            style_wrappers: Vec::new(),
            class_wrappers: Vec::new(),
            listeners: Vec::new(),
            current_url: url.to_string(),
            pending_navigation: None,
            steps: DEFAULT_STEP_LIMIT,
            call_depth: 0,
            current_this: Value::Undefined,
            current_event: None,
            viewport_w: 800,
            viewport_h: 600,
            rng_state: seed | 1,
            console_logs: Vec::new(),
            errors: Vec::new(),
        };
        install_globals(&mut rt);
        rt
    }

    pub fn dom_handle(&self) -> DomHandle {
        self.dom.clone()
    }

    pub fn set_viewport(&mut self, w: i32, h: i32) {
        self.viewport_w = w.max(1);
        self.viewport_h = h.max(1);
    }

    pub fn current_url(&self) -> &str {
        &self.current_url
    }

    pub fn console_logs(&self) -> &[String] {
        &self.console_logs
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    pub fn clear_console(&mut self) {
        self.console_logs.clear();
    }

    pub fn take_pending_navigation(&mut self) -> Option<String> {
        self.pending_navigation.take()
    }

    pub fn has_pending_navigation(&self) -> bool {
        self.pending_navigation.is_some()
    }

    pub(crate) fn record_error(&mut self, err: &JsError) {
        if self.errors.len() < 16 {
            self.errors.push(err.message.clone());
        }
    }

    pub(crate) fn tick(&mut self) -> Result<(), JsError> {
        if self.steps == 0 {
            return Err(JsError::fatal("RangeError: script execution limit exceeded"));
        }
        self.steps -= 1;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Parsing / running scripts
    // ------------------------------------------------------------------

    /// Parse and execute a top-level script in the global scope.
    pub fn run_source(&mut self, src: &str) -> Result<Value, JsError> {
        let stmts = parse_program(src).map_err(|e| JsError::runtime(format!("SyntaxError: {}", e)))?;
        let old_env = self.env.clone();
        let old_this = self.current_this.clone();
        self.env = self.global.clone();
        self.current_this = Value::Object(self.window_obj.clone());
        self.steps = DEFAULT_STEP_LIMIT;
        let res = (|| -> Result<Value, JsError> {
            self.hoist_stmts(&stmts)?;
            match self.exec_stmts_inner(&stmts)? {
                Flow::Return(v) => Ok(v),
                _ => Ok(Value::Undefined),
            }
        })();
        self.env = old_env;
        self.current_this = old_this;
        res
    }

    /// Compile and invoke an inline event attribute (`onclick="..."`) with
    /// `this` bound to the element and `event` as its argument. A `false`
    /// return value cancels the default action, like in browsers.
    pub(crate) fn run_inline_handler(
        &mut self,
        src: &str,
        this: Value,
        event: Value,
    ) -> Result<Value, JsError> {
        let wrapper = format!("(function(event){{\n{}\n}})", src);
        let stmts = parse_program(&wrapper)
            .map_err(|e| JsError::runtime(format!("SyntaxError: {}", e)))?;
        let old_env = self.env.clone();
        let old_this = self.current_this.clone();
        self.env = self.global.clone();
        let res = (|| -> Result<Value, JsError> {
            self.hoist_stmts(&stmts)?;
            let mut func = Value::Undefined;
            for stmt in &stmts {
                if let Stmt::Expr(e) = stmt {
                    func = self.eval_expr(e)?;
                    break;
                }
            }
            self.call_value(func, this, vec![event])
        })();
        self.env = old_env;
        self.current_this = old_this;
        res
    }

    // ------------------------------------------------------------------
    // Environments
    // ------------------------------------------------------------------

    pub(crate) fn lookup_var(&self, name: &str) -> Option<Value> {
        let mut cur = Some(self.env.clone());
        while let Some(env) = cur {
            let borrow = env.borrow();
            if let Some((_, b)) = borrow.vars.iter().find(|(k, _)| k == name) {
                return Some(b.value.clone());
            }
            cur = borrow.parent.clone();
        }
        None
    }

    fn nearest_function_env(&self) -> Env {
        let mut cur = self.env.clone();
        loop {
            let (is_fn, parent) = {
                let b = cur.borrow();
                (b.is_function, b.parent.clone())
            };
            if is_fn {
                return cur;
            }
            match parent {
                Some(p) => cur = p,
                None => return cur,
            }
        }
    }

    fn declare_if_absent(env: &Env, name: &str) {
        let mut e = env.borrow_mut();
        if !e.vars.iter().any(|(k, _)| k == name) {
            e.vars.push((
                name.to_string(),
                Binding {
                    value: Value::Undefined,
                    is_const: false,
                },
            ));
        }
    }

    fn declare_lexical(&mut self, name: &str, value: Value, is_const: bool) -> Result<(), JsError> {
        let mut e = self.env.borrow_mut();
        if e.vars.iter().any(|(k, _)| k == name) {
            return Err(JsError::runtime(format!(
                "SyntaxError: Identifier '{}' has already been declared",
                name
            )));
        }
        e.vars.push((
            name.to_string(),
            Binding { value, is_const },
        ));
        Ok(())
    }

    fn assign_var_decl(&mut self, name: &str, value: Value) -> Result<(), JsError> {
        let mut cur = Some(self.env.clone());
        while let Some(env) = cur {
            let parent = {
                let mut e = env.borrow_mut();
                if let Some(entry) = e.vars.iter_mut().find(|(k, _)| k == name) {
                    if entry.1.is_const {
                        return Err(JsError::runtime("TypeError: Assignment to constant variable."));
                    }
                    entry.1.value = value.clone();
                    return Ok(());
                }
                e.parent.clone()
            };
            cur = parent;
        }
        let fenv = self.nearest_function_env();
        fenv.borrow_mut().vars.push((
            name.to_string(),
            Binding {
                value,
                is_const: false,
            },
        ));
        Ok(())
    }

    fn assign_var(&mut self, name: &str, value: Value) -> Result<(), JsError> {
        let mut cur = Some(self.env.clone());
        while let Some(env) = cur {
            let parent = {
                let mut e = env.borrow_mut();
                if let Some(entry) = e.vars.iter_mut().find(|(k, _)| k == name) {
                    if entry.1.is_const {
                        return Err(JsError::runtime("TypeError: Assignment to constant variable."));
                    }
                    entry.1.value = value.clone();
                    return Ok(());
                }
                e.parent.clone()
            };
            cur = parent;
        }
        self.global.borrow_mut().vars.push((
            name.to_string(),
            Binding {
                value,
                is_const: false,
            },
        ));
        Ok(())
    }

    pub(crate) fn declare_global(&mut self, name: &str, value: Value, is_const: bool) {
        let mut g = self.global.borrow_mut();
        if let Some(entry) = g.vars.iter_mut().find(|(k, _)| k == name) {
            entry.1.value = value;
        } else {
            g.vars.push((
                name.to_string(),
                Binding { value, is_const },
            ));
        }
    }

    fn hoist_stmts(&mut self, stmts: &[Stmt]) -> Result<(), JsError> {
        for stmt in stmts {
            if let Stmt::FunctionDecl { name, params, body } = stmt {
                let f = self.make_closure(name.clone(), params.clone(), body.clone(), false);
                let mut e = self.env.borrow_mut();
                if let Some(entry) = e.vars.iter_mut().find(|(k, _)| k == name) {
                    entry.1.value = f;
                } else {
                    e.vars.push((
                        name.clone(),
                        Binding {
                            value: f,
                            is_const: false,
                        },
                    ));
                }
            }
        }
        let mut names = Vec::new();
        collect_var_names(stmts, &mut names);
        let fenv = self.nearest_function_env();
        for name in names {
            Self::declare_if_absent(&fenv, &name);
        }
        Ok(())
    }

    pub(crate) fn make_closure(
        &self,
        name: String,
        params: Vec<String>,
        body: Rc<Vec<Stmt>>,
        is_arrow: bool,
    ) -> Value {
        Value::Function(Rc::new(Function {
            name,
            params,
            body,
            env: Some(self.env.clone()),
            is_arrow,
            lexical_this: if is_arrow {
                Some(self.current_this.clone())
            } else {
                None
            },
            native: None,
            props: RefCell::new(Vec::new()),
        }))
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    fn exec_stmts_inner(&mut self, stmts: &[Stmt]) -> Result<Flow, JsError> {
        let mut last = Flow::Normal(Value::Undefined);
        for stmt in stmts {
            match self.exec_stmt(stmt)? {
                Flow::Normal(v) => last = Flow::Normal(v),
                other => return Ok(other),
            }
        }
        Ok(last)
    }

    fn exec_block_body(&mut self, stmts: &[Stmt]) -> Result<Flow, JsError> {
        self.hoist_stmts(stmts)?;
        self.exec_stmts_inner(stmts)
    }

    fn exec_var_decl(
        &mut self,
        kind: VarKind,
        decls: &[(String, Option<Expr>)],
    ) -> Result<(), JsError> {
        for (name, init) in decls {
            let value = match init {
                Some(e) => self.eval_expr(e)?,
                None => Value::Undefined,
            };
            match kind {
                VarKind::Var => {
                    if init.is_some() {
                        self.assign_var_decl(name, value)?;
                    } else {
                        let fenv = self.nearest_function_env();
                        Self::declare_if_absent(&fenv, name);
                    }
                }
                VarKind::Let => self.declare_lexical(name, value, false)?,
                VarKind::Const => {
                    if init.is_none() {
                        return Err(JsError::runtime(format!(
                            "SyntaxError: Missing initializer in const declaration '{}'",
                            name
                        )));
                    }
                    self.declare_lexical(name, value, true)?;
                }
            }
        }
        Ok(())
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Result<Flow, JsError> {
        self.tick()?;
        match stmt {
            Stmt::Empty => Ok(Flow::Normal(Value::Undefined)),
            Stmt::Block(body) => {
                let old = self.env.clone();
                self.env = Scope::new(Some(old.clone()), false, false);
                let res = self.exec_block_body(body);
                self.env = old;
                res
            }
            Stmt::VarDecl { kind, decls } => {
                self.exec_var_decl(*kind, decls)?;
                Ok(Flow::Normal(Value::Undefined))
            }
            Stmt::FunctionDecl { name, params, body } => {
                let f = self.make_closure(name.clone(), params.clone(), body.clone(), false);
                let mut e = self.env.borrow_mut();
                if let Some(entry) = e.vars.iter_mut().find(|(k, _)| k == name) {
                    entry.1.value = f;
                } else {
                    e.vars.push((
                        name.clone(),
                        Binding {
                            value: f,
                            is_const: false,
                        },
                    ));
                }
                Ok(Flow::Normal(Value::Undefined))
            }
            Stmt::Expr(e) => {
                let v = self.eval_expr(e)?;
                Ok(Flow::Normal(v))
            }
            Stmt::If { test, cons, alt } => {
                if self.eval_expr(test)?.truthy() {
                    self.exec_stmt(cons)
                } else if let Some(a) = alt {
                    self.exec_stmt(a)
                } else {
                    Ok(Flow::Normal(Value::Undefined))
                }
            }
            Stmt::While { test, body } => {
                loop {
                    self.tick()?;
                    if !self.eval_expr(test)?.truthy() {
                        break;
                    }
                    match self.exec_stmt(body)? {
                        Flow::Normal(_) | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::Normal(Value::Undefined))
            }
            Stmt::DoWhile { body, test } => {
                loop {
                    self.tick()?;
                    match self.exec_stmt(body)? {
                        Flow::Normal(_) | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    if !self.eval_expr(test)?.truthy() {
                        break;
                    }
                }
                Ok(Flow::Normal(Value::Undefined))
            }
            Stmt::For {
                init,
                test,
                update,
                body,
            } => {
                let old_env = self.env.clone();
                self.env = Scope::new(Some(old_env.clone()), false, false);
                let res = (|| -> Result<Flow, JsError> {
                    if let Some(init) = init {
                        match init {
                            ForInit::VarDecl { kind, decls } => self.exec_var_decl(*kind, decls)?,
                            ForInit::Expr(e) => {
                                self.eval_expr(e)?;
                            }
                        }
                    }
                    loop {
                        self.tick()?;
                        if let Some(t) = test {
                            if !self.eval_expr(t)?.truthy() {
                                break;
                            }
                        }
                        match self.exec_stmt(body)? {
                            Flow::Normal(_) | Flow::Continue => {}
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                        }
                        if let Some(u) = update {
                            self.eval_expr(u)?;
                        }
                    }
                    Ok(Flow::Normal(Value::Undefined))
                })();
                self.env = old_env;
                res
            }
            Stmt::ForIn {
                var,
                declare,
                iterable,
                body,
                of,
            } => {
                let iter_val = self.eval_expr(iterable)?;
                let items = if *of {
                    self.collect_iterable(iter_val)?
                } else {
                    self.collect_keys(iter_val)?
                };
                let old_env = self.env.clone();
                self.env = Scope::new(Some(old_env.clone()), false, false);
                let res = (|| -> Result<Flow, JsError> {
                    for item in items {
                        self.tick()?;
                        if *declare {
                            let mut e = self.env.borrow_mut();
                            if let Some(entry) = e.vars.iter_mut().find(|(k, _)| k == var) {
                                entry.1.value = item;
                            } else {
                                e.vars.push((
                                    var.clone(),
                                    Binding {
                                        value: item,
                                        is_const: false,
                                    },
                                ));
                            }
                        } else {
                            self.assign_var(var, item)?;
                        }
                        match self.exec_stmt(body)? {
                            Flow::Normal(_) | Flow::Continue => {}
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                        }
                    }
                    Ok(Flow::Normal(Value::Undefined))
                })();
                self.env = old_env;
                res
            }
            Stmt::Return(expr) => {
                let v = match expr {
                    Some(e) => self.eval_expr(e)?,
                    None => Value::Undefined,
                };
                Ok(Flow::Return(v))
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Throw(expr) => {
                let v = self.eval_expr(expr)?;
                Err(JsError::throw(v))
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                // try block gets its own lexical scope.
                let old = self.env.clone();
                self.env = Scope::new(Some(old.clone()), false, false);
                let mut res = self.exec_block_body(body);
                self.env = old;
                if let Err(err) = &res {
                    if !err.fatal {
                        if let Some((name, cbody)) = catch {
                            let thrown = err.to_value();
                            let old = self.env.clone();
                            self.env = Scope::new(Some(old.clone()), false, false);
                            self.env.borrow_mut().vars.push((
                                name.clone(),
                                Binding {
                                    value: thrown,
                                    is_const: false,
                                },
                            ));
                            res = self.exec_stmts_inner(cbody);
                            self.env = old;
                        }
                    }
                }
                if let Some(fbody) = finally {
                    let old = self.env.clone();
                    self.env = Scope::new(Some(old.clone()), false, false);
                    let fres = self.exec_block_body(fbody);
                    self.env = old;
                    match fres {
                        Ok(Flow::Normal(_)) => {}
                        Ok(Flow::Return(v)) => return Ok(Flow::Return(v)),
                        Ok(Flow::Break) => return Ok(Flow::Break),
                        Ok(Flow::Continue) => return Ok(Flow::Continue),
                        Err(e) => return Err(e),
                    }
                }
                res
            }
        }
    }

    fn collect_iterable(&mut self, val: Value) -> Result<Vec<Value>, JsError> {
        match val {
            Value::Str(s) => Ok(s.chars().map(|c| Value::str(c.to_string())).collect()),
            Value::Object(o) => {
                #[derive(Clone)]
                enum It {
                    Items(Vec<Value>),
                    Nodes(Vec<NodeId>),
                    NotIterable,
                }
                let it = {
                    let b = o.borrow();
                    match &b.kind {
                        ObjKind::Array(items) => It::Items(items.clone()),
                        ObjKind::NodeList(ids) => It::Nodes(ids.clone()),
                        _ => It::NotIterable,
                    }
                };
                match it {
                    It::Items(items) => Ok(items),
                    It::Nodes(ids) => Ok(ids.into_iter().map(|id| self.node_value(id)).collect()),
                    It::NotIterable => Err(JsError::runtime(
                        "TypeError: value is not iterable",
                    )),
                }
            }
            _ => Err(JsError::runtime("TypeError: value is not iterable")),
        }
    }

    fn collect_keys(&mut self, val: Value) -> Result<Vec<Value>, JsError> {
        match val {
            Value::Str(s) => Ok((0..s.chars().count())
                .map(|i| Value::str(i.to_string()))
                .collect()),
            Value::Object(o) => {
                let b = o.borrow();
                match &b.kind {
                    ObjKind::Array(items) => Ok((0..items.len())
                        .map(|i| Value::str(i.to_string()))
                        .collect()),
                    ObjKind::NodeList(ids) => Ok((0..ids.len())
                        .map(|i| Value::str(i.to_string()))
                        .collect()),
                    ObjKind::Plain => Ok(b.props.iter().map(|(k, _)| Value::str(k.clone())).collect()),
                    _ => Ok(b.props.iter().map(|(k, _)| Value::str(k.clone())).collect()),
                }
            }
            Value::Undefined | Value::Null => Ok(Vec::new()),
            _ => Ok(Vec::new()),
        }
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    fn eval_expr(&mut self, expr: &Expr) -> Result<Value, JsError> {
        self.tick()?;
        match expr {
            Expr::Literal(lit) => Ok(match lit {
                Lit::Number(n) => Value::Number(*n),
                Lit::String(s) => Value::str(s.clone()),
                Lit::Bool(b) => Value::Bool(*b),
                Lit::Null => Value::Null,
            }),
            Expr::Ident(name) => self
                .lookup_var(name)
                .ok_or_else(|| JsError::runtime(format!("ReferenceError: {} is not defined", name))),
            Expr::This => Ok(self.current_this.clone()),
            Expr::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval_expr(item)?);
                }
                Ok(Value::Object(Object::new(ObjKind::Array(out))))
            }
            Expr::Object(props) => {
                let obj = Object::new(ObjKind::Plain);
                for (key, value_expr) in props {
                    let v = self.eval_expr(value_expr)?;
                    obj.borrow_mut().set_prop(key, v);
                }
                Ok(Value::Object(obj))
            }
            Expr::Function(f) => Ok(self.make_closure(
                f.name.clone().unwrap_or_default(),
                f.params.clone(),
                f.body.clone(),
                f.is_arrow,
            )),
            Expr::Unary { op, expr } => self.eval_unary(*op, expr),
            Expr::Update { op, prefix, expr } => {
                let target = self.resolve_target(expr)?;
                let old = self.read_target(&target)?;
                let old_num = self.to_number_runtime(&old)?;
                let new_num = match op {
                    UpdateOp::Inc => old_num + 1.0,
                    UpdateOp::Dec => old_num - 1.0,
                };
                self.write_target(&target, Value::Number(new_num))?;
                Ok(Value::Number(if *prefix { new_num } else { old_num }))
            }
            Expr::Binary { op, left, right } => {
                let a = self.eval_expr(left)?;
                let b = self.eval_expr(right)?;
                self.apply_binary(*op, a, b)
            }
            Expr::Logical { op, left, right } => {
                let a = self.eval_expr(left)?;
                match op {
                    LogicalOp::And => {
                        if a.truthy() {
                            self.eval_expr(right)
                        } else {
                            Ok(a)
                        }
                    }
                    LogicalOp::Or => {
                        if a.truthy() {
                            Ok(a)
                        } else {
                            self.eval_expr(right)
                        }
                    }
                    LogicalOp::Nullish => {
                        if a.is_nullish() {
                            self.eval_expr(right)
                        } else {
                            Ok(a)
                        }
                    }
                }
            }
            Expr::Assign { op, target, value } => self.eval_assign(*op, target, value),
            Expr::Conditional { test, cons, alt } => {
                if self.eval_expr(test)?.truthy() {
                    self.eval_expr(cons)
                } else {
                    self.eval_expr(alt)
                }
            }
            Expr::Member { object, name } => {
                let obj = self.eval_expr(object)?;
                self.get_member(&obj, name)
            }
            Expr::Index { object, index } => {
                let obj = self.eval_expr(object)?;
                let idx = self.eval_expr(index)?;
                let key = self.to_property_key(&idx)?;
                self.get_member(&obj, &key)
            }
            Expr::Call { callee, args } => self.eval_call(callee, args),
            Expr::New { callee, args } => {
                let func = self.eval_expr(callee)?;
                let mut argv = Vec::with_capacity(args.len());
                for a in args {
                    argv.push(self.eval_expr(a)?);
                }
                self.construct_value(func, argv)
            }
            Expr::Sequence(items) => {
                let mut last = Value::Undefined;
                for e in items {
                    last = self.eval_expr(e)?;
                }
                Ok(last)
            }
        }
    }

    fn eval_unary(&mut self, op: UnaryOp, expr: &Expr) -> Result<Value, JsError> {
        match op {
            UnaryOp::TypeOf => {
                if let Expr::Ident(name) = expr {
                    if let Some(v) = self.lookup_var(name) {
                        return Ok(Value::str(v.type_name()));
                    }
                    return Ok(Value::str("undefined"));
                }
                let v = self.eval_expr(expr)?;
                Ok(Value::str(v.type_name()))
            }
            UnaryOp::Void => {
                self.eval_expr(expr)?;
                Ok(Value::Undefined)
            }
            UnaryOp::Delete => match expr {
                Expr::Member { object, name } => {
                    let obj = self.eval_expr(object)?;
                    self.delete_member(&obj, name)?;
                    Ok(Value::Bool(true))
                }
                Expr::Index { object, index } => {
                    let obj = self.eval_expr(object)?;
                    let idx = self.eval_expr(index)?;
                    let key = self.to_property_key(&idx)?;
                    self.delete_member(&obj, &key)?;
                    Ok(Value::Bool(true))
                }
                Expr::Ident(_) => Ok(Value::Bool(false)),
                other => {
                    self.eval_expr(other)?;
                    Ok(Value::Bool(true))
                }
            },
            UnaryOp::Not => {
                let v = self.eval_expr(expr)?;
                Ok(Value::Bool(!v.truthy()))
            }
            UnaryOp::Neg => {
                let v = self.eval_expr(expr)?;
                Ok(Value::Number(-self.to_number_runtime(&v)?))
            }
            UnaryOp::Pos => {
                let v = self.eval_expr(expr)?;
                Ok(Value::Number(self.to_number_runtime(&v)?))
            }
            UnaryOp::BitNot => {
                let v = self.eval_expr(expr)?;
                let n = self.to_number_runtime(&v)?;
                Ok(Value::Number((!to_int32(n)) as f64))
            }
        }
    }

    fn eval_call(&mut self, callee: &Expr, args: &[Expr]) -> Result<Value, JsError> {
        let (func, this) = match callee {
            Expr::Member { object, name } => {
                let obj = self.eval_expr(object)?;
                let f = self.get_member(&obj, name)?;
                (f, obj)
            }
            Expr::Index { object, index } => {
                let obj = self.eval_expr(object)?;
                let idx = self.eval_expr(index)?;
                let key = self.to_property_key(&idx)?;
                let f = self.get_member(&obj, &key)?;
                (f, obj)
            }
            other => {
                let f = self.eval_expr(other)?;
                (f, Value::Undefined)
            }
        };
        let mut argv = Vec::with_capacity(args.len());
        for a in args {
            argv.push(self.eval_expr(a)?);
        }
        self.call_value(func, this, argv)
    }

    fn resolve_target(&mut self, expr: &Expr) -> Result<RefTarget, JsError> {
        match expr {
            Expr::Ident(name) => Ok(RefTarget::Var(name.clone())),
            Expr::Member { object, name } => {
                let obj = self.eval_expr(object)?;
                Ok(RefTarget::Member(obj, name.clone()))
            }
            Expr::Index { object, index } => {
                let obj = self.eval_expr(object)?;
                let idx = self.eval_expr(index)?;
                let key = self.to_property_key(&idx)?;
                Ok(RefTarget::Member(obj, key))
            }
            _ => Err(JsError::runtime("SyntaxError: invalid assignment target")),
        }
    }

    fn read_target(&mut self, target: &RefTarget) -> Result<Value, JsError> {
        match target {
            RefTarget::Var(name) => self
                .lookup_var(name)
                .ok_or_else(|| JsError::runtime(format!("ReferenceError: {} is not defined", name))),
            RefTarget::Member(obj, key) => self.get_member(obj, key),
        }
    }

    fn write_target(&mut self, target: &RefTarget, value: Value) -> Result<(), JsError> {
        match target {
            RefTarget::Var(name) => self.assign_var(name, value),
            RefTarget::Member(obj, key) => self.set_member(obj, key, value),
        }
    }

    fn eval_assign(&mut self, op: AssignOp, target: &Expr, value_expr: &Expr) -> Result<Value, JsError> {
        let reference = self.resolve_target(target)?;
        match op {
            AssignOp::Assign => {
                let value = self.eval_expr(value_expr)?;
                self.write_target(&reference, value.clone())?;
                Ok(value)
            }
            AssignOp::And => {
                let old = self.read_target(&reference)?;
                if !old.truthy() {
                    return Ok(old);
                }
                let value = self.eval_expr(value_expr)?;
                self.write_target(&reference, value.clone())?;
                Ok(value)
            }
            AssignOp::Or => {
                let old = self.read_target(&reference)?;
                if old.truthy() {
                    return Ok(old);
                }
                let value = self.eval_expr(value_expr)?;
                self.write_target(&reference, value.clone())?;
                Ok(value)
            }
            AssignOp::Nullish => {
                let old = self.read_target(&reference)?;
                if !old.is_nullish() {
                    return Ok(old);
                }
                let value = self.eval_expr(value_expr)?;
                self.write_target(&reference, value.clone())?;
                Ok(value)
            }
            other => {
                let old = self.read_target(&reference)?;
                let rhs = self.eval_expr(value_expr)?;
                let bop = match other {
                    AssignOp::Add => BinaryOp::Add,
                    AssignOp::Sub => BinaryOp::Sub,
                    AssignOp::Mul => BinaryOp::Mul,
                    AssignOp::Div => BinaryOp::Div,
                    AssignOp::Mod => BinaryOp::Mod,
                    _ => BinaryOp::Add,
                };
                let result = self.apply_binary(bop, old, rhs)?;
                self.write_target(&reference, result.clone())?;
                Ok(result)
            }
        }
    }

    // ------------------------------------------------------------------
    // Operators and conversions
    // ------------------------------------------------------------------

    fn apply_binary(&mut self, op: BinaryOp, a: Value, b: Value) -> Result<Value, JsError> {
        match op {
            BinaryOp::Add => self.add_values(a, b),
            BinaryOp::Sub => {
                let x = self.to_number_runtime(&a)?;
                let y = self.to_number_runtime(&b)?;
                Ok(Value::Number(x - y))
            }
            BinaryOp::Mul => {
                let x = self.to_number_runtime(&a)?;
                let y = self.to_number_runtime(&b)?;
                Ok(Value::Number(x * y))
            }
            BinaryOp::Div => {
                let x = self.to_number_runtime(&a)?;
                let y = self.to_number_runtime(&b)?;
                Ok(Value::Number(x / y))
            }
            BinaryOp::Mod => {
                let x = self.to_number_runtime(&a)?;
                let y = self.to_number_runtime(&b)?;
                Ok(Value::Number(fmod_f64(x, y)))
            }
            BinaryOp::Pow => {
                let x = self.to_number_runtime(&a)?;
                let y = self.to_number_runtime(&b)?;
                Ok(Value::Number(pow_f64(x, y)))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let pa = self.to_primitive(a, "number")?;
                let pb = self.to_primitive(b, "number")?;
                let res = if let (Value::Str(sa), Value::Str(sb)) = (&pa, &pb) {
                    let (x, y) = (sa.as_str(), sb.as_str());
                    match op {
                        BinaryOp::Lt => x < y,
                        BinaryOp::Le => x <= y,
                        BinaryOp::Gt => x > y,
                        BinaryOp::Ge => x >= y,
                        _ => false,
                    }
                } else {
                    let x = self.to_number_runtime(&pa)?;
                    let y = self.to_number_runtime(&pb)?;
                    match op {
                        BinaryOp::Lt => x < y,
                        BinaryOp::Le => x <= y,
                        BinaryOp::Gt => x > y,
                        BinaryOp::Ge => x >= y,
                        _ => false,
                    }
                };
                Ok(Value::Bool(res))
            }
            BinaryOp::Eq => Ok(Value::Bool(self.loose_eq_runtime(&a, &b)?)),
            BinaryOp::Ne => Ok(Value::Bool(!self.loose_eq_runtime(&a, &b)?)),
            BinaryOp::StrictEq => Ok(Value::Bool(a.strict_eq(&b))),
            BinaryOp::StrictNe => Ok(Value::Bool(!a.strict_eq(&b))),
            BinaryOp::BitAnd => {
                let x = to_int32(self.to_number_runtime(&a)?);
                let y = to_int32(self.to_number_runtime(&b)?);
                Ok(Value::Number((x & y) as f64))
            }
            BinaryOp::BitOr => {
                let x = to_int32(self.to_number_runtime(&a)?);
                let y = to_int32(self.to_number_runtime(&b)?);
                Ok(Value::Number((x | y) as f64))
            }
            BinaryOp::BitXor => {
                let x = to_int32(self.to_number_runtime(&a)?);
                let y = to_int32(self.to_number_runtime(&b)?);
                Ok(Value::Number((x ^ y) as f64))
            }
            BinaryOp::Shl => {
                let x = to_int32(self.to_number_runtime(&a)?) as u32;
                let y = to_uint32(self.to_number_runtime(&b)?) & 31;
                Ok(Value::Number(((x << y) as i32) as f64))
            }
            BinaryOp::Shr => {
                let x = to_int32(self.to_number_runtime(&a)?);
                let y = to_uint32(self.to_number_runtime(&b)?) & 31;
                Ok(Value::Number((x >> y) as f64))
            }
            BinaryOp::UShr => {
                let x = to_int32(self.to_number_runtime(&a)?) as u32;
                let y = to_uint32(self.to_number_runtime(&b)?) & 31;
                Ok(Value::Number((x >> y) as f64))
            }
            BinaryOp::In => {
                let key = self.to_property_key(&a)?;
                let has = self.has_property(&b, &key)?;
                Ok(Value::Bool(has))
            }
        }
    }

    fn opaque_to_primitive(&self, v: &Value) -> bool {
        matches!(v, Value::Object(_))
    }

    pub(crate) fn to_primitive(&mut self, v: Value, hint: &str) -> Result<Value, JsError> {
        if matches!(v, Value::Function(_)) {
            return Ok(Value::str(v.to_string_val()));
        }
        if !self.opaque_to_primitive(&v) {
            return Ok(v);
        }
        let names: [&str; 2] = if hint == "string" {
            ["toString", "valueOf"]
        } else {
            ["valueOf", "toString"]
        };
        for name in names {
            let m = self.get_member(&v, name);
            if let Ok(f @ Value::Function(_)) = m {
                let r = self.call_value(f, v.clone(), Vec::new())?;
                if !matches!(r, Value::Object(_) | Value::Function(_)) {
                    return Ok(r);
                }
            }
        }
        Ok(Value::str(v.to_string_val()))
    }

    pub(crate) fn to_number_runtime(&mut self, v: &Value) -> Result<f64, JsError> {
        if matches!(v, Value::Object(_)) {
            let p = self.to_primitive(v.clone(), "number")?;
            return Ok(p.to_number());
        }
        Ok(v.to_number())
    }

    pub(crate) fn to_string_runtime(&mut self, v: &Value) -> Result<String, JsError> {
        if matches!(v, Value::Object(_)) {
            let p = self.to_primitive(v.clone(), "string")?;
            return Ok(p.to_string_val());
        }
        Ok(v.to_string_val())
    }

    pub(crate) fn value_to_display_string(&mut self, v: &Value) -> Result<String, JsError> {
        self.to_string_runtime(v)
    }

    pub(crate) fn to_property_key(&mut self, v: &Value) -> Result<String, JsError> {
        match v {
            Value::Str(s) => Ok((**s).clone()),
            Value::Number(n) => Ok(number_to_string(*n)),
            _ => self.to_string_runtime(v),
        }
    }

    fn add_values(&mut self, a: Value, b: Value) -> Result<Value, JsError> {
        let pa = self.to_primitive(a, "default")?;
        let pb = self.to_primitive(b, "default")?;
        if matches!(pa, Value::Str(_)) || matches!(pb, Value::Str(_)) {
            Ok(Value::str(format!(
                "{}{}",
                pa.to_string_val(),
                pb.to_string_val()
            )))
        } else {
            Ok(Value::Number(pa.to_number() + pb.to_number()))
        }
    }

    fn loose_eq_runtime(&mut self, a: &Value, b: &Value) -> Result<bool, JsError> {
        let a_obj = matches!(a, Value::Object(_) | Value::Function(_));
        let b_obj = matches!(b, Value::Object(_) | Value::Function(_));
        if a_obj && b_obj {
            return Ok(a.strict_eq(b));
        }
        if a_obj {
            let p = self.to_primitive(a.clone(), "default")?;
            return self.loose_eq_runtime(&p, b);
        }
        if b_obj {
            let p = self.to_primitive(b.clone(), "default")?;
            return self.loose_eq_runtime(a, &p);
        }
        Ok(a.loose_eq(b))
    }

    // ------------------------------------------------------------------
    // Calls
    // ------------------------------------------------------------------

    /// Invoke any callable value with an explicit `this` and argument list.
    /// Native callbacks (array methods, event listeners) go through here.
    pub fn call_value(&mut self, callee: Value, this: Value, args: Vec<Value>) -> Result<Value, JsError> {
        let func = match callee {
            Value::Function(f) => f,
            other => {
                return Err(JsError::runtime(format!(
                    "TypeError: {} is not a function",
                    other.to_string_val()
                )))
            }
        };
        self.tick()?;
        if self.call_depth >= MAX_CALL_DEPTH {
            return Err(JsError::fatal("RangeError: Maximum call stack size exceeded"));
        }
        self.call_depth += 1;
        let result = if let Some(native) = func.native {
            let this_arg = if func.is_arrow {
                func.lexical_this.clone().unwrap_or(Value::Undefined)
            } else {
                this
            };
            native(self, this_arg, args)
        } else {
            let old_env = self.env.clone();
            let old_this = self.current_this.clone();
            let parent = func.env.clone().unwrap_or_else(|| self.global.clone());
            let call_env = Scope::new(Some(parent), true, false);
            {
                let mut e = call_env.borrow_mut();
                for (i, p) in func.params.iter().enumerate() {
                    e.vars.push((
                        p.clone(),
                        Binding {
                            value: args.get(i).cloned().unwrap_or(Value::Undefined),
                            is_const: false,
                        },
                    ));
                }
                e.vars.push((
                    "arguments".to_string(),
                    Binding {
                        value: Value::Object(Object::new(ObjKind::Array(args.clone()))),
                        is_const: false,
                    },
                ));
            }
            self.env = call_env;
            self.current_this = if func.is_arrow {
                func.lexical_this.clone().unwrap_or(Value::Undefined)
            } else {
                this
            };
            let body_res = (|| -> Result<Flow, JsError> {
                self.hoist_stmts(&func.body)?;
                self.exec_stmts_inner(&func.body)
            })();
            self.env = old_env;
            self.current_this = old_this;
            match body_res {
                Ok(Flow::Return(v)) => Ok(v),
                Ok(_) => Ok(Value::Undefined),
                Err(e) => Err(e),
            }
        };
        self.call_depth = self.call_depth.saturating_sub(1);
        result
    }

    pub(crate) fn construct_value(&mut self, callee: Value, args: Vec<Value>) -> Result<Value, JsError> {
        let ctor_name = match &callee {
            Value::Function(f) if f.native.is_some() => f.name.clone(),
            _ => String::new(),
        };
        // Primitives returned by new String/Number/Boolean (simplified boxless
        // model) are accepted; Error/Array/Object return their own objects.
        let obj = Object::new(ObjKind::Plain);
        let result = self.call_value(callee, Value::Object(obj.clone()), args)?;
        match ctor_name.as_str() {
            "String" | "Number" | "Boolean" => return Ok(result),
            _ => {}
        }
        match result {
            Value::Object(_) | Value::Function(_) => Ok(result),
            _ => Ok(Value::Object(obj)),
        }
    }
}

enum RefTarget {
    Var(String),
    Member(Value, String),
}

fn collect_var_names(stmts: &[Stmt], out: &mut Vec<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::VarDecl {
                kind: VarKind::Var,
                decls,
            } => {
                for (name, _) in decls {
                    out.push(name.clone());
                }
            }
            Stmt::Block(body) => collect_var_names(body, out),
            Stmt::If { cons, alt, .. } => {
                collect_var_names(core::slice::from_ref(cons.as_ref()), out);
                if let Some(a) = alt {
                    collect_var_names(core::slice::from_ref(a.as_ref()), out);
                }
            }
            Stmt::While { body, .. } | Stmt::DoWhile { body, .. } => {
                collect_var_names(core::slice::from_ref(body.as_ref()), out);
            }
            Stmt::For { init, body, .. } => {
                if let Some(ForInit::VarDecl {
                    kind: VarKind::Var,
                    decls,
                }) = init
                {
                    for (name, _) in decls {
                        out.push(name.clone());
                    }
                }
                collect_var_names(core::slice::from_ref(body.as_ref()), out);
            }
            Stmt::ForIn {
                var,
                declare,
                body,
                ..
            } => {
                if *declare {
                    out.push(var.clone());
                }
                collect_var_names(core::slice::from_ref(body.as_ref()), out);
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                collect_var_names(body, out);
                if let Some((_, cbody)) = catch {
                    collect_var_names(cbody, out);
                }
                if let Some(fbody) = finally {
                    collect_var_names(fbody, out);
                }
            }
            _ => {}
        }
    }
}
