// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's flow rules that need only the world (`SF2-WORLD-TRAVEL`): the first map of a new
//! game and what a player takes from one platform to the next.
//!
//! The original keeps the player's data apart from the platforms: on a switch it writes the
//! player's data, removes the player's figures from the platform, stores the platform in the
//! working set and loads the target, from the working set when that map was visited and from the
//! map file otherwise (`src: 0x0060E570 [decomp]`). The campaign driver (`sf2-save`) runs that
//! order; this module says what the player data holds.

use sf2_data::tables::{Avatar, PlayerTemplate};
use sf2_data::LayerStack;
use sf2_pak::products::Campaign;

use crate::equipment::{Equipment, Pools};
use crate::heroes::{PlayerRpg, Sheet, Who};
use crate::inventory::ItemKey;
use crate::quests::QuestEntry;
use crate::spellmem::AVATAR_BAR_SLOTS;
use crate::stats::FigureStats;
use crate::travel::KnownStone;
use crate::world::{EntityClass, EntityId, Spawn, UnitRef, World, AVATAR_SUFFIX};
use crate::xp::AvatarXp;

/// The unit table of an avatar (`SF2-DB-UNITID`).
pub const AVATAR_CATEGORY: u32 = 4;

/// The spacing of the carried figures behind the first one at an entry point, in world units. The
/// original searches a free spot near the point (`src: 0x00809630 [decomp]`); the search was not
/// read, so this ring is a **stand-in**.
pub const ENTRY_SPACING: f32 = 1.4;

/// The first map of a new game of a campaign, install-relative, as the original spells it.
///
/// Shadow Wars: the new-game page loads `.\base\map\Campaign\P301_Iron_Fields.map`
/// (`src: 0x00584840 [decomp]`, the static string at `0x00C9815C`); Dragon Storm:
/// `.\addon1\map\Campaign\P401_Winterlight_Peak.map` (`src: 0x00589470 [decomp]`). The other
/// releases' executables are not readable (encrypted `.text`): **open**, `None`.
#[must_use]
pub fn new_game_map(campaign: Campaign) -> Option<&'static str> {
    match campaign {
        Campaign::ShadowWars => Some("base\\map\\Campaign\\P301_Iron_Fields.map"),
        Campaign::DragonStorm => Some("addon1\\map\\Campaign\\P401_Winterlight_Peak.map"),
        _ => None,
    }
}

/// The chunk of the player templates.
pub const TEMPLATE_CHUNK: u16 = 9029;

/// The chunk of the avatar records.
pub const AVATAR_CHUNK: u16 = 9028;

/// Where a campaign's new game names its player template: the new-game dialog's XML attribute of
/// the layer's profile key (`SF2-HEROES-A-TEMPLATE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateSource {
    /// The dialog file, install-relative.
    pub dialog: &'static str,
    /// The attribute.
    pub key: &'static str,
}

/// The new game's template of a campaign: Shadow Wars `playertemplateid` (26) of
/// `base\ui\dialogs\pg_menu_campaign_new_char.xml`, Dragon Storm `playertemplateid_addon1` (107)
/// of `addon1\ui\dialogs\pg_menu_campaign_addon1.xml` (`[data]` the Gold archives; the exe reads
/// the key, `src: 0x0061AEE0 [decomp]`). The other releases are **open**.
#[must_use]
pub fn new_game_template(campaign: Campaign) -> Option<TemplateSource> {
    match campaign {
        Campaign::ShadowWars => Some(TemplateSource {
            dialog: "base\\ui\\dialogs\\pg_menu_campaign_new_char.xml",
            key: "playertemplateid",
        }),
        Campaign::DragonStorm => Some(TemplateSource {
            dialog: "addon1\\ui\\dialogs\\pg_menu_campaign_addon1.xml",
            key: "playertemplateid_addon1",
        }),
        _ => None,
    }
}

/// The number of the first attribute `key = "..."` of a dialog file.
#[must_use]
pub fn template_id_in(xml: &str, key: &str) -> Option<u32> {
    xml.match_indices(key).find_map(|(at, _)| {
        // The whole attribute name: `playertemplateid` is a prefix of the add-on keys.
        let rest = xml.get(at + key.len()..)?.trim_start();
        let value = rest.strip_prefix('=')?.trim_start().strip_prefix('"')?;
        value.get(..value.find('"')?)?.trim().parse().ok()
    })
}

/// One figure a player takes along.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedFigure {
    /// The unit record.
    pub unit: UnitRef,
    /// The level.
    pub level: u16,
    /// The tag scripts find it by.
    pub tag: Option<String>,
    /// Health, mana, armour and spell memory as they were.
    pub stats: Option<FigureStats>,
    /// Abilities scripts granted to the tag.
    pub abilities: Vec<u32>,
}

/// A player's data that travels (`src: 0x0060E570 [decomp]`; the fields of the engine's player
/// record were not decoded one by one, so the list is the state this world keeps per player:
/// **conf: medium**).
#[derive(Debug, Clone, PartialEq)]
pub struct Party {
    /// The player.
    pub player: String,
    /// The avatar first, then the heroes, in entity order. Which of a player's figures travel is a
    /// **stand-in**: the living avatar and heroes (unit tables 4 and 3).
    pub figures: Vec<CarriedFigure>,
    /// The avatar's experience, level and skill points.
    pub xp: Option<AvatarXp>,
    /// The avatar's sheet and the hero roster with equipment and skills.
    pub rpg: Option<PlayerRpg>,
    /// Item stacks.
    pub items: Vec<(ItemKey, i64)>,
    /// Goods.
    pub goods: Vec<(i32, i64)>,
    /// The quest book, `(quest tag, entry)`.
    pub quests: Vec<(String, QuestEntry)>,
    /// The claimed travel stones.
    pub stones: Vec<KnownStone>,
}

impl World {
    /// The entities that travel with `player`: the living avatar first, then heroes.
    #[must_use]
    pub fn party_members(&self, player: &str) -> Vec<EntityId> {
        let travels =
            |category: u32| category == AVATAR_CATEGORY || category == crate::xp::HERO_CATEGORY;
        let mut found: Vec<(bool, EntityId)> = self
            .entities()
            .iter()
            .filter(|e| {
                e.alive
                    && e.class == EntityClass::Figure
                    && e.owner.as_deref() == Some(player)
                    && e.unit.is_some_and(|unit| travels(unit.category))
            })
            .map(|e| {
                let avatar = e.unit.is_some_and(|u| u.category == AVATAR_CATEGORY);
                (!avatar, e.id)
            })
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, id)| id).collect()
    }

    /// What `player` takes along; the world is not changed.
    #[must_use]
    pub fn party(&self, player: &str) -> Party {
        let figures = self
            .party_members(player)
            .into_iter()
            .filter_map(|id| self.entity(id))
            .filter_map(|e| {
                Some(CarriedFigure {
                    unit: e.unit?,
                    level: e.level,
                    tag: e.tag.clone(),
                    stats: e.stats.clone(),
                    abilities: e
                        .tag
                        .as_deref()
                        .and_then(|tag| self.abilities().of(tag))
                        .map(|set| set.iter().copied().collect())
                        .unwrap_or_default(),
                })
            })
            .collect();
        Party {
            player: player.to_owned(),
            figures,
            xp: self.avatar_xp(player),
            rpg: self.player_rpg(player).cloned(),
            items: self.inventory().items_of(player).collect(),
            goods: self.inventory().goods_of(player).collect(),
            quests: self
                .quests()
                .entries()
                .filter(|(owner, _, _)| *owner == player)
                .map(|(_, quest, entry)| (quest.to_owned(), entry))
                .collect(),
            stones: self.known_stones(player).to_vec(),
        }
    }

    /// The start of a new campaign (`SF2-WORLD-AVATAR`, `SF2-HEROES-A-TEMPLATE`,
    /// `SF2-SKIRMISH-CAMPAIGNSTART`): the session start of every human entry
    /// (`src: 0x007A72E0 [decomp]`: its team-link kit is transferred and the second start kit
    /// follows, both before the avatar exists), then every human player gets what player template
    /// `template` (chunk 9029) names -
    /// the avatar of table 9028 with its level, XP, skill points, learned skills and starting
    /// equipment, tagged `<player>Avatar`; the template's heroes in the roster, spawned beside the
    /// avatar; its items (`src: 0x007CD090`, `0x007CB4D0`, `0x007A72E0 [decomp]`). `spawn` is the
    /// session's spawn point; without one the avatar stands at the exe's fallback (0, 0)
    /// (`SF2-HEROES-A-START`). The template's value-store list is not applied (**open**).
    /// Returns the figures created: nothing when the stack holds no such template or avatar.
    pub fn start_campaign(
        &mut self,
        stack: &LayerStack,
        template: u32,
        spawn: Option<[f32; 2]>,
    ) -> Vec<EntityId> {
        // Owner decision 2026-12-03: on until the spell-book screen exists; the spell-book UI lane switches it off.
        self.set_fill_bar_from_book(true);
        let Some(template) = stack
            .get(TEMPLATE_CHUNK, template)
            .and_then(|r| PlayerTemplate::of(r.record))
        else {
            return Vec::new();
        };
        // `+0x05` of the template record: the avatar record's id.
        let Some(avatar_id) = template.avatar_id() else {
            return Vec::new();
        };
        let Some(resolved) = stack.get(AVATAR_CHUNK, avatar_id) else {
            return Vec::new();
        };
        let (Some(avatar), Some(share)) = (
            Avatar::of(resolved.record),
            sf2_data::UnitBase::of(resolved.record),
        ) else {
            return Vec::new();
        };
        // The avatar's own part: `+0x03` level, `+0x05` skill points, `+0x06` XP
        // (`src: 0x007291A0`, `0x007291D0`, `0x0071E1A0 [decomp]`).
        let level = avatar.level().unwrap_or(1).max(1);
        let record = AvatarXp {
            xp: avatar.xp().unwrap_or(0),
            level,
            skill_points: u32::from(avatar.skill_points().unwrap_or(0)),
            heroes: 0,
        };
        let unit = UnitRef {
            id: avatar_id,
            category: AVATAR_CATEGORY,
        };
        let mut sheet = Sheet::new(
            unit,
            Pools {
                health: u32::from(share.health().unwrap_or(0)),
                mana: u32::from(share.mana().unwrap_or(0)),
                armour: u32::from(share.armor_class().unwrap_or(0)),
            },
        );
        // The record's skill list is learned as it stands, no points paid (`src: 0x007CB4D0`).
        let learned = avatar.learned_skills();
        for skill in &learned {
            sheet.spells.apply_skill(self.skills.spells_of(*skill));
        }
        sheet.learned = learned.into_iter().collect();
        // The record's own list goes into the bar, in its order (`SF2-SPELLS-MEM-B-MEMORIZE`).
        for row in avatar.listed() {
            let bar = &mut sheet.spells.bar;
            if !bar.contains(row.id) {
                if let Some(slot) = bar.first_free(AVATAR_BAR_SLOTS) {
                    bar.put(slot, row.id);
                }
            }
        }
        sheet.equipment = Equipment::starting(&avatar.starting_equipment());
        let at = spawn.unwrap_or([0.0; 2]);
        let humans: Vec<String> = self
            .human_players()
            .into_iter()
            .map(str::to_owned)
            .collect();
        // The session start of the human entry, before its avatar exists (`src: 0x007A72E0
        // [decomp]`, `SF2-SKIRMISH-CAMPAIGNSTART`): the team link's kit is transferred, then the
        // second start kit. A campaign map names no placeholder hall in its human kit, and the
        // human has no player record of its own to carry a race, so no headquarters is placed.
        for player in &humans {
            if let Some(kit) = self.team_kit(player).map(str::to_owned) {
                self.start_slot(Some(stack), player, &kit, None, "");
            }
        }
        let mut made = Vec::new();
        for player in humans {
            let tag = format!("{player}{AVATAR_SUFFIX}");
            if self.living_tagged(&tag).next().is_some() {
                continue;
            }
            let spawn = Spawn {
                unit,
                level,
                tag: Some(&tag),
                owner: Some(&player),
                at,
            };
            let Some(id) = self.spawn_figure(stack, spawn) else {
                continue;
            };
            made.push(id);
            self.xp.insert(player.clone(), record);
            self.rpg.insert(
                player.clone(),
                PlayerRpg {
                    avatar: Some(sheet.clone()),
                    ..PlayerRpg::default()
                },
            );
            self.apply_sheet(&player, Who::Avatar, true);
            // The rows of the template are item descriptors: type, id, three words of a generated
            // item, a word and the count (`src: 0x007CD090 [decomp]`).
            for row in template.rows() {
                if row.unknown_0x01 != 0 {
                    self.inventory_mut().give_item(
                        &player,
                        i32::from(row.unknown_0x00),
                        i32::try_from(row.unknown_0x01).unwrap_or(0),
                        i32::from(row.unknown_0x13),
                    );
                }
            }
            for (position, hero) in (0u8..).zip(template.heroes()) {
                let Ok(position) = self.add_hero_at(stack, &player, hero, Some(position)) else {
                    continue;
                };
                let Some(name) = self
                    .player_rpg(&player)
                    .and_then(|r| r.heroes.get(&position))
                    .map(|h| h.template.clone())
                else {
                    continue;
                };
                let spot = self.entry_spot(at, usize::from(position) + 1);
                made.extend(self.spawn_hero(stack, &player, &name, spot).ok());
            }
        }
        made
    }

    /// The player leaves: the travelling figures are taken out of this platform (their records and
    /// numbers stay, `SF2-WORLD-ENTITIES`). Returns what left.
    pub fn depart(&mut self, player: &str) -> Party {
        let party = self.party(player);
        for id in self.party_members(player) {
            self.order_stop(id);
            self.remove_entity(id);
        }
        // Requests and portal orders do not stay behind with the platform.
        self.travel.requests.clear();
        self.travel.orders.clear();
        party
    }

    /// The party arrives at `at` (`[x, z]`): its figures are built again from their records, take
    /// the carried stats, and the player's data replaces what this platform held for that player.
    /// Returns the figures created.
    pub fn arrive(&mut self, stack: &LayerStack, party: &Party, at: [f32; 2]) -> Vec<EntityId> {
        let player = party.player.as_str();
        let mut made = Vec::new();
        for (index, figure) in party.figures.iter().enumerate() {
            let spot = self.entry_spot(at, index);
            let spawn = Spawn {
                unit: figure.unit,
                level: figure.level,
                tag: figure.tag.as_deref(),
                owner: Some(player),
                at: spot,
            };
            let Some(id) = self.spawn_figure(stack, spawn) else {
                continue;
            };
            if let (Some(stats), Some(entity)) = (&figure.stats, self.entity_mut(id)) {
                entity.stats = Some(stats.clone());
            }
            if let Some(tag) = &figure.tag {
                for ability in &figure.abilities {
                    self.abilities_mut().add(tag, *ability);
                }
            }
            made.push(id);
        }
        match party.xp {
            Some(xp) => {
                self.xp.insert(player.to_owned(), xp);
            }
            None => {
                self.xp.remove(player);
            }
        }
        match &party.rpg {
            Some(rpg) => {
                // A death stamp counts on the clock of the platform it happened on; whether the
                // original carries a running death to the next platform was not read (**open**),
                // so the party arrives with none (`SF2-HEROES-C-OPEN`).
                let mut rpg = rpg.clone();
                for clock in rpg.deaths.values_mut() {
                    clock.stamp = 0;
                }
                self.rpg.insert(player.to_owned(), rpg);
            }
            None => {
                self.rpg.remove(player);
            }
        }
        self.inventory_mut()
            .replace_player(player, &party.items, &party.goods);
        self.quests_mut().replace_player(player, &party.quests);
        if party.stones.is_empty() {
            self.travel.known.remove(player);
        } else {
            self.travel
                .known
                .insert(player.to_owned(), party.stones.clone());
        }
        // A stone this platform has that the player already knows counts as claimed.
        let claimed: Vec<u32> = self
            .travel_stones()
            .iter()
            .filter(|stone| party.stones.iter().any(|k| k.name == stone.name))
            .map(|stone| stone.entity.0)
            .collect();
        self.travel.claimed.extend(claimed);
        made
    }

    /// Where the `index`th figure of a party stands: the point itself for the first, then a ring
    /// around it, falling back to the point on blocked ground.
    pub(crate) fn entry_spot(&self, at: [f32; 2], index: usize) -> [f32; 2] {
        const RING: [[f32; 2]; 8] = [
            [1.0, 0.0],
            [-1.0, 0.0],
            [0.0, 1.0],
            [0.0, -1.0],
            [1.0, 1.0],
            [-1.0, 1.0],
            [1.0, -1.0],
            [-1.0, -1.0],
        ];
        let Some(step) = index.checked_sub(1) else {
            return at;
        };
        let ring = RING.get(step % RING.len()).copied().unwrap_or([0.0; 2]);
        let distance = ENTRY_SPACING * (1 + step / RING.len()) as f32;
        let spot = [at[0] + ring[0] * distance, at[1] + ring[1] * distance];
        if self.walkable(spot) {
            spot
        } else {
            at
        }
    }

    /// Is the cell under `[x, z]` walkable (`SF2-WORLD-BLOCK`)?
    fn walkable(&self, spot: [f32; 2]) -> bool {
        let cell = sf2_map::CELL_SIZE;
        if !(spot[0] >= 0.0 && spot[1] >= 0.0) {
            return false;
        }
        let (x, y) = ((spot[0] / cell) as u32, (spot[1] / cell) as u32);
        self.blocking().is_blocked(x, y) == Some(false)
    }
}
