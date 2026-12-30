// SPDX-License-Identifier: GPL-3.0-or-later
//! A drop-down list: the engine's combo box (`CMnuCombobox`, constructed by the lobby's Init
//! `0x00981070`), in the original's art.
//!
//! The closed box is the border picture (`ui_oth_dropdown_menu_border*`, 29 px high), the arrow
//! (`ui_btn_dropdown_arrow_down_*`, 24 x 23 at `(w - 27, 3)`) and the selected entry's text 8 px
//! in from the left. A box lower than 29 px (the compact 6..=8-seat stage rows, UI-01-328) fits
//! its border picture to its height, centres the arrow (scaling it down when the box is lower
//! than the arrow picture) and centres the text, which is never scaled; the opened list keeps
//! its 29-px entries. A click opens the list: one box per entry, stacked **below** the closed box,
//! each as high as the box itself (the options window's rule, `UI-01-59`); a click on an entry
//! picks it and closes the list, a click anywhere else closes it. A disabled box draws the
//! disabled arrow and dim text and takes no click.
//!
//! The module keeps the choice ([`ComboBox`]) and lays the closed box and the open list out as
//! ordinary [`Widget`]s of the host screen, so the screen's pointer handling, hit test and
//! drawing stay the only ones: the host rebuilds its screen after each action and pushes
//! [`ComboBox::push_list`] **last**, so the list draws over the rest and wins the hit test.
//!
//! OURS (draft): the list's look. The original's list is a list box of the same border picture
//! per entry; its exact rows are not read.

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::{AssetLoader, Texture};
use crate::skin::Skin;
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Widget};

/// The height of the box and of each list entry.
pub const ENTRY_H: u32 = 29;
/// The arrow's rectangle inside a standard 29-px box of width `w`:
/// `(w - ARROW_FROM_RIGHT, ARROW_Y, 24, 23)`; lower boxes centre it instead.
pub const ARROW_FROM_RIGHT: i32 = 27;
pub const ARROW_Y: i32 = 3;
const ARROW_SIZE: (u32, u32) = (24, 23);
/// How far in from the box's left the text starts.
pub const TEXT_X: i32 = 8;
/// What the text of a box does not have: the text runs up to the arrow's left edge
/// (`w - ARROW_FROM_RIGHT`), so it has `w - 8 - 27`.
pub const TEXT_RESERVE: u32 = 35;
/// The label rectangle is one line of the label face (16 px) centred in the box.
const TEXT_H: u32 = 16;

/// The ink of the selected entry shown in the closed box.
pub const VALUE_INK: [u8; 3] = [255, 255, 255];
/// The ink of a box that cannot be used.
pub const DISABLED_INK: [u8; 3] = [110, 100, 80];
/// The ink of the list's entries, and of the picked entry.
pub const ENTRY_INK: [u8; 3] = [215, 215, 215];
pub const PICKED_INK: [u8; 3] = [232, 186, 76];
/// What the list's entries are filled with under the border picture (whose middle is clear):
/// the dark of the closed box's interior.
pub const LIST_FILL: [u8; 3] = [16, 13, 10];

/// The arrow pictures and the invisible hit area every combo box shares.
#[derive(Clone, Debug)]
pub struct ComboArt {
    pub arrow: Skin,
    pub arrow_pressed: Skin,
    pub arrow_disabled: Skin,
    /// A button that draws nothing: the box's and the entries' hit areas.
    pub hit: Arc<ButtonSkins>,
    /// A 1 x 1 texture of [`LIST_FILL`]: the opaque backing of a list entry, so the screen under
    /// an open list does not show through.
    pub fill: Option<Arc<Texture>>,
}

impl ComboArt {
    /// The engine's arrow set (`ui_btn_dropdown_arrow_down_{default,pressed,disabled}`).
    pub fn load(loader: &mut AssetLoader) -> R<Self> {
        Ok(Self {
            arrow: Skin::load(loader, "ui_btn_dropdown_arrow_down_default")?,
            arrow_pressed: Skin::load(loader, "ui_btn_dropdown_arrow_down_pressed")?,
            arrow_disabled: Skin::load(loader, "ui_btn_dropdown_arrow_down_disabled")?,
            hit: Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            }),
            fill: fill_texture(),
        })
    }
}

fn fill_texture() -> Option<Arc<Texture>> {
    let [r, g, b] = LIST_FILL;
    Texture::from_rgba(1, 1, vec![r, g, b, 255]).map(Arc::new)
}

/// Where the host gets the next button tag from.
pub type Tags<'a> = &'a mut dyn FnMut() -> u32;

/// One combo box: its place, its entries, the chosen one and whether the list is open.
#[derive(Clone, Debug)]
pub struct ComboBox {
    rect: Rect,
    items: Vec<String>,
    selected: usize,
    open: bool,
    enabled: bool,
    /// Entries drawn grey that cannot be picked (by index; a missing one can).
    greyed: Vec<bool>,
    /// The border picture is stretched to the box's width instead of drawn at its own.
    fitted: bool,
}

impl ComboBox {
    /// A box at `rect` (the engine's `(x, y, w, 29)`) over `items`, `selected` clamped.
    pub fn new(rect: Rect, items: Vec<String>, selected: usize) -> Self {
        let selected = selected.min(items.len().saturating_sub(1));
        Self {
            rect,
            items,
            selected,
            open: false,
            enabled: true,
            greyed: Vec::new(),
            fitted: false,
        }
    }

    /// A box narrower or wider than its border picture: the picture is stretched to the box.
    pub fn fitted(mut self) -> Self {
        self.fitted = true;
        self
    }

    /// Grey the entries `n` where `greyed[n]`: shown, not pickable.
    pub fn greyed(mut self, greyed: Vec<bool>) -> Self {
        self.greyed = greyed;
        self
    }

    /// Whether entry `n` can be picked.
    pub fn pickable(&self, n: usize) -> bool {
        n < self.items.len() && !self.greyed.get(n).copied().unwrap_or(false)
    }

    fn border_widget<A>(
        &self,
        name: String,
        rect: Rect,
        border: &Skin,
        stretch: bool,
    ) -> Widget<A> {
        let image = Image {
            name,
            rect,
            skin: border.clone(),
        };
        if stretch {
            Widget::Stretched(image)
        } else {
            Widget::Image(image)
        }
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The chosen entry's text (empty for a box without entries).
    pub fn selected_text(&self) -> &str {
        self.items.get(self.selected).map_or("", String::as_str)
    }

    /// Choose an entry (clamped); the list stays as it was.
    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
    }

    /// Replace the entries; the choice stays when it still exists, else it is the first.
    pub fn set_items(&mut self, items: Vec<String>) {
        self.items = items;
        if self.selected >= self.items.len() {
            self.selected = 0;
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open the list (only an enabled box with entries opens).
    pub fn open(&mut self) {
        self.open = self.enabled && !self.items.is_empty();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Pick entry `index`: it becomes the choice and the list closes. `false` for no such entry.
    pub fn pick(&mut self, index: usize) -> bool {
        self.open = false;
        if index < self.items.len() {
            self.selected = index;
            true
        } else {
            false
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// A disabled box cannot be opened (and closes if it was).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.open = false;
        }
    }

    /// The room the text of the closed box and of an entry has.
    pub fn text_width(&self) -> u32 {
        self.rect.w.saturating_sub(TEXT_RESERVE)
    }

    /// Whether the list opens upward: it would run off the canvas's bottom edge below the box.
    fn opens_up(&self) -> bool {
        let below = i64::from(self.rect.y)
            + i64::from(self.rect.h)
            + i64::from(ENTRY_H) * i64::try_from(self.items.len()).unwrap_or(0);
        below > i64::from(CANVAS_HEIGHT)
    }

    /// The rectangle of entry `n` of the open list: below the box, one box high each, in order;
    /// above it when there is no room below.
    pub fn entry_rect(&self, n: usize) -> Rect {
        let n = i32::try_from(n).unwrap_or(0);
        let count = i32::try_from(self.items.len()).unwrap_or(0);
        let h = ENTRY_H as i32;
        let y = if self.opens_up() {
            self.rect.y - h * (count - n)
        } else {
            self.rect.y + self.rect.h as i32 + h * n
        };
        Rect::new(self.rect.x, y, self.rect.w, ENTRY_H)
    }

    /// The closed box: the border, the arrow, the chosen text and (when enabled) the hit area
    /// that yields `on_click`. `name` names the widgets (`img<name>`, `arrow<name>`, `lb<name>`,
    /// `<name>`); `font` is the label face.
    #[allow(clippy::too_many_arguments)]
    pub fn push_box<A: Copy>(
        &self,
        w: &mut Vec<Widget<A>>,
        art: &ComboArt,
        border: &Skin,
        name: &str,
        font: u8,
        on_click: A,
        tag: u32,
    ) {
        let at = (self.rect.x, self.rect.y);
        // A box lower than the standard 29 px (the compact stage rows) fits its border picture
        // to the box instead of drawing the picture at its own height over the row below.
        let stretch = self.fitted || self.rect.h != ENTRY_H;
        w.push(self.border_widget(
            format!("img{name}"),
            Rect::new(at.0, at.1, self.rect.w, self.rect.h),
            border,
            stretch,
        ));
        let arrow = if !self.enabled {
            &art.arrow_disabled
        } else if self.open {
            &art.arrow_pressed
        } else {
            &art.arrow
        };
        let arrow_x = at.0 + self.rect.w as i32 - ARROW_FROM_RIGHT;
        if self.rect.h >= ARROW_SIZE.1 {
            // Centred vertically: (29 - 23) / 2 = 3, the standard box's offset.
            let offset = if self.rect.h == ENTRY_H {
                ARROW_Y
            } else {
                (self.rect.h as i32 - ARROW_SIZE.1 as i32) / 2
            };
            w.push(Widget::Image(Image {
                name: format!("arrow{name}"),
                rect: Rect::new(arrow_x, at.1 + offset, ARROW_SIZE.0, ARROW_SIZE.1),
                skin: arrow.clone(),
            }));
        } else {
            // A box lower than the arrow picture: fit the arrow into the box's height.
            w.push(Widget::Stretched(Image {
                name: format!("arrow{name}"),
                rect: Rect::new(arrow_x, at.1, ARROW_SIZE.0, self.rect.h),
                skin: arrow.clone(),
            }));
        }
        w.push(Widget::Label(Label {
            name: format!("lb{name}"),
            rect: Rect::new(
                at.0 + TEXT_X,
                // Centred: for 29 px the old offset 7; 26 -> 5, 22 -> 3.
                at.1 + self.rect.h.saturating_sub(TEXT_H).div_ceil(2) as i32,
                self.text_width(),
                TEXT_H,
            ),
            text: self.selected_text().to_string(),
            font,
            align: Align::Left,
            colour: if self.enabled {
                VALUE_INK
            } else {
                DISABLED_INK
            },
        }));
        if self.enabled {
            w.push(Widget::Button(Button {
                name: name.to_string(),
                rect: self.rect,
                skins: Arc::clone(&art.hit),
                caption: String::new(),
                font,
                colour: VALUE_INK,
                action: on_click,
                tag,
                enabled: true,
                hint: None,
            }));
        }
    }

    /// The open list, to be pushed **after** every other widget of the screen: a click-catcher
    /// over the whole canvas that yields `on_close`, then one box per entry (the chosen entry's
    /// text in gold) with a hit area that yields `on_pick(index)`. Nothing when the list is
    /// closed.
    #[allow(clippy::too_many_arguments)]
    pub fn push_list<A: Copy>(
        &self,
        w: &mut Vec<Widget<A>>,
        art: &ComboArt,
        border: &Skin,
        name: &str,
        font: u8,
        on_close: A,
        on_pick: impl Fn(usize) -> A,
        tags: Tags<'_>,
    ) {
        if !self.open {
            return;
        }
        w.push(Widget::Button(Button {
            name: format!("{name}Away"),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skins: Arc::clone(&art.hit),
            caption: String::new(),
            font,
            colour: VALUE_INK,
            action: on_close,
            tag: tags(),
            enabled: true,
            hint: None,
        }));
        for (n, text) in self.items.iter().enumerate() {
            let r = self.entry_rect(n);
            if let Some(fill) = &art.fill {
                w.push(Widget::Image(Image {
                    name: format!("fill{name}Item{n}"),
                    rect: r,
                    skin: Skin::from_texture("combo_fill", Arc::clone(fill), r.w, r.h),
                }));
            }
            w.push(self.border_widget(format!("img{name}Item{n}"), r, border, self.fitted));
            w.push(Widget::Label(Label {
                name: format!("lb{name}Item{n}"),
                rect: Rect::new(
                    r.x + TEXT_X,
                    r.y + (ENTRY_H.saturating_sub(TEXT_H) / 2) as i32 + 1,
                    self.text_width(),
                    TEXT_H,
                ),
                text: text.clone(),
                font,
                align: Align::Left,
                colour: if !self.pickable(n) {
                    DISABLED_INK
                } else if n == self.selected {
                    PICKED_INK
                } else {
                    ENTRY_INK
                },
            }));
            if !self.pickable(n) {
                continue;
            }
            w.push(Widget::Button(Button {
                name: format!("{name}Item{n}"),
                rect: r,
                skins: Arc::clone(&art.hit),
                caption: String::new(),
                font,
                colour: VALUE_INK,
                action: on_pick(n),
                tag: tags(),
                enabled: true,
                hint: None,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::Screen;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum A {
        Toggle,
        Close,
        Pick(usize),
    }

    fn art() -> ComboArt {
        ComboArt {
            arrow: Skin::default(),
            arrow_pressed: Skin::default(),
            arrow_disabled: Skin::default(),
            hit: Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            }),
            fill: None,
        }
    }

    fn items() -> Vec<String> {
        ["Less", "Normal", "More"].map(String::from).to_vec()
    }

    fn screen(combo: &ComboBox) -> Screen<A> {
        let mut w = Vec::new();
        let (art, border) = (art(), Skin::default());
        let mut next = 0;
        combo.push_box(&mut w, &art, &border, "cb", 6, A::Toggle, 0);
        combo.push_list(
            &mut w,
            &art,
            &border,
            "cb",
            6,
            A::Close,
            A::Pick,
            &mut || {
                next += 1;
                next
            },
        );
        let mut s = Screen::new("t");
        for widget in w {
            s.push(widget);
        }
        s
    }

    #[test]
    fn a_box_selects_and_clamps() {
        let mut c = ComboBox::new(Rect::new(90, 601, 149, 29), items(), 9);
        assert_eq!(c.selected(), 2);
        assert_eq!(c.selected_text(), "More");
        c.select(0);
        assert_eq!(c.selected_text(), "Less");
        assert!(!c.pick(7));
        assert!(c.pick(1));
        assert_eq!(c.selected_text(), "Normal");
    }

    #[test]
    fn the_list_opens_below_with_one_box_per_entry() {
        let mut c = ComboBox::new(Rect::new(90, 300, 149, 29), items(), 1);
        c.open();
        assert!(c.is_open());
        assert_eq!(c.entry_rect(0), Rect::new(90, 329, 149, 29));
        assert_eq!(c.entry_rect(2), Rect::new(90, 387, 149, 29));
    }

    #[test]
    fn a_list_without_room_below_opens_upward() {
        let c = ComboBox::new(Rect::new(90, 740, 149, 29), items(), 0);
        // Three entries end above the box, in order, the last one touching it.
        assert_eq!(c.entry_rect(0).y, 740 - 3 * 29);
        assert_eq!(c.entry_rect(2).y, 740 - 29);
    }

    #[test]
    fn a_disabled_box_does_not_open_or_click() {
        let mut c = ComboBox::new(Rect::new(90, 239, 149, 29), items(), 0);
        c.set_enabled(false);
        c.open();
        assert!(!c.is_open());
        let mut s = screen(&c);
        assert_eq!(s.click(100, 250), None);
    }

    #[test]
    fn clicks_toggle_pick_and_close() {
        let mut c = ComboBox::new(Rect::new(90, 300, 149, 29), items(), 1);
        let mut s = screen(&c);
        // The closed box yields the toggle.
        assert_eq!(s.click(100, 310), Some(A::Toggle));
        c.open();
        let mut s = screen(&c);
        // An entry yields its pick; the box's own place is under the catcher now.
        assert_eq!(s.click(100, 340), Some(A::Pick(0)));
        assert_eq!(s.click(100, 396), Some(A::Pick(2)));
        assert_eq!(s.click(600, 60), Some(A::Close));
        assert_eq!(s.click(100, 310), Some(A::Close));
    }
}
