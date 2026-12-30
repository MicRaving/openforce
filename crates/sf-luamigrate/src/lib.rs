// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-luamigrate - rewrites a Lua 4.0 source (the engine's dialect: custom campaigns, maps,
//! SFSF-style mods) as Lua 5.5 source that `sf-lua` runs (`docs/spec/LUA-55-PLAN.md` §6.2).
//!
//! The source is read by the 5.5 parser in its 4.0 mode, which keeps every name, and printed
//! back. What changes:
//!
//! * `%name` (a value frozen when the closure is created) becomes the plain name. 5.x
//!   closures see the *variable*, so where that could differ - the local is assigned after
//!   its declaration, the captured name is a global, or the function declares a variable of
//!   the same name - the function is wrapped to take its own copy:
//!   `(function(x) return function() ... x ... end end)(x)`.
//! * the 4.0 `for k, v in t do` becomes `for k, v in pairs(t) do`;
//! * the implicit `arg` table of a vararg function becomes `local arg = table.pack(...)`;
//! * an assigned loop variable (legal in 4.0, read-only in 5.5) gets a local copy;
//! * 5.5 reserved words that 4.0 treats as names (`true`, `false`, `goto`, `global`) are
//!   renamed with a trailing underscore;
//! * `and`/`or` precedence is made explicit with parentheses (4.0 gives them one level).
//!
//! Comments and the original layout are not preserved: the output is canonical, starts with
//! the `--!lua55` marker, and is meant for the automated path, not for reading.

use std::fmt::Write as _;

pub mod decomp;

use sf_lua::ast55::*;
use sf_lua::{parse55, Dialect, LuaError, LUA55_MARKER};

/// What the migration did to one source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub functions: usize,
    /// `%name` captures printed as plain names.
    pub upvalues_plain: usize,
    /// `%name` captures that needed a wrapper because the local is reassigned.
    pub upvalues_wrapped_assigned: usize,
    /// `%name` captures of a global (frozen by a wrapper unless `freeze_globals` is off).
    pub upvalues_wrapped_global: usize,
    /// `%name` captures whose name the function also declares itself.
    pub upvalues_wrapped_shadow: usize,
    pub legacy_for: usize,
    pub arg_locals: usize,
    pub loop_var_copies: usize,
    pub renamed_keywords: usize,
}

impl Report {
    pub fn add(&mut self, o: &Report) {
        self.functions += o.functions;
        self.upvalues_plain += o.upvalues_plain;
        self.upvalues_wrapped_assigned += o.upvalues_wrapped_assigned;
        self.upvalues_wrapped_global += o.upvalues_wrapped_global;
        self.upvalues_wrapped_shadow += o.upvalues_wrapped_shadow;
        self.legacy_for += o.legacy_for;
        self.arg_locals += o.arg_locals;
        self.loop_var_copies += o.loop_var_copies;
        self.renamed_keywords += o.renamed_keywords;
    }
}

/// Knobs of the rewrite.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Freeze a captured *global* with a wrapper (exact) instead of reading it live (shorter).
    pub freeze_globals: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            freeze_globals: true,
        }
    }
}

/// The migrated text and what was done.
#[derive(Clone, Debug)]
pub struct Migrated {
    pub text: String,
    pub report: Report,
}

/// Migrate one 4.0 source. A source that is already 5.5 (carries the marker) is returned as
/// it is.
pub fn migrate(chunk_name: &str, src: &[u8]) -> Result<Migrated, LuaError> {
    migrate_with(chunk_name, src, Options::default())
}

pub fn migrate_with(chunk_name: &str, src: &[u8], opts: Options) -> Result<Migrated, LuaError> {
    if sf_lua::wants_lua55(src) {
        return Ok(Migrated {
            text: String::from_utf8_lossy(src).into_owned(),
            report: Report::default(),
        });
    }
    let chunk = parse55(chunk_name, src, Dialect::Lua40)?;
    let mut p = Printer {
        out: String::new(),
        indent: 0,
        chunk: &chunk,
        opts,
        report: Report::default(),
        renames: Vec::new(),
    };
    let _ = writeln!(p.out, "{LUA55_MARKER}");
    let _ = writeln!(
        p.out,
        "-- migrated from Lua 4.0 by sf-luamigrate: {chunk_name}"
    );
    if chunk.main.uses_arg {
        p.line("local arg = table.pack(...)");
        p.report.arg_locals += 1;
    }
    p.block(&chunk.main.body);
    Ok(Migrated {
        text: p.out,
        report: p.report,
    })
}

/// Print an already-built 5.5 syntax tree with the marker and a leading comment.
pub(crate) fn print_ast(chunk_name: &str, chunk: &Chunk, opts: Options, what: &str) -> String {
    let mut p = Printer {
        out: String::new(),
        indent: 0,
        chunk,
        opts,
        report: Report::default(),
        renames: Vec::new(),
    };
    let _ = writeln!(p.out, "{LUA55_MARKER}");
    let _ = writeln!(p.out, "-- {what}: {chunk_name}");
    if chunk.main.uses_arg {
        p.line("local arg = table.pack(...)");
    }
    p.block(&chunk.main.body);
    p.out
}

struct Printer<'a> {
    out: String,
    indent: usize,
    chunk: &'a Chunk,
    opts: Options,
    report: Report,
    /// Per function being printed: the renames of its `%name` captures.
    renames: Vec<Vec<(String, String)>>,
}

const KEYWORDS: [&str; 23] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while", "global",
];

fn is_keyword(s: &str) -> bool {
    KEYWORDS.contains(&s)
}

/// Binary operator levels of 5.5 (higher binds tighter) and associativity.
fn level(op: BinOp) -> (u8, bool) {
    match op {
        BinOp::Or => (1, false),
        BinOp::And => (2, false),
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => (3, false),
        BinOp::Bor => (4, false),
        BinOp::Bxor => (5, false),
        BinOp::Band => (6, false),
        BinOp::Shl | BinOp::Shr => (7, false),
        BinOp::Concat => (8, true),
        BinOp::Add | BinOp::Sub => (9, false),
        BinOp::Mul | BinOp::Div | BinOp::Idiv | BinOp::Mod => (10, false),
        BinOp::Pow => (12, true),
    }
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Idiv => "//",
        BinOp::Mod => "%",
        BinOp::Pow => "^",
        BinOp::Concat => "..",
        BinOp::Eq => "==",
        BinOp::Ne => "~=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Band => "&",
        BinOp::Bor => "|",
        BinOp::Bxor => "~",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
    }
}

/// Precedence level of an expression's outermost operator (atoms bind tightest).
fn expr_level(e: &Expr) -> u8 {
    match e {
        Expr::Bin(op, ..) => level(*op).0,
        Expr::Un(..) => 11,
        _ => 100,
    }
}

fn number_text(n: f64) -> String {
    if n.is_infinite() {
        return "1e999".into();
    }
    if n.is_nan() {
        return "(0/0)".into();
    }
    if n == n.trunc() && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    if n.abs() >= 1e15 || (n != 0.0 && n.abs() < 1e-5) {
        return format!("{n:e}");
    }
    format!("{n}")
}

impl Printer<'_> {
    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push('\t');
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn name(&mut self, n: &str) -> String {
        if is_keyword(n) {
            self.report.renamed_keywords += 1;
            format!("{n}_")
        } else {
            n.to_string()
        }
    }

    fn block(&mut self, b: &[Stat]) {
        for s in b {
            self.stat(s);
        }
    }

    fn indented(&mut self, b: &[Stat]) {
        self.indent += 1;
        self.block(b);
        self.indent -= 1;
    }

    fn stat(&mut self, s: &Stat) {
        match s {
            Stat::Call(e) => {
                let t = self.expr(e, 0);
                let lead = if t.starts_with('(') { ";" } else { "" };
                self.line(&format!("{lead}{t}"));
            }
            Stat::Assign(ts, vs) => {
                // `function a.b:c() end` keeps its statement form.
                if let ([_], [Expr::Function(f)]) = (ts.as_slice(), vs.as_slice()) {
                    if f.name != "anonymous" {
                        let skip = usize::from(f.name.contains(':'));
                        let (path, method) = match f.name.rsplit_once(':') {
                            Some((a, b)) => (a, Some(b)),
                            None => (f.name.as_str(), None),
                        };
                        let mut shown = path
                            .split('.')
                            .map(|p| self.name(p))
                            .collect::<Vec<_>>()
                            .join(".");
                        if let Some(m) = method {
                            shown = format!("{shown}:{}", self.name(m));
                        }
                        self.func(&format!("function {shown}"), f, skip);
                        return;
                    }
                }
                let l: Vec<String> = ts.iter().map(|t| self.expr(t, 0)).collect();
                let r: Vec<String> = vs.iter().map(|v| self.expr(v, 0)).collect();
                let lead = if l.first().is_some_and(|t| t.starts_with('(')) {
                    ";"
                } else {
                    ""
                };
                self.line(&format!("{lead}{} = {}", l.join(", "), r.join(", ")));
            }
            Stat::Local(ns, vs) => {
                let n: Vec<String> = ns.iter().map(|(n, _)| self.name(n)).collect();
                if vs.is_empty() {
                    self.line(&format!("local {}", n.join(", ")));
                } else {
                    let r: Vec<String> = vs.iter().map(|v| self.expr(v, 0)).collect();
                    self.line(&format!("local {} = {}", n.join(", "), r.join(", ")));
                }
            }
            Stat::LocalFunction(n, f) => {
                let n = self.name(n);
                self.func(&format!("local function {n}"), f, 0);
            }
            Stat::Do(b) => {
                self.line("do");
                self.indented(b);
                self.line("end");
            }
            Stat::While(c, b) => {
                let c = self.expr(c, 1);
                self.line(&format!("while {c} do"));
                self.indented(b);
                self.line("end");
            }
            Stat::Repeat(b, c) => {
                self.line("repeat");
                self.indented(b);
                let c = self.expr(c, 1);
                self.line(&format!("until {c}"));
            }
            Stat::If(arms, other) => {
                for (i, (c, b)) in arms.iter().enumerate() {
                    let c = self.expr(c, 1);
                    self.line(&format!(
                        "{} {c} then",
                        if i == 0 { "if" } else { "elseif" }
                    ));
                    self.indented(b);
                }
                if let Some(b) = other {
                    self.line("else");
                    self.indented(b);
                }
                self.line("end");
            }
            Stat::NumFor(n, a, b, c, body) => {
                let mut head = format!(
                    "for {} = {}, {}",
                    self.name(n),
                    self.expr(a, 0),
                    self.expr(b, 0)
                );
                if let Some(c) = c {
                    let _ = write!(head, ", {}", self.expr(c, 0));
                }
                self.line(&format!("{head} do"));
                self.indented(body);
                self.line("end");
            }
            Stat::GenFor(ns, es, body, legacy) => {
                let names: Vec<String> = ns.iter().map(|n| self.name(n)).collect();
                let list: Vec<String> = es.iter().map(|e| self.expr(e, 0)).collect();
                if *legacy {
                    self.report.legacy_for += 1;
                    let first = list.first().cloned().unwrap_or_default();
                    self.line(&format!("for {} in pairs({first}) do", names.join(", ")));
                } else {
                    self.line(&format!(
                        "for {} in {} do",
                        names.join(", "),
                        list.join(", ")
                    ));
                }
                self.indented(body);
                self.line("end");
            }
            Stat::Return(es) => {
                let r: Vec<String> = es.iter().map(|e| self.expr(e, 0)).collect();
                if r.is_empty() {
                    self.line("do return end");
                } else {
                    self.line(&format!("do return {} end", r.join(", ")));
                }
            }
            Stat::Break => self.line("break"),
            Stat::Goto(l) => self.line(&format!("goto {l}")),
            Stat::Label(l, _) => self.line(&format!("::{l}::")),
            Stat::GlobalDecl(..) => {}
        }
    }

    /// `head (params) body end`, with a wrapper when a `%name` capture needs one.
    fn func(&mut self, head: &str, f: &Func, skip_params: usize) {
        let text = self.func_text(head, f, skip_params);
        for (i, l) in text.lines().enumerate() {
            if i == 0 {
                self.line(l);
            } else {
                self.out.push_str(l);
                self.out.push('\n');
            }
        }
    }

    fn func_text(&mut self, head: &str, f: &Func, skip_params: usize) -> String {
        self.report.functions += 1;
        // Which captures need their own copy?
        let mut wrap: Vec<(String, String)> = Vec::new(); // (outer name, inner name)
        let mut renames: Vec<(String, String)> = Vec::new();
        for fz in &f.frozen {
            let conflict = f.declared.contains(&fz.name);
            let assigned = fz
                .local
                .is_some_and(|id| self.chunk.assigned.get(id).copied().unwrap_or(true));
            let global = fz.local.is_none() && self.opts.freeze_globals;
            if conflict || assigned || global {
                if conflict {
                    self.report.upvalues_wrapped_shadow += 1;
                } else if assigned {
                    self.report.upvalues_wrapped_assigned += 1;
                } else {
                    self.report.upvalues_wrapped_global += 1;
                }
                let inner = if conflict {
                    format!("{}_up", fz.name)
                } else {
                    fz.name.clone()
                };
                wrap.push((fz.name.clone(), inner.clone()));
                renames.push((fz.name.clone(), inner));
            } else {
                self.report.upvalues_plain += 1;
            }
        }
        self.renames.push(renames);
        let mut params: Vec<String> = f
            .params
            .iter()
            .skip(skip_params)
            .map(|p| self.name(p))
            .collect();
        if f.vararg {
            params.push("...".into());
        }
        let saved_out = std::mem::take(&mut self.out);
        let saved_indent = self.indent;
        self.indent = 0;
        self.out
            .push_str(&format!("{head}({})\n", params.join(", ")));
        self.indent = 1;
        if f.uses_arg {
            self.report.arg_locals += 1;
            self.line("local arg = table.pack(...)");
        }
        self.block(&f.body);
        self.indent = 0;
        self.line("end");
        let mut body = std::mem::replace(&mut self.out, saved_out);
        self.indent = saved_indent;
        self.renames.pop();
        if body.ends_with('\n') {
            body.pop();
        }
        let body = body.replace('\n', &format!("\n{}", "\t".repeat(self.indent)));
        if wrap.is_empty() {
            return body;
        }
        let ins: Vec<String> = wrap.iter().map(|(_, i)| i.clone()).collect();
        let outs: Vec<String> = wrap.iter().map(|(o, _)| self.name(o)).collect();
        // A statement-form head becomes an assignment of the wrapped function value.
        let (prefix, expr_head) = if let Some(r) = head.strip_prefix("local function ") {
            (format!("local {r} = "), "function")
        } else if let Some(r) = head.strip_prefix("function ") {
            (format!("{} = ", r.replace(':', ".")), "function")
        } else {
            (String::new(), "function")
        };
        let body = if prefix.is_empty() {
            body
        } else {
            body.replacen(head, expr_head, 1)
        };
        // A method definition lost its `self`: restore the parameter.
        let body = if head.contains(':') && !prefix.is_empty() {
            body.replacen("function(", "function(self, ", 1)
                .replace("(self, )", "(self)")
        } else {
            body
        };
        format!(
            "{prefix}(function({}) return {body} end)({})",
            ins.join(", "),
            outs.join(", ")
        )
    }

    /// `cond` is 1 when only the truth of the value matters (a condition), 0 when the value
    /// itself is used. In a value position a comparison or `not` is printed as
    /// `(E and 1 or nil)`: 4.0 produces `1`/`nil` there, 5.5 a boolean.
    fn expr(&mut self, e: &Expr, cond: u8) -> String {
        match e {
            Expr::Nil => "nil".into(),
            Expr::True => "true".into(),
            Expr::False => "false".into(),
            Expr::Int(i) => i.to_string(),
            Expr::Num(n) => number_text(*n),
            Expr::Str(s) => quote(s),
            Expr::Vararg => "...".into(),
            Expr::Name(n) => self.name(n),
            Expr::Upval(n) => {
                let renamed = self
                    .renames
                    .last()
                    .and_then(|m| m.iter().find(|(o, _)| o == n))
                    .map(|(_, i)| i.clone());
                match renamed {
                    Some(i) => self.name(&i),
                    None => self.name(n),
                }
            }
            Expr::Index(o, k) => {
                let obj = self.expr(o, 0);
                let obj = if matches!(
                    **o,
                    Expr::Name(_)
                        | Expr::Upval(_)
                        | Expr::Index(..)
                        | Expr::Call(..)
                        | Expr::Method(..)
                        | Expr::Paren(_)
                ) {
                    obj
                } else {
                    format!("({obj})")
                };
                if let Expr::Str(s) = &**k {
                    if let Ok(t) = std::str::from_utf8(s) {
                        if is_ident(t) && !is_keyword(t) {
                            return format!("{obj}.{t}");
                        }
                    }
                }
                format!("{obj}[{}]", self.expr(k, 0))
            }
            Expr::Call(f, args, _) => {
                let callee = self.callee(f);
                // 4.0 `tonumber(x, 10)` is the plain conversion; 5.5 would read integer digits.
                let is_tonumber = matches!(&**f, Expr::Name(n) if n == "tonumber");
                let a: Vec<String> = match args.as_slice() {
                    [first, Expr::Int(10)] if is_tonumber => vec![self.dropped_base(first)],
                    [first, Expr::Num(n)] if is_tonumber && *n == 10.0 => {
                        vec![self.dropped_base(first)]
                    }
                    _ => args.iter().map(|a| self.expr(a, 0)).collect(),
                };
                format!("{callee}({})", a.join(", "))
            }
            Expr::Method(o, m, args, _) => {
                let obj = self.callee(o);
                let a: Vec<String> = args.iter().map(|a| self.expr(a, 0)).collect();
                format!("{obj}:{}({})", self.name(m), a.join(", "))
            }
            Expr::Function(f) => self.func_text("function", f, 0),
            Expr::Paren(inner) => format!("({})", self.expr(inner, 0)),
            Expr::Bin(op, l, r, _) => {
                let (lv, right_assoc) = level(*op);
                let sub = if matches!(op, BinOp::And | BinOp::Or) {
                    cond
                } else {
                    0
                };
                let ls = self.expr(l, sub);
                let rs = self.expr(r, sub);
                let le = expr_level(l);
                let re = expr_level(r);
                let ls = if le < lv || (le == lv && right_assoc) {
                    format!("({ls})")
                } else {
                    ls
                };
                let rs = if re < lv || (re == lv && !right_assoc) {
                    format!("({rs})")
                } else {
                    rs
                };
                let text = format!("{ls} {} {rs}", op_text(*op));
                if cond == 0 && level(*op).0 == 3 {
                    format!("({text} and 1 or nil)")
                } else {
                    text
                }
            }
            Expr::Un(op, a, _) => {
                let s = self.expr(a, if *op == UnOp::Not { 1 } else { 0 });
                let s = if expr_level(a) < 11 {
                    format!("({s})")
                } else {
                    s
                };
                match op {
                    UnOp::Neg => {
                        if s.starts_with('-') {
                            format!("-({s})")
                        } else {
                            format!("-{s}")
                        }
                    }
                    UnOp::Not if cond == 0 => format!("(not {s} and 1 or nil)"),
                    UnOp::Not => format!("not {s}"),
                    UnOp::Len => format!("#{s}"),
                    UnOp::BNot => format!("~{s}"),
                }
            }
            Expr::Table(fields) => {
                if fields.is_empty() {
                    return "{}".into();
                }
                let mut parts = Vec::new();
                for f in fields {
                    parts.push(match f {
                        Field::Pos(e) => self.expr(e, 0),
                        Field::Keyed(Expr::Str(k), v) => {
                            let v = self.expr(v, 0);
                            match std::str::from_utf8(k) {
                                Ok(t) if is_ident(t) && !is_keyword(t) => format!("{t} = {v}"),
                                _ => format!("[{}] = {v}", quote(k)),
                            }
                        }
                        Field::Keyed(k, v) => {
                            let k = self.expr(k, 0);
                            let v = self.expr(v, 0);
                            format!("[{k}] = {v}")
                        }
                    });
                }
                format!("{{{}}}", parts.join(", "))
            }
        }
    }

    /// The first argument of a `tonumber(x, 10)` whose base is dropped: parenthesised when it
    /// can yield several values, which would otherwise spill into the base slot.
    fn dropped_base(&mut self, first: &Expr) -> String {
        let text = self.expr(first, 0);
        if matches!(first, Expr::Call(..) | Expr::Method(..) | Expr::Vararg) {
            format!("({text})")
        } else {
            text
        }
    }
    /// An expression used as the callee of a call: anything but a name, index or call needs
    /// parentheses (a function literal, a string, a table).
    fn callee(&mut self, e: &Expr) -> String {
        let s = self.expr(e, 0);
        match e {
            Expr::Name(_)
            | Expr::Upval(_)
            | Expr::Index(..)
            | Expr::Call(..)
            | Expr::Method(..)
            | Expr::Paren(_) => s,
            _ => format!("({s})"),
        }
    }
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn quote(s: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in s {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                // Always three digits: the next byte may be a digit.
                let _ = write!(out, "\\{b:03}");
            }
        }
    }
    out.push('"');
    out
}
