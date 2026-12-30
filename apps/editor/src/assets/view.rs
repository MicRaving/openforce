// SPDX-License-Identifier: GPL-3.0-or-later
//! The Assets section's frame: the page list, the tile grid, the inspector and the Import page.
//!
//! The section is one left pane (pages, kinds, source and search), a centre and — on Browse — an
//! inspector. Its shape is the owner's mockup `target/editorux12/mockups/assets.html`: tiles with
//! their licence and author, the drop target on the Import page, and the shared media player for
//! previews. The skins and layouts pages are the existing panels (`crate::uiskin`,
//! `crate::uilayout`), moved here unchanged.

use std::path::PathBuf;

use crate::media::MediaState;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, BadgeTone, ButtonKind};
use crate::uilayout::LayoutState;
use crate::uiskin::SkinState;

use super::{Asset, AssetsState, Category, Page, Playable};

/// The left pane's width, points.
pub const LIST_WIDTH: f32 = 208.0;
/// The inspector's width, points.
pub const INSPECTOR_WIDTH: f32 = 300.0;
/// One tile's width, points.
pub const TILE_WIDTH: f32 = 172.0;
/// The picture inside a tile, points.
const TILE_PICTURE: f32 = 96.0;
/// The gap between a tile's picture and its name, points.
const TILE_TEXT_GAP: f32 = 2.0;
/// The room the name's row takes, points (the body font's row fits in it).
const TILE_NAME_ROW: f32 = 18.0;
/// The room the licence or form line takes, points (the small font's row fits in it).
const TILE_LINE_ROW: f32 = 16.0;
/// One tile's height, points: the picture, the two text rows under it and the margins.
pub const TILE_HEIGHT: f32 =
    style::SPACE_2 + TILE_PICTURE + TILE_TEXT_GAP + TILE_NAME_ROW + TILE_LINE_ROW + style::SPACE_1;
/// One fact row of the inspector (`Kind`, `Size`...), points.
const FACT_ROW: f32 = 16.0;
/// The strip under the centre pane that the section's note is written in, points.
const NOTE_STRIP: f32 = 22.0;
/// The drop target's height on the Import page, points.
const DROP_HEIGHT: f32 = 104.0;

/// What the section may borrow for a frame.
pub struct Host<'a> {
    pub import: &'a mut crate::import::view::ImportState,
    pub media: &'a mut MediaState,
    pub skins: &'a mut SkinState,
    pub layouts: &'a mut LayoutState,
    pub install: Option<PathBuf>,
    pub mod_dir: Option<PathBuf>,
    /// The game database, for the "where is this used" rows (the Data tab's own document).
    pub doc: Option<&'a crate::dbedit::model::TableDoc>,
}

/// Draw the whole section.
pub fn show(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    state.begin_frame();
    let theme = style::theme(ui.ctx());
    // The media module's own list is the browser's sound and movie source: one library, one set
    // of names, so a tile always plays through the player that lists it.
    host.media
        .ensure_library(host.install.as_deref(), host.mod_dir.as_deref());
    state.ensure_catalogue(
        host.install.as_deref(),
        host.mod_dir.as_deref(),
        host.media.library(),
    );
    // The chosen asset's "where is this used": the database here, the files on the worker.
    let source = host
        .media
        .library()
        .map(|library| std::sync::Arc::clone(&library.source));
    state.ensure_usages(
        host.doc,
        host.install.as_deref(),
        host.mod_dir.as_deref(),
        source,
    );
    if state.busy() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
    }
    // The import manager writes into the open project: keep it pointed at the same folder.
    host.import.mod_dir = host.mod_dir.clone();
    if let Some(install) = &host.install {
        host.import.set_install(install);
    }
    if let Some(key) = state.skin_screen.take() {
        let _ = host.skins.select_screen(&key);
    }
    if let Some(stem) = state.layout_screen.take() {
        let _ = host.layouts.apply_step(&format!("screen={stem}"));
    }
    // A scripted `assets:play` starts the chosen asset in the shared player (the inspector's
    // button does the same).
    if std::mem::take(&mut state.play_request) {
        if let Some(asset) = state.selected().cloned() {
            match asset.playable.clone() {
                Some(Playable::Sound(name)) => {
                    host.media.play_sound(&name);
                    state.started.push(name);
                }
                Some(Playable::Movie(stem)) => {
                    host.media.play_movie(&stem);
                    state.started.push(format!("videos/{stem}"));
                }
                None => {
                    state.note = Some(format!("{} has no player", asset.title()));
                }
            }
        } else {
            state.note = Some("select an asset to play it".to_string());
        }
    }
    // Files dropped anywhere on the window land in the queue and the section turns to Import.
    let dropped = state.take_dropped(ui.ctx(), host.import);
    if dropped > 0 {
        state.open_page(Page::Import);
    }

    let area = ui.available_rect_before_wrap();
    let width = area.width();
    let list_width = LIST_WIDTH.min(width * 0.28).max(176.0);
    let inspector_width = INSPECTOR_WIDTH.min(width * 0.34).max(240.0);
    let with_inspector = state.page == Page::Browse;
    let list_rect =
        egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
    let inspector_rect = egui::Rect::from_min_max(
        egui::pos2(area.max.x - inspector_width, area.min.y),
        area.max,
    );
    let centre_rect = egui::Rect::from_min_max(
        egui::pos2(list_rect.max.x + style::SPACE_2, area.min.y),
        egui::pos2(
            if with_inspector {
                inspector_rect.min.x - style::SPACE_2
            } else {
                area.max.x
            },
            area.max.y,
        ),
    );
    // A note has a strip of its own under the page, so it never lies over the page's content.
    let (centre_rect, note_rect) = split_note(centre_rect, state.note.is_some());

    {
        let mut list_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        page_list(&mut list_ui, state);
    }
    {
        let mut centre = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        match state.page {
            Page::Browse => browse_page(&mut centre, state, host.media),
            Page::Import => import_page(&mut centre, state, host),
            Page::Skins => skins_page(&mut centre, host),
            Page::Layouts => layouts_page(&mut centre, host),
            Page::Packs => packs_page(&mut centre, state, host.media),
        }
    }
    if with_inspector {
        let mut inspector = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inspector_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        inspector_pane(&mut inspector, state, host);
    }
    // The panes' one dividing edge (EDITOR-UX-4), painted over the panes' fill: the list against
    // the centre, and the inspector against it.
    ui.painter().line_segment(
        [
            egui::pos2(list_rect.max.x, area.min.y),
            egui::pos2(list_rect.max.x, area.max.y),
        ],
        egui::Stroke::new(1.0, theme.line),
    );
    if with_inspector {
        ui.painter().line_segment(
            [
                egui::pos2(inspector_rect.min.x, area.min.y),
                egui::pos2(inspector_rect.min.x, area.max.y),
            ],
            egui::Stroke::new(1.0, theme.line),
        );
    }
    ui.advance_cursor_after_rect(area);

    if let Some(note) = state.note.clone() {
        let color = if note.starts_with("cannot") || note.contains("needs a licence") {
            theme.warn
        } else {
            theme.dim
        };
        ui.painter().with_clip_rect(note_rect).text(
            note_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            note,
            egui::FontId::proportional(style::SMALL),
            color,
        );
    }
    if AssetsState::hovering(ui.ctx()) {
        // The whole section is the target; the picture says so while a drag is over the window.
        let rect = area.shrink(3.0);
        ui.painter()
            .rect_filled(rect, style::RADIUS_LARGE, theme.accent_bg);
        ui.painter().rect_stroke(
            rect,
            style::RADIUS_LARGE,
            egui::Stroke::new(2.0, theme.accent),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}  Drop to import", Icon::Drop.glyph()),
            egui::FontId::proportional(style::HEADING),
            theme.accent,
        );
    }
}

/// The page's rectangle and the note's: with a note the page gives up a strip at its foot.
fn split_note(centre: egui::Rect, noted: bool) -> (egui::Rect, egui::Rect) {
    let strip = if noted { NOTE_STRIP } else { 0.0 };
    let cut = (centre.max.y - strip).max(centre.min.y);
    (
        egui::Rect::from_min_max(centre.min, egui::pos2(centre.max.x, cut)),
        egui::Rect::from_min_max(egui::pos2(centre.min.x, cut), centre.max),
    )
}

/// The left pane: the pages, the kind counts, the source and the search.
fn page_list(ui: &mut egui::Ui, state: &mut AssetsState) {
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE.fill(theme.bg1).show(ui, |ui| {
        // The pane's fill runs the whole height, not just the rows (the edge is the section's).
        ui.set_min_height(ui.available_height());
        widgets::pane_header(ui, Some(Icon::Image), "Assets", Some("Content"));
        let total = state.assets().len();
        if row(
            ui,
            Page::Browse.title(),
            Some(total),
            state.page == Page::Browse,
        ) {
            state.page = Page::Browse;
            state.category = None;
        }
        for category in Category::ALL {
            let selected = state.page == Page::Browse && state.category == Some(category);
            if row(
                ui,
                &format!("   {}", category.title()),
                Some(state.count(category)),
                selected,
            ) {
                state.page = Page::Browse;
                state.category = Some(category);
            }
        }
        ui.add_space(style::SPACE_2);
        ui.separator();
        if row(ui, Page::Import.title(), None, state.page == Page::Import) {
            state.page = Page::Import;
        }
        if row(ui, Page::Skins.title(), None, state.page == Page::Skins) {
            state.page = Page::Skins;
        }
        if row(
            ui,
            Page::Layouts.title(),
            Some(crate::uilayout::SCREENS.len()),
            state.page == Page::Layouts,
        ) {
            state.page = Page::Layouts;
        }
        if row(ui, Page::Packs.title(), None, state.page == Page::Packs) {
            state.page = Page::Packs;
        }
        ui.add_space(style::SPACE_2);
        ui.separator();
        if state.page == Page::Browse {
            let mut mod_only = state.mod_only;
            if ui
                .checkbox(&mut mod_only, "This mod only")
                .on_hover_text("Show only the files this project holds, not the game's")
                .changed()
            {
                state.mod_only = mod_only;
            }
            ui.add_space(style::SPACE_1);
            let mut favourites_only = state.favourites_only;
            if ui
                .checkbox(&mut favourites_only, "Favourites only")
                .on_hover_text(
                    "Show the files you starred; the shortlist is saved in the project file",
                )
                .changed()
            {
                state.favourites_only = favourites_only;
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} {}",
                    Icon::Star.glyph(),
                    state.favourite_count()
                ))
                .small()
                .color(theme.mute),
            );
            ui.add_space(style::SPACE_1);
            ui.horizontal(|ui| {
                let search =
                    crate::ui::widgets::search_field(ui, &mut state.search, "Search assets");
                if state.focus_search {
                    search.request_focus();
                    state.focus_search = false;
                }
            });
            ui.add_space(style::SPACE_1);
            ui.label(
                egui::RichText::new(state.shown_line())
                    .small()
                    .color(theme.mute),
            );
        } else {
            ui.add_space(style::SPACE_1);
            ui.label(
                egui::RichText::new(state.page.summary())
                    .small()
                    .color(theme.mute),
            );
        }
    });
}

/// One row of the left pane: its word, an optional count and the selection tint.
fn row(ui: &mut egui::Ui, text: &str, count: Option<usize>, selected: bool) -> bool {
    let theme = style::theme(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), style::ROW),
        egui::Sense::click(),
    );
    if selected {
        ui.painter()
            .rect_filled(rect, style::RADIUS_ROW, theme.accent_bg);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())),
            style::RADIUS_ROW,
            theme.accent,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, style::RADIUS_ROW, theme.bg2);
    }
    ui.painter().text(
        rect.min + egui::vec2(style::SPACE_3, rect.height() / 2.0),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(style::BODY),
        if selected { theme.accent } else { theme.text },
    );
    if let Some(count) = count {
        ui.painter().text(
            rect.max - egui::vec2(style::SPACE_3, rect.height() / 2.0),
            egui::Align2::RIGHT_CENTER,
            count.to_string(),
            egui::FontId::proportional(style::SMALL),
            theme.mute,
        );
    }
    response.clicked()
}

/// A page heading: the page's word, its one-line promise.
fn page_header(ui: &mut egui::Ui, page: Page) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(page.icon().rich(style::ICON, theme.dim));
        ui.label(
            egui::RichText::new(page.title())
                .strong()
                .size(style::HEADING),
        );
    });
    ui.label(
        egui::RichText::new(page.summary())
            .small()
            .color(theme.mute),
    );
    ui.separator();
}

/// Browse: the tile grid of the filtered assets. When the kind filter names a playable kind,
/// the media library's own panel (its search, its groups, its play list) sits above the tiles:
/// the Sound and video window's extras folded in (EDAUD-25), so there is one browser.
fn browse_page(ui: &mut egui::Ui, state: &mut AssetsState, media: &mut MediaState) {
    page_header(ui, Page::Browse);
    match state.category {
        Some(Category::Sounds) => {
            media.sounds_panel(ui);
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
        }
        Some(Category::Videos) => {
            media.videos_panel(ui);
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
        }
        _ => {}
    }
    let visible: Vec<Asset> = state.visible().into_iter().cloned().collect();
    if visible.is_empty() {
        let what = if state.favourites_only {
            "favourites".to_string()
        } else {
            state.category.map_or("assets".to_string(), |kind| {
                kind.title().to_ascii_lowercase()
            })
        };
        if style::empty_state(
            ui,
            &format!("No {what} here"),
            "Import a file",
            "Drop a picture, sound or model on this section, or use the Import page.",
        ) {
            state.page = Page::Import;
        }
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("assets-grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for asset in &visible {
                    tile(ui, state, asset, media);
                }
            });
        });
}

/// One tile: the picture (or the sound's waveform, or a movie's first frame), the name, the
/// licence or form line and a star when the asset is on the shortlist. A click chooses it, Ctrl
/// adds it, Shift extends (EDITOR-ASSETS-7).
fn tile(ui: &mut egui::Ui, state: &mut AssetsState, asset: &Asset, media: &MediaState) {
    let theme = style::theme(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(TILE_WIDTH, TILE_HEIGHT), egui::Sense::click());
    let chosen = state.is_chosen(asset);
    let primary = state
        .selected()
        .is_some_and(|picked| picked.file == asset.file);
    let starred = state.is_favourite(asset);
    let fill = if primary { theme.accent_bg } else { theme.bg2 };
    ui.painter().rect_filled(rect, style::RADIUS_LARGE, fill);
    ui.painter().rect_stroke(
        rect,
        style::RADIUS_LARGE,
        egui::Stroke::new(
            if primary { 1.5 } else { 1.0 },
            if primary || chosen {
                theme.accent
            } else if response.hovered() {
                theme.line_strong
            } else {
                theme.line
            },
        ),
        egui::StrokeKind::Inside,
    );
    let picture_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.center().x - TILE_PICTURE / 2.0,
            rect.min.y + style::SPACE_2,
        ),
        egui::vec2(TILE_PICTURE, TILE_PICTURE),
    );
    ui.painter()
        .rect_filled(picture_rect, style::RADIUS, theme.bg0);
    let mut painted = false;
    if let Some(tile_art) = state.tile_art(ui.ctx(), asset, media) {
        match tile_art {
            super::TileArt::Waveform(waveform) => {
                paint_waveform(ui, picture_rect.shrink(6.0), waveform, theme.sound);
                painted = true;
            }
            super::TileArt::Movie(texture) => {
                ui.painter().image(
                    texture.id(),
                    picture_rect.shrink(2.0),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    theme.white,
                );
                painted = true;
            }
            super::TileArt::Bik(facts) => {
                // A raw .bik has no picture until the setup's video step converts it (Bink is
                // transcoded, not decoded in-tree); its container's own facts make the tile
                // (edkit26).
                ui.painter().text(
                    egui::pos2(picture_rect.center().x, picture_rect.min.y + 14.0),
                    egui::Align2::CENTER_CENTER,
                    "Bink",
                    egui::FontId::proportional(15.0),
                    theme.mute,
                );
                for (row, line) in [
                    format!("{} × {}", facts.width, facts.height),
                    format!("{} frames", facts.frames),
                    format!(
                        "{} fps{}",
                        facts.fps,
                        if facts.audio { ", audio" } else { "" }
                    ),
                    format!("{} s", facts.seconds),
                ]
                .into_iter()
                .enumerate()
                {
                    ui.painter().text(
                        egui::pos2(
                            picture_rect.center().x,
                            picture_rect.min.y + 36.0 + (row as f32) * 14.0,
                        ),
                        egui::Align2::CENTER_CENTER,
                        line,
                        egui::FontId::monospace(11.0),
                        theme.text,
                    );
                }
                painted = true;
            }
        }
    }
    if !painted {
        if let Some(texture) = state.thumbnail(ui.ctx(), asset) {
            ui.painter().image(
                texture.id(),
                picture_rect.shrink(2.0),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                theme.white,
            );
        } else {
            let glyph = match asset.category {
                Category::Sounds | Category::Videos if asset.playable.is_some() => {
                    Icon::Play.glyph()
                }
                _ => asset.category.icon().glyph(),
            };
            ui.painter().text(
                picture_rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(30.0),
                theme.mute,
            );
        }
    }
    if starred {
        ui.painter().text(
            egui::pos2(picture_rect.max.x - 4.0, picture_rect.min.y + 4.0),
            egui::Align2::RIGHT_TOP,
            Icon::Star.glyph(),
            egui::FontId::proportional(16.0),
            theme.accent_light,
        );
    }
    let name = truncate(asset.title(), 24);
    ui.painter().text(
        egui::pos2(
            rect.min.x + style::SPACE_2,
            picture_rect.max.y + TILE_TEXT_GAP,
        ),
        egui::Align2::LEFT_TOP,
        name,
        egui::FontId::proportional(style::BODY),
        if primary { theme.accent } else { theme.text },
    );
    let line = state.sound_seconds(asset).map_or_else(
        || {
            asset
                .provenance_line()
                .unwrap_or_else(|| asset.detail.clone())
        },
        |seconds| format!("{} · {seconds} s", asset.detail),
    );
    ui.painter().text(
        egui::pos2(
            rect.min.x + style::SPACE_2,
            picture_rect.max.y + TILE_TEXT_GAP + TILE_NAME_ROW,
        ),
        egui::Align2::LEFT_TOP,
        truncate(&line, 27),
        egui::FontId::proportional(style::SMALL),
        theme.mute,
    );
    let shortlist = if starred {
        format!("\n{} on the shortlist", Icon::Star.glyph())
    } else {
        String::new()
    };
    response
        .on_hover_text(format!(
            "{}\n{}  ·  {}\n{}{shortlist}",
            asset.name,
            asset.source(),
            asset.detail,
            asset
                .provenance_line()
                .unwrap_or_else(|| "no import record".to_string()),
        ))
        .clicked()
        .then(|| {
            let modifiers = ui.input(|input| input.modifiers);
            state.click(asset, modifiers.ctrl || modifiers.command, modifiers.shift);
        });
}

/// A sound's waveform strip: one bar per column, the peak from the middle in both directions.
pub(crate) fn paint_waveform(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    waveform: &super::art::Waveform,
    color: egui::Color32,
) {
    if waveform.peaks.is_empty() || rect.height() <= 0.0 {
        return;
    }
    let middle = rect.center().y;
    let half = rect.height() / 2.0;
    let step = rect.width() / waveform.peaks.len() as f32;
    for (column, peak) in waveform.peaks.iter().enumerate() {
        let height = (f32::from(*peak) / 255.0) * half;
        if height <= 0.5 {
            continue;
        }
        let x = rect.min.x + (column as f32 + 0.5) * step;
        ui.painter().line_segment(
            [
                egui::pos2(x, middle - height),
                egui::pos2(x, middle + height),
            ],
            egui::Stroke::new(step.clamp(1.0, 3.0), color),
        );
    }
    ui.painter().line_segment(
        [
            egui::pos2(rect.min.x, middle),
            egui::pos2(rect.max.x, middle),
        ],
        egui::Stroke::new(0.5, color),
    );
}

/// `text` cut to `max` characters with an ellipsis.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let mut out = cut.trim_end().to_string();
    out.push('…');
    out
}

/// The inspector: the chosen asset's facts and the one action it has.
fn inspector_pane(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE.fill(theme.bg1).show(ui, |ui| {
        ui.set_min_height(ui.available_height());
        widgets::pane_header(ui, Some(Icon::Info), "Inspector", None);
        egui::ScrollArea::vertical()
            .id_salt("assets-inspector")
            .auto_shrink([false, false])
            .show(ui, |ui| inspector_body(ui, state, host));
    });
}

/// The inspector's content, under its header.
fn inspector_body(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    match state.chosen_count() {
        0 => {
            ui.label(
                egui::RichText::new(
                    "Pick a tile to see where it comes from, its licence and author, what it \
                     plays as, and where the game uses it. Ctrl-click adds a tile to the \
                     selection, Shift-click takes the range.",
                )
                .small()
                .color(theme.mute),
            );
            return;
        }
        1 => {}
        count => {
            inspector_multi(ui, state, host, count);
            return;
        }
    }
    let Some(asset) = state.selected().cloned() else {
        return;
    };
    ui.label(
        egui::RichText::new(asset.title())
            .strong()
            .size(style::HEADING),
    );
    ui.label(
        egui::RichText::new(asset.name.as_str())
            .small()
            .color(theme.mute),
    );
    ui.add_space(style::SPACE_1);
    widgets::badge(
        ui,
        if asset.from_mod {
            BadgeTone::Accent
        } else {
            BadgeTone::Blue
        },
        asset.source(),
    );
    // The shortlist (EDITOR-ASSETS-8): a star that lives in the project file.
    let starred = state.is_favourite(&asset);
    ui.add_space(style::SPACE_1);
    if widgets::controls::button(
        ui,
        if starred {
            ButtonKind::Default
        } else {
            ButtonKind::Ghost
        },
        Some(Icon::Star),
        if starred {
            "On the shortlist — remove"
        } else {
            "Add to the shortlist"
        },
        true,
        "Favourites are saved in the project file, so they outlive this session",
    )
    .clicked()
    {
        let now = state.toggle_favourite(&asset);
        state.note = Some(if now {
            format!(
                "{} added to the shortlist (saved with the project)",
                asset.title()
            )
        } else {
            format!("{} taken off the shortlist", asset.title())
        });
    }
    ui.add_space(style::SPACE_2);
    key_value(ui, "Kind", asset.category.title());
    key_value(ui, "Form", asset.detail.as_str());
    key_value(ui, "Size", super::browse::size_text(asset.bytes).as_str());
    if let Some(seconds) = state.sound_seconds(&asset) {
        key_value(ui, "Length", format!("{seconds} s").as_str());
    }
    if let Some(line) = asset.provenance_line() {
        key_value(ui, "Licence", line.as_str());
    } else {
        key_value(ui, "Licence", "—");
    }

    if asset.category == Category::Pictures && asset.from_mod {
        ui.add_space(style::SPACE_2);
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width, (width * 0.62).min(190.0)),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(rect, style::RADIUS, theme.bg0);
        if let Some(texture) = state.picture(ui.ctx(), &asset) {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x.max(1.0))
                .min(rect.height() / size.y.max(1.0))
                .min(4.0);
            let shown = size * scale;
            let target = egui::Rect::from_center_size(rect.center(), shown);
            ui.painter().image(
                texture.id(),
                target,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                theme.white,
            );
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No preview",
                egui::FontId::proportional(style::BODY),
                theme.mute,
            );
        }
    }

    ui.add_space(style::SPACE_2);
    match &asset.playable {
        Some(Playable::Sound(name)) => {
            let playing = host.media.playing_name() == Some(name.as_str());
            if widgets::controls::button(
                ui,
                if playing {
                    ButtonKind::Default
                } else {
                    ButtonKind::Primary
                },
                Some(if playing { Icon::Pause } else { Icon::Play }),
                if playing { "Stop" } else { "Play the sound" },
                true,
                "Played by the shared media player (the one Sound and video uses)",
            )
            .clicked()
            {
                if playing {
                    host.media.stop_sound();
                } else {
                    host.media.play_sound(name);
                    state.started.push(name.clone());
                }
            }
            ui.add_space(style::SPACE_1);
            host.media.player(ui);
        }
        Some(Playable::Movie(stem)) => {
            if widgets::controls::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Play),
                "Play the movie",
                true,
                "Played by the shared media player (the one Sound and video uses)",
            )
            .clicked()
            {
                host.media.play_movie(stem);
                state.started.push(format!("videos/{stem}"));
            }
            ui.add_space(style::SPACE_1);
            host.media.player(ui);
        }
        None => {
            ui.label(
                egui::RichText::new(if asset.category == Category::Models {
                    "A model is judged in the game or the map's placement preview."
                } else {
                    "This file has no player."
                })
                .small()
                .color(theme.mute),
            );
        }
    }

    // Above the forms: the places that use the file are a fact about it, and below the licence
    // form they fell off the foot of a 800-point window.
    ui.add_space(style::SPACE_2);
    usages_panel(ui, state, &asset);

    ui.add_space(style::SPACE_2);
    if asset.from_mod
        && host
            .import
            .finished
            .iter()
            .any(|record| record.target == asset.name)
    {
        ui.separator();
        if state.removing.as_deref() == Some(asset.name.as_str()) {
            ui.label(
                egui::RichText::new("Remove this file and its import record?")
                    .small()
                    .color(theme.warn),
            );
            ui.horizontal(|ui| {
                if widgets::controls::button(
                    ui,
                    ButtonKind::Danger,
                    Some(Icon::Trash),
                    "Remove it",
                    true,
                    "Delete the file, its sidecar and the record from the mod",
                )
                .clicked()
                {
                    let _ = state.remove_asset(host.import, &asset);
                }
                if widgets::controls::button(
                    ui,
                    ButtonKind::Ghost,
                    None,
                    "Keep it",
                    true,
                    "Leave the file in the mod",
                )
                .clicked()
                {
                    state.removing = None;
                }
            });
        } else if widgets::controls::button(
            ui,
            ButtonKind::Danger,
            Some(Icon::Trash),
            "Remove…",
            true,
            "Delete this import from the mod (its file, sidecar and record)",
        )
        .clicked()
        {
            state.removing = Some(asset.name.clone());
        }
    }

    licence_panel(ui, state, Some(&mut *host.import));
}

/// The multi-selection's inspector: what is chosen, the batch licence and the way back to one
/// tile.
fn inspector_multi(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>, count: usize) {
    let theme = style::theme(ui.ctx());
    ui.label(
        egui::RichText::new(format!("{count} assets chosen"))
            .strong()
            .size(style::HEADING),
    );
    ui.label(
        egui::RichText::new(
            "A plain click chooses one; Ctrl-click adds or removes one; Shift-click takes the \
             range. The licence below is set on every chosen file at once.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_2);
    let names: Vec<String> = state
        .chosen_assets()
        .iter()
        .map(|asset| asset.name.clone())
        .collect();
    for name in names.iter().take(10) {
        ui.label(egui::RichText::new(name).small().color(theme.text));
    }
    if names.len() > 10 {
        ui.label(
            egui::RichText::new(format!("…and {} more", names.len() - 10))
                .small()
                .color(theme.mute),
        );
    }
    let starred = names
        .iter()
        .filter(|name| {
            state
                .assets()
                .iter()
                .any(|asset| &asset.name == *name && state.is_favourite(asset))
        })
        .count();
    ui.add_space(style::SPACE_2);
    if widgets::controls::button(
        ui,
        if starred == count {
            ButtonKind::Default
        } else {
            ButtonKind::Ghost
        },
        Some(Icon::Star),
        if starred == count {
            "Take all off the shortlist"
        } else {
            "Add all to the shortlist"
        },
        true,
        "The shortlist is saved in the project file",
    )
    .clicked()
    {
        let remove = starred == count;
        let chosen: Vec<Asset> = state.chosen_assets().into_iter().cloned().collect();
        for asset in &chosen {
            if state.is_favourite(asset) == remove {
                state.toggle_favourite(asset);
            }
        }
    }
    ui.add_space(style::SPACE_2);
    licence_panel(ui, state, Some(&mut *host.import));
}

/// The batch licence form: one licence, author and credit line for every chosen file.
fn licence_panel(
    ui: &mut egui::Ui,
    state: &mut AssetsState,
    import: Option<&mut crate::import::view::ImportState>,
) {
    let theme = style::theme(ui.ctx());
    ui.separator();
    ui.label(
        egui::RichText::new(format!(
            "Licence and credit for the chosen {} file{}",
            state.chosen_count(),
            crate::ui::widgets::plural_suffix(state.chosen_count())
        ))
        .strong(),
    );
    ui.label(
        egui::RichText::new(
            "Sets the record this mod's imports.json keeps for each chosen file. Like every \
             editor write it is written by the one Save.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_1);
    egui::Grid::new("assets-batch-licence")
        .num_columns(2)
        .spacing([style::SPACE_2, style::SPACE_1])
        .show(ui, |ui| {
            ui.label("Licence");
            ui.add(
                crate::ui::widgets::line_edit(&mut state.batch.licence)
                    .hint_text("required, e.g. CC0, CC-BY-4.0, own work")
                    .desired_width(190.0),
            );
            ui.end_row();
            ui.label("Author");
            ui.add(
                crate::ui::widgets::line_edit(&mut state.batch.author)
                    .hint_text("required")
                    .desired_width(190.0),
            );
            ui.end_row();
            ui.label("Attribution");
            ui.add(
                crate::ui::widgets::line_edit(&mut state.batch.attribution)
                    .hint_text("the credit line")
                    .desired_width(190.0),
            );
            ui.end_row();
        });
    ui.add_space(style::SPACE_1);
    let Some(import) = import else {
        return;
    };
    let ready = state.batch.filled();
    if widgets::controls::button(
        ui,
        ButtonKind::Primary,
        Some(Icon::Check),
        "Set on the chosen files",
        ready,
        if ready {
            "Write this licence, author and credit into every chosen file's import record"
        } else {
            "Fill in a licence and an author first"
        },
    )
    .clicked()
    {
        let _ = state.apply_batch_licence(import);
    }
}

/// Where the chosen asset is used: the game data rows, the meshes' materials, the sound table
/// and the scripts that name it, each a link to its place (EDITOR-ASSETS-10).
fn usages_panel(ui: &mut egui::Ui, state: &mut AssetsState, asset: &Asset) {
    let theme = style::theme(ui.ctx());
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Used in").strong());
        if let Some(set) = state.usages_of(asset) {
            if !set.is_empty() {
                widgets::badge(ui, BadgeTone::Blue, &set.len().to_string());
            }
        }
    });
    let Some(set) = state.usages_of(asset) else {
        return;
    };
    ui.label(egui::RichText::new(set.totals()).small().color(theme.mute));
    if set.is_empty() {
        if !set.scanning {
            ui.label(
                egui::RichText::new(
                    "No place in the game data, the materials, the sound table or the scripts \
                     names this file.",
                )
                .small()
                .color(theme.mute),
            );
        }
        return;
    }
    let mut jump = None;
    for kind in super::usages::UsageKind::ALL {
        let items: Vec<&super::usages::Usage> = set
            .items
            .iter()
            .filter(|usage| usage.kind == kind)
            .collect();
        if items.is_empty() {
            continue;
        }
        ui.add_space(style::SPACE_1);
        ui.label(
            egui::RichText::new(kind.label())
                .small()
                .strong()
                .color(theme.dim),
        );
        // The scan's answer is complete (EDAUD-24); the panel still draws a page's worth and
        // names the true rest.
        const MAX_DRAWN: usize = 24;
        let (drawn, hidden) = match items.get(..MAX_DRAWN) {
            Some(head) if items.len() > MAX_DRAWN => (head, items.len() - MAX_DRAWN),
            _ => (&items[..], 0usize),
        };
        for usage in drawn {
            let link = ui
                .add(egui::Link::new(
                    egui::RichText::new(&usage.label).small().color(theme.blue),
                ))
                .on_hover_text(if usage.jump.is_some() {
                    "Open this place"
                } else {
                    "This place has no section to open (a file a pack holds)"
                });
            if link.clicked() {
                jump = usage.jump.clone();
            }
            ui.label(egui::RichText::new(&usage.detail).small().color(theme.mute));
        }
        if hidden > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "… {} more place{} of this kind",
                    hidden,
                    crate::ui::widgets::plural_suffix(hidden)
                ))
                .small()
                .color(theme.mute),
            );
        }
    }
    if let Some(jump) = jump {
        state.request_jump(jump);
    }
}

/// `Label   value` rows of the inspector.
fn key_value(ui: &mut egui::Ui, label: &str, value: &str) {
    let theme = style::theme(ui.ctx());
    ui.scope(|ui| {
        // Facts are text, not controls: a control's row height would push the uses off the foot.
        ui.spacing_mut().interact_size.y = FACT_ROW;
        ui.horizontal(|ui| {
            ui.add_sized(
                [64.0, FACT_ROW],
                egui::Label::new(egui::RichText::new(label).small().color(theme.mute)),
            );
            ui.label(egui::RichText::new(value).small().color(theme.text));
        });
    });
}

/// Import: the drop target, the batch licence step, the queue and the finished imports.
fn import_page(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    page_header(ui, Page::Import);
    egui::ScrollArea::vertical()
        .id_salt("assets-import")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            drop_target(ui, state, host);
            ui.add_space(style::SPACE_2);

            // A path can still be pasted, and a scripted run uses it.
            ui.horizontal(|ui| {
                ui.label("File");
                ui.add(
                    crate::ui::widgets::line_edit(&mut host.import.path_field)
                        .hint_text("a PNG, DDS, TGA, WAV, MP3, AAC or glTF 2.0 .glb file")
                        .desired_width(360.0),
                );
                if widgets::browse_button(
                    ui,
                    "Browse…",
                    "Choose the file in the system's file dialog",
                )
                .clicked()
                {
                    if let Some(chosen) = crate::ui::dialog::browse(
                        crate::ui::dialog::Pick::File(crate::ui::dialog::IMPORTS),
                        &host.import.path_field,
                    ) {
                        host.import.path_field = chosen;
                    }
                }
                let add = widgets::controls::button(
                    ui,
                    ButtonKind::Primary,
                    Some(Icon::Plus),
                    "Add",
                    !host.import.path_field.trim().is_empty(),
                    "Queue the file: the kind is read from its bytes",
                );
                if add.clicked() && !host.import.path_field.trim().is_empty() {
                    let text = std::mem::take(&mut host.import.path_field);
                    let paths: Vec<PathBuf> = text
                        .lines()
                        .map(|line| line.trim().trim_matches('"').trim())
                        .filter(|line| !line.is_empty())
                        .map(PathBuf::from)
                        .collect();
                    state.drop_files(&paths, host.import);
                }
            });
            ui.add_space(style::SPACE_2);

            licence_step(ui, state, host.import);
            ui.add_space(style::SPACE_2);

            queue_list(ui, state, host);
            ui.add_space(style::SPACE_2);

            let running = state.import_blocked(host.import);
            let enabled = running.is_ok();
            let why =
                running.as_ref().err().cloned().unwrap_or_else(|| {
                    "Convert and place every queued file in the mod".to_string()
                });
            ui.horizontal(|ui| {
                // A file whose own record (or an earlier answer) holds a licence needs no new
                // acceptance; a first import is blocked until the gate filled its provenance.
                let response = widgets::controls::button(
                    ui,
                    ButtonKind::Primary,
                    Some(Icon::Check),
                    "Import all",
                    enabled,
                    &why,
                );
                if response.clicked() {
                    let _ = state.run_import(host.import);
                }
                if !host.import.results.is_empty()
                    && widgets::controls::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "Clear results",
                        true,
                        "Forget the finished lines; the files stay in the mod",
                    )
                    .clicked()
                {
                    host.import.results.clear();
                }
            });
            if let Err(why) = &running {
                ui.label(egui::RichText::new(why).small().color(theme.mute));
            }

            if !host.import.results.is_empty() {
                ui.add_space(style::SPACE_2);
                ui.label(egui::RichText::new("Results").strong());
                for line in &host.import.results {
                    match &line.outcome {
                        Ok(report) => {
                            let replaced = if report.replaced { " (replaced)" } else { "" };
                            ui.label(format!(
                                "{} → {}{replaced}: {}",
                                line.name, report.target, report.summary
                            ));
                            for warning in &report.warnings {
                                ui.label(egui::RichText::new(warning).small().color(theme.warn));
                            }
                        }
                        Err(why) => {
                            ui.label(
                                egui::RichText::new(format!("{}: {why}", line.name))
                                    .small()
                                    .color(theme.error),
                            );
                        }
                    }
                }
            }

            ui.add_space(style::SPACE_2);
            ui.separator();
            egui::CollapsingHeader::new("Name a new model for the game")
                .id_salt("assets-mesh-name")
                .default_open(false)
                .show(ui, |ui| {
                    crate::import::view::mesh_name_panel(ui, host.import, theme.error);
                });

            ui.add_space(style::SPACE_2);
            ui.separator();
            finished_list(ui, state, host);
        });
}

/// The dashed drop target: files dropped anywhere on the section arrive here.
fn drop_target(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), DROP_HEIGHT),
        egui::Sense::click(),
    );
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        style::RADIUS_LARGE,
        if hovered { theme.accent_bg } else { theme.bg2 },
    );
    ui.painter().rect_stroke(
        rect,
        style::RADIUS_LARGE,
        egui::Stroke::new(
            1.5,
            if hovered {
                theme.accent
            } else {
                theme.line_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        egui::pos2(rect.center().x, rect.center().y - 16.0),
        egui::Align2::CENTER_CENTER,
        format!(
            "{}   Drop files anywhere in this section",
            Icon::Drop.glyph()
        ),
        egui::FontId::proportional(style::HEADING),
        if hovered { theme.accent } else { theme.text },
    );
    ui.painter().text(
        egui::pos2(rect.center().x, rect.center().y + 8.0),
        egui::Align2::CENTER_CENTER,
        "Pictures, sounds, models and videos. The editor reads the kind from the file.",
        egui::FontId::proportional(style::SMALL),
        theme.mute,
    );
    ui.painter().text(
        egui::pos2(rect.center().x, rect.center().y + 26.0),
        egui::Align2::CENTER_CENTER,
        "Licence and author are asked once for the batch below.",
        egui::FontId::proportional(style::SMALL),
        theme.mute,
    );
    if response.clicked() {
        if let Some(chosen) = crate::ui::dialog::browse(
            crate::ui::dialog::Pick::File(crate::ui::dialog::IMPORTS),
            &host.import.path_field,
        ) {
            state.drop_files(&[PathBuf::from(chosen)], host.import);
        }
    }
}

/// The licence step: one licence and author for the batch, and the acceptance switch.
fn licence_step(
    ui: &mut egui::Ui,
    state: &mut AssetsState,
    import: &mut crate::import::view::ImportState,
) {
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE
        .fill(theme.bg2)
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_3 as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Licence and author, once for this batch")
                        .strong()
                        .size(style::BODY),
                );
            });
            ui.label(
                egui::RichText::new(
                    "Nothing enters the mod without them: they are written into imports.json \
                     beside the file. A file this mod already imported keeps the licence it has.",
                )
                .small()
                .color(theme.mute),
            );
            ui.add_space(style::SPACE_1);
            egui::Grid::new("assets-licence")
                .num_columns(2)
                .spacing([style::SPACE_2, style::SPACE_1])
                .show(ui, |ui| {
                    ui.label("Licence");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.gate.licence)
                            .hint_text("required, e.g. CC0, CC-BY-4.0, own work")
                            .desired_width(260.0),
                    );
                    ui.end_row();
                    ui.label("Author");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.gate.author)
                            .hint_text("required")
                            .desired_width(260.0),
                    );
                    ui.end_row();
                    ui.label("Attribution");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut state.gate.attribution)
                            .hint_text("the credit line, when the licence asks for one")
                            .desired_width(360.0),
                    );
                    ui.end_row();
                });
            ui.add_space(style::SPACE_1);
            ui.checkbox(
                &mut state.gate.accepted,
                "I may use these files under this licence",
            )
            .on_hover_text("The import is refused until this is ticked");
            ui.horizontal(|ui| {
                let filled = state.gate.filled();
                if widgets::controls::button(
                    ui,
                    ButtonKind::Default,
                    Some(Icon::Check),
                    "Apply to the queue",
                    filled && state.gate.accepted,
                    if state.gate.accepted {
                        "Fill every queued file with this licence and author"
                    } else {
                        "Fill in a licence and an author, and tick the switch, first"
                    },
                )
                .clicked()
                {
                    let missing = state.fill_queue(import);
                    state.note = Some(if missing == 0 {
                        "Every queued file has a licence and an author".to_string()
                    } else {
                        format!(
                            "{missing} file{} still need a licence and an author",
                            crate::ui::widgets::plural_suffix(missing)
                        )
                    });
                }
                let missing = state.fill_queue(import);
                if missing == 0 && !import.queue.is_empty() {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} file{} ready",
                            import.queue.len(),
                            crate::ui::widgets::plural_suffix(import.queue.len())
                        ))
                        .small()
                        .color(theme.ok),
                    );
                } else if !import.queue.is_empty() {
                    ui.label(
                        egui::RichText::new(format!(
                            "{missing} file{} need a licence",
                            crate::ui::widgets::plural_suffix(missing)
                        ))
                        .small()
                        .color(theme.warn),
                    );
                }
            });
        });
}

/// The queue: one card per file, with its preview and the licence it will be recorded with.
fn queue_list(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    ui.label(
        egui::RichText::new(if host.import.queue.is_empty() {
            "Nothing queued".to_string()
        } else {
            format!("To import ({})", host.import.queue.len())
        })
        .strong(),
    );
    if host.import.queue.is_empty() {
        ui.label(
            egui::RichText::new("Drop a file above, or type its path.")
                .small()
                .color(theme.mute),
        );
        return;
    }
    let mut remove: Option<usize> = None;
    for (index, item) in host.import.queue.iter().enumerate() {
        egui::Frame::NONE
            .fill(theme.bg1)
            .stroke(egui::Stroke::new(1.0, theme.line))
            .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
            .inner_margin(egui::Margin::same(style::SPACE_2 as i8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (picture, _) =
                        ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
                    ui.painter().rect_filled(picture, style::RADIUS, theme.bg0);
                    if let Some(texture) = state.queue_texture(ui.ctx(), item) {
                        ui.painter().image(
                            texture.id(),
                            picture.shrink(2.0),
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            theme.white,
                        );
                    } else {
                        ui.painter().text(
                            picture.center(),
                            egui::Align2::CENTER_CENTER,
                            item.kind()
                                .map_or(Icon::Alert, |kind| match kind {
                                    crate::import::Kind::Texture => Icon::Image,
                                    crate::import::Kind::Audio => Icon::Music,
                                    crate::import::Kind::Model => Icon::Layers,
                                })
                                .glyph(),
                            egui::FontId::proportional(22.0),
                            theme.mute,
                        );
                    }
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&item.name).strong());
                        let kind = item.kind().map_or_else(
                            || "unknown kind".to_string(),
                            |kind| kind.label().to_string(),
                        );
                        ui.label(
                            egui::RichText::new(format!("{}  ·  {}", kind, preview_line(item)))
                                .small()
                                .color(theme.mute),
                        );
                        if item.provenance.licence.trim().is_empty()
                            || item.provenance.author.trim().is_empty()
                        {
                            ui.label(
                                egui::RichText::new("needs a licence and an author")
                                    .small()
                                    .color(theme.warn),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {}",
                                    item.provenance.licence.trim(),
                                    item.provenance.author.trim()
                                ))
                                .small()
                                .color(theme.ok),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::controls::button(
                            ui,
                            ButtonKind::Ghost,
                            Some(Icon::Close),
                            "Remove",
                            true,
                            "Take this file out of the queue (nothing is deleted)",
                        )
                        .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            });
    }
    if let Some(index) = remove {
        if index < host.import.queue.len() {
            host.import.queue.remove(index);
        }
        if host.import.queue.is_empty() {
            state.clear_queue_previews();
        }
    }
}

/// What a queue item's preview says in words.
fn preview_line(item: &crate::import::view::QueueItem) -> String {
    use crate::import::view::Preview;
    match &item.preview {
        Preview::Texture(thumb) => format!(
            "{}x{} {}, {}",
            thumb.source_width,
            thumb.source_height,
            thumb.source,
            crate::import::texture::class_label(thumb.class)
        ),
        Preview::Audio(info) => info.line(),
        Preview::Model(info) => info.line(),
        Preview::Failed(why) => format!("cannot be imported: {why}"),
    }
}

/// The mod's finished imports: what is in the mod and can be removed.
fn finished_list(ui: &mut egui::Ui, state: &mut AssetsState, host: &mut Host<'_>) {
    let theme = style::theme(ui.ctx());
    host.import.refresh_finished();
    ui.label(egui::RichText::new("In the mod").strong());
    if let Some(why) = &host.import.finished_error {
        ui.label(
            egui::RichText::new(format!("{}: {why}", crate::import::manifest::FILE_NAME))
                .small()
                .color(theme.error),
        );
    }
    if host.import.finished.is_empty() && host.import.finished_error.is_none() {
        ui.label(
            egui::RichText::new("No finished imports yet.")
                .small()
                .color(theme.mute),
        );
        return;
    }
    let mut ask: Option<String> = None;
    let mut remove_now: Option<String> = None;
    let mut keep = false;
    for record in &host.import.finished {
        let target = record.target.clone();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&record.target).strong());
            ui.label(
                egui::RichText::new(format!(
                    "{} · {} · {} · {}",
                    record.kind, record.licence, record.author, record.date
                ))
                .small()
                .color(theme.mute),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.removing.as_deref() == Some(target.as_str()) {
                    if widgets::controls::button(
                        ui,
                        ButtonKind::Danger,
                        None,
                        "Remove it",
                        true,
                        "Delete the file, its sidecar and the record",
                    )
                    .clicked()
                    {
                        remove_now = Some(target.clone());
                    }
                    if widgets::controls::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "Keep it",
                        true,
                        "Leave the file in the mod",
                    )
                    .clicked()
                    {
                        keep = true;
                    }
                } else if widgets::controls::button(
                    ui,
                    ButtonKind::Ghost,
                    Some(Icon::Trash),
                    "Remove",
                    true,
                    "Ask to delete this import from the mod",
                )
                .clicked()
                {
                    ask = Some(target.clone());
                }
            });
        });
        if let Some(side) = &record.sidecar {
            ui.label(
                egui::RichText::new(format!("+ {side}"))
                    .small()
                    .color(theme.mute),
            );
        }
    }
    if keep {
        state.removing = None;
    }
    if let Some(target) = ask {
        state.removing = Some(target);
    }
    if let Some(target) = remove_now {
        let _ = state.remove_target(host.import, &target);
    }
}

/// Interface skins: the existing panel, on a screen a browse tile or a step asked for.
fn skins_page(ui: &mut egui::Ui, host: &mut Host<'_>) {
    page_header(ui, Page::Skins);
    egui::ScrollArea::vertical()
        .id_salt("assets-skins")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            crate::uiskin::skins_panel(
                ui,
                host.skins,
                host.install.as_deref(),
                host.mod_dir.as_deref(),
            );
        });
}

/// Packs: one `.ofpak` browsed and edited (`super::pack`).
fn packs_page(ui: &mut egui::Ui, state: &mut AssetsState, media: &mut MediaState) {
    page_header(ui, Page::Packs);
    egui::ScrollArea::vertical()
        .id_salt("assets-packs")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            super::pack::packs_panel(ui, &mut state.pack, media);
        });
}

/// Interface layouts: the existing panel.
fn layouts_page(ui: &mut egui::Ui, host: &mut Host<'_>) {
    page_header(ui, Page::Layouts);
    egui::ScrollArea::vertical()
        .id_salt("assets-layouts")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            crate::uilayout::layout_panel(
                ui,
                host.layouts,
                host.install.as_deref(),
                host.mod_dir.as_deref(),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_is_cut_with_an_ellipsis() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("a very long asset name", 8), "a very…");
        assert_eq!(truncate("", 4), "");
    }

    /// A tile is tall enough for the two rows under its picture, in the editor's own fonts, and
    /// each row has the room the next one starts after.
    #[test]
    fn a_tiles_height_holds_its_picture_and_both_text_rows() {
        let context = egui::Context::default();
        style::apply(&context);
        let mut rows = (0.0_f32, 0.0_f32);
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            let height = |size: f32| {
                ui.painter()
                    .layout_no_wrap(
                        "Ägy · 0 B".to_string(),
                        egui::FontId::proportional(size),
                        style::theme(ui.ctx()).text,
                    )
                    .size()
                    .y
            };
            rows = (height(style::BODY), height(style::SMALL));
        });
        output.textures_delta.clear();
        let (name, line) = rows;
        println!("rows: name {name}, line {line}, tile {TILE_HEIGHT}");
        assert!(name > 0.0 && line > 0.0);
        assert!(name <= TILE_NAME_ROW, "name row {name}");
        assert!(line <= TILE_LINE_ROW, "line row {line}");
        let foot = style::SPACE_2 + TILE_PICTURE + TILE_TEXT_GAP + TILE_NAME_ROW + line;
        // The border is at most 1.5 points: the text ends clear of it.
        assert!(foot + 2.0 <= TILE_HEIGHT, "{foot} in {TILE_HEIGHT}");
    }

    #[test]
    fn a_note_takes_its_own_strip_under_the_page() {
        let centre = egui::Rect::from_min_max(egui::pos2(0.0, 40.0), egui::pos2(600.0, 640.0));
        let (page, note) = split_note(centre, true);
        assert_eq!(page.max.y, note.min.y);
        assert_eq!(note.height(), NOTE_STRIP);
        assert_eq!(note.max.y, centre.max.y);
        assert_eq!(split_note(centre, false).0, centre);
    }

    /// The section draws on every page, with and without a project, without panicking.
    #[test]
    fn the_section_draws_its_pages() {
        let context = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 860.0),
            )),
            ..egui::RawInput::default()
        };
        let mut state = AssetsState::new();
        let mut import = crate::import::view::ImportState::default();
        let mut media = MediaState::default();
        let mut skins = SkinState::new();
        let mut layouts = LayoutState::new();
        let mut host = Host {
            import: &mut import,
            media: &mut media,
            skins: &mut skins,
            layouts: &mut layouts,
            install: None,
            mod_dir: None,
            doc: None,
        };
        for page in Page::ALL {
            state.open_page(page);
            let mut output = context.run_ui(input(), |ui| show(ui, &mut state, &mut host));
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty(), "{page:?} draws");
        }
    }
}
