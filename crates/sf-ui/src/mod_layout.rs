// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's UI layout (M-E8, ours): where a screen's controls sit and which game action each runs.
//!
//! A mod holds one JSON per screen, `ui/layout/<screen>.json` (the HUD's is `hud.json`). It lists
//! **only the controls that change**, each by its stable name (the name the widget carries in
//! its [`Screen`]; the HUD's are `Options`, `Avatar`, `Monument`, `Formation`, `Inventory`):
//!
//! ```json
//! {
//!   "format": 1,
//!   "controls": {
//!     "Inventory": { "x": 620, "y": 12, "w": 40, "h": 40 },
//!     "Monument":  { "command": "inventory" }
//!   }
//! }
//! ```
//!
//! Every field of a control is optional: a control that gives only `x` and `y` keeps its size and
//! its action. `command` comes from the **closed list** [`Command::ALL`] - the game's own actions;
//! there are no scripts and no free text. A name the screen has no control for, an unknown
//! command or a number out of range is skipped and named in the [`ApplyReport`]; it never
//! stops the screen from building. A mod without a layout file changes nothing: [`ModLayout`]
//! is only built when the file exists, and applying an empty layout touches no widget.
//!
//! The reader never panics on input (a mod is untrusted data): the document is parsed to a
//! value tree and every field is checked by hand.

use crate::widget::Screen;
use sf_render::hud::Rect;

/// The folder a mod keeps its layouts in.
pub const LAYOUT_DIR: &str = "ui/layout";

/// The largest coordinate or size a layout may give (the canvas is 1024 x 768; a control may sit
/// partly off it, but not absurdly far).
pub const LIMIT: i64 = 4096;

/// The path of `screen`'s layout in a mod tree.
pub fn layout_path(screen: &str) -> String {
    format!("{LAYOUT_DIR}/{screen}.json")
}

/// A game action a mod may bind a button to. A closed list: nothing outside it can be named.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// Open the in-game menu.
    Options,
    /// The monument button.
    Monument,
    /// The formation button.
    Formation,
    /// Open or close the inventory.
    Inventory,
    /// Select (and centre on) the main character.
    Avatar,
}

impl Command {
    /// Every command, in the order the editor lists them.
    pub const ALL: [Command; 5] = [
        Command::Options,
        Command::Monument,
        Command::Formation,
        Command::Inventory,
        Command::Avatar,
    ];

    /// The name a layout file uses.
    pub fn name(self) -> &'static str {
        match self {
            Command::Options => "options",
            Command::Monument => "monument",
            Command::Formation => "formation",
            Command::Inventory => "inventory",
            Command::Avatar => "avatar",
        }
    }

    /// The command called `name`.
    pub fn from_name(name: &str) -> Option<Command> {
        Command::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// What one control changes. `None` fields stay as the game built them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControlLayout {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub w: Option<u32>,
    pub h: Option<u32>,
    pub command: Option<Command>,
}

/// A parsed layout file: the controls it changes, by name, in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModLayout {
    pub controls: Vec<(String, ControlLayout)>,
    /// Things the parse skipped, as lines for the log.
    pub skipped: Vec<String>,
}

/// Why a layout file could not be read at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutError {
    NotJson(String),
    NotAnObject,
    /// `format` is present and is not 1.
    Format(i64),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayoutError::NotJson(why) => write!(f, "not JSON: {why}"),
            LayoutError::NotAnObject => write!(f, "the document is not an object"),
            LayoutError::Format(n) => write!(f, "layout format {n} is not supported (1)"),
        }
    }
}

/// What applying a layout did to a screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// Controls whose rectangle changed.
    pub moved: Vec<String>,
    /// Controls whose action changed.
    pub rebound: Vec<String>,
    /// Layout entries with no control of that name on the screen.
    pub unknown: Vec<String>,
    /// Layout entries the screen refuses (their picture is not a widget of the screen).
    pub refused: Vec<String>,
}

impl ApplyReport {
    /// Whether the layout changed nothing.
    pub fn is_empty(&self) -> bool {
        self.moved.is_empty() && self.rebound.is_empty()
    }
}

fn coordinate(value: &serde_json::Value, min: i64) -> Result<i64, String> {
    let n = value
        .as_i64()
        .ok_or_else(|| "not a whole number".to_string())?;
    if n < min || n > LIMIT {
        return Err(format!("{n} is outside {min}..={LIMIT}"));
    }
    Ok(n)
}

impl ModLayout {
    /// Parse a layout file. Bad entries are skipped and listed in [`ModLayout::skipped`].
    pub fn parse(bytes: &[u8]) -> Result<ModLayout, LayoutError> {
        let doc: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| LayoutError::NotJson(e.to_string()))?;
        let root = doc.as_object().ok_or(LayoutError::NotAnObject)?;
        if let Some(format) = root.get("format") {
            let n = format.as_i64().unwrap_or(-1);
            if n != 1 {
                return Err(LayoutError::Format(n));
            }
        }
        let mut layout = ModLayout::default();
        let Some(controls) = root.get("controls").and_then(|c| c.as_object()) else {
            layout.skipped.push("no \"controls\" object".to_string());
            return Ok(layout);
        };
        for (name, entry) in controls {
            let Some(fields) = entry.as_object() else {
                layout.skipped.push(format!("{name}: not an object"));
                continue;
            };
            let mut control = ControlLayout::default();
            let mut ok = true;
            for (key, value) in fields {
                let result = match key.as_str() {
                    "x" => coordinate(value, -LIMIT).map(|n| control.x = Some(n as i32)),
                    "y" => coordinate(value, -LIMIT).map(|n| control.y = Some(n as i32)),
                    "w" => coordinate(value, 1).map(|n| control.w = Some(n as u32)),
                    "h" => coordinate(value, 1).map(|n| control.h = Some(n as u32)),
                    "command" => match value.as_str().and_then(Command::from_name) {
                        Some(c) => {
                            control.command = Some(c);
                            Ok(())
                        }
                        None => Err("not a command of the closed list".to_string()),
                    },
                    other => Err(format!("unknown field \"{other}\"")),
                };
                if let Err(why) = result {
                    layout.skipped.push(format!("{name}.{key}: {why}"));
                    ok = false;
                }
            }
            // A control with a bad field is dropped whole: half a rectangle is worse than none.
            if ok && control != ControlLayout::default() {
                layout.controls.push((name.clone(), control));
            }
        }
        Ok(layout)
    }

    /// Whether the layout changes nothing.
    pub fn is_empty(&self) -> bool {
        self.controls.is_empty()
    }

    /// The file's text (what the editor writes): `format`, then the controls that change.
    pub fn to_json(&self) -> String {
        let mut controls = serde_json::Map::new();
        for (name, c) in &self.controls {
            let mut fields = serde_json::Map::new();
            if let Some(v) = c.x {
                fields.insert("x".into(), v.into());
            }
            if let Some(v) = c.y {
                fields.insert("y".into(), v.into());
            }
            if let Some(v) = c.w {
                fields.insert("w".into(), v.into());
            }
            if let Some(v) = c.h {
                fields.insert("h".into(), v.into());
            }
            if let Some(v) = c.command {
                fields.insert("command".into(), v.name().into());
            }
            controls.insert(name.clone(), serde_json::Value::Object(fields));
        }
        let mut root = serde_json::Map::new();
        root.insert("format".into(), 1.into());
        root.insert("controls".into(), serde_json::Value::Object(controls));
        serde_json::to_string_pretty(&serde_json::Value::Object(root)).unwrap_or_default()
    }

    /// Apply the layout to `screen`. Any widget may move or resize (by name); `action_of` turns a
    /// [`Command`] into the screen's own action type for a button (a screen that cannot run a
    /// command returns `None`, and the button keeps its action). Names in `fixed` are refused:
    /// their picture is drawn outside the widget tree, so a layout cannot move it.
    pub fn apply<A: Copy>(
        &self,
        screen: &mut Screen<A>,
        action_of: impl Fn(Command) -> Option<A>,
        fixed: &[&str],
    ) -> ApplyReport {
        let mut report = ApplyReport::default();
        for (name, control) in &self.controls {
            if fixed.iter().any(|f| *f == name || name.starts_with(f)) {
                report.refused.push(name.clone());
                continue;
            }
            let Some(rect) = screen.rect_mut(name) else {
                report.unknown.push(name.clone());
                continue;
            };
            let old = *rect;
            let new = Rect::new(
                control.x.unwrap_or(old.x),
                control.y.unwrap_or(old.y),
                control.w.unwrap_or(old.w),
                control.h.unwrap_or(old.h),
            );
            if new != old {
                *rect = new;
                report.moved.push(name.clone());
            }
            if let (Some(button), Some(action)) = (
                screen.button_mut(name),
                control.command.and_then(&action_of),
            ) {
                button.action = action;
                report.rebound.push(name.clone());
            }
        }
        report
    }

    /// [`ModLayout::apply`] for a widget tree (UI-TREE-02): a control is addressed by its name
    /// path below the root (`grid.row.3`; a flat screen's names are its paths), and a nested
    /// node's `x`/`y` are relative to its parent, so a moved panel takes its subtree along.
    pub fn apply_tree<A: Copy>(
        &self,
        tree: &mut crate::tree::Tree<A>,
        action_of: impl Fn(Command) -> Option<A>,
        fixed: &[&str],
    ) -> ApplyReport {
        let mut report = ApplyReport::default();
        for (name, control) in &self.controls {
            if fixed.iter().any(|f| *f == name || name.starts_with(f)) {
                report.refused.push(name.clone());
                continue;
            }
            let Some(id) = tree.id(name).filter(|id| *id != tree.root()) else {
                report.unknown.push(name.clone());
                continue;
            };
            let Some(old) = tree.node(id).map(|n| n.rect()) else {
                report.unknown.push(name.clone());
                continue;
            };
            let new = Rect::new(
                control.x.unwrap_or(old.x),
                control.y.unwrap_or(old.y),
                control.w.unwrap_or(old.w),
                control.h.unwrap_or(old.h),
            );
            if tree.set_rect(id, new) {
                report.moved.push(name.clone());
            }
            let is_button = tree
                .node(id)
                .is_some_and(|n| matches!(n.kind(), crate::tree::Kind::Button { .. }));
            if let (true, Some(action)) = (is_button, control.command.and_then(&action_of)) {
                tree.set_action(id, Some(action));
                report.rebound.push(name.clone());
            }
        }
        report
    }
}

/// [`apply_registered`] for a widget tree: the registered layout of the tree's screen name.
pub fn apply_registered_tree<A: Copy>(tree: &mut crate::tree::Tree<A>) -> ApplyReport {
    let Some(layout) = stem_of(tree.name()).and_then(registered) else {
        return ApplyReport::default();
    };
    let report = layout.apply_tree(tree, |_| None, &[]);
    for name in &report.unknown {
        eprintln!(
            "spellforce: mod ui layout {}: no control '{name}'",
            tree.name()
        );
    }
    report
}

// ---- the process-wide registry: one route from the mod set to every screen ----

/// The layout file of each screen the game wires: (screen name, file stem, title).
pub const SCREENS: [(&str, &str, &str); 5] = [
    ("HudTop", "hud", "HUD"),
    ("UiStartMenu", "main-menu", "Main menu"),
    ("UiCustomCampaigns", "custom-campaigns", "Custom campaigns"),
    ("UiStatistics", "statistics", "Statistics"),
    ("UiMods", "mods", "Mods page"),
];

/// The file stem of a screen's layout (`HudTop` and `HudBottom` share `hud`).
pub fn stem_of(screen_name: &str) -> Option<&'static str> {
    if screen_name == "HudBottom" {
        return Some("hud");
    }
    SCREENS
        .iter()
        .find(|(n, _, _)| *n == screen_name)
        .map(|(_, stem, _)| *stem)
}

type Registry = std::sync::RwLock<std::collections::BTreeMap<String, std::sync::Arc<ModLayout>>>;

fn registry() -> &'static Registry {
    static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// Replace the registered layouts (the app fills it from the mod set whenever it opens the UI's
/// asset source; an empty list clears it). Returns the log lines for skipped entries.
pub fn register_all(read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut map = std::collections::BTreeMap::new();
    for (_, stem, _) in SCREENS {
        let Some(bytes) = read(&layout_path(stem)) else {
            continue;
        };
        match ModLayout::parse(&bytes) {
            Ok(layout) => {
                for s in &layout.skipped {
                    lines.push(format!("{stem}: skipped {s}"));
                }
                if !layout.is_empty() {
                    map.insert(stem.to_string(), std::sync::Arc::new(layout));
                }
            }
            Err(e) => lines.push(format!("{stem}: {e}")),
        }
    }
    if let Ok(mut guard) = registry().write() {
        *guard = map;
    }
    lines
}

/// The registered layout of a screen's file stem.
pub fn registered(stem: &str) -> Option<std::sync::Arc<ModLayout>> {
    registry().read().ok()?.get(stem).cloned()
}

/// Apply the registered layout (if any) to a screen built by a menu: moves and resizes by name.
/// Commands are not rebound on these screens (their actions are the menu's own). Called at the
/// end of each wired builder; with no layout registered it changes nothing.
pub fn apply_registered<A: Copy>(screen: &mut Screen<A>) -> ApplyReport {
    let Some(layout) = stem_of(screen.name()).and_then(registered) else {
        return ApplyReport::default();
    };
    let report = layout.apply(screen, |_| None, &[]);
    for name in &report.unknown {
        eprintln!(
            "spellforce: mod ui layout {}: no control '{name}'",
            screen.name()
        );
    }
    report
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin::Skin;
    use crate::widget::{Button, ButtonSkins, Widget};
    use std::sync::Arc;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Act {
        Menu,
        Bag,
        Other(Command),
    }

    fn screen() -> Screen<Act> {
        let skins = Arc::new(ButtonSkins {
            normal: Skin::default(),
            hover: None,
            pressed: Skin::default(),
            disabled: Skin::default(),
        });
        let mut s = Screen::new("Test");
        for (i, (name, act)) in [("Options", Act::Menu), ("Inventory", Act::Bag)]
            .into_iter()
            .enumerate()
        {
            s.push(Widget::Button(Button {
                name: name.to_string(),
                rect: Rect::new(10 * i as i32, 5, 30, 20),
                skins: Arc::clone(&skins),
                caption: String::new(),
                font: 0,
                colour: [255; 3],
                action: act,
                tag: i as u32,
                enabled: true,
                hint: None,
            }));
        }
        s
    }

    fn rect_of(s: &Screen<Act>, i: usize) -> Rect {
        s.button_rect(i).unwrap()
    }

    #[test]
    fn moves_and_rebinds_only_what_is_listed() {
        let layout = ModLayout::parse(
            br#"{"format":1,"controls":{
                "Inventory":{"x":300,"y":40,"command":"options"},
                "Nowhere":{"x":1}}}"#,
        )
        .unwrap();
        let mut s = screen();
        let before = rect_of(&s, 0);
        let report = layout.apply(&mut s, |c| Some(Act::Other(c)), &[]);
        assert_eq!(rect_of(&s, 0), before, "an unlisted control is untouched");
        let r = rect_of(&s, 1);
        assert_eq!((r.x, r.y, r.w, r.h), (300, 40, 30, 20), "size is kept");
        assert_eq!(report.moved, ["Inventory"]);
        assert_eq!(report.rebound, ["Inventory"]);
        assert_eq!(report.unknown, ["Nowhere"]);
        assert_eq!(
            s.buttons().nth(1).unwrap().action,
            Act::Other(Command::Options)
        );
    }

    #[test]
    fn no_layout_changes_nothing() {
        let layout = ModLayout::parse(br#"{"controls":{}}"#).unwrap();
        assert!(layout.is_empty());
        let mut s = screen();
        let report = layout.apply(&mut s, |c| Some(Act::Other(c)), &[]);
        assert!(report.is_empty());
        assert_eq!(rect_of(&s, 1), Rect::new(10, 5, 30, 20));
    }

    #[test]
    fn bad_input_is_skipped_not_fatal() {
        let layout = ModLayout::parse(
            br#"{"controls":{
                "Options":{"command":"format_disk"},
                "Inventory":{"x":99999},
                "Monument":{"x":1,"y":2,"bogus":3},
                "Formation":{"w":0},
                "Avatar":5,
                "Ok":{"x":7}}}"#,
        )
        .unwrap();
        assert_eq!(layout.controls.len(), 1);
        assert_eq!(layout.controls[0].0, "Ok");
        assert_eq!(layout.skipped.len(), 5);
    }

    #[test]
    fn unreadable_files_are_errors() {
        assert!(matches!(
            ModLayout::parse(b"not json"),
            Err(LayoutError::NotJson(_))
        ));
        assert_eq!(ModLayout::parse(b"[1]"), Err(LayoutError::NotAnObject));
        assert_eq!(
            ModLayout::parse(br#"{"format":2}"#),
            Err(LayoutError::Format(2))
        );
    }

    #[test]
    fn written_layout_reads_back_equal() {
        let layout = ModLayout::parse(
            br#"{"controls":{"Options":{"x":-5,"y":6,"w":7,"h":8,"command":"avatar"}}}"#,
        )
        .unwrap();
        assert_eq!(
            ModLayout::parse(layout.to_json().as_bytes()).unwrap(),
            layout
        );
    }

    #[test]
    fn command_names_round_trip() {
        for c in Command::ALL {
            assert_eq!(Command::from_name(c.name()), Some(c));
        }
        assert_eq!(layout_path("hud"), "ui/layout/hud.json");
    }
}
