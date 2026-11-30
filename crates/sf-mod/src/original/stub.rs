// SPDX-License-Identifier: GPL-3.0-or-later
//! The SFSF stub (`docs/MODDING-COMPAT.md` L2 and B1): a C++ source for an SFSF plugin that does
//! the declarative part of a mod, `SFSF.Spells.Register(line, { job = id })` and the building JSON
//! under `sfsf/<mod id>/buildings/`. The author compiles it with SFSF's toolchain; nothing here
//! compiles it, and it was not run against SFSF.
//!
//! * A type handler writes `spell_job` and clears the job's keys; SFSF dispatches the effect by
//!   job alone (`sf_spelleffect_hook.c`), so a vanilla job runs the vanilla body on the line's
//!   rows. The keys per job are those of SFSF's own vanilla type handlers.
//! * A building is `registerBuilding(id)` plus `linkBuildingJSON(<file stem>)`; SFSF reads the
//!   JSON from `sfsf/<mod id>/buildings/`, where `<mod id>` is the name `createModInfo` gets.
//!   SFSF keeps 5 outlines, 255 points and 5 resource lines and silently drops the rest (B2).
//!
//! Only registrations whose line and job can be told from the text are written: numbers, the
//! `kGd*` constants, chunk-level number globals and `Spells.GetJob(<those>)`. Anything else, and
//! every registration with handler functions (L3), is listed for a hand port.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/handlers/sf_spelltype_handlers.cpp (the initial keys of each job) and
// examples/template/spellforce_template.cpp (the plugin's shape).

use std::collections::BTreeMap;

use sf_lua::ast::{BinOp, Block, Expr, Field, Stat, UnOp, VarRef};
use sf_scriptapi::engine_consts::GLOBAL;

use super::walk::{extension, ModFile};
use super::{Level, Note};
use crate::footprint::BuildingFootprint;

/// SFSF's limits (`sf_building_loader.h`).
pub const SFSF_MAX_OUTLINES: usize = 5;
pub const SFSF_MAX_POINTS: usize = 255;
pub const SFSF_MAX_RESOURCES: usize = 5;

/// The keys SFSF's vanilla type handler of each job clears (jobs with none are not listed).
const JOB_KEYS: &[(u16, &[u8])] = &[
    (1, &[0x12, 0x26]),
    (4, &[0x12, 0x26]),
    (6, &[0x05]),
    (7, &[0x05]),
    (8, &[0x05, 0x12, 0x26]),
    (9, &[0x05]),
    (11, &[0x05]),
    (12, &[0x05]),
    (13, &[0x05]),
    (15, &[0x05]),
    (16, &[0x05]),
    (18, &[0x05]),
    (19, &[0x05]),
    (20, &[0x26]),
    (21, &[0x05]),
    (22, &[0x05]),
    (23, &[0x05]),
    (24, &[0x05]),
    (25, &[0x05, 0x0E, 0x26]),
    (28, &[0x05]),
    (29, &[0x05]),
    (31, &[0x05]),
    (32, &[0x05]),
    (33, &[0x05]),
    (34, &[0x05]),
    (35, &[0x05]),
    (36, &[0x26, 0x05]),
    (37, &[0x05]),
    (40, &[0x05, 0x0A]),
    (41, &[0x05]),
    (42, &[0x05]),
    (43, &[0x05, 0x0A]),
    (44, &[0x05]),
    (45, &[0x05, 0x0A]),
    (46, &[0x05]),
    (47, &[0x05]),
    (48, &[0x05]),
    (49, &[0x05, 0x26]),
    (56, &[0x05]),
    (57, &[0x05]),
    (61, &[0x05]),
    (64, &[0x05]),
    (65, &[0x05]),
    (67, &[0x05]),
    (68, &[0x05]),
    (69, &[0x05]),
    (70, &[0x05]),
    (72, &[0x05]),
    (74, &[0x05]),
    (75, &[0x05]),
    (76, &[0x05]),
    (78, &[0x05, 0x0A]),
    (79, &[0x05, 0x0A]),
    (80, &[0x05, 0x0A]),
    (82, &[0x05]),
    (83, &[0x05]),
    (84, &[0x05]),
    (85, &[0x05, 0x06]),
    (87, &[0x05]),
    (88, &[0x05]),
    (89, &[0x05]),
    (90, &[0x05, 0x0A, 0x27]),
    (94, &[0x05]),
    (95, &[0x05]),
    (98, &[0x05, 0x12]),
    (101, &[0x05, 0x0B]),
    (103, &[0x12, 0x26]),
    (104, &[0x05]),
    (105, &[0x05]),
    (106, &[0x05]),
    (107, &[0x05]),
    (108, &[0x05]),
    (109, &[0x05]),
    (110, &[0x05]),
    (111, &[0x05]),
    (112, &[0x05]),
    (113, &[0x05]),
    (114, &[0x05]),
    (115, &[0x05]),
    (117, &[0x05]),
    (118, &[0x05]),
    (121, &[0x05]),
    (122, &[0x05]),
    (123, &[0x05]),
    (126, &[0x05]),
    (127, &[0x05]),
    (131, &[0x05]),
    (132, &[0x05]),
    (133, &[0x05]),
    (134, &[0x05]),
    (135, &[0x05]),
    (140, &[0x05, 0x26]),
    (141, &[0x05, 0x26]),
    (142, &[0x05]),
    (144, &[0x05]),
    (145, &[0x05, 0x0A, 0x27, 0x2B, 0x2C]),
    (147, &[0x05]),
    (148, &[0x05]),
    (149, &[0x05]),
    (154, &[0x05]),
    (155, &[0x05]),
    (156, &[0x05]),
    (157, &[0x05, 0x0A, 0x27, 0x2B, 0x2C]),
    (159, &[0x05]),
    (160, &[0x05]),
    (161, &[0x05]),
    (162, &[0x05]),
    (163, &[0x05]),
    (164, &[0x05]),
    (166, &[0x05]),
];

fn keys_of(job: u16) -> &'static [u8] {
    JOB_KEYS
        .iter()
        .find(|(j, _)| *j == job)
        .map_or(&[], |(_, keys)| keys)
}

/// One `job =` registration found in a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRegistration {
    pub line: u16,
    pub job: u16,
    /// The script it is in.
    pub script: String,
}

/// What the scripts of the mod register.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registrations {
    pub jobs: Vec<JobRegistration>,
    /// Registrations the stub cannot write, in words.
    pub by_hand: Vec<Note>,
}

fn constant(name: &str, globals: &BTreeMap<Vec<u8>, f64>) -> Option<f64> {
    if let Some(value) = globals.get(name.as_bytes()) {
        return Some(*value);
    }
    GLOBAL
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, v, _)| *v)
}

/// `a.b.c` as its names, when the expression is a chain of globals and literal keys.
fn path_of(expr: &Expr) -> Option<Vec<String>> {
    match expr {
        Expr::Var(VarRef::Global(name)) => Some(vec![String::from_utf8_lossy(name).into_owned()]),
        Expr::Index(base, key) => {
            let Expr::Str(key) = key.as_ref() else {
                return None;
            };
            let mut path = path_of(base)?;
            path.push(String::from_utf8_lossy(key).into_owned());
            Some(path)
        }
        _ => None,
    }
}

fn is_spells_call(path: &[String], name: &str) -> bool {
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    parts == ["SFSF", "Spells", name] || parts == ["Spells", name]
}

fn number(expr: &Expr, globals: &BTreeMap<Vec<u8>, f64>) -> Option<f64> {
    match expr {
        Expr::Num(n) => Some(*n),
        Expr::Var(VarRef::Global(name)) => constant(&String::from_utf8_lossy(name), globals),
        Expr::Un(UnOp::Neg, inner) => number(inner, globals).map(|n| -n),
        Expr::Bin(op, a, b) => {
            let (a, b) = (number(a, globals)?, number(b, globals)?);
            match op {
                BinOp::Add => Some(a + b),
                BinOp::Sub => Some(a - b),
                BinOp::Mul => Some(a * b),
                _ => None,
            }
        }
        Expr::Call(callee, args) => {
            if !is_spells_call(&path_of(callee)?, "GetJob") {
                return None;
            }
            let [line] = args.as_slice() else { return None };
            let line = as_u16(number(line, globals)?)?;
            Some(f64::from(sf_game::spells::spell_job(line)))
        }
        _ => None,
    }
}

fn as_u16(n: f64) -> Option<u16> {
    (n.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&n)).then_some(n as u16)
}

struct Visitor<'a> {
    script: &'a str,
    globals: BTreeMap<Vec<u8>, f64>,
    out: &'a mut Registrations,
}

impl Visitor<'_> {
    fn block(&mut self, block: &Block) {
        for stat in &block.stats {
            self.stat(stat);
        }
    }

    fn stat(&mut self, stat: &Stat) {
        match stat {
            Stat::Call(e) => self.expr(e),
            Stat::Assign(targets, values) => {
                for (target, value) in targets.iter().zip(values) {
                    if let Expr::Var(VarRef::Global(name)) = target {
                        match number(value, &self.globals) {
                            Some(n) => {
                                self.globals.insert(name.clone(), n);
                            }
                            None => {
                                self.globals.remove(name);
                            }
                        }
                    }
                }
                targets.iter().chain(values).for_each(|e| self.expr(e));
            }
            Stat::Do(b) => self.block(b),
            Stat::While(e, b) => {
                self.expr(e);
                self.block(b);
            }
            Stat::Repeat(b, e) => {
                self.block(b);
                self.expr(e);
            }
            Stat::If(arms, other) => {
                for (e, b) in arms {
                    self.expr(e);
                    self.block(b);
                }
                if let Some(b) = other {
                    self.block(b);
                }
            }
            Stat::NumFor(_, a, b, c, body) => {
                self.expr(a);
                self.expr(b);
                if let Some(c) = c {
                    self.expr(c);
                }
                self.block(body);
            }
            Stat::GenFor(_, es, body) => {
                es.iter().for_each(|e| self.expr(e));
                self.block(body);
            }
            Stat::Function(_, proto) => self.block(&proto.body),
            Stat::Local(_, es) | Stat::Return(es) => es.iter().for_each(|e| self.expr(e)),
            Stat::Break => {}
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Call(callee, args) => {
                if path_of(callee).is_some_and(|p| is_spells_call(&p, "Register")) {
                    self.register(args);
                }
                self.expr(callee);
                args.iter().for_each(|e| self.expr(e));
            }
            Expr::Method(base, _, args) => {
                self.expr(base);
                args.iter().for_each(|e| self.expr(e));
            }
            Expr::Index(a, b) | Expr::And(a, b) | Expr::Or(a, b) | Expr::Bin(_, a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Expr::Un(_, a) => self.expr(a),
            Expr::Function(proto) => self.block(&proto.body),
            Expr::Table(fields) => {
                for field in fields {
                    match field {
                        Field::List(e) | Field::Named(_, e) => self.expr(e),
                        Field::Keyed(k, v) => {
                            self.expr(k);
                            self.expr(v);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn manual(&mut self, row: &'static str, why: String) {
        self.out
            .by_hand
            .push(Note::new(Level::Warning, row, self.script, why));
    }

    fn register(&mut self, args: &[Expr]) {
        let (Some(line_expr), Some(Expr::Table(fields))) = (args.first(), args.get(1)) else {
            self.manual(
                "L2",
                "a Spells.Register call whose arguments are not (line, {table}): port it by hand"
                    .to_string(),
            );
            return;
        };
        let Some(line) = number(line_expr, &self.globals).and_then(as_u16) else {
            self.manual(
                "L2",
                "a Spells.Register call whose line cannot be told from the text: port it by hand"
                    .to_string(),
            );
            return;
        };
        let mut job_expr = None;
        let mut handlers = Vec::new();
        for field in fields {
            let (name, value) = match field {
                Field::Named(name, value) => (name.clone(), value),
                Field::Keyed(Expr::Str(name), value) => (name.clone(), value),
                _ => continue,
            };
            match name.as_slice() {
                b"job" => job_expr = Some(value),
                b"on_type" | b"on_tick" | b"on_end" | b"on_hit" | b"on_damage"
                | b"enchant_chance" | b"ai" => {
                    handlers.push(String::from_utf8_lossy(&name).into_owned());
                }
                _ => {}
            }
        }
        if !handlers.is_empty() {
            self.manual(
                "L3",
                format!(
                    "line {line}: the handlers {} need a hand port to C++",
                    handlers.join(", ")
                ),
            );
        }
        let Some(job_expr) = job_expr else {
            if handlers.is_empty() {
                self.manual("L2", format!("line {line}: registers no job"));
            }
            return;
        };
        match number(job_expr, &self.globals).and_then(as_u16) {
            Some(job) if job != 0 => self.out.jobs.push(JobRegistration {
                line,
                job,
                script: self.script.to_string(),
            }),
            Some(_) => self.manual(
                "L2",
                format!("line {line}: job 0 (the line it was read from has no job)"),
            ),
            None => self.manual(
                "L2",
                format!("line {line}: the job cannot be told from the text; add it by hand"),
            ),
        }
    }
}

/// The registrations in one script.
pub fn scan_script(script: &str, source: &[u8], out: &mut Registrations) {
    let text = String::from_utf8_lossy(source);
    if !text.contains("Register") {
        return;
    }
    if sf_lua::wants_lua55(source) {
        out.by_hand.push(Note::new(
            Level::Warning,
            "L2",
            script,
            "a --!lua55 script: its registrations are not read; port them by hand",
        ));
        return;
    }
    match sf_lua::parse(script, source) {
        Ok(chunk) => Visitor {
            script,
            globals: BTreeMap::new(),
            out,
        }
        .block(&chunk.proto.body),
        Err(e) => out.by_hand.push(Note::new(
            Level::Warning,
            "L2",
            script,
            format!("does not parse, so its registrations are not read: {e}"),
        )),
    }
}

/// A building the stub registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Building {
    pub id: u16,
    /// The JSON's file stem, as `linkBuildingJSON` takes it.
    pub json: String,
}

/// What the stub holds.
#[derive(Clone, Debug, Default)]
pub struct Stub {
    /// The C++ source, when there is anything to register.
    pub source: Option<String>,
    pub notes: Vec<Note>,
}

/// A C string literal's content.
fn c_string(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '"' => "\\\"".to_string(),
            '\\' => "\\\\".to_string(),
            c if c.is_control() => " ".to_string(),
            c => c.to_string(),
        })
        .collect()
}

/// A comment's content: no way out of `//`.
fn comment(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim_end_matches('\\')
        .to_string()
}

/// The mod's identity as `createModInfo` takes it.
pub struct ModInfo<'a> {
    pub id: &'a str,
    pub version: &'a str,
    pub author: &'a str,
}

/// Write the stub for the registrations and buildings.
pub fn generate(info: &ModInfo<'_>, registrations: &Registrations, buildings: &[Building]) -> Stub {
    let mut stub = Stub {
        source: None,
        notes: registrations.by_hand.clone(),
    };
    // A line registered twice: the later one in script order wins, as in OpenForce.
    let mut lines: BTreeMap<u16, &JobRegistration> = BTreeMap::new();
    for r in &registrations.jobs {
        if let Some(old) = lines.insert(r.line, r) {
            stub.notes.push(Note::new(
                Level::Warning,
                "L2",
                &r.script,
                format!(
                    "line {} is registered twice (also in {}); the stub keeps this one",
                    r.line, old.script
                ),
            ));
        }
    }
    let mut usable = Vec::new();
    for b in buildings {
        if b.id > u16::from(u8::MAX) {
            stub.notes.push(Note::new(
                Level::Error,
                "B1",
                &b.json,
                format!(
                    "building {}: SFSF's registerBuilding takes an id up to 255",
                    b.id
                ),
            ));
            continue;
        }
        usable.push(b);
    }
    if lines.is_empty() && usable.is_empty() {
        stub.notes.push(Note::new(
            Level::Info,
            "L2",
            "SFSF stub",
            "the mod has no `job =` registration and no building JSON: no stub is written",
        ));
        return stub;
    }
    let mut s = String::new();
    s.push_str(
        "// SPDX-License-Identifier: GPL-3.0-or-later\n\
         // An SFSF plugin stub written by the OpenForce editor from a mod's declarative parts.\n\
         // It uses the SpellForce Spell Framework's API (SFSF, GPL-3.0-or-later).\n\
         // Not compiled and not tested: build it as SFSF's examples are built (MinGW, x86),\n\
         // and check each job's other handlers (end, refresh) against SFSF's vanilla ones: they\n\
         // are per spell line, and a lasting spell may need them.\n\n\
         #include \"api/sfsf.h\"\n\
         #include <windows.h>\n\n\
         static SpellFunctions *spellAPI;\n\
         static RegistrationFunctions *registrationAPI;\n\n",
    );
    for (line, r) in &lines {
        s.push_str(&format!(
            "// {}: spell line {line} runs the original's job {}.\n\
             static void __thiscall line_{line}_type_handler(SF_CGdSpell *_this, uint16_t spell_index)\n{{\n\
             \x20   _this->active_spell_list[spell_index].spell_job = {};\n",
            comment(&r.script),
            r.job,
            r.job
        ));
        for key in keys_of(r.job) {
            s.push_str(&format!(
                "    spellAPI->initializeSpellData(_this, spell_index, (SpellDataKey)0x{key:02X});\n"
            ));
        }
        s.push_str("}\n\n");
    }
    s.push_str(
        "extern \"C\" __declspec(dllexport) void InitModule(SpellforceSpellFramework *framework)\n{\n\
         \x20   spellAPI = framework->spellAPI;\n\
         \x20   registrationAPI = framework->registrationAPI;\n",
    );
    for line in lines.keys() {
        s.push_str(&format!(
            "\n    SFSpell *spell_{line} = registrationAPI->registerSpell({line});\n\
             \x20   registrationAPI->linkTypeHandler(spell_{line}, &line_{line}_type_handler);\n"
        ));
    }
    for b in &usable {
        s.push_str(&format!(
            "\n    // sfsf/{}/buildings/{}.json\n\
             \x20   SFBuilding *building_{id} = registrationAPI->registerBuilding({id});\n\
             \x20   registrationAPI->linkBuildingJSON(building_{id}, \"{}\");\n",
            comment(info.id),
            comment(&b.json),
            c_string(&b.json),
            id = b.id
        ));
    }
    s.push_str(&format!(
        "}}\n\n\
         extern \"C\" __declspec(dllexport) SFMod *RegisterMod(SpellforceSpellFramework *framework)\n{{\n\
         \x20   // The first name is the folder under sfsf/ that holds the building JSON.\n\
         \x20   return framework->createModInfo(\"{}\", \"{}\", \"{}\", \"Generated by the OpenForce editor.\");\n}}\n\n\
         BOOL WINAPI DllMain(HINSTANCE, DWORD, LPVOID)\n{{\n    return TRUE;\n}}\n",
        c_string(info.id),
        c_string(info.version),
        c_string(info.author),
    ));
    stub.notes.push(Note::new(
        Level::Warning,
        "L2",
        "SFSF stub",
        format!(
            "{} spell line(s) and {} building(s) written; the stub is not compiled or tested, and \
             needs SFSF",
            lines.len(),
            usable.len()
        ),
    ));
    if !usable.is_empty() {
        stub.notes.push(Note::new(
            Level::Info,
            "B1",
            "SFSF stub",
            "a building's name and description texts need the GameData.cff part",
        ));
    }
    stub.source = Some(s);
    stub
}

/// The building JSON SFSF reads for this mod (`sfsf/<mod id>/buildings/*.json`), with the B2
/// limits noted.
pub fn buildings_of(files: &[ModFile], mod_id: &str) -> (Vec<Building>, Vec<Note>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for file in files {
        let lower = file.rel.to_ascii_lowercase();
        let parts: Vec<&str> = lower.split('/').collect();
        let [root, group, folder, _] = parts.as_slice() else {
            continue;
        };
        if *root != "sfsf" || *folder != "buildings" || extension(&lower) != "json" {
            continue;
        }
        if !group.eq_ignore_ascii_case(mod_id) {
            notes.push(Note::new(
                Level::Warning,
                "B1",
                &file.rel,
                "not in sfsf/<this mod's id>/buildings: the stub does not register it",
            ));
            continue;
        }
        let name = file.rel.rsplit('/').next().unwrap_or(&file.rel);
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s).to_string();
        let bytes = match super::walk::read(file) {
            Ok(b) => b,
            Err(e) => {
                notes.push(Note::new(Level::Error, "B1", &file.rel, e));
                continue;
            }
        };
        notes.extend(limit_notes(&file.rel, &bytes));
        match building_id(&bytes) {
            Ok(id) => out.push(Building { id, json: stem }),
            Err(e) => notes.push(Note::new(Level::Error, "B1", &file.rel, e)),
        }
    }
    (out, notes)
}

fn building_id(bytes: &[u8]) -> Result<u16, String> {
    // The full reader's limits differ from SFSF's (B2), so only the id is required here.
    if let Ok(footprint) = BuildingFootprint::parse(bytes) {
        return Ok(footprint.id);
    }
    serde_json::from_slice::<serde_json::Value>(bytes)
        .map_err(|e| format!("not valid JSON: {e}"))?
        .get("id")
        .and_then(serde_json::Value::as_u64)
        .and_then(|id| u16::try_from(id).ok())
        .ok_or_else(|| "the building file has no integer \"id\"".to_string())
}

/// What SFSF would silently drop of a building JSON (B2).
pub fn limit_notes(rel: &str, bytes: &[u8]) -> Vec<Note> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    let mut over = |what: &str, count: usize, limit: usize| {
        if count > limit {
            notes.push(Note::new(
                Level::Warning,
                "B2",
                rel,
                format!("{count} {what}: SFSF keeps {limit} and silently drops the rest"),
            ));
        }
    };
    let collisions = value.get("collisions").and_then(|c| c.as_array());
    over(
        "collision outlines",
        collisions.map_or(0, Vec::len),
        SFSF_MAX_OUTLINES,
    );
    for polygon in collisions.into_iter().flatten() {
        let points = polygon.get("points").and_then(|p| p.as_array());
        over(
            "points in one outline",
            points.map_or(0, Vec::len),
            SFSF_MAX_POINTS,
        );
    }
    let resources = value.get("resources");
    let list = resources.and_then(|r| r.get("list").unwrap_or(r).as_array());
    over(
        "resource lines",
        list.map_or(0, Vec::len),
        SFSF_MAX_RESOURCES,
    );
    notes
}
