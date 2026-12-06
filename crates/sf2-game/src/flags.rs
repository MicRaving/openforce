// SPDX-License-Identifier: GPL-3.0-or-later
//! The boolean script flags and the one-time animations (`SF2-SCRIPT-CMD-PORTALENABLE`,
//! `-PLAYONETIMEANIM`).
//!
//! Every class in this batch that only *sets a flag* for a system the simulation does not have
//! yet lands here, so the convar reads back what the script asked for and a later system has one
//! place to take it from:
//!
//! - **Portals.** `CScriptActionPortalEnable(tag)` / `CScriptActionPortalDisable(tag)` - the
//!   definition: "Aktiviert/Deaktiviert das angegebene Portal" (`GdsActionsFx.lua`). The store
//!   keeps the last word per tag a script has spoken about; the switch itself is the portal's
//!   disable counter (`crate::travel`, `SF2-WORLD-TRAVEL`).
//! - **Platform travel.** `CScriptActionPlatformTravelEnable(value)` takes one number, true (1)
//!   from `PlayerTravelEnable` and false (0) from `PlayerTravelDisable` ("Erlaubt dem Spieler die
//!   Platform über Reisesteine oder Portale zu verlassen"), so it is one map-wide switch and not
//!   a per-player one.
//! - **Figure swapping.** `CScriptActionFigureSetUnswappable(tag, value)`: 1 from
//!   `FigureSwappingDisable` ("Verhindert das swappen der Figur"), 0 from `FigureSwappingEnable`.
//!   The set of tags that may not swap is exactly the entities whose value is 1.
//! - **Fog of war.** `CScriptActionFOWDiscover(fogId, ...)` has two constructor overloads of the
//!   GDS side: `FogOfWarReveal{FogOfWarId, X, Y, Range, Height, Value=false}` and
//!   `FogOfWarRevealAtEntity{FogOfWarId, Tag, Range, Height, Value=false}` (`GdsActionsFx.lua`;
//!   the argument types are the exe's own, `src: 0x00CF2AB8`, `0x00CF2BA0 [rtti]`). The store
//!   keeps the reveals per fog-of-war id in call order; the grid that would apply them belongs to
//!   the renderer (`SF2-SCRIPT-OPEN`).
//! - **One-time animations.** `CScriptActionPlayOneTimeAnim(tag, file)` from `FigureAnimPlayOnce`
//!   and the same with a third argument 1 from `FigureAnimPlayLooped` (`ktValueTrueConstant`,
//!   `GdsActionsCutscene.lua`) - `file` is "eine Datei inkl. Pfad relativ zum 'redist' Ordner"
//!   (`ktFileParam`), i.e. the `.ska` animation named by the `base/gfx/figures/...` path the
//!   trace shows. There is no animation system yet, so the requests are recorded in order and
//!   drained by whoever plays them.
//! - **Playerkits.** `CScriptActionTransferPlayerkit(player, kit)` - `PlayerKitTransfer{Player,
//!   PlayerKit}`, "Übergibt einem Player ein Playerkit" (`GdsActionsAi.lua`). A kit is a map record
//!   (chunk `1004`, `CGdPlayerKit`, `SF2-SKIRMISH`) plus the entities whose type-13 name it is; the
//!   transfer hands them over in `World::transfer_kit` (`SF2-RTS-KITTRANSFER`), and this store keeps
//!   the accepted grants in call order for the front end.
//!
//! A disable/enable pair for a portal keeps one entry per tag (the last word wins); figure
//! swapping and animations are history, so those are recorded, not collapsed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Where a fog-of-war reveal starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RevealOrigin {
    /// `FogOfWarReveal`: a map position, `(x, y)` in world units.
    Point(f32, f32),
    /// `FogOfWarRevealAtEntity`: the position of the first living entity carrying the tag.
    Tag,
}

/// One `CScriptActionFOWDiscover` call.
#[derive(Clone, Debug, PartialEq)]
pub struct FowReveal {
    /// The `FogOfWarId` argument (`ktFogOfWarIdParam`, default 0).
    pub fog: i32,
    /// A point or the tag whose position the reveal is centred on.
    pub origin: RevealOrigin,
    /// The entity tag of the `AtEntity` form; empty for the point form.
    pub tag: String,
    /// The radius in grid points (`ktRangeParam`: "Der Radius der Abfrage in Gridpunkten").
    pub range: f32,
    /// The sight height above the ground (`ktHeightParam`, default 3).
    pub height: f32,
    /// The trailing `Value` argument the shipped macros pass as false (0).
    pub flag: i32,
}

/// One `CScriptActionPlayOneTimeAnim` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimRequest {
    /// The figure's script tag.
    pub tag: String,
    /// The animation file, relative to the install root (a `.ska` path).
    pub file: String,
    /// The looped flag: `FigureAnimPlayLooped` passes 1, `FigureAnimPlayOnce` nothing (0).
    pub looped: bool,
}

/// The flag store.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptFlags {
    portals: BTreeMap<String, bool>,
    travel: Option<bool>,
    unswappable: BTreeSet<String>,
    fow: BTreeMap<i32, Vec<FowReveal>>,
    anims: VecDeque<AnimRequest>,
    kits: Vec<(String, String)>,
    /// Players a script reported as out of the game (`CScriptActionPlayerGameOver`).
    out: BTreeSet<String>,
    /// Players whose avatar is female (`CScriptConditionAvatarIsFemale`).
    female: BTreeSet<String>,
}

impl ScriptFlags {
    /// An empty store.
    #[must_use]
    pub fn new() -> ScriptFlags {
        ScriptFlags::default()
    }

    /// `CScriptActionPortalEnable(tag, enabled)`.
    pub fn set_portal(&mut self, tag: &str, enabled: bool) {
        self.portals.insert(tag.to_string(), enabled);
    }

    /// The portal's last state word, or `None` when no script has set it.
    #[must_use]
    pub fn portal(&self, tag: &str) -> Option<bool> {
        self.portals.get(tag).copied()
    }

    /// Every portal a script set, tag order.
    pub fn portals(&self) -> impl Iterator<Item = (&str, bool)> + '_ {
        self.portals
            .iter()
            .map(|(tag, enabled)| (tag.as_str(), *enabled))
    }

    /// `CScriptActionPlatformTravelEnable(value)`: one map-wide switch.
    pub fn set_travel(&mut self, enabled: bool) {
        self.travel = Some(enabled);
    }

    /// The platform-travel switch, `None` until a script sets it.
    #[must_use]
    pub fn travel(&self) -> Option<bool> {
        self.travel
    }

    /// `CScriptActionFigureSetUnswappable(tag, value)`: 1 marks the tag unswappable, 0 clears it.
    pub fn set_swappable(&mut self, tag: &str, value: i32) {
        if value == 0 {
            self.unswappable.remove(tag);
        } else {
            self.unswappable.insert(tag.to_string());
        }
    }

    /// May the entity carrying `tag` swap its position (`FigureSwappingEnable`/`Disable`)?
    #[must_use]
    pub fn swappable(&self, tag: &str) -> bool {
        !self.unswappable.contains(tag)
    }

    /// Every tag a script marked unswappable, in tag order.
    #[must_use]
    pub fn unswappable(&self) -> &BTreeSet<String> {
        &self.unswappable
    }

    /// `CScriptActionFOWDiscover`: record one reveal under its fog-of-war id, in call order.
    pub fn add_reveal(&mut self, reveal: FowReveal) {
        self.fow.entry(reveal.fog).or_default().push(reveal);
    }

    /// The reveals recorded for one fog-of-war id.
    #[must_use]
    pub fn reveals(&self, fog: i32) -> &[FowReveal] {
        self.fow.get(&fog).map_or(&[], Vec::as_slice)
    }

    /// Every reveal of every fog-of-war id, `(fog, reveal)` in fog id and call order.
    pub fn reveals_all(&self) -> impl Iterator<Item = (i32, &FowReveal)> + '_ {
        self.fow
            .iter()
            .flat_map(|(fog, reveals)| reveals.iter().map(move |reveal| (*fog, reveal)))
    }

    /// `FogOfWarCloak{FogOfWarId}` (`CScriptActionFOWCover`, Execute `0x00984960 [decomp]` posts
    /// the id to the session's fog mask): the ground that fog-of-war id revealed is covered
    /// again. The world keeps the reveals **by id** (`FowReveal`), so covering drops that id's
    /// list - the fog lane reads an id with reveals as uncovered and an id without as dark. A
    /// later reveal under the same id applies again. An id with no reveal changes nothing.
    pub fn cover_fog(&mut self, fog: i32) {
        self.fow.remove(&fog);
    }

    /// `CScriptActionPlayOneTimeAnim`: queue one animation request.
    pub fn play_anim(&mut self, tag: &str, file: &str, looped: bool) {
        self.anims.push_back(AnimRequest {
            tag: tag.to_string(),
            file: file.to_string(),
            looped,
        });
    }

    /// The animation requests, oldest first.
    #[must_use]
    pub fn anims(&self) -> &VecDeque<AnimRequest> {
        &self.anims
    }

    /// Take the animation requests (the player of animations consumes them once).
    pub fn take_anims(&mut self) -> Vec<AnimRequest> {
        std::mem::take(&mut self.anims).into()
    }

    /// `CScriptActionTransferPlayerkit`: record the grant, in call order.
    pub fn give_kit(&mut self, player: &str, kit: &str) {
        self.kits.push((player.to_string(), kit.to_string()));
    }

    /// The playerkit grants, oldest first.
    #[must_use]
    pub fn kits(&self) -> &[(String, String)] {
        &self.kits
    }

    /// `CScriptActionPlayerGameOver`: mark the player out of the game.
    pub fn set_player_out(&mut self, player: &str) {
        self.out.insert(player.to_string());
    }

    /// Has a script reported this player out (`PlayerGameOver`)?
    #[must_use]
    pub fn player_out(&self, player: &str) -> bool {
        self.out.contains(player)
    }

    /// The players a script reported out, name order.
    #[must_use]
    pub fn players_out(&self) -> &BTreeSet<String> {
        &self.out
    }

    /// The avatar-sex word (`AvatarIsFemale`): a player whose avatar is female is in the set.
    pub fn set_avatar_female(&mut self, player: &str, female: bool) {
        if female {
            self.female.insert(player.to_string());
        } else {
            self.female.remove(player);
        }
    }

    /// Is that player's avatar female? A player no one told about reads male, the engine's 0.
    #[must_use]
    pub fn avatar_female(&self, player: &str) -> bool {
        self.female.contains(player)
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(RevealOrigin { 0 => Point { 0: x, 1: z }, 1 => Tag {} });
crate::codec::codec_struct!(FowReveal {
    fog,
    origin,
    tag,
    range,
    height,
    flag
});
crate::codec::codec_struct!(AnimRequest { tag, file, looped });
crate::codec::codec_struct!(ScriptFlags {
    portals,
    travel,
    unswappable,
    fow,
    anims,
    kits,
    out,
    female
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portal_keeps_the_last_word_and_a_missing_one_is_unknown() {
        let mut flags = ScriptFlags::new();
        assert_eq!(flags.portal("Portal_Norimar"), None);
        flags.set_portal("Portal_Norimar", true);
        assert_eq!(flags.portal("Portal_Norimar"), Some(true));
        flags.set_portal("Portal_Norimar", false);
        assert_eq!(flags.portal("Portal_Norimar"), Some(false));
    }

    #[test]
    fn travel_is_one_map_wide_switch() {
        let mut flags = ScriptFlags::new();
        assert_eq!(flags.travel(), None);
        flags.set_travel(true);
        assert_eq!(flags.travel(), Some(true));
        flags.set_travel(false);
        assert_eq!(flags.travel(), Some(false));
    }

    #[test]
    fn swapping_is_a_set_of_tags() {
        let mut flags = ScriptFlags::new();
        assert!(flags.swappable("Hydra"));
        flags.set_swappable("Hydra", 1);
        assert!(!flags.swappable("Hydra"));
        assert_eq!(flags.unswappable().len(), 1);
        flags.set_swappable("Hydra", 0);
        assert!(flags.swappable("Hydra"));
        assert!(flags.unswappable().is_empty());
    }

    #[test]
    fn a_reveal_is_kept_under_its_fog_id_in_call_order() {
        let mut flags = ScriptFlags::new();
        flags.add_reveal(FowReveal {
            fog: 0,
            origin: RevealOrigin::Point(435.0, 575.0),
            tag: String::new(),
            range: 45.0,
            height: 7.0,
            flag: 0,
        });
        flags.add_reveal(FowReveal {
            fog: 0,
            origin: RevealOrigin::Tag,
            tag: "HolyFlame1".to_string(),
            range: 15.0,
            height: 3.0,
            flag: 0,
        });
        flags.add_reveal(FowReveal {
            fog: 14,
            origin: RevealOrigin::Tag,
            tag: "LyasHouse".to_string(),
            range: 5.0,
            height: 137.0,
            flag: 0,
        });
        assert_eq!(flags.reveals(0).len(), 2);
        assert_eq!(flags.reveals(14).len(), 1);
        assert!(flags.reveals(3).is_empty());
        assert_eq!(
            flags.reveals(0).first().map(|reveal| reveal.origin),
            Some(RevealOrigin::Point(435.0, 575.0))
        );
    }

    #[test]
    fn animations_are_queued_in_order_and_drained_once() {
        let mut flags = ScriptFlags::new();
        flags.play_anim("pl_HumanAvatar", "base/gfx/figures/a.ska", false);
        flags.play_anim("Hydra", "base/gfx/figures/b.ska", true);
        assert_eq!(flags.anims().len(), 2);
        let taken = flags.take_anims();
        assert_eq!(taken.len(), 2);
        assert_eq!(taken.first().map(|a| a.looped), Some(false));
        assert_eq!(taken.get(1).map(|a| a.looped), Some(true));
        assert!(flags.anims().is_empty());
    }

    /// A clan has the engine's three states (`SF2-AI-ACTIVATION`): inactive, active (2) and
    /// deactivated (3); a later activation moves it back to 2. The state lives in the world's clan
    /// record now (`crate::clan`, `SF2-AI-CLAN`); this store only keeps the flags no clan reads.
    #[test]
    fn a_clan_is_activated_deactivated_and_activated_again() {
        let mut clan = crate::clan::ClanState::new("pl_Orcs");
        assert_eq!(clan.state(), crate::clan::ActivationState::Inactive);
        assert_eq!(clan.activate(40), crate::clan::ActivationState::Inactive);
        assert!(clan.is_active());
        assert_eq!(clan.deactivate(), crate::clan::ActivationState::Active);
        assert!(!clan.is_active());
        assert_eq!(clan.state(), crate::clan::ActivationState::Deactivated);
        clan.activate(90);
        assert!(clan.is_active());
    }
}
