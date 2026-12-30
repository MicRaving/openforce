// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods page (ours, MOD-OPT-01): the active mods and the options their `sfmod.json` offers,
//! editable in the game.
//!
//! The original's options window is a fixed table of rows (`options::SPECS`) in seven tab slots
//! that fill the panel's width, so a mod's rows cannot be a tab of it. The Mods page is a screen
//! of its own, opened by the Mods button of the settings page (shown only when a loaded mod
//! offers options), in the same art: the pre-game landscape, the frame, gold buttons. Each option
//! is a row: its label, then the value between two arrows (a switch for a bool). Accept hands the
//! changed values back as `(settings key, value)`; the app stores them as `Mods.<id>.<key>`.

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::charcreate::{trio, BUTTON_FONT, GOLD, LABEL_FONT};
use crate::skin::Skin;
use crate::text::FontSet;
use crate::tree::{ButtonSpec, Kept, Kind, LayoutTable, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// What kind of value an option row holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKind {
    Bool,
    Int { min: i32, max: i32 },
    Choice(Vec<String>),
}

/// One option row.
#[derive(Clone, Debug)]
pub struct OptionRow {
    /// The settings key (`<mod id>.<option key>`, under the `Mods` section).
    pub key: String,
    pub label: String,
    pub kind: RowKind,
    pub value: i32,
    /// The option's default (the Reset of the settings' Mods tab).
    pub default: i32,
}

/// One active mod and its options.
#[derive(Clone, Debug)]
pub struct ModsEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub options: Vec<OptionRow>,
    /// A mod of the original's layout, not converted (MOD-02-50): its heading carries the badge
    /// and the page shows the banner.
    pub legacy: bool,
}

/// A control's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModsAction {
    /// Change the value of the row `(entry, option)` by a step (+1 / -1; a bool flips).
    Step(usize, usize, i32),
    Accept,
    Back,
}

/// What the page reports to the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModsEvent {
    /// Accept: every option's `(settings key, value)`.
    Accepted(Vec<(String, i32)>),
    /// Back or Escape: nothing changes.
    Closed,
}

/// The title `lbHeader_Main` on the pre-game frame, under the `Mods` tab's button (ours, no
/// engine page): the same header slot as the free-game page (`baseline 26`, UI-01-66 round 2),
/// drawn as a 16-px label rectangle 13 px above its baseline.
const TITLE_BASELINE: i32 = 26;
const LABEL_BASELINE_UP: i32 = 13;
/// Rows that fit a page.
pub const PAGE_ROWS: usize = 11;
const ROW_Y: i32 = 140;
const ROW_STEP: i32 = 42;
const WHITE: [u8; 3] = [255, 255, 255];

/// The Mods page.
pub struct ModsPanel {
    entries: Vec<ModsEntry>,
    scroll: usize,
    background: Skin,
    frame: Skin,
    shade: Skin,
    gold: Arc<ButtonSkins>,
    back: Arc<ButtonSkins>,
    accept: Arc<ButtonSkins>,
    title: String,
    empty: String,
    /// The widget tree and its kept picture (UI-TREE-12).
    kept: Kept<ModsAction>,
}

/// The screen's name, the first segment of every path.
pub const SCREEN_NAME: &str = "UiMods";

/// The line shown when no active mod offers options (ours; translated by `own_text`).
pub const EMPTY_TEXT: &str = "No active mod offers options.";

/// One line of the page: a mod's heading or one of its options.
enum Line {
    Heading(usize),
    Option(usize, usize),
}

impl ModsPanel {
    /// Build the page over the install's art.
    pub fn new(loader: &mut AssetLoader, entries: Vec<ModsEntry>) -> R<Self> {
        let mut panel = Self {
            entries,
            scroll: 0,
            background: Skin::load(loader, "ui_bgr_pregame_landscape_bg")?,
            frame: Skin::load(loader, "ui_bgr_pregame_border")?,
            shade: Skin::load(loader, "ui_bgr_pregame_border_transparency")?,
            gold: trio(loader, "ui_btn_standardgold")?,
            back: trio(loader, "ui_btn_nav_back")?,
            accept: trio(loader, "ui_btn_nav_accept")?,
            title: crate::own_text::tr("Mods"),
            empty: crate::own_text::tr(EMPTY_TEXT),
            kept: Kept::new(Tree::new(SCREEN_NAME)),
        };
        panel.kept = Kept::new(panel.build_tree()?);
        Ok(panel)
    }

    /// The legacy flat screen of the state now shown: the reference the tree is proven against
    /// (UI-TREE-06); the game draws the tree.
    pub fn legacy_screen(&self) -> Screen<ModsAction> {
        self.build_screen()
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<ModsAction> {
        self.kept.tree()
    }

    /// The window-sized picture: the kept one with the damaged parts repainted.
    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<sf_render::gpu::Frame>> {
        self.kept.image(fonts, view)
    }

    /// The layout table (UI-TREE-12): the page's rows are `rows.slot<i>` groups, each with a
    /// `heading`, an option `label`, a `switch` (bool), a `down` / `value` / `up` triple.
    pub fn layout(&self) -> LayoutTable {
        let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        let (fw, fh) = self.frame.size();
        let (sw, sh) = self.shade.size();
        let (bw, bh) = self.gold.normal.size();
        let (backw, backh) = self.back.normal.size();
        let (aw, ah) = self.accept.normal.size();
        let mut table = LayoutTable::new()
            .row("Background", canvas)
            .row("imgFrameShade", Rect::new(11, 6, sw, sh))
            .row("imgFrame", Rect::new(11, 6, fw, fh))
            .row(
                "lbHeader_Main",
                Rect::new(0, TITLE_BASELINE - LABEL_BASELINE_UP, CANVAS_WIDTH, 16),
            )
            // The legacy mods' banner, under the title (MOD-02-55).
            .row("lbLegacy0", Rect::new(16, 58, CANVAS_WIDTH - 32, 20))
            .row("lbLegacy1", Rect::new(16, 80, CANVAS_WIDTH - 32, 20))
            .row("lbEmpty", Rect::new(0, 300, CANVAS_WIDTH, 20))
            .row("rows", canvas)
            .row("btBack", Rect::new(54, 687, backw, backh))
            .row("btAccept", Rect::new(909, 687, aw, ah));
        for slot in 0..PAGE_ROWS {
            let y = ROW_Y + i32::try_from(slot).unwrap_or(0) * ROW_STEP;
            let at = |part: &str| format!("rows.slot{slot}.{part}");
            table.insert(&format!("rows.slot{slot}"), canvas);
            table.insert(&at("heading"), Rect::new(110, y, 800, 20));
            table.insert(&at("label"), Rect::new(140, y, 280, 20));
            table.insert(&at("switch"), Rect::new(430, y - 6, bw, bh));
            table.insert(&at("down"), Rect::new(430, y - 6, bw, bh));
            table.insert(&at("value"), Rect::new(640, y, 120, 20));
            table.insert(&at("up"), Rect::new(780, y - 6, bw, bh));
        }
        table
    }

    /// The heading of one entry: its name, version and, for a legacy one, the badge.
    fn heading(entry: &ModsEntry) -> String {
        let badge = if entry.legacy {
            format!(" [{}]", crate::own_text::tr(crate::custom::NOT_CONVERTED))
        } else {
            String::new()
        };
        format!("{} {}{badge}", entry.name, entry.version)
            .trim()
            .to_string()
    }

    /// The two lines of the legacy banner: the first names the first legacy mod, the second says
    /// what converting it gives. Empty strings when no entry is legacy.
    fn legacy_lines(entries: &[ModsEntry]) -> [String; 2] {
        match entries.iter().find(|e| e.legacy) {
            Some(entry) => [
                crate::own_text::tr_with(crate::custom::LEGACY_BANNER, &entry.name),
                crate::own_text::tr(crate::custom::LEGACY_BANNER_HINT),
            ],
            None => [String::new(), String::new()],
        }
    }

    /// The widget tree: the page's fixed set of nodes; scrolling and stepping a value change the
    /// slots' texts, actions and visibility through setters.
    fn build_tree(&self) -> R<Tree<ModsAction>> {
        let refuse =
            |e: crate::tree::TreeError| sf_render::err(sf_render::ErrorKind::Schema, e.to_string());
        let mut tree = Tree::with_layout(SCREEN_NAME, self.layout());
        let root = tree.root();
        tree.add(root, "Background", Kind::Image(self.background.clone()))
            .map_err(refuse)?;
        let shade = tree
            .add(root, "imgFrameShade", Kind::Image(self.shade.clone()))
            .map_err(refuse)?;
        tree.set_opacity(shade, 128);
        tree.add(root, "imgFrame", Kind::Image(self.frame.clone()))
            .map_err(refuse)?;
        tree.add(
            root,
            "lbHeader_Main",
            Kind::text(self.title.to_uppercase(), LABEL_FONT, Align::Centre, GOLD),
        )
        .map_err(refuse)?;
        for (i, line) in Self::legacy_lines(&self.entries).into_iter().enumerate() {
            let id = tree
                .add(
                    root,
                    &format!("lbLegacy{i}"),
                    Kind::text(line.clone(), LABEL_FONT, Align::Left, GOLD),
                )
                .map_err(refuse)?;
            tree.set_hidden(id, line.is_empty());
        }
        if self.entries.is_empty() {
            tree.add(
                root,
                "lbEmpty",
                Kind::text(self.empty.clone(), LABEL_FONT, Align::Centre, WHITE),
            )
            .map_err(refuse)?;
        }
        let rows = tree.add_group(root, "rows").map_err(refuse)?;
        let step = |caption: &str| ButtonSpec {
            skins: self.gold.clone(),
            caption: caption.to_string(),
            font: BUTTON_FONT,
            colour: [0, 0, 0],
            action: ModsAction::Back,
            tag: 0,
            enabled: true,
            tip: None,
        };
        for slot in 0..PAGE_ROWS {
            let group = tree
                .add_group(rows, &format!("slot{slot}"))
                .map_err(refuse)?;
            tree.add(
                group,
                "heading",
                Kind::text("", LABEL_FONT, Align::Left, GOLD),
            )
            .map_err(refuse)?;
            tree.add(
                group,
                "label",
                Kind::text("", LABEL_FONT, Align::Left, WHITE),
            )
            .map_err(refuse)?;
            tree.add_button(group, "switch", step("")).map_err(refuse)?;
            tree.add_button(group, "down", step("<")).map_err(refuse)?;
            tree.add(
                group,
                "value",
                Kind::text("", LABEL_FONT, Align::Centre, GOLD),
            )
            .map_err(refuse)?;
            tree.add_button(group, "up", step(">")).map_err(refuse)?;
        }
        tree.add_button(
            root,
            "btBack",
            ButtonSpec {
                skins: self.back.clone(),
                caption: String::new(),
                font: BUTTON_FONT,
                colour: WHITE,
                action: ModsAction::Back,
                tag: 900,
                enabled: true,
                tip: None,
            },
        )
        .map_err(refuse)?;
        tree.add_button(
            root,
            "btAccept",
            ButtonSpec {
                skins: self.accept.clone(),
                caption: String::new(),
                font: BUTTON_FONT,
                colour: WHITE,
                action: ModsAction::Accept,
                tag: 901,
                enabled: true,
                tip: None,
            },
        )
        .map_err(refuse)?;
        crate::mod_layout::apply_registered_tree(&mut tree);
        self.fill(&mut tree);
        Ok(tree)
    }

    /// Put the page now shown (the scroll position and the values) into the slots.
    fn fill(&self, tree: &mut Tree<ModsAction>) {
        let lines = self.lines();
        let mut tag = 0u32;
        for slot in 0..PAGE_ROWS {
            let path = |part: &str| format!("rows.slot{slot}.{part}");
            let id = |tree: &Tree<ModsAction>, part: &str| tree.id(&path(part));
            let (heading, label, switch, down, value, up) = (
                id(tree, "heading"),
                id(tree, "label"),
                id(tree, "switch"),
                id(tree, "down"),
                id(tree, "value"),
                id(tree, "up"),
            );
            let line = lines.get(self.scroll + slot);
            let head = match line {
                Some(Line::Heading(e)) => self.entries.get(*e).map(Self::heading),
                _ => None,
            };
            let option = match line {
                Some(Line::Option(e, o)) => self
                    .entries
                    .get(*e)
                    .and_then(|en| en.options.get(*o))
                    .map(|row| (*e, *o, row)),
                _ => None,
            };
            let show = |tree: &mut Tree<ModsAction>, id: Option<crate::tree::NodeId>, on: bool| {
                if let Some(id) = id {
                    tree.set_hidden(id, !on);
                }
            };
            if let Some(id) = heading {
                tree.set_text(id, head.as_deref().unwrap_or(""));
            }
            show(tree, heading, head.is_some());
            if let Some(id) = label {
                tree.set_text(id, option.map_or("", |(_, _, row)| row.label.as_str()));
            }
            show(tree, label, option.is_some());
            let is_bool = option.is_some_and(|(_, _, row)| row.kind == RowKind::Bool);
            let is_step = option.is_some() && !is_bool;
            if let (Some(id), Some((e, o, row))) = (switch, option.filter(|_| is_bool)) {
                tag += 1;
                tree.set_text(id, &Self::value_text(row));
                tree.set_action(id, Some(ModsAction::Step(e, o, 1)));
                tree.set_tag(id, tag);
            }
            show(tree, switch, is_bool);
            if let (Some(down), Some(value), Some(up), Some((e, o, row))) =
                (down, value, up, option.filter(|_| is_step))
            {
                tag += 2;
                tree.set_action(down, Some(ModsAction::Step(e, o, -1)));
                tree.set_tag(down, tag);
                tree.set_text(value, &Self::value_text(row));
                tree.set_action(up, Some(ModsAction::Step(e, o, 1)));
                tree.set_tag(up, tag + 1);
            }
            show(tree, down, is_step);
            show(tree, value, is_step);
            show(tree, up, is_step);
        }
    }

    /// Refill the slots through setters (the tree is moved out so `fill` can borrow the panel).
    fn refresh(&mut self) {
        let mut tree = std::mem::replace(self.kept.tree_mut(), Tree::new(SCREEN_NAME));
        self.fill(&mut tree);
        *self.kept.tree_mut() = tree;
    }

    /// The entries with their values as edited.
    pub fn entries(&self) -> &[ModsEntry] {
        &self.entries
    }

    /// Every option's `(settings key, value)`.
    pub fn values(&self) -> Vec<(String, i32)> {
        self.entries
            .iter()
            .flat_map(|e| e.options.iter().map(|o| (o.key.clone(), o.value)))
            .collect()
    }

    /// The page's lines in order.
    fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        for (e, entry) in self.entries.iter().enumerate() {
            out.push(Line::Heading(e));
            for o in 0..entry.options.len() {
                out.push(Line::Option(e, o));
            }
        }
        out
    }

    pub fn wheel(&mut self, rows: i32) {
        let max = self.lines().len().saturating_sub(PAGE_ROWS);
        let at = i64::try_from(self.scroll).unwrap_or(0) + i64::from(rows);
        self.scroll = usize::try_from(at.clamp(0, i64::try_from(max).unwrap_or(0))).unwrap_or(0);
        self.refresh();
    }

    /// One pointer event on the canvas position (`(-1, -1)`: outside): `None` a move, `Some(true)`
    /// a press, `Some(false)` a release, through the tree's one route. The page's event, if any.
    pub fn pointer(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<ModsEvent> {
        let action = self.kept.pointer(x, y, pressed)?;
        self.act(action)
    }

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer(x, y, None);
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer(x, y, Some(true));
    }

    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<ModsEvent> {
        self.pointer(x, y, Some(false))
    }

    /// Escape closes without changes, Enter accepts.
    pub fn key(&mut self, accept: bool) -> Option<ModsEvent> {
        self.act(if accept {
            ModsAction::Accept
        } else {
            ModsAction::Back
        })
    }

    /// Apply a control's action.
    pub fn act(&mut self, action: ModsAction) -> Option<ModsEvent> {
        match action {
            ModsAction::Accept => Some(ModsEvent::Accepted(self.values())),
            ModsAction::Back => Some(ModsEvent::Closed),
            ModsAction::Step(e, o, delta) => {
                if let Some(row) = self
                    .entries
                    .get_mut(e)
                    .and_then(|entry| entry.options.get_mut(o))
                {
                    let (lo, hi) = match &row.kind {
                        RowKind::Bool => (0, 1),
                        RowKind::Int { min, max } => (*min, *max),
                        RowKind::Choice(c) => {
                            (0, i32::try_from(c.len().saturating_sub(1)).unwrap_or(0))
                        }
                    };
                    row.value = if row.kind == RowKind::Bool {
                        1 - row.value.clamp(0, 1)
                    } else {
                        row.value.saturating_add(delta).clamp(lo, hi)
                    };
                }
                self.refresh();
                None
            }
        }
    }

    /// The text a row's value shows.
    pub fn value_text(row: &OptionRow) -> String {
        match &row.kind {
            // Rows 4535 / 25425 of the text table, in the text language (own_text).
            RowKind::Bool => crate::own_text::tr(if row.value != 0 { "On" } else { "Off" }),
            RowKind::Int { .. } => row.value.to_string(),
            RowKind::Choice(c) => usize::try_from(row.value)
                .ok()
                .and_then(|i| c.get(i))
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn label(
        w: &mut Vec<Widget<ModsAction>>,
        name: String,
        rect: Rect,
        text: String,
        align: Align,
        colour: [u8; 3],
    ) {
        w.push(Widget::Label(Label {
            name,
            rect,
            text,
            font: LABEL_FONT,
            align,
            colour,
        }));
    }

    fn step_button(
        &self,
        w: &mut Vec<Widget<ModsAction>>,
        name: String,
        at: (i32, i32),
        caption: &str,
        action: ModsAction,
        tag: u32,
    ) {
        let skins = self.gold.clone();
        let (bw, bh) = skins.normal.size();
        w.push(Widget::Button(Button {
            name,
            rect: Rect::new(at.0, at.1, bw, bh),
            skins,
            caption: caption.to_string(),
            font: BUTTON_FONT,
            colour: [0, 0, 0],
            action,
            tag,
            enabled: true,
            hint: None,
        }));
    }

    /// The legacy flat screen (the reference of the proofs).
    fn build_screen(&self) -> Screen<ModsAction> {
        let mut w: Vec<Widget<ModsAction>> = Vec::new();
        w.push(Widget::Image(Image {
            name: "Background".into(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: self.background.clone(),
        }));
        let (fw, fh) = self.frame.size();
        w.push(Widget::Image(Image {
            name: "imgFrame".into(),
            rect: Rect::new(11, 6, fw, fh),
            skin: self.frame.clone(),
        }));
        Self::label(
            &mut w,
            "lbHeader_Main".into(),
            Rect::new(0, TITLE_BASELINE - LABEL_BASELINE_UP, CANVAS_WIDTH, 16),
            self.title.to_uppercase(),
            Align::Centre,
            GOLD,
        );
        for (i, line) in Self::legacy_lines(&self.entries).into_iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            Self::label(
                &mut w,
                format!("lbLegacy{i}"),
                Rect::new(16, 58 + 22 * i as i32, CANVAS_WIDTH - 32, 20),
                line,
                Align::Left,
                GOLD,
            );
        }
        if self.entries.is_empty() {
            Self::label(
                &mut w,
                "lbEmpty".into(),
                Rect::new(0, 300, CANVAS_WIDTH, 20),
                self.empty.clone(),
                Align::Centre,
                WHITE,
            );
        }
        let lines = self.lines();
        let mut tag = 0u32;
        for (slot, line) in lines.iter().skip(self.scroll).take(PAGE_ROWS).enumerate() {
            let y = ROW_Y + i32::try_from(slot).unwrap_or(0) * ROW_STEP;
            match line {
                Line::Heading(e) => {
                    if let Some(entry) = self.entries.get(*e) {
                        Self::label(
                            &mut w,
                            format!("lbMod{e}"),
                            Rect::new(110, y, 800, 20),
                            Self::heading(entry),
                            Align::Left,
                            GOLD,
                        );
                    }
                }
                Line::Option(e, o) => {
                    let Some(row) = self.entries.get(*e).and_then(|en| en.options.get(*o)) else {
                        continue;
                    };
                    Self::label(
                        &mut w,
                        format!("lbOption{e}_{o}"),
                        Rect::new(140, y, 280, 20),
                        row.label.clone(),
                        Align::Left,
                        WHITE,
                    );
                    if row.kind == RowKind::Bool {
                        // One switch showing its state.
                        let skins = self.gold.clone();
                        let (bw, bh) = skins.normal.size();
                        tag += 1;
                        w.push(Widget::Button(Button {
                            name: format!("btOption{e}_{o}"),
                            rect: Rect::new(430, y - 6, bw, bh),
                            skins,
                            caption: Self::value_text(row),
                            font: BUTTON_FONT,
                            colour: [0, 0, 0],
                            action: ModsAction::Step(*e, *o, 1),
                            tag,
                            enabled: true,
                            hint: None,
                        }));
                    } else {
                        tag += 2;
                        self.step_button(
                            &mut w,
                            format!("btDown{e}_{o}"),
                            (430, y - 6),
                            "<",
                            ModsAction::Step(*e, *o, -1),
                            tag,
                        );
                        Self::label(
                            &mut w,
                            format!("lbValue{e}_{o}"),
                            Rect::new(640, y, 120, 20),
                            Self::value_text(row),
                            Align::Centre,
                            GOLD,
                        );
                        self.step_button(
                            &mut w,
                            format!("btUp{e}_{o}"),
                            (780, y - 6),
                            ">",
                            ModsAction::Step(*e, *o, 1),
                            tag + 1,
                        );
                    }
                }
            }
        }
        let back = self.back.clone();
        let (bw, bh) = back.normal.size();
        w.push(Widget::Button(Button {
            name: "btBack".into(),
            rect: Rect::new(54, 687, bw, bh),
            skins: back,
            caption: String::new(),
            font: BUTTON_FONT,
            colour: WHITE,
            action: ModsAction::Back,
            tag: 900,
            enabled: true,
            hint: None,
        }));
        let accept = self.accept.clone();
        let (aw, ah) = accept.normal.size();
        w.push(Widget::Button(Button {
            name: "btAccept".into(),
            rect: Rect::new(909, 687, aw, ah),
            skins: accept,
            caption: String::new(),
            font: BUTTON_FONT,
            colour: WHITE,
            action: ModsAction::Accept,
            tag: 901,
            enabled: true,
            hint: None,
        }));
        let mut screen = Screen::new("UiMods");
        let (sw, sh) = self.shade.size();
        let mut widgets = w.into_iter();
        if let Some(first) = widgets.next() {
            screen.push(first);
        }
        screen.push_veil(
            Image {
                name: "imgFrameShade".into(),
                rect: Rect::new(11, 6, sw, sh),
                skin: self.shade.clone(),
            },
            128,
        );
        for widget in widgets {
            screen.push(widget);
        }
        crate::mod_layout::apply_registered(&mut screen);
        screen
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-12 acceptance: the page's tree equals the legacy flat screen in pixels (whole and
    //! after each partial repaint of a pointer, step and scroll run) and in what every pixel hits.
    use super::*;
    use crate::skin::UiScale;
    use crate::tree::equiv::*;
    use crate::tree::verify::compare;

    fn entries() -> Vec<ModsEntry> {
        let opt = |key: &str, kind: RowKind, value: i32| OptionRow {
            key: format!("m.{key}"),
            label: format!("Option {key}"),
            kind,
            value,
            default: 0,
        };
        let many = |id: &str, n: usize| ModsEntry {
            id: id.into(),
            name: format!("Mod {id}"),
            version: "1.2".into(),
            legacy: id == "b",
            options: (0..n)
                .map(|i| match i % 3 {
                    0 => opt(
                        &format!("{id}{i}"),
                        RowKind::Bool,
                        i32::try_from(i % 2).unwrap(),
                    ),
                    1 => opt(&format!("{id}{i}"), RowKind::Int { min: 0, max: 9 }, 4),
                    _ => opt(
                        &format!("{id}{i}"),
                        RowKind::Choice(vec!["low".into(), "mid".into(), "high".into()]),
                        1,
                    ),
                })
                .collect(),
        };
        vec![many("a", 5), many("b", 6), many("c", 4)]
    }

    fn make_panel(entries: Vec<ModsEntry>) -> Option<(ModsPanel, AssetLoader)> {
        let (mut loader, _) = setup()?;
        let panel = ModsPanel::new(&mut loader, entries).ok()?;
        Some((panel, loader))
    }

    #[test]
    fn the_tree_draws_the_legacy_pixels_at_every_scroll_and_when_empty() {
        let Some((mut panel, mut loader)) = make_panel(entries()) else {
            return;
        };
        for scroll in [0, 4, 7] {
            panel.scroll = 0;
            panel.wheel(scroll);
            let legacy = panel.legacy_screen();
            assert_same_pixels(
                &format!("mods page scroll {scroll}"),
                &mut loader,
                panel.tree(),
                &legacy,
            );
        }
        let Some((empty, mut loader)) = make_panel(Vec::new()) else {
            return;
        };
        assert_same_pixels(
            "mods page empty",
            &mut loader,
            empty.tree(),
            &empty.legacy_screen(),
        );
    }

    /// The options of the mod the release ships (`assets/mods/restored-content/sfmod.json`, twelve
    /// switches) read in full on the page: no label is wider than its cell, at the sizes the
    /// page is proven at, so the wares option's plain-words label is not cut off.
    #[test]
    fn the_shipped_mods_option_labels_fit_their_rows() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/mods/restored-content/sfmod.json"
        ))
        .unwrap();
        let options: Vec<OptionRow> = manifest["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| OptionRow {
                key: format!("restored-content.{}", o["key"].as_str().unwrap()),
                label: o["label"].as_str().unwrap().to_string(),
                kind: RowKind::Bool,
                value: 0,
                default: 0,
            })
            .collect();
        assert_eq!(options.len(), 12, "twelve switches in one mod");
        let entry = ModsEntry {
            id: "restored-content".into(),
            name: manifest["name"].as_str().unwrap().to_string(),
            version: manifest["version"].as_str().unwrap().to_string(),
            options,
            legacy: false,
        };
        let Some((panel, mut loader)) = make_panel(vec![entry]) else {
            return;
        };
        for (w, h) in SIZES {
            let fonts = fonts(&mut loader, h);
            let scale = UiScale::filling(w, h);
            let tight: Vec<_> = panel
                .legacy_screen()
                .overflowing(&fonts, scale)
                .into_iter()
                .filter(|o| o.name.ends_with(".label"))
                .map(|o| format!("{} ({} of {} px): {}", o.name, o.text_width, o.room, o.text))
                .collect();
            assert!(tight.is_empty(), "{w}x{h}: {tight:#?}");
            eprintln!("mods page {w}x{h}: all twelve option labels fit their cells");
        }
    }

    #[test]
    fn every_pixel_hits_the_same_control_at_every_scroll() {
        let Some((mut panel, _)) = make_panel(entries()) else {
            return;
        };
        for scroll in [0, 3, 7] {
            panel.scroll = 0;
            panel.wheel(scroll);
            assert_same_hits(
                &format!("mods page scroll {scroll}"),
                panel.tree(),
                &panel.legacy_screen(),
            );
        }
    }

    #[test]
    fn a_pointer_step_and_scroll_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut panel, mut loader)) = make_panel(entries()) else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let scale = UiScale::filling(w, h);
        let mut legacy = panel.legacy_screen();
        assert_eq!(panel.kept.tree_mut().take_damage(&fonts, scale), None);
        let mut kept = tree_picture(panel.tree(), &fonts, w, h);
        let up = centre(panel.tree(), "rows.slot2.up");
        let down = centre(panel.tree(), "rows.slot2.down");
        let switch = centre(panel.tree(), "rows.slot1.switch");
        let back = centre(panel.tree(), "btBack");
        // (x, y, what): 0 move, 1 down, 2 up, 3 wheel one row down, 4 wheel one row up.
        let script: [Step; 14] = [
            (up, 0),
            (up, 1),
            (up, 2),
            (down, 0),
            (down, 1),
            (down, 2),
            (switch, 1),
            (switch, 2),
            ((500, 400), 3),
            ((500, 400), 3),
            (up, 0),
            ((500, 400), 4),
            (back, 0),
            ((5, 5), 0),
        ];
        let mut partial = 0;
        for (n, ((x, y), what)) in script.into_iter().enumerate() {
            match what {
                0 => {
                    legacy.pointer_move(x, y);
                }
                1 => legacy.pointer_down(x, y),
                2 => {
                    legacy.pointer_up(x, y);
                }
                _ => {}
            }
            match what {
                0 => {
                    panel.pointer(x, y, None);
                }
                1 => {
                    panel.pointer(x, y, Some(true));
                }
                2 => {
                    panel.pointer(x, y, Some(false));
                }
                3 => panel.wheel(1),
                _ => panel.wheel(-1),
            }
            if matches!(what, 2..=4) {
                // The page's state changed: the flat screen is rebuilt, as the old page did.
                legacy = panel.legacy_screen();
            }
            let damage = panel.kept.tree_mut().take_damage(&fonts, scale);
            match &damage {
                Some(rects) => {
                    partial += 1;
                    panel
                        .kept
                        .tree()
                        .repaint(&mut kept, &fonts, scale, rects, BLACK);
                }
                None => kept = tree_picture(panel.tree(), &fonts, w, h),
            }
            let diff = compare(&kept, &legacy_picture(&legacy, &fonts, w, h)).unwrap();
            eprintln!(
                "mods page step {n} ({x}, {y}, {what}): damage {:?} -> {} differing pixels",
                damage.as_ref().map(Vec::len),
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {n}: {diff:?}");
        }
        assert!(partial >= 10, "the run repaints in parts ({partial} of 14)");
    }

    /// `cargo test -p sf-ui --release --lib modspage::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_and_step_at_4k() {
        let Some((mut panel, mut loader)) = make_panel(entries()) else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let up = centre(panel.tree(), "rows.slot2.up");
        let _ = panel.image(&fonts, view).unwrap();
        let runs = 15;
        let mut legacy = panel.legacy_screen();
        let mut flip = false;
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { up } else { (600, 700) };
            legacy.pointer_move(x, y);
            let _ = legacy_picture(&legacy, &fonts, w, h);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { up } else { (600, 700) };
            panel.pointer(x, y, None);
            let _ = panel.image(&fonts, view).unwrap();
        });
        let mut scroll = false;
        let before_scroll = median_ms(runs, || {
            scroll = !scroll;
            panel.wheel(if scroll { 3 } else { -3 });
            let _ = legacy_picture(&panel.legacy_screen(), &fonts, w, h);
        });
        let after_scroll = median_ms(runs, || {
            scroll = !scroll;
            panel.wheel(if scroll { 3 } else { -3 });
            let _ = panel.image(&fonts, view).unwrap();
        });
        eprintln!("== mods page at {w}x{h}, median of {runs} (ms) ==");
        eprintln!("hover on/off: before {before_hover:8.3} | after {after_hover:8.3}");
        eprintln!("scroll 3 rows: before {before_scroll:8.3} | after {after_scroll:8.3}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: RowKind, value: i32) -> OptionRow {
        OptionRow {
            key: "m.k".into(),
            label: "L".into(),
            kind,
            value,
            default: 0,
        }
    }

    #[test]
    fn value_text_names_the_state() {
        assert_eq!(ModsPanel::value_text(&row(RowKind::Bool, 1)), "On");
        assert_eq!(ModsPanel::value_text(&row(RowKind::Bool, 0)), "Off");
        assert_eq!(
            ModsPanel::value_text(&row(RowKind::Choice(vec!["a".into(), "b".into()]), 1)),
            "b"
        );
        assert_eq!(
            ModsPanel::value_text(&row(RowKind::Int { min: 0, max: 9 }, 7)),
            "7"
        );
    }
}
