// SPDX-License-Identifier: GPL-3.0-or-later
//! Unit tests of the tree core on synthetic art (no install needed).

use std::sync::Arc;

use sf_render::hud::{Rect, Surface};

use super::verify::{compare, pointer_grid};
use super::*;
use crate::assets::Texture;
use crate::text::FontSet;
use crate::widget::{Button, ButtonState, Image, Label, Screen, Widget};

/// A skin showing a solid `w` x `h` block of `rgba`.
fn block(name: &str, w: u32, h: u32, rgba: [u8; 4]) -> Skin {
    let px: Vec<u8> = (0..w * h).flat_map(|_| rgba).collect();
    let tex = Texture::from_rgba(w, h, px).expect("texture");
    Skin::from_texture(name, Arc::new(tex), w, h)
}

fn skins(w: u32, h: u32, hover: bool) -> Arc<ButtonSkins> {
    Arc::new(ButtonSkins {
        normal: block("n", w, h, [200, 30, 30, 255]),
        hover: hover.then(|| block("h", w, h, [30, 200, 30, 255])),
        pressed: block("p", w, h, [30, 30, 200, 255]),
        disabled: block("d", w, h, [90, 90, 90, 255]),
    })
}

fn button(name: &str, rect: Rect, action: u32, hover: bool, enabled: bool) -> Widget<u32> {
    Widget::Button(Button {
        name: name.into(),
        rect,
        skins: skins(rect.w, rect.h, hover),
        caption: String::new(),
        font: 7,
        colour: [255; 3],
        action,
        tag: action,
        enabled,
        hint: (!enabled).then(|| format!("{name} is off")),
    })
}

/// A legacy screen with a backdrop, a veil, labels and overlapping buttons.
fn legacy() -> Screen<u32> {
    let mut s = Screen::new("Test");
    s.push(Widget::Image(Image {
        name: "Background".into(),
        rect: Rect::new(0, 0, 1024, 768),
        skin: block("bg", 64, 48, [10, 40, 70, 255]),
    }));
    s.push_veil(
        Image {
            name: "Shade".into(),
            rect: Rect::new(40, 30, 200, 100),
            skin: block("shade", 200, 100, [255, 255, 255, 255]),
        },
        128,
    );
    s.push(Widget::Label(Label {
        name: "Title".into(),
        rect: Rect::new(0, 10, 1024, 20),
        text: "Title".into(),
        font: 6,
        align: Align::Centre,
        colour: [255; 3],
    }));
    s.push(button("btA", Rect::new(100, 200, 120, 40), 1, false, true));
    s.push(button("btB", Rect::new(100, 260, 120, 40), 2, true, true));
    s.push(button("btC", Rect::new(100, 320, 120, 40), 3, false, false));
    // On top of btA's lower half.
    s.push(button("btD", Rect::new(150, 220, 120, 40), 4, true, true));
    s
}

fn whole<A: Copy>(tree: &Tree<A>) -> Surface {
    let mut s = Surface::new(1024, 768).unwrap();
    s.fill([0, 0, 0, 255]);
    tree.draw(&mut s, &FontSet::new());
    s
}

fn whole_legacy(screen: &Screen<u32>) -> Surface {
    let mut s = Surface::new(1024, 768).unwrap();
    s.fill([0, 0, 0, 255]);
    screen.draw(&mut s, &FontSet::new());
    s
}

#[test]
fn paths_name_every_node_and_are_unique() {
    let table = LayoutTable::new()
        .row("panel", Rect::new(100, 100, 300, 200))
        .row("panel.ok", Rect::new(10, 20, 50, 30));
    let mut t: Tree<u32> = Tree::with_layout("Win", table);
    let panel = t.add(t.root(), "panel", Kind::panel()).unwrap();
    let ok = t
        .add(
            panel,
            "ok",
            Kind::button(skins(50, 30, false), "OK", 7, [255; 3]),
        )
        .unwrap();
    assert_eq!(t.id("Win.panel.ok"), Some(ok));
    assert_eq!(
        t.id("panel.ok"),
        Some(ok),
        "the path below the root works too"
    );
    assert_eq!(t.local_path(ok), Some("panel.ok"));
    assert_eq!(
        t.find("panel.ok").unwrap().canvas_rect(),
        Rect::new(110, 120, 50, 30)
    );
    assert_eq!(
        t.add_at(panel, "ok", Rect::new(0, 0, 1, 1), Kind::panel()),
        Err(TreeError::Duplicate("Win.panel.ok".into()))
    );
    assert_eq!(
        t.add(panel, "cancel", Kind::panel()),
        Err(TreeError::NoRow("panel.cancel".into()))
    );
    assert_eq!(t.layout_table(), t.layout().clone(), "the rows read back");
}

#[test]
fn a_moved_panel_takes_its_subtree_along() {
    let mut t: Tree<u32> = Tree::new("Win");
    let panel = t
        .add_at(t.root(), "p", Rect::new(100, 100, 300, 200), Kind::panel())
        .unwrap();
    let b = t
        .add_at(
            panel,
            "b",
            Rect::new(10, 10, 40, 20),
            Kind::button(skins(40, 20, false), "", 7, [255; 3]),
        )
        .unwrap();
    t.set_action(b, Some(9));
    assert_eq!(t.hit(115, 115), Some(b));
    assert!(t.set_rect(panel, Rect::new(500, 300, 300, 200)));
    assert_eq!(t.hit(115, 115), None);
    assert_eq!(t.hit(515, 315), Some(b));
    assert_eq!(t.click(515, 315), Some(9));
}

#[test]
fn the_hit_route_keeps_the_screen_rules() {
    let s = legacy();
    let mut t = Tree::from_screen(&s);
    let id = |t: &Tree<u32>, p: &str| t.id(p).unwrap();
    // Half-open, topmost wins, negative misses.
    assert_eq!(t.hit(100, 200), Some(id(&t, "btA")));
    assert_eq!(t.hit(220, 205), None, "x = left + w is outside");
    assert_eq!(t.hit(160, 225), Some(id(&t, "btD")), "the later node wins");
    assert_eq!(t.hit(-1, 210), None);
    // A disabled button is hit and explains itself but never fires.
    t.pointer_move(110, 330);
    assert_eq!(t.hover_hint(), Some("btC is off"));
    assert_eq!(t.click(110, 330), None);
    // Press in one, release over another: nothing.
    t.pointer_down(110, 205);
    assert_eq!(t.button_state(id(&t, "btA")), ButtonState::Pressed);
    assert_eq!(t.pointer_up(110, 265), None);
    assert_eq!(t.click(110, 265), Some(2));
    // A hidden node and its subtree are neither hit nor drawn.
    let d = id(&t, "btD");
    t.set_hidden(d, true);
    assert_eq!(t.hit(160, 225), Some(id(&t, "btA")));
}

#[test]
fn a_clipping_panel_cuts_hits_and_pixels() {
    let mut t: Tree<u32> = Tree::new("Win");
    let list = t
        .add_at(
            t.root(),
            "list",
            Rect::new(100, 100, 100, 50),
            Kind::Panel { clip: true },
        )
        .unwrap();
    let row = t
        .add_at(
            list,
            "row",
            Rect::new(0, 30, 100, 40),
            Kind::Image(block("r", 100, 40, [255, 0, 0, 255])),
        )
        .unwrap();
    t.set_interactive(row, true);
    assert_eq!(t.hit(150, 140), Some(row));
    assert_eq!(t.hit(150, 160), None, "below the panel: clipped");
    let s = whole(&t);
    assert_eq!(s.pixel(150, 140), Some([255, 0, 0, 255]));
    assert_eq!(s.pixel(150, 160), Some([0, 0, 0, 255]));
}

#[test]
fn drag_and_drop_go_through_the_same_route() {
    let mut t: Tree<u32> = Tree::new("Inv");
    let img = |c| Kind::Image(block("s", 40, 40, c));
    let a = t
        .add_at(
            t.root(),
            "slot0",
            Rect::new(0, 0, 40, 40),
            img([1, 1, 1, 255]),
        )
        .unwrap();
    let b = t
        .add_at(
            t.root(),
            "slot1",
            Rect::new(50, 0, 40, 40),
            img([2, 2, 2, 255]),
        )
        .unwrap();
    for id in [a, b] {
        t.set_interactive(id, true);
        t.set_drag(id, true, true);
    }
    t.pointer_down(10, 10);
    t.pointer_move(60, 10);
    assert_eq!(t.drag(), Some((a, Some(b))));
    assert_eq!(t.release(60, 10), Release::Drop { from: a, onto: b });
    assert_eq!(t.drag(), None);
    // Released on itself: a plain click.
    t.pointer_down(10, 10);
    assert_eq!(t.release(10, 10), Release::Clicked(a));
}

#[test]
fn damage_comes_only_from_setters() {
    let fonts = FontSet::new();
    let scale = UiScale::filling(3840, 2160);
    let mut t = Tree::from_screen(&legacy());
    assert_eq!(
        t.take_damage(&fonts, scale),
        None,
        "a fresh tree is drawn whole"
    );
    assert_eq!(
        t.take_damage(&fonts, scale),
        Some(Vec::new()),
        "nothing changed"
    );
    // Hover over a button without a hover skin changes no pixel.
    t.pointer_move(110, 205);
    assert_eq!(t.take_damage(&fonts, scale), Some(Vec::new()));
    // With one, its area (the skin's span grown by the slack) is the damage. The picture is
    // 120 x 40, so the damage is that rect plus the 2-px caption slack on either side
    // (`Skin::from_texture` authors its quad in the mesh convention, `0 .. size`).
    t.pointer_move(110, 265);
    let d = t.take_damage(&fonts, scale).unwrap();
    assert_eq!(d, vec![Rect::new(98, 258, 124, 44)]);
    // Leaving it repaints it again.
    t.pointer_move(600, 600);
    assert_eq!(t.take_damage(&fonts, scale).unwrap().len(), 1);
    // A setter that changes nothing marks nothing.
    let title = t.id("Title").unwrap();
    assert!(!t.set_text(title, "Title"));
    assert!(!t.is_dirty());
    // Hiding gives the old area; most of the canvas is a whole repaint.
    let a = t.id("btA").unwrap();
    t.set_hidden(a, true);
    assert_eq!(
        t.take_damage(&fonts, scale).unwrap(),
        vec![Rect::new(98, 198, 124, 44)]
    );
    let bg = t.id("Background").unwrap();
    t.set_opacity(bg, 200);
    assert_eq!(t.take_damage(&fonts, scale), None);
    // A new scale re-measures and repaints whole.
    t.touch(title);
    assert_eq!(t.take_damage(&fonts, UiScale::IDENTITY), None);
}

#[test]
fn the_tree_draws_the_legacy_pixels_and_repaints_exactly() {
    let fonts = FontSet::new();
    let scale = UiScale::IDENTITY;
    let mut s = legacy();
    let mut t = Tree::from_screen(&s);
    let mut kept = whole(&t);
    assert_eq!(compare(&kept, &whole_legacy(&s)).unwrap().differing, 0);
    assert_eq!(t.take_damage(&fonts, scale), None);
    // The same pointer script on both; the tree repaints only its damage each step.
    let script: [(i32, i32, u8); 8] = [
        (110, 265, 0),
        (160, 225, 0),
        (160, 225, 1),
        (160, 225, 2),
        (110, 330, 0),
        (110, 265, 1),
        (600, 600, 0),
        (600, 600, 2),
    ];
    for (x, y, what) in script {
        match what {
            0 => {
                s.pointer_move(x, y);
                t.pointer_move(x, y);
            }
            1 => {
                s.pointer_down(x, y);
                t.pointer_down(x, y);
            }
            _ => assert_eq!(s.pointer_up(x, y), t.pointer_up(x, y)),
        }
        match t.take_damage(&fonts, scale) {
            Some(rects) => {
                t.repaint(&mut kept, &fonts, scale, &rects, [0, 0, 0, 255]);
            }
            None => kept = whole(&t),
        }
        let diff = compare(&kept, &whole_legacy(&s)).unwrap();
        assert_eq!(diff.differing, 0, "step ({x}, {y}, {what}): {diff:?}");
    }
}

#[test]
fn sync_follows_a_rebuilt_screen_through_setters() {
    let fonts = FontSet::new();
    let scale = UiScale::IDENTITY;
    let mut s = legacy();
    let mut t = Tree::from_screen(&s);
    let _ = t.take_damage(&fonts, scale);
    let mut kept = whole(&t);
    // A rebuild that relabels one caption and adds a label: two small rectangles.
    assert!(s.set_label_text("Title", "Other"));
    s.push(Widget::Label(Label {
        name: "Extra".into(),
        rect: Rect::new(600, 600, 40, 12),
        text: "x".into(),
        font: 6,
        align: Align::Left,
        colour: [255; 3],
    }));
    t.sync_from_screen(&s);
    let rects = t.take_damage(&fonts, scale).expect("partial");
    assert_eq!(rects.len(), 2, "{rects:?}");
    t.repaint(&mut kept, &fonts, scale, &rects, [0, 0, 0, 255]);
    assert_eq!(compare(&kept, &whole_legacy(&s)).unwrap().differing, 0);
    // Syncing the same screen again changes nothing.
    t.sync_from_screen(&s);
    assert_eq!(t.take_damage(&fonts, scale), Some(Vec::new()));
}

#[test]
fn a_rebuild_keeps_the_pressed_button_until_its_release() {
    let fonts = FontSet::new();
    let scale = UiScale::IDENTITY;
    let mut s = legacy();
    let mut t = Tree::from_screen(&s);
    let _ = t.take_damage(&fonts, scale);
    // Press a button on the tree; a rebuild of the same screen (a changed label elsewhere, as a
    // lobby update does) must keep the press so the release still fires its action.
    let (rect, action) = s
        .widgets()
        .iter()
        .find_map(|w| match w {
            Widget::Button(b) if b.enabled && b.action != 0 => Some((b.rect, b.action)),
            _ => None,
        })
        .expect("a button");
    let (x, y) = (rect.x + 2, rect.y + 2);
    t.pointer_move(x, y);
    t.pointer_down(x, y);
    assert!(t.pressed().is_some(), "the button is pressed");
    assert!(s.set_label_text("Title", "Other"));
    t.sync_from_screen_keeping_pressed(&s);
    assert!(t.pressed().is_some(), "the rebuild kept the press");
    assert_eq!(t.pointer_up(x, y), Some(action));
}

#[test]
fn every_pixel_hits_what_the_legacy_screen_hits() {
    let s = legacy();
    let t = Tree::from_screen(&s);
    let name_of = |i: usize| {
        s.widgets()
            .get(i)
            .map(|w| crate::widget::widget_name(w).to_string())
    };
    let report = pointer_grid(
        1024,
        768,
        1,
        |x, y| s.hit_test(x, y).and_then(name_of),
        |x, y| {
            t.hit(x, y)
                .and_then(|id| t.local_path(id))
                .map(str::to_string)
        },
    );
    assert_eq!(report.checked, 1024 * 768);
    assert_eq!(report.mismatches, 0, "{:?}", report.examples);
}

#[test]
fn a_mod_layout_moves_nodes_by_path() {
    let mut t: Tree<u32> = Tree::new("UiStatistics");
    let panel = t
        .add_at(
            t.root(),
            "grid",
            Rect::new(100, 100, 300, 200),
            Kind::panel(),
        )
        .unwrap();
    let cell = t
        .add_at(
            panel,
            "cell",
            Rect::new(10, 10, 40, 20),
            Kind::text("1", 6, Align::Left, [255; 3]),
        )
        .unwrap();
    let layout = crate::mod_layout::ModLayout::parse(
        br#"{"controls":{"grid":{"x":200},"grid.cell":{"w":80},"nowhere":{"x":1}}}"#,
    )
    .unwrap();
    let report = layout.apply_tree(&mut t, |_| None, &[]);
    assert_eq!(report.moved, ["grid", "grid.cell"]);
    assert_eq!(report.unknown, ["nowhere"]);
    assert_eq!(
        t.node(cell).unwrap().canvas_rect(),
        Rect::new(210, 110, 80, 20)
    );
}
