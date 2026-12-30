// SPDX-License-Identifier: GPL-3.0-or-later
//! The widget tree of a screen, its pointer handling and its drawing.
//!
//! A [`Screen`] is a flat, ordered list of widgets laid out on the 1024x768 canvas
//! (`UI-01-02`); later widgets draw on top of earlier ones and win the hit test (the
//! container's `AddControl` order, `UI-01-04`). Three widget kinds are enough for the menus:
//!
//! * [`Widget::Image`] - a skin at a position, non-interactive;
//! * [`Widget::Label`] - a caption in one of the engine's fonts;
//! * [`Widget::Button`] - four skins (normal / hover / pressed / disabled), a caption and an
//!   action of the screen's own action type `A`.
//!
//! # Button behaviour (`UI-01-06`)
//!
//! The menu buttons pass **no** separate focused skin, so a button's hover state falls back to
//! its normal skin ([`ButtonSkins::hover`] is optional). A button is *pressed* while the
//! pointer is down inside it, a click fires on pointer-up inside the **same** button, and a
//! disabled button draws its disabled skin and never fires.
//!
//! The pointer is in canvas coordinates; [`crate::Viewport`] maps a window position to the
//! canvas.

use std::sync::Arc;

use sf_render::hud::{Rect, Surface};

use crate::skin::{Skin, UiScale};
use crate::text::FontSet;

/// How a caption sits in its rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    /// The text ends at the rectangle's right edge.
    Right,
}

/// A picture.
#[derive(Clone, Debug)]
pub struct Image {
    pub name: String,
    pub rect: Rect,
    pub skin: Skin,
}

/// A caption.
#[derive(Clone, Debug)]
pub struct Label {
    pub name: String,
    pub rect: Rect,
    pub text: String,
    /// The engine's font index (`UI-01-05`).
    pub font: u8,
    pub align: Align,
    pub colour: [u8; 3],
}

/// A plain colour filling a rectangle (ours): the opaque ground under a panel's art, or an
/// element's own colour when it names no picture.
#[derive(Clone, Debug)]
pub struct Fill {
    pub name: String,
    pub rect: Rect,
    pub colour: [u8; 4],
}

/// The skins of one button kind. Cheap to share between buttons.
#[derive(Clone, Debug)]
pub struct ButtonSkins {
    pub normal: Skin,
    pub hover: Option<Skin>,
    pub pressed: Skin,
    pub disabled: Skin,
}

/// What a button looks like right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonState {
    Normal,
    Hover,
    Pressed,
    Disabled,
}

/// A clickable control that yields `action` when clicked.
#[derive(Clone, Debug)]
pub struct Button<A> {
    pub name: String,
    pub rect: Rect,
    pub skins: Arc<ButtonSkins>,
    pub caption: String,
    pub font: u8,
    pub colour: [u8; 3],
    pub action: A,
    /// The engine's tag (`UI-01-04`): the modal result the button stores.
    pub tag: u32,
    pub enabled: bool,
    /// Why the button is disabled, shown as a tooltip.
    pub hint: Option<String>,
}

/// One widget of a screen.
#[derive(Clone, Debug)]
pub enum Widget<A> {
    Image(Image),
    /// A picture **stretched to its rectangle** (`Skin::draw_into`) instead of drawn at the
    /// mesh's own size (ours): a 9-slice whose caller wants it taller or wider than the mesh
    /// (the pre-game first-start window, UI-01-84).
    Stretched(Image),
    /// A picture drawn as a **nine-slice** into its rectangle (ours, `mod_ui`): the corners keep
    /// their size, the edges stretch along one axis only and the middle both. The number is the
    /// corner inset in the skin's own pixels.
    Nine(Image, u16),
    /// A plain colour in a rectangle (ours): the ground under a panel's art, a card's opaque
    /// backing.
    Fill(Fill),
    Label(Label),
    Button(Button<A>),
}

/// What a draw call painted, for tests and diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawReport {
    /// Skin texels written to the surface.
    pub skin_texels: u64,
    /// Glyph texels written to the surface.
    pub glyph_texels: u64,
    /// Captions whose font index had no loaded face (nothing was drawn for them).
    pub missing_faces: Vec<u8>,
}

/// A screen: widgets plus the pointer state that drives the button skins.
#[derive(Clone, Debug)]
pub struct Screen<A> {
    name: String,
    widgets: Vec<Widget<A>>,
    hover: Option<usize>,
    pressed: Option<usize>,
    /// Images drawn translucent: `(widget index, opacity 0..=255)`.
    veils: Vec<(usize, u8)>,
    /// Widgets not drawn and not hit (a panel the engine hides while another one shows).
    hidden: Vec<usize>,
}

/// A widget's name (`<>name` in the engine's Init).
pub(crate) fn widget_name<A>(widget: &Widget<A>) -> &str {
    match widget {
        Widget::Image(i) | Widget::Stretched(i) | Widget::Nine(i, _) => &i.name,
        Widget::Fill(f) => &f.name,
        Widget::Label(l) => &l.name,
        Widget::Button(b) => &b.name,
    }
}

impl<A: Copy> Screen<A> {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            widgets: Vec::new(),
            hover: None,
            pressed: None,
            veils: Vec::new(),
            hidden: Vec::new(),
        }
    }

    /// Hide (or show again) every widget whose name satisfies `which`: a hidden widget is
    /// neither drawn nor hit. The engine's panel switchers (`0x00A08A50`) show one panel of a
    /// screen at a time.
    pub fn set_hidden_where(&mut self, which: impl Fn(&str) -> bool, hidden: bool) {
        for (index, widget) in self.widgets.iter().enumerate() {
            if !which(widget_name(widget)) {
                continue;
            }
            let at = self.hidden.iter().position(|i| *i == index);
            match (hidden, at) {
                (true, None) => self.hidden.push(index),
                (false, Some(at)) => {
                    self.hidden.swap_remove(at);
                }
                _ => {}
            }
        }
        if self.hover.is_some_and(|i| self.hidden.contains(&i)) {
            self.hover = None;
        }
        if self.pressed.is_some_and(|i| self.hidden.contains(&i)) {
            self.pressed = None;
        }
    }

    /// Whether the widget at `index` is hidden (the widget tree's adapter, `tree::screen`).
    pub(crate) fn hidden_at(&self, index: usize) -> bool {
        self.hidden.contains(&index)
    }

    /// The opacity the widget at `index` is drawn with (255 unless it is a veil).
    pub(crate) fn veil_of(&self, index: usize) -> u8 {
        self.veils
            .iter()
            .find(|(i, _)| *i == index)
            .map_or(255, |(_, o)| *o)
    }

    /// Whether the widget called `name` is hidden.
    pub fn is_hidden(&self, name: &str) -> bool {
        self.widgets
            .iter()
            .enumerate()
            .any(|(i, w)| widget_name(w) == name && self.hidden.contains(&i))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Add a widget on top of the existing ones.
    pub fn push(&mut self, widget: Widget<A>) {
        self.widgets.push(widget);
    }

    /// Add an image drawn at `opacity` (0..=255): the alpha pass of a panel (`UI-01-20`).
    pub fn push_veil(&mut self, image: Image, opacity: u8) {
        self.veils.push((self.widgets.len(), opacity));
        self.widgets.push(Widget::Image(image));
    }

    /// Add a picture **stretched to its rectangle** (`Widget::Stretched`).
    pub fn push_stretched(&mut self, image: Image) {
        self.widgets.push(Widget::Stretched(image));
    }

    /// Add a picture drawn as a nine-slice with this corner inset (`Widget::Nine`).
    pub fn push_nine(&mut self, image: Image, inset: u16) {
        self.widgets.push(Widget::Nine(image, inset));
    }

    /// Add a plain colour in a rectangle (`Widget::Fill`).
    pub fn push_fill(&mut self, fill: Fill) {
        self.widgets.push(Widget::Fill(fill));
    }

    /// Add a stretched picture drawn at `opacity` (0..=255): the alpha pass of a stretched
    /// panel.
    pub fn push_stretched_veil(&mut self, image: Image, opacity: u8) {
        self.veils.push((self.widgets.len(), opacity));
        self.widgets.push(Widget::Stretched(image));
    }

    pub fn widgets(&self) -> &[Widget<A>] {
        &self.widgets
    }

    /// The buttons in draw order.
    pub fn buttons(&self) -> impl Iterator<Item = &Button<A>> {
        self.widgets.iter().filter_map(|w| match w {
            Widget::Button(b) => Some(b),
            _ => None,
        })
    }

    /// The button carrying `tag`.
    pub fn button_by_tag(&self, tag: u32) -> Option<&Button<A>> {
        self.buttons().find(|b| b.tag == tag)
    }

    /// Enable or disable every button whose action satisfies `which`.
    pub fn set_enabled_where(&mut self, which: impl Fn(&A) -> bool, enabled: bool) {
        for w in &mut self.widgets {
            if let Widget::Button(b) = w {
                if which(&b.action) {
                    b.enabled = enabled;
                }
            }
        }
    }

    /// Rewrite the text of the label built under `name` (the pre-game screen's name field
    /// follows the selected save). `false` when no label carries that name.
    pub fn set_label_text(&mut self, name: &str, text: &str) -> bool {
        let mut found = false;
        for w in &mut self.widgets {
            if let Widget::Label(l) = w {
                if l.name == name {
                    l.text = text.to_string();
                    found = true;
                }
            }
        }
        found
    }

    /// The topmost button under a canvas position (a disabled button is still hit so its
    /// hint can show; it just never fires).
    pub fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
            return None;
        };
        self.widgets
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, w)| match w {
                Widget::Button(b) if b.rect.contains(ux, uy) && !self.hidden.contains(&i) => {
                    Some(i)
                }
                _ => None,
            })
    }

    /// The label called `name`, for a caller that updates a caption in place (a detail panel
    /// whose texts follow the selection).
    pub fn label_mut(&mut self, name: &str) -> Option<&mut Label> {
        self.widgets.iter_mut().find_map(|w| match w {
            Widget::Label(label) if label.name == name => Some(label),
            _ => None,
        })
    }

    /// Every label, for a pass that fits their texts to their rectangles (a mod UI's one-line
    /// labels end in an ellipsis, UI-MOD-23).
    pub fn labels_mut(&mut self) -> impl Iterator<Item = &mut Label> {
        self.widgets.iter_mut().filter_map(|w| match w {
            Widget::Label(label) => Some(label),
            _ => None,
        })
    }

    /// The rectangle of the widget called `name` (any kind), for a mod's UI layout.
    pub fn rect_mut(&mut self, name: &str) -> Option<&mut Rect> {
        self.widgets.iter_mut().find_map(|w| match w {
            Widget::Image(i) | Widget::Stretched(i) | Widget::Nine(i, _) if i.name == name => {
                Some(&mut i.rect)
            }
            Widget::Fill(f) if f.name == name => Some(&mut f.rect),
            Widget::Label(l) if l.name == name => Some(&mut l.rect),
            Widget::Button(b) if b.name == name => Some(&mut b.rect),
            _ => None,
        })
    }

    /// The button called `name`, for a caller that moves or rebinds it (a mod's UI layout).
    pub fn button_mut(&mut self, name: &str) -> Option<&mut Button<A>> {
        self.widgets.iter_mut().find_map(|w| match w {
            Widget::Button(b) if b.name == name => Some(b),
            _ => None,
        })
    }

    fn button_at(&self, index: usize) -> Option<&Button<A>> {
        match self.widgets.get(index)? {
            Widget::Button(b) => Some(b),
            _ => None,
        }
    }

    /// The visual state of the button at widget `index`.
    pub fn state_of(&self, index: usize) -> Option<ButtonState> {
        let b = self.button_at(index)?;
        Some(if !b.enabled {
            ButtonState::Disabled
        } else if self.pressed == Some(index) && self.hover == Some(index) {
            ButtonState::Pressed
        } else if self.hover == Some(index) && self.pressed.is_none() {
            ButtonState::Hover
        } else {
            ButtonState::Normal
        })
    }

    /// The widget indexes of the hovered and the pressed button: what the pointer changes in the
    /// screen's picture.
    pub fn interaction(&self) -> (Option<usize>, Option<usize>) {
        (self.hover, self.pressed)
    }

    /// The rectangle of the button at widget `index`, in canvas pixels.
    pub fn button_rect(&self, index: usize) -> Option<Rect> {
        self.button_at(index).map(|b| b.rect)
    }

    /// The pointer moved. Returns the hovered button's widget index.
    pub fn pointer_move(&mut self, x: i32, y: i32) -> Option<usize> {
        self.hover = self.hit_test(x, y);
        self.hover
    }

    /// The primary button went down. A disabled button cannot be pressed.
    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.hover = self.hit_test(x, y);
        self.pressed = self
            .hover
            .filter(|i| self.button_at(*i).is_some_and(|b| b.enabled));
    }

    /// The primary button went up. Fires the action of the button that was pressed when the
    /// pointer is still inside it.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<A> {
        let pressed = self.pressed.take();
        self.hover = self.hit_test(x, y);
        let index = pressed.filter(|p| Some(*p) == self.hover)?;
        self.button_at(index)
            .filter(|b| b.enabled)
            .map(|b| b.action)
    }

    /// A click (down then up at one position); the action it fires, if any.
    pub fn click(&mut self, x: i32, y: i32) -> Option<A> {
        self.pointer_down(x, y);
        self.pointer_up(x, y)
    }

    /// The tooltip for the button under the pointer, if it is disabled and explains why.
    pub fn hover_hint(&self) -> Option<&str> {
        let b = self.button_at(self.hover?)?;
        if b.enabled {
            return None;
        }
        b.hint.as_deref()
    }

    /// The action of the button under the pointer, enabled or not.
    pub fn hover_action(&self) -> Option<A> {
        self.button_at(self.hover?).map(|b| b.action)
    }

    /// The hint of the button under the pointer, enabled or not (a HUD button's tooltip).
    pub fn hover_tooltip(&self) -> Option<&str> {
        self.button_at(self.hover?)?.hint.as_deref()
    }

    /// Draw every widget in order onto a canvas-sized surface.
    pub fn draw(&self, surface: &mut Surface, fonts: &FontSet) -> DrawReport {
        self.draw_scaled(surface, fonts, UiScale::IDENTITY)
    }

    /// Draw every widget onto a surface that the 1024x768 canvas is stretched to fill
    /// (`scale`): skins are magnified, captions stay unstretched glyphs of `fonts` (load them
    /// for the surface's height) centred in the scaled rectangle.
    pub fn draw_scaled(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
    ) -> DrawReport {
        self.draw_scaled_filtered(surface, fonts, scale, None)
    }

    /// [`Screen::draw_scaled`] for a surface whose clip is the canvas rectangle `within` (grown
    /// by the caller): the widgets whose area cannot reach it are not drawn at all, so a small
    /// repaint of a 4K window does not walk every widget's skins and glyphs. The pixels inside
    /// the clip equal a whole draw's (a widget's [`WidgetMark`] area holds everything it paints).
    pub fn draw_scaled_within(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        within: Rect,
    ) -> DrawReport {
        let (wx0, wx1, wy0, wy1) = rect_span(within);
        let reach: Vec<bool> = self
            .areas(fonts, scale)
            .iter()
            .map(|area| {
                let (x0, x1, y0, y1) = rect_span(*area);
                x0 < wx1 && wx0 < x1 && y0 < wy1 && wy0 < y1
            })
            .collect();
        self.draw_scaled_filtered(surface, fonts, scale, Some(&reach))
    }

    fn draw_scaled_filtered(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        reach: Option<&[bool]>,
    ) -> DrawReport {
        let mut report = DrawReport::default();
        let mut sp = crate::spans::Spans::new("screen", &["image", "stretched", "label", "button"]);
        if reach.is_none() {
            sp.once();
        }
        let _ = crate::skin::take_cache_stats();
        for (index, widget) in self.widgets.iter().enumerate() {
            if self.hidden.contains(&index) {
                continue;
            }
            if reach.is_some_and(|r| !r.get(index).copied().unwrap_or(true)) {
                continue;
            }
            let kind = match widget {
                Widget::Image(_) => 0,
                Widget::Stretched(_) => 1,
                Widget::Label(_) => 2,
                Widget::Button(_) => 3,
                Widget::Nine(_, _) => 4,
                Widget::Fill(_) => 5,
            };
            match widget {
                Widget::Image(image) => {
                    let opacity = self
                        .veils
                        .iter()
                        .find(|(i, _)| *i == index)
                        .map_or(255, |(_, o)| *o);
                    report.skin_texels +=
                        image
                            .skin
                            .draw_scaled(surface, image.rect.x, image.rect.y, opacity, scale);
                }
                Widget::Stretched(image) => {
                    let opacity = self
                        .veils
                        .iter()
                        .find(|(i, _)| *i == index)
                        .map_or(255, |(_, o)| *o);
                    let (x0, y0) = (scale.x(image.rect.x), scale.y(image.rect.y));
                    let (x1, y1) = (
                        scale.x(image
                            .rect
                            .x
                            .saturating_add(i32::try_from(image.rect.w).unwrap_or(0))),
                        scale.y(image
                            .rect
                            .y
                            .saturating_add(i32::try_from(image.rect.h).unwrap_or(0))),
                    );
                    report.skin_texels += image.skin.draw_into_tinted(
                        surface,
                        (x0, y0, x1 - x0, y1 - y0),
                        opacity,
                        [255; 3],
                    );
                }
                Widget::Nine(image, inset) => {
                    report.skin_texels +=
                        draw_nine(surface, &image.skin, image.rect, *inset, scale);
                }
                Widget::Fill(fill) => {
                    let (x0, y0) = (scale.x(fill.rect.x), scale.y(fill.rect.y));
                    let (x1, y1) = (
                        scale.x(fill
                            .rect
                            .x
                            .saturating_add(i32::try_from(fill.rect.w).unwrap_or(0))),
                        scale.y(fill
                            .rect
                            .y
                            .saturating_add(i32::try_from(fill.rect.h).unwrap_or(0))),
                    );
                    if x1 > x0 && y1 > y0 {
                        surface.fill_rect(
                            Rect::new(
                                x0,
                                y0,
                                u32::try_from(x1 - x0).unwrap_or(0),
                                u32::try_from(y1 - y0).unwrap_or(0),
                            ),
                            fill.colour,
                        );
                    }
                }
                Widget::Label(label) => {
                    draw_caption(
                        surface,
                        fonts,
                        &mut report,
                        label.rect,
                        scale,
                        &label.text,
                        label.font,
                        label.align,
                        label.colour,
                    );
                }
                Widget::Button(button) => {
                    let state = self.state_of(index).unwrap_or(ButtonState::Normal);
                    let skins = &button.skins;
                    let skin = match state {
                        ButtonState::Normal => &skins.normal,
                        ButtonState::Hover => skins.hover.as_ref().unwrap_or(&skins.normal),
                        ButtonState::Pressed => &skins.pressed,
                        ButtonState::Disabled => &skins.disabled,
                    };
                    report.skin_texels +=
                        skin.draw_scaled(surface, button.rect.x, button.rect.y, 255, scale);
                    draw_caption(
                        surface,
                        fonts,
                        &mut report,
                        button.rect,
                        scale,
                        &button.caption,
                        button.font,
                        Align::Centre,
                        button.colour,
                    );
                }
            }
            sp.lap(kind);
        }
        if reach.is_none() && crate::spans::on() {
            let (hit, built, plain, texels) = crate::skin::take_cache_stats();
            eprintln!(
                "spans screen skins: {hit} kept ({texels} texels), {built} sampled, {plain} plain"
            );
        }
        report
    }
}

/// What one widget paints, reduced to something comparable: the canvas area it may touch and a
/// hash of everything that decides its pixels (kind, rectangle, skin, text, font, colour, button
/// state, veil, hidden). Two marks that are equal paint the same pixels; [`Screen::changed_rects`]
/// compares the marks taken before and after an action so a caller repaints only what changed
/// instead of the whole window (a whole 4K repaint of the creation screen per stat press was a
/// 7-12 s freeze).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetMark {
    /// The canvas area the widget's pixels can fall in.
    area: Rect,
    /// The hash of its look.
    look: u64,
}

/// The vertical slack around a caption's rectangle (canvas pixels): a glyph's ascender or
/// descender may reach past the rectangle a little.
pub(crate) const CAPTION_SLACK: i32 = 6;
/// The slack around a skin's own span (canvas pixels): the filtered magnification reads a texel
/// beyond the edge, and the shell's repaint grows each area by two window pixels on top.
pub(crate) const SKIN_SLACK: i32 = 2;
/// A change that covers more than this share of the canvas (percent) is repainted whole: the
/// clipped passes would cost as much as the plain one.
pub(crate) const PARTIAL_LIMIT_PERCENT: u64 = 50;

/// The smallest rectangle holding `(x0, x1, y0, y1)` (end exclusive) grown by `slack`.
pub(crate) fn span_rect((x0, x1, y0, y1): (i32, i32, i32, i32), slack: i32) -> Rect {
    let (x0, y0) = (x0.saturating_sub(slack), y0.saturating_sub(slack));
    let (x1, y1) = (x1.saturating_add(slack), y1.saturating_add(slack));
    Rect::new(
        x0,
        y0,
        u32::try_from(x1.saturating_sub(x0)).unwrap_or(0),
        u32::try_from(y1.saturating_sub(y0)).unwrap_or(0),
    )
}

/// `rect` as `(x0, x1, y0, y1)`, end exclusive.
pub(crate) fn rect_span(rect: Rect) -> (i32, i32, i32, i32) {
    let w = i32::try_from(rect.w).unwrap_or(i32::MAX);
    let h = i32::try_from(rect.h).unwrap_or(i32::MAX);
    (
        rect.x,
        rect.x.saturating_add(w),
        rect.y,
        rect.y.saturating_add(h),
    )
}

/// The union of two `(x0, x1, y0, y1)` spans.
pub(crate) fn union_span(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.3.max(b.3))
}

impl<A: Copy> Screen<A> {
    /// Every widget's canvas area ([`WidgetMark`]'s area, without hashing its look): where its
    /// pixels can fall. A caller deciding which widgets a clipped repaint must draw needs no more.
    pub fn areas(&self, fonts: &FontSet, scale: UiScale) -> Vec<Rect> {
        self.widgets
            .iter()
            .map(|widget| {
                let (rect, skin_span, caption) = match widget {
                    Widget::Image(image) => (image.rect, image.skin.span(), None),
                    Widget::Stretched(image) => (image.rect, None, None),
                    Widget::Nine(image, _) => (image.rect, None, None),
                    Widget::Fill(fill) => (fill.rect, None, None),
                    Widget::Label(label) => {
                        let caption = (label.text.as_str(), label.font, label.align);
                        (label.rect, None, Some(caption))
                    }
                    Widget::Button(button) => {
                        let skins = &button.skins;
                        let span = [
                            Some(&skins.normal),
                            skins.hover.as_ref(),
                            Some(&skins.pressed),
                            Some(&skins.disabled),
                        ]
                        .into_iter()
                        .flatten()
                        .filter_map(Skin::span)
                        .reduce(union_span);
                        let caption = (button.caption.as_str(), button.font, Align::Centre);
                        (button.rect, span, Some(caption))
                    }
                };
                let mut span = rect_span(rect);
                if let Some((x0, x1, y0, y1)) = skin_span {
                    let skin = (rect.x + x0, rect.x + x1, rect.y + y0, rect.y + y1);
                    span = union_span(span, skin);
                }
                if let Some((text, font, align)) = caption {
                    if let Some(text_span) = caption_span(fonts, rect, scale, text, font, align) {
                        span = union_span(span, text_span);
                    }
                }
                span_rect(span, SKIN_SLACK)
            })
            .collect()
    }

    /// Every widget's [`WidgetMark`] for a draw at `scale` with `fonts`, in widget order: cheap
    /// (a hash and a text measure per widget, no pixels), so a caller can take them before a
    /// press and again after it. The fonts place each caption exactly as the draw does, so a
    /// caption's area is where its text really falls, which may be past its rectangle.
    pub fn marks(&self, fonts: &FontSet, scale: UiScale) -> Vec<WidgetMark> {
        use std::hash::{Hash, Hasher};
        self.widgets
            .iter()
            .enumerate()
            .map(|(index, widget)| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                self.hidden.contains(&index).hash(&mut h);
                self.veils
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|(_, o)| *o)
                    .hash(&mut h);
                let (rect, skin_span, caption) = match widget {
                    Widget::Image(image) => {
                        0u8.hash(&mut h);
                        image.skin.hash_look(&mut h);
                        (image.rect, image.skin.span(), None)
                    }
                    Widget::Stretched(image) => {
                        1u8.hash(&mut h);
                        image.skin.hash_look(&mut h);
                        (image.rect, None, None)
                    }
                    Widget::Nine(image, inset) => {
                        4u8.hash(&mut h);
                        image.skin.hash_look(&mut h);
                        inset.hash(&mut h);
                        (image.rect, None, None)
                    }
                    Widget::Fill(fill) => {
                        5u8.hash(&mut h);
                        fill.colour.hash(&mut h);
                        (fill.rect, None, None)
                    }
                    Widget::Label(label) => {
                        2u8.hash(&mut h);
                        label.text.hash(&mut h);
                        label.font.hash(&mut h);
                        (label.align as u8).hash(&mut h);
                        label.colour.hash(&mut h);
                        let caption = (label.text.as_str(), label.font, label.align);
                        (label.rect, None, Some(caption))
                    }
                    Widget::Button(button) => {
                        3u8.hash(&mut h);
                        let state = self.state_of(index).unwrap_or(ButtonState::Normal);
                        (state as u8).hash(&mut h);
                        let skins = &button.skins;
                        let skin = match state {
                            ButtonState::Normal => &skins.normal,
                            ButtonState::Hover => skins.hover.as_ref().unwrap_or(&skins.normal),
                            ButtonState::Pressed => &skins.pressed,
                            ButtonState::Disabled => &skins.disabled,
                        };
                        skin.hash_look(&mut h);
                        button.caption.hash(&mut h);
                        button.font.hash(&mut h);
                        button.colour.hash(&mut h);
                        // The widest of the four skins: a state change swaps between them.
                        let span = [
                            Some(&skins.normal),
                            skins.hover.as_ref(),
                            Some(&skins.pressed),
                            Some(&skins.disabled),
                        ]
                        .into_iter()
                        .flatten()
                        .filter_map(Skin::span)
                        .reduce(union_span);
                        let caption = (button.caption.as_str(), button.font, Align::Centre);
                        (button.rect, span, Some(caption))
                    }
                };
                (rect.x, rect.y, rect.w, rect.h).hash(&mut h);
                let mut span = rect_span(rect);
                if let Some((x0, x1, y0, y1)) = skin_span {
                    let skin = (rect.x + x0, rect.x + x1, rect.y + y0, rect.y + y1);
                    span = union_span(span, skin);
                }
                if let Some((text, font, align)) = caption {
                    if let Some(text_span) = caption_span(fonts, rect, scale, text, font, align) {
                        span = union_span(span, text_span);
                    }
                }
                WidgetMark {
                    area: span_rect(span, SKIN_SLACK),
                    look: h.finish(),
                }
            })
            .collect()
    }

    /// The canvas rectangles to repaint after the screen went from the `before` marks to the
    /// `after` marks: the old and the new area of every widget whose look changed. `None` when the
    /// widget list itself changed (a rebuilt screen) or the change covers most of the canvas -
    /// then the caller repaints the whole screen. An empty list means nothing visible changed.
    pub fn changed_rects(before: &[WidgetMark], after: &[WidgetMark]) -> Option<Vec<Rect>> {
        if before.len() != after.len() {
            return None;
        }
        let mut out: Vec<Rect> = Vec::new();
        for (b, a) in before.iter().zip(after) {
            if b == a {
                continue;
            }
            out.push(b.area);
            if a.area != b.area {
                out.push(a.area);
            }
        }
        out.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
        out.dedup();
        let canvas = u64::from(crate::CANVAS_WIDTH) * u64::from(crate::CANVAS_HEIGHT);
        let covered: u64 = out.iter().map(|r| u64::from(r.w) * u64::from(r.h)).sum();
        (covered * 100 <= canvas * PARTIAL_LIMIT_PERCENT).then_some(out)
    }

    /// [`Screen::changed_rects`] from the `before` marks to the screen as it is now.
    pub fn changed_since(
        &self,
        before: &[WidgetMark],
        fonts: &FontSet,
        scale: UiScale,
    ) -> Option<Vec<Rect>> {
        Self::changed_rects(before, &self.marks(fonts, scale))
    }
}

/// How much of a button's width its caption must leave free (each side, canvas pixels): the
/// gold buttons' picture has a rim the text must not run onto.
pub const BUTTON_MARGIN: i32 = 8;

/// A caption wider than the rectangle it is drawn in (see [`Screen::overflowing`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overflow {
    /// The widget's name.
    pub name: String,
    pub text: String,
    /// The text's width and the room it has, in surface pixels.
    pub text_width: i32,
    pub room: i32,
}

impl<A: Copy> Screen<A> {
    /// The captions that do not fit their widget when the screen is drawn at `scale` with
    /// `fonts` (loaded for the surface's height): a label's text wider than its rectangle, a
    /// button's wider than its rectangle less [`BUTTON_MARGIN`] on each side. A caption whose
    /// face is not loaded is skipped (the draw report lists those).
    pub fn overflowing(&self, fonts: &FontSet, scale: UiScale) -> Vec<Overflow> {
        let mut out = Vec::new();
        let mut check = |name: &str, rect: Rect, text: &str, font: u8, margin: i32| {
            if text.is_empty() {
                return;
            }
            let Some(face) = fonts.get(font) else {
                return;
            };
            let left = scale.x(rect.x);
            let right = scale.x(rect.x.saturating_add(i32::try_from(rect.w).unwrap_or(0)));
            let room = right - left - 2 * (scale.x(margin) - scale.x(0));
            let text_width = i32::try_from(face.text_width(text)).unwrap_or(i32::MAX);
            if text_width > room {
                out.push(Overflow {
                    name: name.to_string(),
                    text: text.to_string(),
                    text_width,
                    room,
                });
            }
        };
        for widget in &self.widgets {
            match widget {
                Widget::Label(l) => check(&l.name, l.rect, &l.text, l.font, 0),
                Widget::Button(b) => check(&b.name, b.rect, &b.caption, b.font, BUTTON_MARGIN),
                _ => {}
            }
        }
        out
    }
}

/// Draw one caption in `rect` (centred vertically on its lines' height; draft). A caption without
/// a `\n` is one line. A caption with one (the hint bars' "header\nbody", the creation screen's
/// "[name]\n[text]") draws its paragraphs one line each down the rectangle, every paragraph
/// wrapped greedily to the rectangle's width on spaces, as the engine's `<Ctrl>lbHintExtText`
/// does (UI-01-44).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_caption(
    surface: &mut Surface,
    fonts: &FontSet,
    report: &mut DrawReport,
    rect: Rect,
    scale: UiScale,
    text: &str,
    font: u8,
    align: Align,
    colour: [u8; 3],
) {
    if text.is_empty() {
        return;
    }
    let Some(face) = fonts.get(font) else {
        if !report.missing_faces.contains(&font) {
            report.missing_faces.push(font);
        }
        return;
    };
    let (x, top, _, _) = caption_place(face, rect, scale, text, align);
    let line_h = i32::from(face.table().line_height());
    for (i, line) in caption_lines(face, rect, scale, text).iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let y = top.saturating_add(i32::try_from(i).unwrap_or(0).saturating_mul(line_h));
        report.glyph_texels += face.draw_text_tinted(surface, x, y, line, colour);
    }
}

/// The lines a caption draws. A text without a `\n` is one line (a caption never wraps then, so
/// the existing screens are pixel-identical). With a `\n` the paragraphs are wrapped greedily to
/// the rectangle's width (surface pixels), a word wider than the line standing alone.
fn caption_lines(
    face: &sf_render::hud::FontAtlas,
    rect: Rect,
    scale: UiScale,
    text: &str,
) -> Vec<String> {
    if !text.contains('\n') {
        return vec![text.to_string()];
    }
    let left = scale.x(rect.x);
    let right = scale.x(rect.x.saturating_add(i32::try_from(rect.w).unwrap_or(0)));
    let max = u32::try_from((right - left).max(1)).unwrap_or(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if line.is_empty() || face.text_width(&candidate) <= max {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Where [`draw_caption`] puts a caption, in surface pixels: `(x, top, width, block height)`.
/// Without a `\n` the height is one line and the width is the text's own; with one the width is
/// the widest wrapped line and the height the line count (the block is centred vertically).
fn caption_place(
    face: &sf_render::hud::FontAtlas,
    rect: Rect,
    scale: UiScale,
    text: &str,
    align: Align,
) -> (i32, i32, i32, i32) {
    let lines = caption_lines(face, rect, scale, text);
    let width = i32::try_from(lines.iter().map(|l| face.text_width(l)).max().unwrap_or(0))
        .unwrap_or(i32::MAX);
    let line_h = i32::from(face.table().line_height());
    let height = line_h.saturating_mul(i32::try_from(lines.len()).unwrap_or(1));
    // The rectangle in surface pixels.
    let left = scale.x(rect.x);
    let top_edge = scale.y(rect.y);
    let rect_w = scale.x(rect.x.saturating_add(i32::try_from(rect.w).unwrap_or(0))) - left;
    let rect_h = scale.y(rect.y.saturating_add(i32::try_from(rect.h).unwrap_or(0))) - top_edge;
    let x = match align {
        Align::Left => left,
        Align::Centre => left + (rect_w - width) / 2,
        Align::Right => left + rect_w - width,
    };
    let top = top_edge + (rect_h - height) / 2;
    (x, top, width, height)
}

/// The canvas span `(x0, x1, y0, y1)` a caption's glyphs can touch when drawn at `scale`: the
/// placed text box of [`caption_place`] mapped back to the canvas, grown by [`CAPTION_SLACK`]
/// for glyphs that overhang their advance or the line. `None` for an empty caption or a face
/// that is not loaded (nothing is drawn).
pub(crate) fn caption_span(
    fonts: &FontSet,
    rect: Rect,
    scale: UiScale,
    text: &str,
    font: u8,
    align: Align,
) -> Option<(i32, i32, i32, i32)> {
    if text.is_empty() || scale.sx <= 0.0 || scale.sy <= 0.0 {
        return None;
    }
    let face = fonts.get(font)?;
    let (x, top, width, height) = caption_place(face, rect, scale, text, align);
    let to_x = |v: i32| v as f32 / scale.sx;
    let to_y = |v: i32| v as f32 / scale.sy;
    Some((
        to_x(x).floor() as i32 - CAPTION_SLACK,
        to_x(x.saturating_add(width)).ceil() as i32 + CAPTION_SLACK,
        to_y(top).floor() as i32 - CAPTION_SLACK,
        to_y(top.saturating_add(height)).ceil() as i32 + CAPTION_SLACK,
    ))
}

/// One piece of a nine-slice: where it lands on the surface, how the whole skin is scaled under
/// it, and where the skin's own origin sits in the piece's local coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlicePiece {
    pub target: Rect,
    pub scale: (f32, f32),
    pub origin: (i32, i32),
}

/// The nine pieces of `rect` (surface pixels) for a `skin`-sized picture with an `inset`-pixel
/// border: the four corners at their own size, the edges stretched along one axis, the middle
/// both. The order is top-left, top, top-right, left, centre, right, bottom-left, bottom,
/// bottom-right. `None` when the rectangle is smaller than two insets (the caller stretches the
/// whole picture instead).
pub fn nine_slice(rect: Rect, inset: u32, skin: (u32, u32)) -> Option<[SlicePiece; 9]> {
    let inset = inset.min(skin.0 / 2).min(skin.1 / 2);
    if inset == 0 || rect.w < 2 * inset || rect.h < 2 * inset {
        return None;
    }
    let (sw, sh) = (skin.0 as i32, skin.1 as i32);
    let i = inset as i32;
    let (rw, rh) = (rect.w as i32, rect.h as i32);
    let mid_w = rw - 2 * i;
    let mid_h = rh - 2 * i;
    let sx = mid_w as f32 / (sw - 2 * i) as f32;
    let sy = mid_h as f32 / (sh - 2 * i) as f32;
    let target = |x: i32, y: i32, w: i32, h: i32| {
        Rect::new(
            rect.x.saturating_add(x),
            rect.y.saturating_add(y),
            w.max(0) as u32,
            h.max(0) as u32,
        )
    };
    let piece =
        |x: i32, y: i32, w: i32, h: i32, src_x: i32, src_y: i32, scale: (f32, f32)| SlicePiece {
            target: target(x, y, w, h),
            scale,
            origin: (
                -(src_x as f32 * scale.0).round() as i32,
                -(src_y as f32 * scale.1).round() as i32,
            ),
        };
    Some([
        piece(0, 0, i, i, 0, 0, (1.0, 1.0)),
        piece(i, 0, mid_w, i, i, 0, (sx, 1.0)),
        piece(rw - i, 0, i, i, sw - i, 0, (1.0, 1.0)),
        piece(0, i, i, mid_h, 0, i, (1.0, sy)),
        piece(i, i, mid_w, mid_h, i, i, (sx, sy)),
        piece(rw - i, i, i, mid_h, sw - i, i, (1.0, sy)),
        piece(0, rh - i, i, i, 0, sh - i, (1.0, 1.0)),
        piece(i, rh - i, mid_w, i, i, sh - i, (sx, 1.0)),
        piece(rw - i, rh - i, i, i, sw - i, sh - i, (1.0, 1.0)),
    ])
}

/// Draw `skin` into `rect` as a nine-slice with an `inset` border, at the canvas `scale`: the
/// corners keep their size, the edges stretch along one axis only (a frame's ornaments are not
/// smeared diagonally). A rectangle too small for two insets is stretched whole.
fn draw_nine(surface: &mut Surface, skin: &Skin, rect: Rect, inset: u16, scale: UiScale) -> u64 {
    let (x0, y0) = (scale.x(rect.x), scale.y(rect.y));
    let x1 = scale.x(rect.x.saturating_add(i32::try_from(rect.w).unwrap_or(0)));
    let y1 = scale.y(rect.y.saturating_add(i32::try_from(rect.h).unwrap_or(0)));
    let target = Rect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
    // The inset in surface pixels (the skin is authored for the canvas).
    let inset_px = (scale.x(i32::from(inset)) - scale.x(0)).max(0) as u32;
    let Some(pieces) = nine_slice(target, inset_px, skin.size()) else {
        return skin.draw_into(
            surface,
            target.x,
            target.y,
            target.w as i32,
            target.h as i32,
        );
    };
    let mut written = 0;
    for piece in pieces {
        let (w, h) = (piece.target.w.max(1), piece.target.h.max(1));
        let Ok(mut tmp) = Surface::new(w, h) else {
            continue;
        };
        written += skin.draw_scaled(
            &mut tmp,
            piece.origin.0,
            piece.origin.1,
            255,
            UiScale {
                sx: piece.scale.0,
                sy: piece.scale.1,
            },
        );
        crate::hud::blit(surface, &tmp, piece.target.x, piece.target.y);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(tag: u32, rect: Rect, enabled: bool) -> Widget<u32> {
        let empty = Skin::default();
        Widget::Button(Button {
            name: format!("bt{tag}"),
            rect,
            skins: Arc::new(ButtonSkins {
                normal: empty.clone(),
                hover: None,
                pressed: empty.clone(),
                disabled: empty,
            }),
            caption: String::new(),
            font: 7,
            colour: [255; 3],
            action: tag + 100,
            tag,
            enabled,
            hint: (!enabled).then(|| "why not".to_string()),
        })
    }

    fn screen() -> Screen<u32> {
        let mut s = Screen::new("t");
        s.push(button(0, Rect::new(10, 10, 20, 10), true));
        s.push(button(1, Rect::new(10, 30, 20, 10), false));
        // Overlaps button 0's lower half: it is on top.
        s.push(button(2, Rect::new(10, 15, 20, 10), true));
        s
    }

    fn label(name: &str, rect: Rect, text: &str) -> Widget<u32> {
        Widget::Label(Label {
            name: name.to_string(),
            rect,
            text: text.to_string(),
            font: 7,
            align: Align::Left,
            colour: [255; 3],
        })
    }

    #[test]
    fn an_action_repaints_only_the_widgets_whose_look_changed() {
        let fonts = FontSet::new();
        let scale = UiScale::filling(3840, 2160);
        let mut s = screen();
        s.push(label("points", Rect::new(500, 400, 40, 12), "5"));
        s.push(label("strength", Rect::new(500, 420, 40, 12), "10"));
        let before = s.marks(&fonts, scale);

        // Nothing changed: nothing to repaint.
        assert_eq!(s.changed_since(&before, &fonts, scale), Some(Vec::new()));

        // A stat press rewrites two captions: their areas (grown by the slack) and nothing else.
        assert!(s.set_label_text("points", "4"));
        assert!(s.set_label_text("strength", "11"));
        let rects = s
            .changed_since(&before, &fonts, scale)
            .expect("a partial change");
        assert_eq!(rects.len(), 2);
        for (r, y) in rects.iter().zip([400, 420]) {
            assert!(r.x <= 500 && r.y <= y, "{r:?} covers the label at y {y}");
            assert!(r.x + r.w as i32 >= 540 && r.y + r.h as i32 >= y + 12);
        }

        // A button turning disabled changes its look too.
        s.set_enabled_where(|a| *a == 100, false);
        let rects = s
            .changed_since(&before, &fonts, scale)
            .expect("a partial change");
        assert_eq!(rects.len(), 3);
    }

    #[test]
    fn a_nine_slice_tiles_its_rect_with_whole_corners() {
        // One 180 x 150 panel (design units) at the four widescreen resolutions: the corners
        // keep the inset, the edges stretch along one axis, and the nine pieces cover the
        // rectangle without overlapping.
        for (width, height) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160), (3440, 1440)] {
            let view = crate::mod_ui::View::new(width, height);
            let unit = view.unit();
            let rect = Rect::new(
                10,
                20,
                (180.0 * unit).round() as u32,
                (150.0 * unit).round() as u32,
            );
            let inset = (16.0 * unit).round() as u32;
            let pieces = nine_slice(rect, inset, (128, 128)).expect("big enough");
            let at = |x: i32, y: i32, w: i32, h: i32| {
                Rect::new(
                    rect.x + x,
                    rect.y + y,
                    u32::try_from(w).unwrap(),
                    u32::try_from(h).unwrap(),
                )
            };
            let (i, rw, rh) = (inset as i32, rect.w as i32, rect.h as i32);
            assert_eq!(pieces[0].target, at(0, 0, i, i), "{width}x{height} TL");
            assert_eq!(pieces[2].target, at(rw - i, 0, i, i), "{width}x{height} TR");
            assert_eq!(pieces[6].target, at(0, rh - i, i, i), "{width}x{height} BL");
            assert_eq!(
                pieces[8].target,
                at(rw - i, rh - i, i, i),
                "{width}x{height} BR"
            );
            assert_eq!(
                pieces[1].target,
                at(i, 0, rw - 2 * i, i),
                "{width}x{height} top"
            );
            assert_eq!(
                pieces[3].target,
                at(0, i, i, rh - 2 * i),
                "{width}x{height} left"
            );
            assert_eq!(
                pieces[4].target,
                at(i, i, rw - 2 * i, rh - 2 * i),
                "{width}x{height} centre"
            );
            let area: u64 = pieces
                .iter()
                .map(|p| u64::from(p.target.w) * u64::from(p.target.h))
                .sum();
            assert_eq!(
                area,
                u64::from(rect.w) * u64::from(rect.h),
                "{width}x{height}"
            );
            for a in 0..9 {
                for b in (a + 1)..9 {
                    let (p, q) = (pieces[a].target, pieces[b].target);
                    let overlap = p.x < q.x + q.w as i32
                        && q.x < p.x + p.w as i32
                        && p.y < q.y + q.h as i32
                        && q.y < p.y + p.h as i32;
                    assert!(!overlap, "{width}x{height}: piece {a} and {b} overlap");
                }
            }
        }
        // Too small for two insets: stretched whole instead.
        assert!(nine_slice(Rect::new(0, 0, 20, 20), 16, (128, 128)).is_none());
        assert!(nine_slice(Rect::new(0, 0, 200, 200), 0, (128, 128)).is_none());
    }

    #[test]
    fn a_rebuilt_or_mostly_changed_screen_is_repainted_whole() {
        let fonts = FontSet::new();
        let scale = UiScale::IDENTITY;
        let mut s = screen();
        let before = s.marks(&fonts, scale);
        s.push(label("new", Rect::new(0, 0, 10, 10), "x"));
        assert_eq!(
            s.changed_since(&before, &fonts, scale),
            None,
            "the list changed"
        );

        let mut s = screen();
        s.push(label("big", Rect::new(0, 0, 1024, 700), "a"));
        let before = s.marks(&fonts, scale);
        assert!(s.set_label_text("big", "b"));
        assert_eq!(
            s.changed_since(&before, &fonts, scale),
            None,
            "most of the canvas"
        );
    }

    #[test]
    fn hit_testing_uses_half_open_rectangles_and_the_topmost_button() {
        let s = screen();
        assert_eq!(s.hit_test(10, 10), Some(0));
        assert_eq!(s.hit_test(29, 19), Some(2));
        assert_eq!(s.hit_test(30, 12), None, "x = left + w is outside");
        assert_eq!(s.hit_test(9, 12), None);
        assert_eq!(s.hit_test(12, 14), Some(0));
        assert_eq!(
            s.hit_test(12, 15),
            Some(2),
            "the later widget wins the overlap"
        );
        assert_eq!(s.hit_test(-3, 12), None);
    }

    #[test]
    fn a_hidden_button_is_not_hit_until_shown_again() {
        let mut s = screen();
        s.set_hidden_where(|n| n == "bt2", true);
        assert!(s.is_hidden("bt2"));
        assert_eq!(s.hit_test(12, 16), Some(0), "the button under it is hit");
        assert_eq!(s.click(12, 16), Some(100));
        s.set_hidden_where(|n| n == "bt2", false);
        assert!(!s.is_hidden("bt2"));
        assert_eq!(s.hit_test(12, 16), Some(2));
    }

    #[test]
    fn a_click_fires_on_pointer_up_inside_the_pressed_button() {
        let mut s = screen();
        s.pointer_down(12, 12);
        assert_eq!(s.state_of(0), Some(ButtonState::Pressed));
        assert_eq!(s.pointer_up(12, 12), Some(100));
        // Pressed in one button, released over another: nothing fires.
        s.pointer_down(12, 12);
        assert_eq!(s.pointer_up(12, 20), None);
        // Released outside any button.
        s.pointer_down(12, 12);
        assert_eq!(s.pointer_up(200, 200), None);
        assert_eq!(s.state_of(0), Some(ButtonState::Normal));
    }

    #[test]
    fn a_disabled_button_never_fires_and_explains_itself() {
        let mut s = screen();
        assert_eq!(s.click(12, 32), None);
        assert_eq!(s.state_of(1), Some(ButtonState::Disabled));
        s.pointer_move(12, 32);
        assert_eq!(s.hover_hint(), Some("why not"));
        s.pointer_move(12, 12);
        assert_eq!(s.hover_hint(), None);
    }

    #[test]
    fn hover_has_no_skin_of_its_own_but_is_tracked() {
        let mut s = screen();
        s.pointer_move(12, 12);
        assert_eq!(s.state_of(0), Some(ButtonState::Hover));
        s.pointer_move(100, 100);
        assert_eq!(s.state_of(0), Some(ButtonState::Normal));
    }
}
