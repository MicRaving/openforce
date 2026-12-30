// SPDX-License-Identifier: GPL-3.0-or-later
//! Selection and the walk orders given to it.

use super::*;
use sf_game::orders::{Order, OrderMode};
use sf_game::Command;
use sf_sound::UiCue;

/// A second click on the same figure within this many sim ticks (a tenth of a second each) is a
/// double click (ours; the original has none, INPUT-01-12). The window follows the sim, so a
/// replay and a scenario see the same rule. It is the `input.double_click_ticks` key (round 47).
fn double_click_ticks() -> u64 {
    sf_config::u32(sf_config::input::DOUBLE_CLICK_TICKS) as u64
}

/// Whether a figure of task `other` joins a type grab off a figure of task `clicked` (r66: the
/// owner's `Ctrl + click on a worker also selects the artisans`). A worker, a figure of the
/// plain worker task, and an artisan - a worker that took up a trade at a building (carpenter,
/// smelter, store keeper ...; SFSF `doArtisanAnimation`) - share the unit row 0, but the engine's
/// worker test is the figure's kind alone (0x006C4DD0 == 2, as the race buttons' counter
/// 0x009E5380 counts them), so a grab off a civilian takes only its own task. Any other figure
/// is unrestricted.
fn same_trade(clicked: u8, other: u8) -> bool {
    !sf_game::rts::is_civilian(clicked) || clicked == other
}

/// How far the Ctrl click looks for the clicked figure's type, in cells around the point the view
/// is centred on, by the engine's distance (0x0096A842 hands 0x1E and the camera's ground point to
/// 0x00967331; INPUT-01-12).
const TYPE_SEARCH_RADIUS: u32 = 30;

/// The kind test of the Ctrl click's search (0x00967331): two plain workers, two of the kinds 9 to
/// 12 (hero, avatar, unit, pet), else the same kind.
fn same_kind(clicked: u8, other: u8) -> bool {
    let fighter = |kind: u8| (9..=12).contains(&kind);
    clicked == other || (fighter(clicked) && fighter(other))
}

/// The jobs a Ctrl click with Alt held leaves out (0x006E3A90).
fn is_waiting(job: u16) -> bool {
    matches!(job, 0x01 | 0x2A | 0x6A | 0x8C)
}

/// The steps around the clicked figure a double click takes its unit from (ours: "in
/// proximity"; about half a screen at the standard zoom).
fn double_click_radius() -> u16 {
    u16::try_from(sf_config::u32(sf_config::input::DOUBLE_CLICK_RADIUS)).unwrap_or(12)
}

/// How far from an object's anchor (cells, Chebyshev) a right click still picks it.
fn object_pick_radius() -> u32 {
    sf_config::u32(sf_config::input::OBJECT_PICK_RADIUS)
}

impl Game {
    /// Order the hero to run to a cell.
    pub fn order_hero(&mut self, cell: Cell) {
        self.queue(Command::Walk {
            figure: self.hero,
            to: cell,
            run: true,
        });
    }

    /// A plain move order for the whole ordered selection (O5-26): one figure walks to the cell,
    /// a group takes the engine's spread around it (FORMATION-01-01), blocked cells replaced by
    /// the nearest standing ones. Used by the minimap click and the cast tool's put-away click,
    /// which were the avatar's alone.
    pub(super) fn order_selection_walk(&mut self, cell: Cell) {
        let group = self.walk_group();
        self.click_sound(&group, true, UiCue::GotoSuccess, UiCue::GotoFailed);
        match group[..] {
            [] => {}
            [only] => self.queue(Command::Walk {
                figure: only,
                to: cell,
                run: true,
            }),
            _ => self.queue(Command::GroupWalk {
                group,
                to: cell,
                run: true,
            }),
        }
    }

    /// The answer of an order click (SOUND-01-55): one sound for the click, not one a figure. It
    /// goes to this window alone, so in a network game only the player who clicked hears it. With
    /// nobody to order there is no click to answer.
    pub(super) fn click_sound(&mut self, group: &[u16], accepted: bool, yes: UiCue, no: UiCue) {
        if !group.is_empty() {
            self.ui_sound(if accepted { yes } else { no });
        }
    }

    /// The right click of the live window on a picked ground cell: by what is there, loot a
    /// corpse, talk to a figure with a dialog, attack a hostile one, else walk (INPUT-01-03..07).
    /// With Shift held the order is queued behind the figure's current one (INPUT-01-21);
    /// Shift on one of the player's own figures still means follow (INPUT-01-06).
    ///
    /// Two held modifier keys are the engine's attack cursors (INPUT-01-04): **Alt** its
    /// attack-anything cursor (`0x00A38BD0`/`0x00A37E30`, modifier mask `0x10`, command `0xFB8`'s
    /// third byte): a non-hostile figure or a building of a non-hostile side becomes the attack
    /// target; **Ctrl** its forced cursor (`0x00A38C00`, mask `0xC`, the fourth byte): an enemy
    /// keeps the target with 50000 hate, and a ground click is the manual's "send group to
    /// destination (attack while marching)" - our attack-move.
    pub fn world_click(&mut self, cell: Cell, picked: Option<u16>) {
        self.chest_order = None;
        self.corpse_order = None;
        self.trade_order = None;
        let queued = self.held.is(LiveKey::Shift);
        let attack_all = self.attack_all();
        let forced = self.forced_attack();
        // Shift + right click on one of the player's own figures: the ordered figures follow it
        // (INPUT-01-06, command 0xFB9 -> 0x006FBBA0: master and FOLLOW set; a rune hero ordered
        // to follow the avatar keeps by it, HERO-01-06).
        if queued {
            let owner = self.figure(self.hero).map(|f| f.owner);
            let own = picked.filter(|t| {
                self.figure(*t).is_some_and(|f| {
                    Some(f.owner) == owner && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
            });
            if let Some(master) = own {
                let mut group = self.order_group();
                let others = group.iter().any(|s| *s != master);
                self.click_sound(&group, others, UiCue::FollowSuccess, UiCue::FollowFailed);
                group.retain(|s| *s != master);
                eprintln!(
                    "spellforce: {} figure(s) follow figure {master}",
                    group.len()
                );
                for slot in group {
                    self.queue(Command::Follow {
                        figure: slot,
                        master: Some(master),
                    });
                }
                return;
            }
        }
        let mut attackers = self.order_group();
        if !attackers.contains(&self.hero) {
            attackers.push(self.hero);
        }
        let mut clicked =
            looting::classify(&self.world, self.hero, cell, picked, &attackers, attack_all);
        // The attack cursor is taken only while some selected figure may attack the target
        // (0x00A3B030 -> 0x00A3A880 over each figure's validator 0x006F85B2). With none, the
        // plain click is the move order for the whole selection (0x00A3F780,
        // INPUT-01-41). With Shift or Alt the engine sends nothing there; ours keeps
        // its refused attack orders, which do nothing. A building goes the same way: its
        // behaviour asks the same validator for each figure (0x00A39130), so workers alone walk.
        let refused = !queued
            && !attack_all
            && match clicked {
                looting::Target::Enemy(enemy) => !self
                    .order_group()
                    .iter()
                    .any(|slot| self.world.attack_order_valid(*slot, enemy, false)),
                looting::Target::Building(building) => !self.may_attack_building(building),
                _ => false,
            };
        if refused {
            clicked = looting::Target::Ground;
        }
        match clicked {
            looting::Target::Corpse(corpse) => {
                eprintln!("spellforce: loot corpse {corpse}");
                let taken = self.click_corpse(corpse).is_ok();
                self.ui_sound(if taken {
                    UiCue::LootSuccess
                } else {
                    UiCue::LootFailed
                });
            }
            looting::Target::Npc(npc) => {
                eprintln!("spellforce: hero talks to figure {npc}");
                self.ui_sound(UiCue::TalkSuccess);
                self.queue(Command::Issue {
                    figure: self.hero,
                    order: Order::Talk { npc },
                    mode: if queued {
                        OrderMode::Queue
                    } else {
                        OrderMode::Now
                    },
                });
            }
            looting::Target::Merchant(merchant) => {
                eprintln!("spellforce: hero goes to merchant {merchant}");
                self.click_merchant(merchant);
            }
            looting::Target::Enemy(enemy) => {
                let group = self.order_group();
                eprintln!(
                    "spellforce: {} figure(s) attack figure {enemy}{}{}",
                    group.len(),
                    if attack_all { " (attack anything)" } else { "" },
                    if queued { " (queued)" } else { "" }
                );
                for slot in group.iter().copied() {
                    self.queue(Command::Issue {
                        figure: slot,
                        order: Order::Attack {
                            target: enemy,
                            all: attack_all,
                            forced,
                        },
                        mode: if queued {
                            OrderMode::Queue
                        } else {
                            OrderMode::Now
                        },
                    });
                }
                let valid = group
                    .iter()
                    .any(|slot| self.world.attack_order_valid(*slot, enemy, attack_all));
                self.click_sound(&group, valid, UiCue::AttackSuccess, UiCue::AttackFailed);
                // One of the ordered fighters answers (the AttackVoices mod, SOUND-01-MODS).
                self.voice_attack_order(&group);
            }
            looting::Target::Building(building) => {
                let group = self.order_group();
                eprintln!(
                    "spellforce: {} figure(s) attack building {building}{}{}",
                    group.len(),
                    if attack_all { " (attack anything)" } else { "" },
                    if queued { " (queued)" } else { "" }
                );
                for slot in group.iter().copied() {
                    self.queue(Command::Issue {
                        figure: slot,
                        order: Order::AttackBuilding {
                            building,
                            all: attack_all,
                        },
                        mode: if queued {
                            OrderMode::Queue
                        } else {
                            OrderMode::Now
                        },
                    });
                }
                let valid = self.may_attack_building(building);
                self.click_sound(
                    &group,
                    valid,
                    UiCue::AttackBuildingSuccess,
                    UiCue::AttackBuildingFailed,
                );
                // The building-attack tool answers like the figure attack (0x00A39AF0, 106).
                self.voice_attack_order(&group);
            }
            looting::Target::Ground => {
                // Ctrl + right click on the ground is the manual's aggressive move ("CTRL-Rightclick:
                // send group to destination (attack while marching)", INPUT-01-11): the same
                // modifier the engine's forced attack cursor reads (`0x00A38C00`, mask 0xC) on a
                // click that hits no figure or building. Ours: the attack-move order.
                if forced && !queued {
                    // No `Cursor` dust here: the forced-attack behaviour, not the move tool,
                    // takes this click, and only the move tool spawns the puff (EFFECT-02-16).
                    let group = self.order_group();
                    eprintln!(
                        "spellforce: {} figure(s) attack-move to ({}, {})",
                        group.len(),
                        cell.x,
                        cell.y
                    );
                    self.click_sound(&group, true, UiCue::GotoSuccess, UiCue::GotoFailed);
                    self.voice_move_order(&group);
                    self.order_attack_move(group, cell);
                    return;
                }
                // A scripted map object with a dialog (a cave, a gravestone) is talked to, not
                // walked to (INPUT-01-07): the model is drawn above its anchor, so the click
                // lands a few cells off it. A queued click keeps its waypoint meaning.
                // A refused monster is the picked thing, so no object behind it is talked to.
                if !queued && !refused {
                    if let Some(object) = self.world.talk_object_near(cell, object_pick_radius()) {
                        eprintln!("spellforce: hero talks to map object {object}");
                        self.ui_sound(UiCue::TalkSuccess);
                        self.queue(Command::TalkObject {
                            figure: self.hero,
                            object,
                        });
                        return;
                    }
                }
                let group = self.walk_group();
                // The move tool puffs its `Cursor` dust at the clicked cell once an order went
                // out (0x00A3F780 -> 0x007A58F0, EFFECT-02-16); an empty group sends nothing and
                // puffs nothing (the tool's selection count gate).
                let ordered = !group.is_empty();
                eprintln!(
                    "spellforce: {} figure(s) walk to ({}, {}){}",
                    group.len(),
                    cell.x,
                    cell.y,
                    if queued { " (queued)" } else { "" }
                );
                // The move tool's accepted order: the group's representative answers (102).
                self.voice_move_order(&group);
                if queued {
                    // A Shift click appends a waypoint; it leaves the current walk and a follow
                    // alone until the queued leg starts (INPUT-01-21). A cell that already
                    // carries a mark loses it instead (0x00A3BC30's lookup -> 0x00A3BED0 /
                    // 0x00A3BF20: a mark clicked again is erased, and the click never appends a
                    // second copy), so the list of marks can be shortened by hand.
                    let mut added: Vec<u16> = Vec::new();
                    let mut removed = 0usize;
                    for slot in group.iter().copied() {
                        if self.world.walk_mark(slot, cell) {
                            self.queue(Command::UnqueueWalk { figure: slot, cell });
                            // The flag of a mark already reached lives in the remembered list
                            // (`waypoint_flags`); a removed mark takes it with it.
                            if let Some(m) = self.rts.marks.get_mut(&slot) {
                                m.retain(|c| *c != cell);
                            }
                            removed += 1;
                        } else {
                            added.push(slot);
                        }
                    }
                    if removed > 0 {
                        eprintln!(
                            "spellforce: {removed} mark(s) at ({}, {}) removed",
                            cell.x, cell.y
                        );
                    }
                    if let [only] = added[..] {
                        self.queue(Command::Issue {
                            figure: only,
                            order: Order::Walk {
                                to: cell,
                                run: true,
                            },
                            mode: OrderMode::Queue,
                        });
                    } else if !added.is_empty() {
                        self.queue(Command::QueueGroupWalk {
                            group: added,
                            to: cell,
                            run: true,
                        });
                    }
                    // No puff: the move tool walks and puffs only when neither Shift nor Alt
                    // is held (0x00A3F780; the waypoint queue is ours, its click has no puff of
                    // the original's to show - clickdust131, EFFECT-02-16 corrected).
                    return;
                }
                // A new order ends a follow (0x006FA3CE, INPUT-01-02).
                for slot in &group {
                    if self
                        .figure(*slot)
                        .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FOLLOW))
                    {
                        self.queue(Command::Follow {
                            figure: *slot,
                            master: None,
                        });
                    }
                }
                if let [only] = group[..] {
                    self.queue(Command::Walk {
                        figure: only,
                        to: cell,
                        run: true,
                    });
                } else {
                    // The engine's spread: each figure of the selection takes the next free
                    // cell of the offset spiral around the click (FORMATION-01-01).
                    self.queue(Command::GroupWalk {
                        group,
                        to: cell,
                        run: true,
                    });
                }
                // The move tool's dust puff at the clicked cell (0x007A58F0, EFFECT-02-16).
                if ordered {
                    self.ui_sound(UiCue::GotoSuccess);
                    self.note_click_dust(cell);
                }
            }
        }
    }

    /// Whether the player holds the attack-anything shortcut. **Ours** (owner 2026-11-30, a
    /// PARITY deviation): the engine constructs `CUiMouseBehaviourFigureAttackAll` and
    /// `...BuildingAttackAll` (`0x00A381D0` / `0x00A37E30`, modifier mask `0x10` = left Alt) but
    /// the select tool's handler list never registers them (0x00A3C350 pushes 19 behaviours;
    /// INPUT-01-39), so the original's player cannot set command `0xFB8`'s third byte. Ours keeps
    /// Alt for it, as the owner's decision below relies on; Ctrl stays the engine's forced cursor
    /// (`0x00A38250`, mask `0xC`, 50000 hate).
    pub(super) fn attack_all(&self) -> bool {
        self.held.is(LiveKey::Alt)
    }

    /// Whether the player holds the forced modifier (INPUT-01-04): `CUiMouseBehaviourFigureAttackForced`
    /// (`0x00A38250`) requires mask `0xC` (**Ctrl**, either side), and its click sends command
    /// `0xFB8`'s fourth byte: 50000 hate instead of 5000 for a figure target.
    pub(super) fn forced_attack(&self) -> bool {
        self.held.is(LiveKey::Ctrl)
    }

    /// Whether some selected figure's attack order on `building` would be carried out: the order's
    /// own validator (0x006F85B2: armed, a free entry, the relation) for each, ORed (0x00A3A880).
    fn may_attack_building(&self, building: u16) -> bool {
        let all = self.attack_all();
        self.order_group()
            .into_iter()
            .any(|slot| self.world.building_attack_order_valid(slot, building, all))
    }

    /// Whether a right click on `building` means an attack order: the engine's accept asks the
    /// attack validator (0x006F85B2) for **each selected figure** and ORs the answers
    /// (0x00A3A880, INPUT-01-41), so the relation test 0x006DA2C0 and the free entry 0x006D9EC0
    /// are asked of the figure that would fight, not of the avatar; the avatar is asked too, as
    /// the clicker when nothing is selected. Any standing building answers while the
    /// attack-anything cursor is held (Alt).
    pub(super) fn building_attack_click(&self, building: u16) -> bool {
        self.order_group()
            .into_iter()
            .chain(std::iter::once(self.hero))
            .any(|f| self.world.building_attackable(f, building))
            || (self.attack_all()
                && self
                    .world
                    .rts
                    .records
                    .get(&building)
                    .is_some_and(|r| r.health > 0))
    }

    /// The figures a right click orders: the selected figures of the player that are alive
    /// (INPUT-01-03/04: the command carries the selection, and the engine's sender walks the
    /// selection list — an empty list sends nothing, it never falls back to the avatar;
    /// 0x006A0480 reads the group from `FUN_006a29e0`). Only a selected avatar receives an order.
    pub(super) fn order_group(&self) -> Vec<u16> {
        let owner = self.figure(self.hero).map(|f| f.owner);
        self.ordered_figures()
            .into_iter()
            .filter(|slot| {
                self.figure(*slot).is_some_and(|f| {
                    Some(f.owner) == owner
                        && !f.is_free()
                        && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                })
            })
            .collect()
    }

    /// The figures a **walk** click orders: the order group without the avatar while the
    /// close-up view steers it over its shoulder (camera mode 2). Both walk clicks do this -
    /// the move tool `0x00A3F780` and the minimap's right button `0x00A2F0F0` pack the player's
    /// avatar reference (`0x0086DD60`) and call `0x00A27C70`, which finds that reference in the
    /// local order list and removes it; with the avatar alone selected the list is empty and no
    /// order is sent. Attacks and the other orders keep the avatar (INPUT-01-18b).
    pub(super) fn walk_group(&self) -> Vec<u16> {
        let mut group = self.order_group();
        if self.camera.third_person {
            group.retain(|slot| *slot != self.hero);
        }
        group
    }
    /// Select a figure as a left click on it would (tools and the smoke run).
    pub fn select(&mut self, slot: Option<u16>) {
        self.select_many(slot.into_iter().collect());
    }

    /// The order key the original's selection list gives a figure (`0x00A29A40`, UI-01-34b):
    /// the avatar leads with `0xFFFF`, a rune hero follows with `0xFFFE`, and every other figure
    /// takes its unit id (the figure record's `+0x28`, the UiTypes key the original groups the
    /// portraits by); a figure without one takes `0` for a worker (kind 2) and `1` otherwise.
    /// The record list is then sorted (`0x00A270C0`, an introsort comparing the key at `+0x10`
    /// only) with `std::greater`, so the order is descending.
    pub(super) fn selection_order_key(&self, slot: u16) -> u32 {
        let Some(f) = self.figure(slot) else {
            return 0;
        };
        if slot == self.hero || f.job.task == sf_game::figure::KIND_AVATAR {
            0xFFFF
        } else if f.job.task == sf_game::heroes::KIND_HERO {
            0xFFFE
        } else if f.unit_id != 0 {
            u32::from(f.unit_id)
        } else if f.job.task == 2 {
            0
        } else {
            1
        }
    }

    /// Puts the figures in the original's portrait-bar order (`0x00A29A40`): descending by
    /// [`Self::selection_order_key`], the input order kept among equal keys.
    pub(super) fn order_selection(&self, slots: &mut [u16]) {
        slots.sort_by(|a, b| {
            self.selection_order_key(*b)
                .cmp(&self.selection_order_key(*a))
        });
    }

    /// Select several figures; the HUD shows the first (INPUT-01-12).
    ///
    /// The list takes the original's portrait order ([`Self::order_selection`]): the avatar
    /// leads (the owner's round-47 finding 1), a rune hero follows it, then the units by unit id,
    /// the worker runes last. The order also decides the representative figure and the formation
    /// spread (FORMATION-01-01, selection order).
    pub fn select_many(&mut self, mut slots: Vec<u16>) {
        // A summoned creature (the spell's pet, SPELL-01-27) is selected like any own figure: the
        // K key's "kill selection" (0x009EF000) acts on the selection only, and dismissing a
        // summon to save its upkeep is that key's use (the owner's r68 row). It still takes no
        // order: the sim's command guard (`commands::orderable`) refuses every order to it.
        self.order_selection(&mut slots);
        slots.truncate(feedback::MAX_SELECTION);
        if !slots.is_empty() {
            // One selection at a time: figures take the place of a selected monument or
            // building, whose window would otherwise stay over the portraits (UI-01-48).
            self.rts.monument = None;
            self.rts.building = None;
            self.rts.object = None;
        }
        self.selection = slots;
        self.rebuild_groups();
        let first = self.selection.first().copied();
        let bust = first.and_then(|slot| self.bust_of(slot));
        if let Some(ui) = self.ui.as_mut() {
            ui.set_selected(first);
            ui.set_selected_bust(first, bust);
        }
        // The command row is what the pointer hits: a click right after this one (the same frame,
        // before the next tick) must find the new panel, not the one of the old selection.
        self.refresh_rts();
    }

    /// The player's selection and six control groups as a save carries them in the engine's own
    /// chunks (`0x1388` v2 slot 0, `0x1389` v1 slots 1..=7; SAVE-01-T61): the live lists the
    /// original reads back, the selection of figures in portrait order, a building, a monument or
    /// a portal object (or nothing), and the groups of the keys 1..=6.
    pub fn ui_chunks(&self) -> sf_gamesave::retailselect::UiChunks {
        use sf_gamesave::Selected;
        let selection = if !self.selection.is_empty() {
            Selected::Figures(self.selection.clone())
        } else if let Some(building) = self.rts.building {
            Selected::Building(building)
        } else if let Some(monument) = self.rts.monument {
            Selected::Object(monument)
        } else if let Some(object) = &self.rts.object {
            match object {
                SelectedObject::Resource(id) => Selected::Object(*id),
                SelectedObject::Portal(index) => self
                    .world
                    .portals
                    .get(*index)
                    .and_then(|portal| self.world.map_objects.at(portal.cell))
                    .map_or(Selected::Nothing, |object| Selected::Object(object.id)),
            }
        } else {
            Selected::Nothing
        };
        let groups = (0..sf_ui::hud::CONTROL_GROUPS)
            .map(|slot| self.control_group(slot).to_vec())
            .collect();
        sf_gamesave::retailselect::UiChunks { selection, groups }
    }

    /// Put the selection a save of the original carried in place (SAVE-01-T61): the figures in
    /// its list, a building, a monument or a portal, or nothing. An object this build does not
    /// model as selectable leaves nothing selected.
    pub fn restore_selection(&mut self, selected: sf_gamesave::Selected) {
        match selected {
            sf_gamesave::Selected::Figures(slots) => self.select_many(slots),
            sf_gamesave::Selected::Building(b) => self.select_building(Some(b)),
            sf_gamesave::Selected::Object(id) if self.world.rts.monuments.contains_key(&id) => {
                self.select_monument(Some(id))
            }
            sf_gamesave::Selected::Object(id) => {
                let portal = self.world.portals.iter().position(|p| {
                    self.world
                        .map_objects
                        .at(p.cell)
                        .is_some_and(|o| o.id == id)
                });
                match portal {
                    Some(i) => {
                        self.rts.building = None;
                        self.rts.monument = None;
                        self.rts.object = Some(SelectedObject::Portal(i));
                        self.select(None);
                        self.rts.note.clear();
                        self.refresh_rts();
                    }
                    None => self.select_nothing(),
                }
            }
            sf_gamesave::Selected::Nothing => self.select_nothing(),
        }
    }

    /// Clear every selection: the figures, a building, a monument and a selected object.
    fn select_nothing(&mut self) {
        self.rts.building = None;
        self.rts.monument = None;
        self.rts.object = None;
        self.select(None);
    }

    /// Toggle `slot` in the selection: a selected figure leaves, an unselected one joins (the
    /// Shift click of the world and of the quick-select portraits, `0x00A3E160` / `0x009F1B60`).
    pub(super) fn toggle_selected(&mut self, slot: u16) {
        let slots = toggled(&self.selection, slot);
        self.select_many(slots);
    }

    /// The first figure of the selection (INPUT-01-12).
    pub fn selected(&self) -> Option<u16> {
        self.selection.first().copied()
    }

    /// Whether the avatar is in the selection: only a selected avatar takes a right-click order
    /// or a cast (INPUT-01-12; the owner's round-35 finding). The engine's order senders walk the
    /// selection list and never fall back to the main figure (0x006A0480).
    pub fn hero_selected(&self) -> bool {
        self.selection.contains(&self.hero)
    }

    /// Every selected figure.
    pub fn selection(&self) -> &[u16] {
        &self.selection
    }

    /// The figure under the cursor, when it is a live one (the hover marker).
    pub fn hovered(&self) -> Option<u16> {
        self.hover
    }

    /// A left click in the world selects the figure under the cursor, or nothing (INPUT-01-12: a
    /// click that hits nothing clears the selection). Shift toggles the clicked figure in the
    /// selection; Ctrl takes the figures of [`Self::ctrl_group`] with it, and Ctrl+Shift adds them
    /// to the selection. A second click on the same figure within `input.double_click_ticks`
    /// selects every figure of its unit type within `input.double_click_radius` steps (ours: the
    /// original has no double click).
    pub(super) fn select_at(
        &mut self,
        at: (f32, f32),
        viewport: (u32, u32),
        shift: bool,
        ctrl: bool,
    ) {
        // Only the right click loots (the owner's r64 finding; INPUT-01-07: loot is the action
        // button's, `world_click`): a left click on a corpse or a chest opens nothing, and a
        // corpse is no figure to select, so it reads as the ground under it.
        let picked = self.select_figure_under(at, viewport).filter(|slot| {
            self.figure(*slot)
                .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
        });
        let now = self.sim_tick();
        let double = picked.is_some_and(|slot| {
            self.last_click.is_some_and(|(was, (x, y), tick)| {
                was == slot
                    && (at.0 - x).abs() < mouse::select_slack()
                    && (at.1 - y).abs() < mouse::select_slack()
                    && now.saturating_sub(tick) <= double_click_ticks()
            })
        });
        self.last_click = picked.map(|slot| (slot, at, now));
        match picked {
            Some(slot) if ctrl && self.is_own(slot) => self.select_with_group(&[slot], shift),
            Some(slot) if double => self.select_unit_near(slot),
            Some(slot) if shift => {
                eprintln!("spellforce: selection toggled figure {slot}");
                self.toggle_selected(slot);
            }
            Some(slot) => {
                if self.selection.as_slice() != [slot] {
                    eprintln!("spellforce: selected figure {slot}");
                }
                self.select(Some(slot));
            }
            None if shift => {}
            None => {
                if !self.selection.is_empty() {
                    eprintln!("spellforce: selection cleared");
                }
                self.select(None);
            }
        }
        // The select tool's mouse-up: the new selection's representative answers (101).
        self.voice_selected();
    }

    /// Whether the figure belongs to the player.
    fn is_own(&self, slot: u16) -> bool {
        self.figure(slot).is_some_and(|f| f.owner == self.player())
    }

    /// What a Ctrl click on `picked`, one of the player's own figures, takes with it (0x0096A842,
    /// INPUT-01-12): on the avatar or a hero the player's living heroes, the avatar leading when it
    /// was the one clicked; on any other figure every own figure of its unit row, or of its race
    /// where it has no row, of a like kind and within [`TYPE_SEARCH_RADIUS`] of the point the view
    /// is centred on. With Alt held the search leaves out the figures that stand waiting.
    fn ctrl_group(&self, picked: u16) -> Vec<u16> {
        use sf_game::figure::{figure_flags, KIND_AVATAR};
        let Some(clicked) = self.figure(picked) else {
            return Vec::new();
        };
        let kind = clicked.job.task;
        if picked == self.hero || matches!(kind, KIND_AVATAR | sf_game::heroes::KIND_HERO) {
            let mut group = self.quick_group(kind != sf_game::heroes::KIND_HERO);
            group.retain(|slot| {
                self.figure(*slot)
                    .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
            });
            return group;
        }
        let cell = |v: f32| (v / sf_render::std_camera::CELL_SIZE).max(0.0) as u16;
        let centre = Cell::new(cell(self.camera.target[0]), cell(self.camera.target[1]));
        let busy_only = self.held.is(LiveKey::Alt);
        self.world
            .figures()
            .filter(|(slot, f)| {
                f.owner == clicked.owner
                    && f.unit_id == clicked.unit_id
                    && (f.unit_id != 0 || f.race == clicked.race)
                    && same_kind(kind, f.job.task)
                    && !(busy_only && is_waiting(f.job.id.0))
                    && sf_game::spells::flight_distance(centre, f.cell) <= TYPE_SEARCH_RADIUS
                    && self.markable(*slot, f)
            })
            .map(|(slot, _)| slot)
            .collect()
    }

    /// Select `picked` and, when it is a single figure, its [`Self::ctrl_group`]; with `add` the
    /// player's figures selected before stay selected.
    pub(super) fn select_with_group(&mut self, picked: &[u16], add: bool) {
        let mut slots: Vec<u16> = Vec::new();
        if add {
            slots.extend(self.selection.iter().filter(|s| self.is_own(**s)));
        }
        let group = match picked {
            [only] => self.ctrl_group(*only),
            _ => Vec::new(),
        };
        for &slot in picked.iter().chain(&group) {
            if !slots.contains(&slot) {
                slots.push(slot);
            }
        }
        eprintln!("spellforce: Ctrl selected {} figure(s)", slots.len());
        self.select_many(slots);
    }

    /// Every drawn figure of the clicked one's unit type within `input.double_click_radius` steps of
    /// it, nearest first (the owner's double click; ours, INPUT-01-12 has none). The
    /// player's own figures only, and never a hero: a rune hero is unit-less (kind 9, unit_id 0
    /// — the workers' row), so a type grab off the hero would take every worker nearby. Clicking
    /// a hero selects the hero alone. The clicked figure leads, and the selection stops at
    /// [`feedback::MAX_SELECTION`].
    pub(super) fn select_unit_near(&mut self, picked: u16) {
        let Some(f) = self.figure(picked) else {
            return;
        };
        if f.job.task == sf_game::heroes::KIND_HERO {
            self.select(Some(picked));
            return;
        }
        let owner = f.owner;
        let unit = f.unit_id;
        let task = f.job.task;
        let origin = f.cell;
        let reach = u32::from(double_click_radius());
        let mut found: Vec<(u16, u32)> = self
            .world
            .figures()
            .filter(|(slot, f)| {
                *slot == picked
                    || (f.owner == owner
                        && f.unit_id == unit
                        && f.job.task != sf_game::heroes::KIND_HERO
                        && same_trade(task, f.job.task)
                        && self.markable(*slot, f)
                        && sf_game::handlers::chebyshev(f.cell, origin) <= reach)
            })
            .map(|(slot, f)| (slot, sf_game::handlers::chebyshev(f.cell, origin)))
            .collect();
        found.sort_by_key(|(slot, distance)| (*slot != picked, *distance, *slot));
        let slots: Vec<u16> = found.into_iter().map(|(slot, _)| slot).collect();
        eprintln!(
            "spellforce: double click selected {} figure(s) of unit {unit}",
            slots.len()
        );
        self.select_many(slots);
    }

    /// The figures a dragged rectangle would take: the player's own live figures whose body
    /// point falls inside it (INPUT-01-12's filter: the player's figures only, the first 100),
    /// in the original's portrait order (`0x00A29A40`: the avatar, the heroes, then the units by
    /// unit id). The release selects these (`box_select`); the drag already marks them the hover
    /// mark (the owner's round-62 drag-box item).
    pub(super) fn box_candidates(
        &self,
        a: (f32, f32),
        b: (f32, f32),
        viewport: (u32, u32),
    ) -> Vec<u16> {
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        let Some(owner) = self.figure(self.hero).map(|f| f.owner) else {
            return Vec::new();
        };
        let picked: Vec<(u16, f32)> = self
            .world
            .figures()
            .filter(|(slot, f)| {
                // A summon (the spell's pet, kind `KIND_PET`) is its caster's creature but not the
                // player's to command (SPELL-01-27, the sim refuses its orders): a rectangle takes
                // the figures the player commands only; a click still selects one (select12 b).
                f.owner == owner
                    && f.job.task != sf_game::figure::KIND_PET
                    && self.markable(*slot, f)
            })
            .filter_map(|(slot, f)| {
                let px = self.box_reach(slot, f, (x0, y0, x1, y1), viewport)?;
                Some((slot, px))
            })
            .collect();
        // The original's portrait order (`0x00A29A40`), not left to right: a box feeds the same
        // selection list the portraits are sorted from.
        let mut slots: Vec<u16> = picked.into_iter().map(|p| p.0).collect();
        self.order_selection(&mut slots);
        slots
    }

    /// A dragged rectangle selects the player's own live figures inside it (INPUT-01-12: a box
    /// takes the player's figures only, the first 100). Shift adds the box's figures to the
    /// selection (the owner's rule; INPUT-01-12's manual text toggles each picked figure, which
    /// would drop a figure both boxes hold). A box that holds none clears the selection, as a
    /// click on empty ground does. With Ctrl held a box around exactly one figure takes that
    /// figure's [`Self::ctrl_group`] too (0x00A3D920).
    pub(super) fn box_select(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        viewport: (u32, u32),
        shift: bool,
        ctrl: bool,
    ) {
        if self.figure(self.hero).is_none() {
            return;
        }
        let mut slots: Vec<u16> = self.box_candidates(a, b, viewport);
        if ctrl && slots.len() == 1 {
            self.select_with_group(&slots, shift);
            self.voice_selected();
            return;
        }
        if shift {
            for slot in self.selection.iter().copied() {
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            eprintln!(
                "spellforce: box added to the selection: {} figure(s)",
                slots.len()
            );
        } else {
            eprintln!("spellforce: box selected {} figure(s)", slots.len());
        }
        self.select_many(slots);
        // The select tool's mouse-up (the rectangle form): the representative answers (101).
        self.voice_selected();
    }

    /// The selection after a tick (r63, the owner's row "Dead units leave the selection; a revived
    /// hero is re-added"). A dead figure cannot be selected: the engine's left click on a corpse
    /// opens its loot instead of picking it (LOOT-01-7, INPUT-01-19), so a figure that dies leaves
    /// the selection - the portraits, the command row and the group orders stop naming it. The
    /// place it held is remembered, and a figure alive again in the same slot (a resurrection
    /// spell, a script's revive) is put back there. The avatar's own death is the death screen's
    /// business (`CAMPAIGN-01` respawn): its slot stays in the selection while it lies dead so the
    /// survivor's row is not rebuilt, and it is back when the avatar stands again.
    pub fn prune_selection(&mut self) {
        // A hero that fell and was summoned again re-enters the command groups it was in before
        // the recall filters its dead id out (owner's answer 2026-11-15, INPUT-01-19).
        self.ctrl_group_refollow();
        let world = &self.world;
        let hero = self.hero;
        let dead = |slot: u16| {
            slot != hero
                && world
                    .figure(slot)
                    .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD))
        };
        // A slot that is gone from the world - a vanished figure, a map change, the freed slot of a
        // script's `clear` - holds no figure to show a portrait or a command row for, and no place
        // to come back to: it leaves without being parked (r64; before this it stayed selected
        // forever, pointing at an empty slot).
        let gone = |slot: u16| slot != hero && world.figure(slot).is_none_or(|f| f.is_free());
        let old = std::mem::take(&mut self.selection);
        let mut selection = old.clone();
        selection_after_tick(&mut selection, &mut self.revive_selection, dead, gone);
        if selection == old {
            self.selection = selection;
        } else {
            // Through the setter: the portraits, the command row and the groups follow.
            self.select_many(selection);
        }
    }

    /// Keep the command groups following a hero that fell and is summoned again.
    ///
    /// A group holds figure ids (INPUT-01-13b) and the engine's summoning gives a hero a **new**
    /// figure (HERO-01-05, the rune stays on the board), so the dead id of a fallen hero would be
    /// filtered out of every later recall forever - the owner's "heroes should re-enter the
    /// commandgroups upon revival" (his answer of 2026-11-15 to the INPUT-01-19 row). The player's
    /// hero slot whose death cleared the summon map is named by the sim's `HeroEvent::Died`
    /// (`crates/sf-game/src/heroes.rs`); the hero's current figure is the slot's summoned one. Runs
    /// per tick with the selection's own prune. **Deviation:** the engine stores bare ids and a
    /// re-summoned hero stays out of its groups (INPUT-01-13b).
    ///
    /// r66: the sim never drains its hero events, so each `Died` is read **once** (a stale one
    /// used to match a figure id the world had since reused for another unit and swap that unit
    /// into the group in the hero's place), and a fallen hero's id is replaced only while it
    /// still names the fallen hero: when the slot is reused by another figure the stale id leaves
    /// the groups instead of becoming that figure.
    fn ctrl_group_refollow(&mut self) {
        let events = &self.world.heroes.events;
        self.hero_refollow.read(events.len(), |seen| {
            events
                .iter()
                .skip(seen)
                .filter_map(|e| match e {
                    sf_game::heroes::HeroEvent::Died {
                        player,
                        slot,
                        figure,
                    } => Some((*figure, *player, *slot)),
                    _ => None,
                })
                .collect()
        });
        let world = &self.world;
        refollow_hero_groups(
            &mut self.ctrl_groups,
            &mut self.hero_refollow.waiting,
            |player, place| world.summoned_hero(player, place),
            |figure| match world.figure(figure) {
                Some(f) if !f.is_free() && f.has_flag(sf_game::figure::figure_flags::DEAD) => {
                    OldFigure::Dead
                }
                Some(f) if !f.is_free() && f.job.task == sf_game::heroes::KIND_HERO => {
                    OldFigure::Revived
                }
                _ => OldFigure::Reused,
            },
        );
    }
}

/// The fallen heroes whose command-group entries wait for a re-summon (`Game::ctrl_group_refollow`).
#[derive(Debug, Default)]
pub struct HeroRefollow {
    /// How many of the sim's hero events were read already (the list only ever grows).
    seen: usize,
    /// `(fallen figure, player, hero place)` per hero that fell and is not back yet.
    waiting: Vec<(u16, u16, u8)>,
}

impl HeroRefollow {
    /// Take the hero events that arrived since the last read; `fresh(seen)` returns the deaths
    /// among the events from index `seen` on. A shorter list (a new world) starts afresh.
    fn read(&mut self, total: usize, fresh: impl FnOnce(usize) -> Vec<(u16, u16, u8)>) {
        if total < self.seen {
            self.seen = 0;
            self.waiting.clear();
        }
        if total > self.seen {
            self.waiting.extend(fresh(self.seen));
            self.seen = total;
        }
    }
}

/// What a fallen hero's figure id names now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OldFigure {
    /// Still the fallen hero's corpse.
    Dead,
    /// The same figure stands again (a resurrection): the id stays valid.
    Revived,
    /// The slot is free or another unit took it: the id names the wrong figure.
    Reused,
}

/// Replace, in every command group, the id of a hero that fell with the figure the player
/// summoned again for the same hero place ([`Game::ctrl_group_refollow`]). `waiting` holds the
/// fallen `(figure, player, place)`; an entry is settled when the hero is back (its id is
/// replaced), when the same figure lives again or when its slot was reused (the stale id leaves
/// the groups). A pure function so the rule is testable without a window.
pub fn refollow_hero_groups(
    groups: &mut [Vec<u16>],
    waiting: &mut Vec<(u16, u16, u8)>,
    current: impl Fn(u16, u8) -> Option<u16>,
    old: impl Fn(u16) -> OldFigure,
) {
    waiting.retain(|&(figure, player, place)| {
        if let Some(now) = current(player, place) {
            for group in groups.iter_mut() {
                if group.contains(&now) {
                    group.retain(|m| *m != figure);
                } else {
                    for member in group.iter_mut().filter(|m| **m == figure) {
                        *member = now;
                    }
                }
            }
            return false;
        }
        match old(figure) {
            OldFigure::Dead => true,
            OldFigure::Revived => false,
            OldFigure::Reused => {
                for group in groups.iter_mut() {
                    group.retain(|m| *m != figure);
                }
                false
            }
        }
    });
}

/// The selection after one tick, given which figures are dead and which slots are gone: `parked`
/// holds the figures that left it **for death** with the place each held, and every figure of it
/// that is alive again re-enters there, in parked order; a slot that is gone leaves without a
/// parked place. A pure function so the rule is testable without a window.
pub fn selection_after_tick(
    selection: &mut Vec<u16>,
    parked: &mut Vec<(usize, u16)>,
    dead: impl Fn(u16) -> bool,
    gone: impl Fn(u16) -> bool,
) {
    let mut back = Vec::new();
    parked.retain(|(at, slot)| {
        if gone(*slot) {
            return false;
        }
        if dead(*slot) {
            return true;
        }
        back.push((*at, *slot));
        false
    });
    // Insert the last place first, so several figures that held the same place keep their order.
    back.sort_unstable();
    for (at, slot) in back.into_iter().rev() {
        if !selection.contains(&slot) {
            let at = at.min(selection.len());
            selection.insert(at, slot);
        }
    }
    let mut i = 0;
    while let Some(&slot) = selection.get(i) {
        if gone(slot) {
            selection.remove(i);
        } else if dead(slot) {
            selection.remove(i);
            parked.push((i, slot));
        } else {
            i += 1;
        }
    }
}

/// `selection` with `figure` toggled: removed when it is there, appended when it is not.
fn toggled(selection: &[u16], figure: u16) -> Vec<u16> {
    let mut slots = selection.to_vec();
    if let Some(at) = slots.iter().position(|s| *s == figure) {
        slots.remove(at);
    } else {
        slots.push(figure);
    }
    slots
}

/// The selection after a click on a quick-select portrait with the modifiers held
/// (`0x009F1B60`, UI-01-322), or `None` for a plain click (the caller keeps its own rule):
/// Shift toggles `figure`; Ctrl takes the whole `group` (the avatar's button groups the avatar
/// and every hero, a hero's the five hero places); Ctrl+Shift toggles the group - any of its
/// figures selected removes all of them, none adds all. A pure function so the rule is testable
/// without a window.
pub(super) fn portrait_click_selection(
    selection: &[u16],
    figure: u16,
    group: &[u16],
    shift: bool,
    ctrl: bool,
) -> Option<Vec<u16>> {
    if ctrl {
        if !shift {
            return Some(group.to_vec());
        }
        if group.iter().any(|f| selection.contains(f)) {
            Some(
                selection
                    .iter()
                    .copied()
                    .filter(|s| !group.contains(s))
                    .collect(),
            )
        } else {
            let mut slots = selection.to_vec();
            slots.extend(group.iter().copied().filter(|f| !selection.contains(f)));
            Some(slots)
        }
    } else if shift {
        Some(toggled(selection, figure))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        portrait_click_selection, refollow_hero_groups, selection_after_tick, HeroRefollow,
        OldFigure,
    };

    /// The owner's answer of 2026-11-15 (INPUT-01-19): a hero that fell and is summoned again
    /// re-enters the command groups it was in. The groups hold figure ids, and the re-summon gives
    /// the hero a new one, so the dead id is replaced by the hero's current figure; a hero that
    /// was not summoned again leaves the group as it is (the recall filters it out).
    #[test]
    fn a_resummoned_hero_re_enters_its_command_groups() {
        let mut groups = vec![vec![3u16, 7], Vec::new(), vec![12, 7]];
        // Figure 7 was the hero of place 1 of player 1 and fell; the rune was summoned again into
        // figure 21.
        let mut waiting = vec![(7u16, 1u16, 1u8)];
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |player, place| (player == 1 && place == 1).then_some(21),
            |_| OldFigure::Dead,
        );
        assert_eq!(groups, vec![vec![3, 21], Vec::new(), vec![12, 21]]);
        assert!(waiting.is_empty(), "the entry is settled");
        // Not summoned again yet: the groups stay as they are and the entry waits.
        let mut groups = vec![vec![3u16, 7]];
        let mut waiting = vec![(7u16, 1u16, 1u8)];
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |_p, _s| None,
            |_| OldFigure::Dead,
        );
        assert_eq!(groups, vec![vec![3, 7]]);
        assert_eq!(waiting.len(), 1);
    }

    /// r66 (owner: random other units, e.g. dead orcs, joined the control group instead of the
    /// revived hero): the sim's `Died` events are never drained, so a stale one named a figure id
    /// the world had reused for an orc, and the orc was swapped for / added next to the hero. Now
    /// the event is read once, and a fallen hero's id whose slot was taken by another unit leaves
    /// the groups instead of naming that unit. On the base the stale id 7 stayed in the group and named the orc.
    #[test]
    fn a_reused_slot_never_puts_another_unit_into_the_group() {
        // The hero fell as figure 7; its slot was reused by an orc before any re-summon.
        let mut groups = vec![vec![3u16, 7]];
        let mut waiting = vec![(7u16, 1u16, 1u8)];
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |_p, _s| None,
            |_| OldFigure::Reused,
        );
        assert_eq!(groups, vec![vec![3]], "the stale id left");
        assert!(waiting.is_empty());
        // A player groups that orc later (it is figure 7 again); the old death must not touch it.
        if let Some(group) = groups.first_mut() {
            group.push(7);
        }
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |_p, _s| Some(21),
            |_| OldFigure::Dead,
        );
        assert_eq!(
            groups,
            vec![vec![3, 7]],
            "the settled death is not read again"
        );
        // The hero summoned again while the group already holds it: no duplicate.
        let mut groups = vec![vec![7u16, 21]];
        let mut waiting = vec![(7u16, 1u16, 1u8)];
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |_p, _s| Some(21),
            |_| OldFigure::Dead,
        );
        assert_eq!(groups, vec![vec![21]]);
        // A resurrected hero keeps its id.
        let mut groups = vec![vec![7u16]];
        let mut waiting = vec![(7u16, 1u16, 1u8)];
        refollow_hero_groups(
            &mut groups,
            &mut waiting,
            |_p, _s| None,
            |_| OldFigure::Revived,
        );
        assert_eq!(groups, vec![vec![7]]);
    }

    /// The events list only grows: each death is taken once, a shorter list starts afresh.
    #[test]
    fn hero_events_are_read_once() {
        let mut state = HeroRefollow::default();
        let deaths = |seen: usize| vec![(seen as u16, 1u16, 1u8)];
        state.read(3, deaths);
        assert_eq!(state.waiting, vec![(0, 1, 1)]);
        let mut called = false;
        state.read(3, |_| {
            called = true;
            Vec::new()
        });
        assert!(!called, "nothing new");
        state.read(5, deaths);
        assert_eq!(state.waiting, vec![(0, 1, 1), (3, 1, 1)]);
        state.read(1, |_| Vec::new());
        assert!(state.waiting.is_empty(), "a new world starts afresh");
    }

    /// The owner's r63 row: a dead unit leaves the selection and a revived one is put back where
    /// it stood in it.
    #[test]
    fn a_dead_figure_leaves_and_a_revived_one_returns() {
        let mut selection = vec![7, 9, 11];
        let mut parked = Vec::new();
        let dead = |slot: u16| slot == 9;
        let none = |_: u16| false;
        selection_after_tick(&mut selection, &mut parked, dead, none);
        assert_eq!(selection, vec![7, 11], "the dead figure is out");
        assert_eq!(parked, vec![(1, 9)], "its place is kept");
        // Still dead: nothing changes, and the tick is idempotent.
        selection_after_tick(&mut selection, &mut parked, dead, none);
        assert_eq!(
            (selection.clone(), parked.clone()),
            (vec![7, 11], vec![(1, 9)])
        );
        // Revived: it comes back to the second place of the selection.
        let alive = |_: u16| false;
        selection_after_tick(&mut selection, &mut parked, alive, none);
        assert_eq!(selection, vec![7, 9, 11], "the revived figure is re-added");
        assert!(parked.is_empty());
    }

    /// A figure whose slot is **gone** (a vanish, a freed slot) leaves the selection and is not
    /// parked: there is no figure to show and no place to come back to (r64). It must not keep a
    /// portrait or a command row, and a later figure that reuses the slot is not "the same".
    #[test]
    fn a_gone_slot_leaves_without_a_parked_place() {
        let mut selection = vec![2, 5, 8];
        let mut parked = Vec::new();
        let dead = |slot: u16| slot == 5;
        let gone = |slot: u16| slot == 8;
        selection_after_tick(&mut selection, &mut parked, dead, gone);
        assert_eq!(
            selection,
            vec![2],
            "both the dead and the gone figure are out"
        );
        assert_eq!(parked, vec![(1, 5)], "only the dead one is parked");
        // The parked figure comes back; the gone one does not.
        selection_after_tick(&mut selection, &mut parked, |_| false, gone);
        assert_eq!(
            selection,
            vec![2, 5],
            "the revived one is back, the gone one is not"
        );
        assert!(parked.is_empty());
    }

    /// A selection that dies out completely leaves nothing behind and parks every figure.
    #[test]
    fn a_whole_selection_can_die() {
        let mut selection = vec![3, 4];
        let mut parked = Vec::new();
        let none = |_: u16| false;
        selection_after_tick(&mut selection, &mut parked, |_| true, none);
        assert!(selection.is_empty());
        assert_eq!(parked, vec![(0, 3), (0, 4)]);
        selection_after_tick(&mut selection, &mut parked, |_| false, none);
        assert_eq!(selection, vec![3, 4], "both return in their old order");
    }

    /// UI-01-322: Shift on a portrait toggles its figure (0x009F1B60).
    #[test]
    fn a_portrait_shift_click_toggles_one_figure() {
        assert_eq!(
            portrait_click_selection(&[5, 7], 7, &[], true, false),
            Some(vec![5]),
            "a selected figure leaves"
        );
        assert_eq!(
            portrait_click_selection(&[5], 7, &[], true, false),
            Some(vec![5, 7]),
            "an unselected one joins"
        );
    }

    /// UI-01-322: Ctrl takes the whole group, replacing the selection.
    #[test]
    fn a_portrait_ctrl_click_takes_the_quick_group() {
        let group = [1u16, 2, 3];
        assert_eq!(
            portrait_click_selection(&[9], 1, &group, false, true),
            Some(group.to_vec()),
            "the group replaces what was selected"
        );
    }

    /// UI-01-322: Ctrl+Shift toggles the group whole - one of it selected takes all out, none
    /// adds all - and leaves figures outside the group alone.
    #[test]
    fn a_portrait_ctrl_shift_click_toggles_the_quick_group() {
        let group = [1u16, 2, 3];
        assert_eq!(
            portrait_click_selection(&[9], 1, &group, true, true),
            Some(vec![9, 1, 2, 3]),
            "none of the group selected: it is added to the rest"
        );
        assert_eq!(
            portrait_click_selection(&[9, 2], 1, &group, true, true),
            Some(vec![9]),
            "one of the group selected: the whole group leaves"
        );
    }

    /// A plain portrait click carries no modifier rule; the button's own plain rule runs.
    #[test]
    fn a_plain_portrait_click_is_the_buttons_own_rule() {
        assert_eq!(portrait_click_selection(&[5], 7, &[7], false, false), None);
    }
}
