// SPDX-License-Identifier: GPL-3.0-or-later
//! The Custom Campaigns screen: the list of the discovered SFSF campaigns and the detail panel,
//! exactly where MOD-02-17 records them (the geometry is the framework's own screen; the art is
//! the pre-game screen's, which the framework reuses too).
//!
//! The screen is built from [`CampaignRow`]s the app makes out of the discovered entries: `sf-ui`
//! sits below the mod layer and knows nothing about manifests. The format has no campaign picture
//! (MOD-02-4), so the detail panel is text only, as the framework's own screen is.
//!
//! # What is exact (MOD-02-17)
//!
//! The panel rectangles, the row pitch, the detail offsets and the back button's rectangle are
//! the framework's `show_custom_campaign_screen` constants; the title, the author's "by" prefix
//! and the description's 40-character wrap are its behaviour. **Ours:** the description draws as
//! one label per wrapped line (the widget tree has no multi-line label), and the captions follow
//! the OpenForce menus (the title uppercased, the rows as the manifest spells them).

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::skin::Skin;
use crate::text::FontSet;
use crate::tree::{ButtonSpec, Kept, Kind, LayoutTable, Tree, Wrap};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// The screen background (`ui_bgr_landscape_bg.msb`, full canvas).
const BACKGROUND: &str = "ui_bgr_landscape_bg";
/// The window frame and its alpha pass.
const FRAME: (&str, &str) = (
    "ui_bgr_pregame_border",
    "ui_bgr_pregame_border_transparency",
);
/// The list and the detail panels and their alpha passes.
const PANEL_LEFT: (&str, &str) = (
    "ui_bgr_pregame_border_left",
    "ui_bgr_pregame_border_left_transparency",
);
const PANEL_RIGHT: (&str, &str) = (
    "ui_bgr_pregame_border_right",
    "ui_bgr_pregame_border_right_transparency",
);
/// The row and Play button skins (the main menu's gold buttons).
const ROW_SKIN: (&str, &str, &str) = (
    "ui_mainmenu_button_default",
    "ui_mainmenu_button_pressed",
    "ui_mainmenu_button_disabled",
);
/// The Back round nav button's skins.
const BACK_SKIN: (&str, &str, &str) = (
    "ui_btn_nav_back_default",
    "ui_btn_nav_back_pressed",
    "ui_btn_nav_back_disabled",
);

/// The frame rectangle (`ui_bgr_pregame_border`'s, the pre-game screen's own).
pub fn frame_rect() -> Rect {
    Rect::new(11, 6, 1008, 757)
}
/// The list panel, in canvas pixels.
pub const LIST_RECT: Rect = Rect {
    x: 59,
    y: 50,
    w: 443,
    h: 619,
};
/// The detail panel, in canvas pixels.
pub const DETAIL_RECT: Rect = Rect {
    x: 502,
    y: 50,
    w: 443,
    h: 619,
};
/// The title, frame-relative (the framework's `attachLabel(frame, ..., 468, 16, 128, 16)`).
pub const TITLE_OFFSET: (i32, i32, u32, u32) = (468, 16, 128, 16);
/// One campaign row, list-panel-relative: `(108, 40 + 36 i, 227, 30)`.
pub const ROW_X: i32 = 108;
pub const ROW_Y0: i32 = 40;
pub const ROW_PITCH: i32 = 36;
pub const ROW_SIZE: (u32, u32) = (227, 30);
/// The detail labels, detail-panel-relative: the name, the author, the description block.
pub const NAME_Y: i32 = 32;
pub const NAME_H: u32 = 48;
pub const AUTHOR_Y: i32 = 88;
pub const AUTHOR_H: u32 = 28;
pub const DESC_Y: i32 = 140;
/// The Play button, detail-panel-relative `(108, 540, 227, 36)`.
pub const PLAY_RECT: Rect = Rect {
    x: 108,
    y: 540,
    w: 227,
    h: 36,
};
/// The "Get more campaigns" button, detail-panel-relative, above Play (ours, MODREPO-01-150).
pub const GET_MORE_RECT: Rect = Rect {
    x: 108,
    y: 488,
    w: 227,
    h: 36,
};
/// The Back button, canvas-relative `(52, 678, 48, 48)`.
pub const BACK_RECT: Rect = Rect {
    x: 52,
    y: 678,
    w: 48,
    h: 48,
};

/// The fonts: the title and the description use the label face, the buttons the menu face.
const LABEL_FONT: u8 = 6;
const BUTTON_FONT: u8 = 7;
/// The inks the framework sets on the labels (`apply_label_colour`).
pub const TITLE_COLOUR: [u8; 3] = [217, 163, 31]; // (0.85, 0.64, 0.12)
pub const AUTHOR_COLOUR: [u8; 3] = [115, 184, 242]; // (0.45, 0.72, 0.95)
pub const DESC_COLOUR: [u8; 3] = [255, 255, 255];
/// The button captions' ink (the menu buttons' black, `UI-01-10`).
const CAPTION_COLOUR: [u8; 3] = [0, 0, 0];
/// The description wraps at this many characters (the framework's `CAMPAIGN_DESC_WRAP`).
pub const DESC_WRAP: usize = 40;
/// The most description lines drawn (the block is 360 high; 24 canvas pixels a line).
pub const DESC_LINES: usize = 14;
/// The rejected-manifest lines at the foot of the list panel: the first line is the heading,
/// then up to `REJECT_SHOWN` reasons; the panel's bottom holds these (list-relative y).
pub const REJECT_Y: i32 = 520;
pub const REJECT_PITCH: i32 = 22;
pub const REJECT_SHOWN: usize = 3;
/// The ink of the rejection lines (ours: a warm red, readable on the dark panel).
pub const REJECT_COLOUR: [u8; 3] = [240, 110, 90];
/// The longest rejection line drawn, in characters; a longer reason is cut with "...".
pub const REJECT_CHARS: usize = 58;

/// The text lines of the rejected manifests: a heading, then one `file: reason` line each (cut to
/// [`REJECT_CHARS`]), and a count line when more were rejected than fit. Empty when none were.
pub fn reject_lines(rejected: &[String]) -> Vec<String> {
    if rejected.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![crate::own_text::tr_with(
        NOT_REGISTERED,
        &rejected.len().to_string(),
    )];
    for text in rejected.iter().take(REJECT_SHOWN) {
        let cut: String = text.chars().take(REJECT_CHARS).collect();
        if text.chars().count() > REJECT_CHARS {
            lines.push(format!(
                "{}...",
                cut.chars().take(REJECT_CHARS - 3).collect::<String>()
            ));
        } else {
            lines.push(cut);
        }
    }
    if rejected.len() > REJECT_SHOWN {
        lines.push(crate::own_text::tr_with(
            AND_MORE,
            &(rejected.len() - REJECT_SHOWN).to_string(),
        ));
    }
    lines
}

/// The detail label the framework seeds with a space before a row is picked.
const PLACEHOLDER: &str = " ";
/// The play button, the author line and the rejected-manifest lines (ours; translated by
/// [`crate::own_text`], UI-01-324).
pub const PLAY_LABEL: &str = "Play";
/// The button that opens the setup's mod browser filtered to campaigns (MODREPO-01-150).
pub const GET_MORE_LABEL: &str = "Get more campaigns";
pub const BY_AUTHOR: &str = "by {}";
pub const UNKNOWN_AUTHOR: &str = "Unknown";
pub const NOT_REGISTERED: &str = "Not registered ({}):";
pub const AND_MORE: &str = "... and {} more";

/// What a click on the screen asks the app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CustomCampaignsAction {
    /// A list row was clicked: show its details.
    Select(usize),
    /// PLAY: start the selected campaign.
    Start,
    /// Get more campaigns: open the setup's mod browser (ours, MODREPO-01-150).
    GetMore,
    /// Back to the main menu.
    Back,
}

/// One row's texts, as the app cut them from a discovered entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignRow {
    pub name: String,
    pub author: String,
    pub description: String,
    /// A mod of the original's layout that is not converted (MOD-02-50): the detail panel shows
    /// the "not converted" badge instead of the author, and the app puts the banner in the
    /// description.
    pub legacy: bool,
}

/// The badge of a legacy entry (its author line), translated by [`crate::own_text`].
pub const NOT_CONVERTED: &str = "Not converted";
/// The two lines of the legacy entry's banner (MOD-02-55), the first with the mod's name:
/// "`<name>` is not converted for OpenForce: it uses its original files. Convert it in the setup
/// for HD textures and faster loading."
pub const LEGACY_BANNER: &str = "{} is not converted for OpenForce: it uses its original files.";
pub const LEGACY_BANNER_HINT: &str = "Convert it in the setup for HD textures and faster loading.";
/// Another source of the same id is not used (MOD-02-52), by the loser's path: the first when it
/// is an unconverted copy and the winner is converted, the second otherwise (two versions, two
/// packages).
pub const SHADOWED_LEGACY: &str =
    "An unconverted copy in mods\\{} is not used: this converted one is.";
pub const SHADOWED_OTHER: &str = "Another copy in mods\\{} is not used: this one is.";

/// The banner of a legacy entry named `name`, both lines.
pub fn legacy_banner(name: &str) -> String {
    format!(
        "{}\n{}",
        crate::own_text::tr_with(LEGACY_BANNER, name),
        crate::own_text::tr(LEGACY_BANNER_HINT)
    )
}

/// The button tag of list row `index`: the framework's row tags run from 32 (MOD-02-17).
pub fn row_tag(index: usize) -> u32 {
    32u32.saturating_add(u32::try_from(index).unwrap_or(u32::MAX))
}

/// The description wrapped into drawn lines (the framework wraps at 40 characters).
pub fn wrap_description(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let fits =
                line.is_empty() || line.chars().count() + 1 + word.chars().count() <= DESC_WRAP;
            if fits {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            } else {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
            }
        }
        lines.push(line);
    }
    lines.into_iter().take(DESC_LINES).collect()
}

/// The Custom Campaigns screen.
pub struct CustomCampaigns {
    /// The widget tree and its kept picture (UI-TREE-13).
    kept: Kept<CustomCampaignsAction>,
    rows: Vec<CampaignRow>,
    selected: Option<usize>,
}

/// The screen's name, the first segment of every path.
pub const SCREEN_NAME: &str = "UiCustomCampaigns";

impl CustomCampaigns {
    /// The legacy flat screen (the reference of the proofs): the same art and constants, one
    /// widget per control, one label per description line.
    fn build_screen(
        loader: &mut AssetLoader,
        rows: &[CampaignRow],
        rejected: &[String],
    ) -> R<Screen<CustomCampaignsAction>> {
        let frame = frame_rect();
        let mut screen = Screen::new("UiCustomCampaigns");

        // The landscape background, then the frame and the two panels over it, each with its
        // alpha pass (the pre-game screen's layering, MOD-02-17).
        screen.push(Widget::Image(Image {
            name: "Background".to_string(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: Skin::load(loader, BACKGROUND)?,
        }));
        screen.push(Widget::Image(Image {
            name: "Frame".to_string(),
            rect: frame,
            skin: Skin::load(loader, FRAME.0)?,
        }));
        if let Ok(shade) = Skin::load(loader, FRAME.1) {
            screen.push_veil(
                Image {
                    name: "FrameShade".to_string(),
                    rect: frame,
                    skin: shade,
                },
                128,
            );
        }
        for (name, rect, spec) in [
            ("ListPanel", LIST_RECT, PANEL_LEFT),
            ("DetailPanel", DETAIL_RECT, PANEL_RIGHT),
        ] {
            screen.push(Widget::Image(Image {
                name: name.to_string(),
                rect,
                skin: Skin::load(loader, spec.0)?,
            }));
            if let Ok(shade) = Skin::load(loader, spec.1) {
                screen.push_veil(
                    Image {
                        name: format!("{name}Shade"),
                        rect,
                        skin: shade,
                    },
                    128,
                );
            }
        }

        // The title on the frame's top edge.
        screen.push(Widget::Label(Label {
            name: "lbTitle".to_string(),
            rect: Rect::new(
                frame.x + TITLE_OFFSET.0,
                frame.y + TITLE_OFFSET.1,
                TITLE_OFFSET.2,
                TITLE_OFFSET.3,
            ),
            text: crate::own_text::tr(crate::main_menu::CUSTOM_CAMPAIGNS_LABEL).to_uppercase(),
            font: LABEL_FONT,
            align: Align::Centre,
            colour: TITLE_COLOUR,
        }));

        // One row per campaign; the rows show the manifest's own name.
        let skins = Arc::new(ButtonSkins {
            normal: Skin::load(loader, ROW_SKIN.0)?,
            hover: None,
            pressed: Skin::load(loader, ROW_SKIN.1)?,
            disabled: Skin::load(loader, ROW_SKIN.2)?,
        });
        for (i, row) in rows.iter().enumerate() {
            let i = i as i32;
            screen.push(Widget::Button(Button {
                name: format!("btCampaign{i}"),
                rect: Rect::new(
                    LIST_RECT.x + ROW_X,
                    LIST_RECT.y + ROW_Y0 + ROW_PITCH * i,
                    ROW_SIZE.0,
                    ROW_SIZE.1,
                ),
                skins: Arc::clone(&skins),
                caption: row.name.clone(),
                font: BUTTON_FONT,
                colour: CAPTION_COLOUR,
                action: CustomCampaignsAction::Select(i as usize),
                tag: row_tag(i as usize),
                enabled: true,
                hint: None,
            }));
        }

        // The detail panel: the name, the author, the description (one label per wrapped line).
        let detail = |y: i32, h: u32| Rect::new(DETAIL_RECT.x, DETAIL_RECT.y + y, DETAIL_RECT.w, h);
        screen.push(Widget::Label(Label {
            name: "lbCampaignName".to_string(),
            rect: detail(NAME_Y, NAME_H),
            text: PLACEHOLDER.to_string(),
            font: LABEL_FONT,
            align: Align::Centre,
            colour: TITLE_COLOUR,
        }));
        screen.push(Widget::Label(Label {
            name: "lbCampaignAuthor".to_string(),
            rect: detail(AUTHOR_Y, AUTHOR_H),
            text: PLACEHOLDER.to_string(),
            font: LABEL_FONT,
            align: Align::Centre,
            colour: AUTHOR_COLOUR,
        }));
        for line in 0..DESC_LINES {
            screen.push(Widget::Label(Label {
                name: format!("lbCampaignDesc{line}"),
                rect: Rect::new(
                    DETAIL_RECT.x,
                    DETAIL_RECT.y + DESC_Y + 24 * line as i32,
                    DETAIL_RECT.w,
                    24,
                ),
                text: PLACEHOLDER.to_string(),
                font: LABEL_FONT,
                align: Align::Left,
                colour: DESC_COLOUR,
            }));
        }

        // The manifests that did not register, at the foot of the list: one line each with its
        // reason (MOD-02-9's rejections, shown to the player).
        for (i, text) in reject_lines(rejected).into_iter().enumerate() {
            screen.push(Widget::Label(Label {
                name: format!("lbRejected{i}"),
                rect: Rect {
                    x: LIST_RECT.x + 16,
                    y: LIST_RECT.y + REJECT_Y + REJECT_PITCH * i as i32,
                    w: LIST_RECT.w - 32,
                    h: REJECT_PITCH as u32,
                },
                text,
                font: LABEL_FONT,
                align: Align::Left,
                colour: REJECT_COLOUR,
            }));
        }

        // Get more campaigns: the setup's browser (ours, MODREPO-01-150).
        screen.push(Widget::Button(Button {
            name: "btGetMore".to_string(),
            rect: Rect::new(
                DETAIL_RECT.x + GET_MORE_RECT.x,
                DETAIL_RECT.y + GET_MORE_RECT.y,
                GET_MORE_RECT.w,
                GET_MORE_RECT.h,
            ),
            skins: Arc::clone(&skins),
            caption: crate::own_text::tr(GET_MORE_LABEL).to_uppercase(),
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action: CustomCampaignsAction::GetMore,
            tag: 29,
            enabled: true,
            hint: None,
        }));

        // PLAY starts the selection; with no campaign there is nothing to start.
        screen.push(Widget::Button(Button {
            name: "btPlay".to_string(),
            rect: Rect::new(
                DETAIL_RECT.x + PLAY_RECT.x,
                DETAIL_RECT.y + PLAY_RECT.y,
                PLAY_RECT.w,
                PLAY_RECT.h,
            ),
            skins: Arc::clone(&skins),
            caption: crate::own_text::tr(PLAY_LABEL).to_uppercase(),
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action: CustomCampaignsAction::Start,
            // The framework's Play tag.
            tag: 30,
            enabled: !rows.is_empty(),
            hint: None,
        }));

        // Back to the main menu.
        screen.push(Widget::Button(Button {
            name: "btBack".to_string(),
            rect: BACK_RECT,
            skins: Arc::new(ButtonSkins {
                normal: Skin::load(loader, BACK_SKIN.0)?,
                hover: None,
                pressed: Skin::load(loader, BACK_SKIN.1)?,
                disabled: Skin::load(loader, BACK_SKIN.2)?,
            }),
            caption: String::new(),
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action: CustomCampaignsAction::Back,
            // The framework's Back tag.
            tag: 31,
            enabled: true,
            hint: None,
        }));

        crate::mod_layout::apply_registered(&mut screen);
        Ok(screen)
    }

    /// The legacy flat screen of `rows` with `selected` shown: the reference the tree is proven
    /// against (UI-TREE-06); the game draws the tree.
    pub fn legacy_screen(
        loader: &mut AssetLoader,
        rows: &[CampaignRow],
        rejected: &[String],
        selected: Option<usize>,
    ) -> R<Screen<CustomCampaignsAction>> {
        let mut screen = Self::build_screen(loader, rows, rejected)?;
        let (name, author, description) = details(rows, selected);
        let mut set = |name: &str, text: &str| {
            if let Some(label) = screen.label_mut(name) {
                label.text = text.to_string();
            }
        };
        set("lbCampaignName", &name);
        set("lbCampaignAuthor", &author);
        let lines = wrap_description(&description);
        for line in 0..DESC_LINES {
            let text = lines.get(line).cloned().unwrap_or_default();
            set(&format!("lbCampaignDesc{line}"), &text);
        }
        Ok(screen)
    }

    /// The layout table (UI-TREE-13), canvas rectangles as the framework gives them: groups
    /// `list` (the rows), `detail` (name, author, description) and `rejected`.
    pub fn layout(rows: usize, rejected: usize) -> LayoutTable {
        let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        let frame = frame_rect();
        let mut table = LayoutTable::new()
            .row("Background", canvas)
            .row("Frame", frame)
            .row("FrameShade", frame)
            .row("ListPanel", LIST_RECT)
            .row("ListPanelShade", LIST_RECT)
            .row("DetailPanel", DETAIL_RECT)
            .row("DetailPanelShade", DETAIL_RECT)
            .row(
                "lbTitle",
                Rect::new(
                    frame.x + TITLE_OFFSET.0,
                    frame.y + TITLE_OFFSET.1,
                    TITLE_OFFSET.2,
                    TITLE_OFFSET.3,
                ),
            )
            .row("list", canvas)
            .row("detail", canvas)
            .row("rejected", canvas)
            .row(
                "btGetMore",
                Rect::new(
                    DETAIL_RECT.x + GET_MORE_RECT.x,
                    DETAIL_RECT.y + GET_MORE_RECT.y,
                    GET_MORE_RECT.w,
                    GET_MORE_RECT.h,
                ),
            )
            .row(
                "btPlay",
                Rect::new(
                    DETAIL_RECT.x + PLAY_RECT.x,
                    DETAIL_RECT.y + PLAY_RECT.y,
                    PLAY_RECT.w,
                    PLAY_RECT.h,
                ),
            )
            .row("btBack", BACK_RECT);
        for i in 0..rows {
            table.insert(
                &format!("list.btCampaign{i}"),
                Rect::new(
                    LIST_RECT.x + ROW_X,
                    LIST_RECT.y + ROW_Y0 + ROW_PITCH * i as i32,
                    ROW_SIZE.0,
                    ROW_SIZE.1,
                ),
            );
        }
        let detail = |y: i32, h: u32| Rect::new(DETAIL_RECT.x, DETAIL_RECT.y + y, DETAIL_RECT.w, h);
        table.insert("detail.lbCampaignName", detail(NAME_Y, NAME_H));
        table.insert("detail.lbCampaignAuthor", detail(AUTHOR_Y, AUTHOR_H));
        table.insert(
            "detail.lbCampaignDesc",
            detail(DESC_Y, 24 * DESC_LINES as u32),
        );
        for i in 0..rejected {
            table.insert(
                &format!("rejected.lbRejected{i}"),
                Rect {
                    x: LIST_RECT.x + 16,
                    y: LIST_RECT.y + REJECT_Y + REJECT_PITCH * i as i32,
                    w: LIST_RECT.w - 32,
                    h: REJECT_PITCH as u32,
                },
            );
        }
        table
    }

    /// Build the screen as a widget tree over the install's art (UI-TREE-13), one row per `rows`
    /// entry. The first row (when there is one) is selected, as the framework's screen does.
    pub fn build(
        loader: &mut AssetLoader,
        rows: &[CampaignRow],
        rejected: &[String],
    ) -> R<CustomCampaigns> {
        let refuse =
            |e: crate::tree::TreeError| sf_render::err(sf_render::ErrorKind::Schema, e.to_string());
        let reject = reject_lines(rejected);
        let mut tree = Tree::with_layout(SCREEN_NAME, Self::layout(rows.len(), reject.len()));
        let root = tree.root();
        tree.add(
            root,
            "Background",
            Kind::Image(Skin::load(loader, BACKGROUND)?),
        )
        .map_err(refuse)?;
        tree.add(root, "Frame", Kind::Image(Skin::load(loader, FRAME.0)?))
            .map_err(refuse)?;
        if let Ok(shade) = Skin::load(loader, FRAME.1) {
            let id = tree
                .add(root, "FrameShade", Kind::Image(shade))
                .map_err(refuse)?;
            tree.set_opacity(id, 128);
        }
        for (name, spec) in [("ListPanel", PANEL_LEFT), ("DetailPanel", PANEL_RIGHT)] {
            tree.add(root, name, Kind::Image(Skin::load(loader, spec.0)?))
                .map_err(refuse)?;
            if let Ok(shade) = Skin::load(loader, spec.1) {
                let id = tree
                    .add(root, &format!("{name}Shade"), Kind::Image(shade))
                    .map_err(refuse)?;
                tree.set_opacity(id, 128);
            }
        }
        tree.add(
            root,
            "lbTitle",
            Kind::text(
                crate::own_text::tr(crate::main_menu::CUSTOM_CAMPAIGNS_LABEL).to_uppercase(),
                LABEL_FONT,
                Align::Centre,
                TITLE_COLOUR,
            ),
        )
        .map_err(refuse)?;
        let skins = Arc::new(ButtonSkins {
            normal: Skin::load(loader, ROW_SKIN.0)?,
            hover: None,
            pressed: Skin::load(loader, ROW_SKIN.1)?,
            disabled: Skin::load(loader, ROW_SKIN.2)?,
        });
        let list = tree.add_group(root, "list").map_err(refuse)?;
        for (i, row) in rows.iter().enumerate() {
            tree.add_button(
                list,
                &format!("btCampaign{i}"),
                ButtonSpec {
                    skins: Arc::clone(&skins),
                    caption: row.name.clone(),
                    font: BUTTON_FONT,
                    colour: CAPTION_COLOUR,
                    action: CustomCampaignsAction::Select(i),
                    tag: row_tag(i),
                    enabled: true,
                    tip: None,
                },
            )
            .map_err(refuse)?;
        }
        let detail = tree.add_group(root, "detail").map_err(refuse)?;
        tree.add(
            detail,
            "lbCampaignName",
            Kind::text(PLACEHOLDER, LABEL_FONT, Align::Centre, TITLE_COLOUR),
        )
        .map_err(refuse)?;
        tree.add(
            detail,
            "lbCampaignAuthor",
            Kind::text(PLACEHOLDER, LABEL_FONT, Align::Centre, AUTHOR_COLOUR),
        )
        .map_err(refuse)?;
        tree.add(
            detail,
            "lbCampaignDesc",
            Kind::paragraph(
                "",
                LABEL_FONT,
                Align::Left,
                DESC_COLOUR,
                Wrap {
                    chars: DESC_WRAP,
                    line_h: 24,
                    max_lines: DESC_LINES,
                },
            ),
        )
        .map_err(refuse)?;
        let rejected_group = tree.add_group(root, "rejected").map_err(refuse)?;
        for (i, text) in reject.into_iter().enumerate() {
            tree.add(
                rejected_group,
                &format!("lbRejected{i}"),
                Kind::text(text, LABEL_FONT, Align::Left, REJECT_COLOUR),
            )
            .map_err(refuse)?;
        }
        tree.add_button(
            root,
            "btGetMore",
            ButtonSpec {
                skins: Arc::clone(&skins),
                caption: crate::own_text::tr(GET_MORE_LABEL).to_uppercase(),
                font: BUTTON_FONT,
                colour: CAPTION_COLOUR,
                action: CustomCampaignsAction::GetMore,
                tag: 29,
                enabled: true,
                tip: None,
            },
        )
        .map_err(refuse)?;
        tree.add_button(
            root,
            "btPlay",
            ButtonSpec {
                skins: Arc::clone(&skins),
                caption: crate::own_text::tr(PLAY_LABEL).to_uppercase(),
                font: BUTTON_FONT,
                colour: CAPTION_COLOUR,
                action: CustomCampaignsAction::Start,
                // The framework's Play tag.
                tag: 30,
                enabled: !rows.is_empty(),
                tip: None,
            },
        )
        .map_err(refuse)?;
        tree.add_button(
            root,
            "btBack",
            ButtonSpec {
                skins: Arc::new(ButtonSkins {
                    normal: Skin::load(loader, BACK_SKIN.0)?,
                    hover: None,
                    pressed: Skin::load(loader, BACK_SKIN.1)?,
                    disabled: Skin::load(loader, BACK_SKIN.2)?,
                }),
                caption: String::new(),
                font: BUTTON_FONT,
                colour: CAPTION_COLOUR,
                action: CustomCampaignsAction::Back,
                // The framework's Back tag.
                tag: 31,
                enabled: true,
                tip: None,
            },
        )
        .map_err(refuse)?;
        crate::mod_layout::apply_registered_tree(&mut tree);
        let mut screen = CustomCampaigns {
            kept: Kept::new(tree),
            rows: rows.to_vec(),
            selected: None,
        };
        if !rows.is_empty() {
            screen.select(Some(0));
        }
        Ok(screen)
    }

    /// Show `index`'s details in the right panel; `None` clears them.
    pub fn select(&mut self, index: Option<usize>) {
        let valid = index.filter(|i| *i < self.rows.len());
        self.selected = valid;
        let (name, author, description) = details(&self.rows, valid);
        let tree = self.kept.tree_mut();
        tree.set_text_at("detail.lbCampaignName", &name);
        tree.set_text_at("detail.lbCampaignAuthor", &author);
        tree.set_text_at("detail.lbCampaignDesc", &description);
    }

    /// The row the details show.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// The rows the list was built from.
    pub fn rows(&self) -> &[CampaignRow] {
        &self.rows
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<CustomCampaignsAction> {
        self.kept.tree()
    }

    /// The window-sized picture: the kept one with the damaged parts repainted.
    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<sf_render::gpu::Frame>> {
        self.kept.image(fonts, view)
    }

    /// The screen (and its kept picture) moved to another thread's fonts: measure the nodes
    /// with `fonts` without dropping the picture, which stays valid for `view`.
    pub fn adopt(&mut self, fonts: &FontSet, view: Viewport) {
        self.kept.adopt(fonts, view);
    }

    /// One pointer event on the canvas position (`(-1, -1)`: outside): `None` a move, `Some(true)`
    /// a press, `Some(false)` a release, through the tree's one route. The release's action.
    pub fn pointer(
        &mut self,
        x: i32,
        y: i32,
        pressed: Option<bool>,
    ) -> Option<CustomCampaignsAction> {
        self.kept.pointer(x, y, pressed)
    }
}

/// What the detail panel shows for `selected`: the name, the author line and the description
/// (the placeholders when nothing is selected).
fn details(rows: &[CampaignRow], selected: Option<usize>) -> (String, String, String) {
    match selected.and_then(|i| rows.get(i)) {
        Some(row) => (
            row.name.clone(),
            if row.legacy {
                crate::own_text::tr(NOT_CONVERTED)
            } else {
                crate::own_text::tr_with(
                    BY_AUTHOR,
                    &if row.author.is_empty() {
                        crate::own_text::tr(UNKNOWN_AUTHOR)
                    } else {
                        row.author.clone()
                    },
                )
            },
            row.description.clone(),
        ),
        None => (
            PLACEHOLDER.to_string(),
            PLACEHOLDER.to_string(),
            String::new(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_geometry_is_the_framework_screen() {
        assert_eq!(frame_rect(), Rect::new(11, 6, 1008, 757));
        assert_eq!(LIST_RECT, Rect::new(59, 50, 443, 619));
        assert_eq!(DETAIL_RECT, Rect::new(502, 50, 443, 619));
        assert_eq!(TITLE_OFFSET, (468, 16, 128, 16));
        // Row 0 and row 1 in canvas pixels.
        assert_eq!(
            Rect::new(
                LIST_RECT.x + ROW_X,
                LIST_RECT.y + ROW_Y0,
                ROW_SIZE.0,
                ROW_SIZE.1
            ),
            Rect::new(167, 90, 227, 30)
        );
        assert_eq!(
            Rect::new(
                LIST_RECT.x + ROW_X,
                LIST_RECT.y + ROW_Y0 + ROW_PITCH,
                ROW_SIZE.0,
                ROW_SIZE.1
            ),
            Rect::new(167, 126, 227, 30)
        );
        // PLAY and Back.
        assert_eq!(
            Rect::new(
                DETAIL_RECT.x + PLAY_RECT.x,
                DETAIL_RECT.y + PLAY_RECT.y,
                PLAY_RECT.w,
                PLAY_RECT.h
            ),
            Rect::new(610, 590, 227, 36)
        );
        assert_eq!(BACK_RECT, Rect::new(52, 678, 48, 48));
        assert_eq!(
            Rect::new(
                DETAIL_RECT.x + GET_MORE_RECT.x,
                DETAIL_RECT.y + GET_MORE_RECT.y,
                GET_MORE_RECT.w,
                GET_MORE_RECT.h
            ),
            Rect::new(610, 538, 227, 36)
        );
    }

    #[test]
    fn the_description_wraps_at_forty_characters() {
        let lines = wrap_description(
            "A demonstration campaign that reuses the shipped Greyfell map through the SFSF format.",
        );
        assert!(
            lines.iter().all(|l| l.chars().count() <= DESC_WRAP),
            "{lines:?}"
        );
        assert_eq!(
            lines.join(" "),
            "A demonstration campaign that reuses the shipped Greyfell map through the SFSF format."
        );
        // A long word stands on its own line even when it overflows the wrap.
        let long = wrap_description("11111111111111111111111111111111111111111111 2222");
        assert_eq!(long.len(), 2);
        // More lines than the panel holds are cut.
        assert!(wrap_description(&"word ".repeat(200)).len() <= DESC_LINES);
    }

    #[test]
    fn the_rows_carry_the_framework_tags_from_32() {
        assert_eq!(row_tag(0), 32);
        assert_eq!(row_tag(2), 34);
        assert_eq!(row_tag(usize::MAX), u32::MAX);
    }

    #[test]
    fn the_rejection_lines_show_the_heading_the_reasons_and_the_overflow() {
        assert!(reject_lines(&[]).is_empty());
        let one = reject_lines(&["a.json: missing required field \"name\"".to_string()]);
        assert_eq!(one.len(), 2);
        assert_eq!(one[0], "Not registered (1):");
        let long = "x".repeat(200);
        let cut = reject_lines(&[long]);
        assert!(cut[1].chars().count() <= REJECT_CHARS);
        assert!(cut[1].ends_with("..."));
        let many: Vec<String> = (0..5).map(|i| format!("m{i}.json: bad")).collect();
        let lines = reject_lines(&many);
        assert_eq!(lines.len(), 1 + REJECT_SHOWN + 1);
        assert_eq!(lines.last().map(String::as_str), Some("... and 2 more"));
    }

    #[test]
    fn the_actions_are_distinct_per_row() {
        assert_ne!(
            CustomCampaignsAction::Select(0),
            CustomCampaignsAction::Select(1)
        );
        assert_ne!(CustomCampaignsAction::Start, CustomCampaignsAction::Back);
        assert_ne!(CustomCampaignsAction::GetMore, CustomCampaignsAction::Back);
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-13 acceptance: the tree equals the legacy flat screen (one label per description
    //! line) in pixels (whole and after each partial repaint of a pointer + select run) and in
    //! what every pixel hits. Needs the install and the corpus; skips without them.
    use super::*;
    use crate::skin::UiScale;
    use crate::tree::equiv::*;
    use crate::tree::verify::compare;

    fn rows() -> Vec<CampaignRow> {
        let long = "A campaign with a long description that wraps over many lines of the \
                    detail panel, so the paragraph has to break at forty characters.\n\nA second \
                    paragraph follows after a blank line. "
            .repeat(2);
        vec![
            CampaignRow {
                name: "Greyfell Demo".into(),
                author: "Someone".into(),
                description: "Short text.".into(),
                legacy: false,
            },
            CampaignRow {
                name: "The Long One".into(),
                author: String::new(),
                description: long,
                legacy: false,
            },
            CampaignRow {
                name: "Third".into(),
                author: "Third Author".into(),
                description: "One\ntwo\nthree".into(),
                legacy: true,
            },
        ]
    }

    fn rejected() -> Vec<String> {
        (0..5)
            .map(|i| format!("broken{i}.json: missing start_map"))
            .collect()
    }

    #[test]
    fn the_tree_draws_the_legacy_pixels_for_every_selection_and_when_empty() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        for selected in [Some(0), Some(1), Some(2), None] {
            let mut panel = CustomCampaigns::build(&mut loader, &rows(), &rejected()).unwrap();
            panel.select(selected);
            let legacy =
                CustomCampaigns::legacy_screen(&mut loader, &rows(), &rejected(), selected)
                    .unwrap();
            assert_same_pixels(
                &format!("custom campaigns {selected:?}"),
                &mut loader,
                panel.tree(),
                &legacy,
            );
        }
        let empty = CustomCampaigns::build(&mut loader, &[], &[]).unwrap();
        let legacy = CustomCampaigns::legacy_screen(&mut loader, &[], &[], None).unwrap();
        assert_same_pixels("custom campaigns empty", &mut loader, empty.tree(), &legacy);
    }

    #[test]
    fn every_pixel_hits_the_same_control_with_the_same_action() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        for rows in [rows(), Vec::new()] {
            let panel = CustomCampaigns::build(&mut loader, &rows, &rejected()).unwrap();
            let legacy =
                CustomCampaigns::legacy_screen(&mut loader, &rows, &rejected(), panel.selected())
                    .unwrap();
            assert_same_hits(
                &format!("custom campaigns {} rows", rows.len()),
                panel.tree(),
                &legacy,
            );
        }
    }

    #[test]
    fn a_pointer_and_select_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let scale = UiScale::filling(w, h);
        let mut panel = CustomCampaigns::build(&mut loader, &rows(), &rejected()).unwrap();
        let mut legacy =
            CustomCampaigns::legacy_screen(&mut loader, &rows(), &rejected(), panel.selected())
                .unwrap();
        assert_eq!(panel.kept.tree_mut().take_damage(&fonts, scale), None);
        let mut kept = tree_picture(panel.tree(), &fonts, w, h);
        let r1 = centre(panel.tree(), "list.btCampaign1");
        let r2 = centre(panel.tree(), "list.btCampaign2");
        let play = centre(panel.tree(), "btPlay");
        let back = centre(panel.tree(), "btBack");
        let script: [Step; 13] = [
            (r1, 0),
            (r1, 1),
            (r1, 2),
            (r2, 0),
            (r2, 1),
            (r2, 2),
            (play, 0),
            (play, 1),
            ((700, 700), 0),
            (r1, 1),
            (r1, 2),
            (back, 0),
            ((5, 5), 0),
        ];
        let mut partial = 0;
        for (n, ((x, y), what)) in script.into_iter().enumerate() {
            let pressed = [None, Some(true), Some(false)][what as usize];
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
            let got = panel.pointer(x, y, pressed);
            assert_eq!(got, want, "step {n}: the action fired");
            if let Some(CustomCampaignsAction::Select(i)) = got {
                panel.select(Some(i));
                legacy = CustomCampaigns::legacy_screen(
                    &mut loader,
                    &rows(),
                    &rejected(),
                    panel.selected(),
                )
                .unwrap();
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
                "custom campaigns step {n} ({x}, {y}, {what}): damage {:?} -> {} differing pixels",
                damage.as_ref().map(Vec::len),
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {n}: {diff:?}");
        }
        assert!(partial >= 11, "the run repaints in parts ({partial} of 13)");
    }

    /// `cargo test -p sf-ui --release --lib custom::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_and_select_at_4k() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let mut panel = CustomCampaigns::build(&mut loader, &rows(), &rejected()).unwrap();
        let r1 = centre(panel.tree(), "list.btCampaign1");
        let _ = panel.image(&fonts, view).unwrap();
        let runs = 15;
        let mut legacy =
            CustomCampaigns::legacy_screen(&mut loader, &rows(), &rejected(), Some(0)).unwrap();
        let mut flip = false;
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { r1 } else { (700, 700) };
            legacy.pointer_move(x, y);
            let _ = legacy_picture(&legacy, &fonts, w, h);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { r1 } else { (700, 700) };
            panel.pointer(x, y, None);
            let _ = panel.image(&fonts, view).unwrap();
        });
        let mut sel = 0usize;
        let before_select = median_ms(runs, || {
            sel = (sel + 1) % 3;
            let l = CustomCampaigns::legacy_screen(&mut loader, &rows(), &rejected(), Some(sel))
                .unwrap();
            let _ = legacy_picture(&l, &fonts, w, h);
        });
        let after_select = median_ms(runs, || {
            sel = (sel + 1) % 3;
            panel.select(Some(sel));
            let _ = panel.image(&fonts, view).unwrap();
        });
        eprintln!("== custom campaigns at {w}x{h}, median of {runs} (ms) ==");
        eprintln!("hover on/off: before {before_hover:8.3} | after {after_hover:8.3}");
        eprintln!(
            "select a row: before {before_select:8.3} (whole repaint) | after {after_select:8.3}"
        );
    }
}
