// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua 5.0 compiled-chunk gate and the bytecode/source differential.
//!
//! SpellForce 2's addons ship three whole campaigns only as precompiled 5.0 chunks. Every
//! one of them must load (structure, constants, code and the closure-capture invariant),
//! and where the same file also exists as source, running both must produce the same
//! globals and the same recorded engine calls.
//!
//! Skip, do not fail, when `SPELLFORCE2_INSTALL` is unset or is not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod sf2;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;

use sf_lua::Value;

/// Every `.lua` in the three installs whose first bytes are a Lua chunk signature, with the
/// install it came from.
fn bytecode_files(installs: &sf2::Installs) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<PathBuf> = vec![installs.gold.clone()];
    roots.extend(installs.fid.clone());
    roots.extend(installs.dotp.clone());
    let mut out = Vec::new();
    for root in &roots {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lua"))
                    .unwrap_or(false)
                {
                    if let Ok(head) = std::fs::read(&path) {
                        if head.starts_with(b"\x1bLua") {
                            let name = path
                                .strip_prefix(root)
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            out.push((name, path));
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_precompiled_5_0_chunk_loads() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let files = bytecode_files(&installs);
    let mut loaded = 0usize;
    let mut protos = 0usize;
    let mut instructions = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    let mut opcodes: BTreeSet<&'static str> = BTreeSet::new();
    let mut campaigns: BTreeMap<String, usize> = BTreeMap::new();
    for (name, path) in &files {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                failures.push((name.clone(), format!("read error: {e}")));
                continue;
            }
        };
        match sf_lua::undump50(&format!("file `{name}'"), &bytes) {
            Ok(proto) => {
                loaded += 1;
                count_protos(&proto, &mut protos, &mut instructions, &mut opcodes);
                let key = campaign_of(name);
                *campaigns.entry(key).or_insert(0) += 1;
            }
            Err(e) => failures.push((name.clone(), e.message)),
        }
    }
    println!(
        "5.0 chunk gate: {loaded} of {} precompiled files loaded; {protos} prototypes, \
         {instructions} instructions",
        files.len()
    );
    for (campaign, n) in &campaigns {
        println!("  {n:3} x {campaign}");
    }
    let mut unused: Vec<&str> = sf_lua::bcexec50::OPCODE_NAMES
        .iter()
        .copied()
        .filter(|n| !opcodes.contains(n))
        .collect();
    unused.sort();
    println!("  opcodes present: {}", opcodes.len());
    println!("  opcodes not in the corpus: {}", unused.join(", "));
    for (name, why) in failures.iter().take(20) {
        println!("  -- {name}: {why}");
    }
    assert!(
        failures.is_empty(),
        "{} precompiled chunks did not load; first: {}",
        failures.len(),
        failures
            .first()
            .map(|(n, w)| format!("{n}: {w}"))
            .unwrap_or_default()
    );
    assert_eq!(loaded, files.len());
    assert!(
        loaded >= 200,
        "only {loaded} chunks found; is the mount right?"
    );
}

fn count_protos(
    p: &sf_lua::Proto50,
    protos: &mut usize,
    instructions: &mut usize,
    opcodes: &mut BTreeSet<&'static str>,
) {
    *protos += 1;
    *instructions += p.code.len();
    for w in &p.code {
        let op = sf_lua::bcexec50::opcode(*w) as usize;
        if let Some(name) = sf_lua::bcexec50::OPCODE_NAMES.get(op) {
            opcodes.insert(name);
        }
    }
    for sub in &p.protos {
        count_protos(sub, protos, instructions, opcodes);
    }
}

fn campaign_of(name: &str) -> String {
    let lower = name.replace('/', "\\").to_ascii_lowercase();
    for c in [
        "dlc\\map\\campaign\\p601_secretdiary",
        "dlc\\map\\campaign\\p602_drakkar_hunt",
        "dlc\\map\\campaign\\p603_the_last_stand",
    ] {
        if lower.starts_with(c) {
            return c.replace("dlc\\map\\campaign\\", "");
        }
    }
    let mut parts = lower.split('\\');
    format!(
        "{}\\{}",
        parts.next().unwrap_or("?"),
        parts.next().unwrap_or("?")
    )
}

// --------------------------------------------------------------------- the differential

/// The globals a program calls/indexes/defines, read statically from either form.
fn static_globals(chunk_name: &str, bytes: &[u8]) -> Result<sf2::Scan, String> {
    if bytes.starts_with(&sf_lua::bc50::SIGNATURE) {
        let proto = sf_lua::undump50(chunk_name, bytes).map_err(|e| e.message)?;
        Ok(sf2::chunk_globals(&proto))
    } else {
        let chunk = sf_lua::parse50(chunk_name, bytes).map_err(|e| e.message)?;
        Ok(sf2::source_globals(&chunk))
    }
}

/// What running one chunk left behind: its globals' shape, the engine calls it made and
/// how many files it read.
type RunOutcome = (Vec<(String, &'static str)>, BTreeMap<String, usize>, usize);

/// Runs a chunk with a recording stub host and the layered file reader.
fn run_with_recording_host(
    host: &sf2::RecordingHost,
    chunk_name: &str,
    bytes: &[u8],
    scan: &sf2::Scan,
) -> Result<RunOutcome, String> {
    let mut st = host.state(scan);
    sf_lua::run50(&mut st, chunk_name, bytes).map_err(|e| e.message)?;
    let calls = host.calls.borrow().clone();
    let reads = *host.reads.borrow();
    let shape = sf2::global_shape(&st);
    Ok((shape, calls, reads))
}

/// Each precompiled file that also exists as source: run both, compare.
#[test]
fn a_dumped_chunk_matches_its_source_twin() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // Every bytecode file, with a source copy of the same path anywhere in the installs.
    let mut mounts = installs.mount();
    let mut twins: Vec<(String, Vec<u8>, Vec<u8>)> = Vec::new();
    for (name, path) in bytecode_files(&installs) {
        let Ok(dumped) = std::fs::read(&path) else {
            continue;
        };
        for mount in mounts.iter_mut() {
            if let Some(source) = mount.get(&name) {
                if !source.starts_with(b"\x1bLua") {
                    twins.push((name.clone(), dumped.clone(), source));
                    break;
                }
            }
        }
    }
    println!("bytecode/source twins: {}", twins.len());
    let mut compared = 0usize;
    let mounts = Rc::new(RefCell::new(installs.mount()));
    for (name, dumped, source) in &twins {
        // One host and one scan for both arms, so their global shapes are comparable.
        let mut scan = static_globals(&format!("dumped `{name}'"), dumped)
            .unwrap_or_else(|e| panic!("{name}: the dumped chunk does not load: {e}"));
        let source_scan = static_globals(&format!("source `{name}'"), source)
            .unwrap_or_else(|e| panic!("{name}: the source does not parse: {e}"));
        scan.called.extend(source_scan.called);
        scan.indexed.extend(source_scan.indexed);
        scan.assigned.extend(source_scan.assigned);
        let host_a = sf2::RecordingHost::with_mounts(Rc::clone(&mounts));
        let host_b = sf2::RecordingHost::with_mounts(Rc::clone(&mounts));
        let a = run_with_recording_host(&host_a, &format!("bytecode `{name}'"), dumped, &scan);
        let b = run_with_recording_host(&host_b, &format!("source `{name}'"), source, &scan);
        match (a, b) {
            (Ok((shape_a, calls_a, reads_a)), Ok((shape_b, calls_b, reads_b))) => {
                let a_globals: BTreeSet<(&str, &str)> =
                    shape_a.iter().map(|(n, t)| (n.as_str(), *t)).collect();
                let b_globals: BTreeSet<(&str, &str)> =
                    shape_b.iter().map(|(n, t)| (n.as_str(), *t)).collect();
                let only_a: Vec<_> = a_globals.difference(&b_globals).cloned().collect();
                let only_b: Vec<_> = b_globals.difference(&a_globals).cloned().collect();
                println!(
                    "  {name}: {} globals (bytecode) vs {} (source), {} calls vs {}, \
                     {reads_a} vs {reads_b} file reads",
                    shape_a.len(),
                    shape_b.len(),
                    calls_a.values().sum::<usize>(),
                    calls_b.values().sum::<usize>(),
                );
                assert!(
                    only_a.is_empty() && only_b.is_empty(),
                    "{name}: globals differ\n  only in bytecode: {only_a:?}\n  only in source: {only_b:?}"
                );
                assert_eq!(calls_a, calls_b, "{name}: recorded engine calls differ");
                compared += 1;
            }
            (a, b) => panic!("{name}: bytecode {:?}, source {:?}", a.err(), b.err()),
        }
    }
    assert!(compared >= 4, "only {compared} twins compared");
}

/// A word in 5.0's instruction layout: opcode low 6 bits, C 9, B 9, A 8 (topmost).
fn abc(op: u32, a: u32, b: u32, c: u32) -> u32 {
    op | ((c & 0x1ff) << 6) | ((b & 0x1ff) << 15) | ((a & 0xff) << 24)
}

fn abx(op: u32, a: u32, bx: u32) -> u32 {
    op | ((bx & 0x3ffff) << 6) | ((a & 0xff) << 24)
}

/// A prototype written by hand, so the opcodes the shipped chunks never contain are
/// executed somewhere: the corpus uses 28 of the 35, and DIV, MUL, POW, UNM, NOT, LE and
/// CLOSE never appear in it.
fn synthetic(
    name: &'static str,
    nups: usize,
    code: Vec<u32>,
    constants: Vec<Value>,
) -> sf_lua::Proto50 {
    sf_lua::Proto50 {
        source_name: std::rc::Rc::from(name),
        line_defined: 1,
        nups,
        num_params: 0,
        is_vararg: false,
        max_stack: 6,
        line_info: vec![1; code.len()],
        loc_vars: Vec::new(),
        upvalue_names: vec![String::new(); nups],
        constants,
        protos: Vec::new(),
        code,
    }
}

fn run_synthetic(proto: sf_lua::Proto50) -> Vec<Value> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let ov = sf_lua::stdlib50::overlay50(&mut st);
    let f = sf_lua::bcexec50::chunk_value(std::rc::Rc::new(proto), ov);
    sf_lua::interp55::call(&mut st, &f, Vec::new()).expect("the synthetic chunk failed")
}

/// The arithmetic and comparison opcodes the corpus never uses, plus the `LE` + `JMP` pair.
#[test]
fn synthetic_chunks_exercise_the_opcodes_the_corpus_lacks() {
    use sf_lua::bcexec50 as bc;
    // R0=2, R1=3; MUL 6, DIV 1.5, POW 8, UNM -8, NOT false.
    let mut code = vec![
        abx(bc::OP_LOADK, 0, 0),
        abx(bc::OP_LOADK, 1, 1),
        abc(bc::OP_MUL, 2, 0, 1),
        abc(bc::OP_DIV, 3, 1, 0),
        abc(bc::OP_POW, 4, 0, 1),
        abc(bc::OP_UNM, 5, 4, 0),
        abc(bc::OP_NOT, 6, 0, 0),
        abc(bc::OP_RETURN, 2, 6, 0),
    ];
    let out = run_synthetic(synthetic(
        "arith",
        0,
        code.clone(),
        vec![Value::Number(2.0), Value::Number(3.0)],
    ));
    let numbers: Vec<f64> = out.iter().filter_map(Value::as_number).collect();
    assert_eq!(numbers, vec![6.0, 1.5, 8.0, -8.0]);
    assert!(matches!(out.get(4), Some(Value::Bool(false))));

    // `LE A B C` with the `JMP` that follows it, both ways: true jumps over the false
    // branch, false skips the JMP and then jumps over the true branch.
    code = vec![
        abx(bc::OP_LOADK, 0, 0),
        abx(bc::OP_LOADK, 1, 1),
        abc(bc::OP_LE, 1, 0, 1),
        abx(bc::OP_JMP, 0, 2 + 131_071), // true: jump to the 222 loader
        abx(bc::OP_LOADK, 2, 2),         // false path: 111
        abx(bc::OP_JMP, 0, 1 + 131_071), // skip the true branch
        abx(bc::OP_LOADK, 2, 3),         // true path: 222
        abc(bc::OP_RETURN, 2, 2, 0),
    ];
    let k = |n: f64| Value::Number(n);
    let truthy = run_synthetic(synthetic(
        "le-true",
        0,
        code.clone(),
        vec![k(2.0), k(3.0), k(111.0), k(222.0)],
    ));
    assert_eq!(truthy.first().and_then(Value::as_number), Some(222.0));
    let falsy = run_synthetic(synthetic(
        "le-false",
        0,
        code,
        vec![k(5.0), k(3.0), k(111.0), k(222.0)],
    ));
    assert_eq!(falsy.first().and_then(Value::as_number), Some(111.0));

    // A captured register is a shared cell: `CLOSURE` captures R1, a later `ADD` writes
    // through the cell, `CLOSE` ends the register, and the closure still reads 42.
    let sub = synthetic(
        "upvalue",
        1,
        vec![abc(bc::OP_GETUPVAL, 0, 0, 0), abc(bc::OP_RETURN, 0, 2, 0)],
        Vec::new(),
    );
    let mut main = synthetic(
        "closure",
        0,
        vec![
            abx(bc::OP_LOADK, 1, 0),        // R1 = 41
            abx(bc::OP_CLOSURE, 0, 0),      // R0 = closure(sub)
            abc(bc::OP_MOVE, 0, 1, 0),      // capture R1
            abc(bc::OP_ADD, 1, 1, 250 + 1), // R1 = R1 + K1 (= 42)
            abc(bc::OP_CLOSE, 1, 0, 0),     // close upvalues >= R1
            abc(bc::OP_CALL, 0, 1, 2),      // R0 = closure()
            abc(bc::OP_RETURN, 0, 3, 0),    // return R0, R1
        ],
        vec![Value::Number(41.0), Value::Number(1.0)],
    );
    main.protos.push(std::rc::Rc::new(sub));
    let out = run_synthetic(main);
    assert_eq!(out.first().and_then(Value::as_number), Some(42.0));
    assert_eq!(out.get(1).and_then(Value::as_number), Some(42.0));
}

#[test]
fn the_loader_refuses_a_damaged_chunk() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let files = bytecode_files(&installs);
    let Some((name, path)) = files.first() else {
        panic!("no precompiled chunk found");
    };
    let bytes = std::fs::read(path).unwrap();
    assert!(sf_lua::undump50(name, &bytes).is_ok());
    // A different version, a wrong float probe, a wrong size byte and a truncated tail are
    // all refused with a named error, never a panic.
    let mut bad = bytes.clone();
    bad[4] = 0x51;
    assert!(sf_lua::undump50(name, &bad).is_err());
    let mut bad = bytes.clone();
    bad[5] = 0; // big-endian flag: the probe then reads as garbage
    assert!(sf_lua::undump50(name, &bad).is_err());
    let mut bad = bytes.clone();
    bad[6] = 8; // int size
    assert!(sf_lua::undump50(name, &bad).is_err());
    let short = bytes.get(..bytes.len() / 2).unwrap().to_vec();
    assert!(sf_lua::undump50(name, &short).is_err());
    // A source the dump stores is kept (a `luac -s` dump stores `=(none)`, and 5.0's loader keeps
    // it); only an empty stored source takes the chunk name the host passes.
    let own = sf_lua::undump50(name, &bytes).unwrap().source_name;
    let proto = sf_lua::undump50("file `mine.lua'", &bytes).unwrap();
    if &*own == name.as_str() {
        assert_eq!(&*proto.source_name, "file `mine.lua'");
    } else {
        assert_eq!(proto.source_name, own);
    }
}
