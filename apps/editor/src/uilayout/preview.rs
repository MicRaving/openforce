// SPDX-License-Identifier: GPL-3.0-or-later
//! The layout panel's picture: the game's own screen, built from the install with the game's
//! own builders and drawn with its own art, so the boxes sit on the real buttons.
//!
//! The screen is built once per screen and install; every change applies the current layout to a
//! clone of the pristine widgets (the same `apply` the game runs) and draws it again.

use std::path::Path;

use sf_ui::assets::AssetLoader;
use sf_ui::custom::{CustomCampaigns, CustomCampaignsAction};
use sf_ui::hud::{Hud, HudAction};
use sf_ui::mod_layout::{ApplyReport, Command, ModLayout};
use sf_ui::skin::UiScale;
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::tree::Tree;
use sf_ui::widget::{Screen, Widget};
use sf_ui::{AddOns, MainMenuOptions, MenuAction};

const FONTS: &[u8] = &[6, 7, 8, 9];

/// One control as the game builds it.
#[derive(Clone, Debug)]
pub struct Built {
    pub name: String,
    pub rect: [i32; 4],
    pub command: Option<Command>,
    /// The game refuses a layout for it (its picture is not a widget of the screen).
    pub fixed: bool,
}

enum Base {
    Hud {
        hud: Box<Hud>,
        top: Screen<HudAction>,
        bottom: Screen<HudAction>,
    },
    Menu(Screen<MenuAction>),
    Custom(Tree<CustomCampaignsAction>),
}

pub struct Preview {
    base: Base,
    fonts: FontSet,
    pub controls: Vec<Built>,
}

fn command_of(action: HudAction) -> Option<Command> {
    match action {
        HudAction::Options => Some(Command::Options),
        HudAction::Monument => Some(Command::Monument),
        HudAction::Formation => Some(Command::Formation),
        HudAction::Inventory => Some(Command::Inventory),
        HudAction::Avatar => Some(Command::Avatar),
        _ => None,
    }
}

fn buttons<A: Copy>(
    screen: &Screen<A>,
    command: impl Fn(A) -> Option<Command>,
    fixed: impl Fn(&str) -> bool,
) -> Vec<Built> {
    screen
        .widgets()
        .iter()
        .filter_map(|w| match w {
            Widget::Button(b) => Some(Built {
                name: b.name.clone(),
                rect: [b.rect.x, b.rect.y, b.rect.w as i32, b.rect.h as i32],
                command: command(b.action),
                fixed: fixed(&b.name),
            }),
            _ => None,
        })
        .collect()
}

/// The tree's own buttons: the custom-campaigns screen is a widget tree (UI-TREE-13), not a
/// legacy `Screen`, so the editor's preview reads its nodes instead of the screen's widgets.
fn tree_buttons<A: Copy>(
    tree: &Tree<A>,
    command: impl Fn(A) -> Option<Command>,
    fixed: impl Fn(&str) -> bool,
) -> Vec<Built> {
    tree.buttons()
        .filter_map(|n| {
            n.action().map(|a| Built {
                name: n.name().to_string(),
                rect: {
                    let r = n.canvas_rect();
                    [r.x, r.y, r.w as i32, r.h as i32]
                },
                command: command(*a),
                fixed: fixed(n.name()),
            })
        })
        .collect()
}

impl Preview {
    /// Build the screen called by the layout file stem (`hud`, `main-menu`, `custom-campaigns`).
    pub fn build(stem: &str, install: &Path) -> Result<Preview, String> {
        let mut loader = AssetLoader::new(crate::install::InstallArt::open(install, None));
        let fonts = FontSet::load(&mut loader, 768, FONTS).unwrap_or_default();
        let strings = ui_strings(install)
            .unwrap_or_else(|| UiStrings::from_parts(std::iter::empty(), std::iter::empty()));
        match stem {
            "hud" => {
                let hud = Hud::build(&mut loader, &strings).map_err(|e| e.to_string())?;
                let [top, bottom] = hud.button_screens().map(Clone::clone);
                let fixed = |n: &str| Hud::LAYOUT_FIXED.iter().any(|f| n.starts_with(f));
                let mut controls = buttons(&top, command_of, fixed);
                controls.extend(buttons(&bottom, command_of, fixed));
                Ok(Preview {
                    base: Base::Hud {
                        hud: Box::new(hud),
                        top,
                        bottom,
                    },
                    fonts,
                    controls,
                })
            }
            "main-menu" => {
                let screen = sf_ui::main_menu::build(
                    &mut loader,
                    &strings,
                    AddOns::detect(install),
                    &MainMenuOptions::default(),
                )
                .map_err(|e| e.to_string())?;
                let controls = buttons(&screen, |_| None, |_| false);
                Ok(Preview {
                    base: Base::Menu(screen),
                    fonts,
                    controls,
                })
            }
            "custom-campaigns" => {
                let built =
                    CustomCampaigns::build(&mut loader, &[], &[]).map_err(|e| e.to_string())?;
                let tree = built.tree().clone();
                let controls = tree_buttons(&tree, |_| None, |_| false);
                Ok(Preview {
                    base: Base::Custom(tree),
                    fonts,
                    controls,
                })
            }
            other => Err(format!("no preview for '{other}'")),
        }
    }

    /// The screen with `layout` applied, as 1024 x 768 RGBA, and what the apply did.
    pub fn render(&self, layout: &ModLayout) -> Option<(Vec<u8>, ApplyReport)> {
        let mut canvas = sf_render::hud::Surface::new(1024, 768).ok()?;
        canvas.fill([0, 0, 0, 255]);
        let report = match &self.base {
            Base::Hud { hud, top, bottom } => {
                let (mut top, mut bottom) = (top.clone(), bottom.clone());
                let report = Hud::apply_layout_to(&mut top, &mut bottom, layout);
                let scale = UiScale::filling(1024, 768);
                hud.draw_backgrounds(&mut canvas, scale);
                top.draw_scaled(&mut canvas, &self.fonts, scale);
                bottom.draw_scaled(&mut canvas, &self.fonts, scale);
                report
            }
            Base::Menu(screen) => {
                let mut s = screen.clone();
                let report = layout.apply(&mut s, |_| None, &[]);
                s.draw(&mut canvas, &self.fonts);
                report
            }
            Base::Custom(tree) => {
                // The tree owns its layout; no legacy `Screen` to apply one to.
                tree.draw(&mut canvas, &self.fonts);
                ApplyReport::default()
            }
        };
        Some((canvas.rgba8().to_vec(), report))
    }
}

/// The install's UI strings (`GameData.cff`), when it has one.
pub fn ui_strings(install: &Path) -> Option<UiStrings> {
    let db = crate::catalog::icons::database_of(install)?;
    Some(UiStrings::from_database(&db, LANGUAGE_ENGLISH))
}
