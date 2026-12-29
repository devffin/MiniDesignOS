//! Recursive-descent parser for the MiniDesignOS JavaScript subset.

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::ast::*;
use super::lexer::{lex, Token, TokenKind};

const MAX_PARSE_DEPTH: u32 = 128;

pub fn parse_program(src: &str) -> Result<Vec<Stmt>, String> {
    let tokens = lex(src)?;
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let body = p.parse_program_body()?;
    if !p.at_eof() {
        return Err(format!("unexpected token {}", p.describe_current()));
    }
    Ok(body)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: u32,
}

impl Parser {
    fn cur(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn nth(&self, n: usize) -> &Token {
        self.tokens
            .get(self.pos + n)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn nth_kind(&self, n: usize) -> &TokenKind {
        &self.nth(n).kind
    }

    fn bump(&mut self) -> Token {
        let t = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn at_eof(&self) -> bool {
        matches!(self.cur().kind, TokenKind::Eof)
    }

    fn at_punct(&self, p: &str) -> bool {
        matches!(&self.cur().kind, TokenKind::Punct(s) if *s == p)
    }

    fn at_ident(&self, name: &str) -> bool {
        matches!(&self.cur().kind, TokenKind::Ident(s) if s == name)
    }

    fn nth_is_punct(&self, n: usize, p: &str) -> bool {
        matches!(self.nth_kind(n), TokenKind::Punct(s) if *s == p)
    }

    fn nth_is_ident(&self, n: usize, name: &str) -> bool {
        matches!(self.nth_kind(n), TokenKind::Ident(s) if s == name)
    }

    fn eat_punct(&mut self, p: &str) -> bool {
        if self.at_punct(p) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, p: &str) -> Result<(), String> {
        if self.eat_punct(p) {
            Ok(())
        } else {
            Err(format!("expected '{}' but found {}", p, self.describe_current()))
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        match &self.cur().kind {
            TokenKind::Ident(s) => {
                let name = s.clone();
                self.bump();
                Ok(name)
            }
            _ => Err(format!("expected identifier but found {}", self.describe_current())),
        }
    }

    fn describe_current(&self) -> String {
        match &self.cur().kind {
            TokenKind::Number(n) => format!("number {}", n),
            TokenKind::String(_) => "string".to_string(),
            TokenKind::Ident(s) => format!("'{}'", s),
            TokenKind::Punct(p) => format!("'{}'", p),
            TokenKind::Eof => "end of script".to_string(),
        }
    }

    fn expect_ident_like(&mut self) -> Result<String, String> {
        match &self.cur().kind {
            TokenKind::Ident(s) => {
                let name = s.clone();
                self.bump();
                Ok(name)
            }
            _ => Err(format!("expected property name but found {}", self.describe_current())),
        }
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err("script is too deeply nested".to_string());
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_program_body(&mut self) -> Result<Vec<Stmt>, String> {
        let mut body = Vec::new();
        while !self.at_eof() {
            body.push(self.parse_statement()?);
        }
        Ok(body)
    }

    fn parse_statement(&mut self) -> Result<Stmt, String> {
        self.enter()?;
        let res = self.parse_statement_inner();
        self.leave();
        res
    }

    fn parse_statement_inner(&mut self) -> Result<Stmt, String> {
        if self.eat_punct(";") {
            return Ok(Stmt::Empty);
        }
        if self.at_punct("{") {
            return Ok(Stmt::Block(self.parse_block()?));
        }
        if self.at_ident("var") || self.at_ident("let") || self.at_ident("const") {
            let kind = self.parse_var_kind();
            let decls = self.parse_var_decls()?;
            self.consume_semicolon();
            return Ok(Stmt::VarDecl { kind, decls });
        }
        if self.at_ident("function") {
            self.bump();
            let name = self.expect_ident()?;
            let (params, body) = self.parse_function_tail()?;
            return Ok(Stmt::FunctionDecl { name, params, body });
        }
        if self.at_ident("if") {
            self.bump();
            self.expect_punct("(")?;
            let test = self.parse_expression()?;
            self.expect_punct(")")?;
            let cons = Box::new(self.parse_statement()?);
            let alt = if self.at_ident("else") {
                self.bump();
                Some(Box::new(self.parse_statement()?))
            } else {
                None
            };
            return Ok(Stmt::If { test, cons, alt });
        }
        if self.at_ident("while") {
            self.bump();
            self.expect_punct("(")?;
            let test = self.parse_expression()?;
            self.expect_punct(")")?;
            let body = Box::new(self.parse_statement()?);
            return Ok(Stmt::While { test, body });
        }
        if self.at_ident("do") {
            self.bump();
            let body = Box::new(self.parse_statement()?);
            if !self.at_ident("while") {
                return Err("expected 'while' after do body".to_string());
            }
            self.bump();
            self.expect_punct("(")?;
            let test = self.parse_expression()?;
            self.expect_punct(")")?;
            self.consume_semicolon();
            return Ok(Stmt::DoWhile { body, test });
        }
        if self.at_ident("for") {
            return self.parse_for();
        }
        if self.at_ident("return") {
            self.bump();
            let nl = self.cur().newline_before;
            if self.at_punct(";") || self.at_punct("}") || self.at_eof() || nl {
                self.consume_semicolon();
                return Ok(Stmt::Return(None));
            }
            let expr = self.parse_expression()?;
            self.consume_semicolon();
            return Ok(Stmt::Return(Some(expr)));
        }
        if self.at_ident("break") {
            self.bump();
            self.consume_semicolon();
            return Ok(Stmt::Break);
        }
        if self.at_ident("continue") {
            self.bump();
            self.consume_semicolon();
            return Ok(Stmt::Continue);
        }
        if self.at_ident("throw") {
            self.bump();
            if self.cur().newline_before {
                return Err("newline after throw".to_string());
            }
            let expr = self.parse_expression()?;
            self.consume_semicolon();
            return Ok(Stmt::Throw(expr));
        }
        if self.at_ident("try") {
            return self.parse_try();
        }
        let expr = self.parse_expression()?;
        self.consume_semicolon();
        Ok(Stmt::Expr(expr))
    }

    fn parse_try(&mut self) -> Result<Stmt, String> {
        self.bump(); // try
        let body = self.parse_block()?;
        let mut catch = None;
        if self.at_ident("catch") {
            self.bump();
            let param = if self.eat_punct("(") {
                let name = self.expect_ident()?;
                self.expect_punct(")")?;
                name
            } else {
                "_error".to_string()
            };
            catch = Some((param, self.parse_block()?));
        }
        let mut finally = None;
        if self.at_ident("finally") {
            self.bump();
            finally = Some(self.parse_block()?);
        }
        if catch.is_none() && finally.is_none() {
            return Err("try requires catch or finally".to_string());
        }
        Ok(Stmt::Try { body, catch, finally })
    }

    fn parse_var_kind(&mut self) -> VarKind {
        let kind = if self.at_ident("var") {
            VarKind::Var
        } else if self.at_ident("let") {
            VarKind::Let
        } else {
            VarKind::Const
        };
        self.bump();
        kind
    }

    fn parse_var_decls(&mut self) -> Result<Vec<(String, Option<Expr>)>, String> {
        let mut decls = Vec::new();
        loop {
            let name = self.expect_ident()?;
            let init = if self.eat_punct("=") {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            decls.push((name, init));
            if !self.eat_punct(",") {
                break;
            }
        }
        Ok(decls)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect_punct("{")?;
        let mut body = Vec::new();
        while !self.at_punct("}") && !self.at_eof() {
            body.push(self.parse_statement()?);
        }
        self.expect_punct("}")?;
        Ok(body)
    }

    /// Parse `(params) { body }` after the function name.
    fn parse_function_tail(&mut self) -> Result<(Vec<String>, Rc<Vec<Stmt>>), String> {
        self.expect_punct("(")?;
        let mut params = Vec::new();
        while !self.at_punct(")") && !self.at_eof() {
            let name = self.expect_ident()?;
            params.push(name);
            if !self.eat_punct(",") {
                break;
            }
            if params.len() > 32 {
                return Err("too many function parameters".to_string());
            }
        }
        self.expect_punct(")")?;
        let body = Rc::new(self.parse_block()?);
        Ok((params, body))
    }

    fn parse_for(&mut self) -> Result<Stmt, String> {
        self.bump(); // for
        self.expect_punct("(")?;
        // for (let x of arr) / for (let k in obj)
        if self.at_ident("var") || self.at_ident("let") || self.at_ident("const") {
            let kind = self.parse_var_kind();
            if let TokenKind::Ident(name) = self.cur().kind.clone() {
                if self.nth_is_ident(1, "in") || self.nth_is_ident(1, "of") {
                    self.bump();
                    let op = self.expect_ident()?;
                    let iterable = self.parse_expression()?;
                    self.expect_punct(")")?;
                    let body = Box::new(self.parse_statement()?);
                    return Ok(Stmt::ForIn {
                        var: name,
                        declare: true,
                        iterable,
                        body,
                        of: op == "of",
                    });
                }
            }
            let mark = self.pos;
            let decls = self.parse_var_decls_for()?;
            let _ = mark;
            // Declarations end before ';'. Handle for (var x = ...; ...; ...)
            // if a single declaration name wasn't caught above.
            self.expect_punct(";")?;
            let test = if self.at_punct(";") {
                None
            } else {
                Some(self.parse_expression()?)
            };
            self.expect_punct(";")?;
            let update = if self.at_punct(")") {
                None
            } else {
                Some(self.parse_expression()?)
            };
            self.expect_punct(")")?;
            let body = Box::new(self.parse_statement()?);
            return Ok(Stmt::For {
                init: Some(ForInit::VarDecl { kind, decls }),
                test,
                update,
                body,
            });
        }
        // for (x in obj) / for (x of arr) without declaration.
        if matches!(self.cur().kind, TokenKind::Ident(_))
            && (self.nth_is_ident(1, "in") || self.nth_is_ident(1, "of"))
        {
            let name = self.expect_ident()?;
            let op = self.expect_ident()?;
            let iterable = self.parse_expression()?;
            self.expect_punct(")")?;
            let body = Box::new(self.parse_statement()?);
            return Ok(Stmt::ForIn {
                var: name,
                declare: false,
                iterable,
                body,
                of: op == "of",
            });
        }
        let init = if self.at_punct(";") {
            None
        } else {
            Some(ForInit::Expr(self.parse_expression()?))
        };
        self.expect_punct(";")?;
        let test = if self.at_punct(";") {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect_punct(";")?;
        let update = if self.at_punct(")") {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect_punct(")")?;
        let body = Box::new(self.parse_statement()?);
        Ok(Stmt::For {
            init,
            test,
            update,
            body,
        })
    }

    fn parse_var_decls_for(&mut self) -> Result<Vec<(String, Option<Expr>)>, String> {
        let mut decls = Vec::new();
        loop {
            let name = self.expect_ident()?;
            let init = if self.eat_punct("=") {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            decls.push((name, init));
            if !self.eat_punct(",") {
                break;
            }
        }
        Ok(decls)
    }

    fn consume_semicolon(&mut self) {
        self.eat_punct(";");
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    fn parse_expression(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let res = (|| {
            let first = self.parse_assignment()?;
            if !self.at_punct(",") {
                return Ok(first);
            }
            let mut items = vec![first];
            while self.eat_punct(",") {
                items.push(self.parse_assignment()?);
            }
            Ok(Expr::Sequence(items))
        })();
        self.leave();
        res
    }

    fn parse_assignment(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let res = (|| {
            let lhs = self.parse_conditional()?;
            let op = if self.at_punct("=") {
                Some(AssignOp::Assign)
            } else if self.at_punct("+=") {
                Some(AssignOp::Add)
            } else if self.at_punct("-=") {
                Some(AssignOp::Sub)
            } else if self.at_punct("*=") {
                Some(AssignOp::Mul)
            } else if self.at_punct("/=") {
                Some(AssignOp::Div)
            } else if self.at_punct("%=") {
                Some(AssignOp::Mod)
            } else if self.at_punct("&&=") {
                Some(AssignOp::And)
            } else if self.at_punct("||=") {
                Some(AssignOp::Or)
            } else if self.at_punct("??=") {
                Some(AssignOp::Nullish)
            } else {
                None
            };
            let Some(op) = op else {
                return Ok(lhs);
            };
            if !expr_is_assignable(&lhs) {
                return Err(format!("invalid assignment target near {}", self.describe_current()));
            }
            self.bump();
            let value = self.parse_assignment()?;
            Ok(Expr::Assign {
                op,
                target: Box::new(lhs),
                value: Box::new(value),
            })
        })();
        self.leave();
        res
    }

    fn parse_conditional(&mut self) -> Result<Expr, String> {
        let test = self.parse_binary(1)?;
        if !self.eat_punct("?") {
            return Ok(test);
        }
        let cons = self.parse_assignment()?;
        self.expect_punct(":")?;
        let alt = self.parse_assignment()?;
        Ok(Expr::Conditional {
            test: Box::new(test),
            cons: Box::new(cons),
            alt: Box::new(alt),
        })
    }

    fn binary_op(&self) -> Option<(u8, BinOrLogic, bool)> {
        // (precedence, op, right_associative)
        let kind = &self.cur().kind;
        match kind {
            TokenKind::Punct("??") => Some((1, BinOrLogic::Logic(LogicalOp::Nullish), false)),
            TokenKind::Punct("||") => Some((1, BinOrLogic::Logic(LogicalOp::Or), false)),
            TokenKind::Punct("&&") => Some((2, BinOrLogic::Logic(LogicalOp::And), false)),
            TokenKind::Punct("|") => Some((3, BinOrLogic::Bin(BinaryOp::BitOr), false)),
            TokenKind::Punct("^") => Some((4, BinOrLogic::Bin(BinaryOp::BitXor), false)),
            TokenKind::Punct("&") => Some((5, BinOrLogic::Bin(BinaryOp::BitAnd), false)),
            TokenKind::Punct("==") => Some((6, BinOrLogic::Bin(BinaryOp::Eq), false)),
            TokenKind::Punct("!=") => Some((6, BinOrLogic::Bin(BinaryOp::Ne), false)),
            TokenKind::Punct("===") => Some((6, BinOrLogic::Bin(BinaryOp::StrictEq), false)),
            TokenKind::Punct("!==") => Some((6, BinOrLogic::Bin(BinaryOp::StrictNe), false)),
            TokenKind::Punct("<") => Some((7, BinOrLogic::Bin(BinaryOp::Lt), false)),
            TokenKind::Punct("<=") => Some((7, BinOrLogic::Bin(BinaryOp::Le), false)),
            TokenKind::Punct(">") => Some((7, BinOrLogic::Bin(BinaryOp::Gt), false)),
            TokenKind::Punct(">=") => Some((7, BinOrLogic::Bin(BinaryOp::Ge), false)),
            TokenKind::Ident(s) if s == "in" => Some((7, BinOrLogic::Bin(BinaryOp::In), false)),
            TokenKind::Punct("<<") => Some((8, BinOrLogic::Bin(BinaryOp::Shl), false)),
            TokenKind::Punct(">>") => Some((8, BinOrLogic::Bin(BinaryOp::Shr), false)),
            TokenKind::Punct(">>>") => Some((8, BinOrLogic::Bin(BinaryOp::UShr), false)),
            TokenKind::Punct("+") => Some((9, BinOrLogic::Bin(BinaryOp::Add), false)),
            TokenKind::Punct("-") => Some((9, BinOrLogic::Bin(BinaryOp::Sub), false)),
            TokenKind::Punct("*") => Some((10, BinOrLogic::Bin(BinaryOp::Mul), false)),
            TokenKind::Punct("/") => Some((10, BinOrLogic::Bin(BinaryOp::Div), false)),
            TokenKind::Punct("%") => Some((10, BinOrLogic::Bin(BinaryOp::Mod), false)),
            TokenKind::Punct("**") => Some((11, BinOrLogic::Bin(BinaryOp::Pow), true)),
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, String> {
        self.enter()?;
        let res = (|| {
            let mut left = self.parse_unary()?;
            loop {
                let Some((prec, op, right_assoc)) = self.binary_op() else { break };
                if prec < min_prec {
                    break;
                }
                self.bump();
                let next_min = if right_assoc { prec } else { prec + 1 };
                let right = self.parse_binary(next_min)?;
                left = match op {
                    BinOrLogic::Logic(lop) => Expr::Logical {
                        op: lop,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    BinOrLogic::Bin(bop) => Expr::Binary {
                        op: bop,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                };
            }
            Ok(left)
        })();
        self.leave();
        res
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        let op = if self.at_punct("!") {
            Some(UnaryOp::Not)
        } else if self.at_punct("~") {
            Some(UnaryOp::BitNot)
        } else if self.at_punct("+") {
            Some(UnaryOp::Pos)
        } else if self.at_punct("-") {
            Some(UnaryOp::Neg)
        } else if self.at_ident("typeof") {
            Some(UnaryOp::TypeOf)
        } else if self.at_ident("void") {
            Some(UnaryOp::Void)
        } else if self.at_ident("delete") {
            Some(UnaryOp::Delete)
        } else {
            None
        };
        if let Some(op) = op {
            self.bump();
            let expr = self.parse_unary()?;
            return Ok(Expr::Unary {
                op,
                expr: Box::new(expr),
            });
        }
        if self.at_punct("++") || self.at_punct("--") {
            let op = if self.at_punct("++") {
                UpdateOp::Inc
            } else {
                UpdateOp::Dec
            };
            self.bump();
            let expr = self.parse_unary()?;
            if !expr_is_assignable(&expr) {
                return Err("invalid update target".to_string());
            }
            return Ok(Expr::Update {
                op,
                prefix: true,
                expr: Box::new(expr),
            });
        }
        if self.at_ident("new") {
            self.bump();
            return self.parse_new_tail();
        }
        self.parse_postfix()
    }

    fn parse_new_tail(&mut self) -> Result<Expr, String> {
        let mut callee = self.parse_primary()?;
        loop {
            if self.eat_punct(".") {
                let name = self.expect_ident_like()?;
                callee = Expr::Member {
                    object: Box::new(callee),
                    name,
                };
            } else if self.eat_punct("[") {
                let index = self.parse_expression()?;
                self.expect_punct("]")?;
                callee = Expr::Index {
                    object: Box::new(callee),
                    index: Box::new(index),
                };
            } else {
                break;
            }
        }
        let args = if self.at_punct("(") {
            self.parse_arguments()?
        } else {
            Vec::new()
        };
        Ok(Expr::New {
            callee: Box::new(callee),
            args,
        })
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.at_punct(".") {
                self.bump();
                let name = self.expect_ident_like()?;
                expr = Expr::Member {
                    object: Box::new(expr),
                    name,
                };
            } else if self.at_punct("[") {
                self.bump();
                let index = self.parse_expression()?;
                self.expect_punct("]")?;
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                };
            } else if self.at_punct("(") {
                let args = self.parse_arguments()?;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    args,
                };
            } else if (self.at_punct("++") || self.at_punct("--")) && !self.cur().newline_before {
                let op = if self.at_punct("++") {
                    UpdateOp::Inc
                } else {
                    UpdateOp::Dec
                };
                if !expr_is_assignable(&expr) {
                    return Err("invalid update target".to_string());
                }
                self.bump();
                expr = Expr::Update {
                    op,
                    prefix: false,
                    expr: Box::new(expr),
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_arguments(&mut self) -> Result<Vec<Expr>, String> {
        self.expect_punct("(")?;
        let mut args = Vec::new();
        while !self.at_punct(")") && !self.at_eof() {
            args.push(self.parse_assignment()?);
            if !self.eat_punct(",") {
                break;
            }
            if args.len() > 64 {
                return Err("too many call arguments".to_string());
            }
        }
        self.expect_punct(")")?;
        Ok(args)
    }

    /// Check whether the `(` at the current position opens arrow parameters.
    fn paren_is_arrow(&self) -> bool {
        if !self.at_punct("(") {
            return false;
        }
        let mut depth = 0i32;
        let mut i = 0usize;
        loop {
            match self.nth_kind(i) {
                TokenKind::Punct("(") => depth += 1,
                TokenKind::Punct(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return self.nth_is_punct(i + 1, "=>");
                    }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
            if i > 256 {
                return false;
            }
        }
    }

    fn parse_arrow(&mut self) -> Result<Expr, String> {
        let mut params = Vec::new();
        if self.at_punct("(") {
            self.bump();
            while !self.at_punct(")") && !self.at_eof() {
                params.push(self.expect_ident()?);
                if !self.eat_punct(",") {
                    break;
                }
                if params.len() > 32 {
                    return Err("too many arrow parameters".to_string());
                }
            }
            self.expect_punct(")")?;
        } else {
            params.push(self.expect_ident()?);
        }
        self.expect_punct("=>")?;
        let body = if self.at_punct("{") {
            Rc::new(self.parse_block()?)
        } else {
            let expr = self.parse_assignment()?;
            Rc::new(vec![Stmt::Return(Some(expr))])
        };
        Ok(Expr::Function(Rc::new(FunctionExpr {
            name: None,
            params,
            body,
            is_arrow: true,
        })))
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let res = self.parse_primary_inner();
        self.leave();
        res
    }

    fn parse_primary_inner(&mut self) -> Result<Expr, String> {
        if let TokenKind::Number(n) = self.cur().kind {
            self.bump();
            return Ok(Expr::Literal(Lit::Number(n)));
        }
        if let TokenKind::String(s) = self.cur().kind.clone() {
            self.bump();
            return Ok(Expr::Literal(Lit::String(s)));
        }
        if self.at_punct("(") {
            if self.paren_is_arrow() {
                return self.parse_arrow();
            }
            self.bump();
            let expr = self.parse_expression()?;
            self.expect_punct(")")?;
            return Ok(expr);
        }
        if self.at_punct("[") {
            self.bump();
            let mut items = Vec::new();
            while !self.at_punct("]") && !self.at_eof() {
                if self.at_punct(",") {
                    items.push(Expr::Literal(Lit::Null));
                    self.bump();
                    continue;
                }
                items.push(self.parse_assignment()?);
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct("]")?;
            return Ok(Expr::Array(items));
        }
        if self.at_punct("{") {
            self.bump();
            let mut props = Vec::new();
            while !self.at_punct("}") && !self.at_eof() {
                let key = match &self.cur().kind {
                    TokenKind::Ident(s) | TokenKind::String(s) => {
                        let k = s.clone();
                        self.bump();
                        k
                    }
                    TokenKind::Number(n) => {
                        let k = super::value::number_to_string(*n);
                        self.bump();
                        k
                    }
                    _ => return Err(format!("bad object key {}", self.describe_current())),
                };
                let value = if self.eat_punct(":") {
                    self.parse_assignment()?
                } else if self.at_punct("(") {
                    let (params, body) = self.parse_function_tail()?;
                    Expr::Function(Rc::new(FunctionExpr {
                        name: Some(key.clone()),
                        params,
                        body,
                        is_arrow: false,
                    }))
                } else {
                    Expr::Ident(key.clone())
                };
                props.push((key, value));
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct("}")?;
            return Ok(Expr::Object(props));
        }
        if self.at_ident("function") {
            self.bump();
            let name = if matches!(self.cur().kind, TokenKind::Ident(_)) {
                Some(self.expect_ident()?)
            } else {
                None
            };
            let (params, body) = self.parse_function_tail()?;
            return Ok(Expr::Function(Rc::new(FunctionExpr {
                name,
                params,
                body,
                is_arrow: false,
            })));
        }
        if self.at_ident("true") {
            self.bump();
            return Ok(Expr::Literal(Lit::Bool(true)));
        }
        if self.at_ident("false") {
            self.bump();
            return Ok(Expr::Literal(Lit::Bool(false)));
        }
        if self.at_ident("null") {
            self.bump();
            return Ok(Expr::Literal(Lit::Null));
        }
        if self.at_ident("this") {
            self.bump();
            return Ok(Expr::This);
        }
        if let TokenKind::Ident(s) = self.cur().kind.clone() {
            if matches!(s.as_str(), "if" | "else" | "while" | "for" | "return" | "break" | "continue" | "var" | "let" | "const" | "function" | "try" | "catch" | "finally" | "throw" | "do") {
                return Err(format!("unexpected keyword '{}'", s));
            }
            self.bump();
            if self.at_punct("=>") {
                // Single-parameter arrow function.
                let params = vec![s];
                self.bump();
                let body = if self.at_punct("{") {
                    Rc::new(self.parse_block()?)
                } else {
                    let expr = self.parse_assignment()?;
                    Rc::new(vec![Stmt::Return(Some(expr))])
                };
                return Ok(Expr::Function(Rc::new(FunctionExpr {
                    name: None,
                    params,
                    body,
                    is_arrow: true,
                })));
            }
            return Ok(Expr::Ident(s));
        }
        Err(format!("unexpected token {}", self.describe_current()))
    }
}

enum BinOrLogic {
    Bin(BinaryOp),
    Logic(LogicalOp),
}
