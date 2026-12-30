// SPDX-License-Identifier: GPL-3.0-or-later
//! The building upgrade buttons (UI-01-79, RTS-01-37): what a selected building offers, with the
//! cost, the availability and the progress of a running one; the click sends command `0xFA6`.
//!
//! The original builds them in 0x00A46330 from the upgrade rows of the building's type.

use sf_game::rts::upgrades::{is_siege, is_swarm};
use sf_game::rts::BuildingRecord;
use sf_ui::rtspanel::{ActionIcon, RtsAction, RtsButton};

use super::Game;

/// The slider's value for a running upgrade (0x00A46330): `100 - ticks left * 100 / total`,
/// shown as full from 97 up.
pub(super) fn progress_percent(ticks_left: u16, total_ticks: u16) -> u8 {
    let total = u32::from(total_ticks.max(1));
    let left = u32::from(ticks_left) * 100 / total;
    let pct = 100u32.saturating_sub(left).min(100) as u8;
    if pct > 0x60 {
        100
    } else {
        pct
    }
}

impl Game {
    /// The building's running upgrade: its id and the slider's percent.
    pub(super) fn upgrade_progress(&self, building: u16) -> Option<(u16, u8)> {
        let u = self.world.rts.upgrading.get(&building)?;
        let total = self
            .world
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.upgrades.get(&u.upgrade))
            .map_or(1, |d| d.ticks());
        Some((u.upgrade, progress_percent(u.ticks, total)))
    }

    /// The upgrade buttons of an own, finished building (0x00A46330): one per upgrade row of the
    /// building's type, in id order. A button is greyed out while the building runs an upgrade,
    /// while the id is on the player's list (held, with the check mark), for a swarm while ten
    /// units of it live, for a destructor plan without room in the army, and while a cost is
    /// missing.
    pub(super) fn upgrade_buttons(&self, building: u16, r: &BuildingRecord) -> Vec<RtsButton> {
        let player = self.player();
        let w = &self.world;
        let Some(catalog) = w.rts.catalog.as_ref() else {
            return Vec::new();
        };
        let running = w.rts.upgrading.contains_key(&building);
        let side = sf_game::rts::goods::side_of_race(r.race);
        self.army_level_button(r)
            .into_iter()
            .chain(
                catalog
                    .upgrades
                    .values()
                    .filter(|d| d.building == r.kind)
                    .map(|d| {
                        let held = w.holds_upgrade(player, d.id);
                        let mut alerts = Vec::new();
                        let stock = w.rts.stocks.get(player);
                        for (good, need) in &d.cost {
                            let have = stock.amount(side, *good);
                            if have < u32::from(*need) {
                                alerts
                                    .push(format!("{}: {have}/{need}", self.rts.texts.good(*good)));
                            }
                        }
                        // The engine's families are shipped upgrade ids (FACTION-01).
                        if is_swarm(w.engine_upgrade(d.id)) && w.live_swarm(player, r.race) >= 10 {
                            alerts.push("The swarm is at full strength".into());
                        }
                        if is_siege(w.engine_upgrade(d.id))
                            && w.army_count(player, side) + 2 >= w.army_cap_of(player, side)
                        {
                            alerts.push("The army is at its cap".into());
                        }
                        let name = self
                            .rts
                            .texts
                            .upgrade_name
                            .get(&d.id)
                            .cloned()
                            .unwrap_or_else(|| format!("Upgrade {}", d.id));
                        RtsButton {
                            portrait: None,
                            icon: None,
                            action_icon: Some(if held {
                                ActionIcon::UpgradeHeld(d.id)
                            } else {
                                ActionIcon::Upgrade(d.id)
                            }),
                            caption: name.chars().take(4).collect(),
                            // The tooltip adds the state and the cost line (`command_facts`).
                            tip: name,
                            enabled: !running && !held && alerts.is_empty(),
                            alerts,
                            ext: (d.tip_id != 0).then_some(d.tip_id),
                            count: None,
                            action: RtsAction::Upgrade {
                                building,
                                upgrade: d.id,
                            },
                        }
                    }),
            )
            .collect()
    }

    /// The army-level button (0x00A46AC0, `ui_btn_unit_upgrade`) of a race's **headquarters**: the
    /// next level of the race's side for its food price, while the headquarters allows one (small
    /// 4, medium 6, large 9). Round 44: it sat on the monument's command row before, where the
    /// original has no such icon; the original gates it by the headquarters (UI-01-87).
    fn army_level_button(&self, r: &BuildingRecord) -> Option<RtsButton> {
        use sf_game::rts::monument::{ARMY_LEVEL_FOOD, HEADQUARTERS};
        let race = r.race;
        let w = &self.world;
        // The race's headquarters: its faction's (the race table's row, FACTION-01), else the
        // engine's table.
        let (small, medium, large) = match w.faction(race) {
            Some(f) => f.headquarters,
            None => *HEADQUARTERS.get(usize::from(race).checked_sub(1)?)?,
        };
        if ![small, medium, large].contains(&r.kind) {
            return None;
        }
        let player = self.player();
        let side = sf_game::rts::goods::side_of_race(race);
        let next = w.army_level_of(player, side).saturating_add(1);
        if next > w.army_level_limit(player, race) {
            return None;
        }
        let price = *ARMY_LEVEL_FOOD.get(usize::from(next))?;
        let food = sf_game::rts::goods::good::FOOD;
        let stock = w.rts.stocks.get(player);
        let afford = stock.affords(side, &[(food, price)]);
        // The hint is the whole title; the units and the food stand in the extended text
        // (0x119). Without the install's words ours names both.
        let tip = if self.rts.texts.upgrade.is_empty() {
            format!(
                "Upgrade {next}: {}",
                self.rts.texts.cost_text(&[(food, price)])
            )
        } else {
            self.rts.texts.upgrade.clone()
        };
        Some(RtsButton {
            portrait: None,
            icon: None,
            action_icon: None,
            caption: "Lv".into(),
            tip,
            enabled: afford,
            alerts: if afford {
                Vec::new()
            } else {
                vec![format!(
                    "{}: {}/{}",
                    self.rts.texts.good(food),
                    stock.amount(side, food),
                    price
                )]
            },
            ext: Some(sf_ui::tipdata::rts::ARMY_LEVEL),
            count: Some(u16::from(next)),
            action: RtsAction::ArmyLevel {
                side: u8::try_from(side).unwrap_or(0),
                level: next,
            },
        })
    }

    /// The click on an upgrade button: command `0xFA6` (0x00726F40).
    pub(super) fn buy_upgrade(&mut self, building: u16, upgrade: u16) {
        let player = self.player();
        self.ui_sound(sf_sound::UiCue::Click);
        self.queue(sf_game::Command::Upgrade {
            player,
            building,
            upgrade,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::progress_percent;

    #[test]
    fn the_slider_counts_up_and_is_full_from_97() {
        assert_eq!(progress_percent(1200, 1200), 0);
        assert_eq!(progress_percent(600, 1200), 50);
        assert_eq!(progress_percent(30, 1200), 100);
        assert_eq!(progress_percent(0, 0), 100);
    }
}
