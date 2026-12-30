// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's end statistics panel (`CUiStatistics`, UI-01-91 / 91b / 91c).
//!
//! Nine columns in a grid of players: column 0 is the team, column 1 the player's name, the rest
//! depend on the mode - Overview (Efficiency, Score), Units (created, defeated units, produced and
//! destroyed buildings, largest army) or Resources (Wood, Stone, Iron, Moonsilver, Aria, Lenya,
//! Food). The panel takes plain numbers: nothing in the engine's UI sums them.

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::charcreate::{trio, BUTTON_FONT, GOLD, LABEL_FONT};
use crate::skin::Skin;
use crate::text::{FontSet, UiStrings};
use crate::tree::{ButtonSpec, Kept, Kind, LayoutTable, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// The grid's columns, the engine's table (`0x00C0A650`): x and width on the canvas, relative to
/// the grid's left edge.
pub const COLUMNS: [(i32, u32); 9] = [
    (7, 66),
    (73, 173),
    (246, 91),
    (337, 91),
    (428, 91),
    (519, 91),
    (610, 91),
    (701, 91),
    (792, 94),
];

/// The frame and its shade: `0x00A1ADE0` passes 51, 137, 902, 503 to the image.
const FRAME_AT: (i32, i32) = (51, 137);
/// The title's row above the frame (`lbHeaderMain`, string 0x1CA1).
const TITLE_AT: (i32, i32) = (0, 26);
/// The three mode buttons (`btMode0..2`): x, y, width, height and the pitch between them.
const MODE_AT: (i32, i32, u32, u32) = (297, 88, 154, 32);
const MODE_PITCH: i32 = 241;
/// The grid's left edge on the canvas: the frame's x plus the table's own x (51 + 7).
const GRID_X: i32 = 58;
/// The header buttons sit at y 273, h 41; their captions are centred in that box.
const HEADER_AT: (i32, u32) = (273, 41);
/// The first row's baseline and the rows' step.
const ROW_BASE: i32 = 332;
const ROW_STEP: i32 = 30;
/// The winner and time labels under the grid (`0x00A1C960` / `0x00A1C880`: x 75, y 597 and 616).
const WINNER_AT: (i32, i32) = (75, 597);
const TIME_AT: (i32, i32) = (75, 616);
/// The close button (`btAcceptMain`): x, y, width, height.
const CLOSE_AT: (i32, i32, u32, u32) = (897, 674, 57, 50);
/// Palette 0x100 (0x00C0A0F8), the colour both labels and the title take.
const LABEL_COLOUR: [u8; 3] = [232, 186, 76];
const WHITE: [u8; 3] = [255, 255, 255];
/// The four team colours of the statistics pictogram, the dwords at `0x00C0A63C` in the
/// engine's byte order (blue, red, yellow, green).
pub const TEAM_COLOURS: [[u8; 3]; 4] = [
    [0x08, 0x04, 0xAB],
    [0xFF, 0x00, 0x00],
    [0xF0, 0xFF, 0x00],
    [0x0B, 0xE8, 0x00],
];

/// The character `0x00A1CAE0` repeats four times (`L"%c%c%c%c"`, `0x8E`): the team-ribbon glyph
/// of the shipped face sheet.
pub const PICTOGRAM_GLYPH: char = '\u{8e}';

/// The four-glyph text of the team cell (`0x00A1CAE0`).
pub const PICTOGRAM_TEXT: &str = "\u{8e}\u{8e}\u{8e}\u{8e}";

/// The team cell's text and colour for the statistics record's team byte (`0x00A1CAE0`): a
/// non-`0xFF` byte below 4 is four `0x8E` glyphs in the colour at `0x00C0A63C + byte * 4`; any
/// other byte yields the empty string. The engine wraps the glyphs in a `%cRRGGBB...%d` colour
/// run; a single-colour caption carries the same glyphs and colour directly.
pub fn team_pictogram(team_byte: u8) -> Option<(&'static str, [u8; 3])> {
    if team_byte == 0xFF || team_byte >= 4 {
        return None;
    }
    TEAM_COLOURS
        .get(usize::from(team_byte))
        .map(|&colour| (PICTOGRAM_TEXT, colour))
}

/// The drawn text and colour of a row's team cell: empty and white for a byte without a
/// pictogram.
fn team_cell(team_byte: u8) -> (String, [u8; 3]) {
    match team_pictogram(team_byte) {
        Some((text, colour)) => (text.to_string(), colour),
        None => (String::new(), WHITE),
    }
}

/// The three modes (`btMode0..2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StatMode {
    #[default]
    Overview,
    Units,
    Resources,
}

/// A control's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatAction {
    Mode(StatMode),
    Close,
}

/// What the panel reports to its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatEvent {
    Close,
}

/// One player's row.
#[derive(Clone, Debug, Default)]
pub struct StatRow {
    pub name: String,
    /// The statistics record's team byte: low byte of record `+0x18` (row `+0x24` in
    /// `0x0096902F`), copied from the player slot's clan byte `+0x14E` by the avatar placement
    /// `0x006BA730` -> `0x0074CDE0`. `0xFF` or 4 and above draw no pictogram.
    pub team_byte: u8,
    /// The Overview's share in percent (`0x009613A0`), shown with two decimals.
    pub efficiency: f32,
    pub score: u32,
    /// Created, defeated units, produced buildings, destroyed buildings, largest army.
    pub units: [u32; 5],
    /// Wood, Stone, Iron, Moonsilver, Aria, Lenya, Food.
    pub resources: [u32; 7],
}

/// What the panel shows.
#[derive(Clone, Debug, Default)]
pub struct StatData {
    /// The game's length in seconds.
    pub seconds: u32,
    /// The winner's name line, or `None` for "no winner" (`lbWinner`).
    pub winner: Option<String>,
    pub rows: Vec<StatRow>,
}

struct Texts {
    title: String,
    winner: String,
    unknown: String,
    time: String,
    team: String,
    player: String,
    modes: [String; 3],
    overview: [String; 2],
    units: [String; 5],
    resources: [String; 7],
    /// The column headers' tooltips (0x00A1C0B0, UI-01-293): team, player, then the
    /// overview's two, the units mode's five (the resource columns' hint is their own label).
    team_hint: String,
    player_hint: String,
    overview_hints: [String; 2],
    unit_hints: [String; 5],
    /// The extended hints (chunk 2059) of the mode buttons and the accept button, as the
    /// `<>HintExtPreOptions` bar shows them (0x00A1BC70; the ids are the Init's 0x1C7C, 0x1C7D,
    /// 0x1C7F for the three tabs and 0x11D1 for the accept button).
    hints: [String; 3],
    accept_hint: String,
}

/// The `<>HintExtPreOptions` bar's rectangle: the extended-hint builder 0x00A1BC70 places it at
/// (160, 671) with the rectangle's other corner at (690, 723) - 530 x 52 - on the 1024 x 768
/// canvas, right of the accept button.
pub const HINT_RECT: (i32, i32, u32, u32) = (160, 671, 530, 52);

/// The hint bar's font (0x00937190(6)) and alpha (0x00A1BC70 sets 200 twice; our text pass draws
/// opaque, the value is recorded here).
const HINT_FONT: u8 = 6;
#[allow(dead_code)]
const HINT_ALPHA: u8 = 200;

/// The text of a control's extended hint (chunk 2059): its header line over its body; the body is
/// empty while the `ExtendedTooltips` option is off (`UiStrings::ext_tooltip`), and an empty
/// header leaves the body alone.
pub fn hint_text(header: &str, body: &str) -> String {
    match (header.trim().is_empty(), body.trim().is_empty()) {
        (true, _) => body.to_string(),
        (false, true) => header.to_string(),
        (false, false) => format!("{header}\n{body}"),
    }
}

/// The statistics panel.
pub struct StatisticsPanel {
    texts: Texts,
    data: StatData,
    mode: StatMode,
    background: Skin,
    frame: Skin,
    shade: Skin,
    gold: Arc<ButtonSkins>,
    /// The mode button in its pressed face: the shown mode's art (`ui_btn_standardgold_pressed`).
    gold_selected: Arc<ButtonSkins>,
    accept: Arc<ButtonSkins>,
    /// The widget tree and its kept picture (UI-TREE-11).
    kept: Kept<StatAction>,
    /// The last pointer position, canvas pixels (the column headers are not hit-tested nodes).
    pointer_at: Option<(i32, i32)>,
    /// The text in the `<>HintExtPreOptions` bar now, empty while no hint is shown (UI-01-367).
    hint: String,
}

/// The screen's name, the first segment of every path.
pub const SCREEN_NAME: &str = "UiStatistics";

impl StatisticsPanel {
    /// Build the panel over the install's art.
    pub fn new(loader: &mut AssetLoader, strings: &UiStrings, data: StatData) -> R<Self> {
        let s = |id: u16| strings.get(id);
        let texts = Texts {
            title: s(0x1CA1),
            winner: s(0x1C94),
            unknown: s(0x1C97),
            time: s(0x1C95),
            team: s(0x19A6),
            player: s(0x19A4),
            modes: [s(0x1C7C), s(0x1C7D), s(0x1C7F)],
            overview: [s(0x1C92), s(0x1C93)],
            units: [s(0x1C8C), s(0x1C8D), s(0x1C8E), s(0x1C8F), s(0x1C90)],
            resources: [
                s(0x1C85),
                s(0x1C86),
                s(0x1C87),
                s(0x1C88),
                s(0x1C89),
                s(0x1C8A),
                s(0x1C8B),
            ],
            team_hint: s(0x19A6),
            player_hint: s(0x19A4),
            overview_hints: [s(0x1CA8), s(0x1CA9)],
            unit_hints: [s(0x1CA2), s(0x1CA3), s(0x1CA4), s(0x1CA5), s(0x1CA6)],
            // Short hints (0x00975CD0, chunk 2058): chunk 2059 has no such rows (UI-01-367).
            hints: [s(0x1C7C), s(0x1C7D), s(0x1C7F)],
            accept_hint: s(0x11D1),
        };
        let gold = trio(loader, "ui_btn_standardgold")?;
        let gold_selected = Arc::new(ButtonSkins {
            normal: gold.pressed.clone(),
            hover: None,
            pressed: gold.pressed.clone(),
            disabled: gold.disabled.clone(),
        });
        let mut panel = Self {
            texts,
            data,
            mode: StatMode::Overview,
            background: Skin::load(loader, "ui_bgr_pregame_landscape_bg")?,
            frame: Skin::load(loader, "ui_bgr_statistics_border")?,
            shade: Skin::load(loader, "ui_bgr_pregame_border_transparency")?,
            gold,
            gold_selected,
            pointer_at: None,
            hint: String::new(),
            accept: trio(loader, "ui_btn_nav_accept")?,
            kept: Kept::new(Tree::new(SCREEN_NAME)),
        };
        panel.kept = Kept::new(panel.build_tree()?);
        Ok(panel)
    }

    /// The legacy flat screen of the state now shown: the reference the tree is proven against
    /// (UI-TREE-06); the game draws the tree.
    pub fn legacy_screen(&self) -> Screen<StatAction> {
        self.build_screen()
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<StatAction> {
        self.kept.tree()
    }

    /// The number of player rows in the panel.
    pub fn row_count(&self) -> usize {
        self.data.rows.len()
    }

    /// One player row's data, in row order.
    pub fn row(&self, index: usize) -> Option<&StatRow> {
        self.data.rows.get(index)
    }

    /// The window-sized picture: the kept one with the damaged parts repainted.
    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<sf_render::gpu::Frame>> {
        self.kept.image(fonts, view)
    }

    /// The layout table of the screen: every constant above as a row, grouped by name path
    /// (`modes.btMode0`, `grid.header.btColumn3`, `grid.row2.cell2_4`; UI-TREE-11).
    pub fn layout(&self) -> LayoutTable {
        let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        let (fw, fh) = self.frame.size();
        let frame_at = FRAME_AT;
        let (sw, sh) = self.shade.size();
        let mut table = LayoutTable::new()
            .row("Background", canvas)
            .row("imgFrameShade", Rect::new(frame_at.0, frame_at.1, sw, sh))
            .row("imgFrame", Rect::new(frame_at.0, frame_at.1, fw, fh))
            .row(
                "lbHeaderMain",
                Rect::new(TITLE_AT.0, TITLE_AT.1, CANVAS_WIDTH, 18),
            )
            .row(
                "lbWinner",
                Rect::new(WINNER_AT.0, WINNER_AT.1, CANVAS_WIDTH - 100, 18),
            )
            .row(
                "lbTime",
                Rect::new(TIME_AT.0, TIME_AT.1, CANVAS_WIDTH - 100, 18),
            )
            .row("modes", canvas)
            .row("grid", canvas)
            .row("grid.header", canvas);
        for i in 0..3 {
            let x = MODE_AT.0 + i * MODE_PITCH;
            table.insert(
                &format!("modes.btMode{i}"),
                Rect::new(x, MODE_AT.1, MODE_AT.2, MODE_AT.3),
            );
        }
        for (i, &(x, width)) in COLUMNS.iter().enumerate() {
            table.insert(
                &format!("grid.header.btColumn{i}"),
                Rect::new(GRID_X + x, HEADER_AT.0, width, HEADER_AT.1),
            );
        }
        for r in 0..self.data.rows.len() {
            let base = ROW_BASE + r as i32 * ROW_STEP;
            table.insert(&format!("grid.row{r}"), canvas);
            for (c, &(x, width)) in COLUMNS.iter().enumerate() {
                table.insert(
                    &format!("grid.row{r}.cell{r}_{c}"),
                    Rect::new(GRID_X + x, base - 13, width, 16),
                );
            }
        }
        table.insert(
            "btClose",
            Rect::new(CLOSE_AT.0, CLOSE_AT.1, CLOSE_AT.2, CLOSE_AT.3),
        );
        // The extended-hint bar (0x00A1BC70): every tree node needs its row.
        table.insert(
            "HintExtPreOptions",
            Rect::new(HINT_RECT.0, HINT_RECT.1, HINT_RECT.2, HINT_RECT.3),
        );
        table
    }

    /// The widget tree of the screen (UI-TREE-11): the nodes of every mode exist once; a mode
    /// switch changes their texts and colours through setters and hides the columns the mode does
    /// not have.
    fn build_tree(&self) -> R<Tree<StatAction>> {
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
        let t = &self.texts;
        let winner = format!(
            "{}: {}",
            t.winner.trim_end().trim_end_matches(':'),
            self.data.winner.as_deref().unwrap_or(&t.unknown)
        );
        let minutes = self.data.seconds / 60;
        let time = format!(
            "{}: {:02}:{:02}:{:02}",
            t.time.trim_end_matches(':'),
            minutes / 60,
            minutes % 60,
            self.data.seconds % 60
        );
        tree.add(
            root,
            "lbHeaderMain",
            Kind::text(t.title.clone(), LABEL_FONT, Align::Centre, LABEL_COLOUR),
        )
        .map_err(refuse)?;
        tree.add(
            root,
            "lbWinner",
            Kind::text(winner, LABEL_FONT, Align::Left, LABEL_COLOUR),
        )
        .map_err(refuse)?;
        tree.add(
            root,
            "lbTime",
            Kind::text(time, LABEL_FONT, Align::Left, LABEL_COLOUR),
        )
        .map_err(refuse)?;
        let modes = tree.add_group(root, "modes").map_err(refuse)?;
        for (i, mode) in [StatMode::Overview, StatMode::Units, StatMode::Resources]
            .into_iter()
            .enumerate()
        {
            tree.add_button(
                modes,
                &format!("btMode{i}"),
                ButtonSpec {
                    skins: self.mode_skins(mode),
                    caption: t.modes.get(i).cloned().unwrap_or_default(),
                    font: BUTTON_FONT,
                    colour: [0, 0, 0],
                    action: StatAction::Mode(mode),
                    tag: i as u32,
                    enabled: true,
                    tip: Some(t.hints.get(i).cloned().unwrap_or_default()),
                },
            )
            .map_err(refuse)?;
        }
        let grid = tree.add_group(root, "grid").map_err(refuse)?;
        let header = tree.add_group(grid, "header").map_err(refuse)?;
        for i in 0..COLUMNS.len() {
            let align = if i == 1 { Align::Left } else { Align::Centre };
            tree.add(
                header,
                &format!("btColumn{i}"),
                Kind::text("", LABEL_FONT, align, GOLD),
            )
            .map_err(refuse)?;
        }
        for (r, row) in self.data.rows.iter().enumerate() {
            let group = tree.add_group(grid, &format!("row{r}")).map_err(refuse)?;
            let (team_text, team_colour) = team_cell(row.team_byte);
            for c in 0..COLUMNS.len() {
                let (text, align, colour) = match c {
                    0 => (team_text.as_str(), Align::Centre, team_colour),
                    1 => ("", Align::Left, WHITE),
                    _ => ("", Align::Centre, WHITE),
                };
                tree.add(
                    group,
                    &format!("cell{r}_{c}"),
                    Kind::text(text, LABEL_FONT, align, colour),
                )
                .map_err(refuse)?;
            }
        }
        tree.add_button(
            root,
            "btClose",
            ButtonSpec {
                skins: self.accept.clone(),
                caption: String::new(),
                font: BUTTON_FONT,
                colour: WHITE,
                action: StatAction::Close,
                tag: 9,
                enabled: true,
                tip: Some(self.texts.accept_hint.clone()),
            },
        )
        .map_err(refuse)?;
        // The panel's extended-hint bar (0x00A1BC70): it shows the extended hint of the control
        // under the pointer, empty (hidden) while none is hovered - UIG-07.
        let hint = tree
            .add(
                root,
                "HintExtPreOptions",
                Kind::text("", HINT_FONT, Align::Left, GOLD),
            )
            .map_err(refuse)?;
        tree.set_rect(
            hint,
            Rect::new(HINT_RECT.0, HINT_RECT.1, HINT_RECT.2, HINT_RECT.3),
        );
        tree.set_opacity(hint, HINT_ALPHA);
        tree.set_hidden(hint, true);
        crate::mod_layout::apply_registered_tree(&mut tree);
        self.fill(&mut tree);
        Ok(tree)
    }

    /// The mode button's skins: the shown mode takes the pressed face, the others the default one.
    fn mode_skins(&self, mode: StatMode) -> Arc<ButtonSkins> {
        if mode == self.mode {
            self.gold_selected.clone()
        } else {
            self.gold.clone()
        }
    }

    /// Put the mode now shown into the nodes: button inks, header and cell texts, hidden columns.
    fn fill(&self, tree: &mut Tree<StatAction>) {
        for (i, mode) in [StatMode::Overview, StatMode::Units, StatMode::Resources]
            .into_iter()
            .enumerate()
        {
            if let Some(id) = tree.id(&format!("modes.btMode{i}")) {
                tree.set_button_skins(id, self.mode_skins(mode));
                tree.set_colour(id, [0, 0, 0]);
            }
        }
        let show = |tree: &mut Tree<StatAction>, path: String, text: Option<String>| {
            if let Some(id) = tree.id(&path) {
                tree.set_text(id, text.as_deref().unwrap_or(""));
                tree.set_hidden(id, text.is_none());
            }
        };
        for (i, header) in self.headers().into_iter().enumerate() {
            show(tree, format!("grid.header.btColumn{i}"), header);
        }
        for (r, row) in self.data.rows.iter().enumerate() {
            let cells = self.cells(row);
            let (team_text, team_colour) = team_cell(row.team_byte);
            let team_path = format!("grid.row{r}.cell{r}_0");
            show(tree, team_path.clone(), Some(team_text));
            if let Some(id) = tree.id(&team_path) {
                tree.set_colour(id, team_colour);
            }
            show(
                tree,
                format!("grid.row{r}.cell{r}_1"),
                Some(row.name.clone()),
            );
            for c in 2..COLUMNS.len() {
                show(
                    tree,
                    format!("grid.row{r}.cell{r}_{c}"),
                    cells.get(c - 2).cloned(),
                );
            }
        }
    }

    /// The mode now shown.
    pub fn mode(&self) -> StatMode {
        self.mode
    }

    /// The columns' header labels of the mode now shown, column 0 first (`None`: no header).
    pub fn headers(&self) -> Vec<Option<String>> {
        let t = &self.texts;
        let mut out = vec![Some(t.team.clone()), Some(t.player.clone())];
        match self.mode {
            StatMode::Overview => out.extend(t.overview.iter().cloned().map(Some)),
            StatMode::Units => out.extend(t.units.iter().cloned().map(Some)),
            StatMode::Resources => out.extend(t.resources.iter().cloned().map(Some)),
        }
        out.resize(9, None);
        out
    }

    /// The cells of a row in the mode now shown, column 2 on.
    pub fn cells(&self, row: &StatRow) -> Vec<String> {
        match self.mode {
            StatMode::Overview => vec![format!("{:.2}%", row.efficiency), row.score.to_string()],
            StatMode::Units => row.units.iter().map(u32::to_string).collect(),
            StatMode::Resources => row.resources.iter().map(u32::to_string).collect(),
        }
    }

    /// One pointer event on the canvas position (`(-1, -1)`: outside): `None` a move, `Some(true)`
    /// a press, `Some(false)` a release, through the tree's one route. The panel's event, if any.
    pub fn pointer(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<StatEvent> {
        let action = self.kept.pointer(x, y, pressed);
        self.pointer_at = Some((x, y));
        self.show_hover_hint();
        self.act(action?)
    }

    /// The tooltips of the nine column headers of the mode now shown, column 0 first (`None`:
    /// no header, so no hint). `0x00A1C0B0` sets a label and a hint id per column and mode on
    /// `btColumn<i>`; the resource columns' hint is their label's own id (UI-01-293).
    pub fn header_hints(&self) -> Vec<Option<String>> {
        let t = &self.texts;
        let mut out = vec![Some(t.team_hint.clone()), Some(t.player_hint.clone())];
        match self.mode {
            StatMode::Overview => out.extend(t.overview_hints.iter().cloned().map(Some)),
            StatMode::Units => out.extend(t.unit_hints.iter().cloned().map(Some)),
            StatMode::Resources => out.extend(t.resources.iter().cloned().map(Some)),
        }
        out.resize(9, None);
        out
    }

    /// The hint of the column header under the canvas position, if any.
    fn header_hint_at(&self, x: i32, y: i32) -> Option<String> {
        let column = COLUMNS.iter().position(|&(cx, width)| {
            let (left, top) = (GRID_X + cx, HEADER_AT.0);
            x >= left && x < left + width as i32 && y >= top && y < top + HEADER_AT.1 as i32
        })?;
        self.header_hints().into_iter().nth(column).flatten()
    }

    /// Put the hovered control's hint into the `HintExtPreOptions` bar (0x00A1BC70),
    /// hidden while the pointer is over none (UIG-07).
    fn show_hover_hint(&mut self) {
        let hint = self
            .kept
            .tree()
            .hover_tip()
            .map(str::to_string)
            .or_else(|| self.pointer_at.and_then(|(x, y)| self.header_hint_at(x, y)))
            .filter(|t| !t.trim().is_empty());
        self.hint = hint.clone().unwrap_or_default();
        let mut tree = std::mem::replace(self.kept.tree_mut(), Tree::new(SCREEN_NAME));
        if let Some(id) = tree.id("HintExtPreOptions") {
            tree.set_text(id, hint.as_deref().unwrap_or(""));
            tree.set_hidden(id, hint.is_none());
        }
        *self.kept.tree_mut() = tree;
    }

    /// The text of the hint bar now, empty while no control with a tooltip is under the pointer.
    pub fn hover_hint(&self) -> &str {
        &self.hint
    }

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer(x, y, None);
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer(x, y, Some(true));
    }

    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<StatEvent> {
        self.pointer(x, y, Some(false))
    }

    /// Escape and Enter close the panel.
    pub fn key_close(&mut self) -> Option<StatEvent> {
        self.act(StatAction::Close)
    }

    /// Apply a control's action.
    pub fn act(&mut self, action: StatAction) -> Option<StatEvent> {
        match action {
            StatAction::Mode(mode) => {
                self.mode = mode;
                // Setters on the existing nodes: only the changed captions are damage.
                let mut tree = std::mem::replace(self.kept.tree_mut(), Tree::new(SCREEN_NAME));
                self.fill(&mut tree);
                *self.kept.tree_mut() = tree;
                // A mode switch refills the headers, so the shown hint follows (0x00A1C0B0).
                self.show_hover_hint();
                None
            }
            StatAction::Close => Some(StatEvent::Close),
        }
    }

    fn label(
        w: &mut Vec<Widget<StatAction>>,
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

    /// The legacy flat screen (the reference of the proofs).
    fn build_screen(&self) -> Screen<StatAction> {
        let mut w: Vec<Widget<StatAction>> = Vec::new();
        w.push(Widget::Image(Image {
            name: "Background".into(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: self.background.clone(),
        }));
        let (fw, fh) = self.frame.size();
        let frame_at = FRAME_AT;
        w.push(Widget::Image(Image {
            name: "imgFrame".into(),
            rect: Rect::new(frame_at.0, frame_at.1, fw, fh),
            skin: self.frame.clone(),
        }));
        let t = &self.texts;
        // The title, the winner and the game's length.
        let winner = format!(
            "{}: {}",
            t.winner.trim_end().trim_end_matches(':'),
            self.data.winner.as_deref().unwrap_or(&t.unknown)
        );
        let minutes = self.data.seconds / 60;
        let time = format!(
            "{}: {:02}:{:02}:{:02}",
            t.time.trim_end_matches(':'),
            minutes / 60,
            minutes % 60,
            self.data.seconds % 60
        );
        Self::label(
            &mut w,
            "lbHeaderMain".into(),
            Rect::new(TITLE_AT.0, TITLE_AT.1, CANVAS_WIDTH, 18),
            t.title.clone(),
            Align::Centre,
            LABEL_COLOUR,
        );
        Self::label(
            &mut w,
            "lbWinner".into(),
            Rect::new(WINNER_AT.0, WINNER_AT.1, CANVAS_WIDTH - 100, 18),
            winner,
            Align::Left,
            LABEL_COLOUR,
        );
        Self::label(
            &mut w,
            "lbTime".into(),
            Rect::new(TIME_AT.0, TIME_AT.1, CANVAS_WIDTH - 100, 18),
            time,
            Align::Left,
            LABEL_COLOUR,
        );
        // The three mode buttons, above the frame.
        for (i, mode) in [StatMode::Overview, StatMode::Units, StatMode::Resources]
            .into_iter()
            .enumerate()
        {
            let skins = self.mode_skins(mode);
            w.push(Widget::Button(Button {
                name: format!("btMode{i}"),
                rect: Rect::new(
                    MODE_AT.0 + i as i32 * MODE_PITCH,
                    MODE_AT.1,
                    MODE_AT.2,
                    MODE_AT.3,
                ),
                skins,
                caption: t.modes.get(i).cloned().unwrap_or_default(),
                font: BUTTON_FONT,
                colour: [0, 0, 0],
                action: StatAction::Mode(mode),
                tag: i as u32,
                enabled: true,
                hint: Some(t.hints.get(i).cloned().unwrap_or_default()),
            }));
        } // The grid: headers, then a row per player.
        for (i, header) in self.headers().into_iter().enumerate() {
            let Some(text) = header else { continue };
            let Some(&(x, width)) = COLUMNS.get(i) else {
                continue;
            };
            Self::label(
                &mut w,
                format!("btColumn{i}"),
                Rect::new(GRID_X + x, HEADER_AT.0, width, HEADER_AT.1),
                text,
                if i == 1 { Align::Left } else { Align::Centre },
                GOLD,
            );
        }
        for (r, row) in self.data.rows.iter().enumerate() {
            let base = ROW_BASE + r as i32 * ROW_STEP;
            let rect = |col: usize| {
                let (x, width) = COLUMNS.get(col).copied().unwrap_or((0, 0));
                Rect::new(GRID_X + x, base - 13, width, 16)
            };
            let (team_text, team_colour) = team_cell(row.team_byte);
            Self::label(
                &mut w,
                format!("cell{r}_0"),
                rect(0),
                team_text,
                Align::Centre,
                team_colour,
            );
            Self::label(
                &mut w,
                format!("cell{r}_1"),
                rect(1),
                row.name.clone(),
                Align::Left,
                WHITE,
            );
            for (c, text) in self.cells(row).into_iter().enumerate() {
                Self::label(
                    &mut w,
                    format!("cell{r}_{}", c + 2),
                    rect(c + 2),
                    text,
                    Align::Centre,
                    WHITE,
                );
            }
        }
        // Close: the gold accept button at the frame's foot.
        w.push(Widget::Button(Button {
            name: "btClose".into(),
            rect: Rect::new(CLOSE_AT.0, CLOSE_AT.1, CLOSE_AT.2, CLOSE_AT.3),
            skins: self.accept.clone(),
            caption: String::new(),
            font: BUTTON_FONT,
            colour: WHITE,
            action: StatAction::Close,
            tag: 9,
            enabled: true,
            hint: Some(t.accept_hint.clone()),
        }));
        // The hint bar: always a widget (empty text draws nothing), as the tree always holds its
        // hidden node, so a whole draw shows what the tree's kept picture shows.
        w.push(Widget::Label(Label {
            name: "HintExtPreOptions".into(),
            rect: Rect::new(HINT_RECT.0, HINT_RECT.1, HINT_RECT.2, HINT_RECT.3),
            text: self.hint.clone(),
            font: HINT_FONT,
            align: Align::Left,
            colour: GOLD,
        }));
        let mut screen = Screen::new("UiStatistics");
        let (sw, sh) = self.shade.size();
        let mut widgets = w.into_iter();
        if let Some(first) = widgets.next() {
            screen.push(first);
        }
        screen.push_veil(
            Image {
                name: "imgFrameShade".into(),
                rect: Rect::new(frame_at.0, frame_at.1, sw, sh),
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
    //! UI-TREE-11 acceptance: the panel's tree equals the legacy flat screen in pixels (whole and
    //! after each partial repaint of a pointer + mode-switch run), in what every pixel hits, and
    //! a mode switch repaints in parts. Needs the install and the corpus; skips without them.
    use super::*;
    use crate::skin::UiScale;
    use crate::tree::equiv::*;
    use crate::tree::verify::compare;

    fn data() -> StatData {
        let row = |name: &str, team_byte: u8, k: u32| StatRow {
            name: name.into(),
            team_byte,
            efficiency: 40.0 + k as f32 * 7.5,
            score: 1200 + k * 345,
            units: [10 + k, 3 * k, 5 + k, k, 20 + 2 * k],
            resources: [100 * k, 90 * k, 80 * k, 70 * k, 60 * k, 50 * k, 40 * k],
        };
        StatData {
            seconds: 3725,
            winner: Some("Rohen".into()),
            rows: vec![
                row("Rohen", 0, 1),
                row("Lyrian", 1, 2),
                row("Orc chief", 2, 3),
                row("Troll", 3, 4),
            ],
        }
    }

    fn panel() -> Option<(StatisticsPanel, AssetLoader)> {
        let (mut loader, strings) = setup()?;
        let panel = StatisticsPanel::new(&mut loader, &strings, data()).ok()?;
        Some((panel, loader))
    }

    const MODES: [StatMode; 3] = [StatMode::Overview, StatMode::Units, StatMode::Resources];

    #[test]
    fn the_tree_draws_the_legacy_pixels_in_every_mode() {
        let Some((mut panel, mut loader)) = panel() else {
            return;
        };
        for mode in MODES {
            panel.act(StatAction::Mode(mode));
            let legacy = panel.legacy_screen();
            assert_same_pixels(
                &format!("statistics {mode:?}"),
                &mut loader,
                panel.tree(),
                &legacy,
            );
        }
    }

    /// UI-01-293: every header of every mode shows its own hint in the bar, a blank
    /// column shows none, and a mode switch refills the bar under a resting pointer.
    #[test]
    fn hovering_a_column_header_shows_its_hint() {
        let Some((mut panel, _)) = panel() else {
            return;
        };
        let bar = |panel: &StatisticsPanel| {
            let tree = panel.tree();
            let id = tree.id("HintExtPreOptions").unwrap();
            let node = tree.node(id).unwrap();
            (!node.is_hidden()).then(|| node.text().unwrap_or("").to_string())
        };
        for mode in MODES {
            panel.act(StatAction::Mode(mode));
            let hints = panel.header_hints();
            for (column, &(x, width)) in COLUMNS.iter().enumerate() {
                panel.pointer_move(
                    GRID_X + x + width as i32 / 2,
                    HEADER_AT.0 + HEADER_AT.1 as i32 / 2,
                );
                assert_eq!(bar(&panel), hints[column], "{mode:?} column {column}");
            }
        }
        // The units mode's third column reads the chunk-2058 string of 0x1CA2, not the label.
        panel.act(StatAction::Mode(StatMode::Units));
        assert_ne!(panel.header_hints()[2], panel.headers()[2]);
        // A resting pointer follows a mode switch.
        let (x, width) = COLUMNS[2];
        panel.pointer_move(GRID_X + x + width as i32 / 2, HEADER_AT.0 + 5);
        panel.act(StatAction::Mode(StatMode::Overview));
        assert_eq!(bar(&panel), panel.header_hints()[2]);
        panel.pointer_move(5, 5);
        assert_eq!(bar(&panel), None);
    }

    #[test]
    fn every_pixel_hits_the_same_control_in_every_mode() {
        let Some((mut panel, _)) = panel() else {
            return;
        };
        for mode in MODES {
            panel.act(StatAction::Mode(mode));
            assert_same_hits(
                &format!("statistics {mode:?}"),
                panel.tree(),
                &panel.legacy_screen(),
            );
        }
    }

    #[test]
    fn a_pointer_and_mode_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut panel, mut loader)) = panel() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let scale = UiScale::filling(w, h);
        let mut legacy = panel.legacy_screen();
        assert_eq!(panel.kept.tree_mut().take_damage(&fonts, scale), None);
        let mut kept = tree_picture(panel.tree(), &fonts, w, h);
        let m1 = centre(panel.tree(), "btMode1");
        let m2 = centre(panel.tree(), "btMode2");
        let m0 = centre(panel.tree(), "btMode0");
        let close = centre(panel.tree(), "btClose");
        let script: [Step; 12] = [
            (m1, 0),
            (m1, 1),
            (m1, 2),
            (m2, 0),
            (m2, 1),
            (m2, 2),
            (close, 0),
            ((600, 700), 0),
            (m0, 0),
            (m0, 1),
            (m0, 2),
            ((5, 5), 0),
        ];
        let mut partial = 0;
        for (n, ((x, y), what)) in script.into_iter().enumerate() {
            let want = match what {
                0 => {
                    legacy.pointer_move(x, y);
                    None
                }
                1 => {
                    legacy.pointer_down(x, y);
                    None
                }
                _ => legacy.pointer_up(x, y),
            };
            let event = panel.pointer(x, y, [None, Some(true), Some(false)][what as usize]);
            assert_eq!(
                event, None,
                "step {n}: no panel event (Close is not in the script)"
            );
            if let Some(StatAction::Mode(_)) = want {
                legacy = panel.legacy_screen();
            }
            // The hint bar follows the control under the pointer in the tree; the legacy screen
            // carries the same text in its `HintExtPreOptions` label.
            legacy.set_label_text("HintExtPreOptions", panel.hover_hint());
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
                "statistics step {n} ({x}, {y}, {what}): damage {:?} -> {} differing pixels",
                damage.as_ref().map(Vec::len),
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {n}: {diff:?}");
        }
        assert!(partial >= 10, "the run repaints in parts ({partial} of 12)");
    }

    /// `cargo test -p sf-ui --release --lib statistics::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_and_mode_switch_at_4k() {
        let Some((mut panel, mut loader)) = panel() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let m1 = centre(panel.tree(), "btMode1");
        let runs = 15;
        let _ = panel.image(&fonts, view).unwrap();
        let mut legacy = panel.legacy_screen();
        let mut flip = false;
        let mut at = move || {
            flip = !flip;
            if flip {
                m1
            } else {
                (600, 700)
            }
        };
        // Before: every pointer event dropped the picture and drew the whole screen.
        let before_hover = median_ms(runs, || {
            let (x, y) = at();
            legacy.pointer_move(x, y);
            let _ = legacy_picture(&legacy, &fonts, w, h);
        });
        let mut flip2 = false;
        let mut at2 = move || {
            flip2 = !flip2;
            if flip2 {
                m1
            } else {
                (600, 700)
            }
        };
        let after_hover = median_ms(runs, || {
            let (x, y) = at2();
            panel.pointer(x, y, None);
            let _ = panel.image(&fonts, view).unwrap();
        });
        let mut f3 = false;
        let before_switch = median_ms(runs, || {
            f3 = !f3;
            panel.act(StatAction::Mode(if f3 {
                StatMode::Units
            } else {
                StatMode::Overview
            }));
            let _ = legacy_picture(&panel.legacy_screen(), &fonts, w, h);
        });
        let after_switch = median_ms(runs, || {
            f3 = !f3;
            panel.act(StatAction::Mode(if f3 {
                StatMode::Units
            } else {
                StatMode::Overview
            }));
            let _ = panel.image(&fonts, view).unwrap();
        });
        eprintln!("== statistics at {w}x{h}, median of {runs} (ms) ==");
        eprintln!("hover on/off: before {before_hover:8.3} | after {after_hover:8.3}");
        eprintln!("mode switch : before {before_switch:8.3} | after {after_switch:8.3}");
    }
}

#[cfg(test)]
mod hint_bar {
    use super::*;

    #[test]
    fn the_hint_bar_sits_where_the_engine_puts_it() {
        // 0x00A1BC70: the extended-hint builder's rectangle (160, 671) to (690, 723).
        assert_eq!(HINT_RECT, (160, 671, 530, 52));
        assert_eq!(HINT_RECT.0 + HINT_RECT.2 as i32, 690);
        assert_eq!(HINT_RECT.1 + HINT_RECT.3 as i32, 723);
        // The bar is the panel's own hint font (0x00937190(6)), not the captions' or labels'.
        assert_eq!(HINT_FONT, 6);
    }

    #[test]
    fn a_hint_is_its_header_over_its_body_and_the_option_withholds_the_body() {
        // Chunk 2059: a header line and a body; with ExtendedTooltips off the body is empty.
        assert_eq!(
            hint_text("Team", "The teams' table"),
            "Team\nThe teams' table"
        );
        assert_eq!(hint_text("Team", ""), "Team");
        assert_eq!(hint_text("", "The body only"), "The body only");
        assert_eq!(hint_text("", ""), "");
    }
}

#[cfg(test)]
mod pictogram_tests {
    use super::*;

    #[test]
    fn the_team_pictogram_is_the_engines_four_glyphs_and_colour_table() {
        assert_eq!(PICTOGRAM_GLYPH as u32, 0x8E);
        assert_eq!(PICTOGRAM_TEXT.chars().count(), 4);
        assert!(PICTOGRAM_TEXT.chars().all(|c| c == PICTOGRAM_GLYPH));
        assert_eq!(
            team_pictogram(0),
            Some((PICTOGRAM_TEXT, [0x08, 0x04, 0xAB]))
        );
        assert_eq!(
            team_pictogram(1),
            Some((PICTOGRAM_TEXT, [0xFF, 0x00, 0x00]))
        );
        assert_eq!(
            team_pictogram(2),
            Some((PICTOGRAM_TEXT, [0xF0, 0xFF, 0x00]))
        );
        assert_eq!(
            team_pictogram(3),
            Some((PICTOGRAM_TEXT, [0x0B, 0xE8, 0x00]))
        );
        assert_eq!(team_pictogram(4), None);
        assert_eq!(team_pictogram(0xFF), None);
        let empty: Vec<u32> = team_cell(0xFF).0.chars().map(u32::from).collect();
        assert!(empty.is_empty());
        assert_eq!(
            team_cell(1).0.chars().map(u32::from).collect::<Vec<_>>(),
            vec![0x8E, 0x8E, 0x8E, 0x8E]
        );
    }
}
