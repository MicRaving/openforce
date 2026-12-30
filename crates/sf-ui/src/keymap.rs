// SPDX-License-Identifier: GPL-3.0-or-later
//! The key-binding table (INPUT-02-KEYS): every keyboard shortcut the original registers, as a
//! named [`Action`] with the keys it is bound to.
//!
//! The engine keeps its own global shortcut table (`CMnuScreen::AddGlobalShortcut`, 0x008fd4a0,
//! filled by `CUiMain` 0x009e7550 and `UiGameMenu` 0x00581af0) and matches an event against a
//! stored (modifier mask, key) pair with `0x00909cd0`: a "both" mask (`kMnu_kmSHIFT` 3,
//! `kMnu_kmCONTROL` 12) is satisfied by **either** of the two keys, an individual one exactly,
//! and no other modifier may be held. `INP_Keyboard`'s key code is the DirectInput scancode minus
//! one (`KC_*`, `TranslateKCtoDIK` 0x00af61c0), so `KC_Q` 0x0f is Q and `KC_F7` 0x40 is F7.
//!
//! Nothing in this module reads the simulation or the window: it is the table the game looks an
//! action up in and the options page edits. The app turns a physical key plus the held modifiers
//! into a [`Binding`] and asks [`KeyMap::action_of`].

use std::collections::BTreeMap;

use sf_render::LiveKey;

use crate::options::Settings;

/// The section the bindings are stored under in OpenForce's settings file.
pub const SECTION: &str = "Keys";

/// A key together with the modifiers that must be held when it is pressed (and no other
/// modifier).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Binding {
    pub key: LiveKey,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    /// The bare key.
    pub const fn key(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn ctrl(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: true,
            shift: false,
            alt: false,
        }
    }

    pub const fn shift(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: false,
            shift: true,
            alt: false,
        }
    }

    pub const fn alt(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: false,
            shift: false,
            alt: true,
        }
    }

    pub const fn ctrl_shift(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: true,
            shift: true,
            alt: false,
        }
    }

    /// Ctrl + Alt + key (round 25, the hero columns' hotkeys).
    pub const fn ctrl_alt(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: true,
            shift: false,
            alt: true,
        }
    }

    /// Shift + Alt + key (round 25).
    pub const fn shift_alt(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: false,
            shift: true,
            alt: true,
        }
    }

    /// Ctrl + Shift + Alt + key (round 25).
    pub const fn ctrl_shift_alt(key: LiveKey) -> Binding {
        Binding {
            key,
            ctrl: true,
            shift: true,
            alt: true,
        }
    }

    /// Whether the binding is the bare key `key` with no modifier (a control-group digit, say).
    pub fn is_plain(&self, key: LiveKey) -> bool {
        self.key == key && !self.ctrl && !self.shift && !self.alt
    }

    /// The text form, `Ctrl+Shift+L` or `F7` (the settings file and the options page).
    pub fn text(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("Ctrl+");
        }
        if self.shift {
            out.push_str("Shift+");
        }
        if self.alt {
            out.push_str("Alt+");
        }
        out.push_str(key_name(self.key));
        out
    }

    /// The text form as the options page draws it: the modifier and key words in the text language
    /// (`own_text`; the settings file keeps [`Binding::text`]).
    pub fn display(&self) -> String {
        use crate::own_text::tr;
        let mut out = String::new();
        if self.ctrl {
            out.push_str(&tr("Ctrl"));
            out.push('+');
        }
        if self.shift {
            out.push_str(&tr("Shift"));
            out.push('+');
        }
        if self.alt {
            out.push_str(&tr("Alt"));
            out.push('+');
        }
        out.push_str(&tr(key_name(self.key)));
        out
    }

    /// Parse the text form back; `None` for anything unrecognised.
    pub fn parse(text: &str) -> Option<Binding> {
        let mut out = Binding::key(LiveKey::Escape);
        let mut seen = false;
        let mut parts: Vec<&str> = text.split('+').collect();
        let key = parts.pop()?;
        out.key = parse_key(key.trim())?;
        for p in parts {
            match p.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => out.ctrl = true,
                "shift" => out.shift = true,
                "alt" => out.alt = true,
                "" => {}
                _ => return None,
            }
            seen = true;
        }
        let _ = seen;
        Some(out)
    }
}

/// What a key does, by name. The list is the original's own set (INPUT-02-KEYS), in the order the
/// options page shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    /// W / cursor up: scroll the view forward (walk forward in the close-up).
    CameraPanForward,
    CameraPanBack,
    CameraPanLeft,
    CameraPanRight,
    /// Q / Del: turn the view left.
    CameraRotateLeft,
    /// E / End: turn the view right.
    CameraRotateRight,
    /// R / Pg Up: zoom in.
    CameraZoomIn,
    /// F / Pg Dn: zoom out.
    CameraZoomOut,
    /// T / Home: set the view's heading to north.
    CameraNorth,
    /// Numpad 0: in the shoulder view, lock the forward walk on (the avatar walks on with no key
    /// held); pressing it again, or releasing a forward/back key, unlocks (INPUT-02-07).
    CameraWalkLock,
    /// I: open or close the inventory.
    ToggleInventory,
    /// M: select the player's monument.
    ToggleMonument,
    /// C: stop the selection where it stands.
    SelectionStop,
    /// H: hold position.
    SelectionHold,
    /// P: pause the game.
    TogglePause,
    /// F7: quicksave.
    Quicksave,
    /// F9: quickload.
    Quickload,
    /// F12: open the save menu.
    OpenSaveMenu,
    /// F10: open the load menu (ours: the original has no load key; the port's scenarios use
    /// F10, and the pre-game load list has its own button).
    OpenLoadMenu,
    /// F1: select the avatar.
    SelectAvatar,
    /// F2..F6: select the hero of that quick-bar place.
    SelectHero(u8),
    /// Tab: cycle the strongest enemy in view.
    SelectStrongestEnemy,
    /// Space: jump to the fight.
    WatchFight,
    /// X: a signal on the minimap.
    MinimapSignal,
    /// L: the multiplayer player list.
    TogglePlayerList,
    /// K: destroy the player's own selected figures.
    KillSelection,
    /// Alt (ours, UI-01-43): while held, the health bars of the figures the original lets the
    /// select tool see (another player's figures) show, whatever the `HealthBars` level says.
    /// The original's own key: the select tool's pass 0x00A3F050 tests the modifier word for
    /// `0x30`, the two Alt bits (INPUT-02-02). A binding like any other, so the Controls page can
    /// move it.
    RevealHealthBars,
    /// Shift + n: add the group to the selection, or remove it when it already is all of it.
    GroupToggle(u8),
    /// Alt + 1..0 (ours, idea from the HotbarKeys mod): press spell-bar slot n as a click does.
    SpellSlot(u8),
    /// Alt + Numpad 1..0 (ours, round 25): press cell n of the quick bar's **avatar column**
    /// (the spells for the selected figure), mapped back from the shown row to the memory slot
    /// as a click does. Rows 1..10 are the avatar's ten memory slots; the bar's grid has 12
    /// rows and the avatar's page fills ten, so rows 11 and 12 never show a spell.
    TargetSpell(u8),
    /// Ctrl+Alt / Shift+Alt / Ctrl+Shift+Alt + digit or Numpad 1..3 (ours, round 25): press cell
    /// `row` of hero place `place`'s **quick-bar column** (HUD columns 2..6), casting with that
    /// hero as the bar's click does (`Game::arm_hero_spell`).
    HeroSpell {
        place: u8,
        row: u8,
    },
    /// B (ours, UICOMB-4): open or close the global build menu, as its HUD button does (the
    /// original HUD has no global build menu and so no key; the button's rule applies: only while
    /// the player has a worker and the `GlobalBuildMenu` row is on).
    ToggleBuildMenu,
    /// Ours (FORMATION-01-10): dissolve the selection's formation, as a right click on the
    /// formation button does. No default key.
    DissolveFormation,
    /// Numpad minus, plus and star (ours, CORE-01-15): one step slower, one step faster,
    /// back to 1x. Single player only.
    GameSpeedSlower,
    GameSpeedFaster,
    GameSpeedNormal,
    /// Ctrl + Shift + L: write every shortcut to `%sShortcutList.txt`.
    DebugSaveShortcutList,
    /// Shift + F12: a screenshot without the UI.
    DebugScreenshot,
    /// Ctrl + P: a print screen.
    DebugPrintScreen,
    /// Alt + F11: toggle the extended tooltips.
    DebugTooltips,
    /// Ctrl + Y: teleport the avatar.
    DebugTeleportAvatar,
    /// Ctrl + Numpad Enter: toggle the debug mode.
    DebugToggleMode,
}

/// Whether an action belongs to the plain game or to the debug set (`AllowShortcutDebug`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Game,
    Debug,
}

/// One action and its keys.
pub struct Info {
    pub action: Action,
    /// The stable name in the settings file.
    pub name: &'static str,
    /// The label on the options page (ours; the engine has no such page in v1.66).
    pub label: &'static str,
    pub defaults: &'static [Binding],
    pub scope: Scope,
}

use sf_render::LiveKey::*;

const fn b(key: LiveKey) -> Binding {
    Binding::key(key)
}

/// Every action, with the keys the original binds it to. The camera keys are the `CUiGame` key
/// handler 0x0099fea0 (its codes are the engine's `KC_*`), the shortcuts `CUiMain` 0x009e7550 and
/// `CAppMenu`'s `UiGameMenu` 0x00581af0, and the debug chords 0x0058efc0 / `UiGameMenu.lua`.
pub const ACTIONS: &[Info] = &[
    Info {
        action: Action::CameraPanForward,
        name: "CameraPanForward",
        label: "Scroll forward",
        defaults: &[b(W), b(Up)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraPanBack,
        name: "CameraPanBack",
        label: "Scroll back",
        defaults: &[b(S), b(Down)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraPanLeft,
        name: "CameraPanLeft",
        label: "Scroll left",
        defaults: &[b(A), b(Left)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraPanRight,
        name: "CameraPanRight",
        label: "Scroll right",
        defaults: &[b(D), b(Right)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraRotateLeft,
        name: "CameraRotateLeft",
        label: "Turn view left",
        defaults: &[b(Q), b(Delete)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraRotateRight,
        name: "CameraRotateRight",
        label: "Turn view right",
        defaults: &[b(E), b(End)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraZoomIn,
        name: "CameraZoomIn",
        label: "Zoom in",
        defaults: &[b(R), b(PageUp)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraZoomOut,
        name: "CameraZoomOut",
        label: "Zoom out",
        defaults: &[b(F), b(PageDown)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraNorth,
        name: "CameraNorth",
        label: "Camera north",
        defaults: &[b(T), b(Home)],
        scope: Scope::Game,
    },
    Info {
        action: Action::CameraWalkLock,
        name: "CameraWalkLock",
        label: "Walk lock (shoulder view)",
        defaults: &[b(Numpad(0))],
        scope: Scope::Game,
    },
    Info {
        action: Action::ToggleInventory,
        name: "ToggleInventory",
        label: "Inventory",
        defaults: &[b(I)],
        scope: Scope::Game,
    },
    Info {
        action: Action::ToggleMonument,
        name: "ToggleMonument",
        label: "Monument",
        defaults: &[b(M)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectionStop,
        name: "SelectionStop",
        label: "Stop",
        defaults: &[b(C)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectionHold,
        name: "SelectionHold",
        label: "Hold position",
        defaults: &[b(H)],
        scope: Scope::Game,
    },
    Info {
        action: Action::TogglePause,
        name: "TogglePause",
        label: "Pause",
        defaults: &[b(P)],
        scope: Scope::Game,
    },
    Info {
        action: Action::Quicksave,
        name: "Quicksave",
        label: "Quicksave",
        // `KC_F7` 0x40 ("quicksave", `CUiMain` 0x009e7550). F5 is NOT a quicksave alias: the
        // original binds F5 to hero 4 (below).
        defaults: &[b(F7)],
        scope: Scope::Game,
    },
    Info {
        action: Action::Quickload,
        name: "Quickload",
        label: "Quickload",
        // `KC_F9` 0x42.
        defaults: &[b(F9)],
        scope: Scope::Game,
    },
    Info {
        action: Action::OpenSaveMenu,
        name: "OpenSaveMenu",
        label: "Save menu",
        // `KC_F12` 0x55 ("open save menu").
        defaults: &[b(F12)],
        scope: Scope::Game,
    },
    Info {
        action: Action::OpenLoadMenu,
        name: "OpenLoadMenu",
        label: "Load menu",
        defaults: &[b(F10)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectAvatar,
        name: "SelectAvatar",
        label: "Select avatar",
        defaults: &[b(F1)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectHero(0),
        name: "SelectHero1",
        label: "Select hero 1",
        defaults: &[b(F2)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectHero(1),
        name: "SelectHero2",
        label: "Select hero 2",
        defaults: &[b(F3)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectHero(2),
        name: "SelectHero3",
        label: "Select hero 3",
        defaults: &[b(F4)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectHero(3),
        name: "SelectHero4",
        label: "Select hero 4",
        defaults: &[b(F5)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectHero(4),
        name: "SelectHero5",
        label: "Select hero 5",
        defaults: &[b(F6)],
        scope: Scope::Game,
    },
    Info {
        action: Action::SelectStrongestEnemy,
        name: "SelectStrongestEnemy",
        label: "Strongest enemy",
        defaults: &[b(Tab)],
        scope: Scope::Game,
    },
    Info {
        action: Action::WatchFight,
        name: "WatchFight",
        label: "Jump to battle",
        defaults: &[b(Space)],
        scope: Scope::Game,
    },
    Info {
        action: Action::MinimapSignal,
        name: "MinimapSignal",
        label: "Minimap signal",
        defaults: &[b(X)],
        scope: Scope::Game,
    },
    Info {
        action: Action::TogglePlayerList,
        name: "TogglePlayerList",
        label: "Player list",
        defaults: &[b(L)],
        scope: Scope::Game,
    },
    Info {
        action: Action::KillSelection,
        name: "KillSelection",
        label: "Destroy own units",
        defaults: &[b(K)],
        scope: Scope::Game,
    },
    Info {
        action: Action::RevealHealthBars,
        name: "RevealHealthBars",
        label: "Health bars (hold)",
        // The select tool's own modifier: the two Alt bits of the cursor event's word
        // (0x00A3F050 tests `& 0x30`, kMnu_kmALT | kMnu_kmALT_R). A modifier-only binding: the
        // game reads it while the key is held (the `HealthBars` row's "On key" level).
        defaults: &[b(Alt)],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(0),
        name: "GroupToggle1",
        label: "Toggle group 1",
        defaults: &[Binding::shift(Digit(1)), Binding::shift(Numpad(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(1),
        name: "GroupToggle2",
        label: "Toggle group 2",
        defaults: &[Binding::shift(Digit(2)), Binding::shift(Numpad(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(2),
        name: "GroupToggle3",
        label: "Toggle group 3",
        defaults: &[Binding::shift(Digit(3)), Binding::shift(Numpad(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(3),
        name: "GroupToggle4",
        label: "Toggle group 4",
        defaults: &[Binding::shift(Digit(4)), Binding::shift(Numpad(4))],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(4),
        name: "GroupToggle5",
        label: "Toggle group 5",
        defaults: &[Binding::shift(Digit(5)), Binding::shift(Numpad(5))],
        scope: Scope::Game,
    },
    Info {
        action: Action::GroupToggle(5),
        name: "GroupToggle6",
        label: "Toggle group 6",
        defaults: &[Binding::shift(Digit(6)), Binding::shift(Numpad(6))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(0),
        name: "SpellSlot1",
        label: "Spell slot 1",
        defaults: &[Binding::alt(Digit(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(1),
        name: "SpellSlot2",
        label: "Spell slot 2",
        defaults: &[Binding::alt(Digit(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(2),
        name: "SpellSlot3",
        label: "Spell slot 3",
        defaults: &[Binding::alt(Digit(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(3),
        name: "SpellSlot4",
        label: "Spell slot 4",
        defaults: &[Binding::alt(Digit(4))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(4),
        name: "SpellSlot5",
        label: "Spell slot 5",
        defaults: &[Binding::alt(Digit(5))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(5),
        name: "SpellSlot6",
        label: "Spell slot 6",
        defaults: &[Binding::alt(Digit(6))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(6),
        name: "SpellSlot7",
        label: "Spell slot 7",
        defaults: &[Binding::alt(Digit(7))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(7),
        name: "SpellSlot8",
        label: "Spell slot 8",
        defaults: &[Binding::alt(Digit(8))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(8),
        name: "SpellSlot9",
        label: "Spell slot 9",
        defaults: &[Binding::alt(Digit(9))],
        scope: Scope::Game,
    },
    Info {
        action: Action::SpellSlot(9),
        name: "SpellSlot10",
        label: "Spell slot 10",
        defaults: &[Binding::alt(Digit(0))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(0),
        name: "TargetSpell1",
        label: "Target spell 1",
        defaults: &[Binding::alt(Numpad(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(1),
        name: "TargetSpell2",
        label: "Target spell 2",
        defaults: &[Binding::alt(Numpad(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(2),
        name: "TargetSpell3",
        label: "Target spell 3",
        defaults: &[Binding::alt(Numpad(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(3),
        name: "TargetSpell4",
        label: "Target spell 4",
        defaults: &[Binding::alt(Numpad(4))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(4),
        name: "TargetSpell5",
        label: "Target spell 5",
        defaults: &[Binding::alt(Numpad(5))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(5),
        name: "TargetSpell6",
        label: "Target spell 6",
        defaults: &[Binding::alt(Numpad(6))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(6),
        name: "TargetSpell7",
        label: "Target spell 7",
        defaults: &[Binding::alt(Numpad(7))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(7),
        name: "TargetSpell8",
        label: "Target spell 8",
        defaults: &[Binding::alt(Numpad(8))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(8),
        name: "TargetSpell9",
        label: "Target spell 9",
        defaults: &[Binding::alt(Numpad(9))],
        scope: Scope::Game,
    },
    Info {
        action: Action::TargetSpell(9),
        name: "TargetSpell10",
        label: "Target spell 10",
        defaults: &[Binding::alt(Numpad(0))],
        scope: Scope::Game,
    },
    // The quick bar's five hero columns (HUD columns 2..6), three cells each. The modifier
    // layer names the hero: Ctrl+Alt hero 1, Shift+Alt hero 2, Ctrl+Shift+Alt hero 3 on the
    // digit row; Ctrl+Alt hero 4 and Shift+Alt hero 5 on the numpad (still free after the
    // avatar column's Alt + Numpad 1..0).
    Info {
        action: Action::HeroSpell { place: 0, row: 0 },
        name: "HeroSpell1_1",
        label: "Hero 1 spell 1",
        defaults: &[Binding::ctrl_alt(Digit(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 0, row: 1 },
        name: "HeroSpell1_2",
        label: "Hero 1 spell 2",
        defaults: &[Binding::ctrl_alt(Digit(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 0, row: 2 },
        name: "HeroSpell1_3",
        label: "Hero 1 spell 3",
        defaults: &[Binding::ctrl_alt(Digit(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 1, row: 0 },
        name: "HeroSpell2_1",
        label: "Hero 2 spell 1",
        defaults: &[Binding::shift_alt(Digit(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 1, row: 1 },
        name: "HeroSpell2_2",
        label: "Hero 2 spell 2",
        defaults: &[Binding::shift_alt(Digit(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 1, row: 2 },
        name: "HeroSpell2_3",
        label: "Hero 2 spell 3",
        defaults: &[Binding::shift_alt(Digit(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 2, row: 0 },
        name: "HeroSpell3_1",
        label: "Hero 3 spell 1",
        defaults: &[Binding::ctrl_shift_alt(Digit(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 2, row: 1 },
        name: "HeroSpell3_2",
        label: "Hero 3 spell 2",
        defaults: &[Binding::ctrl_shift_alt(Digit(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 2, row: 2 },
        name: "HeroSpell3_3",
        label: "Hero 3 spell 3",
        defaults: &[Binding::ctrl_shift_alt(Digit(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 3, row: 0 },
        name: "HeroSpell4_1",
        label: "Hero 4 spell 1",
        defaults: &[Binding::ctrl_alt(Numpad(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 3, row: 1 },
        name: "HeroSpell4_2",
        label: "Hero 4 spell 2",
        defaults: &[Binding::ctrl_alt(Numpad(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 3, row: 2 },
        name: "HeroSpell4_3",
        label: "Hero 4 spell 3",
        defaults: &[Binding::ctrl_alt(Numpad(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 4, row: 0 },
        name: "HeroSpell5_1",
        label: "Hero 5 spell 1",
        defaults: &[Binding::shift_alt(Numpad(1))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 4, row: 1 },
        name: "HeroSpell5_2",
        label: "Hero 5 spell 2",
        defaults: &[Binding::shift_alt(Numpad(2))],
        scope: Scope::Game,
    },
    Info {
        action: Action::HeroSpell { place: 4, row: 2 },
        name: "HeroSpell5_3",
        label: "Hero 5 spell 3",
        defaults: &[Binding::shift_alt(Numpad(3))],
        scope: Scope::Game,
    },
    Info {
        action: Action::ToggleBuildMenu,
        name: "ToggleBuildMenu",
        label: "Build menu",
        defaults: &[b(B)],
        scope: Scope::Game,
    },
    Info {
        action: Action::DissolveFormation,
        name: "DissolveFormation",
        label: "Dissolve formation",
        defaults: &[],
        scope: Scope::Game,
    },
    Info {
        action: Action::GameSpeedSlower,
        name: "GameSpeedSlower",
        label: "Game slower",
        defaults: &[b(NumpadMinus)],
        scope: Scope::Game,
    },
    Info {
        action: Action::GameSpeedFaster,
        name: "GameSpeedFaster",
        label: "Game faster",
        defaults: &[b(NumpadPlus)],
        scope: Scope::Game,
    },
    Info {
        action: Action::GameSpeedNormal,
        name: "GameSpeedNormal",
        label: "Normal game speed",
        defaults: &[b(NumpadStar)],
        scope: Scope::Game,
    },
    Info {
        action: Action::DebugSaveShortcutList,
        name: "DebugSaveShortcutList",
        label: "Save shortcut list (debug)",
        defaults: &[Binding::ctrl_shift(L)],
        scope: Scope::Debug,
    },
    Info {
        action: Action::DebugScreenshot,
        name: "DebugScreenshot",
        label: "Screenshot without UI (debug)",
        defaults: &[Binding::shift(F12)],
        scope: Scope::Debug,
    },
    Info {
        action: Action::DebugPrintScreen,
        name: "DebugPrintScreen",
        label: "Print screen (debug)",
        defaults: &[Binding::ctrl(P)],
        scope: Scope::Debug,
    },
    Info {
        action: Action::DebugTooltips,
        name: "DebugTooltips",
        label: "Toggle tooltips (debug)",
        defaults: &[Binding::alt(F11)],
        scope: Scope::Debug,
    },
    Info {
        action: Action::DebugTeleportAvatar,
        name: "DebugTeleportAvatar",
        label: "Teleport avatar (debug)",
        defaults: &[Binding::ctrl(Y)],
        scope: Scope::Debug,
    },
    Info {
        action: Action::DebugToggleMode,
        name: "DebugToggleMode",
        label: "Toggle debug mode (debug)",
        defaults: &[Binding::ctrl(Enter)],
        scope: Scope::Debug,
    },
];

/// The info of an action.
/// How many leading entries of [`ACTIONS`] the Controls page lists: the plain-game actions. The
/// debug set (`AllowShortcutDebug`, the original's cheat chords) stays bound and working but is
/// not offered to the player (S-011); it is the contiguous tail of the table.
pub fn listed_actions() -> usize {
    ACTIONS
        .iter()
        .position(|i| i.scope == Scope::Debug)
        .unwrap_or(ACTIONS.len())
}

pub fn info(action: Action) -> Option<&'static Info> {
    ACTIONS.iter().find(|i| i.action == action)
}

/// The name of an action in the settings file.
pub fn action_name(action: Action) -> &'static str {
    info(action).map_or("", |i| i.name)
}

/// The label the options page shows for an action.
pub fn action_label(action: Action) -> &'static str {
    info(action).map_or("", |i| i.label)
}

/// The key and modifier words the options page translates (the other names are letters, digits and
/// `F1`..`F12`, the same in every language; `Numpad n` is a template).
pub const DISPLAY_WORDS: [&str; 22] = [
    "Ctrl",
    "Shift",
    "Alt",
    "Up",
    "Down",
    "Left",
    "Right",
    "PgUp",
    "PgDn",
    "Escape",
    "Space",
    "Enter",
    "Backspace",
    "Insert",
    "Tab",
    "Home",
    "End",
    "Delete",
    "Pause",
    "Numpad Plus",
    "Numpad Minus",
    "Numpad Star",
];

/// The binding text of a key (without modifiers): the engine's own short names where it has them
/// (`KC_*`, `KeyCodeToString` 0x00af3590), ours for the rest.
pub fn key_name(key: LiveKey) -> &'static str {
    match key {
        Up => "Up",
        Down => "Down",
        Left => "Left",
        Right => "Right",
        W => "W",
        A => "A",
        S => "S",
        D => "D",
        Q => "Q",
        E => "E",
        I => "I",
        PageUp => "PgUp",
        PageDown => "PgDn",
        Escape => "Escape",
        Space => "Space",
        F5 => "F5",
        F9 => "F9",
        F10 => "F10",
        Enter => "Enter",
        Backspace => "Backspace",
        Digit(1) => "1",
        Digit(2) => "2",
        Digit(3) => "3",
        Digit(4) => "4",
        Digit(5) => "5",
        Digit(6) => "6",
        Digit(7) => "7",
        Digit(8) => "8",
        Digit(9) => "9",
        Digit(_) => "0",
        Shift => "Shift",
        Ctrl => "Ctrl",
        Insert => "Insert",
        Alt => "Alt",
        Tab => "Tab",
        Home => "Home",
        End => "End",
        Delete => "Delete",
        Pause => "Pause",
        B => "B",
        C => "C",
        F => "F",
        G => "G",
        H => "H",
        J => "J",
        K => "K",
        L => "L",
        M => "M",
        N => "N",
        O => "O",
        P => "P",
        R => "R",
        T => "T",
        U => "U",
        V => "V",
        X => "X",
        Y => "Y",
        Z => "Z",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F11 => "F11",
        F12 => "F12",
        Numpad(1) => "Numpad 1",
        Numpad(2) => "Numpad 2",
        Numpad(3) => "Numpad 3",
        Numpad(4) => "Numpad 4",
        Numpad(5) => "Numpad 5",
        Numpad(6) => "Numpad 6",
        Numpad(7) => "Numpad 7",
        Numpad(8) => "Numpad 8",
        Numpad(9) => "Numpad 9",
        Numpad(_) => "Numpad 0",
        NumpadPlus => "Numpad Plus",
        NumpadMinus => "Numpad Minus",
        NumpadStar => "Numpad Star",
    }
}

/// The key of a name (`key_name`'s inverse, case-insensitive; spaces ignored).
pub fn parse_key(name: &str) -> Option<LiveKey> {
    let n = name.trim().to_ascii_lowercase();
    let n: String = n.chars().filter(|c| *c != ' ').collect();
    let mut chars = n.chars();
    if n.len() == 1 {
        let c = chars.next()?;
        if let Some(d) = c.to_digit(10) {
            return Some(Digit(u8::try_from(d).unwrap_or(0)));
        }
        return Some(match c {
            'a' => A,
            'b' => B,
            'c' => C,
            'd' => D,
            'e' => E,
            'f' => F,
            'g' => G,
            'h' => H,
            'i' => I,
            'j' => J,
            'k' => K,
            'l' => L,
            'm' => M,
            'n' => N,
            'o' => O,
            'p' => P,
            'q' => Q,
            'r' => R,
            's' => S,
            't' => T,
            'u' => U,
            'v' => V,
            'w' => W,
            'x' => X,
            'y' => Y,
            'z' => Z,
            _ => return None,
        });
    }
    Some(match n.as_str() {
        "up" => Up,
        "down" => Down,
        "left" => Left,
        "right" => Right,
        "pgup" | "pageup" => PageUp,
        "pgdn" | "pagedown" => PageDown,
        "escape" | "esc" => Escape,
        "space" => Space,
        "f1" => F1,
        "f2" => F2,
        "f3" => F3,
        "f4" => F4,
        "f5" => F5,
        "f6" => F6,
        "f7" => F7,
        "f8" => F8,
        "f9" => F9,
        "f10" => F10,
        "f11" => F11,
        "f12" => F12,
        "enter" | "return" => Enter,
        "backspace" => Backspace,
        "alt" => Alt,
        "shift" => Shift,
        "ctrl" | "control" => Ctrl,
        "insert" => Insert,
        "delete" | "del" => Delete,
        "home" => Home,
        "end" => End,
        "tab" => Tab,
        "pause" => Pause,
        "numpad0" => Numpad(0),
        "numpad1" => Numpad(1),
        "numpad2" => Numpad(2),
        "numpad3" => Numpad(3),
        "numpad4" => Numpad(4),
        "numpad5" => Numpad(5),
        "numpad6" => Numpad(6),
        "numpad7" => Numpad(7),
        "numpad8" => Numpad(8),
        "numpad9" => Numpad(9),
        "numpadplus" => NumpadPlus,
        "numpadminus" => NumpadMinus,
        "numpadstar" => NumpadStar,
        _ => return None,
    })
}

/// Every action and the keys bound to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMap {
    map: BTreeMap<Action, Vec<Binding>>,
}

impl Default for KeyMap {
    fn default() -> KeyMap {
        KeyMap::defaults()
    }
}

impl KeyMap {
    /// The original's bindings.
    pub fn defaults() -> KeyMap {
        let mut map = BTreeMap::new();
        for info in ACTIONS {
            map.insert(info.action, info.defaults.to_vec());
        }
        KeyMap { map }
    }

    /// The keys bound to an action (empty when the player cleared them all).
    pub fn get(&self, action: Action) -> &[Binding] {
        self.map.get(&action).map_or(&[], Vec::as_slice)
    }

    /// Whether the action is bound to anything.
    pub fn is_bound(&self, action: Action) -> bool {
        !self.get(action).is_empty()
    }

    /// The action a binding fires, if any (the first match in the table's order).
    pub fn action_of(&self, binding: Binding) -> Option<Action> {
        ACTIONS
            .iter()
            .map(|i| i.action)
            .find(|a| self.get(*a).contains(&binding))
    }

    /// Replace `action`'s keys with the single `binding`. A binding another action already holds
    /// is taken from it, so one physical combination fires one action.
    pub fn rebind(&mut self, action: Action, binding: Binding) {
        for (a, list) in self.map.iter_mut() {
            if *a != action {
                list.retain(|b| *b != binding);
            }
        }
        self.map.insert(action, vec![binding]);
    }

    /// Put an action back to its original keys.
    pub fn reset(&mut self, action: Action) {
        let defaults = info(action)
            .map(|i| i.defaults.to_vec())
            .unwrap_or_default();
        for (a, list) in self.map.iter_mut() {
            if *a != action {
                for b in &defaults {
                    list.retain(|x| x != b);
                }
            }
        }
        self.map.insert(action, defaults);
    }

    /// Every action back to its original keys.
    pub fn reset_all(&mut self) {
        *self = KeyMap::defaults();
    }

    /// Whether every action still holds its original keys.
    pub fn is_default(&self) -> bool {
        *self == KeyMap::defaults()
    }

    /// Every action's current keys, by the action's settings name (the scenario probes).
    pub fn dump(&self) -> BTreeMap<&'static str, String> {
        ACTIONS
            .iter()
            .map(|i| {
                (
                    i.name,
                    self.get(i.action)
                        .first()
                        .map(Binding::text)
                        .unwrap_or_default(),
                )
            })
            .collect()
    }

    /// Read the bindings out of a settings map: an action the file does not name keeps its
    /// default.
    pub fn from_settings(settings: &Settings) -> KeyMap {
        let mut map = KeyMap::defaults();
        for info in ACTIONS {
            if let Some(text) = settings.get_str(SECTION, info.name) {
                match Binding::parse(text) {
                    Some(binding) => {
                        map.rebind(info.action, binding);
                    }
                    // An unreadable line (or the empty string, an action the player cleared)
                    // leaves the action unbound.
                    None => {
                        map.map.insert(info.action, Vec::new());
                    }
                }
            }
        }
        map
    }

    /// Write the bindings into a settings map (only the actions that differ from the defaults, so
    /// the file stays short and a later default change still reaches the player).
    pub fn to_settings(&self, settings: &mut Settings) {
        let defaults = KeyMap::defaults();
        for info in ACTIONS {
            if self.get(info.action) == defaults.get(info.action) {
                settings.clear_str(SECTION, info.name);
                continue;
            }
            let text = self
                .get(info.action)
                .first()
                .map(Binding::text)
                .unwrap_or_default();
            settings.set_str(SECTION, info.name, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_is_in_the_table_once() {
        for info in ACTIONS {
            assert_eq!(action_name(info.action), info.name);
        }
        assert!(info(Action::Quicksave).is_some());
        assert_eq!(
            info(Action::Quicksave).map(|i| i.defaults),
            Some(&[b(F7)][..])
        );
        // The health-bar reveal is the original's Alt (the select tool's `& 0x30`), a binding of
        // its own so the Controls page can move it.
        assert_eq!(
            info(Action::RevealHealthBars).map(|i| i.defaults),
            Some(&[b(Alt)][..])
        );
        assert_eq!(Binding::key(Alt).text(), "Alt");
        assert_eq!(Binding::parse("Alt"), Some(Binding::key(Alt)));
    }

    /// S-011: the Controls page lists the plain-game actions only, with player-facing labels.
    #[test]
    fn the_controls_page_lists_no_debug_action() {
        let listed = listed_actions();
        assert!(
            listed > 0 && listed < ACTIONS.len(),
            "the debug tail exists"
        );
        assert!(ACTIONS[..listed].iter().all(|i| i.scope == Scope::Game));
        assert!(
            ACTIONS[listed..].iter().all(|i| i.scope == Scope::Debug),
            "the debug set is one contiguous tail"
        );
        assert!(ACTIONS[..listed]
            .iter()
            .all(|i| !i.label.contains("debug") && !i.label.contains("(ours)")));
    }

    #[test]
    fn the_action_names_and_labels_are_unique() {
        let mut names: Vec<&str> = ACTIONS.iter().map(|i| i.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "two actions share a settings name");
        let mut labels: Vec<&str> = ACTIONS.iter().map(|i| i.label).collect();
        labels.sort_unstable();
        let before = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), before, "two actions share a label");
    }

    #[test]
    fn the_defaults_hold_no_key_twice() {
        // Two actions on one combination would make the lookup ambiguous.
        let km = KeyMap::defaults();
        let mut all: Vec<(Action, Binding)> = Vec::new();
        for info in ACTIONS {
            for b in km.get(info.action) {
                all.push((info.action, *b));
            }
        }
        for (i, (action, binding)) in all.iter().enumerate() {
            for (other, other_binding) in all.iter().skip(i + 1) {
                assert!(
                    !(binding == other_binding),
                    "{action:?} and {other:?} both default to {}",
                    binding.text()
                );
            }
        }
    }

    #[test]
    fn the_camera_defaults_are_the_manuals_two_keys_each() {
        let km = KeyMap::defaults();
        assert_eq!(km.get(Action::CameraPanForward), &[b(W), b(Up)]);
        assert_eq!(km.get(Action::CameraZoomIn), &[b(R), b(PageUp)]);
        assert_eq!(km.get(Action::CameraNorth), &[b(T), b(Home)]);
        assert_eq!(
            km.get(Action::GroupToggle(0)),
            &[Binding::shift(Digit(1)), Binding::shift(Numpad(1))]
        );
    }

    #[test]
    fn a_binding_text_round_trips() {
        for text in ["F7", "Ctrl+Shift+L", "Alt+F11", "Numpad 1", "PgUp", "Space"] {
            let b = Binding::parse(text).unwrap();
            assert_eq!(b.text(), text);
        }
        assert_eq!(Binding::parse("Ctrl+L").unwrap(), Binding::ctrl(L));
        assert!(Binding::parse("Bogus").is_none());
    }

    #[test]
    fn a_rebind_takes_the_combination_from_its_old_action() {
        let mut km = KeyMap::defaults();
        km.rebind(Action::Quickload, b(F7));
        assert_eq!(km.get(Action::Quickload), &[b(F7)]);
        // F7 left the quicksave, which is now unbound.
        assert!(km.get(Action::Quicksave).is_empty());
        assert_eq!(km.action_of(b(F7)), Some(Action::Quickload));
    }

    #[test]
    fn the_settings_round_trip_keeps_a_custom_binding() {
        let mut km = KeyMap::defaults();
        km.rebind(Action::ToggleInventory, Binding::ctrl(I));
        let mut s = Settings::defaults();
        km.to_settings(&mut s);
        assert_eq!(KeyMap::from_settings(&s), km);
        assert_eq!(s.get_str(SECTION, "ToggleInventory"), Some("Ctrl+I"));
        // A default action is not written at all.
        assert_eq!(s.get_str(SECTION, "Quicksave"), None);
    }

    #[test]
    fn the_hotbar_keys_are_listed_rebindable_and_clash_with_nothing() {
        let map = KeyMap::defaults();
        // Slot n answers Alt + digit, the quick bar's avatar cell n Alt + Numpad n (rows 1..10).
        assert_eq!(
            map.action_of(Binding::alt(Digit(1))),
            Some(Action::SpellSlot(0))
        );
        assert_eq!(
            map.action_of(Binding::alt(Digit(0))),
            Some(Action::SpellSlot(9))
        );
        assert_eq!(
            map.action_of(Binding::alt(Numpad(5))),
            Some(Action::TargetSpell(4))
        );
        assert_eq!(
            map.action_of(Binding::alt(Numpad(0))),
            Some(Action::TargetSpell(9)),
            "the avatar column's tenth row (round 25)"
        );
        // The hero columns' cells: the modifier layer names the hero, the digit its row.
        assert_eq!(
            map.action_of(Binding::ctrl_alt(Digit(1))),
            Some(Action::HeroSpell { place: 0, row: 0 })
        );
        assert_eq!(
            map.action_of(Binding::shift_alt(Digit(3))),
            Some(Action::HeroSpell { place: 1, row: 2 })
        );
        assert_eq!(
            map.action_of(Binding::ctrl_shift_alt(Digit(2))),
            Some(Action::HeroSpell { place: 2, row: 1 })
        );
        assert_eq!(
            map.action_of(Binding::ctrl_alt(Numpad(3))),
            Some(Action::HeroSpell { place: 3, row: 2 })
        );
        assert_eq!(
            map.action_of(Binding::shift_alt(Numpad(1))),
            Some(Action::HeroSpell { place: 4, row: 0 })
        );
        // The hero-select F keys and the group digits keep theirs.
        assert_eq!(map.action_of(b(F2)), Some(Action::SelectHero(0)));
        assert_eq!(
            map.action_of(Binding::shift(Digit(1))),
            Some(Action::GroupToggle(0))
        );
        // A rebind is kept through the settings file; the key it leaves is free.
        let mut custom = KeyMap::defaults();
        custom.rebind(Action::SpellSlot(0), b(B));
        let mut settings = Settings::defaults();
        custom.to_settings(&mut settings);
        let back = KeyMap::from_settings(&settings);
        assert_eq!(back.action_of(b(B)), Some(Action::SpellSlot(0)));
        assert!(
            back.action_of(Binding::alt(Digit(1))).is_none(),
            "the slot's old Alt+1 is unbound now"
        );
    }

    /// UICOMB-4 (ours): the global build menu has a key of its own, B, listed on the Controls
    /// page (a plain-game action) and translated there like every other label.
    #[test]
    fn the_build_menu_has_a_listed_key() {
        let map = KeyMap::defaults();
        assert_eq!(map.action_of(b(B)), Some(Action::ToggleBuildMenu));
        let row = ACTIONS
            .iter()
            .position(|i| i.action == Action::ToggleBuildMenu)
            .unwrap();
        assert!(row < listed_actions(), "the Controls page lists it");
        assert_eq!(action_label(Action::ToggleBuildMenu), "Build menu");
    }

    /// Every cell of the quick bar's grid the bars can list is reachable: the ten rows of the
    /// avatar's column (its page is ten entries) and the three rows of each of the five hero
    /// columns (round 25, UIG-20). No two actions share a default binding.
    #[test]
    fn every_quick_bar_cell_has_a_hotkey_and_no_two_share_a_binding() {
        let map = KeyMap::defaults();
        for row in 0..10u8 {
            let binding = Binding::alt(Numpad(if row == 9 { 0 } else { row + 1 }));
            assert_eq!(
                map.action_of(binding),
                Some(Action::TargetSpell(row)),
                "the avatar column's row {}",
                row + 1
            );
        }
        for place in 0..5u8 {
            for row in 0..3u8 {
                let key = if place < 3 {
                    Digit(row + 1)
                } else {
                    Numpad(row + 1)
                };
                let binding = match place {
                    0 | 3 => Binding::ctrl_alt(key),
                    1 | 4 => Binding::shift_alt(key),
                    _ => Binding::ctrl_shift_alt(key),
                };
                assert_eq!(
                    map.action_of(binding),
                    Some(Action::HeroSpell { place, row }),
                    "hero {} row {}",
                    place + 1,
                    row + 1
                );
            }
        }
        // No binding answers two actions (each default is unique across the table).
        let mut seen = std::collections::BTreeSet::new();
        for info in ACTIONS {
            for binding in info.defaults {
                assert_eq!(
                    map.action_of(*binding),
                    Some(info.action),
                    "{} is shadowed",
                    binding.text()
                );
                assert!(
                    seen.insert(*binding),
                    "{} is bound twice ({})",
                    binding.text(),
                    info.name
                );
            }
        }
    }
}
