// SPDX-License-Identifier: GPL-3.0-or-later
//! The LAN mod warning screen (MODREPO-01-141; owner 2026-12-20): a gameplay mod difference
//! between host and joiner is a WARNING the player may override, not a hard refusal. The screen
//! lists the differing gameplay mods (missing, other version, extra, order differs, not
//! available) and the options of one mod that differ, and offers **Fix mods in setup**, **Join anyway** (the game may go out of sync)
//! and **Back**.
//!
//! The diff is computed locally from the two lists (MODREPO-01-141); this module holds no
//! network code and knows nothing of `sf-net`'s wire format (it takes plain lists).

use std::sync::Arc;

use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::charcreate::{trio, BUTTON_FONT, GOLD, LABEL_FONT};
use crate::skin::Skin;
use crate::text::FontSet;
use crate::tree::{ButtonSpec, Kept, Kind, LayoutTable, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::Align;

/// One mod as the diff sees it (already lowered to text by the app).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanMod {
    pub id: String,
    pub version: String,
    /// The per-mod `mod_hash` (16 lower-case hex digits).
    pub mod_hash: String,
    /// The package's SHA-256 (64 lower-case hex digits), when the host has one.
    pub sha256: Option<String>,
    /// The repository id, when the host got it from a repository.
    pub repo: Option<String>,
    /// Enabled, but changes nothing as its options stand (MODREPO-01-162).
    pub inert: bool,
    /// The options that change the game, with their values.
    pub options: Vec<(String, i32)>,
}

/// One option of a mod both sides have, with different values (MODREPO-01-162). `None`: that side's
/// mod does not know the option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionDiff {
    pub mod_id: String,
    pub key: String,
    pub host: Option<i32>,
    pub local: Option<i32>,
}

/// One side's gameplay mod list in load order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanModList {
    /// 16 lower-case hex digits (folded LAN identity).
    pub set_hash: String,
    pub mods: Vec<LanMod>,
}

/// The local diff of two gameplay lists (MODREPO-01-141).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModDiff {
    /// Host has, joiner has not.
    pub missing: Vec<LanMod>,
    /// Same id, a different version or `mod_hash`: (host's, joiner's).
    pub other_version: Vec<(LanMod, LanMod)>,
    /// Joiner has, host has not (will be switched off).
    pub extra: Vec<LanMod>,
    /// The shared mods are in another load order.
    pub order_differs: bool,
    /// Host entries without a sha256 and without a match here: "ask the host for it".
    pub not_available: Vec<LanMod>,
    /// The options that differ in the mods both have, by mod in the host's order, then by key.
    pub options: Vec<OptionDiff>,
}

impl ModDiff {
    /// No difference at all: the mods already match the host's.
    pub fn matches(&self) -> bool {
        self.missing.is_empty()
            && self.other_version.is_empty()
            && self.extra.is_empty()
            && !self.order_differs
            && self.options.is_empty()
    }
}

/// The options of one mod whose values differ. An option one side does not know counts there as
/// off, so it differs only while the other side has it on.
fn option_diffs(host: &LanMod, local: &LanMod) -> Vec<OptionDiff> {
    let value = |m: &LanMod, key: &str| m.options.iter().find(|o| o.0 == key).map(|o| o.1);
    let keys: std::collections::BTreeSet<&String> = host
        .options
        .iter()
        .chain(&local.options)
        .map(|(key, _)| key)
        .collect();
    keys.into_iter()
        .map(|key| OptionDiff {
            mod_id: host.id.clone(),
            key: key.clone(),
            host: value(host, key),
            local: value(local, key),
        })
        .filter(|d| d.host.unwrap_or(0) != d.local.unwrap_or(0))
        .collect()
}

/// Compute the warning's diff from the host's list and the joiner's gameplay list (MODREPO-01-141).
pub fn diff(host: &LanModList, local: &LanModList) -> ModDiff {
    let mut out = ModDiff::default();
    for host_mod in &host.mods {
        match local.mods.iter().find(|m| m.id == host_mod.id) {
            // It changes nothing at the host, so nothing is missing here.
            None if host_mod.inert => {}
            None => {
                out.missing.push(host_mod.clone());
                if host_mod.sha256.is_none() {
                    out.not_available.push(host_mod.clone());
                }
            }
            Some(local_mod) if local_mod.inert && host_mod.inert => {}
            Some(local_mod) => {
                out.options.extend(option_diffs(host_mod, local_mod));
                if local_mod.version != host_mod.version || local_mod.mod_hash != host_mod.mod_hash
                {
                    out.other_version
                        .push((host_mod.clone(), local_mod.clone()));
                }
            }
        }
    }
    for local_mod in &local.mods {
        if !local_mod.inert && !host.mods.iter().any(|m| m.id == local_mod.id) {
            out.extra.push(local_mod.clone());
        }
    }
    // The order of the host's entries that are present locally, compared with the local order
    // of those same ids; a mod that changes nothing on one side has no place in the order.
    let shared = |of: &LanModList, other: &LanModList| -> Vec<String> {
        of.mods
            .iter()
            .filter(|m| !m.inert && other.mods.iter().any(|o| o.id == m.id && !o.inert))
            .map(|m| m.id.clone())
            .collect()
    };
    out.order_differs = shared(host, local) != shared(local, host);
    out
}

/// The lines the warning screen lists, already translated by `own_text` in the app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanModsTexts {
    pub title: String,
    pub warning: String,
    /// Section headings and rows, one line each (plain text, MODREPO-01-05).
    pub lines: Vec<String>,
}

/// What a click on the screen asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LanModsAction {
    /// Write `handover.json`, start the setup at the handover and quit the game.
    FixMods,
    /// Join the host anyway (the game may go out of sync).
    JoinAnyway,
    /// Return to the join screen.
    Back,
}

/// The warning screen's name (the first segment of its layout paths).
pub const SCREEN_NAME: &str = "UiLanMods";
/// The button captions (ours; translated by `own_text`).
pub const FIX_LABEL: &str = "Fix mods in setup";
pub const JOIN_ANYWAY_LABEL: &str = "Join anyway";
pub const BACK_LABEL: &str = "Back";
/// The heading of the differing options, a side that does not know the option, and the way out.
pub const OPTIONS_DIFFER: &str = "Different options";
pub const OPTION_UNKNOWN: &str = "unknown";
pub const OPTIONS_HINT: &str = "Set them alike in Options > Mods, then restart the game.";

/// The canvas rectangle of the pre-game frame (`ui_bgr_pregame_border`'s own size).
const FRAME_RECT: Rect = Rect {
    x: 11,
    y: 6,
    w: 1008,
    h: 757,
};
/// The inner settings panel's top edge on the canvas (it is centred horizontally). It is the
/// same dark inner frame the options and network screens use, so the warning's text never sits
/// directly on the bright landscape.
const PANEL_TOP: i32 = 50;
/// The gap between the frame's edge and the panel's content (the options panel's left margin).
const PANEL_MARGIN: i32 = 35;
/// The title, the warning line and the first diff line, relative to the panel's top edge.
const TITLE_Y: i32 = 26;
const WARNING_Y: i32 = 64;
const LINES_Y: i32 = 104;
const LINE_PITCH: i32 = 24;
/// The gap between the two action buttons and the panel's foot margin.
const BUTTON_GAP: i32 = 24;
const BUTTON_BOTTOM: i32 = 24;
/// The Back arrow's place on the canvas (below the panel, in the frame's lower-left corner).
const BACK_AT: (i32, i32) = (54, 687);
/// The most lines drawn (the rest are summarised by the app in the last line).
pub const MAX_LINES: usize = 15;

/// Where the three buttons sit, in canvas pixels: Fix and Join side by side, sized to the wide
/// gold button art and centred in the panel; Back the arrow button in the frame's corner.
fn place_buttons(panel: Rect, button: (u32, u32), back: (u32, u32)) -> (Rect, Rect, Rect) {
    let (bw, bh) = button;
    let group_w = 2 * bw as i32 + BUTTON_GAP;
    let fix_x = panel.x + (panel.w as i32 - group_w) / 2;
    let y = panel.y + panel.h as i32 - bh as i32 - BUTTON_BOTTOM;
    let fix = Rect::new(fix_x, y, bw, bh);
    let join = Rect::new(fix_x + bw as i32 + BUTTON_GAP, y, bw, bh);
    let arrow = Rect::new(BACK_AT.0, BACK_AT.1, back.0, back.1);
    (fix, join, arrow)
}

/// The LAN mod warning screen: a widget tree over the pre-game landscape.
pub struct LanModsPanel {
    kept: Kept<LanModsAction>,
    title: String,
    warning: String,
    lines: Vec<String>,
}

impl LanModsPanel {
    /// Build the screen over the install's art.
    pub fn new(loader: &mut AssetLoader, texts: &LanModsTexts) -> R<Self> {
        let background = Skin::load(loader, "ui_bgr_pregame_landscape_bg")?;
        let frame = Skin::load(loader, "ui_bgr_pregame_border")?;
        let shade = Skin::load(loader, "ui_bgr_pregame_border_transparency")?;
        let panel = Skin::load(loader, "ui_bgr_options_border")?;
        let panel_shade = Skin::load(loader, "ui_bgr_options_border_transparency")?;
        let gold = trio(loader, "ui_mainmenu_button")?;
        let back = trio(loader, "ui_btn_nav_back")?;
        let title = texts.title.clone();
        let warning = texts.warning.clone();
        let lines: Vec<String> = texts.lines.iter().take(MAX_LINES).cloned().collect();
        let (pw, ph) = panel.size();
        let panel_rect = Rect::new(
            (i32::try_from(CANVAS_WIDTH).unwrap_or(1024) - i32::try_from(pw).unwrap_or(0)) / 2,
            PANEL_TOP,
            pw,
            ph,
        );
        let (fix_rect, join_rect, back_rect) =
            place_buttons(panel_rect, gold.normal.size(), back.normal.size());
        let layout = Self::layout(&lines, panel_rect, fix_rect, join_rect, back_rect);
        let refuse =
            |e: crate::tree::TreeError| sf_render::err(sf_render::ErrorKind::Schema, e.to_string());
        let mut tree = Tree::with_layout(SCREEN_NAME, layout);
        let root = tree.root();
        tree.add(root, "Background", Kind::Image(background))
            .map_err(refuse)?;
        let shade_id = tree
            .add(root, "imgFrameShade", Kind::Image(shade))
            .map_err(refuse)?;
        tree.set_opacity(shade_id, 128);
        tree.add(root, "imgFrame", Kind::Image(frame))
            .map_err(refuse)?;
        let panel_shade_id = tree
            .add(root, "imgPanelShade", Kind::Image(panel_shade))
            .map_err(refuse)?;
        tree.set_opacity(panel_shade_id, 128);
        tree.add(root, "imgPanel", Kind::Image(panel))
            .map_err(refuse)?;
        tree.add(
            root,
            "lbHeader_Main",
            Kind::text(title.to_uppercase(), LABEL_FONT, Align::Centre, GOLD),
        )
        .map_err(refuse)?;
        tree.add(
            root,
            "lbWarning",
            Kind::text(warning.clone(), LABEL_FONT, Align::Centre, [255, 246, 121]),
        )
        .map_err(refuse)?;
        let list = tree.add_group(root, "list").map_err(refuse)?;
        for (i, text) in lines.iter().enumerate() {
            tree.add(
                list,
                &format!("lbLine{i}"),
                Kind::text(text.clone(), LABEL_FONT, Align::Left, [255, 255, 255]),
            )
            .map_err(refuse)?;
        }
        let fix = ButtonSpec {
            skins: Arc::clone(&gold),
            caption: crate::own_text::tr(FIX_LABEL).to_uppercase(),
            font: BUTTON_FONT,
            colour: [0, 0, 0],
            action: LanModsAction::FixMods,
            tag: 950,
            enabled: true,
            tip: None,
        };
        let join = ButtonSpec {
            skins: Arc::clone(&gold),
            caption: crate::own_text::tr(JOIN_ANYWAY_LABEL).to_uppercase(),
            font: BUTTON_FONT,
            colour: [0, 0, 0],
            action: LanModsAction::JoinAnyway,
            tag: 951,
            enabled: true,
            tip: None,
        };
        let back = ButtonSpec {
            skins: back,
            caption: String::new(),
            font: BUTTON_FONT,
            colour: [255, 255, 255],
            action: LanModsAction::Back,
            tag: 952,
            enabled: true,
            tip: None,
        };
        tree.add_button(root, "btFix", fix).map_err(refuse)?;
        tree.add_button(root, "btJoinAnyway", join)
            .map_err(refuse)?;
        tree.add_button(root, "btBack", back).map_err(refuse)?;
        crate::mod_layout::apply_registered_tree(&mut tree);
        Ok(Self {
            kept: Kept::new(tree),
            title,
            warning,
            lines,
        })
    }

    /// The layout table with stable control names for `ui/layout/UiLanMods.json`.
    fn layout(lines: &[String], panel: Rect, fix: Rect, join: Rect, back: Rect) -> LayoutTable {
        let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        let mut table = LayoutTable::new()
            .row("Background", canvas)
            .row("imgFrameShade", FRAME_RECT)
            .row("imgFrame", FRAME_RECT)
            .row("imgPanelShade", panel)
            .row("imgPanel", panel)
            .row(
                "lbHeader_Main",
                Rect::new(panel.x, panel.y + TITLE_Y, panel.w, 20),
            )
            .row(
                "lbWarning",
                Rect::new(panel.x, panel.y + WARNING_Y, panel.w, 20),
            )
            .row("list", canvas)
            .row("btFix", fix)
            .row("btJoinAnyway", join)
            .row("btBack", back);
        let line_w = panel
            .w
            .saturating_sub(u32::try_from(2 * PANEL_MARGIN).unwrap_or(70));
        for i in 0..lines.len().min(MAX_LINES) {
            table.insert(
                &format!("list.lbLine{i}"),
                Rect::new(
                    panel.x + PANEL_MARGIN,
                    panel.y + LINES_Y + LINE_PITCH * i32::try_from(i).unwrap_or(0),
                    line_w,
                    22,
                ),
            );
        }
        table
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn warning(&self) -> &str {
        &self.warning
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn tree(&self) -> &Tree<LanModsAction> {
        self.kept.tree()
    }

    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<sf_render::gpu::Frame>> {
        self.kept.image(fonts, view)
    }

    pub fn pointer(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<LanModsAction> {
        self.kept.pointer(x, y, pressed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn m(id: &str, version: &str, mod_hash: &str, sha: Option<&str>) -> LanMod {
        LanMod {
            id: id.into(),
            version: version.into(),
            mod_hash: mod_hash.into(),
            sha256: sha.map(str::to_string),
            repo: None,
            inert: false,
            options: Vec::new(),
        }
    }

    fn side(inert: bool, options: &[(&str, i32)]) -> LanModList {
        LanModList {
            set_hash: String::new(),
            mods: vec![LanMod {
                inert,
                options: options.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
                ..m("restored-content", "1", "0000000000000001", None)
            }],
        }
    }

    /// MODREPO-01-162: one mod on both sides with different options on - the option is named with
    /// both values; the same options in another order are no difference.
    #[test]
    fn modrepo_01_162_the_differing_option_is_named_with_both_values() {
        let host = side(
            false,
            &[("mage-war", 1), ("skerg-path", 0), ("versus-solo", 1)],
        );
        let same = side(
            false,
            &[("versus-solo", 1), ("mage-war", 1), ("skerg-path", 0)],
        );
        assert!(diff(&host, &same).matches());

        let local = side(
            false,
            &[("mage-war", 0), ("skerg-path", 1), ("versus-solo", 1)],
        );
        let d = diff(&host, &local);
        assert!(!d.matches());
        assert!(d.other_version.is_empty() && d.missing.is_empty() && d.extra.is_empty());
        let named: Vec<_> = d
            .options
            .iter()
            .map(|o| (o.mod_id.as_str(), o.key.as_str(), o.host, o.local))
            .collect();
        assert_eq!(
            named,
            vec![
                ("restored-content", "mage-war", Some(1), Some(0)),
                ("restored-content", "skerg-path", Some(0), Some(1)),
            ]
        );
    }

    /// MODREPO-01-162: an option the other side's mod does not know differs while it is on.
    #[test]
    fn modrepo_01_162_an_option_unknown_to_one_side_counts_as_off_there() {
        let host = side(false, &[("a", 1), ("new-on", 2), ("new-off", 0)]);
        let local = side(false, &[("a", 1), ("old-on", 1)]);
        let named: Vec<_> = diff(&host, &local)
            .options
            .into_iter()
            .map(|o| (o.key, o.host, o.local))
            .collect();
        assert_eq!(
            named,
            vec![
                ("new-on".to_string(), Some(2), None),
                ("old-on".to_string(), None, Some(1)),
            ]
        );
    }

    /// MODREPO-01-162: a mod with every option off on one side is there, not missing: the option is
    /// named. A mod the other side does not have is missing or extra only if it changes something.
    #[test]
    fn modrepo_01_162_a_mod_with_all_options_off_is_not_missing() {
        let (off, on) = (side(true, &[("wares", 0)]), side(false, &[("wares", 1)]));
        let d = diff(&on, &off);
        assert!(d.missing.is_empty() && d.extra.is_empty() && !d.order_differs);
        assert_eq!(d.options.len(), 1);
        let d = diff(&off, &on);
        assert!(d.missing.is_empty() && d.extra.is_empty());
        assert_eq!((d.options[0].host, d.options[0].local), (Some(0), Some(1)));

        let none = LanModList::default();
        assert!(diff(&off, &none).matches() && diff(&none, &off).matches());
        let missing = diff(&on, &none);
        assert_eq!((missing.missing.len(), missing.options.len()), (1, 0));
        let extra = diff(&none, &on);
        assert_eq!((extra.extra.len(), extra.options.len()), (1, 0));
    }

    /// MODREPO-01-141: all five categories, computed locally from the two gameplay lists.
    #[test]
    fn modrepo_01_141_diff_lists_missing_other_version_extra_order_and_not_available() {
        let host = LanModList {
            set_hash: "00000000000000aa".into(),
            mods: vec![
                m(
                    "core_lib",
                    "0.4.0",
                    "1111111111111111",
                    Some(&"a".repeat(64)),
                ),
                m("maps", "1.2.0", "2222222222222222", None),
                m("local_only", "1.0", "3333333333333333", None),
            ],
        };
        let local = LanModList {
            set_hash: "00000000000000bb".into(),
            mods: vec![
                m("maps", "1.1.0", "2222222222222220", None),
                m("my_visual", "2.0", "4444444444444444", None),
                m(
                    "core_lib",
                    "0.4.0",
                    "1111111111111111",
                    Some(&"a".repeat(64)),
                ),
            ],
        };
        let d = diff(&host, &local);
        assert_eq!(d.missing.len(), 1);
        assert_eq!(d.missing[0].id, "local_only");
        assert_eq!(d.not_available.len(), 1, "no sha256: ask the host for it");
        assert_eq!(d.not_available[0].id, "local_only");
        assert_eq!(d.other_version.len(), 1);
        assert_eq!(d.other_version[0].0.id, "maps");
        assert_eq!(d.extra.len(), 1);
        assert_eq!(d.extra[0].id, "my_visual");
        assert!(d.order_differs, "core_lib and maps are swapped");
        assert!(!d.matches());

        // Equal lists, even with a visual mod on only one side, match.
        let host = LanModList {
            set_hash: "0000000000000001".into(),
            mods: vec![m("a", "1", "0000000000000001", None)],
        };
        let visual_only = LanModList {
            set_hash: "0000000000000002".into(),
            mods: vec![
                m("a", "1", "0000000000000001", None),
                m("textures", "1", "0000000000000099", None),
            ],
        };
        assert!(diff(&host, &host).matches());
        let d = diff(&host, &visual_only);
        assert!(!d.matches());
        assert_eq!(
            d.extra.len(),
            1,
            "a gameplay difference still lists the extra"
        );
        // Two empty lists match (the plain game on both sides).
        assert!(diff(&LanModList::default(), &LanModList::default()).matches());
    }

    /// MODREPO-01-141 follow-up (owner 2026-12-21): the action buttons sit inside the inner
    /// panel, side by side and centred, with the Back arrow in the frame corner below it.
    #[test]
    fn modrepo_01_141_buttons_sit_inside_the_inner_panel() {
        let panel = Rect::new(69, 50, 886, 619);
        let (fix, join, back) = place_buttons(panel, (227, 36), (57, 50));
        for b in [fix, join] {
            assert!(b.x >= panel.x, "button starts inside the panel: {b:?}");
            assert!(
                b.x + b.w as i32 <= panel.x + panel.w as i32,
                "button ends inside the panel: {b:?}"
            );
            assert!(b.y >= panel.y, "button is below the panel top: {b:?}");
            assert!(
                b.y + b.h as i32 <= panel.y + panel.h as i32,
                "button is above the panel foot: {b:?}"
            );
        }
        assert_eq!(fix.y, join.y);
        assert!(
            fix.x + (fix.w as i32) < join.x,
            "the two buttons do not touch"
        );
        assert_eq!(
            fix.x - panel.x,
            panel.x + panel.w as i32 - (join.x + join.w as i32),
            "the pair is centred in the panel"
        );
        assert!(
            back.y >= panel.y + panel.h as i32,
            "the Back arrow stays in the frame's lower-left corner"
        );
    }
}
