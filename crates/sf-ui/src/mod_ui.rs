// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's whole UI (ours): screens of elements, anchored and scaled to the window.
//!
//! The existing mod layout ([`crate::mod_layout`]) only moves controls the game already has.
//! This document authors a UI: a mod ships `ui/screens.json`, and each screen lists the elements
//! it draws over (or instead of) the game's own screen:
//!
//! ```json
//! {
//!   "format": 1,
//!   "screens": {
//!     "hud": {
//!       "title": "HUD",
//!       "base": "hud",
//!       "elements": [
//!         { "name": "bottom-bar", "kind": "panel", "anchor": "bottom-center",
//!           "x": 0, "y": 0, "w": 1280, "h": 108, "art": "ui_bgr_hud_bottom" },
//!         { "name": "pause", "kind": "button", "anchor": "top-right",
//!           "x": 0, "y": 0, "w": 120, "h": 30, "text": "Pause + objectives",
//!           "script": "ui.pause" }
//!       ]
//!     }
//!   }
//! }
//! ```
//!
//! # Rules
//!
//! * **A bounded, hand-checked reader.** A mod is untrusted data: at most [`MAX_SCREENS`]
//!   screens, [`MAX_ELEMENTS`] elements a screen (children counted), [`MAX_DEPTH`] levels of
//!   children, bounded strings and coordinates. A file over a bound or with a malformed entry is
//!   refused with the field named, never truncated silently; a bad element is skipped and listed
//!   in [`ModUi::skipped`], and never stops the screen from building. The reader never panics.
//! * **Unknown fields are kept.** Every key the format does not know is kept on its element (or
//!   screen, or the root) as it was read, and [`ModUi::to_json`] writes it back: a document
//!   written by a newer editor survives a round trip through an older one.
//! * **The game's shapes, not the canvas's stretch.** An element sits in a screen measured in
//!   *design units* (`uimock135`): one unit is `1.5` pixels at 1080p and `2.0` at 1440p/4K, the
//!   player's multiplier scales it, and an element anchors to an edge, a corner or the centre, so
//!   a wider window shows more world instead of a bigger frame. `"scale": "fixed"` keeps the old
//!   1024x768 canvas mapping for a screen that wants it.
//! * **Scripts are named, never pasted.** A button or element may name a Lua function of the mod
//!   (`"script": "ui.pause"`); the host registers the runner ([`set_handler_runner`]), and this
//!   crate never runs script itself. The same sandbox and instruction budget as the mod's other
//!   scripts apply at the call site.
//!
//! The app mounts the mod set and calls [`register_all`] once, like the layouts. The document is
//! then compiled to the game's own widget [`Screen`] at the real window resolution
//! ([`compile`]), drawn and hit-tested with the same code every other screen uses.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock, RwLock};

use sf_render::hud::Rect;

use crate::mod_layout::Command;
use crate::skin::{Skin, UiScale};
use crate::text::FontSet;
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// The document's path in a mod tree.
pub const UI_PATH: &str = "ui/screens.json";

/// The most screens one document holds.
pub const MAX_SCREENS: usize = 32;

/// The most elements one screen holds, children counted.
pub const MAX_ELEMENTS: usize = 192;

/// The most levels of children below a screen (`a` -> `b` -> `c` -> `d`).
pub const MAX_DEPTH: usize = 4;

/// The longest text an element may carry.
pub const MAX_TEXT: usize = 512;

/// The longest name, art reference or script name.
pub const MAX_NAME: usize = 128;

/// The most bytes one document may hold (a mod file, read whole).
pub const MAX_BYTES: usize = 1 << 20;

/// The largest coordinate or size, in design units (a 4K window is 3840x2160).
pub const LIMIT: i64 = 8192;

/// The design-unit margin of an anchored element from its screen edge.
pub const MARGIN: i32 = 8;

/// What a screen of the document is drawn over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Base {
    /// The in-game HUD (the document's elements sit on top of it).
    Hud,
    /// A menu screen.
    Menu,
    /// Nothing: the document draws its own backdrop (an editor or a full replacement).
    #[default]
    Empty,
}

impl Base {
    pub fn name(self) -> &'static str {
        match self {
            Base::Hud => "hud",
            Base::Menu => "menu",
            Base::Empty => "empty",
        }
    }

    pub fn from_name(name: &str) -> Option<Base> {
        [Base::Hud, Base::Menu, Base::Empty]
            .into_iter()
            .find(|b| b.name() == name)
    }
}

/// How a screen's coordinates are measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScaleClass {
    /// Design units: about 1.5 pixels at 1080p, 2.0 at 1440p/4K, times the player's multiplier.
    #[default]
    Ui,
    /// The old 1024x768 canvas, stretched per axis to the window.
    Fixed,
}

impl ScaleClass {
    pub fn name(self) -> &'static str {
        match self {
            ScaleClass::Ui => "ui",
            ScaleClass::Fixed => "fixed",
        }
    }

    pub fn from_name(name: &str) -> Option<ScaleClass> {
        [ScaleClass::Ui, ScaleClass::Fixed]
            .into_iter()
            .find(|s| s.name() == name)
    }
}

/// Where an element sits in its screen (or in its parent element).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl Anchor {
    pub const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::TopCenter,
        Anchor::TopRight,
        Anchor::Left,
        Anchor::Center,
        Anchor::Right,
        Anchor::BottomLeft,
        Anchor::BottomCenter,
        Anchor::BottomRight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Anchor::TopLeft => "top-left",
            Anchor::TopCenter => "top-center",
            Anchor::TopRight => "top-right",
            Anchor::Left => "left",
            Anchor::Center => "center",
            Anchor::Right => "right",
            Anchor::BottomLeft => "bottom-left",
            Anchor::BottomCenter => "bottom-center",
            Anchor::BottomRight => "bottom-right",
        }
    }

    pub fn from_name(name: &str) -> Option<Anchor> {
        Anchor::ALL.into_iter().find(|a| a.name() == name)
    }

    /// -1 (left/top), 0 (centre) or 1 (right/bottom).
    fn across(self) -> i32 {
        match self {
            Anchor::TopLeft | Anchor::Left | Anchor::BottomLeft => -1,
            Anchor::TopCenter | Anchor::Center | Anchor::BottomCenter => 0,
            Anchor::TopRight | Anchor::Right | Anchor::BottomRight => 1,
        }
    }

    fn down(self) -> i32 {
        match self {
            Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => -1,
            Anchor::Left | Anchor::Center | Anchor::Right => 0,
            Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => 1,
        }
    }
}

/// What an element is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A framed background.
    Panel,
    /// A clickable button.
    Button,
    /// A caption.
    Label,
    /// A picture.
    Image,
    /// A value bar (track and fill).
    Bar,
    /// A framed list of text lines.
    List,
    /// The minimap's frame.
    Minimap,
    /// A portrait's frame.
    Portrait,
    /// The action grid's frame (its cells are child buttons).
    ActionGrid,
    /// A mod's own element: drawn as a frame with its text, clickable when it names a script.
    Custom,
    /// The day/night dial (ours, `UI-MOD-19`): the original HUD's sun-and-moon sky strip
    /// (`ui_oth_clock_sunmoon`), scrolled so the time of day is its centre. Drawn by the host.
    Dial,
}

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Panel,
        Kind::Button,
        Kind::Label,
        Kind::Image,
        Kind::Bar,
        Kind::List,
        Kind::Minimap,
        Kind::Portrait,
        Kind::ActionGrid,
        Kind::Custom,
        Kind::Dial,
    ];

    /// Whether the host draws this kind's content itself (its rectangle is listed in
    /// [`Compiled::specials`]); its children draw over that content ([`Compiled::overlay`]).
    pub fn host_drawn(self) -> bool {
        matches!(
            self,
            Kind::Minimap | Kind::Portrait | Kind::ActionGrid | Kind::Dial
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Panel => "panel",
            Kind::Button => "button",
            Kind::Label => "label",
            Kind::Image => "image",
            Kind::Bar => "bar",
            Kind::List => "list",
            Kind::Minimap => "minimap",
            Kind::Portrait => "portrait",
            Kind::ActionGrid => "action-grid",
            Kind::Custom => "custom",
            Kind::Dial => "dial",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The HUD and menu actions a document may name beside [`Command`] (ours, `UI-MOD-17`): the
/// combined UI's control-group tabs, its Idle/Army buttons and the main menu's buttons. A closed
/// list like [`Command::ALL`]; the document names one, it never carries code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiAction {
    /// Recall control group `n` (0-based; the engine keeps six, `ctrlgroups::SLOTS`), as its
    /// digit key does.
    Group(u8),
    /// Select the next idle worker (the first race on the worker row that has one).
    IdleWorker,
    /// Select the player's army: every live own unit that is not a worker, hero or avatar.
    Army,
    /// A quick command of the selection (`UI-MOD-20`): the command strip's own tools and
    /// switches (`crate::cmdstrip::CommandMode`: Move, Attack, Patrol, Hold, the follower role).
    Mode(crate::cmdstrip::CommandMode),
    /// Stop the selection where it stands (the original's `C` key, `SelectionStop`).
    Stop,
    /// Open or close the global build menu, a floating panel of its own (`UI-01-52`).
    BuildMenu,
    /// A main-menu button (`crate::main_menu::MenuAction`).
    Menu(crate::main_menu::MenuAction),
}

/// How many control groups a `group.N` action may name (the engine's six).
pub const GROUPS: u8 = 6;

impl UiAction {
    /// Every action, in the editor's order.
    pub fn all() -> Vec<UiAction> {
        use crate::main_menu::{Campaign, MenuAction};
        let mut all: Vec<UiAction> = (0..GROUPS).map(UiAction::Group).collect();
        all.extend([UiAction::IdleWorker, UiAction::Army]);
        all.extend(crate::cmdstrip::CommandMode::ALL.map(UiAction::Mode));
        all.extend([
            UiAction::Stop,
            UiAction::BuildMenu,
            UiAction::Menu(MenuAction::Quickload),
            UiAction::Menu(MenuAction::StartCampaign(Campaign::OrderOfDawn)),
            UiAction::Menu(MenuAction::StartCampaign(Campaign::BreathOfWinter)),
            UiAction::Menu(MenuAction::StartCampaign(Campaign::ShadowOfThePhoenix)),
            UiAction::Menu(MenuAction::FreeGame),
            UiAction::Menu(MenuAction::CustomCampaigns),
            UiAction::Menu(MenuAction::Options),
            UiAction::Menu(MenuAction::Credits),
            UiAction::Menu(MenuAction::Quit),
        ]);
        all
    }

    pub fn name(self) -> String {
        use crate::main_menu::{Campaign, MenuAction};
        match self {
            UiAction::Group(n) => format!("group.{}", u32::from(n) + 1),
            UiAction::IdleWorker => "idle-worker".to_string(),
            UiAction::Army => "army".to_string(),
            UiAction::Mode(mode) => {
                use crate::cmdstrip::CommandMode;
                match mode {
                    CommandMode::Move => "mode.move",
                    CommandMode::Attack => "mode.attack",
                    CommandMode::Patrol => "mode.patrol",
                    CommandMode::Hold => "mode.hold",
                    CommandMode::Role => "mode.role",
                }
                .to_string()
            }
            UiAction::Stop => "stop".to_string(),
            UiAction::BuildMenu => "build-menu".to_string(),
            UiAction::Menu(action) => match action {
                MenuAction::Quickload => "menu.continue",
                MenuAction::StartCampaign(Campaign::OrderOfDawn) => "menu.campaign-1",
                MenuAction::StartCampaign(Campaign::BreathOfWinter) => "menu.campaign-2",
                MenuAction::StartCampaign(Campaign::ShadowOfThePhoenix) => "menu.campaign-3",
                MenuAction::FreeGame => "menu.freegame",
                MenuAction::CustomCampaigns => "menu.custom",
                MenuAction::Options => "menu.settings",
                MenuAction::Credits => "menu.credits",
                MenuAction::Quit => "menu.exit",
            }
            .to_string(),
        }
    }

    pub fn from_name(name: &str) -> Option<UiAction> {
        UiAction::all().into_iter().find(|a| a.name() == name)
    }
}

/// One element of a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub name: String,
    pub kind: Kind,
    pub anchor: Anchor,
    /// Position from the anchor and size, in the screen's units.
    pub rect: [i32; 4],
    /// The button's caption, the label's text, the list's lines (one per `\n`), the custom
    /// element's text.
    pub text: Option<String>,
    /// The engine's font face index (4..=9).
    pub font: Option<u8>,
    /// The text colour of a label; every other kind's fill.
    pub colour: Option<[u8; 4]>,
    /// The text colour of any kind (ours, `UI-MOD-18`): a button's caption, a panel's text. A
    /// label's `ink` wins over its `colour`.
    pub ink: Option<[u8; 4]>,
    /// A UI art name (`ui_btn_standardgold_default`), resolved by the host.
    pub art: Option<String>,
    /// The hover text.
    pub tooltip: Option<String>,
    /// A built-in game action.
    pub action: Option<Command>,
    /// A HUD or menu action of [`UiAction`]'s closed list (written as `action` too).
    pub ui_action: Option<UiAction>,
    /// A closed frame line drawn inside the rectangle (ours, `UI-MOD-18`): the colour of a
    /// clean border that always meets at its corners. An element with a border and no `art`
    /// draws no host skin.
    pub border: Option<[u8; 4]>,
    /// The border's width in design units (1..=16; 1 when unset).
    pub border_width: Option<u32>,
    /// The inner margin in design units its children (and its own text) keep from its edges.
    pub padding: Option<u32>,
    /// A bar's filled part as a plain colour (its track is `colour`), instead of the host's
    /// bar skins.
    pub fill: Option<[u8; 4]>,
    /// This element (and its children) measured in another scale class than its screen's:
    /// `fixed` puts a menu button exactly over the original's canvas slot.
    pub scale: Option<ScaleClass>,
    /// Wrap the text on spaces to the element's width (more lines down the rectangle).
    pub wrap: bool,
    /// Shrink the element to its shown children (`UI-MOD-24`): its size is an upper bound, and it
    /// ends at the last child that is not hidden plus its padding, still held by its anchor.
    pub fit: bool,
    /// A Lua function of the mod (`ui.pause`).
    pub script: Option<String>,
    /// The live value this element shows (`resource.0`, `selection.name`): the host fills it
    /// each frame ([`Bindings`]); what it gives wins over the document's own text, value, art
    /// and action.
    pub source: Option<String>,
    /// Draw the picture as a nine-slice with this corner inset (the skin's own pixels): the
    /// corners keep their size, the edges stretch along one axis.
    pub inset: Option<u32>,
    /// The bar's value, 0..=100.
    pub value: Option<u32>,
    /// Shown or not (a hidden element is neither drawn nor hit).
    pub visible: bool,
    /// Only when the window is at least this many design units wide (0: always).
    pub min_width: u32,
    /// Only when the window is at most this many design units wide (0: always).
    pub max_width: u32,
    /// Children, placed inside this element's rectangle.
    pub children: Vec<Element>,
    /// Every key of the file this format does not know, kept as read.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Element {
    /// An empty panel called `name`, the editor's starting element.
    pub fn new(name: impl Into<String>, kind: Kind) -> Element {
        Element {
            name: name.into(),
            kind,
            anchor: Anchor::TopLeft,
            rect: [0, 0, 100, 40],
            text: None,
            font: None,
            colour: None,
            ink: None,
            art: None,
            tooltip: None,
            action: None,
            ui_action: None,
            border: None,
            border_width: None,
            padding: None,
            fill: None,
            scale: None,
            wrap: false,
            fit: false,
            script: None,
            source: None,
            inset: None,
            value: None,
            visible: true,
            min_width: 0,
            max_width: 0,
            children: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }

    /// Whether it shows at a window `width` design units wide.
    pub fn fits_at(&self, width: u32) -> bool {
        (self.min_width == 0 || width >= self.min_width)
            && (self.max_width == 0 || width <= self.max_width)
    }
}

/// One screen of the document.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenDoc {
    /// The file stem (`hud`).
    pub key: String,
    pub title: String,
    pub base: Base,
    pub scale: ScaleClass,
    /// The game's screens this document draws **instead of** (its own key by default for
    /// `base: hud`): their picture and hit tests are skipped, not overlaid.
    pub replaces: Vec<String>,
    pub elements: Vec<Element>,
    /// Every key of the screen object this format does not know, kept as read.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A whole mod UI document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModUi {
    /// The screens, in name order (the JSON object is read into a sorted map).
    pub screens: Vec<ScreenDoc>,
    /// What the parse skipped, as lines for the log.
    pub skipped: Vec<String>,
    /// Every root key this format does not know, kept as read.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Why a document could not be read at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiError {
    TooLarge(usize),
    NotJson(String),
    NotAnObject,
    /// `format` is present and is not 1.
    Format(i64),
}

impl std::fmt::Display for UiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UiError::TooLarge(bytes) => write!(
                f,
                "the document is {bytes} bytes; at most {MAX_BYTES} are read"
            ),
            UiError::NotJson(why) => write!(f, "not JSON: {why}"),
            UiError::NotAnObject => write!(f, "the document is not an object"),
            UiError::Format(n) => write!(f, "ui format {n} is not supported (1)"),
        }
    }
}

// ---- reading ----

fn bounded_text(value: &serde_json::Value, what: &str, max: usize) -> Result<String, String> {
    let text = value
        .as_str()
        .ok_or_else(|| format!("{what} is not a string"))?;
    let text = text.trim();
    if text.chars().count() > max {
        return Err(format!("{what} is longer than {max} characters"));
    }
    Ok(text.to_string())
}

fn number(value: &serde_json::Value, min: i64, max: i64, what: &str) -> Result<i64, String> {
    let n = value
        .as_i64()
        .ok_or_else(|| format!("{what} is not a whole number"))?;
    if n < min || n > max {
        return Err(format!("{what} is {n}, outside {min}..={max}"));
    }
    Ok(n)
}

/// `#rrggbb` or `#rrggbbaa`.
fn colour(value: &serde_json::Value) -> Result<[u8; 4], String> {
    let text = value
        .as_str()
        .ok_or_else(|| "a colour is not a string".to_string())?;
    let hex = text.strip_prefix('#').unwrap_or(text);
    let bad = || format!("'{text}' is not #rrggbb or #rrggbbaa");
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let byte = |at: usize| -> u8 {
        hex.get(at..at + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .unwrap_or(0)
    };
    Ok([
        byte(0),
        byte(2),
        byte(4),
        if hex.len() == 8 { byte(6) } else { 255 },
    ])
}

struct ElementReader {
    /// The elements made so far on this screen (the bound).
    count: usize,
    /// The names taken on this screen.
    names: BTreeSet<String>,
    skipped: Vec<String>,
}

impl ElementReader {
    fn new() -> ElementReader {
        ElementReader {
            count: 0,
            names: BTreeSet::new(),
            skipped: Vec::new(),
        }
    }

    /// Read one element; `bad` drops it whole (with its children), like a bad layout control.
    fn read(&mut self, value: &serde_json::Value, depth: usize) -> Option<Element> {
        if self.count >= MAX_ELEMENTS {
            if self.count == MAX_ELEMENTS {
                self.skipped.push(format!(
                    "more than {MAX_ELEMENTS} elements: the rest is dropped"
                ));
                self.count += 1;
            }
            return None;
        }
        if depth > MAX_DEPTH {
            self.skipped.push(format!(
                "children deeper than {MAX_DEPTH} levels are dropped"
            ));
            return None;
        }
        let object = match value.as_object() {
            Some(object) => object,
            None => {
                self.skipped.push("an element is not an object".to_string());
                return None;
            }
        };
        let mut bad: Option<String> = None;
        let mut note = |why: String| {
            if bad.is_none() {
                bad = Some(why);
            }
        };
        let name = match object.get("name") {
            Some(value) => match bounded_text(value, "name", MAX_NAME) {
                Ok(name) if !name.is_empty() => name,
                Ok(_) => {
                    note("an element has an empty name".to_string());
                    String::new()
                }
                Err(why) => {
                    note(why);
                    String::new()
                }
            },
            None => {
                note("an element has no name".to_string());
                String::new()
            }
        };
        if !name.is_empty() && !self.names.insert(name.clone()) {
            note(format!("'{name}' is named twice"));
        }
        let kind = match object
            .get("kind")
            .and_then(|v| v.as_str())
            .and_then(Kind::from_name)
        {
            Some(kind) => kind,
            None => {
                note("kind is missing or not one of the element kinds".to_string());
                Kind::Panel
            }
        };
        let mut element = Element::new(name.clone(), kind);
        for (key, value) in object {
            let result: Result<(), String> = match key.as_str() {
                "name" | "kind" => Ok(()),
                "anchor" => {
                    let anchor = value.as_str().and_then(Anchor::from_name);
                    match anchor {
                        Some(anchor) => {
                            element.anchor = anchor;
                            Ok(())
                        }
                        None => Err("not an anchor name".to_string()),
                    }
                }
                "x" => number(value, -LIMIT, LIMIT, "x").map(|n| element.rect[0] = n as i32),
                "y" => number(value, -LIMIT, LIMIT, "y").map(|n| element.rect[1] = n as i32),
                "w" => number(value, 1, LIMIT, "w").map(|n| element.rect[2] = n as i32),
                "h" => number(value, 1, LIMIT, "h").map(|n| element.rect[3] = n as i32),
                "text" => bounded_text(value, "text", MAX_TEXT).map(|t| element.text = Some(t)),
                "font" => number(value, 4, 9, "font").map(|n| element.font = Some(n as u8)),
                "colour" | "color" => colour(value).map(|c| element.colour = Some(c)),
                "ink" => colour(value).map(|c| element.ink = Some(c)),
                "art" => bounded_text(value, "art", MAX_NAME).map(|a| element.art = Some(a)),
                "tooltip" => {
                    bounded_text(value, "tooltip", MAX_TEXT).map(|t| element.tooltip = Some(t))
                }
                "action" => {
                    let name = value.as_str().unwrap_or_default();
                    if let Some(c) = Command::from_name(name) {
                        element.action = Some(c);
                        Ok(())
                    } else if let Some(a) = UiAction::from_name(name) {
                        element.ui_action = Some(a);
                        Ok(())
                    } else {
                        Err("not a command of the closed list".to_string())
                    }
                }
                "border" => colour(value).map(|c| element.border = Some(c)),
                "border-width" | "border_width" => number(value, 1, 16, "border-width")
                    .map(|n| element.border_width = Some(n as u32)),
                "padding" => {
                    number(value, 0, 256, "padding").map(|n| element.padding = Some(n as u32))
                }
                "fill" => colour(value).map(|c| element.fill = Some(c)),
                "scale" => match value.as_str().and_then(ScaleClass::from_name) {
                    Some(class) => {
                        element.scale = Some(class);
                        Ok(())
                    }
                    None => Err("not a scale class (ui, fixed)".to_string()),
                },
                "wrap" => value
                    .as_bool()
                    .map(|v| element.wrap = v)
                    .ok_or_else(|| "wrap is not true or false".to_string()),
                "fit" => value
                    .as_bool()
                    .map(|v| element.fit = v)
                    .ok_or_else(|| "fit is not true or false".to_string()),
                "script" => bounded_text(value, "script", MAX_NAME).and_then(|s| {
                    if s.is_empty() || !s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    {
                        return Err("a script name starts with a letter or _".to_string());
                    }
                    if !s
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':'))
                    {
                        return Err(
                            "a script name holds only letters, digits, _ . and :".to_string()
                        );
                    }
                    element.script = Some(s);
                    Ok(())
                }),
                "source" => bounded_text(value, "source", MAX_NAME).and_then(|s| {
                    if s.is_empty()
                        || !s
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                    {
                        return Err("a source name holds letters, digits, _ . and -".to_string());
                    }
                    element.source = Some(s);
                    Ok(())
                }),
                "inset" => number(value, 1, 512, "inset").map(|n| element.inset = Some(n as u32)),
                "value" => number(value, 0, 100, "value").map(|n| element.value = Some(n as u32)),
                "visible" => value
                    .as_bool()
                    .map(|v| element.visible = v)
                    .ok_or_else(|| "visible is not true or false".to_string()),
                "min-width" | "min_width" => {
                    number(value, 0, LIMIT, "min-width").map(|n| element.min_width = n as u32)
                }
                "max-width" | "max_width" => {
                    number(value, 0, LIMIT, "max-width").map(|n| element.max_width = n as u32)
                }
                "children" => match value.as_array() {
                    Some(list) => {
                        for child in list {
                            if let Some(child) = self.read(child, depth + 1) {
                                element.children.push(child);
                            }
                        }
                        Ok(())
                    }
                    None => Err("children is not a list".to_string()),
                },
                other => {
                    element.extra.insert(other.to_string(), value.clone());
                    Ok(())
                }
            };
            if let Err(why) = result {
                note(format!("{key}: {why}"));
            }
        }
        match bad {
            Some(why) => {
                self.skipped.push(format!("{name}: {why}"));
                // The children were already read; their names stay taken (they are in the file).
                None
            }
            None => {
                self.count += 1;
                Some(element)
            }
        }
    }
}

fn read_screen(
    key: &str,
    value: &serde_json::Value,
    skipped: &mut Vec<String>,
) -> Result<ScreenDoc, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "the screen is not an object".to_string())?;
    let mut screen = ScreenDoc {
        key: key.to_string(),
        title: key.to_string(),
        base: Base::default(),
        scale: ScaleClass::default(),
        replaces: Vec::new(),
        elements: Vec::new(),
        extra: serde_json::Map::new(),
    };
    let mut replaces_given = false;
    let mut reader = ElementReader::new();
    for (field, value) in object {
        match field.as_str() {
            "title" => screen.title = bounded_text(value, "title", MAX_NAME)?,
            "base" => {
                screen.base = value
                    .as_str()
                    .and_then(Base::from_name)
                    .ok_or_else(|| "base is not hud, menu or empty".to_string())?
            }
            "scale" => {
                screen.scale = value
                    .as_str()
                    .and_then(ScaleClass::from_name)
                    .ok_or_else(|| "scale is not ui or fixed".to_string())?
            }
            "replaces" => {
                let list = value
                    .as_array()
                    .ok_or_else(|| "replaces is not a list".to_string())?;
                if list.len() > MAX_SCREENS {
                    return Err(format!("replaces lists more than {MAX_SCREENS} screens"));
                }
                for entry in list {
                    let name = bounded_text(entry, "a replaced screen", MAX_NAME)?;
                    screen.replaces.push(name);
                }
                replaces_given = true;
            }
            "elements" => {
                let list = value
                    .as_array()
                    .ok_or_else(|| "elements is not a list".to_string())?;
                for element in list {
                    if let Some(element) = reader.read(element, 1) {
                        screen.elements.push(element);
                    }
                }
            }
            other => {
                screen.extra.insert(other.to_string(), value.clone());
            }
        }
    }
    skipped.append(&mut reader.skipped);
    if !replaces_given && screen.base == Base::Hud {
        // A HUD screen replaces the HUD unless it says otherwise (an overlay adds to it).
        screen.replaces.push("hud".to_string());
    }
    Ok(screen)
}

impl ModUi {
    /// Parse a document. A bad screen is dropped and listed in [`ModUi::skipped`].
    pub fn parse(bytes: &[u8]) -> Result<ModUi, UiError> {
        if bytes.len() > MAX_BYTES {
            return Err(UiError::TooLarge(bytes.len()));
        }
        let doc: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| UiError::NotJson(e.to_string()))?;
        let root = doc.as_object().ok_or(UiError::NotAnObject)?;
        if let Some(format) = root.get("format") {
            let n = format.as_i64().unwrap_or(-1);
            if n != 1 {
                return Err(UiError::Format(n));
            }
        }
        let mut ui = ModUi::default();
        let Some(screens) = root.get("screens").and_then(|s| s.as_object()) else {
            ui.skipped.push("no \"screens\" object".to_string());
            return Ok(ui);
        };
        for (key, value) in screens {
            if ui.screens.len() >= MAX_SCREENS {
                ui.skipped.push(format!(
                    "more than {MAX_SCREENS} screens: the rest is dropped"
                ));
                break;
            }
            if key.chars().count() > MAX_NAME {
                ui.skipped.push("a screen name is too long".to_string());
                continue;
            }
            match read_screen(key, value, &mut ui.skipped) {
                Ok(screen) => ui.screens.push(screen),
                Err(why) => ui.skipped.push(format!("{key}: {why}")),
            }
        }
        for (key, value) in root {
            if key != "format" && key != "screens" {
                ui.extra.insert(key.clone(), value.clone());
            }
        }
        Ok(ui)
    }

    /// The screen called `key`.
    pub fn screen(&self, key: &str) -> Option<&ScreenDoc> {
        self.screens.iter().find(|s| s.key == key)
    }

    /// Whether the document draws nothing.
    pub fn is_empty(&self) -> bool {
        self.screens.iter().all(|s| s.elements.is_empty())
    }

    /// Every UI art name the screen's elements (children included) ask for.
    pub fn art_names(screen: &ScreenDoc) -> BTreeSet<String> {
        fn walk(elements: &[Element], out: &mut BTreeSet<String>) {
            for element in elements {
                if let Some(name) = &element.art {
                    out.insert(name.clone());
                }
                walk(&element.children, out);
            }
        }
        let mut out = BTreeSet::new();
        walk(&screen.elements, &mut out);
        out
    }

    /// The file's text (what the editor writes): the known fields, then the unknown ones.
    pub fn to_json(&self) -> String {
        let mut screens = serde_json::Map::new();
        for screen in &self.screens {
            let mut object = serde_json::Map::new();
            object.insert("title".into(), screen.title.clone().into());
            object.insert("base".into(), screen.base.name().into());
            object.insert("scale".into(), screen.scale.name().into());
            if screen.replaces != default_replaces(screen.base) {
                let list: Vec<serde_json::Value> = screen
                    .replaces
                    .iter()
                    .map(|name| serde_json::Value::String(name.clone()))
                    .collect();
                object.insert("replaces".into(), list.into());
            }
            let elements: Vec<serde_json::Value> =
                screen.elements.iter().map(write_element).collect();
            object.insert("elements".into(), elements.into());
            for (key, value) in &screen.extra {
                object.insert(key.clone(), value.clone());
            }
            screens.insert(screen.key.clone(), serde_json::Value::Object(object));
        }
        let mut root = serde_json::Map::new();
        root.insert("format".into(), 1.into());
        root.insert("screens".into(), serde_json::Value::Object(screens));
        for (key, value) in &self.extra {
            root.insert(key.clone(), value.clone());
        }
        serde_json::to_string_pretty(&serde_json::Value::Object(root)).unwrap_or_default()
    }
}

/// The replaced screens a screen has when its file gives no `replaces`: a HUD screen replaces
/// the HUD, anything else replaces nothing.
pub fn default_replaces(base: Base) -> Vec<String> {
    if base == Base::Hud {
        vec!["hud".to_string()]
    } else {
        Vec::new()
    }
}

fn write_element(element: &Element) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    object.insert("name".into(), element.name.clone().into());
    object.insert("kind".into(), element.kind.name().into());
    object.insert("anchor".into(), element.anchor.name().into());
    object.insert("x".into(), element.rect[0].into());
    object.insert("y".into(), element.rect[1].into());
    object.insert("w".into(), element.rect[2].into());
    object.insert("h".into(), element.rect[3].into());
    if let Some(text) = &element.text {
        object.insert("text".into(), text.clone().into());
    }
    if let Some(font) = element.font {
        object.insert("font".into(), font.into());
    }
    if let Some([r, g, b, a]) = element.colour {
        object.insert(
            "colour".into(),
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}").into(),
        );
    }
    if let Some(art) = &element.art {
        object.insert("art".into(), art.clone().into());
    }
    if let Some(tooltip) = &element.tooltip {
        object.insert("tooltip".into(), tooltip.clone().into());
    }
    if let Some(action) = element.action {
        object.insert("action".into(), action.name().into());
    } else if let Some(action) = element.ui_action {
        object.insert("action".into(), action.name().into());
    }
    let hex = |[r, g, b, a]: [u8; 4]| format!("#{r:02x}{g:02x}{b:02x}{a:02x}");
    if let Some(ink) = element.ink {
        object.insert("ink".into(), hex(ink).into());
    }
    if let Some(border) = element.border {
        object.insert("border".into(), hex(border).into());
    }
    if let Some(width) = element.border_width {
        object.insert("border-width".into(), width.into());
    }
    if let Some(padding) = element.padding {
        object.insert("padding".into(), padding.into());
    }
    if let Some(fill) = element.fill {
        object.insert("fill".into(), hex(fill).into());
    }
    if let Some(scale) = element.scale {
        object.insert("scale".into(), scale.name().into());
    }
    if element.wrap {
        object.insert("wrap".into(), true.into());
    }
    if element.fit {
        object.insert("fit".into(), true.into());
    }
    if let Some(script) = &element.script {
        object.insert("script".into(), script.clone().into());
    }
    if let Some(source) = &element.source {
        object.insert("source".into(), source.clone().into());
    }
    if let Some(inset) = element.inset {
        object.insert("inset".into(), inset.into());
    }
    if let Some(value) = element.value {
        object.insert("value".into(), value.into());
    }
    if !element.visible {
        object.insert("visible".into(), false.into());
    }
    if element.min_width != 0 {
        object.insert("min-width".into(), element.min_width.into());
    }
    if element.max_width != 0 {
        object.insert("max-width".into(), element.max_width.into());
    }
    if !element.children.is_empty() {
        let children: Vec<serde_json::Value> = element.children.iter().map(write_element).collect();
        object.insert("children".into(), children.into());
    }
    for (key, value) in &element.extra {
        object.insert(key.clone(), value.clone());
    }
    serde_json::Value::Object(object)
}

// ---- the registry: one route from the mod set to every screen ----

static REGISTRY: OnceLock<RwLock<Option<Arc<ModUi>>>> = OnceLock::new();

fn registry() -> &'static RwLock<Option<Arc<ModUi>>> {
    REGISTRY.get_or_init(|| RwLock::new(None))
}

/// Replace the registered document from the mod tree `read` (`ui/screens.json`; an empty list
/// clears it). Returns the log lines for skipped entries.
pub fn register_all(read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<String> {
    let mut lines = Vec::new();
    let doc = match read(UI_PATH) {
        Some(bytes) => match ModUi::parse(&bytes) {
            Ok(ui) => {
                for line in &ui.skipped {
                    lines.push(line.clone());
                }
                Some(Arc::new(ui))
            }
            Err(e) => {
                lines.push(format!("{UI_PATH}: {e}"));
                None
            }
        },
        None => None,
    };
    if let Ok(mut guard) = registry().write() {
        *guard = doc;
    }
    lines
}

/// The registered document, if a mod shipped one.
pub fn registered() -> Option<Arc<ModUi>> {
    registry().read().ok()?.clone()
}

/// The registered screen `key`.
pub fn registered_screen(key: &str) -> Option<ScreenDoc> {
    registered()?.screen(key).cloned()
}

// ---- scripted handlers ----

type Runner = Box<dyn FnMut(&str) -> Result<String, String>>;

thread_local! {
    static RUNNER: RefCell<Option<Runner>> = const { RefCell::new(None) };
}

/// Register (or clear) the runner a scripted element's click goes through. The host owns the Lua
/// state and its sandbox; this crate only names the function.
pub fn set_handler_runner(runner: Option<Runner>) {
    RUNNER.with(|slot| *slot.borrow_mut() = runner);
}

/// Run the mod's handler `name` through the registered runner.
pub fn run_handler(name: &str) -> Result<String, String> {
    RUNNER.with(|slot| {
        // Taken out for the call, so a handler that opens another UI cannot borrow it twice.
        let mut runner = slot.borrow_mut().take();
        let result = match runner.as_mut() {
            Some(runner) => runner(name),
            None => Err("no script host is attached to this UI".to_string()),
        };
        *slot.borrow_mut() = runner;
        result
    })
}

// ---- placing and drawing ----

/// The window a document is drawn in and the player's scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub width: u32,
    pub height: u32,
    /// The player's UI scale multiplier (uimock135's `U`), 0.5..=3.0.
    pub multiplier: f32,
}

impl View {
    /// A window at the default multiplier.
    pub fn new(width: u32, height: u32) -> View {
        View {
            width: width.max(1),
            height: height.max(1),
            multiplier: 1.0,
        }
    }

    /// One design unit in pixels: `clamp(1.5 * height / 1080, 1.5, 2.0) * multiplier`.
    pub fn unit(&self) -> f32 {
        let base = 1.5 * self.height as f32 / 1080.0;
        base.clamp(1.5, 2.0) * self.multiplier.clamp(0.5, 3.0)
    }

    /// The logical size in design units.
    pub fn logical(&self) -> (u32, u32) {
        let unit = self.unit().max(0.01);
        (
            (self.width as f32 / unit).round() as u32,
            (self.height as f32 / unit).round() as u32,
        )
    }
}

/// The pictures a document's elements draw with, resolved once by the host.
#[derive(Clone, Default)]
pub struct Skins {
    /// A framed panel (a screen's own background when an element names no art).
    pub panel: Option<Skin>,
    /// The button's four faces.
    pub button: Option<ButtonSkins>,
    /// Named UI art, by the name the document gives.
    pub named: BTreeMap<String, Skin>,
    /// A bar's track.
    pub bar: Option<Skin>,
    /// A bar's fill.
    pub bar_fill: Option<Skin>,
}

/// What a clicked element runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A button with no action: it is drawn and clicked, and does nothing.
    None,
    /// One of the game's own actions.
    Command(Command),
    /// A Lua function of the mod.
    Script(String),
    /// A HUD or menu action of the closed [`UiAction`] list.
    Ui(UiAction),
}

/// What a host fills for one source each frame: the live text, bar value, picture, enabled
/// state and action of an element (`source` in the document).
#[derive(Clone, Debug, Default)]
pub struct Bound {
    pub text: Option<String>,
    /// A bar's percent, 0..=100.
    pub value: Option<u32>,
    /// The picture (an icon, a frame) drawn instead of the element's own art.
    pub art: Option<Skin>,
    pub enabled: Option<bool>,
    /// The action the element runs (a host may bind a button to a HUD action of its own).
    pub action: Option<Action>,
    /// Draw and hit nothing this frame.
    pub hidden: bool,
}

/// The live values of one frame, by the source name an element gives ([`Element::source`]).
#[derive(Clone, Debug, Default)]
pub struct Bindings {
    values: BTreeMap<String, Bound>,
}

impl Bindings {
    pub fn new() -> Bindings {
        Bindings::default()
    }

    /// Give `source` its value.
    pub fn set(&mut self, source: impl Into<String>, bound: Bound) {
        self.values.insert(source.into(), bound);
    }

    /// [`Bindings::set`] in a chain.
    pub fn with(mut self, source: impl Into<String>, bound: Bound) -> Bindings {
        self.set(source, bound);
        self
    }

    /// Set a source's text.
    pub fn set_text(&mut self, source: impl Into<String>, text: impl Into<String>) {
        self.values.insert(
            source.into(),
            Bound {
                text: Some(text.into()),
                ..Bound::default()
            },
        );
    }

    pub fn get(&self, source: &str) -> Option<&Bound> {
        self.values.get(source)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// The source that marks an element as the build panel's place (UI-MOD-23; ours).
pub const BUILD_PANEL_SOURCE: &str = "build.panel";

/// A host-drawn element of the compiled screen: its kind and rectangle, for the host that has
/// the live content (the minimap's picture, a portrait, the command row's cells).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Special {
    pub name: String,
    pub kind: Kind,
    pub source: Option<String>,
    pub rect: Rect,
    /// An action grid's own frame (`UI-MOD-18`), drawn by the host around the rows it shows
    /// rather than the whole rectangle: the fill, the border colour, the border's and the
    /// padding's widths in surface pixels.
    pub frame: Option<SpecialFrame>,
}

/// The frame a host draws around the part of a host-drawn element that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpecialFrame {
    pub fill: Option<[u8; 4]>,
    pub border: Option<[u8; 4]>,
    pub border_px: u32,
    pub padding_px: u32,
}

/// A screen compiled for a window: the widgets and what each button runs.
pub struct Compiled {
    pub screen: Screen<u32>,
    /// The children of host-drawn elements (`UI-MOD-19`): drawn after the host's content
    /// (a frame over a portrait, a level badge in its corner), never hit-tested.
    pub overlay: Screen<u32>,
    /// `actions[i]` is what the button whose action is `i` runs.
    pub actions: Vec<Action>,
    /// Every element's placed rectangle by name, children included (the editor's canvas
    /// draws them; a widget-less element is here too).
    pub rects: Vec<(String, Rect)>,
    /// The elements the host draws itself (minimap, portrait, action grid).
    pub specials: Vec<Special>,
    /// The place of the first element bound to `build.panel` (UI-MOD-23): the host opens its
    /// floating build panel there, right-aligned to it, no taller than it.
    pub build_panel: Option<Rect>,
    /// Elements that named art the host does not hold (drawn without a picture).
    pub missing_art: Vec<String>,
    /// The labels whose text wraps to their width (`wrap`): wrapped when drawn, with the
    /// window's faces.
    pub wraps: Vec<String>,
}

/// Wrap `text` greedily on spaces to `width` pixels of `face`, joined by `\n` (a word wider
/// than the line stands alone).
pub fn wrap_text(face: &sf_render::hud::FontAtlas, text: &str, width: u32) -> String {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if line.is_empty() || face.text_width(&candidate) <= width {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

impl Compiled {
    /// What a click at `(x, y)` (surface pixels) runs, if it hits an enabled button.
    pub fn click(&mut self, x: i32, y: i32) -> Option<Action> {
        let index = self.screen.click(x, y)?;
        self.actions.get(index as usize).cloned()
    }

    /// The action of the topmost button under `(x, y)`, enabled or not.
    pub fn hover(&self, x: i32, y: i32) -> Option<&Action> {
        let index = self.screen.hit_test(x, y)?;
        let action = match self.screen.widgets().get(index)? {
            Widget::Button(button) => button.action,
            _ => return None,
        };
        self.actions.get(action as usize)
    }

    /// Draw onto a surface at the window's size (its rectangles already are surface pixels):
    /// the screen, without the [`Compiled::overlay`] a host draws after its own content.
    pub fn draw(
        &self,
        surface: &mut sf_render::hud::Surface,
        fonts: &FontSet,
    ) -> crate::widget::DrawReport {
        if self.wraps.is_empty() && !overflows(&self.screen, fonts) {
            return self.screen.draw_scaled(surface, fonts, UiScale::IDENTITY);
        }
        self.wrapped(fonts)
            .draw_scaled(surface, fonts, UiScale::IDENTITY)
    }

    /// Draw the children of the host-drawn elements, after the host drew their content.
    pub fn draw_overlay(
        &self,
        surface: &mut sf_render::hud::Surface,
        fonts: &FontSet,
    ) -> crate::widget::DrawReport {
        if self.overlay.widgets().is_empty() {
            return crate::widget::DrawReport::default();
        }
        Self::wrap_in(self.overlay.clone(), &self.wraps, fonts).draw_scaled(
            surface,
            fonts,
            UiScale::IDENTITY,
        )
    }

    /// The screen with its `wrap` labels broken into lines for these faces and its other
    /// one-line labels cut to their width with an ellipsis (UI-MOD-23).
    pub fn wrapped(&self, fonts: &FontSet) -> Screen<u32> {
        Self::wrap_in(self.screen.clone(), &self.wraps, fonts)
    }

    fn wrap_in(mut screen: Screen<u32>, wraps: &[String], fonts: &FontSet) -> Screen<u32> {
        for name in wraps {
            if let Some(label) = screen.label_mut(name) {
                if let Some(face) = fonts.get(label.font) {
                    label.text = wrap_text(face, &label.text, label.rect.w);
                }
            }
        }
        for label in screen.labels_mut() {
            if wraps.contains(&label.name) || label.text.contains('\n') {
                continue;
            }
            if let Some(face) = fonts.get(label.font) {
                if face.text_width(&label.text) > label.rect.w {
                    label.text = ellipsize(face, &label.text, label.rect.w);
                }
            }
        }
        screen
    }
}

/// Whether a one-line label of `screen` (not a `wrap` one) is wider than its rectangle with
/// these faces: the draw then cuts it (UI-MOD-23).
fn overflows(screen: &Screen<u32>, fonts: &FontSet) -> bool {
    screen.widgets().iter().any(|w| match w {
        Widget::Label(l) if !l.text.contains('\n') => fonts
            .get(l.font)
            .is_some_and(|face| face.text_width(&l.text) > l.rect.w),
        _ => false,
    })
}

/// The ellipsis a cut label ends in: three full stops, which every code page's face holds.
pub const ELLIPSIS: &str = "...";

/// `text` cut to `width` pixels of `face`, ending in [`ELLIPSIS`] when it had to be cut (a long
/// quest name in a one-line tracker label, UI-MOD-23; ours). Trailing spaces before the
/// ellipsis go; a width too narrow even for the ellipsis gives the ellipsis alone.
pub fn ellipsize(face: &sf_render::hud::FontAtlas, text: &str, width: u32) -> String {
    if face.text_width(text) <= width {
        return text.to_string();
    }
    let mut cut: Vec<char> = text.chars().collect();
    while !cut.is_empty() {
        cut.pop();
        let head: String = cut.iter().collect();
        let candidate = format!("{}{ELLIPSIS}", head.trim_end());
        if face.text_width(&candidate) <= width {
            return candidate;
        }
    }
    ELLIPSIS.to_string()
}

/// A placed rectangle in surface pixels, before it was clipped to its parent.
fn anchored(
    anchor: Anchor,
    area: (i32, i32, u32, u32),
    rect: [i32; 4],
    margin: f32,
    unit: f32,
) -> Rect {
    let (ax, ay, aw, ah) = area;
    let w = (rect[2] as f32 * unit).round() as i32;
    let h = (rect[3] as f32 * unit).round() as i32;
    let offset_x = rect[0] as f32 * unit;
    let offset_y = rect[1] as f32 * unit;
    let left = match anchor.across() {
        -1 => ax as f32 + margin + offset_x,
        0 => ax as f32 + (aw as f32 - w as f32) / 2.0 + offset_x,
        _ => ax as f32 + aw as f32 - margin - w as f32 - offset_x,
    };
    let top = match anchor.down() {
        -1 => ay as f32 + margin + offset_y,
        0 => ay as f32 + (ah as f32 - h as f32) / 2.0 + offset_y,
        _ => ay as f32 + ah as f32 - margin - h as f32 - offset_y,
    };
    Rect::new(
        left.round() as i32,
        top.round() as i32,
        w.max(1) as u32,
        h.max(1) as u32,
    )
}

/// The same in canvas pixels (the `fixed` scale class): the 1024x768 rectangle is anchored, then
/// stretched per axis like the rest of the original UI.
fn anchored_fixed(
    anchor: Anchor,
    area: (i32, i32, u32, u32),
    rect: [i32; 4],
    margin: i32,
    scale: UiScale,
) -> Rect {
    let (ax, ay, aw, ah) = area;
    let (w, h) = (rect[2], rect[3]);
    let left = match anchor.across() {
        -1 => ax + margin + rect[0],
        0 => ax + (aw as i32 - w) / 2 + rect[0],
        _ => ax + aw as i32 - margin - w - rect[0],
    };
    let top = match anchor.down() {
        -1 => ay + margin + rect[1],
        0 => ay + (ah as i32 - h) / 2 + rect[1],
        _ => ay + ah as i32 - margin - h - rect[1],
    };
    let x0 = scale.x(left);
    let y0 = scale.y(top);
    let x1 = scale.x(left + w);
    let y1 = scale.y(top + h);
    Rect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
}

fn default_button() -> ButtonSkins {
    ButtonSkins {
        normal: Skin::empty(),
        hover: None,
        pressed: Skin::empty(),
        disabled: Skin::empty(),
    }
}

/// Compile a screen for a window. Elements are placed in file order (children inside their
/// parent), so a later element draws over an earlier one, as the widget screen does.
pub fn compile(screen: &ScreenDoc, view: View, skins: &Skins) -> Compiled {
    compile_with(screen, view, skins, &Bindings::default())
}

/// [`compile`] with the frame's live values: an element whose `source` is bound shows the
/// host's text, value, picture, enabled state and action instead of the document's.
pub fn compile_with(
    screen: &ScreenDoc,
    view: View,
    skins: &Skins,
    bindings: &Bindings,
) -> Compiled {
    let mut compiled = Compiled {
        screen: Screen::new(screen.key.clone()),
        overlay: Screen::new(format!("{}.overlay", screen.key)),
        actions: Vec::new(),
        rects: Vec::new(),
        specials: Vec::new(),
        build_panel: None,
        missing_art: Vec::new(),
        wraps: Vec::new(),
    };
    let unit = view.unit();
    let scale = UiScale::filling(view.width, view.height);
    let logical = view.logical();
    let area = (0, 0, view.width, view.height);
    // The fixed class anchors against the 1024x768 canvas, then stretches it.
    let canvas = (
        0,
        0,
        crate::viewport::CANVAS_WIDTH,
        crate::viewport::CANVAS_HEIGHT,
    );
    for element in &screen.elements {
        let class = element.scale.unwrap_or(screen.scale);
        if class == ScaleClass::Ui && !element.fits_at(logical.0) {
            continue;
        }
        let rect = match class {
            ScaleClass::Ui => anchored(
                element.anchor,
                area,
                fitted(element, bindings),
                MARGIN as f32 * unit,
                unit,
            ),
            // Absolute canvas coordinates: no margin, the anchor aligns against the edge.
            ScaleClass::Fixed => {
                anchored_fixed(element.anchor, canvas, fitted(element, bindings), 0, scale)
            }
        };
        place(
            element,
            rect,
            class,
            unit,
            scale,
            skins,
            bindings,
            &mut compiled,
            0,
            false,
        );
    }
    compiled
}

/// The design rectangle an element is anchored with: its own, or for a `fit` element the part of
/// it that ends at its last shown child plus the padding (`UI-MOD-24`). Only children placed from
/// the top left count along each axis (any other one hangs on the edge that moves); an element
/// without a shown child keeps its size.
fn fitted(element: &Element, bindings: &Bindings) -> [i32; 4] {
    let rect = element.rect;
    if !element.fit {
        return rect;
    }
    let shown = element.children.iter().filter(|c| {
        let bound = c.source.as_deref().and_then(|s| bindings.get(s));
        c.visible && !bound.is_some_and(|b| b.hidden)
    });
    let pad = element
        .padding
        .map_or(0, |p| i32::try_from(p).unwrap_or(i32::MAX / 4));
    let (mut right, mut bottom) = (None, None);
    for child in shown {
        if child.anchor.across() < 0 {
            right = right.max(Some(child.rect[0].saturating_add(child.rect[2])));
        }
        if child.anchor.down() < 0 {
            bottom = bottom.max(Some(child.rect[1].saturating_add(child.rect[3])));
        }
    }
    let fit = |side: i32, end: Option<i32>| {
        end.map_or(side, |end| side.min(end.saturating_add(2 * pad)).max(1))
    };
    let [x, y, w, h] = rect;
    [x, y, fit(w, right), fit(h, bottom)]
}

fn art_of(element: &Element, skins: &Skins, compiled: &mut Compiled) -> Option<Skin> {
    let name = element.art.as_ref()?;
    match skins.named.get(name) {
        Some(skin) => Some(skin.clone()),
        None => {
            if !compiled.missing_art.iter().any(|n| n == name) {
                compiled.missing_art.push(name.clone());
            }
            None
        }
    }
}

fn action_of(element: &Element) -> Action {
    if let Some(command) = element.action {
        Action::Command(command)
    } else if let Some(action) = element.ui_action {
        Action::Ui(action)
    } else if let Some(script) = &element.script {
        Action::Script(script.clone())
    } else {
        Action::None
    }
}

/// A length in design units as surface pixels for an element of `class` (at least 1 when the
/// length is not 0).
fn px(length: u32, class: ScaleClass, unit: f32, scale: UiScale) -> u32 {
    if length == 0 {
        return 0;
    }
    let factor = match class {
        ScaleClass::Ui => unit,
        ScaleClass::Fixed => scale.sy,
    };
    ((length as f32 * factor).round() as u32).max(1)
}

/// `rect` shrunk by `by` pixels on every side (never below one pixel).
fn inset_rect(rect: Rect, by: u32) -> Rect {
    let by = by
        .min(rect.w.saturating_sub(1) / 2)
        .min(rect.h.saturating_sub(1) / 2);
    Rect::new(
        rect.x + by as i32,
        rect.y + by as i32,
        rect.w - 2 * by,
        rect.h - 2 * by,
    )
}

/// The four strips of a closed frame `width` pixels wide inside `rect`: top and bottom span
/// the whole width, the sides fill between them, so the corners always meet.
pub fn frame_strips(rect: Rect, width: u32) -> [Rect; 4] {
    let w = width.min(rect.w / 2).min(rect.h / 2).max(1);
    let inner_h = rect.h.saturating_sub(2 * w);
    [
        Rect::new(rect.x, rect.y, rect.w, w),
        Rect::new(rect.x, rect.y + (rect.h - w) as i32, rect.w, w),
        Rect::new(rect.x, rect.y + w as i32, w, inner_h),
        Rect::new(rect.x + (rect.w - w) as i32, rect.y + w as i32, w, inner_h),
    ]
}

fn push_frame(compiled: &mut Compiled, name: &str, rect: Rect, width: u32, colour: [u8; 4]) {
    if rect.h < 2 || rect.w < 2 || width == 0 {
        return;
    }
    for (i, strip) in frame_strips(rect, width).into_iter().enumerate() {
        if strip.w == 0 || strip.h == 0 {
            continue;
        }
        compiled.screen.push_fill(crate::widget::Fill {
            name: format!("{name}.border{i}"),
            rect: strip,
            colour,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn place(
    element: &Element,
    rect: Rect,
    class: ScaleClass,
    unit: f32,
    scale: UiScale,
    skins: &Skins,
    bindings: &Bindings,
    compiled: &mut Compiled,
    depth: usize,
    in_overlay: bool,
) {
    if !element.visible {
        return;
    }
    let bound = element.source.as_deref().and_then(|s| bindings.get(s));
    if bound.is_some_and(|b| b.hidden) {
        return;
    }
    compiled.rects.push((element.name.clone(), rect));
    if element.source.as_deref() == Some(BUILD_PANEL_SOURCE) && compiled.build_panel.is_none() {
        compiled.build_panel = Some(rect);
    }
    // A colour is a fill for the elements that are not text (a label's colour is its ink) and
    // the opaque ground a card's art is drawn over. A bar with a `fill` colour draws its own
    // track below. An action grid's fill and frame are the host's: they wrap the rows it shows.
    let colour_bar = element.kind == Kind::Bar && element.fill.is_some();
    let host_framed = element.kind == Kind::ActionGrid;
    if element.kind != Kind::Label && !colour_bar && !host_framed {
        if let Some(colour) = element.colour {
            if colour[3] > 0 {
                compiled.screen.push_fill(crate::widget::Fill {
                    name: format!("{}.fill", element.name),
                    rect,
                    colour,
                });
            }
        }
    }
    if element.kind.host_drawn() {
        let frame = host_framed.then(|| SpecialFrame {
            fill: element.colour.filter(|c| c[3] > 0),
            border: element.border,
            border_px: px(element.border_width.unwrap_or(1), class, unit, scale),
            padding_px: px(element.padding.unwrap_or(0), class, unit, scale),
        });
        compiled.specials.push(Special {
            name: element.name.clone(),
            kind: element.kind,
            source: element.source.clone(),
            rect,
            frame,
        });
    }
    let font = element.font.unwrap_or(7);
    // A label's colour is its ink; every other kind's colour is its fill, so its caption keeps
    // the default ink (a dark button would otherwise write dark on dark) unless it names `ink`.
    let colour = element
        .ink
        .or(match element.kind {
            Kind::Label => element.colour,
            _ => None,
        })
        .unwrap_or([231, 216, 182, 255]);
    let text = bound
        .and_then(|b| b.text.clone())
        .or_else(|| element.text.clone())
        .unwrap_or_default();
    let value = bound
        .and_then(|b| b.value)
        .or(element.value)
        .unwrap_or(50)
        .min(100);
    let action = bound
        .and_then(|b| b.action.clone())
        .unwrap_or_else(|| action_of(element));
    let enabled = bound.and_then(|b| b.enabled).unwrap_or(true);
    // An element with its own colour or border is drawn by its fill and its frame: the host's
    // own skin (a piece of the original HUD's art) is not stretched under it. A transparent
    // colour (`#00000000`) makes a pure container that draws nothing.
    let framed = element.border.is_some() || element.colour.is_some();
    let own_art = bound
        .and_then(|b| b.art.clone())
        .or_else(|| art_of(element, skins, compiled));
    let picture = own_art
        .clone()
        .or_else(|| (!framed).then(|| skins.panel.clone()).flatten());
    let pad = px(element.padding.unwrap_or(0), class, unit, scale);
    let content = inset_rect(rect, pad);
    let border_px = px(element.border_width.unwrap_or(1), class, unit, scale);
    let ink = |enabled: bool| -> [u8; 3] {
        if enabled {
            [colour[0], colour[1], colour[2]]
        } else {
            [colour[0] / 2, colour[1] / 2, colour[2] / 2]
        }
    };
    match element.kind {
        Kind::Label => {
            if element.wrap {
                compiled.wraps.push(element.name.clone());
            }
            // A label may carry its own closed frame: a `fill` under the text and a `border`
            // round it (a badge, one element instead of a panel holding a label); a badge
            // without text draws nothing.
            let badge = !text.trim().is_empty();
            if let Some(fill_colour) = element.fill.filter(|_| badge) {
                compiled.screen.push_fill(crate::widget::Fill {
                    name: format!("{}.fill", element.name),
                    rect,
                    colour: fill_colour,
                });
            }
            if let Some(border) = element.border.filter(|_| badge) {
                push_frame(compiled, &element.name, rect, border_px, border);
            }
            compiled.screen.push(Widget::Label(Label {
                name: element.name.clone(),
                rect: content,
                text,
                font,
                align: Align::Left,
                colour: ink(true),
            }));
        }
        Kind::Button | Kind::Custom
            if element.kind == Kind::Button
                || element.script.is_some()
                || element.action.is_some()
                || element.ui_action.is_some() =>
        {
            // The face is stretched to the button's rectangle (the art is drawn under an
            // empty-skinned button, so the hit test and caption stay the widget's).
            let face = own_art.or_else(|| {
                (!framed)
                    .then(|| skins.button.as_ref().map(|b| b.normal.clone()))
                    .flatten()
            });
            if let Some(skin) = face {
                compiled.screen.push_stretched(Image {
                    name: format!("{}.face", element.name),
                    rect,
                    skin,
                });
            }
            if let Some(border) = element.border {
                push_frame(compiled, &element.name, rect, border_px, border);
            }
            let index = compiled.actions.len() as u32;
            compiled.actions.push(action);
            compiled.screen.push(Widget::Button(Button {
                name: element.name.clone(),
                rect,
                skins: Arc::new(default_button()),
                caption: text,
                font,
                colour: ink(enabled),
                action: index,
                tag: index,
                enabled,
                hint: element.tooltip.clone(),
            }));
        }
        Kind::Bar => {
            if let Some(fill_colour) = element.fill {
                let track = element.colour.unwrap_or([16, 12, 8, 200]);
                compiled.screen.push_fill(crate::widget::Fill {
                    name: element.name.clone(),
                    rect,
                    colour: track,
                });
                let filled = rect.w * value / 100;
                if filled > 0 {
                    compiled.screen.push_fill(crate::widget::Fill {
                        name: format!("{}.fill", element.name),
                        rect: Rect::new(rect.x, rect.y, filled, rect.h),
                        colour: fill_colour,
                    });
                }
            } else {
                if let Some(track) = skins.bar.clone().or_else(|| picture.clone()) {
                    compiled.screen.push_stretched(Image {
                        name: element.name.clone(),
                        rect,
                        skin: track,
                    });
                }
                let filled = (rect.w * value / 100).max(1);
                if let Some(fill) = skins.bar_fill.clone() {
                    compiled.screen.push_stretched(Image {
                        name: format!("{}.fill", element.name),
                        rect: Rect::new(rect.x, rect.y, filled, rect.h),
                        skin: fill,
                    });
                }
            }
            if let Some(border) = element.border {
                push_frame(compiled, &element.name, rect, border_px, border);
            }
        }
        Kind::List => {
            if let Some(skin) = picture.clone() {
                compiled.screen.push_stretched(Image {
                    name: element.name.clone(),
                    rect,
                    skin,
                });
            }
            if let Some(border) = element.border {
                push_frame(compiled, &element.name, rect, border_px, border);
            }
            let line = (unit * 10.0).max(8.0) as i32;
            for (row, line_text) in text.lines().enumerate() {
                if row as u32 >= content.h / line.max(1) as u32 {
                    break;
                }
                compiled.screen.push(Widget::Label(Label {
                    name: format!("{}.{}", element.name, row),
                    rect: Rect::new(
                        content.x,
                        content.y + row as i32 * line,
                        content.w,
                        line as u32,
                    ),
                    text: line_text.to_string(),
                    font,
                    align: Align::Left,
                    colour: ink(true),
                }));
            }
        }
        Kind::Panel
        | Kind::Image
        | Kind::Minimap
        | Kind::Portrait
        | Kind::ActionGrid
        | Kind::Custom
        | Kind::Dial
        | Kind::Button => {
            if let Some(skin) = picture.clone().filter(|_| !host_framed) {
                let image = Image {
                    name: element.name.clone(),
                    rect,
                    skin,
                };
                match element.inset {
                    Some(inset) if inset > 0 => {
                        compiled
                            .screen
                            .push_nine(image, u16::try_from(inset).unwrap_or(u16::MAX));
                    }
                    _ => compiled.screen.push_stretched(image),
                }
            }
            if let (Some(border), false) = (element.border, host_framed) {
                push_frame(compiled, &element.name, rect, border_px, border);
            }
            if !text.is_empty() {
                if element.wrap {
                    compiled.wraps.push(format!("{}.text", element.name));
                }
                compiled.screen.push(Widget::Label(Label {
                    name: format!("{}.text", element.name),
                    rect: content,
                    text,
                    font,
                    align: Align::Centre,
                    colour: ink(true),
                }));
            }
        }
    }
    if depth + 1 > MAX_DEPTH {
        return;
    }
    let class = element.scale.unwrap_or(class);
    let inner = (content.x, content.y, content.w, content.h);
    // The children of a host-drawn element draw over its content: into the overlay screen,
    // which the host draws after the minimap, the bust or the cells (`UI-MOD-19`).
    let to_overlay = !in_overlay && element.kind.host_drawn() && !element.children.is_empty();
    if to_overlay {
        std::mem::swap(&mut compiled.screen, &mut compiled.overlay);
    }
    for child in &element.children {
        let child_class = child.scale.unwrap_or(class);
        let child_rect = match child_class {
            ScaleClass::Ui => anchored(child.anchor, inner, fitted(child, bindings), 0.0, unit),
            ScaleClass::Fixed => {
                anchored_fixed(child.anchor, inner, fitted(child, bindings), 0, scale)
            }
        };
        place(
            child,
            child_rect,
            child_class,
            unit,
            scale,
            skins,
            bindings,
            compiled,
            depth + 1,
            in_overlay || to_overlay,
        );
    }
    if to_overlay {
        std::mem::swap(&mut compiled.screen, &mut compiled.overlay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(json: &str) -> ModUi {
        ModUi::parse(json.as_bytes()).unwrap()
    }

    const SAMPLE: &str = r#"{
        "format": 1,
        "screens": {
            "hud": {
                "title": "HUD",
                "base": "hud",
                "elements": [
                    { "name": "bar", "kind": "panel", "anchor": "bottom-center",
                      "x": 0, "y": 0, "w": 1280, "h": 108 },
                    { "name": "pause", "kind": "button", "anchor": "top-right",
                      "x": 0, "y": 0, "w": 120, "h": 30, "text": "Pause",
                      "script": "ui.pause" }
                ]
            }
        }
    }"#;

    /// A face whose every glyph advances `advance` texels (one ink texel per glyph).
    fn even_face(advance: u32) -> sf_render::hud::FontAtlas {
        let sheet = 512u32;
        let cell = sheet / 16;
        let mut px = vec![0u8; (sheet * sheet * 4) as usize];
        for index in 0..224u32 {
            let (x0, y0) = ((index % 16) * cell, (index / 16) * cell);
            px[(((y0 + 2) * sheet + x0 + 2) * 4 + 3) as usize] = 200;
            for step in 0..advance {
                px[(((y0 + cell - 1) * sheet + x0 + step) * 4 + 3) as usize] = 255;
            }
        }
        sf_render::hud::FontAtlas::from_rgba("even", sheet, sheet, &px).expect("sheet")
    }

    /// UICOMB-4 / UI-MOD-23: a one-line label too long for its element ends in an ellipsis
    /// inside its rectangle; a label that fits and a `wrap` label are left alone.
    #[test]
    fn a_long_one_line_label_ends_in_an_ellipsis() {
        let face = even_face(6);
        assert_eq!(ellipsize(&face, "short", 100), "short");
        let cut = ellipsize(&face, "The Lost Heir of the Wind Blade", 90);
        assert!(cut.ends_with(ELLIPSIS), "{cut}");
        assert!(face.text_width(&cut) <= 90, "{cut}");
        assert!(cut.starts_with("The Lost"), "{cut}");
        assert_eq!(ellipsize(&face, "abcdef", 2), ELLIPSIS);
        let ui = doc(
            r#"{ "format": 1, "screens": { "hud": { "base": "hud", "elements": [
            { "name": "quest", "kind": "label", "anchor": "top-left",
              "x": 0, "y": 0, "w": 60, "h": 12, "text": "A very long quest name indeed" },
            { "name": "fits", "kind": "label", "anchor": "top-left",
              "x": 0, "y": 20, "w": 200, "h": 12, "text": "Quests" },
            { "name": "body", "kind": "label", "anchor": "top-left", "wrap": true,
              "x": 0, "y": 40, "w": 60, "h": 60, "text": "A very long quest name indeed" }
        ] } } }"#,
        );
        let compiled = compile_with(
            ui.screen("hud").unwrap(),
            View::new(1280, 720),
            &Skins::default(),
            &Bindings::new(),
        );
        let mut fonts = FontSet::new();
        for w in compiled.screen.widgets() {
            if let Widget::Label(l) = w {
                fonts.insert(l.font, even_face(6));
            }
        }
        assert!(overflows(&compiled.screen, &fonts));
        let fitted = compiled.wrapped(&fonts);
        let text = |name: &str| {
            fitted.widgets().iter().find_map(|w| match w {
                Widget::Label(l) if l.name == name => Some((l.text.clone(), l.rect)),
                _ => None,
            })
        };
        let (quest, rect) = text("quest").unwrap();
        assert!(quest.ends_with(ELLIPSIS), "{quest}");
        assert!(
            even_face(6).text_width(&quest) <= rect.w,
            "{quest} in {rect:?}"
        );
        assert_eq!(text("fits").unwrap().0, "Quests");
        let (body, _) = text("body").unwrap();
        assert!(body.contains('\n') && !body.contains(ELLIPSIS), "{body}");
    }

    #[test]
    fn the_document_reads_and_keeps_what_it_shows() {
        let ui = doc(SAMPLE);
        assert_eq!(ui.screens.len(), 1);
        let screen = ui.screen("hud").unwrap();
        assert_eq!(screen.title, "HUD");
        assert_eq!(screen.base, Base::Hud);
        assert_eq!(screen.elements.len(), 2);
        let bar = &screen.elements[0];
        assert_eq!(bar.kind, Kind::Panel);
        assert_eq!(bar.anchor, Anchor::BottomCenter);
        assert_eq!(bar.rect, [0, 0, 1280, 108]);
        let pause = &screen.elements[1];
        assert_eq!(pause.kind, Kind::Button);
        assert_eq!(pause.script.as_deref(), Some("ui.pause"));
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let json = r##"{
            "format": 1,
            "future": {"a": 1},
            "screens": {
                "hud": {
                    "title": "HUD",
                    "future-screen": [1, 2],
                    "elements": [
                        { "name": "bar", "kind": "panel", "w": 10, "h": 10,
                          "glow": {"colour": "#ffcc00", "pulse": true}, "future": null }
                    ]
                }
            }
        }"##;
        let first = doc(json);
        assert_eq!(
            first.extra.get("future"),
            Some(&serde_json::json!({"a": 1}))
        );
        let screen = first.screen("hud").unwrap();
        assert_eq!(
            screen.extra.get("future-screen"),
            Some(&serde_json::json!([1, 2]))
        );
        assert_eq!(
            screen.elements[0].extra.get("glow"),
            Some(&serde_json::json!({"colour": "#ffcc00", "pulse": true}))
        );
        let again = ModUi::parse(first.to_json().as_bytes()).unwrap();
        assert_eq!(again, first);
        let text = first.to_json();
        assert!(text.contains("\"future-screen\""));
        assert!(text.contains("\"glow\""));
    }

    #[test]
    fn bad_entries_are_skipped_not_fatal() {
        let ui = doc(r#"{"screens": {"hud": {"elements": [
                {"name": "a", "kind": "panel", "x": 99999},
                {"name": "b", "kind": "nonsense"},
                {"name": "c", "kind": "label", "script": "1bad"},
                {"name": "c", "kind": "label"},
                {"kind": "label"},
                7,
                {"name": "ok", "kind": "label", "w": 20, "h": 10}
            ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        assert_eq!(screen.elements.len(), 1);
        assert_eq!(screen.elements[0].name, "ok");
        assert_eq!(ui.skipped.len(), 6, "{:?}", ui.skipped);
    }

    #[test]
    fn unreadable_documents_are_errors() {
        assert!(matches!(
            ModUi::parse(b"not json"),
            Err(UiError::NotJson(_))
        ));
        assert_eq!(ModUi::parse(b"[1]"), Err(UiError::NotAnObject));
        assert_eq!(ModUi::parse(br#"{"format":2}"#), Err(UiError::Format(2)));
        let big = vec![b' '; MAX_BYTES + 1];
        assert!(matches!(ModUi::parse(&big), Err(UiError::TooLarge(_))));
    }

    #[test]
    fn the_bounds_hold() {
        let mut elements = String::from("[");
        for i in 0..(MAX_ELEMENTS + 5) {
            if i > 0 {
                elements.push(',');
            }
            elements.push_str(&format!(
                r#"{{"name": "e{i}", "kind": "label", "w": 10, "h": 10}}"#
            ));
        }
        elements.push(']');
        let ui = doc(&format!(
            r#"{{"screens": {{"hud": {{"elements": {elements}}}}}}}"#
        ));
        assert_eq!(ui.screen("hud").unwrap().elements.len(), MAX_ELEMENTS);
        assert!(ui.skipped.iter().any(|s| s.contains("more than")));
        // A deeply nested child is refused.
        let deep = r#"{"screens": {"hud": {"elements": [
            {"name": "a", "kind": "panel", "children": [
              {"name": "b", "kind": "panel", "children": [
                {"name": "c", "kind": "panel", "children": [
                  {"name": "d", "kind": "panel", "children": [
                    {"name": "e", "kind": "panel"}]}]}]}]}]}}}"#;
        let ui = doc(deep);
        let a = &ui.screen("hud").unwrap().elements[0];
        assert_eq!(a.children[0].children[0].children[0].children.len(), 0);
        assert!(ui.skipped.iter().any(|s| s.contains("deeper")));
    }

    #[test]
    fn the_scale_follows_the_resolution_and_not_the_canvas() {
        // uimock135's table: 1.5 px per unit at 1080p, 2.0 at 1440p and 4K.
        assert!((View::new(1920, 1080).unit() - 1.5).abs() < 1e-6);
        assert!((View::new(2560, 1440).unit() - 2.0).abs() < 1e-6);
        assert!((View::new(3440, 1440).unit() - 2.0).abs() < 1e-6);
        assert!((View::new(3840, 2160).unit() - 2.0).abs() < 1e-6);
        // The logical size: the same 1280x720 at 1080p and 1440p, 1720x720 on 21:9, 1920x1080 at 4K.
        assert_eq!(View::new(1920, 1080).logical(), (1280, 720));
        assert_eq!(View::new(2560, 1440).logical(), (1280, 720));
        assert_eq!(View::new(3440, 1440).logical(), (1720, 720));
        assert_eq!(View::new(3840, 2160).logical(), (1920, 1080));
        // A player's multiplier scales everything.
        let mut view = View::new(1920, 1080);
        view.multiplier = 1.25;
        assert!((view.unit() - 1.875).abs() < 1e-6);
    }

    #[test]
    fn a_frame_is_four_strips_that_meet_at_the_corners_and_never_overlap() {
        for (rect, width) in [
            (Rect::new(10, 20, 100, 50), 3u32),
            (Rect::new(0, 0, 7, 5), 2),
            (Rect::new(5, 5, 40, 40), 1),
        ] {
            let strips = frame_strips(rect, width);
            let mut covered = std::collections::HashSet::new();
            let mut count = 0usize;
            for strip in strips {
                for y in strip.y..strip.y + strip.h as i32 {
                    for x in strip.x..strip.x + strip.w as i32 {
                        covered.insert((x, y));
                        count += 1;
                    }
                }
            }
            // No pixel twice, and exactly the pixels within `width` of an edge.
            assert_eq!(count, covered.len(), "{rect:?}");
            let w = width as i32;
            for y in rect.y..rect.y + rect.h as i32 {
                for x in rect.x..rect.x + rect.w as i32 {
                    let edge = x < rect.x + w
                        || y < rect.y + w
                        || x >= rect.x + rect.w as i32 - w
                        || y >= rect.y + rect.h as i32 - w;
                    assert_eq!(covered.contains(&(x, y)), edge, "{rect:?} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_host_drawn_elements_children_draw_over_it_and_its_grid_frame_is_the_hosts() {
        let ui = doc(r##"{"screens": {"hud": {"elements": [
                {"name": "face", "kind": "portrait", "x": 0, "y": 0, "w": 96, "h": 96,
                 "source": "portrait.detail", "children": [
                    {"name": "badge", "kind": "label", "anchor": "bottom-right", "x": 0, "y": 0,
                     "w": 28, "h": 26, "text": "12", "ink": "#e8c878ff"}
                ]},
                {"name": "sky", "kind": "dial", "x": 120, "y": 0, "w": 72, "h": 18},
                {"name": "grid", "kind": "action-grid", "x": 0, "y": 200, "w": 368, "h": 72,
                 "colour": "#100c08e6", "border": "#9a7c48ff", "padding": 4,
                 "source": "commands"}
            ]}}}"##);
        let screen = ui.screen("hud").unwrap();
        let compiled = compile(screen, View::new(2560, 1440), &Skins::default());
        // The badge is in the overlay, drawn after the bust, with its own ink.
        let in_screen = |s: &Screen<u32>, name: &str| {
            s.widgets()
                .iter()
                .any(|w| matches!(w, Widget::Label(l) if l.name == name))
        };
        assert!(!in_screen(&compiled.screen, "badge"));
        assert!(in_screen(&compiled.overlay, "badge"));
        let badge = compiled
            .overlay
            .widgets()
            .iter()
            .find_map(|w| match w {
                Widget::Label(l) if l.name == "badge" => Some(l.colour),
                _ => None,
            })
            .unwrap();
        assert_eq!(badge, [232, 200, 120]);
        // The dial and the grid are the host's; the grid's frame is handed over (in pixels at
        // 2.0 px a unit), not drawn around the whole rectangle.
        let kinds: Vec<Kind> = compiled.specials.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::Portrait, Kind::Dial, Kind::ActionGrid]);
        let grid = compiled.specials.iter().find(|s| s.name == "grid").unwrap();
        assert_eq!(
            grid.frame,
            Some(SpecialFrame {
                fill: Some([16, 12, 8, 230]),
                border: Some([154, 124, 72, 255]),
                border_px: 2,
                padding_px: 8,
            })
        );
        assert!(!compiled
            .screen
            .widgets()
            .iter()
            .any(|w| matches!(w, Widget::Fill(f) if f.name.starts_with("grid"))));
        // `ink` round-trips.
        let again = ModUi::parse(ui.to_json().as_bytes()).unwrap();
        assert_eq!(again, ui);
        // A bound child of a host-drawn element shows its live text.
        let mut bindings = Bindings::new();
        bindings.set_text("lvl", "7");
        let ui = doc(r##"{"screens": {"hud": {"elements": [
                {"name": "face", "kind": "portrait", "x": 0, "y": 0, "w": 96, "h": 96,
                 "source": "portrait.detail", "children": [
                    {"name": "rim", "kind": "image", "x": 0, "y": 0, "w": 96, "h": 96,
                     "colour": "#00000000", "children": [
                        {"name": "badge", "kind": "panel", "anchor": "bottom-right", "x": 2,
                         "y": 2, "w": 28, "h": 26, "colour": "#100c08f0", "border": "#9a7c48ff",
                         "children": [
                            {"name": "level", "kind": "label", "x": 0, "y": 0, "w": 28, "h": 26,
                             "text": "", "font": 8, "source": "lvl"}
                        ]}
                    ]}
                ]}
            ]}}}"##);
        let compiled = compile_with(
            ui.screen("hud").unwrap(),
            View::new(2560, 1440),
            &Skins::default(),
            &bindings,
        );
        let level = compiled.overlay.widgets().iter().find_map(|w| match w {
            Widget::Label(l) if l.name == "level" => Some((l.text.clone(), l.rect)),
            _ => None,
        });
        let (text, rect) = level.expect("the level label is in the overlay");
        assert_eq!(text, "7");
        assert!(rect.w >= 50 && rect.h >= 50, "{rect:?}");
        // With the game's faces, the overlay draws the number's glyphs.
        let Ok(corpus) = std::env::var("SPELLFORCE_CORPUS") else {
            return;
        };
        let mut loader = crate::assets::AssetLoader::new(crate::DirSource::new(corpus));
        let Ok(fonts) = FontSet::load(&mut loader, 1440, &[6, 7, 8, 9]) else {
            return;
        };
        let mut surface = sf_render::hud::Surface::new(2560, 1440).unwrap();
        let drawn = compiled.draw_overlay(&mut surface, &fonts);
        assert!(drawn.glyph_texels > 0, "{drawn:?}");
        // The combined example's level number sits within the depth a document keeps.
        let example = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/editor/examples/ui-combined/ui/screens.json"
        ))
        .unwrap();
        let ui = ModUi::parse(&example).unwrap();
        let mut bindings = Bindings::new();
        bindings.set_text("selection.level", "12");
        let compiled = compile_with(
            ui.screen("hud").unwrap(),
            View::new(2560, 1440),
            &Skins::default(),
            &bindings,
        );
        let shown = compiled.overlay.widgets().iter().any(
            |w| matches!(w, Widget::Label(l) if l.name == "hero-block-level" && l.text == "12"),
        );
        assert!(
            shown,
            "the example's level label is drawn over the portrait"
        );
        let badge_drawn = |compiled: &Compiled| {
            compiled
                .overlay
                .widgets()
                .iter()
                .any(|w| matches!(w, Widget::Fill(f) if f.name.starts_with("hero-block-level")))
        };
        assert!(badge_drawn(&compiled));
        // A group has no level: the badge goes with its text.
        bindings.set_text("selection.level", "");
        let compiled = compile_with(
            ui.screen("hud").unwrap(),
            View::new(2560, 1440),
            &Skins::default(),
            &bindings,
        );
        assert!(!badge_drawn(&compiled));
    }

    #[test]
    fn a_fitting_panel_ends_at_its_last_shown_child() {
        let ui = doc(
            r#"{"format":1,"screens":{"hud":{"title":"HUD","base":"hud","elements":[
            {"name":"strip","kind":"panel","anchor":"bottom-center","x":0,"y":90,"w":414,"h":44,
             "padding":4,"fit":true,"children":[
              {"name":"a","kind":"portrait","anchor":"top-left","x":0,"y":0,"w":32,"h":36,"source":"p.0"},
              {"name":"b","kind":"portrait","anchor":"top-left","x":34,"y":0,"w":32,"h":36,"source":"p.1"},
              {"name":"c","kind":"portrait","anchor":"top-left","x":68,"y":0,"w":32,"h":36,"source":"p.2"}
            ]}]}}}"#,
        );
        assert!(
            ModUi::parse(ui.to_json().as_bytes())
                .unwrap()
                .screen("hud")
                .unwrap()
                .elements[0]
                .fit
        );
        let mut bindings = Bindings::new();
        let strip = |bindings: &Bindings| {
            compile_with(
                ui.screen("hud").unwrap(),
                View::new(1920, 1080),
                &Skins::default(),
                bindings,
            )
            .rects
            .iter()
            .find(|(n, _)| n == "strip")
            .map(|(_, r)| *r)
            .unwrap()
        };
        let unit = View::new(1920, 1080).unit();
        let wide = strip(&bindings);
        assert_eq!(wide.w, (108.0 * unit).round() as u32);
        let hidden = Bound {
            hidden: true,
            ..Bound::default()
        };
        bindings.set("p.2", hidden);
        let two = strip(&bindings);
        assert_eq!(two.w, (74.0 * unit).round() as u32);
        assert_eq!(two.h, wide.h);
        // The anchor holds it: still centred on the window.
        let centre = |r: Rect| r.x * 2 + r.w as i32;
        assert!((centre(two) - 1920).abs() <= 1, "{two:?}");
    }

    #[test]
    fn a_bordered_panel_draws_its_frame_no_host_skin_and_pads_its_children() {
        let ui = doc(r##"{"screens": {"hud": {"elements": [
                {"name": "p", "kind": "panel", "x": 0, "y": 0, "w": 200, "h": 100,
                 "colour": "#100c08e6", "border": "#9a7c48ff", "padding": 10, "children": [
                    {"name": "t", "kind": "label", "x": 0, "y": 0, "w": 50, "h": 26, "text": "a"}
                ]},
                {"name": "q", "kind": "panel", "x": 0, "y": 200, "w": 50, "h": 50}
            ]}}}"##);
        let screen = ui.screen("hud").unwrap();
        let skins = Skins {
            panel: Some(Skin::empty()),
            ..Skins::default()
        };
        let compiled = compile(screen, View::new(1920, 1080), &skins);
        let rect = |name: &str| compiled.rects.iter().find(|(n, _)| n == name).unwrap().1;
        let (p, t) = (rect("p"), rect("t"));
        // 10 units of padding at 1.5 px a unit.
        assert_eq!((t.x - p.x, t.y - p.y), (15, 15));
        let images = |name: &str| {
            compiled.screen.widgets().iter().any(|w| {
                matches!(w, Widget::Image(i) | Widget::Stretched(i) | Widget::Nine(i, _)
                    if i.name == name)
            })
        };
        // The bordered, coloured panel is fill + frame; the bare one keeps the host's skin.
        assert!(!images("p"));
        assert!(images("q"));
        let borders = compiled
            .screen
            .widgets()
            .iter()
            .filter(|w| matches!(w, Widget::Fill(f) if f.name.starts_with("p.border")))
            .count();
        assert_eq!(borders, 4);
        // The label sits in the padded content, not on the frame.
        let label = compiled
            .screen
            .widgets()
            .iter()
            .find_map(|w| match w {
                Widget::Label(l) if l.name == "t" => Some(l.rect),
                _ => None,
            })
            .unwrap();
        assert!(label.x >= p.x + 15 && label.y >= p.y + 15);
    }

    #[test]
    fn ui_actions_are_a_closed_list_read_and_written_by_name() {
        for action in UiAction::all() {
            assert_eq!(UiAction::from_name(&action.name()), Some(action));
            // No UI action shadows a command of the HUD's list.
            assert!(Command::from_name(&action.name()).is_none());
        }
        assert_eq!(
            UiAction::from_name("mode.attack"),
            Some(UiAction::Mode(crate::cmdstrip::CommandMode::Attack))
        );
        assert_eq!(UiAction::from_name("stop"), Some(UiAction::Stop));
        assert_eq!(UiAction::from_name("build-menu"), Some(UiAction::BuildMenu));
        assert_eq!(UiAction::from_name("group.1"), Some(UiAction::Group(0)));
        assert_eq!(UiAction::from_name("group.7"), None);
        let ui = doc(r#"{"screens": {"main-menu": {"base": "menu", "elements": [
                {"name": "s", "kind": "button", "x": 0, "y": 0, "w": 50, "h": 26,
                 "action": "menu.settings"},
                {"name": "g", "kind": "button", "x": 0, "y": 40, "w": 50, "h": 26,
                 "action": "group.2"}
            ]}}}"#);
        let screen = ui.screen("main-menu").unwrap();
        assert_eq!(
            screen.elements[0].ui_action,
            Some(UiAction::Menu(crate::main_menu::MenuAction::Options))
        );
        let compiled = compile(screen, View::new(1920, 1080), &Skins::default());
        assert_eq!(
            compiled.actions,
            [
                Action::Ui(UiAction::Menu(crate::main_menu::MenuAction::Options)),
                Action::Ui(UiAction::Group(1)),
            ]
        );
        let again = ModUi::parse(ui.to_json().as_bytes()).unwrap();
        assert_eq!(again, ui);
        // A name outside the list is skipped and logged, as an unknown command is.
        let odd = doc(r#"{"screens": {"hud": {"elements": [
                {"name": "x", "kind": "button", "x": 0, "y": 0, "w": 9, "h": 9,
                 "action": "menu.delete-saves"}]}}}"#);
        assert!(odd
            .screen("hud")
            .unwrap()
            .elements
            .iter()
            .all(|x| x.action.is_none() && x.ui_action.is_none()));
        assert!(!odd.skipped.is_empty());
    }

    #[test]
    fn anchors_keep_elements_on_their_edge_at_every_resolution() {
        let ui = doc(SAMPLE);
        let screen = ui.screen("hud").unwrap();
        let skins = Skins {
            panel: Some(Skin::empty()),
            ..Skins::default()
        };
        for (w, h, unit) in [
            (1920u32, 1080u32, 1.5f32),
            (2560, 1440, 2.0),
            (3440, 1440, 2.0),
            (3840, 2160, 2.0),
        ] {
            let mut compiled = compile(screen, View::new(w, h), &skins);
            let bar = compiled.screen.rect_mut("bar").unwrap();
            // bottom-centre: 1280u wide (clipped by nothing; it is wider than the logical screen
            // at 1080p only if the unit is bigger than 1), 8u above the bottom edge.
            assert_eq!(bar.w, (1280.0 * unit).round() as u32, "{w}x{h}");
            assert_eq!(
                bar.x as f32,
                (w as f32 - bar.w as f32) / 2.0,
                "centred at {w}x{h}"
            );
            assert_eq!(
                bar.y + bar.h as i32,
                h as i32 - (MARGIN as f32 * unit).round() as i32,
                "on the bottom edge at {w}x{h}"
            );
            let pause = compiled.screen.rect_mut("pause").unwrap();
            assert_eq!(
                pause.x + pause.w as i32,
                w as i32 - (MARGIN as f32 * unit).round() as i32,
                "on the right edge at {w}x{h}"
            );
            assert_eq!(pause.y, (MARGIN as f32 * unit).round() as i32);
        }
    }

    #[test]
    fn a_wider_window_shows_more_and_not_bigger_buttons() {
        // The same element is the same pixel size at 2560x1440 and 3440x1440 (both 2.0), and the
        // extra 880 pixels are open space between anchored blocks.
        let ui = doc(SAMPLE);
        let screen = ui.screen("hud").unwrap();
        let skins = Skins {
            panel: Some(Skin::empty()),
            ..Skins::default()
        };
        let mut a = compile(screen, View::new(2560, 1440), &skins);
        let mut b = compile(screen, View::new(3440, 1440), &skins);
        let (a_pause, b_pause) = (
            a.screen.rect_mut("pause").unwrap(),
            b.screen.rect_mut("pause").unwrap(),
        );
        assert_eq!((a_pause.w, a_pause.h), (b_pause.w, b_pause.h));
        // Top-right: the button keeps its size and follows the right edge.
        assert_eq!(b_pause.x - a_pause.x, 880);
        assert_eq!(
            a.screen.rect_mut("bar").unwrap().w,
            b.screen.rect_mut("bar").unwrap().w
        );
        assert_eq!(
            b.screen.rect_mut("bar").unwrap().x - a.screen.rect_mut("bar").unwrap().x,
            440
        );
    }

    #[test]
    fn the_fixed_class_keeps_the_canvas_mapping() {
        let ui = doc(r#"{"screens": {"hud": {"scale": "fixed", "elements": [
                {"name": "b", "kind": "button", "x": 100, "y": 100, "w": 50, "h": 20}
            ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        let mut compiled = compile(screen, View::new(1920, 1080), &Skins::default());
        let rect = compiled.screen.rect_mut("b").unwrap();
        assert_eq!(rect.x, (100.0f32 * 1920.0 / 1024.0).round() as i32);
        assert_eq!(rect.y, (100.0f32 * 1080.0 / 768.0).round() as i32);
        // Shared edges stay shared: the width is the difference of the rounded edges.
        assert_eq!(
            rect.w,
            (150.0f32 * 1920.0 / 1024.0).round() as u32
                - (100.0f32 * 1920.0 / 1024.0).round() as u32
        );
    }

    #[test]
    fn a_scripted_button_runs_its_handler_once() {
        let ui = doc(SAMPLE);
        let screen = ui.screen("hud").unwrap();
        let mut compiled = compile(screen, View::new(1920, 1080), &Skins::default());
        let pause = compiled.screen.rect_mut("pause").unwrap();
        let (x, y) = (pause.x + 2, pause.y + 2);
        assert_eq!(
            compiled.click(x, y),
            Some(Action::Script("ui.pause".to_string()))
        );
        // A click outside every button runs nothing.
        assert_eq!(compiled.click(5, 5), None);
        // The registered runner is what a script goes through.
        let calls = std::rc::Rc::new(RefCell::new(Vec::new()));
        let seen = std::rc::Rc::clone(&calls);
        set_handler_runner(Some(Box::new(move |name: &str| {
            seen.borrow_mut().push(name.to_string());
            Ok("ran".to_string())
        })));
        let action = compiled.click(x, y).unwrap();
        if let Action::Script(name) = action {
            assert_eq!(run_handler(&name), Ok("ran".to_string()));
        }
        assert_eq!(&*calls.borrow(), &["ui.pause".to_string()]);
        set_handler_runner(None);
        assert!(run_handler("ui.pause").is_err());
    }

    #[test]
    fn a_hidden_element_is_neither_drawn_nor_hit() {
        let ui = doc(r#"{"screens": {"hud": {"elements": [
                {"name": "gone", "kind": "button", "visible": false,
                 "x": 10, "y": 10, "w": 100, "h": 40}
            ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        let mut compiled = compile(screen, View::new(1920, 1080), &Skins::default());
        assert!(compiled.screen.rect_mut("gone").is_none());
        assert!(compiled.screen.buttons().next().is_none());
    }

    #[test]
    fn narrow_and_wide_elements_come_and_go_with_the_width() {
        let ui = doc(r#"{"screens": {"hud": {"elements": [
                {"name": "second", "kind": "panel", "min-width": 1500,
                 "x": 0, "y": 0, "w": 10, "h": 10}
            ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        let skins = Skins {
            panel: Some(Skin::empty()),
            ..Skins::default()
        };
        // 2560x1440 = 1280 logical units: too narrow.
        let mut narrow = compile(screen, View::new(2560, 1440), &skins);
        assert!(narrow.screen.rect_mut("second").is_none());
        // 3440x1440 = 1720: wide enough.
        let mut wide = compile(screen, View::new(3440, 1440), &skins);
        assert!(wide.screen.rect_mut("second").is_some());
    }

    #[test]
    fn children_are_placed_inside_their_parent() {
        let ui = doc(r#"{"screens": {"hud": {"elements": [
                {"name": "grid", "kind": "panel", "x": 100, "y": 100, "w": 200, "h": 100,
                 "children": [
                    {"name": "cell", "kind": "button", "anchor": "bottom-right",
                     "x": 0, "y": 0, "w": 20, "h": 20}
                 ]}
            ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        let skins = Skins {
            panel: Some(Skin::empty()),
            ..Skins::default()
        };
        let mut compiled = compile(screen, View::new(1920, 1080), &skins);
        let parent = *compiled.screen.rect_mut("grid").unwrap();
        let cell = *compiled.screen.rect_mut("cell").unwrap();
        assert_eq!(cell.x + cell.w as i32, parent.x + parent.w as i32);
        assert_eq!(cell.y + cell.h as i32, parent.y + parent.h as i32);
    }

    #[test]
    fn a_hud_screen_replaces_the_hud_by_default_and_can_say_otherwise() {
        let ui = doc(SAMPLE);
        assert_eq!(ui.screen("hud").unwrap().replaces, ["hud"]);
        // The default is not written, and reading back keeps it.
        let text = ui.to_json();
        assert!(!text.contains("\"replaces\""), "{text}");
        assert_eq!(ModUi::parse(text.as_bytes()).unwrap(), ui);
        // An overlay says so with an empty list; that is written and kept.
        let overlay = doc(r#"{"screens": {"hud": {"base": "hud", "replaces": [],
            "elements": []}}}"#);
        assert!(overlay.screen("hud").unwrap().replaces.is_empty());
        let text = overlay.to_json();
        assert!(text.contains("\"replaces\": []"), "{text}");
        assert_eq!(ModUi::parse(text.as_bytes()).unwrap(), overlay);
        // A menu screen replaces nothing by default.
        let menu = doc(r#"{"screens": {"main-menu": {"base": "menu", "elements": []}}}"#);
        assert!(menu.screen("main-menu").unwrap().replaces.is_empty());
    }

    #[test]
    fn a_bound_source_wins_over_the_documents_own_values() {
        let ui = doc(r#"{"screens": {"hud": {"elements": [
            {"name": "wood", "kind": "label", "text": "0", "source": "resource.0"},
            {"name": "life", "kind": "bar", "w": 100, "h": 10, "value": 10,
             "source": "selection.life"},
            {"name": "gone", "kind": "label", "text": "x", "source": "nothing"},
            {"name": "map", "kind": "minimap", "w": 100, "h": 100, "source": "minimap"},
            {"name": "hidden", "kind": "label", "text": "x", "source": "hidden"}
        ]}}}"#);
        let screen = ui.screen("hud").unwrap();
        let bindings = Bindings::new()
            .with(
                "resource.0",
                Bound {
                    text: Some("320".to_string()),
                    ..Bound::default()
                },
            )
            .with(
                "selection.life",
                Bound {
                    value: Some(80),
                    ..Bound::default()
                },
            )
            .with(
                "hidden",
                Bound {
                    hidden: true,
                    ..Bound::default()
                },
            );
        let mut compiled = compile_with(
            screen,
            View::new(1920, 1080),
            &Skins {
                bar: Some(Skin::empty()),
                bar_fill: Some(Skin::empty()),
                ..Skins::default()
            },
            &bindings,
        );
        assert_eq!(
            compiled.screen.label_mut("wood").unwrap().text,
            "320",
            "the live text wins over the document's"
        );
        let track = *compiled.screen.rect_mut("life").unwrap();
        assert_eq!(
            compiled.screen.rect_mut("life.fill").unwrap().w,
            track.w * 80 / 100,
            "the live value fills the bar"
        );
        assert!(compiled.screen.rect_mut("hidden").is_none());
        // The minimap is a host-drawn special with its placed rectangle.
        let special = compiled
            .specials
            .iter()
            .find(|s| s.name == "map")
            .expect("the minimap");
        assert_eq!(special.kind, Kind::Minimap);
        assert_eq!(special.source.as_deref(), Some("minimap"));
    }

    #[test]
    fn the_registry_reads_the_mod_tree() {
        let files: BTreeMap<String, Vec<u8>> = [(UI_PATH.to_string(), SAMPLE.as_bytes().to_vec())]
            .into_iter()
            .collect();
        let lines = register_all(|path| files.get(path).cloned());
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(registered().unwrap().screen("hud").unwrap().title, "HUD");
        let lines = register_all(|_| None);
        assert!(lines.is_empty());
        assert!(registered().is_none());
    }
}
