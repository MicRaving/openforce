// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory window with the quest book page rendered offscreen from the install at
//! 1024x768 (M-A L5 questbook).
//!
//! The book is staged from the real quest table (chunk 2061) and its English texts. Needs the
//! install (`SPELLFORCE_INSTALL`) and the unpacked art (`SPELLFORCE_CORPUS`); every test
//! **skips** when either is absent. `SF_UI_OUT` names the directory the PNG goes to.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::{Rect, Surface};
use sf_ui::questbook::{self, Page, QuestEntry, QuestTexts, QuestWindow, QuestbookData, Tab};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT, CANVAS_WIDTH};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A staged book: (quest, state, solved counter), in the order they entered the book.
const BOOK: [(u32, u8, u16); 9] = [
    (12, 4, 1),
    (14, 3, 0),
    (15, 4, 1),
    (16, 3, 0),
    (18, 3, 0),
    (23, 3, 0),
    (1, 3, 0),
    (24, 4, 1),
    (25, 4, 1),
];

fn staged(db: &Database, strings: &UiStrings) -> QuestbookData {
    let table = db.table(2061).unwrap();
    let mut entries = Vec::new();
    for (order, (quest, state, solved)) in BOOK.iter().enumerate() {
        let row = table
            .iter()
            .find(|r| r.u32("QuestID") == Some(*quest))
            .unwrap();
        let text = |field: &str| {
            row.u16(field)
                .and_then(|t| db.text(t, LANGUAGE_ENGLISH))
                .unwrap_or_default()
        };
        entries.push(QuestEntry {
            id: *quest,
            parent: row.u32("ParentQuestID").unwrap(),
            main: row.u8("bMainQuestFlag").unwrap() != 0,
            title: text("TitleStringID"),
            text: text("DetailStringID"),
            state: *state,
            solved: *solved,
            order: u32::try_from(order).unwrap(),
            sort: row.u32("SortOrder").unwrap(),
        });
    }
    QuestbookData::new(entries, QuestTexts::from_strings(strings))
}

#[test]
fn the_quest_page_is_drawn_over_the_inventory_window() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
    let mut window = QuestWindow::build(&mut loader).unwrap();
    let data = staged(&db, &strings);

    // The words come from the install.
    assert_eq!(data.texts.main_heading, "Main Quests");
    assert_eq!(data.texts.tab_solved, "Solved Quests");

    window.set_page(Page::Questbook);
    // Click the first quest row of the centre list as the pointer would: the heading is row 0,
    // its empty line row 1 (0x009C7BD0, UI-01-380) and the first main quest row 2.
    let line = i32::from(fonts.get(6).unwrap().table().line_height());
    let (x, y) = (
        questbook::WINDOW_POS.0 + 360,
        questbook::WINDOW_POS.1 + 64 + 2 * line + 2,
    );
    window.click(x, y, &data, &fonts);
    assert!(window.chosen().is_some(), "a click on a quest row picks it");

    let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    canvas.fill([30, 44, 36, 255]);
    {
        let mut paint = sf_ui::Paint::canvas(&mut canvas, &fonts);
        window.draw_frame(&mut paint);
        window.draw_page(&mut paint, &data);
    }
    // The frame covers the window's rectangle: most of its pixels are art, none lie outside.
    let backdrop = [30, 44, 36, 255];
    let painted = |x0: u32, y0: u32, w: u32, h: u32| {
        (y0..y0 + h)
            .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
            .filter(|&(x, y)| canvas.pixel(x, y).unwrap() != backdrop)
            .count()
    };
    let (wx, wy) = (
        u32::try_from(questbook::WINDOW_POS.0).unwrap(),
        u32::try_from(questbook::WINDOW_POS.1).unwrap(),
    );
    assert!(
        painted(wx, wy, 972, 434) > 972 * 434 / 2,
        "the window frame is drawn"
    );
    assert_eq!(painted(0, 0, wx, 768), 0, "nothing left of the window");
    assert_eq!(
        painted(wx + 972, 0, 1024 - wx - 972, 768),
        0,
        "nothing right of it"
    );
    let path = out_dir().join("questbook.png");
    sf_render::write_png(&path, &canvas.into_frame()).unwrap();
    eprintln!("wrote {}", path.display());

    // The solved tab lists only quests that were solved once, and clears the choice.
    window.set_tab(Tab::Solved);
    assert_eq!(window.chosen(), None);
    let (main, side) = data.top_level(Tab::Solved);
    assert_eq!(
        main.iter()
            .chain(side.iter())
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![12, 24]
    );
    let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    canvas.fill([30, 44, 36, 255]);
    {
        let mut paint = sf_ui::Paint::canvas(&mut canvas, &fonts);
        window.draw_frame(&mut paint);
        window.draw_page(&mut paint, &data);
    }
    let _ = Rect::new(0, 0, 1, 1);
    sf_render::write_png(
        &out_dir().join("questbook_solved.png"),
        &canvas.into_frame(),
    )
    .unwrap();
}
