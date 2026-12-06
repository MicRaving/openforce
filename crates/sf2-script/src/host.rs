// SPDX-License-Identifier: GPL-3.0-or-later
//! The script host: load the GDS library once per map, then run the map's platform script.
//!
//! This is the `bNoCode = false` path of the engine (`SF2-SCRIPT-BOOT`): `GdsBase.lua` is
//! executed, which registers the whole GDS library and every `Define*` command, and then the
//! engine runs one chunk per script tag
//!
//! ```lua
//! DoScript{sScriptFile = "<path>", sScriptTag = "<tag>", bPlatformScript = true, iEntityType = <n>}
//! ```
//!
//! which `dofile`s the file and calls `CreateStateMachine()` — the Lua side building the
//! machine graph through the userdata in [`crate::obj`]. `PostScriptLoad()` follows the last
//! platform script.
//!
//! The host never touches the file system: the caller installs a file source, which the
//! corpus test fills from the install layers and a game would fill from its archive mount.

use std::cell::RefCell;
use std::rc::Rc;

use sf_lua::{LuaFn, State, Value};

use crate::defs::CommandTable;
use crate::entity_scripts::EntityScript;
use crate::obj::{install_constructors, install_object_methods, install_script_main};
use crate::runtime::{BuildStats, ScriptMain};

/// Where the host reads a script from: an install-relative path as a script spells it
/// (`base\script\gds\GdsBase.lua`).
pub type FileSource = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// The path the engine loads first (`SF2-SCRIPT-BOOT`).
pub const GDS_ENTRY: &str = "base/script/gds/GdsBase.lua";

/// What running a map's entity scripts did (`SF2-SCRIPT-ENTITYSCRIPTS`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntityRunReport {
    /// Entity scripts that ran.
    pub scripts: usize,
    /// Dialog scripts that ran, one per entity whose `<tag>_Dialog.lua` exists.
    pub dialogs: usize,
    /// Tagged entities whose `<tag>.lua` the install does not ship.
    pub without_file: usize,
    /// Script failures, `"<tag>: <error>"`.
    pub failures: Vec<String>,
}

impl EntityRunReport {
    /// Fold another report into this one.
    pub fn merge(&mut self, other: &EntityRunReport) {
        self.scripts += other.scripts;
        self.dialogs += other.dialogs;
        self.without_file += other.without_file;
        self.failures.extend(other.failures.iter().cloned());
    }
}

/// What a campaign map's script load needs (`SF2-SCRIPT-BOOT`).
pub struct MapBuild<'a> {
    /// The platform script's install-relative path (`base\map\campaign\p300_westguard\script\_p300_westguard.lua`).
    pub platform: &'a str,
    /// Its script tag (`_p300_westguard`).
    pub tag: &'a str,
    /// Does the install ship `<tag>_ScriptList.lua`? The base campaign maps do not.
    pub script_list: bool,
    /// The map file's install-relative path, whose folder holds the entity scripts.
    pub map: &'a str,
    /// The map file's bytes, which name the entity scripts; `None` when it cannot be read.
    pub map_bytes: Option<&'a [u8]>,
    /// The `_scriptsavegamepatch.lua` path, for the maps that ship one (`SF2-SCRIPT-PATCH`).
    pub patch: Option<&'a str>,
}

/// What [`ScriptHost::build_map`] did.
#[derive(Default)]
pub struct MapBuildReport {
    /// Script failures, `"<tag>: <error>"`.
    pub failures: Vec<String>,
    /// The entity scripts and dialogs that ran.
    pub entities: EntityRunReport,
    /// The map's tagged records, when the map was readable.
    pub manifest: Option<crate::entity_scripts::MapScripts>,
    /// Why the map's records could not be read (a reader limit, not a script failure).
    pub unreadable: Option<String>,
    /// Machines whose [`crate::runtime::Machine::script`] has no file: the build could not say
    /// which `DoScript` chunk made them. Zero for every machine this host builds.
    pub machines_without_script: usize,
}

/// One map load's script host.
pub struct ScriptHost {
    pub state: State,
    pub main: Rc<RefCell<ScriptMain>>,
    /// Filled by [`ScriptHost::load_gds`]; empty until then.
    pub commands: CommandTable,
    reader: Option<FileSource>,
    /// Engine calls this host answered generically, by name.
    pub generic_calls: std::collections::BTreeMap<String, usize>,
    pub gds_loaded: bool,
}

impl ScriptHost {
    /// A fresh state with the 4.0 library, the 5.0 overlay, the engine globals GDS asks for,
    /// and one script main seeded per map load.
    pub fn new(seed: u64) -> ScriptHost {
        let mut state = State::new();
        sf_lua::install(&mut state);
        sf_lua::stdlib50::overlay50(&mut state);
        install_object_methods(&mut state);
        let main = Rc::new(RefCell::new(ScriptMain::new(seed)));
        install_script_main(&mut state, &main);
        install_engine_globals(&mut state);
        ScriptHost {
            state,
            main,
            commands: CommandTable::default(),
            reader: None,
            generic_calls: std::collections::BTreeMap::new(),
            gds_loaded: false,
        }
    }

    /// Install the file source `dofile`/`loadfile` read through.
    pub fn set_file_source(&mut self, source: impl Fn(&str) -> Option<Vec<u8>> + 'static) {
        let source: FileSource = Rc::new(source);
        let reader = Rc::clone(&source);
        sf_lua::set_file_reader(&mut self.state, move |path| reader(path));
        self.reader = Some(source);
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.reader.as_ref().and_then(|r| r(path))
    }

    /// Load and initialise the GDS library, then register one constructor per engine class
    /// its definitions declare (`SF2-SCRIPT-BOOT`, `SF2-SCRIPT-COVERAGE`).
    pub fn load_gds(&mut self) -> Result<(), String> {
        let src = self
            .read(GDS_ENTRY)
            .ok_or_else(|| format!("{GDS_ENTRY} is not readable through the file source"))?;
        sf_lua::run50(&mut self.state, "file `base/script/gds/GdsBase.lua'", &src)
            .map_err(|e| format!("GdsBase.lua did not initialise: {e}"))?;
        self.commands = CommandTable::from_state(&self.state);
        // Every class the engine binds, not only the GDS commands: a dialog script calls
        // `CScriptConditionDialogStarted(...)` and friends directly (`bind.tsv`), and the
        // class table is where that set is measured.
        let mut classes = self.commands.classes.clone();
        for class in crate::classes::ALL_CLASSES {
            classes
                .entry((*class).to_string())
                .or_insert_with(|| crate::obj::is_condition_class(class));
        }
        install_constructors(&mut self.state, &self.main, &classes);
        self.gds_loaded = true;
        Ok(())
    }

    /// The engine's map load in its order (`SF2-SCRIPT-BOOT`): GDS (once), the platform script,
    /// one chunk per entity record that names a script, the save patch, then `PostScriptLoad()`.
    /// Every machine it builds carries the `DoScript` chunk that built it
    /// ([`crate::runtime::Machine::script`], which the trace diff compares); the report counts the
    /// ones that do not.
    pub fn build_map(&mut self, build: &MapBuild<'_>) -> MapBuildReport {
        let mut report = MapBuildReport::default();
        if !self.gds_loaded {
            if let Err(e) = self.load_gds() {
                report.failures.push(format!("GdsBase: {e}"));
                return report;
            }
        }
        if let Err(e) = self.run_do_script(build.platform, build.tag, true, 0, build.script_list) {
            report.failures.push(format!("{}: {e}", build.tag));
        }
        match build.map_bytes {
            Some(bytes) => match crate::entity_scripts::read_map_scripts_bytes(bytes) {
                Ok(scripts) => {
                    let run = self.run_entity_scripts(
                        &crate::entity_scripts::base_path(build.map),
                        &scripts.entities,
                    );
                    report.failures.extend(run.failures.iter().cloned());
                    report.entities.merge(&run);
                    report.manifest = Some(scripts);
                }
                Err(e) => report.unreadable = Some(e),
            },
            None => report.unreadable = Some("the map file is missing".to_string()),
        }
        if let Some(patch) = build.patch {
            if let Err(e) = self.run_do_script(patch, "_scriptsavegamepatch", true, 0, false) {
                report.failures.push(format!("_scriptsavegamepatch: {e}"));
            }
        }
        if let Err(e) = self.post_script_load() {
            report.failures.push(format!("PostScriptLoad: {e}"));
        }
        report.machines_without_script = self
            .main
            .borrow()
            .machines
            .values()
            .filter(|m| m.script.file.is_empty())
            .count();
        report
    }

    /// Run the engine's chunk for one script tag (`SF2-SCRIPT-BOOT`). `load_script_list`
    /// sets GDS's `LOADSCRIPTLIST`, which the host sets for a campaign platform script whose
    /// platform id is below 400 (GDS loads the list itself only for addon platforms).
    pub fn run_do_script(
        &mut self,
        path: &str,
        tag: &str,
        platform_script: bool,
        entity_type: i32,
        load_script_list: bool,
    ) -> Result<(), String> {
        self.main.borrow_mut().context = crate::runtime::ScriptContext {
            file: path.to_string(),
            tag: tag.to_string(),
            platform_script,
            entity_type: u32::try_from(entity_type).unwrap_or(0),
        };
        let chunk = format!(
            "LOADSCRIPTLIST = {list}\nDoScript{{ sScriptFile = '{path}', sScriptTag = '{tag}', \
             bPlatformScript = {platform}, iEntityType = {entity} }}",
            list = if load_script_list { "true" } else { "false" },
            path = lua_string(path),
            tag = lua_string(tag),
            platform = if platform_script { "true" } else { "false" },
            entity = entity_type,
        );
        sf_lua::run50(&mut self.state, "engine DoScript", chunk.as_bytes())
            .map(|_| ())
            .map_err(error_text)
    }

    /// Run the entity scripts a map's records name (`SF2-SCRIPT-ENTITYSCRIPTS`).
    ///
    /// The engine runs `src: 0x00986D60 [decomp]` between the platform scripts and
    /// `PostScriptLoad()`: one dialog chunk first when `<tag>_Dialog.lua` exists, then the
    /// entity chunk when `<tag>.lua` exists. A tag without a file is not an error — most NPCs
    /// are named and never scripted — so it is counted, not reported as a failure.
    pub fn run_entity_scripts(&mut self, base: &str, entities: &[EntityScript]) -> EntityRunReport {
        let mut report = EntityRunReport::default();
        for entity in entities {
            // The file is `<base>dialog\<tag>.lua`; only the *chunk's* tag carries `_Dialog`
            // (0x00986D60 builds the path from the tag and the string `_Dialog", iX = 0, ...`
            // starts the rest of the chunk).
            let dialog_path = format!("{}dialog/{}.lua", base, entity.tag);
            let dialog = self.read(&dialog_path).is_some();
            if dialog {
                let tag = format!("{}_Dialog", entity.tag);
                match self.run_entity_chunk(&dialog_path, &tag, (0.0, 0.0, 0.0, 0, false, 0)) {
                    Ok(()) => report.dialogs += 1,
                    Err(e) => report.failures.push(format!("{tag}: {e}")),
                }
            }
            let script_path = format!("{}script/{}.lua", base, entity.tag);
            if self.read(&script_path).is_some() {
                let code = entity.category.code();
                match self.run_entity_chunk(
                    &script_path,
                    &entity.tag,
                    (entity.x, entity.y, entity.angle, code, dialog, entity.id),
                ) {
                    Ok(()) => report.scripts += 1,
                    Err(e) => report.failures.push(format!("{}: {e}", entity.tag)),
                }
            } else {
                report.without_file += 1;
            }
        }
        report
    }

    /// One entity `DoScript` chunk (`0x00986D60`): the same shape the platform runner uses,
    /// plus the entity's position, type, dialog flag and id.
    fn run_entity_chunk(
        &mut self,
        path: &str,
        tag: &str,
        entity: (f32, f32, f32, u32, bool, u32),
    ) -> Result<(), String> {
        let (x, y, angle, entity_type, has_dialog, id) = entity;
        self.main.borrow_mut().context = crate::runtime::ScriptContext {
            file: path.to_string(),
            tag: tag.to_string(),
            platform_script: false,
            entity_type,
        };
        let chunk = format!(
            "DoScript{{ sScriptFile = '{path}', sScriptTag = '{tag}', iX = {x}, iY = {y}, \
             fAngle = {angle}, bPlatformScript = false, iEntityType = {entity_type}, \
             bHasDialog = {has_dialog}, iID = {id} }}",
            path = lua_string(path),
            tag = lua_string(tag),
            x = lua_number(x),
            y = lua_number(y),
            angle = lua_number(angle),
            entity_type = entity_type,
            has_dialog = if has_dialog { "true" } else { "false" },
            id = id,
        );
        sf_lua::run50(&mut self.state, "engine DoScript", chunk.as_bytes())
            .map(|_| ())
            .map_err(error_text)
    }

    /// The engine calls `PostScriptLoad()` after the last platform script and after the entity
    /// scripts (`SF2-SCRIPT-BOOT`, `SF2-SCRIPT-ENTITYSCRIPTS`).
    pub fn post_script_load(&mut self) -> Result<(), String> {
        sf_lua::run50(
            &mut self.state,
            "engine PostScriptLoad",
            b"PostScriptLoad()",
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// The build's counters.
    pub fn stats(&self) -> BuildStats {
        self.main.borrow().stats.clone()
    }

    /// Every class no table knows, sorted.
    pub fn unknown_classes(&self) -> Vec<String> {
        self.main.borrow().stats.unknown.keys().cloned().collect()
    }

    /// The classes the build stubbed as no-ops, sorted (`SF2-SCRIPT-COVERAGE`).
    pub fn stubbed_classes(&self) -> Vec<String> {
        self.main.borrow().stubbed.iter().cloned().collect()
    }

    /// Everything `print` wrote so far.
    pub fn take_output(&mut self) -> String {
        String::from_utf8_lossy(&self.state.take_output()).into_owned()
    }
}

/// A Lua failure with the script frames it escaped through, so a corpus report names the file
/// and line instead of only the message.
fn error_text(e: sf_lua::LuaError) -> String {
    let mut out = e.to_string();
    for frame in &e.frames {
        out.push_str("\n    at ");
        out.push_str(&frame.describe());
    }
    out
}

/// A float as a Lua literal: finite values print shortest-round-trip, anything else 0.
fn lua_number(value: f32) -> String {
    if value.is_finite() {
        format!("{value}")
    } else {
        "0".to_string()
    }
}

/// A script string in single quotes: the paths use forward slashes, as `GdsBase.lua` expects
/// (`\` is rewritten to `/` before the engine builds the chunk, `SF2-SCRIPT-BOOT`).
pub fn lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '\\' => out.push('/'),
            '\'' => out.push_str("\\'"),
            _ => out.push(c),
        }
    }
    out
}

/// The engine globals the build touches that are not GDS's own Lua functions.
///
/// `MessageBox` is the engine's message box: GDS calls it when a script's data is wrong (an
/// unknown hero tag in a cutscene list, a missing text index), and a host must answer it
/// rather than fail. The answer is nothing.
fn install_engine_globals(st: &mut State) {
    st.set_global(
        "MessageBox",
        Value::Function(Rc::new(Generic {
            name: Rc::from("MessageBox"),
        })),
    );
}

/// An engine function this host answers with a deterministic zero and no side effect. The
/// call is counted by the caller's own counters where it matters (`ScriptMain` methods) and is
/// otherwise a no-op: GDS only calls these for reporting or diagnostics.
struct Generic {
    name: Rc<str>,
}

impl LuaFn for Generic {
    fn call(&self, st: &mut State, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        let mut line = format!("{}(", self.name);
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                line.push_str(", ");
            }
            line.push_str(&sf_lua::value::short_describe(a));
        }
        line.push_str(")\n");
        st.write_output(&line);
        Ok(vec![Value::Number(0.0)])
    }

    fn raw_values(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("engine {}", self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_path_reaches_lua_with_forward_slashes() {
        // SF2-SCRIPT-BOOT: "\ is rewritten to / before the chunk is built".
        assert_eq!(
            lua_string("base\\map\\campaign\\p300_westguard\\script\\_p300_westguard.lua"),
            "base/map/campaign/p300_westguard/script/_p300_westguard.lua"
        );
    }

    #[test]
    fn a_non_finite_coordinate_cannot_break_the_chunk() {
        // A record's floats reach `DoScript` as literals; NaN/inf are not Lua numbers.
        assert_eq!(lua_number(0.5), "0.5");
        assert_eq!(lua_number(-12.0), "-12");
        assert_eq!(lua_number(f32::NAN), "0");
        assert_eq!(lua_number(f32::INFINITY), "0");
    }

    #[test]
    fn a_quote_in_a_path_cannot_end_the_chunk() {
        assert_eq!(lua_string("a'b"), "a\\'b");
    }
}
