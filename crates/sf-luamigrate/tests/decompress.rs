// SPDX-License-Identifier: GPL-3.0-or-later
//! The 4.0-bytecode -> 5.5-source decompiler (LUA-55-PLAN section 9).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

fn out_src(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(5_000_000));
    if let Err(e) = sf_lua::run(&mut st, "t", src.as_bytes()) {
        return format!("ERROR {}", e.message);
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

fn out_compiled(src: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(5_000_000));
    let proto = match sf_lua::compile("t", src.as_bytes()) {
        Ok(p) => p,
        Err(e) => return format!("ERROR {}", e.message),
    };
    if let Err(e) = sf_lua::run_proto(&mut st, "t", proto) {
        return format!("ERROR {}", e.message);
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

fn out_text(text: &str) -> String {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    st.set_step_budget(Some(5_000_000));
    if let Err(e) = sf_lua::run(&mut st, "t", text.as_bytes()) {
        return format!("ERROR {}", e.message);
    }
    String::from_utf8_lossy(&st.take_output()).into_owned()
}

fn roundtrip(src: &str) {
    let want = out_src(src);
    assert!(!want.starts_with("ERROR"), "source: {src}\n{want}");
    let got = out_compiled(src);
    assert_eq!(want, got, "compiled runs differ for:\n{src}");
    let proto = sf_lua::compile("t", src.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&[0x1b, b'L', b'u', b'a', 0x40, 1, 4, 4, 4, 32, 6, 9, 8]);
    bytes.extend_from_slice(&314_159_265.358_979_3_f64.to_le_bytes());
    dump_proto(&proto, &mut bytes);
    let d = sf_luamigrate::decomp::decompile("t", &bytes)
        .unwrap_or_else(|e| panic!("decompile {src}: {}", e.message));
    assert!(!d.text.contains('\u{0}'), "decompiled text has NUL");
    let out = out_text(&d.text);
    assert_eq!(
        want, out,
        "decompiled output differs:\nsource:\n{src}\ndecompiled:\n{}\nissues {:?}",
        d.text, d.issues
    );
    assert!(
        d.issues.is_empty(),
        "issues {:?}\nsource:\n{src}\ndecompiled:\n{}",
        d.issues,
        d.text
    );
}

fn dump_str(s: &Option<Vec<u8>>, out: &mut Vec<u8>) {
    match s {
        Some(b) => {
            out.extend_from_slice(&((b.len() + 1) as u32).to_le_bytes());
            out.extend_from_slice(b);
            out.push(0);
        }
        None => out.extend_from_slice(&0u32.to_le_bytes()),
    }
}

fn dump_proto(p: &sf_lua::BcProto, out: &mut Vec<u8>) {
    dump_str(&p.source, out);
    out.extend_from_slice(&p.line_defined.to_le_bytes());
    out.extend_from_slice(&p.num_params.to_le_bytes());
    out.push(u8::from(p.is_vararg));
    out.extend_from_slice(&p.max_stack.to_le_bytes());
    out.extend_from_slice(&(p.loc_vars.len() as u32).to_le_bytes());
    for lv in &p.loc_vars {
        dump_str(&lv.name, out);
        out.extend_from_slice(&lv.start_pc.to_le_bytes());
        out.extend_from_slice(&lv.end_pc.to_le_bytes());
    }
    out.extend_from_slice(&(p.line_info.len() as u32).to_le_bytes());
    for l in &p.line_info {
        out.extend_from_slice(&l.to_le_bytes());
    }
    out.extend_from_slice(&(p.kstr.len() as u32).to_le_bytes());
    for k in &p.kstr {
        dump_str(k, out);
    }
    out.extend_from_slice(&(p.knum.len() as u32).to_le_bytes());
    for n in &p.knum {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&(p.kproto.len() as u32).to_le_bytes());
    for k in &p.kproto {
        dump_proto(k, out);
    }
    out.extend_from_slice(&(p.code.len() as u32).to_le_bytes());
    for w in &p.code {
        out.extend_from_slice(&w.to_le_bytes());
    }
}

#[test]
fn smoke_compiler_and_decompiler() {
    roundtrip("print(1 + 2, 3 * 4, 7 - 1, 8 / 2, 2 ^ 5)");
    roundtrip("local a = 1 local b = 2 print(a + b, a < b, a == b, a ~= b)");
    roundtrip("local f = function(x) return x * 3 end print(f(4))");
    roundtrip("local t = {10, 20; k = 'v'} print(t[1], t[2], t.k)");
    roundtrip("local t = {} t.x = 5 print(t.x)");
}

#[test]
fn decompiler_control_flow() {
    roundtrip("for i = 1, 3 do print(i) end");
    roundtrip("local i = 0 while i < 3 do i = i + 1 print(i) end print(i)");
    roundtrip("local i = 3 repeat i = i - 1 print(i) until i == 0");
    roundtrip("local t = {10, 20, 30} for k, v in t do print(k, v) end");
    roundtrip("local t = {a = 1, b = 2, c = 3} print(t.a, t.b, t.c)");
    roundtrip("local x = 5 if x < 3 then print(0) elseif x == 5 then print(5) else print(9) end");
    roundtrip("local x = 1 if x == 1 then print(1) end if x == 2 then print(2) else print(3) end");
    roundtrip("local a = 1 local b = 2 a, b = b, a print(a, b)");
    roundtrip("print(1 == 1, 1 ~= 1, not nil, 2 and 3, nil or 4)");
    roundtrip("local x = 1 print(x == 1 and 'y' or 'n')");
}

fn corpus_root() -> Option<std::path::PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
            out.push(p);
        }
    }
}

/// Every compiled shipped chunk in the unpacked corpus decompiles, reparses as 5.5 and
/// reports no reconstruction issue.
#[test]
fn shipped_compiled_chunks_decompile() {
    let Some(root) = corpus_root() else {
        eprintln!("no corpus; skipping");
        return;
    };
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let mut compiled = 0usize;
    let mut bad = Vec::new();
    let mut issues = Vec::new();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        if bytes.len() < 5 || bytes[..4] != [0x1b, b'L', b'u', b'a'] {
            continue;
        }
        compiled += 1;
        match sf_luamigrate::decomp::decompile(&f.display().to_string(), &bytes) {
            Err(e) => bad.push(format!("{}: decompile: {}", f.display(), e.message)),
            Ok(d) => {
                if let Err(e) = sf_lua::parse55("m", d.text.as_bytes(), sf_lua::Dialect::Lua55) {
                    bad.push(format!(
                        "{}: reparse: {}\n{}",
                        f.display(),
                        e.message,
                        d.text.lines().take(40).collect::<Vec<_>>().join("\n")
                    ));
                }
                for i in d.issues {
                    issues.push(format!("{}: {i}", f.display()));
                }
            }
        }
    }
    eprintln!(
        "compiled={compiled} bad={} issues={}",
        bad.len(),
        issues.len()
    );
    assert!(
        bad.is_empty(),
        "{} decompile failures, first:\n{}",
        bad.len(),
        bad.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
    assert!(
        issues.is_empty(),
        "{} issues, first:\n{}",
        issues.len(),
        issues
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Every compiled chunk in the install PAKs decompiles and reparses as 5.5.
#[test]
fn shipped_pak_chunks_decompile() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
    else {
        eprintln!("skip: SPELLFORCE_INSTALL is absent");
        return;
    };
    let mut paks = Vec::new();
    let mut stack = vec![install];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("pak"))
            {
                paks.push(path);
            }
        }
    }
    paks.sort();
    let mut seen = std::collections::BTreeSet::new();
    let mut compiled = 0usize;
    let mut bad = Vec::new();
    let mut issues = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                continue;
            };
            if data.len() < 5 || data[..4] != [0x1b, b'L', b'u', b'a'] {
                continue;
            }
            compiled += 1;
            match sf_luamigrate::decomp::decompile(&key, data) {
                Err(e) => bad.push(format!("{key}: decompile: {}", e.message)),
                Ok(d) => {
                    if let Err(e) = sf_lua::parse55("m", d.text.as_bytes(), sf_lua::Dialect::Lua55)
                    {
                        bad.push(format!("{key}: reparse: {}", e.message));
                    }
                    for i in d.issues {
                        issues.push(format!("{key}: {i}"));
                    }
                }
            }
        }
    }
    eprintln!(
        "pak compiled={compiled} bad={} issues={}",
        bad.len(),
        issues.len()
    );
    assert!(
        bad.is_empty(),
        "{} errors, first:\n{}",
        bad.len(),
        bad.iter().take(15).cloned().collect::<Vec<_>>().join("\n")
    );
    assert!(
        issues.is_empty(),
        "{} issues, first:\n{}",
        issues.len(),
        issues
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// Round trip: compile 4.0 source with our compiler, decompile, lower back to the 4.0 syntax
// tree, recompile and compare the bytecode.

mod lower {
    use std::collections::HashMap;
    use std::rc::Rc;

    use sf_lua::ast as a40;
    use sf_lua::ast55 as a55;

    #[derive(Clone)]
    pub struct Parent {
        scopes: Vec<(Vec<(String, usize)>, usize)>,
    }

    pub struct Ctx {
        scopes: Vec<(Vec<(String, usize)>, usize)>,
        next_slot: usize,
        up_idx: HashMap<String, usize>,
        up_sources: Vec<a40::Upvalue>,
    }

    impl Ctx {
        fn new(func: &a55::Func, parent: Option<&Parent>) -> Result<Ctx, String> {
            let mut frozen = Vec::new();
            let mut up_idx = HashMap::new();
            let mut up_sources = Vec::new();
            for fz in &func.frozen {
                let idx = frozen.len();
                if !frozen.contains(&fz.name) {
                    frozen.push(fz.name.clone());
                    up_idx.insert(fz.name.clone(), idx);
                    let from = match parent {
                        Some(p) => resolve_in_scopes(&p.scopes, &fz.name)
                            .map(a40::VarRef::Local)
                            .unwrap_or_else(|| a40::VarRef::Global(fz.name.clone().into_bytes())),
                        None => a40::VarRef::Global(fz.name.clone().into_bytes()),
                    };
                    up_sources.push(a40::Upvalue {
                        name: fz.name.clone().into_bytes(),
                        from,
                    });
                }
            }
            let mut scope = Vec::new();
            for (i, p) in func.params.iter().enumerate() {
                scope.push((p.clone(), i));
            }
            let mut next_slot = func.params.len();
            if func.vararg {
                scope.push(("arg".into(), next_slot));
                next_slot += 1;
            }
            let scopes = vec![(scope, func.params.len())];
            Ok(Ctx {
                scopes,
                next_slot,
                up_idx,
                up_sources,
            })
        }

        fn snapshot(&self) -> Parent {
            Parent {
                scopes: self.scopes.clone(),
            }
        }

        fn push_scope(&mut self) {
            self.scopes.push((Vec::new(), self.next_slot));
        }

        fn pop_scope(&mut self) {
            if let Some((_vars, base)) = self.scopes.pop() {
                self.next_slot = base;
            }
        }

        fn declare(&mut self, name: &str) -> usize {
            let slot = self.next_slot;
            self.next_slot += 1;
            if let Some((vars, _)) = self.scopes.last_mut() {
                vars.push((name.to_string(), slot));
            }
            slot
        }

        fn resolve(&self, name: &str) -> a40::VarRef {
            let scopes: Vec<(Vec<(String, usize)>, usize)> =
                self.scopes.iter().map(|(v, b)| (v.clone(), *b)).collect();
            match resolve_in_scopes(&scopes, name) {
                Some(slot) => a40::VarRef::Local(slot),
                None => a40::VarRef::Global(name.as_bytes().to_vec()),
            }
        }
    }

    fn resolve_in_scopes(scopes: &[(Vec<(String, usize)>, usize)], name: &str) -> Option<usize> {
        for (vars, _) in scopes.iter().rev() {
            for (n, slot) in vars.iter().rev() {
                if n == name {
                    return Some(*slot);
                }
            }
        }
        None
    }

    fn bin(op: a55::BinOp) -> Result<a40::BinOp, String> {
        Ok(match op {
            a55::BinOp::Add => a40::BinOp::Add,
            a55::BinOp::Sub => a40::BinOp::Sub,
            a55::BinOp::Mul => a40::BinOp::Mul,
            a55::BinOp::Div => a40::BinOp::Div,
            a55::BinOp::Pow => a40::BinOp::Pow,
            a55::BinOp::Concat => a40::BinOp::Concat,
            a55::BinOp::Eq => a40::BinOp::Eq,
            a55::BinOp::Ne => a40::BinOp::Ne,
            a55::BinOp::Lt => a40::BinOp::Lt,
            a55::BinOp::Gt => a40::BinOp::Gt,
            a55::BinOp::Le => a40::BinOp::Le,
            a55::BinOp::Ge => a40::BinOp::Ge,
            a55::BinOp::And => a40::BinOp::And,
            a55::BinOp::Or => a40::BinOp::Or,
            other => return Err(format!("4.0 has no binary operator {other:?}")),
        })
    }

    fn un(op: a55::UnOp) -> Result<a40::UnOp, String> {
        Ok(match op {
            a55::UnOp::Neg => a40::UnOp::Neg,
            a55::UnOp::Not => a40::UnOp::Not,
            other => return Err(format!("4.0 has no unary operator {other:?}")),
        })
    }

    fn lower_block(ctx: &mut Ctx, b: &a55::Block) -> Result<a40::Block, String> {
        let mut out = a40::Block::new();
        for (i, s) in b.iter().enumerate() {
            let stat = lower_stat(ctx, s)?;
            out.push(i + 1, stat);
        }
        Ok(out)
    }

    fn lower_func(func: &a55::Func, parent: Option<&Parent>) -> Result<a40::FunctionProto, String> {
        let mut ctx = Ctx::new(func, parent)?;
        let body = lower_block(&mut ctx, &func.body)?;
        Ok(a40::FunctionProto {
            name: Rc::from(func.name.as_str()),
            source: Rc::from(func.source.as_ref()),
            line: u32::try_from(func.line).unwrap_or(0),
            params: func.params.iter().map(|p| p.as_bytes().to_vec()).collect(),
            is_vararg: func.vararg,
            body,
            upvalues: ctx.up_sources,
        })
    }

    fn lower_expr(ctx: &mut Ctx, e: &a55::Expr) -> Result<a40::Expr, String> {
        Ok(match e {
            a55::Expr::Nil => a40::Expr::Nil,
            a55::Expr::True => a40::Expr::Num(1.0),
            a55::Expr::False => a40::Expr::Nil,
            a55::Expr::Int(i) => a40::Expr::Num(*i as f64),
            a55::Expr::Num(n) => a40::Expr::Num(*n),
            a55::Expr::Str(s) => a40::Expr::Str(s.clone()),
            a55::Expr::Vararg => a40::Expr::Varargs,
            a55::Expr::Name(n) => a40::Expr::Var(ctx.resolve(n)),
            a55::Expr::Upval(n) => {
                let idx = *ctx
                    .up_idx
                    .get(n)
                    .ok_or_else(|| format!("upvalue {n} not in the capture list"))?;
                a40::Expr::Upval(a40::VarRef::Upvalue(idx))
            }
            a55::Expr::Index(a, b) => {
                a40::Expr::Index(Box::new(lower_expr(ctx, a)?), Box::new(lower_expr(ctx, b)?))
            }
            a55::Expr::Call(f, args, _) => {
                let f = lower_expr(ctx, f)?;
                let mut a = Vec::with_capacity(args.len());
                for x in args {
                    a.push(lower_expr(ctx, x)?);
                }
                a40::Expr::Call(Box::new(f), a)
            }
            a55::Expr::Method(r, m, args, _) => {
                let r = lower_expr(ctx, r)?;
                let mut a = Vec::with_capacity(args.len());
                for x in args {
                    a.push(lower_expr(ctx, x)?);
                }
                a40::Expr::Method(Box::new(r), m.as_bytes().to_vec(), a)
            }
            a55::Expr::Function(f) => {
                let snap = ctx.snapshot();
                let child = lower_func(f, Some(&snap))?;
                a40::Expr::Function(Rc::new(child))
            }
            a55::Expr::Bin(op, l, r, _) => {
                let l = Box::new(lower_expr(ctx, l)?);
                let r = Box::new(lower_expr(ctx, r)?);
                match op {
                    a55::BinOp::And => a40::Expr::And(l, r),
                    a55::BinOp::Or => a40::Expr::Or(l, r),
                    other => a40::Expr::Bin(bin(*other)?, l, r),
                }
            }
            a55::Expr::Un(op, a, _) => a40::Expr::Un(un(*op)?, Box::new(lower_expr(ctx, a)?)),
            a55::Expr::Table(fields) => {
                let mut fs = Vec::with_capacity(fields.len());
                for f in fields {
                    match f {
                        a55::Field::Pos(x) => fs.push(a40::Field::List(lower_expr(ctx, x)?)),
                        a55::Field::Keyed(k, v) => {
                            fs.push(a40::Field::Keyed(lower_expr(ctx, k)?, lower_expr(ctx, v)?))
                        }
                    }
                }
                a40::Expr::Table(fs)
            }
            a55::Expr::Paren(inner) => lower_expr(ctx, inner)?,
        })
    }

    fn lower_stat(ctx: &mut Ctx, s: &a55::Stat) -> Result<a40::Stat, String> {
        Ok(match s {
            a55::Stat::Call(e) => a40::Stat::Call(lower_expr(ctx, e)?),
            a55::Stat::Assign(ts, vs) => {
                let mut lt = Vec::with_capacity(ts.len());
                for t in ts {
                    lt.push(lower_expr(ctx, t)?);
                }
                let mut lv = Vec::with_capacity(vs.len());
                for v in vs {
                    lv.push(lower_expr(ctx, v)?);
                }
                a40::Stat::Assign(lt, lv)
            }
            a55::Stat::Local(decls, vs) => {
                let mut lv = Vec::with_capacity(vs.len());
                for v in vs {
                    lv.push(lower_expr(ctx, v)?);
                }
                let mut names = Vec::with_capacity(decls.len());
                for (n, _) in decls {
                    ctx.declare(n);
                    names.push(n.as_bytes().to_vec());
                }
                a40::Stat::Local(names, lv)
            }
            a55::Stat::LocalFunction(n, f) => {
                let snap = ctx.snapshot();
                let child = lower_func(f, Some(&snap))?;
                let slot = ctx.declare(n);
                let _ = slot;
                a40::Stat::Local(
                    vec![n.as_bytes().to_vec()],
                    vec![a40::Expr::Function(Rc::new(child))],
                )
            }
            a55::Stat::Do(b) => {
                ctx.push_scope();
                let body = lower_block(ctx, b)?;
                ctx.pop_scope();
                a40::Stat::Do(body)
            }
            a55::Stat::While(c, b) => {
                let c = lower_expr(ctx, c)?;
                ctx.push_scope();
                let body = lower_block(ctx, b)?;
                ctx.pop_scope();
                a40::Stat::While(c, body)
            }
            a55::Stat::Repeat(b, c) => {
                ctx.push_scope();
                let body = lower_block(ctx, b)?;
                let c = lower_expr(ctx, c)?;
                ctx.pop_scope();
                a40::Stat::Repeat(body, c)
            }
            a55::Stat::If(arms, other) => {
                let mut la = Vec::with_capacity(arms.len());
                for (c, b) in arms {
                    let c = lower_expr(ctx, c)?;
                    ctx.push_scope();
                    let body = lower_block(ctx, b)?;
                    ctx.pop_scope();
                    la.push((c, body));
                }
                let lo = match other {
                    Some(b) => {
                        ctx.push_scope();
                        let body = lower_block(ctx, b)?;
                        ctx.pop_scope();
                        Some(Box::new(body))
                    }
                    None => None,
                };
                a40::Stat::If(la, lo)
            }
            a55::Stat::NumFor(name, a, b, c, body) => {
                let a = lower_expr(ctx, a)?;
                let b = lower_expr(ctx, b)?;
                let c = match c {
                    Some(x) => Some(lower_expr(ctx, x)?),
                    None => None,
                };
                // Undo the decompiler's 5.5 loop-variable copy wrapper.
                let mut body_ref = body.clone();
                let mut head = name.clone();
                if let Some(orig) = name.strip_suffix("__lv") {
                    let is_copy = body_ref.first().is_some_and(|st| {
                        matches!(
                            st,
                            a55::Stat::Local(decls, vs)
                                if decls.len() == 1
                                    && decls[0].0 == orig
                                    && vs.len() == 1
                                    && matches!(&vs[0], a55::Expr::Name(h) if h == name)
                        )
                    });
                    if is_copy {
                        body_ref.remove(0);
                        head = orig.to_string();
                    }
                }
                ctx.push_scope();
                ctx.declare(&head);
                let body = lower_block(ctx, &body_ref)?;
                ctx.pop_scope();
                a40::Stat::NumFor(head.into_bytes(), a, b, c, body)
            }
            a55::Stat::GenFor(names, exprs, body, _) => {
                let mut le = Vec::with_capacity(exprs.len());
                for x in exprs {
                    le.push(lower_expr(ctx, x)?);
                }
                let mut body_ref = body.clone();
                let mut heads = Vec::with_capacity(names.len());
                for n in names {
                    if let Some(orig) = n.strip_suffix("__lv") {
                        let pos = body_ref.iter().position(|st| {
                            matches!(
                                st,
                                a55::Stat::Local(decls, vs)
                                    if decls.len() == 1
                                        && decls[0].0 == orig
                                        && vs.len() == 1
                                        && matches!(&vs[0], a55::Expr::Name(h) if h == n)
                            )
                        });
                        if let Some(pos) = pos {
                            body_ref.remove(pos);
                            heads.push(orig.to_string());
                            continue;
                        }
                    }
                    heads.push(n.clone());
                }
                ctx.push_scope();
                for h in &heads {
                    ctx.declare(h);
                }
                let body = lower_block(ctx, &body_ref)?;
                ctx.pop_scope();
                a40::Stat::GenFor(
                    heads.iter().map(|h| h.as_bytes().to_vec()).collect(),
                    le,
                    body,
                )
            }
            a55::Stat::Return(vs) => {
                let mut lv = Vec::with_capacity(vs.len());
                for v in vs {
                    lv.push(lower_expr(ctx, v)?);
                }
                a40::Stat::Return(lv)
            }
            a55::Stat::Break => a40::Stat::Break,
            a55::Stat::Goto(_) | a55::Stat::Label(..) => {
                return Err("goto cannot be lowered to 4.0".into())
            }
            a55::Stat::GlobalDecl(..) => return Err("global declaration is 5.5 only".into()),
        })
    }

    pub fn lower_chunk(chunk: &a55::Chunk) -> Result<a40::Chunk, String> {
        let proto = lower_func(&chunk.main, None)?;
        Ok(a40::Chunk {
            name: chunk.name.clone(),
            proto,
        })
    }
}

fn first_diff(a: &sf_lua::BcProto, b: &sf_lua::BcProto, path: &str) -> Option<String> {
    if a.num_params != b.num_params || a.is_vararg != b.is_vararg {
        return Some(format!(
            "{path}: params/vararg {} {} vs {} {}",
            a.num_params, a.is_vararg, b.num_params, b.is_vararg
        ));
    }
    if a.code != b.code {
        let at = a.code.iter().zip(b.code.iter()).position(|(x, y)| x != y);
        return Some(format!(
            "{path}: code {} vs {} first={:?} a={:?} b={:?}",
            a.code.len(),
            b.code.len(),
            at,
            a.code,
            b.code
        ));
    }
    if a.kstr != b.kstr {
        return Some(format!("{path}: kstr a={:?} b={:?}", a.kstr, b.kstr));
    }
    if a.knum.len() != b.knum.len()
        || a.knum
            .iter()
            .zip(b.knum.iter())
            .any(|(x, y)| x.to_bits() != y.to_bits())
    {
        return Some(format!("{path}: knum a={:?} b={:?}", a.knum, b.knum));
    }
    if a.kproto.len() != b.kproto.len() {
        return Some(format!(
            "{path}: kproto len {} vs {}",
            a.kproto.len(),
            b.kproto.len()
        ));
    }
    for (i, (x, y)) in a.kproto.iter().zip(b.kproto.iter()).enumerate() {
        if let Some(d) = first_diff(x, y, &format!("{path}/{i}")) {
            return Some(d);
        }
    }
    None
}

/// Normalise the constant pools into a canonical order: string constants and number
/// constants are sorted and every instruction's U index is remapped accordingly. The two
/// compilers intern constants in different orders (LHS names are interned during parsing by
/// the reference, during emission by ours), which changes only the pool indices.
fn norm_proto(p: &sf_lua::BcProto) -> sf_lua::BcProto {
    fn str_key(s: &Option<Vec<u8>>) -> (u8, Vec<u8>) {
        match s {
            None => (0, Vec::new()),
            Some(b) => (1, b.clone()),
        }
    }
    let mut order: Vec<usize> = (0..p.kstr.len()).collect();
    order.sort_by_key(|i| str_key(p.kstr.get(*i).unwrap_or(&None)));
    let mut sremap = vec![0u32; p.kstr.len()];
    let mut kstr = Vec::with_capacity(p.kstr.len());
    for (rank, i) in order.iter().enumerate() {
        if let Some(slot) = sremap.get_mut(*i) {
            *slot = rank as u32;
        }
        kstr.push(p.kstr.get(*i).cloned().unwrap_or(None));
    }
    let mut norder: Vec<usize> = (0..p.knum.len()).collect();
    norder.sort_by_key(|i| p.knum.get(*i).map(|x| x.to_bits()).unwrap_or(0));
    let mut nremap = vec![0u32; p.knum.len()];
    let mut knum = Vec::with_capacity(p.knum.len());
    for (rank, i) in norder.iter().enumerate() {
        if let Some(slot) = nremap.get_mut(*i) {
            *slot = rank as u32;
        }
        knum.push(p.knum.get(*i).copied().unwrap_or(0.0));
    }
    let mut code = Vec::with_capacity(p.code.len());
    for w in &p.code {
        let op = w & 0x3f;
        let u = (w >> 6) as usize;
        let new_u = match op {
            7 | 12 | 14 | 16 | 19 => sremap.get(u).copied().map(|x| x as i64),
            8 | 9 => nremap.get(u).copied().map(|x| x as i64),
            _ => None,
        };
        if let Some(nu) = new_u {
            code.push((nu as u32) << 6 | op);
        } else {
            code.push(*w);
        }
    }
    let mut out = p.clone();
    out.kstr = kstr;
    out.knum = knum;
    out.code = code;
    out.kproto = p.kproto.iter().map(norm_proto).collect();
    out
}

fn norm_equal(a: &sf_lua::BcProto, b: &sf_lua::BcProto) -> bool {
    let (na, nb) = (norm_proto(a), norm_proto(b));
    code_equal(&na, &nb)
}

fn code_equal(a: &sf_lua::BcProto, b: &sf_lua::BcProto) -> bool {
    if a.num_params != b.num_params
        || a.is_vararg != b.is_vararg
        || a.code != b.code
        || a.kstr != b.kstr
        || a.knum.len() != b.knum.len()
        || a.kproto.len() != b.kproto.len()
    {
        return false;
    }
    for (x, y) in a.knum.iter().zip(b.knum.iter()) {
        if x.to_bits() != y.to_bits() {
            return false;
        }
    }
    for (x, y) in a.kproto.iter().zip(b.kproto.iter()) {
        if !code_equal(x, y) {
            return false;
        }
    }
    true
}

#[test]
fn own_sources_roundtrip_bytecode() {
    for src in [
        "print(1 + 2, 3 * 4, 7 - 1, 8 / 2, 2 ^ 5)",
        "local a = 1 local b = 2 print(a + b, a < b, a == b, a ~= b)",
        "local f = function(x) return x * 3 end print(f(4))",
        "local t = {10, 20; k = 'v'} print(t[1], t[2], t.k)",
        "local t = {} t.x = 5 print(t.x)",
        "for i = 1, 3 do print(i) end",
        "local i = 0 while i < 3 do i = i + 1 print(i) end print(i)",
        "local i = 3 repeat i = i - 1 print(i) until i == 0",
        "local t = {10, 20, 30} for k, v in t do print(k, v) end",
        "local x = 5 if x < 3 then print(0) elseif x == 5 then print(5) else print(9) end",
        "local x = 1 if x == 1 then print(1) end if x == 2 then print(2) else print(3) end",
        "local a = 1 local b = 2 a, b = b, a print(a, b)",
        "print(1 == 1, 1 ~= 1, not nil, 2 and 3, nil or 4)",
        "local x = 1 print(x == 1 and 'y' or 'n')",
        "local function f() end",
    ] {
        let src = src.replace("local function f() end", "local f = function() end");
        let p1 = sf_lua::compile("t", src.as_bytes()).unwrap();
        let (ast, issues, _) = sf_luamigrate::decomp::decompile_ast("t", &p1).unwrap();
        assert!(issues.is_empty(), "{src}: {issues:?}");
        let c40 = lower::lower_chunk(&ast).unwrap_or_else(|e| panic!("{src}: {e}"));
        let p2 =
            sf_lua::compile_chunk("t", &c40).unwrap_or_else(|e| panic!("{src}: {}", e.message));
        assert!(
            code_equal(&p1, &p2),
            "bytecode differs for {src}:
orig {:?}
back {:?}",
            p1.code,
            p2.code
        );
    }
}

/// Every shipped 4.0 source compiles with our own compiler, decompiles, lowers back to the
/// 4.0 tree, recompiles and reproduces the same bytecode.
#[test]
fn shipped_sources_roundtrip_bytecode() {
    let Some(root) = corpus_root() else {
        eprintln!("no corpus; skipping");
        return;
    };
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let mut sources = 0usize;
    let mut equal = 0usize;
    let mut mismatches = Vec::new();
    let mut errors = Vec::new();
    let only = std::env::var("DECOMP_ONE").ok();
    for f in &files {
        if let Some(pat) = &only {
            if !f
                .display()
                .to_string()
                .to_lowercase()
                .contains(&pat.to_lowercase())
            {
                continue;
            }
        }
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        if bytes.len() >= 4 && bytes[..4] == [0x1b, b'L', b'u', b'a'] {
            continue;
        }
        if sf_lua::check("x", &bytes).is_err() {
            continue;
        }
        sources += 1;
        let p1 = match sf_lua::compile("x", &bytes) {
            Ok(p) => p,
            Err(e) => {
                if errors.len() < 200 {
                    errors.push(format!("{}: compile: {}", f.display(), e.message));
                }
                continue;
            }
        };
        let (ast, issues, _) = match sf_luamigrate::decomp::decompile_ast("x", &p1) {
            Ok(v) => v,
            Err(e) => {
                if errors.len() < 200 {
                    errors.push(format!("{}: decompile: {}", f.display(), e.message));
                }
                continue;
            }
        };
        if !issues.is_empty() {
            if mismatches.len() < 200 {
                mismatches.push(format!("{}: issues {:?}", f.display(), issues));
            }
            continue;
        }
        let c40 = match lower::lower_chunk(&ast) {
            Ok(c) => c,
            Err(e) => {
                if errors.len() < 200 {
                    errors.push(format!("{}: lower: {e}", f.display()));
                }
                continue;
            }
        };
        let p2 = match sf_lua::compile_chunk("x", &c40) {
            Ok(p) => p,
            Err(e) => {
                if errors.len() < 200 {
                    errors.push(format!("{}: recompile: {}", f.display(), e.message));
                }
                continue;
            }
        };
        if code_equal(&p1, &p2) {
            equal += 1;
        } else {
            let at = p1.code.iter().zip(p2.code.iter()).position(|(a, b)| a != b);
            if mismatches.len() < 200 {
                let detail = if std::env::var_os("DECOMP_ONE").is_some() {
                    first_diff(&p1, &p2, "main").unwrap_or_default()
                } else {
                    String::new()
                };
                mismatches.push(format!(
                    "{}: bytecode differs (orig {} ins, back {} ins) first={:?}{}",
                    f.display(),
                    p1.code.len(),
                    p2.code.len(),
                    at,
                    detail
                ));
            }
        }
    }
    let mism = mismatches.iter().filter(|x| !x.is_empty()).count();
    let errs = errors.iter().filter(|x| !x.is_empty()).count();
    eprintln!("sources={sources} equal={equal} mismatches={mism} errors={errs}");
    let real_mism = mismatches.iter().filter(|x| !x.is_empty()).count();
    let real_err = errors.iter().filter(|x| !x.is_empty()).count();
    assert!(
        real_mism == 0 && real_err == 0,
        "errors:
{}
mismatches:
{}",
        errors
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        mismatches
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn compiled_bytes(src: &str) -> Vec<u8> {
    let proto = sf_lua::compile("t", src.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&[0x1b, b'L', b'u', b'a', 0x40, 1, 4, 4, 4, 32, 6, 9, 8]);
    bytes.extend_from_slice(&314_159_265.358_979_3_f64.to_le_bytes());
    dump_proto(&proto, &mut bytes);
    bytes
}

/// Malformed, truncated and mutated bytecode is refused or reported, never panics.
#[test]
fn malformed_chunks_never_panic() {
    let good = compiled_bytes("local t = {1, 2} for i, v in t do print(i + v) end local x = t[1] or 0 if x then return x end");
    for n in 0..good.len() {
        let _ = sf_luamigrate::decomp::decompile("bad", &good[..n]);
    }
    for garbage in [
        vec![],
        vec![0u8; 7],
        b"\x1bLua".to_vec(),
        b"\x1bLua\x40\x01\x04\x04\x04\x20\x06\x09\x08".to_vec(),
        b"not a lua chunk".to_vec(),
    ] {
        let _ = sf_luamigrate::decomp::decompile("bad", &garbage);
    }
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    for _ in 0..3000 {
        let mut b = good.clone();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let idx = (seed as usize) % b.len();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        b[idx] ^= (seed as u8) | 1;
        let _ = sf_luamigrate::decomp::decompile("bad", &b);
    }
}

/// Every shipped compiled chunk round-trips through decompile -> lower -> recompile:
/// 25 compiled files in the unpacked corpus and 10,518 distinct compiled PAK entries.
/// The recompiled proto must match the original in code, constant pools, parameter/vararg
/// flags and nested protos after only canonicalising the constant-pool order (see
/// `norm_proto`); no difference, decompiler issue, lowering or compile error is allowed.
#[test]
fn shipped_compiled_chunks_roundtrip_bytecode() {
    let Some(root) = corpus_root() else {
        eprintln!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
    else {
        eprintln!("skip: SPELLFORCE_INSTALL is absent");
        return;
    };
    let mut unpacked: Vec<(String, Vec<u8>)> = Vec::new();
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        if bytes.get(..4) == Some(&[0x1b, b'L', b'u', b'a'][..]) {
            unpacked.push((f.display().to_string(), bytes));
        }
    }

    let mut paks = Vec::new();
    let mut stack = vec![install];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("pak"))
            {
                paks.push(path);
            }
        }
    }
    paks.sort();
    let mut seen = std::collections::BTreeSet::new();
    let mut pak_cases: Vec<(String, Vec<u8>)> = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                continue;
            };
            if data.get(..4) == Some(&[0x1b, b'L', b'u', b'a'][..]) {
                pak_cases.push((key, data.to_vec()));
            }
        }
    }

    let unpacked_count = unpacked.len();
    let pak_count = pak_cases.len();
    let cases = unpacked.into_iter().chain(pak_cases);

    let mut total = 0usize;
    let mut equal = 0usize;
    let mut decomp_err = Vec::new();
    let mut lower_err = Vec::new();
    let mut comp_err = Vec::new();
    let mut diffs = Vec::new();
    for (name, data) in cases {
        total += 1;
        let orig = match sf_lua::undump(&name, &data) {
            Ok(p) => p,
            Err(e) => {
                decomp_err.push(format!("{name}: undump {}", e.message));
                continue;
            }
        };
        let (ast, issues, _) = match sf_luamigrate::decomp::decompile_ast(&name, &orig) {
            Ok(v) => v,
            Err(e) => {
                decomp_err.push(format!("{name}: {}", e.message));
                continue;
            }
        };
        if !issues.is_empty() {
            decomp_err.push(format!("{name}: issues {issues:?}"));
            continue;
        }
        let c40 = match lower::lower_chunk(&ast) {
            Ok(c) => c,
            Err(e) => {
                lower_err.push(format!("{name}: {e}"));
                continue;
            }
        };
        let re = match sf_lua::compile_chunk(&name, &c40) {
            Ok(p) => p,
            Err(e) => {
                comp_err.push(format!("{name}: {}", e.message));
                continue;
            }
        };
        if norm_equal(&orig, &re) {
            equal += 1;
        } else {
            let (no, nr) = (norm_proto(&orig), norm_proto(&re));
            let d = first_diff(&no, &nr, "main").unwrap_or_default();
            diffs.push(format!("{name}: {d}"));
        }
    }
    eprintln!(
        "compiled roundtrip: unpacked={unpacked_count} pak={pak_count} total={total} equal={equal} diffs={} decomp_err={} lower_err={} comp_err={}",
        diffs.len(),
        decomp_err.len(),
        lower_err.len(),
        comp_err.len()
    );
    assert_eq!(unpacked_count, 25, "unpacked compiled chunks");
    assert_eq!(pak_count, 10_518, "distinct compiled PAK entries");
    assert_eq!(total, 10_543, "all shipped compiled chunks");
    assert!(
        decomp_err.is_empty(),
        "{} decompile failures, first:\n{}",
        decomp_err.len(),
        decomp_err
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        lower_err.is_empty(),
        "{} lower failures, first:\n{}",
        lower_err.len(),
        lower_err
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        comp_err.is_empty(),
        "{} compile failures, first:\n{}",
        comp_err.len(),
        comp_err
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        diffs.is_empty(),
        "{} recompiled bytecode differences, first:\n{}",
        diffs.len(),
        diffs
            .iter()
            .take(10)
            .map(|d| d.chars().take(600).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(equal, total, "not-lowerable / different chunks");
}
