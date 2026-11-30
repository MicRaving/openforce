// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing a cutscene: the scene as a value, the script text it renders to, and the registration
//! that makes the game run it (`docs/spec/CUTSCENE-01.md` CUTSCENE-01-25).
//!
//! The byte-patching edits of [`super::edit`] keep a shipped script byte for byte. This module is
//! the other direction: a [`SceneDoc`] holds a whole cutscene *without* byte ranges - its name, the
//! camera programs it names, its begin conditions and actions and its timed steps - and
//! [`SceneDoc::render`] writes it as the `CreateCutScene{…}` table the shipped scripts use. The
//! round trip `parse -> SceneDoc -> render -> parse` gives back the same [`SceneDoc`] for each of
//! the 128 shipped scenes (a corpus test); comments are the only thing the text loses.
//!
//! **How the game runs a cutscene** (CUTSCENE-01-25): a platform's `script/p<N>/n0.lua` is the
//! machine of the platform's "world" NPC 0. Each shipped cutscene is its own file
//! `script/p<N>/n0_Cutscene<Name>.lua` that `n0.lua` pulls in with
//! `dofile("script/p<N>/n0_Cutscene<Name>.lua")` between `BeginDefinition(…)` and
//! `EndDefinition()`; `CreateCutScene` then builds the scene's states into that machine. A new
//! scene is therefore two files in the mod: the scene script, and the mod's copy of `n0.lua` with
//! one more `dofile` line ([`new_cutscene`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::parse::{self, Arg, Cutscene, Item, Program, Value};

/// A value as a scene's tables spell it.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueDoc {
    Number(f64),
    Text(String),
    Bool(bool),
    /// A bare name: `Walk`, `Avatar`, a camera program's global.
    Word(String),
    /// Anything else, as the source spells it (`-5`, `{X = 1}`, `Foo(1)`).
    Raw(String),
}

impl ValueDoc {
    /// The value as the script spells it (text is escaped to ASCII).
    pub fn render(&self) -> String {
        match self {
            ValueDoc::Number(value) => number_text(*value),
            ValueDoc::Text(text) => quoted(text),
            ValueDoc::Bool(true) => "TRUE".to_string(),
            ValueDoc::Bool(false) => "FALSE".to_string(),
            ValueDoc::Word(name) | ValueDoc::Raw(name) => name.clone(),
        }
    }

    /// The number, when the value is one.
    pub fn number(&self) -> Option<f64> {
        match self {
            ValueDoc::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// The text of a string, or the name of a word.
    pub fn text(&self) -> Option<&str> {
        match self {
            ValueDoc::Text(text) | ValueDoc::Word(text) => Some(text.as_str()),
            _ => None,
        }
    }
}

/// One argument of an action.
#[derive(Clone, Debug, PartialEq)]
pub struct ArgDoc {
    pub name: Option<String>,
    pub value: ValueDoc,
}

/// How an action is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// `Name {Key = value, …}` - the shipped actions.
    Table,
    /// `Name(a, b)`.
    Parens,
    /// A bare word (`WaitForEndOfSpeech`).
    Bare,
}

/// One action of a step, a begin condition or a begin action.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemDoc {
    pub name: String,
    pub call: Call,
    pub args: Vec<ArgDoc>,
    /// An entry the scan could not read as a call (it has no name): its bytes as the script
    /// spells them. `name` is empty then.
    pub raw: Option<String>,
}

impl ItemDoc {
    /// A table call with named arguments.
    pub fn table(name: &str, args: Vec<(&str, ValueDoc)>) -> ItemDoc {
        ItemDoc {
            name: name.to_string(),
            call: Call::Table,
            args: args
                .into_iter()
                .map(|(key, value)| ArgDoc {
                    name: Some(key.to_string()),
                    value,
                })
                .collect(),
            raw: None,
        }
    }

    /// The named argument `name`, compared case-insensitively as the engine's lookups are.
    pub fn arg(&self, name: &str) -> Option<&ValueDoc> {
        self.args
            .iter()
            .find(|arg| {
                arg.name
                    .as_deref()
                    .is_some_and(|own| own.eq_ignore_ascii_case(name))
            })
            .map(|arg| &arg.value)
    }

    /// Set (or add) the named argument.
    pub fn set(&mut self, name: &str, value: ValueDoc) {
        for arg in &mut self.args {
            if arg
                .name
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(name))
            {
                arg.value = value;
                return;
            }
        }
        self.args.push(ArgDoc {
            name: Some(name.to_string()),
            value,
        });
        if self.call == Call::Bare {
            self.call = Call::Table;
        }
    }

    /// Remove the named argument; whether it was there.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.args.len();
        self.args.retain(|arg| {
            !arg.name
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(name))
        });
        self.args.len() != before
    }

    /// The action as the script spells it, on one line.
    pub fn render(&self) -> String {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let args: Vec<String> = self
            .args
            .iter()
            .map(|arg| match &arg.name {
                Some(name) => format!("{name} = {}", arg.value.render()),
                None => arg.value.render(),
            })
            .collect();
        match self.call {
            Call::Bare => self.name.clone(),
            Call::Table => format!("{} {{{}}}", self.name, args.join(", ")),
            Call::Parens => format!("{}({})", self.name, args.join(", ")),
        }
    }
}

/// One timed step.
#[derive(Clone, Debug, PartialEq)]
pub struct StepDoc {
    /// The key in GD steps (1/10 s).
    pub key: u32,
    pub items: Vec<ItemDoc>,
}

/// A camera program: a global holding a string of `Camera:` calls.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramDoc {
    pub name: String,
    pub text: String,
}

/// A whole cutscene.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneDoc {
    pub name: String,
    /// `PlayOnlyOnce`: the scene plays once per game.
    pub play_once: bool,
    /// The camera programs the scene's steps name, in step order.
    pub programs: Vec<ProgramDoc>,
    pub begin_conditions: Vec<ItemDoc>,
    pub begin_actions: Vec<ItemDoc>,
    pub steps: Vec<StepDoc>,
}

impl SceneDoc {
    /// A new, empty scene: it begins when the map starts and runs three seconds.
    pub fn empty(name: &str) -> SceneDoc {
        SceneDoc {
            name: name.to_string(),
            play_once: true,
            programs: Vec::new(),
            begin_conditions: Vec::new(),
            begin_actions: Vec::new(),
            steps: vec![
                StepDoc {
                    key: 0,
                    items: Vec::new(),
                },
                StepDoc {
                    key: 30,
                    items: Vec::new(),
                },
            ],
        }
    }

    /// Read the parsed scene `scene` of `src` into a value; the camera programs its steps name
    /// come along (those `programs` defines).
    pub fn from_parsed(
        src: &[u8],
        scene: &Cutscene,
        programs: &BTreeMap<String, Program>,
    ) -> SceneDoc {
        let mut named: Vec<ProgramDoc> = Vec::new();
        for (_, item) in scene.items() {
            if !item.name.eq_ignore_ascii_case("ExecuteCameraScript") {
                continue;
            }
            let Some(word) = item.word("Script") else {
                continue;
            };
            if named.iter().any(|program| program.name == word) {
                continue;
            }
            if let Some(program) = programs.get(word) {
                named.push(ProgramDoc {
                    name: program.name.clone(),
                    text: program.text.clone(),
                });
            }
        }
        SceneDoc {
            name: scene.name.clone(),
            play_once: play_once_of(src, scene),
            programs: named,
            begin_conditions: scene
                .begin_conditions
                .iter()
                .map(|item| item_doc(src, item))
                .collect(),
            begin_actions: scene
                .begin_actions
                .iter()
                .map(|item| item_doc(src, item))
                .collect(),
            steps: scene
                .steps
                .iter()
                .map(|step| StepDoc {
                    key: step.key,
                    items: step.items.iter().map(|item| item_doc(src, item)).collect(),
                })
                .collect(),
        }
    }

    /// Every scene of a script as values, in file order.
    pub fn read_all(src: &[u8]) -> Vec<SceneDoc> {
        let programs = parse::programs(src);
        parse::cutscenes(src)
            .iter()
            .map(|scene| SceneDoc::from_parsed(src, scene, &programs))
            .collect()
    }

    /// The scene as a script file: its camera programs, then the `CreateCutScene` table. The
    /// text is ASCII; non-ASCII characters are decimal escapes inside the literals.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for program in &self.programs {
            out.push_str(&program.name);
            out.push_str(" =\n");
            out.push_str(&program_literal(&program.text));
            out.push_str("\n\n");
        }
        out.push_str("CreateCutScene\n{\n");
        out.push_str(&format!(
            "\tName = {}, CameraScript = \"\", PlayOnlyOnce = {},\n",
            quoted(&self.name),
            if self.play_once { "TRUE" } else { "FALSE" }
        ));
        render_list(&mut out, "BeginConditions", &self.begin_conditions);
        render_list(&mut out, "BeginActions", &self.begin_actions);
        out.push_str("\tTimedActions =\n\t{\n");
        for step in &self.steps {
            if step.items.is_empty() {
                out.push_str(&format!("\t\t[{}] = {{}},\n", step.key));
                continue;
            }
            out.push_str(&format!("\t\t[{}] =\n\t\t{{\n", step.key));
            for item in &step.items {
                out.push_str(&format!("\t\t\t{},\n", item.render()));
            }
            out.push_str("\t\t},\n");
        }
        out.push_str("\t},\n}\n");
        out
    }

    /// The scene's file bytes: [`SceneDoc::render`] in CP1252 (the text is ASCII except inside
    /// raw spans, which the scan decoded from CP1252 to begin with).
    pub fn render_bytes(&self) -> Vec<u8> {
        let text = self.render();
        let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
        bytes.into_owned()
    }
}

/// `Name = { items },` as a table field.
fn render_list(out: &mut String, key: &str, items: &[ItemDoc]) {
    if items.is_empty() {
        out.push_str(&format!("\t{key} = {{}},\n"));
        return;
    }
    out.push_str(&format!("\t{key} =\n\t{{\n"));
    for item in items {
        out.push_str(&format!("\t\t{},\n", item.render()));
    }
    out.push_str("\t},\n");
}

/// A camera program's text as the literal the shipped scripts use: `[[…]]`, or a quoted literal
/// when the text holds a closing bracket pair.
fn program_literal(text: &str) -> String {
    if !text.contains("]]") && text.is_ascii() {
        format!("[[{text}]]")
    } else {
        quoted(text)
    }
}

/// An item as a value.
fn item_doc(src: &[u8], item: &Item) -> ItemDoc {
    let bytes = |span: parse::Span| -> String {
        let slice = src.get(span.start..span.end).unwrap_or_default();
        encoding_rs::WINDOWS_1252.decode(slice).0.into_owned()
    };
    if item.name.is_empty() {
        return ItemDoc {
            name: String::new(),
            call: Call::Bare,
            args: Vec::new(),
            raw: Some(bytes(item.span)),
        };
    }
    let call = match item.args_span {
        None => Call::Bare,
        Some(span) => match span.start.checked_sub(1).and_then(|at| src.get(at)) {
            Some(b'(') => Call::Parens,
            _ => Call::Table,
        },
    };
    ItemDoc {
        name: item.name.clone(),
        call,
        args: item.args.iter().map(|arg| arg_doc(src, arg)).collect(),
        raw: None,
    }
}

/// An argument as a value: typed when the source spells exactly the typed value, else raw.
fn arg_doc(src: &[u8], arg: &Arg) -> ArgDoc {
    let whole = src.get(arg.span.start..arg.span.end).unwrap_or_default();
    // The value's text: after the first `=` of a named argument.
    let tail: &[u8] = match (&arg.name, whole.iter().position(|byte| *byte == b'=')) {
        (Some(_), Some(at)) => whole.get(at + 1..).unwrap_or_default(),
        _ => whole,
    };
    let tail = trim_ascii(tail);
    let tail_text = encoding_rs::WINDOWS_1252.decode(tail).0.into_owned();
    let exact = |span: parse::Span| src.get(span.start..span.end) == Some(tail);
    let value = match &arg.value {
        Value::Number { value, span } if exact(*span) => ValueDoc::Number(*value),
        Value::Text { text, span, .. } if exact(*span) => ValueDoc::Text(text.clone()),
        Value::Word { name, span } if exact(*span) => ValueDoc::Word(name.clone()),
        Value::Bool(flag)
            if tail.eq_ignore_ascii_case(b"TRUE") || tail.eq_ignore_ascii_case(b"FALSE") =>
        {
            ValueDoc::Bool(*flag)
        }
        _ => ValueDoc::Raw(tail_text),
    };
    ArgDoc {
        name: arg.name.clone(),
        value,
    }
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    bytes.trim_ascii()
}

/// The scene's `PlayOnlyOnce` (TRUE when the table does not say).
fn play_once_of(src: &[u8], scene: &Cutscene) -> bool {
    let table = src
        .get(scene.span.start..scene.span.end)
        .unwrap_or_default();
    let needle = b"playonlyonce";
    let lower = table.to_ascii_lowercase();
    let Some(at) = lower
        .windows(needle.len())
        .position(|window| window == needle)
    else {
        return true;
    };
    let rest = lower.get(at + needle.len()..).unwrap_or_default();
    let rest = rest.trim_ascii_start();
    let Some(rest) = rest.strip_prefix(b"=") else {
        return true;
    };
    !rest.trim_ascii_start().starts_with(b"false")
}

/// A number as a script spells it: the shortest text that reads back as the same value.
pub fn number_text(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    format!("{value}")
}

/// A string as an ASCII Lua literal (CP1252 bytes beyond printable ASCII as decimal escapes).
pub fn quoted(text: &str) -> String {
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(text);
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('"');
    for byte in bytes.iter().copied() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(char::from(byte)),
            other => out.push_str(&format!("\\{other:03}")),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------- a new cutscene in a mod

/// What [`new_cutscene`] created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCutscene {
    /// The platform the scene belongs to.
    pub platform: u32,
    /// The scene script's file name inside `script/p<platform>/`.
    pub file_name: String,
    /// The mod's scene script.
    pub script: PathBuf,
    /// The mod's `n0.lua`, which now pulls the script in.
    pub registry: PathBuf,
}

/// The scene script's file name for a scene title: `n0_Cutscene<Title>.lua`, the title reduced to
/// letters and digits (`The big escape` -> `TheBigEscape`).
pub fn file_name_for(title: &str) -> String {
    let mut stem = String::new();
    let mut upper = true;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                stem.push(ch.to_ascii_uppercase());
            } else {
                stem.push(ch);
            }
            upper = false;
        } else {
            upper = true;
        }
    }
    if stem.is_empty() {
        stem.push_str("New");
    }
    format!("n0_Cutscene{stem}.lua")
}

/// The `dofile` line that registers a scene script on a platform.
pub fn registration_line(platform: u32, file_name: &str) -> String {
    format!("dofile(\"script/p{platform}/{file_name}\")")
}

/// Add the registration line to the text of a platform's `n0.lua`: after the last active
/// `dofile` line of the machine's head, else right after `BeginDefinition(…)`. `None` when the
/// text already carries the line or has no `BeginDefinition`.
pub fn register_in(n0: &str, platform: u32, file_name: &str) -> Option<String> {
    let line = registration_line(platform, file_name);
    let wanted = file_name.to_ascii_lowercase();
    let active = |text: &str| !text.trim_start().starts_with("--");
    if n0
        .lines()
        .any(|text| active(text) && text.to_ascii_lowercase().contains(&wanted))
    {
        return None;
    }
    let lines: Vec<&str> = n0.lines().collect();
    let begin = lines
        .iter()
        .position(|text| active(text) && text.trim_start().starts_with("BeginDefinition"))?;
    // The head: the `dofile` lines that follow `BeginDefinition` before any other statement.
    let mut after = begin;
    for (index, text) in lines.iter().enumerate().skip(begin + 1) {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        if trimmed.starts_with("dofile") {
            after = index;
            continue;
        }
        break;
    }
    let newline = if n0.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(n0.len() + line.len() + 2);
    for (index, text) in lines.iter().enumerate() {
        out.push_str(text);
        out.push_str(newline);
        if index == after {
            out.push_str(&line);
            out.push_str(newline);
        }
    }
    Some(out)
}

/// A platform without an `n0.lua` of its own gets this one: the machine head and nothing else.
pub fn skeleton_n0() -> String {
    "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\n\nEndDefinition()\n\nend\n"
        .to_string()
}

/// Create a new, empty cutscene `title` for `platform` in the mod: the scene script and the
/// registration in the mod's `n0.lua` (copied from `lua_root` first when the mod has none).
///
/// Refuses a title whose script the mod already has, and writes nothing then.
pub fn new_cutscene(
    lua_root: &Path,
    mod_dir: &Path,
    platform: u32,
    title: &str,
) -> Result<NewCutscene, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("name the cutscene first".to_string());
    }
    let file_name = file_name_for(title);
    let dir = mod_dir.join("script").join(format!("p{platform}"));
    let script = dir.join(&file_name);
    if crate::staged::exists(&script) {
        return Err(format!(
            "this mod already has a cutscene script called {file_name}; choose another name"
        ));
    }
    let doc = SceneDoc::empty(title);
    let bytes = doc.render_bytes();
    // The scene must read back before anything is written.
    let back = parse::cutscenes(&bytes);
    if back.len() != 1 {
        return Err("the new scene did not read back".to_string());
    }
    sf_lua::check(&file_name, &bytes).map_err(|e| format!("the new scene does not parse: {e}"))?;

    let registry = dir.join("n0.lua");
    let n0 = if crate::staged::is_file(&registry) {
        crate::staged::read(&registry)
            .ok_or_else(|| format!("{}: cannot be read", registry.display()))?
    } else {
        match find_n0(lua_root, platform) {
            Some(path) => crate::staged::read(&path)
                .ok_or_else(|| format!("{}: cannot be read", path.display()))?,
            None => skeleton_n0().into_bytes(),
        }
    };
    let text = encoding_rs::WINDOWS_1252.decode(&n0).0.into_owned();
    let registered = register_in(&text, platform, &file_name).ok_or_else(|| {
        "the platform's n0.lua has no BeginDefinition line to register in".to_string()
    })?;
    let (registered_bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(&registered);
    if unmappable {
        return Err("the platform's n0.lua holds a character CP1252 cannot write".to_string());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::script::buffer::write_atomic(&script, &bytes)
        .map_err(|e| format!("{}: {e}", script.display()))?;
    crate::script::buffer::write_atomic(&registry, &registered_bytes)
        .map_err(|e| format!("{}: {e}", registry.display()))?;
    Ok(NewCutscene {
        platform,
        file_name,
        script,
        registry,
    })
}

/// The platform's `n0.lua` under `lua_root/script`, by a case-insensitive match.
fn find_n0(lua_root: &Path, platform: u32) -> Option<PathBuf> {
    let wanted = format!("p{platform}");
    let folder = std::fs::read_dir(lua_root.join("script"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&wanted))
        })?;
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("n0.lua"))
        })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    const SCRIPT: &str = r#"CamA =
[[
  	Camera:ScriptReset()
  	Camera:ScriptAddSpline(0,34,1,"script\\p63\\n0_CameraA.lua")
   	Camera:ScriptStart()
]]

CreateCutScene
{
	Name = "Test \"one\"", CameraScript = "", PlayOnlyOnce = FALSE,
	BeginConditions = { IsGlobalFlagTrue {Name = "Go", UpdateInterval = 10} },
	BeginActions = { SetNoFightFlagTrue {NpcId = 0}, Foo(1, "x") },
	TimedActions =
	{
		[0] = {},
		[20] =
		{
			ExecuteCameraScript{Script = CamA},
			CutSceneSay {Tag = "cutA001", NpcId = 3107, String = "Willkommen, Fr\252nde"},
			WaitForEndOfSpeech,
		},
		[30] =
		{
			Goto {X = -5, Y = 265.5, NpcId = 0, WalkMode = Walk, Range = 2 + 1},
			SetEffect {Effect = "DeMaterialize", NpcId = 3107, Length = 5000},
		},
	},
}
"#;

    #[test]
    fn a_scene_renders_and_reads_back_as_the_same_value() {
        let docs = SceneDoc::read_all(SCRIPT.as_bytes());
        assert_eq!(docs.len(), 1);
        let doc = &docs[0];
        assert_eq!(doc.name, "Test \"one\"");
        assert!(!doc.play_once);
        assert_eq!(doc.programs.len(), 1);
        let goto = &doc.steps[2].items[0];
        assert_eq!(goto.arg("X"), Some(&ValueDoc::Raw("-5".to_string())));
        assert_eq!(goto.arg("Range"), Some(&ValueDoc::Raw("2 + 1".to_string())));
        assert_eq!(goto.arg("Y"), Some(&ValueDoc::Number(265.5)));
        assert_eq!(doc.steps[1].items[2].call, Call::Bare);
        assert_eq!(doc.begin_actions[1].call, Call::Parens);
        let bytes = doc.render_bytes();
        sf_lua::check("x.lua", &bytes).expect("the rendering parses");
        let again = SceneDoc::read_all(&bytes);
        assert_eq!(again, docs);
    }

    #[test]
    fn a_fresh_scene_is_a_valid_empty_script() {
        let doc = SceneDoc::empty("The big escape");
        let bytes = doc.render_bytes();
        sf_lua::check("n0_CutsceneTheBigEscape.lua", &bytes).expect("parses");
        let again = SceneDoc::read_all(&bytes);
        assert_eq!(again, vec![doc]);
        assert_eq!(
            file_name_for("The big escape!"),
            "n0_CutsceneTheBigEscape.lua"
        );
        assert_eq!(file_name_for("???"), "n0_CutsceneNew.lua");
    }

    #[test]
    fn the_registration_goes_after_the_last_head_dofile() {
        let n0 = "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\n\ndofile(\"script/p63/n2994_CutsceneRohen.lua\")\n-- note\ndofile(\"script/p63/n0_Other.lua\")\n\nOneTimeInitAction( X )\n\nEndDefinition()\n\nend\n";
        let out = register_in(n0, 63, "n0_CutsceneNew.lua").expect("registered");
        let lines: Vec<&str> = out.lines().collect();
        let at = lines
            .iter()
            .position(|text| text.contains("n0_CutsceneNew"))
            .expect("the line");
        assert!(lines[at - 1].contains("n0_Other"));
        assert!(register_in(&out, 63, "n0_CutsceneNew.lua").is_none());
        // Without a head dofile the line follows `BeginDefinition`.
        let out = register_in(&skeleton_n0(), 7, "n0_CutsceneA.lua").expect("registered");
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[2].contains("script/p7/n0_CutsceneA.lua"));
        // A commented-out line does not count as registered.
        let commented =
            "BeginDefinition(a)\n--dofile(\"script/p7/n0_CutsceneA.lua\")\nEndDefinition()\n";
        assert!(register_in(commented, 7, "n0_CutsceneA.lua").is_some());
    }

    #[test]
    fn a_new_cutscene_writes_the_script_and_the_registry_into_the_mod() {
        let root = std::env::temp_dir().join(format!("of-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lua = root.join("lua");
        let platform_dir = lua.join("script").join("p9");
        std::fs::create_dir_all(&platform_dir).unwrap();
        std::fs::write(platform_dir.join("n0.lua"), skeleton_n0()).unwrap();
        let mod_dir = root.join("mod");
        let made = new_cutscene(&lua, &mod_dir, 9, "Arrival").unwrap();
        assert_eq!(made.file_name, "n0_CutsceneArrival.lua");
        let script = std::fs::read(&made.script).unwrap();
        assert_eq!(parse::cutscenes(&script).len(), 1);
        let registry = std::fs::read_to_string(&made.registry).unwrap();
        assert!(registry.contains("dofile(\"script/p9/n0_CutsceneArrival.lua\")"));
        // The install's own n0.lua is untouched.
        assert_eq!(
            std::fs::read_to_string(platform_dir.join("n0.lua")).unwrap(),
            skeleton_n0()
        );
        // Again: refused, nothing changes.
        assert!(new_cutscene(&lua, &mod_dir, 9, "Arrival").is_err());
        // A second scene registers beside the first.
        new_cutscene(&lua, &mod_dir, 9, "Departure").unwrap();
        let registry = std::fs::read_to_string(&made.registry).unwrap();
        assert!(registry.contains("Arrival") && registry.contains("Departure"));
        // A platform with no n0.lua anywhere gets the skeleton.
        let other = new_cutscene(&lua, &mod_dir, 77, "Lonely").unwrap();
        assert!(std::fs::read_to_string(other.registry)
            .unwrap()
            .contains("n0_CutsceneLonely"));
        assert!(new_cutscene(&lua, &mod_dir, 9, "  ").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every shipped cutscene, parsed, written and parsed again, is the same value (skips
    /// without the install).
    #[test]
    fn every_shipped_cutscene_round_trips_through_the_writer() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = parse::lua_root(Path::new(&install));
        if !root.join("script").is_dir() {
            return;
        }
        let mut scenes = 0usize;
        let mut files = 0usize;
        for file in parse::discover(&root) {
            let path = root
                .join("script")
                .join(format!("p{}", file.platform))
                .join(&file.name);
            let bytes = std::fs::read(&path).unwrap();
            for doc in SceneDoc::read_all(&bytes) {
                let rendered = doc.render_bytes();
                let again = SceneDoc::read_all(&rendered);
                assert_eq!(
                    again.len(),
                    1,
                    "{} '{}' reads back {} scenes",
                    path.display(),
                    doc.name,
                    again.len()
                );
                assert_eq!(again[0], doc, "{} '{}'", path.display(), doc.name);
                scenes += 1;
            }
            files += 1;
        }
        println!("{scenes} cutscenes of {files} scripts round-trip through the writer");
        assert!(scenes >= 128, "only {scenes} scenes");
    }
}
