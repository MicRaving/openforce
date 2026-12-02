// SPDX-License-Identifier: GPL-3.0-or-later
//! The main menu, exactly as `UI-01-10` .. `UI-01-14` describe it.
//!
//! # What is exact
//!
//! * The picture is a full-canvas mesh chosen by the installed expansions
//!   ([`AddOns::background_mesh`]); the button frames are baked into it.
//! * Eight logical buttons, tag = index, each a 227x36 control at **x = 109**,
//!   **y = 140 + 44 k** where `k` counts the buttons actually created (hidden buttons leave no
//!   gap), skins `ui_mainmenu_button_{default,pressed,disabled}`, no focus skin, font 7.
//! * Captions are UI string ids (`0x1979`, `0x1BBF`, `0x1CB8`, `0x1BC0`, `0x197A`, `0x197B`,
//!   `0x1B6E`, `0x1166`) resolved through [`UiStrings`].
//! * Visibility (the creation condition read from `0x00A17D90`): tag 2 needs add-on 2; tags 1
//!   and 3 need add-on 1 or add-on 2; tags 0, 4, 5, 6, 7 always exist. When add-on 1 is absent
//!   but add-on 2 is present, tag 1 exists *disabled*, with the hint string `0x1D8D`.
//! * A click stores the button's tag and `CAppMenu::ProcessState` (`0x00584FA0`) switches on
//!   it: [`MenuAction::from_tag`] is that table.
//!
//! # What is draft
//!
//! The caption colour is black and the text capitals (read off the original's screenshot; the
//! palette entry `0x105` is not extracted); the version label
//! (`UI-01-12`) is optional and its position is a guess; the text is centred on the face's
//! line height.

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::addons::AddOns;
use crate::assets::AssetLoader;
use crate::skin::Skin;
use crate::text::UiStrings;
use crate::tree::{ButtonSpec, Kind, LayoutTable, Tree};
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// Left edge of every menu button.
pub const BUTTON_X: i32 = 109;
/// Top edge of the first created button.
pub const BUTTON_Y0: i32 = 140;
/// Distance between the tops of two consecutive buttons.
pub const BUTTON_PITCH: i32 = 44;
/// Button width.
pub const BUTTON_W: u32 = 227;
/// Button height.
pub const BUTTON_H: u32 = 36;
/// The font index of the button captions (`UI-01-05`).
pub const BUTTON_FONT: u8 = 7;
/// The font index of labels (`UI-01-05`).
pub const LABEL_FONT: u8 = 6;
/// The caption ink (M-A L5, from the screenshot of the original: black). The captions are
/// drawn in capitals (**draft**: the original shows "CAMPAIGN", "FREE GAME MODE"; the UI
/// strings are mixed case, so the capitals are applied here).
pub const CAPTION_COLOUR: [u8; 3] = [0, 0, 0];
/// Number of logical buttons.
pub const BUTTON_COUNT: u8 = 8;
/// Hint string of the disabled Aryn Campaign button.
pub const HINT_NEEDS_ADDON1: u16 = 0x1D8D;
/// The version label's box: its right edge is the engine's anchor x = 1022 (UI-01-12), the text
/// ends there, and it sits on the canvas's bottom edge - where the owner's screenshot of the
/// original (`Screenshots/menu_original.png`) shows "version 1.61.11213" (UI-01-137; the engine
/// clips the line at the screen's last row, ours keeps it whole).
pub const VERSION_LABEL_SIZE: (u32, u32) = (264, 16);
pub const VERSION_LABEL_POS: (i32, i32) = (
    1022 - VERSION_LABEL_SIZE.0 as i32,
    CANVAS_HEIGHT as i32 - VERSION_LABEL_SIZE.1 as i32 - 2,
);
/// The version label's ink: the bright gold of the original's text (measured on its screenshot).
pub const VERSION_LABEL_INK: [u8; 3] = [255, 246, 121];

/// The caption of the slot-4 button (MOD-02-16, **ours**: the owner's replacement for Multiplayer).
pub const CUSTOM_CAMPAIGNS_LABEL: &str = "Custom Campaigns";

/// The tag of the Quickload button (**ours**, r70: the owner's request). The engine's tags stop
/// at 7; 8 and up are its developer test starts, which OpenForce does not build.
pub const QUICKLOAD_TAG: u8 = 8;
/// The caption of the Quickload button (the keymap's own word for F9).
pub const QUICKLOAD_LABEL: &str = "Quickload";
/// The widget name of the Quickload button (the app hides it while there is no save).
pub const QUICKLOAD_NAME: &str = "btMenu8";

/// Which campaign a start button selects (`ProcessState`, tags 0..=2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Campaign {
    OrderOfDawn,
    BreathOfWinter,
    ShadowOfThePhoenix,
}

/// What the app does when a menu button is clicked (`UI-01-14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuAction {
    /// Tags 0..=2: stop the intro movie, select the campaign's game mode, open the pre-load
    /// screen.
    StartCampaign(Campaign),
    /// Tag 3: open the pre-load screen in free-game mode.
    FreeGame,
    /// Tag 4: the Custom Campaigns screen (MOD-02-16). OpenForce uses the slot the engine gives
    /// Multiplayer, so the start menu has no Multiplayer button; the LAN lobby is the free-game
    /// screen's multiplayer mode ([`crate::freegame`]).
    CustomCampaigns,
    /// Tag 5: the options dialog (modal).
    Options,
    /// Tag 6: the credits movie.
    Credits,
    /// Tag 7: quit.
    Quit,
    /// Tag 8 (**ours**, not in the engine's table): load the newest save of any campaign or of
    /// the free game. Built only when [`MainMenuOptions::quickload`] is set.
    Quickload,
}

impl MenuAction {
    /// The action of a button tag (`CAppMenu::ProcessState`); tags above 7 are developer
    /// test starts and have none.
    pub fn from_tag(tag: u8) -> Option<MenuAction> {
        Some(match tag {
            0 => MenuAction::StartCampaign(Campaign::OrderOfDawn),
            1 => MenuAction::StartCampaign(Campaign::BreathOfWinter),
            2 => MenuAction::StartCampaign(Campaign::ShadowOfThePhoenix),
            3 => MenuAction::FreeGame,
            4 => MenuAction::CustomCampaigns,
            5 => MenuAction::Options,
            6 => MenuAction::Credits,
            7 => MenuAction::Quit,
            QUICKLOAD_TAG => MenuAction::Quickload,
            _ => return None,
        })
    }

    /// The tag a button carries for this action.
    pub fn tag(self) -> u8 {
        match self {
            MenuAction::StartCampaign(Campaign::OrderOfDawn) => 0,
            MenuAction::StartCampaign(Campaign::BreathOfWinter) => 1,
            MenuAction::StartCampaign(Campaign::ShadowOfThePhoenix) => 2,
            MenuAction::FreeGame => 3,
            MenuAction::CustomCampaigns => 4,
            MenuAction::Options => 5,
            MenuAction::Credits => 6,
            MenuAction::Quit => 7,
            MenuAction::Quickload => QUICKLOAD_TAG,
        }
    }
}

/// The UI string id of a button's caption.
pub fn caption_id(tag: u8) -> Option<u16> {
    Some(match tag {
        0 => 0x1979,
        1 => 0x1BBF,
        2 => 0x1CB8,
        3 => 0x1BC0,
        4 => 0x197A,
        5 => 0x197B,
        6 => 0x1B6E,
        7 => 0x1166,
        _ => return None,
    })
}

/// Whether the engine creates the button with `tag` for these expansions.
pub fn is_created(tag: u8, addons: AddOns) -> bool {
    match tag {
        2 => addons.addon2,
        1 | 3 => addons.addon1 || addons.addon2,
        0 | 4..=7 => true,
        _ => false,
    }
}

/// One button of the plan: where it goes and how it behaves, before any art is loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonPlan {
    pub tag: u8,
    pub rect: Rect,
    pub caption_id: u16,
    pub enabled: bool,
    pub hint_id: Option<u16>,
}

/// The created buttons, in tag order, laid out without gaps.
pub fn plan(addons: AddOns) -> Vec<ButtonPlan> {
    let mut out = Vec::new();
    let mut y = BUTTON_Y0;
    for tag in 0..BUTTON_COUNT {
        if !is_created(tag, addons) {
            continue;
        }
        let Some(caption_id) = caption_id(tag) else {
            continue;
        };
        let locked = tag == 1 && !addons.addon1;
        out.push(ButtonPlan {
            tag,
            rect: Rect::new(BUTTON_X, y, BUTTON_W, BUTTON_H),
            caption_id,
            enabled: !locked,
            hint_id: locked.then_some(HINT_NEEDS_ADDON1),
        });
        y += BUTTON_PITCH;
    }
    out
}

/// Options for [`build`].
#[derive(Clone, Debug, Default)]
pub struct MainMenuOptions {
    /// Text of the version label (`UI-01-12`); `None` omits the label.
    pub version_label: Option<String>,
    /// Build OpenForce's Quickload button below the last engine button (same art, size, pitch
    /// and caption face). The app hides it ([`QUICKLOAD_NAME`]) while there is nothing to load.
    pub quickload: bool,
}

/// Build the main-menu screen: the background, the created buttons and the optional version
/// label. The caller hosts it (see the crate docs) and handles the [`MenuAction`]s.
pub fn build(
    loader: &mut AssetLoader,
    strings: &UiStrings,
    addons: AddOns,
    options: &MainMenuOptions,
) -> R<Screen<MenuAction>> {
    let mut screen = Screen::new("UiStartMenu");
    let background = Skin::load(loader, addons.background_mesh())?;
    screen.push(Widget::Image(Image {
        name: "Background".to_string(),
        rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
        skin: background,
    }));
    let skins = Arc::new(ButtonSkins {
        normal: Skin::load(loader, "ui_mainmenu_button_default")?,
        // `UI-01-06`: every menu button passes the empty string for the focused mesh.
        hover: None,
        pressed: Skin::load(loader, "ui_mainmenu_button_pressed")?,
        disabled: Skin::load(loader, "ui_mainmenu_button_disabled")?,
    });
    for planned in plan(addons) {
        let Some(action) = MenuAction::from_tag(planned.tag) else {
            continue;
        };
        screen.push(Widget::Button(Button {
            name: format!("btMenu{}", planned.tag),
            rect: planned.rect,
            skins: Arc::clone(&skins),
            // MOD-02-16: slot 4 carries OpenForce's literal label, not the Multiplayer string.
            caption: if action == MenuAction::CustomCampaigns {
                crate::own_text::tr(CUSTOM_CAMPAIGNS_LABEL).to_uppercase()
            } else {
                strings.get(planned.caption_id).to_uppercase()
            },
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action,
            tag: u32::from(planned.tag),
            enabled: planned.enabled,
            hint: planned.hint_id.map(|id| strings.get(id)),
        }));
    }
    if options.quickload {
        // One more pitch below the last created button, as if it were the next of the column.
        let rank = i32::try_from(plan(addons).len()).unwrap_or(0);
        screen.push(Widget::Button(Button {
            name: QUICKLOAD_NAME.to_string(),
            rect: Rect::new(
                BUTTON_X,
                BUTTON_Y0 + BUTTON_PITCH * rank,
                BUTTON_W,
                BUTTON_H,
            ),
            skins: Arc::clone(&skins),
            caption: crate::own_text::tr(QUICKLOAD_LABEL).to_uppercase(),
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action: MenuAction::Quickload,
            tag: u32::from(QUICKLOAD_TAG),
            enabled: true,
            hint: None,
        }));
    }
    if let Some(text) = &options.version_label {
        screen.push(Widget::Label(Label {
            name: "Version".to_string(),
            rect: Rect::new(
                VERSION_LABEL_POS.0,
                VERSION_LABEL_POS.1,
                VERSION_LABEL_SIZE.0,
                VERSION_LABEL_SIZE.1,
            ),
            text: text.clone(),
            font: LABEL_FONT,
            align: Align::Right,
            colour: VERSION_LABEL_INK,
        }));
    }
    crate::mod_layout::apply_registered(&mut screen);
    Ok(screen)
}

/// The screen's name, the first segment of every path (`UiStartMenu.buttons.btMenu0`).
pub const SCREEN_NAME: &str = "UiStartMenu";
/// The group that holds the buttons (UI-TREE-09).
pub const GROUP_BUTTONS: &str = "buttons";
/// The background's name path below the root.
pub const BACKGROUND: &str = "Background";
/// The version label's name path below the root.
pub const VERSION: &str = "Version";

/// The path of a button below the root: `buttons.btMenu<tag>`.
pub fn button_path(tag: u8) -> String {
    format!("{GROUP_BUTTONS}.btMenu{tag}")
}

/// The layout table of the screen (UI-TREE-02): every constant above as a row.
pub fn layout(addons: AddOns, options: &MainMenuOptions) -> LayoutTable {
    let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
    let mut table = LayoutTable::new()
        .row(BACKGROUND, canvas)
        .row(GROUP_BUTTONS, canvas);
    let planned = plan(addons);
    for p in &planned {
        table.insert(&button_path(p.tag), p.rect);
    }
    if options.quickload {
        let rank = i32::try_from(planned.len()).unwrap_or(0);
        table.insert(
            &button_path(QUICKLOAD_TAG),
            Rect::new(
                BUTTON_X,
                BUTTON_Y0 + BUTTON_PITCH * rank,
                BUTTON_W,
                BUTTON_H,
            ),
        );
    }
    if options.version_label.is_some() {
        table.insert(
            VERSION,
            Rect::new(
                VERSION_LABEL_POS.0,
                VERSION_LABEL_POS.1,
                VERSION_LABEL_SIZE.0,
                VERSION_LABEL_SIZE.1,
            ),
        );
    }
    table
}

/// [`build`] as a widget tree (UI-TREE-09): the same pictures, rectangles from [`layout`], the
/// buttons grouped under `buttons`. A registered mod layout is applied to the tree.
pub fn build_tree(
    loader: &mut AssetLoader,
    strings: &UiStrings,
    addons: AddOns,
    options: &MainMenuOptions,
) -> R<Tree<MenuAction>> {
    let mut tree = Tree::with_layout(SCREEN_NAME, layout(addons, options));
    let root = tree.root();
    let background = Skin::load(loader, addons.background_mesh())?;
    let skins = Arc::new(ButtonSkins {
        normal: Skin::load(loader, "ui_mainmenu_button_default")?,
        // `UI-01-06`: every menu button passes the empty string for the focused mesh.
        hover: None,
        pressed: Skin::load(loader, "ui_mainmenu_button_pressed")?,
        disabled: Skin::load(loader, "ui_mainmenu_button_disabled")?,
    });
    let refuse =
        |e: crate::tree::TreeError| sf_render::err(sf_render::ErrorKind::Schema, e.to_string());
    tree.add(root, BACKGROUND, Kind::Image(background))
        .map_err(refuse)?;
    let group = tree.add_group(root, GROUP_BUTTONS).map_err(refuse)?;
    let spec =
        |caption: String, action: MenuAction, enabled: bool, tip: Option<String>| ButtonSpec {
            skins: Arc::clone(&skins),
            caption,
            font: BUTTON_FONT,
            colour: CAPTION_COLOUR,
            action,
            tag: u32::from(action.tag()),
            enabled,
            tip,
        };
    for planned in plan(addons) {
        let Some(action) = MenuAction::from_tag(planned.tag) else {
            continue;
        };
        // MOD-02-16: slot 4 carries OpenForce's literal label, not the Multiplayer string.
        let caption = if action == MenuAction::CustomCampaigns {
            crate::own_text::tr(CUSTOM_CAMPAIGNS_LABEL).to_uppercase()
        } else {
            strings.get(planned.caption_id).to_uppercase()
        };
        let tip = planned.hint_id.map(|id| strings.get(id));
        tree.add_button(
            group,
            &format!("btMenu{}", planned.tag),
            spec(caption, action, planned.enabled, tip),
        )
        .map_err(refuse)?;
    }
    if options.quickload {
        tree.add_button(
            group,
            &format!("btMenu{QUICKLOAD_TAG}"),
            spec(
                crate::own_text::tr(QUICKLOAD_LABEL).to_uppercase(),
                MenuAction::Quickload,
                true,
                None,
            ),
        )
        .map_err(refuse)?;
    }
    if let Some(text) = &options.version_label {
        tree.add(
            root,
            VERSION,
            Kind::text(text.clone(), LABEL_FONT, Align::Right, VERSION_LABEL_INK),
        )
        .map_err(refuse)?;
    }
    crate::mod_layout::apply_registered_tree(&mut tree);
    Ok(tree)
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-09 acceptance for the main menu: the tree equals the legacy screen in pixels (whole
    //! and after each partial repaint), in what every pixel hits, and the quickload hiding.
    use super::*;
    use crate::tree::equiv::*;

    fn options() -> MainMenuOptions {
        MainMenuOptions {
            version_label: Some("openforce 0.1.99 (proof)".into()),
            quickload: true,
        }
    }

    const ADDONS: [AddOns; 2] = [
        AddOns::BOTH,
        AddOns {
            addon1: false,
            addon2: true,
        },
    ];

    #[test]
    fn the_menu_tree_draws_the_legacy_pixels() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for addons in ADDONS {
            let legacy = build(&mut loader, &strings, addons, &options()).unwrap();
            let tree = build_tree(&mut loader, &strings, addons, &options()).unwrap();
            assert_eq!(tree.len(), legacy.widgets().len() + 2, "root + group");
            assert_same_pixels("main menu", &mut loader, &tree, &legacy);
        }
    }

    #[test]
    fn the_menu_tree_repaints_in_parts_and_hides_quickload_like_the_legacy_screen() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let addons = AddOns::BOTH;
        let mut legacy = build(&mut loader, &strings, addons, &options()).unwrap();
        let mut tree = build_tree(&mut loader, &strings, addons, &options()).unwrap();
        let b0 = centre(&tree, &button_path(0));
        let b3 = centre(&tree, &button_path(3));
        let b7 = centre(&tree, &button_path(7));
        let q = centre(&tree, &button_path(QUICKLOAD_TAG));
        let script = [
            (b0, 0),
            (b0, 1),
            (b0, 2),
            (b3, 0),
            (b3, 1),
            ((700, 700), 0),
            (b3, 0),
            (b3, 2),
            (b7, 1),
            (q, 0),
            (b7, 2),
            ((5, 5), 0),
        ];
        let partial =
            assert_partial_repaints("main menu", &mut loader, &mut tree, &mut legacy, &script);
        assert!(partial >= 10, "repaints in parts ({partial} of 12)");
        // The app hides Quickload while there is no save: one node, one small repaint.
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let scale = crate::skin::UiScale::filling(w, h);
        let mut kept = tree_picture(&tree, &fonts, w, h);
        // A new font set measures every node once (that draw is whole).
        assert_eq!(tree.take_damage(&fonts, scale), None);
        let id = tree.id(&button_path(QUICKLOAD_TAG)).unwrap();
        assert!(tree.set_hidden(id, true));
        legacy.set_hidden_where(|n| n == QUICKLOAD_NAME, true);
        let damage = tree.take_damage(&fonts, scale).expect("a partial repaint");
        assert!(!damage.is_empty() && damage.len() <= 2, "{damage:?}");
        tree.repaint(&mut kept, &fonts, scale, &damage, BLACK);
        let diff = crate::tree::verify::compare(&kept, &legacy_picture(&legacy, &fonts, w, h));
        assert_eq!(diff.unwrap().differing, 0);
        assert!(tree.hit(q.0, q.1).is_none(), "a hidden button is not hit");
    }

    #[test]
    fn every_pixel_hits_the_same_button_with_the_same_tip() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for addons in ADDONS {
            let legacy = build(&mut loader, &strings, addons, &options()).unwrap();
            let tree = build_tree(&mut loader, &strings, addons, &options()).unwrap();
            assert_same_hits("main menu", &tree, &legacy);
        }
    }

    #[test]
    fn the_paths_are_grouped_and_a_flat_legacy_name_still_finds_its_node() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let tree = build_tree(&mut loader, &strings, AddOns::BOTH, &options()).unwrap();
        for tag in 0..=QUICKLOAD_TAG {
            let grouped = tree.id(&format!("UiStartMenu.buttons.btMenu{tag}"));
            assert!(grouped.is_some(), "tag {tag}");
            assert_eq!(
                tree.id(&format!("btMenu{tag}")),
                grouped,
                "legacy flat name"
            );
        }
        assert!(tree.find("Background").is_some() && tree.find("Version").is_some());
        let table = tree.layout_table();
        assert_eq!(table.get("buttons.btMenu0").unwrap().y, 140);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UI-01-137 (STUBS-017): the version label's right edge is the engine's anchor x = 1022 and
    /// it sits on the canvas's bottom edge, as in the original's screenshot - not at the top.
    #[test]
    fn the_version_label_sits_at_the_bottom_right_edge() {
        let (x, y) = VERSION_LABEL_POS;
        let (w, h) = VERSION_LABEL_SIZE;
        assert_eq!(x + w as i32, 1022);
        assert!(
            y > CANVAS_HEIGHT as i32 / 2,
            "bottom half, not the top edge"
        );
        assert!(
            y + h as i32 <= CANVAS_HEIGHT as i32,
            "kept whole on the canvas"
        );
    }

    fn ys(addons: AddOns) -> Vec<(u8, i32)> {
        plan(addons).iter().map(|b| (b.tag, b.rect.y)).collect()
    }

    #[test]
    fn with_both_addons_the_buttons_sit_where_the_spec_says() {
        assert_eq!(
            ys(AddOns::BOTH),
            vec![
                (0, 140),
                (1, 184),
                (2, 228),
                (3, 272),
                (4, 316),
                (5, 360),
                (6, 404),
                (7, 448)
            ]
        );
        for b in plan(AddOns::BOTH) {
            assert_eq!((b.rect.x, b.rect.w, b.rect.h), (109, 227, 36));
            assert!(b.enabled);
        }
    }

    #[test]
    fn hidden_buttons_leave_no_gap() {
        // Base game: tags 0, 4, 5, 6, 7 only, packed from y = 140.
        assert_eq!(
            ys(AddOns::NONE),
            vec![(0, 140), (4, 184), (5, 228), (6, 272), (7, 316)]
        );
        // Add-on 1 only: tag 2 is the only one missing.
        let only1 = AddOns {
            addon1: true,
            addon2: false,
        };
        let tags: Vec<u8> = plan(only1).iter().map(|b| b.tag).collect();
        assert_eq!(tags, vec![0, 1, 3, 4, 5, 6, 7]);
        assert_eq!(ys(only1).last(), Some(&(7, 140 + 44 * 6)));
    }

    #[test]
    fn the_aryn_button_is_disabled_with_a_hint_when_only_addon_2_is_present() {
        let only2 = AddOns {
            addon1: false,
            addon2: true,
        };
        let p = plan(only2);
        let aryn = p.iter().find(|b| b.tag == 1).unwrap();
        assert!(!aryn.enabled);
        assert_eq!(aryn.hint_id, Some(0x1D8D));
        assert!(p.iter().filter(|b| b.tag != 1).all(|b| b.enabled));
    }

    #[test]
    fn tags_map_to_the_process_state_actions_and_back() {
        use Campaign::*;
        let table = [
            (0, MenuAction::StartCampaign(OrderOfDawn)),
            (1, MenuAction::StartCampaign(BreathOfWinter)),
            (2, MenuAction::StartCampaign(ShadowOfThePhoenix)),
            (3, MenuAction::FreeGame),
            (4, MenuAction::CustomCampaigns),
            (5, MenuAction::Options),
            (6, MenuAction::Credits),
            (7, MenuAction::Quit),
        ];
        for (tag, action) in table {
            assert_eq!(MenuAction::from_tag(tag), Some(action));
            assert_eq!(action.tag(), tag);
            assert!(caption_id(tag).is_some());
        }
        assert_eq!(
            MenuAction::from_tag(9),
            None,
            "9.. are developer test starts"
        );
        assert_eq!(caption_id(9), None);
        // Tag 8 is OpenForce's Quickload: no engine caption, its own label.
        assert_eq!(MenuAction::from_tag(8), Some(MenuAction::Quickload));
        assert_eq!(MenuAction::Quickload.tag(), 8);
        assert_eq!(caption_id(8), None);
        assert!(!is_created(8, AddOns::BOTH), "the engine plan never has it");
    }

    #[test]
    fn caption_ids_are_the_spec_values() {
        let ids: Vec<u16> = (0..8).filter_map(caption_id).collect();
        assert_eq!(
            ids,
            vec![0x1979, 0x1BBF, 0x1CB8, 0x1BC0, 0x197A, 0x197B, 0x1B6E, 0x1166]
        );
    }
}
