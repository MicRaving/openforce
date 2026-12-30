// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::battle::{BattleRules, RaceBattle};
use crate::figure::HateEntry;
use crate::job::JobTable;
use crate::map::MapGrid;

const DEER: u8 = 131;
const ORC: u8 = 100;

fn rules() -> BattleRules {
    let deer = RaceBattle {
        faction: ANIMAL_FACTION,
        group_size_max: 3,
        group_chance: 10,
        flee: 100,
        ai_flags: 2,
        ..RaceBattle::default()
    };
    let orc = RaceBattle {
        faction: 6,
        group_size_max: 7,
        group_chance: 0,
        ai_flags: 2,
        ..RaceBattle::default()
    };
    BattleRules::from_rows(&[(DEER, deer), (ORC, orc)], &[])
}

fn world() -> World {
    let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
    let mut w = World::new(MapGrid::flat(64), jobs);
    w.set_battle_rules(rules());
    w.enable_creature_ai();
    w
}

fn figure(race: u8, clan: u8, x: u16, y: u16) -> Figure {
    let mut f = Figure {
        race,
        clan,
        unit_id: 1,
        cell: Cell::new(x, y),
        level: 2,
        ..Figure::default()
    };
    f.job.id = JobId::WARRIOR_NOTHING;
    f
}

fn number(n: f64) -> AiValue {
    AiValue::Number(n)
}

fn table(fields: &[(&str, AiValue)]) -> AiValue {
    AiValue::Table(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

#[test]
fn the_pass_falls_on_ticks_eleven_twenty_one_and_so_on() {
    assert!(!World::is_ai_tick_for(1, 10));
    assert!(World::is_ai_tick_for(11, 10));
    assert!(World::is_ai_tick_for(21, 10));
    assert!(!World::is_ai_tick_for(20, 10));
    // The period is a rule (round 47): a mod's `sim.ai_period` moves the pass.
    assert!(World::is_ai_tick_for(5, 4));
    assert!(!World::is_ai_tick_for(6, 4));
}

#[test]
fn goals_come_from_ai_lua_or_the_race_flags() {
    assert_eq!(GoalKind::of_race_flags(Some(2)), GoalKind::Idle);
    assert_eq!(GoalKind::of_race_flags(Some(4)), GoalKind::Nomadic);
    assert_eq!(GoalKind::of_race_flags(Some(8)), GoalKind::Nomadic);
    assert_eq!(GoalKind::of_race_flags(Some(0x10)), GoalKind::Agressive);
    assert_eq!(GoalKind::of_race_flags(Some(0x40)), GoalKind::Script);
    assert_eq!(GoalKind::of_race_flags(Some(1)), GoalKind::Default);
    assert_eq!(GoalKind::of_race_flags(None), GoalKind::Idle);
    assert_eq!(GoalKind::from_number(2), None);
    let mut w = world();
    let mut script = AiScript::default();
    script
        .clans
        .insert(5, [("Goal".to_string(), number(6.0))].into_iter().collect());
    w.set_ai_script(script);
    w.insert(1, figure(ORC, 5, 10, 10));
    w.insert(2, figure(ORC, 6, 20, 20));
    w.tick = 11;
    w.creature_pass();
    assert_eq!(w.ai.clans[&5].goal.kind, GoalKind::Script);
    assert_eq!(w.ai.clans[&6].goal.kind, GoalKind::Idle, "the race default");
}

#[test]
fn animals_join_clan_zero_and_the_race_arm_takes_the_others_but_not_npcs_or_owned() {
    // AI-01-03, the auto clan (0x006CD2B0): the animal faction joins clan 0; every other
    // figure with no clan byte joins the clan of its race or the lowest free clan made for
    // it; an npc figure and an owned figure join no strategy clan. (This replaces the older
    // expectation that a clanless orc joined none: the engine body makes its clan.)
    let mut w = world();
    w.insert(1, figure(DEER, 0, 10, 10));
    w.insert(2, figure(ORC, 0, 12, 10));
    let mut npc = figure(ORC, 3, 14, 10);
    npc.npc_id = 77;
    w.insert(3, npc);
    let mut owned = figure(ORC, 3, 16, 10);
    owned.owner = 1;
    w.insert(4, owned);
    w.tick = 11;
    w.creature_pass();
    assert_eq!(w.ai.member_of.get(&1), Some(&0));
    assert_eq!(
        w.ai.member_of.get(&2),
        Some(&1),
        "the lowest free clan, made for the orc"
    );
    assert_eq!(w.ai.clans[&1].race, ORC);
    assert_eq!(w.ai.member_of.get(&3), None);
    assert_eq!(w.ai.member_of.get(&4), None);
    assert_eq!(w.ai.clans[&0].race, ANY_RACE);
}

#[test]
fn the_race_arm_joins_the_existing_clan_of_its_race_searching_downwards() {
    // 0x006CCCA0 walks the clan map downwards from its count: with two orc clans standing,
    // a clanless orc joins the higher one, not the lowest.
    let mut w = world();
    w.insert(1, figure(ORC, 5, 10, 10));
    w.insert(2, figure(ORC, 9, 12, 10));
    w.insert(3, figure(ORC, 0, 14, 10));
    w.tick = 11;
    w.creature_pass();
    assert_eq!(w.ai.member_of.get(&3), Some(&9));
}

#[test]
fn the_clan_zero_flag_admits_only_factions_four_and_the_alt() {
    // Figure flag 0x10000 (0x006CD2B0): factions 4 and 0x12 join clan 0, any other faction
    // gets no clan. Without the flag the orc takes the race arm instead.
    const ALT: u8 = 120;
    let alt = RaceBattle {
        faction: 0x12,
        ..RaceBattle::default()
    };
    let mut w = World::new(
        MapGrid::flat(64),
        JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]),
    );
    w.set_battle_rules(BattleRules::from_rows(
        &[
            (
                DEER,
                RaceBattle {
                    faction: ANIMAL_FACTION,
                    ..RaceBattle::default()
                },
            ),
            (
                ORC,
                RaceBattle {
                    faction: 6,
                    ..RaceBattle::default()
                },
            ),
            (ALT, alt),
        ],
        &[],
    ));
    w.enable_creature_ai();
    let flagged = |race: u8, x: u16| {
        let mut f = figure(race, 0, x, 10);
        f.flags |= CLAN_ZERO_ONLY;
        f
    };
    w.insert(1, flagged(ALT, 10));
    w.insert(2, flagged(ORC, 12));
    w.insert(3, flagged(DEER, 14));
    w.tick = 11;
    w.creature_pass();
    assert_eq!(
        w.ai.member_of.get(&1),
        Some(&0),
        "faction 0x12 takes clan 0"
    );
    assert_eq!(
        w.ai.member_of.get(&2),
        None,
        "faction 6 with the flag takes none"
    );
    assert_eq!(
        w.ai.member_of.get(&3),
        Some(&0),
        "the animal faction takes clan 0"
    );
}

#[test]
fn a_pet_and_a_no_auto_clan_unit_take_no_strategy_clan() {
    // Kind 12 (the pet) takes byte 0 only (0x006CD2B0's first arm), and a unit in GameData's
    // +0x48 set - ours reads it as flag bit 24 - keeps clan 0 with no strategy.
    let mut w = world();
    let mut pet = figure(DEER, 0, 10, 10);
    pet.job.task = crate::figure::KIND_PET;
    w.insert(1, pet);
    let mut beast = figure(DEER, 0, 12, 10);
    beast.flags |= NO_AUTO_CLAN;
    w.insert(2, beast);
    w.tick = 11;
    w.creature_pass();
    assert_eq!(w.ai.member_of.get(&1), None, "a pet joins no clan");
    assert_eq!(w.ai.member_of.get(&2), None, "a set unit joins no clan");
}

#[test]
fn an_owned_figure_takes_its_players_clan_byte_plus_twenty_eight() {
    // 0x006CD2B0's owned arm: clan 28 + the player's byte at +0x14E (map value 0 when no
    // lobby wrote the seat). `assign_ai_clan` writes it; `clan_byte` reads it back.
    let mut w = world();
    w.set_clan(7, 3);
    let mut owned = figure(ORC, 0, 10, 10);
    owned.owner = 7;
    w.insert(1, owned);
    assert_eq!(w.assign_ai_clan(1), Some(31));
    assert_eq!(w.figure(1).unwrap().clan, 31);
    assert_eq!(w.clan_byte(w.figure(1).unwrap()), 31);
    // The campaign player (no seat byte) is clan 28.
    let mut hero = figure(ORC, 0, 12, 10);
    hero.owner = 1;
    w.insert(2, hero);
    assert_eq!(w.assign_ai_clan(2), Some(PLAYER_CLAN));
    // An unowned figure counts in its own byte.
    let mut free = figure(ORC, 9, 14, 10);
    free.owner = 0;
    w.insert(3, free);
    assert_eq!(w.clan_byte(w.figure(3).unwrap()), 9);
}

#[test]
fn a_spawn_without_a_free_clan_takes_clan_zero() {
    // 0x006CDD70 finds no free clan in 1..=27 and answers 0: the figure joins clan 0.
    let mut w = world();
    for c in 1..=MAX_AI_CLAN {
        w.ai.vacant.insert(c, 0);
    }
    w.insert(1, figure(ORC, 0, 10, 10));
    assert_eq!(w.assign_ai_clan(1), Some(0));
    assert_eq!(w.figure(1).unwrap().clan, 0);
}

#[test]
fn the_first_trigger_erases_only_the_raceless_vacant_clans() {
    // 0x006CD430 -> 0x006CD220: on the platform's first AI call the clan entries with no
    // strategy and race 0 are erased; a vacant entry with a race stands.
    let mut w = world();
    w.ai.vacant.insert(3, 0);
    w.ai.vacant.insert(4, 9);
    w.ai.first_trigger = true;
    w.tick = 5;
    w.creature_pass();
    assert_eq!(w.ai.vacant.len(), 1);
    assert_eq!(w.ai.vacant.get(&4), Some(&9));
    assert!(!w.ai.first_trigger);
}

#[test]
fn idle_groups_are_cut_from_the_lowest_ids_and_keep_their_members() {
    let mut w = world();
    for i in 1..=4 {
        w.insert(i, figure(DEER, 0, 10 + i * 3, 10));
    }
    w.tick = 11;
    w.creature_pass();
    let goal = &w.ai.clans[&0].goal;
    assert_eq!(goal.group_size, 3);
    let groups: Vec<Vec<u16>> = goal
        .groups
        .iter()
        .filter(|(id, _)| **id != goal.pool)
        .map(|(_, g)| g.members.iter().copied().collect())
        .collect();
    assert_eq!(groups, vec![vec![1, 2, 3], vec![4]]);
    assert!(goal.groups[&goal.pool].members.is_empty());
    assert_eq!(w.figure(2).unwrap().activity, 1);
    assert_eq!(w.figure(2).unwrap().group_leader, 1);
    // A deer that shows later gets a group of its own; the first group is not refilled.
    w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
    w.insert(9, figure(DEER, 0, 40, 40));
    w.tick = 21;
    w.creature_pass();
    let goal = &w.ai.clans[&0].goal;
    let sizes: Vec<usize> = goal
        .groups
        .iter()
        .filter(|(id, _)| **id != goal.pool)
        .map(|(_, g)| g.members.len())
        .collect();
    assert_eq!(sizes, vec![2, 1, 1]);
}

#[test]
fn a_group_waits_on_its_counter_and_figures_in_a_fight_draw_nothing() {
    let mut w = world();
    w.insert(5, figure(DEER, 0, 30, 30));
    w.tick = 11;
    w.creature_pass();
    let f = w.figure(5).unwrap();
    assert_eq!(f.next_job.id, JobId::GOTO);
    assert_eq!(f.next_job.walking_mode, 0);
    let (gx, gy) = f.next_job.walk_to;
    let (dx, dy) = (i32::from(gx) - 30, i32::from(gy) - 30);
    assert!(dx.abs() <= 13 && dy.abs() <= 13 && (dx, dy) != (0, 0));
    w.figure_mut(5).unwrap().next_job = JobRecord::default();
    w.tick = 21;
    let before = w.rng;
    w.creature_pass();
    assert_eq!(w.figure(5).unwrap().next_job.id, JobId::NONE);
    assert_ne!(w.rng, before, "it still drew its two numbers");
    w.figure_mut(5).unwrap().flags |= figure_flags::GOT_AGGRO;
    w.tick = 31;
    let before = w.rng;
    w.creature_pass();
    assert_eq!(w.rng, before);
}

#[test]
fn the_nudge_walks_the_engines_offset_table() {
    let mut w = world();
    w.insert(1, figure(DEER, 0, 30, 30));
    w.insert(2, figure(DEER, 0, 20, 20));
    // The centre is taken, so the first straight neighbour of the table is next.
    let first = crate::spells::spiral()[1];
    let c = w.ai_nudge(1, Cell::new(20, 20), 0, 2, true).unwrap();
    assert_eq!(
        (i32::from(c.x) - 20, i32::from(c.y) - 20),
        (i32::from(first.0), i32::from(first.1))
    );
    // A non-strict search takes the cell of a figure that may move away.
    assert_eq!(
        w.ai_nudge(1, Cell::new(20, 20), 0, 2, false),
        Some(Cell::new(20, 20))
    );
}

#[test]
fn an_agressive_camp_waits_for_the_enemy_then_sends_its_most_agile_scouts() {
    let mut w = world();
    let mut script = AiScript::default();
    let clan: AiTable = [
        ("Goal", number(4.0)),
        ("MinimalHomePointCrew", number(2.0)),
        ("ScoutGroupSize", number(1.0)),
        ("MaximalNumberScoutGroups", number(4.0)),
        (
            "HomePoint",
            table(&[("x", number(30.0)), ("y", number(30.0))]),
        ),
        (
            "AreaRange",
            table(&[
                ("x1", number(10.0)),
                ("y1", number(10.0)),
                ("x2", number(50.0)),
                ("y2", number(50.0)),
            ]),
        ),
        ("Enemy", table(&[("Clan", number(3.0))])),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    script.clans.insert(9, clan);
    w.set_ai_script(script);
    for i in 1..=4u16 {
        let mut f = figure(ORC, 9, 29 + i, 30);
        f.stats.agility.base = 10 * i;
        w.insert(i, f);
    }
    w.tick = 11;
    w.creature_pass();
    let c = &w.ai.clans[&9];
    assert_eq!(c.goal.kind, GoalKind::Agressive);
    assert_eq!(c.home.cell, Cell::new(30, 30));
    assert_eq!(c.enemy, 3);
    let scouts: Vec<Vec<u16>> = c
        .goal
        .groups
        .values()
        .filter(|g| g.kind == goals::kind::SCOUTS)
        .map(|g| g.members.iter().copied().collect())
        .collect();
    // Two scouts leave (4 members, a crew of 2 stays): the two most agile.
    assert_eq!(scouts, vec![vec![4], vec![3]]);
    assert!(w.figure(4).unwrap().ai_flags & ai_flags::SCOUT != 0);
    assert_eq!(w.figure(1).unwrap().activity, 1, "the pool mills about");
}

// ---- the multiplayer goals 7 / 8 (AI-01-36) ----

/// `AiFreeGame.lua`'s `Agressive` table as it ships, less the keys a test varies.
fn free_agressive() -> AiTable {
    [
        ("MinimalHomePointCrew", number(2.0)),
        ("MaximalHomePointCrew", number(20.0)),
        ("StandbyCrew", number(0.0)),
        ("ScoutGroupSize", number(1.0)),
        ("MaximalNumberScoutGroups", number(2.0)),
        // The shipped `Enemy = {Clan = Player}`: `Player` is 28 (`AiHelper.lua:8`), so the goal
        // waits until the player holds a monument (0x007708E0).
        ("Enemy", table(&[("Clan", number(28.0))])),
        ("Range", number(10.0)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// What the real free game has once the human has claimed his start monument.
fn claim_player_monument(w: &mut World) {
    let mut m = crate::rts::monument::Monument::placed(&crate::rts::objects::SpecialObject {
        id: 7,
        kind: 0x303,
        cell: Cell::new(6, 6),
        angle: 0,
        capacity: 0,
    });
    m.owner = CAMPAIGN_PLAYER;
    w.rts.monuments.insert(7, m);
}

fn scout_groups(w: &World) -> usize {
    w.ai.clans[&9]
        .goal
        .groups
        .values()
        .filter(|g| g.kind == goals::kind::SCOUTS)
        .count()
}

fn mp_world() -> World {
    let mut w = world();
    w.set_ai_script(AiScript {
        free_agressive: Some(free_agressive()),
        ..AiScript::default()
    });
    for i in 1..=4u16 {
        let mut f = figure(ORC, 9, 29 + i, 30);
        f.stats.agility.base = 10 * i;
        w.insert(i, f);
    }
    w.tick = 11;
    w.creature_pass();
    w.ai_change_goal(9, 7);
    w
}

#[test]
fn a_goal_7_clan_runs_the_agressive_machinery_with_the_free_games_table() {
    let mut w = mp_world();
    {
        let c = &w.ai.clans[&9];
        assert_eq!(c.goal.kind, GoalKind::AgressiveMp);
        let GoalDetail::Agressive(a) = &c.goal.detail else {
            panic!("a goal 7 has the Agressive detail");
        };
        assert!(
            a.configured,
            "the free game's table was read without a Goal key"
        );
        assert_eq!((a.min_crew, a.max_crew, a.scout_size), (2, 20, 1));
        // The ctor's own values stand: the shipped file names no wait or frequency (AI-01-36).
        assert_eq!(
            (
                a.alarmed_wait,
                a.attack_wait,
                a.attack_frequency,
                a.attack_size
            ),
            (300, 12_000, 3_000, 0)
        );
        assert_eq!(a.max_scouts, 4, "a count below 4 keeps the engine's 4");
        assert_eq!(
            c.home.cell,
            Cell::new(32, 32),
            "no stored home: the map's middle"
        );
        assert_eq!(c.enemy, PLAYER_CLAN, "`Enemy = {{Clan = Player}}`");
    }
    // The enemy is the player: the goal waits until he holds a monument (0x007708E0) ...
    for t in [21, 31] {
        w.tick = t;
        w.creature_pass();
    }
    assert_eq!(scout_groups(&w), 0, "no scouts before the player's claim");
    // ... and acts after it, as the campaign goal does.
    claim_player_monument(&mut w);
    w.tick = 41;
    w.creature_pass();
    assert!(
        scout_groups(&w) > 0,
        "the goal 7 clan sends scouts on the pass after the player's claim"
    );
}

#[test]
fn a_loaded_goal_7_clan_is_the_live_one() {
    let mut live = mp_world();
    for t in [21, 31] {
        live.tick = t;
        live.creature_pass();
    }
    claim_player_monument(&mut live);
    live.tick = 41;
    live.creature_pass();
    assert!(
        scout_groups(&live) > 0,
        "the camp has scouts out before the save, so the comparison is not vacuous"
    );
    let payload = live.ai_save_payload();
    // A world that never ran the camp: the same figures, the same script, then the load.
    let mut loaded = world();
    loaded.set_ai_script(AiScript {
        free_agressive: Some(free_agressive()),
        ..AiScript::default()
    });
    for (i, f) in live
        .figures()
        .map(|(i, f)| (i, f.clone()))
        .collect::<Vec<_>>()
    {
        loaded.insert(i, f);
    }
    claim_player_monument(&mut loaded);
    loaded.tick = live.tick;
    loaded.load_ai(&payload).expect("the AI chunk loads");
    loaded.rejoin_after_load();
    assert_eq!(
        loaded.ai.clans[&9].goal.kind,
        GoalKind::AgressiveMp,
        "7 stays 7 through a load"
    );
    let shape = |w: &World| {
        let c = &w.ai.clans[&9];
        (
            c.goal.kind,
            c.goal
                .groups
                .values()
                .map(|g| (g.kind, g.members.len()))
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(shape(&live), shape(&loaded), "the groups come back");
    for t in (51..=251).step_by(10) {
        live.tick = t;
        live.creature_pass();
        loaded.tick = t;
        loaded.creature_pass();
        assert_eq!(shape(&live), shape(&loaded), "tick {t}: the same decisions");
    }
    assert_eq!(
        live.ai_save_payload()[..8],
        loaded.ai_save_payload()[..8],
        "and the next save writes the same goal"
    );
}

#[test]
fn a_clan_attack_only_moves_a_script_clan() {
    let mut w = world();
    let mut script = AiScript::default();
    script
        .clans
        .insert(4, [("Goal".to_string(), number(6.0))].into_iter().collect());
    w.set_ai_script(script);
    for i in 1..=3 {
        w.insert(i, figure(ORC, 4, 10 + i, 10));
    }
    w.insert(7, figure(ORC, 5, 30, 30));
    w.tick = 11;
    w.creature_pass();
    assert!(
        !w.ai_clan_attack(1, 5, Cell::new(40, 40), true),
        "not a script clan"
    );
    assert!(w.ai_clan_attack(2, 4, Cell::new(40, 40), true));
    w.tick = 21;
    w.creature_pass();
    let walked: Vec<u16> = w
        .figures()
        .filter(|(i, f)| *i < 7 && f.next_job.id == JobId::GOTO)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(walked, vec![1, 2]);
    let f = w.figure(1).unwrap();
    assert_eq!(f.next_job.walking_mode, 2);
    assert!(f.next_job.flags & job_flags::RUN_MODE != 0);
}

#[test]
fn changing_the_goal_starts_the_members_over_in_the_new_pool() {
    let mut w = world();
    for i in 1..=3 {
        w.insert(i, figure(ORC, 4, 10 + i, 10));
    }
    w.tick = 11;
    w.creature_pass();
    assert_eq!(w.ai.clans[&4].goal.kind, GoalKind::Idle);
    w.ai_change_goal(4, 9);
    let c = &w.ai.clans[&4];
    assert_eq!(c.goal.kind, GoalKind::None);
    assert_eq!(c.goal.groups[&c.goal.pool].members.len(), 3);
    assert_eq!(w.figure(1).unwrap().activity, 0);
}

// ---- the battle AI's retreat (AI-01-20) ----

fn retreat_rules(on_damage: u16, follow: u16) -> BattleRules {
    let orc = RaceBattle {
        faction: 6,
        retreat_on_damage: on_damage,
        retreat_follow: follow,
        ..RaceBattle::default()
    };
    BattleRules::from_rows(&[(ORC, orc)], &[])
}

fn retreat_world(on_damage: u16, follow: u16) -> World {
    let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
    let mut w = World::new(MapGrid::flat(64), jobs);
    w.set_battle_rules(retreat_rules(on_damage, follow));
    w.enable_creature_ai();
    w
}

/// A figure of `ORC` with `used` points of damage on a base of 100 (10 % life at 90).
fn retreat_figure(used: u16) -> Figure {
    let mut f = figure(ORC, 4, 10, 10);
    f.stats.life.base = 100;
    f.stats.life.used = used;
    f
}

fn with_enemy(w: &mut World) {
    w.insert(1, retreat_figure(90));
    w.insert(2, figure(ORC, 5, 20, 10));
    let f = w.figure_mut(1).unwrap();
    f.flags |= figure_flags::AGGROED;
    f.hate[0] = HateEntry {
        figure: 2,
        aggro: crate::rules::Rules::default().provoked_aggro,
        hate: 50,
    };
}

#[test]
fn a_retreat_starts_below_fifteen_percent_and_takes_job_38() {
    let mut w = retreat_world(101, 101);
    with_enemy(&mut w);
    w.tick = 100;
    assert!(w.retreat_check(1));
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::GOTO);
    assert_eq!(f.job.walking_mode, 1, "walking mode 1, no battle check");
    assert_eq!(f.job.pathing_mode, 1);
    assert_eq!(f.job.flags, 0, "not running");
    assert!(f.has_flag(figure_flags::RETREATING | figure_flags::GOT_AGGRO));
    assert_eq!(f.retreat_count, 1, "the figure itself is in the list");
    assert_ne!(
        (f.job.walk_to.0, f.job.walk_to.1),
        (10, 10),
        "the way back moves the figure"
    );
}

#[test]
fn the_three_life_thresholds_gate_the_rolls() {
    // 10 %: `RetreatOnDamage` is rolled for a figure not yet retreating.
    let mut w = retreat_world(0, 101);
    with_enemy(&mut w);
    assert!(!w.retreat_check(1), "RetreatOnDamage 0 never rolls");
    let mut w = retreat_world(101, 101);
    with_enemy(&mut w);
    assert!(w.retreat_check(1), "RetreatOnDamage 101 always rolls");

    // 20 %: `RetreatFollow` is rolled once per count.
    let mut w = retreat_world(101, 101);
    w.insert(1, retreat_figure(80));
    w.insert(2, figure(ORC, 5, 20, 10));
    {
        let f = w.figure_mut(1).unwrap();
        f.flags |= figure_flags::AGGROED;
        f.hate[0] = HateEntry {
            figure: 2,
            aggro: 12_000,
            hate: 50,
        };
        f.retreat_count = 0;
    }
    assert!(!w.retreat_check(1), "no follower, no roll");
    let mut w = retreat_world(101, 101);
    w.insert(1, retreat_figure(80));
    w.insert(2, figure(ORC, 5, 20, 10));
    {
        let f = w.figure_mut(1).unwrap();
        f.flags |= figure_flags::AGGROED;
        f.hate[0] = HateEntry {
            figure: 2,
            aggro: 12_000,
            hate: 50,
        };
        f.retreat_count = 1;
    }
    assert!(w.retreat_check(1), "one follower and RetreatFollow 101");

    // 30 % and already retreating: the 40 % rule keeps it going.
    let mut w = retreat_world(101, 101);
    w.insert(1, retreat_figure(70));
    w.insert(2, figure(ORC, 5, 20, 10));
    {
        let f = w.figure_mut(1).unwrap();
        f.flags |= figure_flags::AGGROED | figure_flags::RETREATING;
        f.hate[0] = HateEntry {
            figure: 2,
            aggro: 12_000,
            hate: 50,
        };
    }
    assert!(
        w.retreat_check(1),
        "below 40 % a retreating figure keeps going"
    );

    // 50 %: no.
    let mut w = retreat_world(101, 101);
    w.insert(1, retreat_figure(50));
    w.insert(2, figure(ORC, 5, 20, 10));
    {
        let f = w.figure_mut(1).unwrap();
        f.flags |= figure_flags::AGGROED | figure_flags::RETREATING;
        f.hate[0] = HateEntry {
            figure: 2,
            aggro: 12_000,
            hate: 50,
        };
    }
    assert!(!w.retreat_check(1), "above 40 % the retreat ends");
}

#[test]
fn a_figure_with_a_master_never_falls_back() {
    let mut w = retreat_world(101, 101);
    with_enemy(&mut w);
    w.figure_mut(1).unwrap().master = 2;
    assert!(!w.retreat_check(1));
}

#[test]
fn a_calm_battle_check_puts_the_retreat_counter_back_to_zero() {
    let mut w = retreat_world(101, 101);
    w.insert(1, retreat_figure(0));
    {
        let f = w.figure_mut(1).unwrap();
        f.job.flags = job_flags::CHECK_BATTLE;
        f.retreat_count = 1;
    }
    w.tick = 100;
    assert_eq!(w.battle_check(1), crate::battle::BattleOutcome::None);
    assert_eq!(w.figure(1).unwrap().retreat_count, 0);
}

// ---- the Defensive goal and its lookout (AI-01-21/22) ----

fn defensive_table(posts: &[(&str, AiValue)], attack_size: f64) -> AiScript {
    let clan: AiTable = [
        ("Goal".to_string(), number(5.0)),
        (
            "HomePoint".to_string(),
            table(&[("x", number(10.0)), ("y", number(10.0))]),
        ),
        ("UpdateWaitTime".to_string(), number(1.0)),
        ("AlarmedWaitTime".to_string(), number(1.0)),
        ("AttackGroupSize".to_string(), number(attack_size)),
        ("Enemy".to_string(), table(&[("Clan", number(5.0))])),
        (
            "Lookout".to_string(),
            AiValue::Table(
                posts
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), v.clone()))
                    .collect(),
            ),
        ),
    ]
    .into_iter()
    .collect();
    let mut script = AiScript::default();
    script.clans.insert(4, clan);
    script
}

fn post(x: f64, y: f64, size: f64, unit: f64, spread: f64, fight: f64) -> AiValue {
    table(&[
        ("x", number(x)),
        ("y", number(y)),
        ("Groupsize", number(size)),
        ("UnitId", number(unit)),
        ("Spread", number(spread)),
        ("Fight", number(fight)),
    ])
}

#[test]
fn a_defensive_clan_mans_its_first_lookout_post() {
    let mut w = world();
    for i in 1..=4 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    w.set_ai_script(defensive_table(
        &[("Lookout1", post(10.0, 10.0, 2.0, 1.0, 1.0, 0.0))],
        0.0,
    ));
    w.tick = 11;
    w.creature_pass();
    let c = &w.ai.clans[&4];
    assert_eq!(c.goal.kind, GoalKind::Defensive);
    let GoalDetail::Defensive(d) = &c.goal.detail else {
        panic!("not the Defensive detail");
    };
    assert_eq!(d.posts.len(), 1);
    assert_eq!(d.posts[0].group_size, 2);
    assert_eq!(d.posts[0].unit, 1);
    assert_eq!(d.posts[0].spread, 1);
    let group = c
        .goal
        .groups
        .values()
        .find(|g| matches!(g.activity, Activity::Lookout(_)))
        .expect("a lookout group");
    assert_eq!(group.members.len(), 2);
    for &m in &group.members {
        let at = w.figure(m).unwrap().cell;
        assert!(
            crate::path::heuristic(at, Cell::new(10, 10)) <= 1,
            "figure {m} stands at {at:?}"
        );
    }
}

#[test]
fn a_post_is_not_manned_when_the_pool_is_too_small() {
    let mut w = world();
    for i in 1..=2 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    w.set_ai_script(defensive_table(
        &[("Lookout1", post(10.0, 10.0, 5.0, 1.0, 1.0, 0.0))],
        0.0,
    ));
    w.tick = 11;
    w.creature_pass();
    let c = &w.ai.clans[&4];
    assert!(!c
        .goal
        .groups
        .values()
        .any(|g| matches!(g.activity, Activity::Lookout(_))));
}

#[test]
fn a_defensive_clan_sends_its_attack_after_the_first_attack_wait() {
    let attacking = |w: &World| {
        w.ai.clans[&4]
            .goal
            .groups
            .values()
            .any(|g| matches!(g.activity, Activity::Attack { .. }))
    };
    let mut w = world();
    for i in 1..=3 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    // The enemy clan 5 has a figure in the camp's sector: without one the wave's only candidate
    // is the enemy peak, and a wave against an AI clan with no target goes home and ends
    // (0x0077E051) - it would be gone in the pass that made it.
    w.insert(9, figure(ORC, 5, 20, 20));
    let mut script = defensive_table(&[("Lookout1", post(10.0, 10.0, 2.0, 1.0, 1.0, 0.0))], 1.0);
    if let Some(clan) = script.clans.get_mut(&4) {
        clan.insert("FirstAttackWaitTime".to_string(), number(3.0));
    }
    w.set_ai_script(script);
    w.tick = 11;
    w.creature_pass();
    assert!(!attacking(&w));
    // 0x00773815 compares FirstAttackWaitTime (30 ticks after the enemy became ready at 11),
    // not UpdateWaitTime (10): the pass at 31 sends nothing, the first pass after 41 does.
    w.tick = 31;
    w.creature_pass();
    assert!(
        !attacking(&w),
        "UpdateWaitTime does not gate the first attack"
    );
    w.tick = 51;
    w.creature_pass();
    let c = &w.ai.clans[&4];
    let group = c
        .goal
        .groups
        .values()
        .find(|g| matches!(g.activity, Activity::Attack { .. }))
        .expect("an attack group");
    assert_eq!(group.members.len(), 1);
    let GoalDetail::Defensive(d) = &c.goal.detail else {
        panic!("not the Defensive detail");
    };
    assert_eq!(d.last_attack, 51);
}

/// 0x00775810 / 0x00772AE0 (round 68, kb-r68 finding 1b; round 25, B3): the wave the selector
/// takes is formed into a kind-1 formation whose id the group keeps (`+0x68`); every member joins
/// it and gets the queued job 38 entry (0x006F0EF0), and 0x0076C700's tail walks the new
/// formation to its first member's cell before any target exists (0x0070F012) - the form-up.
/// On the base no member is in any formation and the formation has no target.
#[test]
fn an_attack_wave_is_formed_into_a_formation_the_group_keeps() {
    let mut w = world();
    for i in 1..=6 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    // Enemy clan 5's figure gives the wave a peak to march to; without one the AI-enemy arm
    // (0x0077E051) ends the wave in the pass that made it.
    w.insert(9, figure(ORC, 5, 20, 20));
    let mut script = defensive_table(&[("Lookout1", post(10.0, 10.0, 2.0, 1.0, 1.0, 0.0))], 1.0);
    if let Some(clan) = script.clans.get_mut(&4) {
        clan.insert("AttackGroupSize".to_string(), number(3.0));
        clan.insert("FirstAttackWaitTime".to_string(), number(3.0));
    }
    w.set_ai_script(script);
    w.tick = 11;
    w.creature_pass();
    w.tick = 51;
    w.creature_pass();
    let group = w.ai.clans[&4]
        .goal
        .groups
        .values()
        .find(|g| matches!(g.activity, Activity::Attack { .. }))
        .cloned()
        .expect("an attack group");
    assert!(
        group.members.len() >= 2,
        "a wave of {}",
        group.members.len()
    );
    assert_ne!(group.formation, 0, "the group keeps the formation id");
    let formation = w.formation(group.formation).expect("the formation exists");
    assert_eq!(formation.kind, crate::formation::kind::LOOSE);
    assert_eq!(formation.members.len(), group.members.len());
    for m in &group.members {
        assert_eq!(
            w.figure(*m).unwrap().formation,
            group.formation,
            "member {m}"
        );
        // 0x006F0EF0(figure, 0x26, 1, 0, 0): each member left its job and stands in a walk
        // whose slot order the formation's member turn gives.
        let f = w.figure(*m).unwrap();
        assert_eq!(f.next_job.id, JobId::GOTO, "member {m}");
        assert_eq!(f.next_job.walking_mode, 1, "member {m}");
    }
    // 0x0076C700's tail: FormationWalk(formation, first member's cell, mode 0).
    let first = *formation.members.keys().next().expect("a first member");
    let first_cell = w.figure(first).unwrap().cell;
    assert_eq!(
        formation.target,
        (first_cell.x, first_cell.y),
        "the form-up walks to the first member's cell before any target"
    );
    assert_eq!(first, *group.members.iter().next().unwrap());
}

/// B3's member filter (0x0076C700): a slot id outside 1..1999, a free slot or a figure flagged
/// dead/reserved is skipped when the formation is made. The selector can take a slot above 1999
/// (ours does not bound figure ids), so such a member stays in the group and out of the
/// formation.
#[test]
fn a_wave_leaves_out_a_slot_above_1999() {
    let mut w = world();
    for i in 1..=4 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    w.insert(9, figure(ORC, 5, 20, 20));
    // The lowest stamina sorts first, so the out-of-range slot is the one taken first.
    let mut odd = figure(ORC, 4, 10, 14);
    odd.stats.stamina.set_used(0);
    w.insert(2500, odd);
    let mut script = defensive_table(&[("Lookout1", post(10.0, 10.0, 2.0, 1.0, 1.0, 0.0))], 1.0);
    if let Some(clan) = script.clans.get_mut(&4) {
        clan.insert("AttackGroupSize".to_string(), number(3.0));
        clan.insert("FirstAttackWaitTime".to_string(), number(3.0));
    }
    w.set_ai_script(script);
    w.tick = 11;
    w.creature_pass();
    w.tick = 51;
    w.creature_pass();
    let group = w.ai.clans[&4]
        .goal
        .groups
        .values()
        .find(|g| matches!(g.activity, Activity::Attack { .. }))
        .cloned()
        .expect("an attack group");
    assert!(group.members.contains(&2500), "the selector took the slot");
    let formation = w.formation(group.formation).expect("the formation exists");
    assert!(
        !formation.members.contains_key(&2500),
        "0x0076C700 skips ids 2000 and above"
    );
    assert_eq!(w.figure(2500).unwrap().formation, 0);
    assert_eq!(
        formation.members.len(),
        group.members.len().saturating_sub(1)
    );
}
#[test]
fn an_alarmed_lookout_notes_where_it_sees_the_enemy() {
    let orc = RaceBattle {
        faction: 6,
        vis_day: 10,
        vis_night: 10,
        hear_range: 0,
        group_size_max: 7,
        ai_flags: 2,
        ..RaceBattle::default()
    };
    let mut w = World::new(
        MapGrid::flat(64),
        JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]),
    );
    w.set_battle_rules(BattleRules::from_rows(&[(ORC, orc)], &[]));
    w.enable_creature_ai();
    for i in 1..=3 {
        w.insert(i, figure(ORC, 4, 8 + i, 12));
    }
    w.insert(4, figure(ORC, 5, 12, 10));
    let mut script = defensive_table(&[("Lookout1", post(10.0, 10.0, 2.0, 1.0, 1.0, 0.0))], 0.0);
    script
        .clans
        .insert(5, [("Goal".to_string(), number(6.0))].into_iter().collect());
    w.set_ai_script(script);
    w.tick = 11;
    w.creature_pass();
    // The first watcher (the group leader) is alarmed by the pass; the lookout then looks for
    // the enemy clan and records where it sees it.
    w.figure_mut(1).unwrap().ai_flags |= ai_flags::ALARMED;
    w.tick = 21;
    w.creature_pass();
    let c = &w.ai.clans[&4];
    let group = c
        .goal
        .groups
        .values()
        .find(|g| matches!(g.activity, Activity::Lookout(_)))
        .expect("a lookout group");
    let Activity::Lookout(l) = &group.activity else {
        panic!("not a lookout");
    };
    assert!(l.waiting, "the leader waits after the alarm");
    assert_eq!(l.waiting_since, 21);
    assert_eq!(l.enemy_at, Cell::new(12, 10));
}

/// The battle rules of the alarm tests: an orc (faction 6) and a deer (the animals' faction 4)
/// that hate each other, both seeing 10 cells.
fn alarm_rules() -> BattleRules {
    let row = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        hear_range: 10,
        ai_flags: 2,
        ..RaceBattle::default()
    };
    BattleRules::from_rows(
        &[(ORC, row(6)), (DEER, row(ANIMAL_FACTION))],
        &[((6, 4), -100), ((4, 6), -100)],
    )
}

/// A world for the alarm tests. The one Ai table makes clan 4 the Agressive goal, whose
/// `Enemy.Clan` defaults to the player's clan 28; every other clan has no table (Idle).
fn alarm_world() -> World {
    let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
    let mut w = World::new(MapGrid::flat(64), jobs);
    w.set_battle_rules(alarm_rules());
    w.enable_creature_ai();
    let mut script = AiScript::default();
    script
        .clans
        .insert(4, [("Goal".to_string(), number(4.0))].into_iter().collect());
    w.set_ai_script(script);
    w
}

/// The two battle-AI slots of a hostile pair (AI-01-16). Slot 3 (0x006CB27C) marks the seen
/// figure in the seen-by-clan mask at record +0x201 and clears the looker's action-target byte
/// (record +0x1A6, 0x006B68B0); slot 5 (TestAlarmed 0x006CB474) alarms a looker whose strategy
/// entry names the seen figure's clan and its tail clears the byte as well. Base: no byte, no
/// mask.
#[test]
fn an_alarmed_looker_drops_its_target_byte() {
    let mut w = alarm_world();
    let mut looker = figure(ORC, 4, 20, 20);
    looker.target_byte = 5;
    w.insert(1, looker);
    let mut enemy = figure(DEER, 0, 21, 20);
    enemy.owner = 1;
    w.insert(2, enemy);
    w.tick = 11;
    w.creature_pass();
    assert_eq!(
        w.ai.clans[&4].enemy, PLAYER_CLAN,
        "the table's default enemy"
    );
    // The sight pass visits the figures whose slot is the tick modulo 16: slot 1 at tick 1.
    w.tick = 1;
    w.sight_pass();
    assert_eq!(
        w.figure(1).unwrap().target_byte,
        0,
        "the alarmed looker's target byte"
    );
    assert_ne!(
        w.figure(1).unwrap().ai_flags & ai_flags::ALARMED,
        0,
        "alarmed by the player's figure"
    );
    assert_eq!(
        w.figure(2).unwrap().seen_by_clans,
        1u32 << 4,
        "the seen figure carries the looker's clan bit"
    );
}

/// Slot 3 marks a figure **once** per clan (0x006CAE00 tests the bit, 0x006CB300 ORs it in): two
/// lookers of clan 4 give one bit, a looker of clan 5 a second, and a repeated look adds nothing.
#[test]
fn a_figure_seen_by_a_clan_is_marked_once() {
    let mut w = alarm_world();
    for (slot, clan) in [(1u16, 4u8), (17, 4), (33, 5)] {
        w.insert(slot, figure(ORC, clan, 20, 20));
    }
    let mut enemy = figure(DEER, 0, 21, 20);
    enemy.owner = 1;
    w.insert(2, enemy);
    w.tick = 11;
    w.creature_pass();
    assert_eq!(
        w.figure(2).unwrap().seen_by_clans,
        0,
        "unseen before the look"
    );
    w.tick = 1;
    w.sight_pass();
    assert_eq!(
        w.figure(2).unwrap().seen_by_clans,
        (1u32 << 4) | (1u32 << 5),
        "one bit per clan, two lookers of clan 4 giving one"
    );
    w.sight_pass();
    assert_eq!(
        w.figure(2).unwrap().seen_by_clans,
        (1u32 << 4) | (1u32 << 5),
        "a second look marks nothing twice"
    );
}

/// A grid cut in two: the cells from x = 32 on are another sector (a closed gate between them).
fn split_world() -> World {
    let mut w = world();
    for y in 0..64u16 {
        for x in 32..64u16 {
            let c = Cell::new(x, y);
            let (flags, bits) = w.grid.cell(c).map(|s| (s.flags, s.path_bits)).unwrap();
            w.grid.set_dynamic(c, flags, 2, bits);
        }
    }
    w
}

fn player_at(w: &mut World, slot: u16, x: u16, y: u16) {
    let mut a = figure(ORC, 0, x, y);
    a.owner = CAMPAIGN_PLAYER;
    w.insert(slot, a);
}

/// 0x0077AD60: a group with no enemy monument or building in its sector picks the enemy clan's
/// influence peak - the corner of the 8 x 8 block holding the most of the enemy's figures. The
/// player's three figures stand in one block across the gate; the peak is that block's corner
/// (40, 8), not any one figure's cell. Base: the retired avatar stand-in (AI-01-17b, r25).
#[test]
fn a_wave_with_no_holding_picks_the_peak_in_its_own_sector() {
    let mut w = split_world();
    for (slot, x) in [(2, 40), (3, 41), (4, 42)] {
        player_at(&mut w, slot, x, 10);
    }
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), Cell::new(36, 12)),
        Cell::new(40, 8),
        "the densest player block's corner, in the wave's sector"
    );
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), Cell::new(10, 10)),
        Cell::default(),
        "the peak lies in another sector: no target"
    );
}

/// 0x0077AD60 scans block x then y, keeps the **first** block on an equal count and takes a
/// strictly greater count; the corner is the block's lowest cell (x*8, y*8).
#[test]
fn the_peak_is_the_densest_block_and_the_first_of_a_tie() {
    let mut w = split_world();
    // Two blocks with three figures each: (40..47, 8..15) and (40..47, 16..23).
    for (slot, cell) in [
        (2, (40, 10)),
        (3, (41, 10)),
        (4, (42, 10)),
        (5, (40, 20)),
        (6, (41, 20)),
        (7, (42, 20)),
    ] {
        player_at(&mut w, slot, cell.0, cell.1);
    }
    let from = Cell::new(36, 12);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), from),
        Cell::new(40, 8),
        "a tie keeps the first block in the scan"
    );
    // One more figure in the next block makes it the peak.
    player_at(&mut w, 8, 43, 20);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), from),
        Cell::new(40, 16)
    );
}

/// The influence layer's counts are the live figures of the clan on their 8 x 8 block. A dead
/// figure stays in its block list until its corpse job releases the slot (0x006F0EF0 job
/// 137 -> 105 calls 0x00718980), so its corpse still counts; a free slot does not.
#[test]
fn a_corpse_still_counts_and_a_free_slot_does_not() {
    let mut w = split_world();
    player_at(&mut w, 2, 40, 10);
    w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), Cell::new(36, 12)),
        Cell::new(40, 8),
        "the corpse is still in the block list"
    );
    w.figure_mut(2).unwrap().owner = 0xFFFF;
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), Cell::new(36, 12)),
        Cell::default(),
        "a free slot is not in the block list"
    );
}

/// The peak is added for **every** group (0x0077A9E0 gates only the holdings arm on a player
/// clan): a wave against an AI clan reads that clan's layer.
#[test]
fn an_ai_clan_wave_reads_the_enemy_clans_peak() {
    let mut w = split_world();
    for slot in 2..=4 {
        w.insert(slot, figure(ORC, 5, 40 + slot, 10));
    }
    assert_eq!(
        w.attack_target(5, None, Area::default(), Cell::new(36, 12)),
        Cell::new(40, 8)
    );
}

/// The same read on a full-size map with a player close to the wave and a farther pair of player
/// figures that form the denser block: the peak is the pair's block corner.
#[test]
fn the_peak_finds_the_densest_player_block_on_a_full_map() {
    let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
    let mut w = World::new(MapGrid::flat(512), jobs);
    w.enable_creature_ai();
    player_at(&mut w, 153, 187, 284);
    player_at(&mut w, 154, 200, 292);
    player_at(&mut w, 155, 201, 292);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, None, Area::default(), Cell::new(189, 278)),
        Cell::new(200, 288)
    );
}

/// 0x0077B200: with no target a wave against a player clan (above 27) keeps waiting (result 5)
/// and asks again on the next pass. The player has no figure in the sector, so the peak's block
/// is (0, 0) - the default cell, which the caller cannot tell from "no target".
#[test]
fn a_player_wave_without_a_target_waits_ready() {
    let mut w = split_world();
    w.insert(1, figure(ORC, 4, 10, 10));
    w.figure_mut(1).unwrap().group_leader = 1;
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let id = w.make_group(
        &mut goal,
        goals::kind::ATTACK,
        1,
        Activity::attack(PLAYER_CLAN, Area::default()),
    );
    let g = goal.groups.get_mut(&id).unwrap();
    g.members.insert(1);
    g.leader = 1;
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(10, 10),
            range: 3,
        },
        enemy: PLAYER_CLAN,
        no_scout: Vec::new(),
    };
    // No player figure, building or monument anywhere: the builder finds nothing.
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
}

/// 0x0077B200 / 0x0077E051: a wave against an **AI** clan with no target walks home (mode 2,
/// running; the nearest standing place within 5 rings of the home point) and answers 5; once the
/// leader is within 5 cells of home (squared distance <= 26) the figure is stopped and the
/// activity answers 6, so the group dissolves. Base: ours waited for both enemy kinds.
#[test]
fn an_ai_wave_with_no_target_goes_home_and_ends() {
    let mut w = split_world();
    w.insert(1, figure(ORC, 4, 20, 20));
    w.figure_mut(1).unwrap().group_leader = 1;
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let id = w.make_group(
        &mut goal,
        goals::kind::ATTACK,
        1,
        Activity::attack(5, Area::default()),
    );
    let g = goal.groups.get_mut(&id).unwrap();
    g.members.insert(1);
    g.leader = 1;
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(12, 12),
            range: 1,
        },
        enemy: 5,
        no_scout: Vec::new(),
    };
    // No clan-5 figure anywhere: the peak is the default block and the map gives no target.
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    let job = w.figure(1).unwrap().next_job;
    assert_eq!(job.id, JobId::GOTO);
    assert_eq!(job.walking_mode, 2);
    assert!(job.flags & crate::job::job_flags::RUN_MODE != 0);
    // 0x0077E051 sets the calm bit 0x40 (0x006CB260) before the distance test, on both arms.
    assert!(
        w.figure(1).unwrap().ai_flags & ai_flags::SCOUT != 0,
        "the walk home is calm from the start"
    );
    // The walk's goal is within 5 cells of home (0x0077DFE0's squared test), not home itself.
    let goal_cell = Cell::new(job.walk_to.0, job.walk_to.1);
    let (dx, dy) = (i32::from(goal_cell.x) - 12, i32::from(goal_cell.y) - 12);
    assert!(dx * dx + dy * dy <= 26, "the goal {goal_cell:?} is home");
    // At home the wave stops and is done.
    w.figure_mut(1).unwrap().cell = Cell::new(12, 12);
    w.figure_mut(1).unwrap().job.id = JobId::WARRIOR_NOTHING;
    assert_eq!(
        w.run_activity(&view, &mut goal, id, 1),
        status::DONE,
        "within 5 cells of home the activity ends"
    );
    assert_eq!(w.figure(1).unwrap().job.id, JobId::WARRIOR_NOTHING);
    assert!(
        w.figure(1).unwrap().ai_flags & ai_flags::SCOUT != 0,
        "the stopped figure keeps the calm bit"
    );
}

/// The friend test's clan clause (MP-02-03): two owners of the same clan take the relation
/// path (a team-mate of the same race is a friend), different clans never are.
///
/// Owner 0 is no owner (0x006FE953): the clause reads `owner(a) != 0 && owner(b) != 0` before it
/// compares the players' race bytes, so a neutral figure - owner 0 - always takes the relation
/// path, and one of the player's own relation race is a friend, of a neutral and of a player
/// alike (MP-02-03, SIM-29).
#[test]
fn the_friend_test_reads_the_clans() {
    let jobs = JobTable::from_millis(&[]);
    let mut w = World::new(MapGrid::flat(64), jobs);
    // Race 1's own faction is friendly to itself (the engine's diplomacy of a race to
    // itself), so the team-mate's relation path lands positive.
    w.set_battle_rules(BattleRules::from_rows(
        &[(
            1,
            RaceBattle {
                faction: 9,
                ..RaceBattle::default()
            },
        )],
        &[((9, 9), 100)],
    ));
    w.set_clan(1, 1);
    w.set_clan(2, 1);
    w.set_clan(3, 3);
    let mate_a = Figure {
        owner: 1,
        race: 1,
        cell: Cell::new(10, 10),
        ..Figure::default()
    };
    let mate_b = Figure {
        owner: 2,
        race: 1,
        cell: Cell::new(11, 10),
        ..Figure::default()
    };
    let stranger = Figure {
        owner: 3,
        race: 1,
        cell: Cell::new(12, 10),
        ..Figure::default()
    };
    assert!(
        w.friends(&mate_a, &mate_b),
        "a team-mate of the same race is a friend (the relation path)"
    );
    assert!(
        !w.friends(&mate_a, &stranger),
        "a different clan is never a friend"
    );
    assert!(
        !w.enemies(&mate_a, &mate_b),
        "a team-mate is never an enemy either"
    );
    // Owner 0 takes the relation path in both directions (0x006FE953's owner guard).
    let neutral_of_the_race = Figure {
        owner: 0,
        race: 1,
        cell: Cell::new(13, 10),
        ..Figure::default()
    };
    assert!(
        w.friends(&mate_a, &neutral_of_the_race) && w.friends(&neutral_of_the_race, &mate_a),
        "a neutral of the player's own relation race is a friend"
    );
    let neutral_of_another_race = Figure {
        owner: 0,
        race: 2,
        cell: Cell::new(14, 10),
        ..Figure::default()
    };
    assert!(
        !w.friends(&mate_a, &neutral_of_another_race)
            && !w.friends(&neutral_of_another_race, &mate_a),
        "a neutral of another race is not"
    );
    // Two neutrals of the same race are friends of each other (the relation is positive).
    assert!(
        w.friends(&neutral_of_the_race, &neutral_of_the_race),
        "owner 0 vs owner 0 is the relation, not the clan"
    );
}

/// The player-of-clan find with two human teams: vtable slot 21 differs by goal class (ai225,
/// AI-01-60). The campaign goals (Agressive 0x00770BF0, Defensive 0x007739B0) name the first
/// live player slot of the team with no object test; the multiplayer goals (0x00775C80 /
/// 0x00777920, AI-01-36, MP-02-07) name the first live player slot of the team whose
/// special-object list is not empty. `Player` (28) is team byte 0, `Player2` (29) team 1; a
/// team with no live player names nobody. A player leaves its slot with its seat and its
/// figures (the earlier version of this test released player 1 by killing its avatar alone and
/// expected the living avatar to be the fallback - that fallback is gone, and the slot release
/// now also removes the seat).
#[test]
fn a_player_clan_names_the_first_live_player_of_its_team() {
    let mut w = split_world();
    let avatar_of = |w: &mut World, slot: u16, owner: u16, x: u16| {
        let mut a = figure(ORC, 0, x, 10);
        a.owner = owner;
        a.unit_id = 0;
        a.job.task = crate::figure::KIND_AVATAR;
        w.insert(slot, a);
    };
    // An owned monument: an entry of the player's special-object list. Put in the far sector
    // (x >= 32) so the target-map draw below still sees only the influence peak.
    let claim = |w: &mut World, id: u16, owner: u16, x: u16| {
        let mut m = crate::rts::monument::Monument::placed(&crate::rts::objects::SpecialObject {
            id,
            kind: 0x303,
            cell: Cell::new(x, 60),
            angle: 0,
            capacity: 0,
        });
        m.owner = owner;
        w.rts.monuments.insert(id, m);
    };
    // Without a lobby every player clan but `Player` is empty: the campaign's single player.
    avatar_of(&mut w, 9, CAMPAIGN_PLAYER, 16);
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp),
        None,
        "the multiplayer slot 21 needs a non-empty object list"
    );
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::Agressive),
        Some(CAMPAIGN_PLAYER),
        "the campaign slot 21 has no object test"
    );
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::Defensive),
        Some(CAMPAIGN_PLAYER)
    );
    assert_eq!(w.enemy_player(PLAYER_CLAN + 1, GoalKind::AgressiveMp), None);
    assert_eq!(
        w.enemy_player(5, GoalKind::AgressiveMp),
        None,
        "an AI clan is no player"
    );
    // The player claimed the start monument: the list is not empty.
    claim(&mut w, 100, CAMPAIGN_PLAYER, 40);
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp),
        Some(CAMPAIGN_PLAYER)
    );
    // Two human teams: owners 1 and 3 in team byte 0, owner 2 in team byte 1.
    w.set_clan(1, 0);
    w.set_clan(2, 1);
    w.set_clan(3, 0);
    avatar_of(&mut w, 10, 2, 20);
    avatar_of(&mut w, 11, 3, 24);
    claim(&mut w, 101, 2, 41);
    claim(&mut w, 102, 3, 42);
    assert_eq!(w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp), Some(1));
    assert_eq!(
        w.enemy_player(PLAYER_CLAN + 1, GoalKind::AgressiveMp),
        Some(2)
    );
    assert_eq!(
        w.enemy_player(PLAYER_CLAN + 2, GoalKind::AgressiveMp),
        None,
        "nobody plays team 2"
    );
    let from = Cell::new(10, 10);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Some(1), Area::default(), from),
        Cell::new(16, 8),
        "`Player` hunts team 0's players; the peak is the first densest block's corner"
    );
    assert_eq!(
        w.attack_target(PLAYER_CLAN + 1, Some(2), Area::default(), from),
        Cell::new(16, 8),
        "`Player2` reads team 1's layer only (its player at 20, 10 is in block 16, 8)"
    );
    // Team 0's first player falls: its seat is released and it has no object left. The find
    // moves on to its team-mate, and the released corpse no longer counts in the layer.
    w.player_clans.remove(&CAMPAIGN_PLAYER);
    if let Some(f) = w.figure_mut(9) {
        f.flags |= crate::figure::figure_flags::DEAD;
        f.owner = 0xFFFF;
    }
    w.rts.monuments.remove(&100);
    assert_eq!(w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp), Some(3));
    assert_eq!(w.enemy_player(PLAYER_CLAN, GoalKind::Agressive), Some(3));
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Some(3), Area::default(), from),
        Cell::new(24, 8)
    );
}

/// A campaign goal's slot 21 has no object test (0x00770BF0 / 0x007739B0): an enemy player
/// that owns nothing is still named, by the goal's init (0x00770CC0 stores slot 21 at +0xF8).
#[test]
fn a_campaign_goal_names_a_live_player_without_objects() {
    let mut w = world();
    let clan: AiTable = [
        ("Goal", number(4.0)),
        ("MinimalHomePointCrew", number(1.0)),
        ("MaximalHomePointCrew", number(10.0)),
        ("ScoutGroupSize", number(0.0)),
        ("Enemy", table(&[("Clan", number(28.0))])),
        (
            "HomePoint",
            table(&[("x", number(30.0)), ("y", number(30.0))]),
        ),
        (
            "AreaRange",
            table(&[
                ("x1", number(10.0)),
                ("y1", number(10.0)),
                ("x2", number(50.0)),
                ("y2", number(50.0)),
            ]),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mut script = AiScript::default();
    script.clans.insert(9, clan);
    w.set_ai_script(script);
    for i in 1..=3u16 {
        w.insert(i, figure(ORC, 9, 29 + i, 30));
    }
    // Player 1 has an avatar and owns nothing at all.
    let mut avatar = figure(ORC, 0, 16, 10);
    avatar.owner = CAMPAIGN_PLAYER;
    avatar.unit_id = 0;
    avatar.job.task = crate::figure::KIND_AVATAR;
    w.insert(9, avatar);
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::Agressive),
        Some(CAMPAIGN_PLAYER),
        "campaign slot 21: first live player, no object test"
    );
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp),
        None,
        "the multiplayer slot 21 needs a special object"
    );
    w.tick = 11;
    w.creature_pass();
    let c = &w.ai.clans[&9];
    assert_eq!(c.goal.kind, GoalKind::Agressive);
    let GoalDetail::Agressive(a) = &c.goal.detail else {
        panic!("the Agressive detail");
    };
    assert_eq!(a.enemy_player, CAMPAIGN_PLAYER, "the init stored slot 21");
    assert!(!a.ready, "readiness still needs a race monument");
    assert_eq!(
        w.goal_enemy_player(&c.goal, PLAYER_CLAN),
        Some(CAMPAIGN_PLAYER)
    );
}

/// Once a campaign goal is ready the decision never asks slot 21 again (0x007708E0): a player
/// that loses its last monument stays the enemy and the wave goes on hunting it.
#[test]
fn a_campaign_goal_keeps_its_target_after_the_last_monument_is_lost() {
    let mut w = world();
    let clan: AiTable = [
        ("Goal", number(4.0)),
        ("MinimalHomePointCrew", number(1.0)),
        ("MaximalHomePointCrew", number(10.0)),
        ("ScoutGroupSize", number(0.0)),
        ("AttackWaitTime", number(1.0)),
        ("Enemy", table(&[("Clan", number(28.0))])),
        (
            "HomePoint",
            table(&[("x", number(30.0)), ("y", number(30.0))]),
        ),
        (
            "AreaRange",
            table(&[
                ("x1", number(10.0)),
                ("y1", number(10.0)),
                ("x2", number(50.0)),
                ("y2", number(50.0)),
            ]),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mut script = AiScript::default();
    script.clans.insert(9, clan);
    w.set_ai_script(script);
    for i in 1..=4u16 {
        w.insert(i, figure(ORC, 9, 29 + i, 30));
    }
    let mut avatar = figure(ORC, 0, 16, 10);
    avatar.owner = CAMPAIGN_PLAYER;
    avatar.unit_id = 0;
    avatar.job.task = crate::figure::KIND_AVATAR;
    w.insert(9, avatar);
    // The player's claimed race monument: the goal becomes ready on its first decision.
    let mut m = crate::rts::monument::Monument::placed(&crate::rts::objects::SpecialObject {
        id: 100,
        kind: 0x303,
        cell: Cell::new(40, 60),
        angle: 0,
        capacity: 0,
    });
    m.owner = CAMPAIGN_PLAYER;
    w.rts.monuments.insert(100, m);
    for t in [11u64, 21, 31, 41, 51] {
        w.tick = t;
        w.creature_pass();
    }
    let wave = |w: &World| {
        w.ai.clans[&9]
            .goal
            .groups
            .values()
            .find(|g| g.kind == goals::kind::ATTACK)
            .and_then(|g| {
                w.formation(g.formation)
                    .map(|f| Cell::new(f.target.0, f.target.1))
            })
    };
    let GoalDetail::Agressive(a) = &w.ai.clans[&9].goal.detail else {
        panic!("the Agressive detail");
    };
    assert!(a.ready, "ready while the player holds the monument");
    assert_eq!(a.enemy_player, CAMPAIGN_PLAYER);
    assert_eq!(
        wave(&w),
        Some(Cell::new(30, 30)),
        "a wave group was made and formed up on its first member"
    );
    // The formation has reached its form-up target (world step does this in play).
    let fid = w.ai.clans[&9]
        .goal
        .groups
        .values()
        .find(|g| g.kind == goals::kind::ATTACK)
        .map(|g| g.formation)
        .expect("the wave's formation");
    let target = w.formation(fid).expect("the formation").target;
    w.formations.get_mut(fid).expect("the formation").leader = target;
    w.tick = 61;
    w.creature_pass();
    assert_eq!(
        wave(&w),
        Some(Cell::new(40, 60)),
        "the wave is out on the player's monument (the lighter entry of the map)"
    );
    // The last monument is lost. The wave reaches the cell it was sent to and draws again.
    w.rts.monuments.clear();
    let reached = w.formation(fid).expect("the formation").target;
    w.formations.get_mut(fid).expect("the formation").leader = reached;
    for t in [71u64, 81, 91] {
        w.tick = t;
        w.creature_pass();
    }
    let c = &w.ai.clans[&9];
    let GoalDetail::Agressive(a) = &c.goal.detail else {
        panic!("the Agressive detail");
    };
    assert!(a.ready, "ready is never re-checked (0x007708E0)");
    assert_eq!(a.enemy_player, CAMPAIGN_PLAYER, "the stored slot is kept");
    assert_eq!(
        w.goal_enemy_player(&c.goal, PLAYER_CLAN),
        Some(CAMPAIGN_PLAYER)
    );
    assert_eq!(
        wave(&w),
        Some(Cell::new(16, 8)),
        "the wave goes on hunting the player"
    );
}

/// The multiplayer goals' slot 21 requires the special-object list not empty (0x00775C80 /
/// 0x00777920): an earlier live team slot without objects is skipped, and the AgressiveMP init
/// (0x00775D70) stores the later slot at +0xF8.
#[test]
fn a_multiplayer_goal_skips_earlier_slots_without_objects() {
    let mut w = mp_world();
    let claim = |w: &mut World, id: u16, owner: u16, x: u16| {
        let mut m = crate::rts::monument::Monument::placed(&crate::rts::objects::SpecialObject {
            id,
            kind: 0x303,
            cell: Cell::new(x, 60),
            angle: 0,
            capacity: 0,
        });
        m.owner = owner;
        w.rts.monuments.insert(id, m);
    };
    // Team 0: players 1 and 3, both seated; player 1 owns nothing, player 3 holds a race
    // monument.
    w.set_clan(1, 0);
    w.set_clan(3, 0);
    claim(&mut w, 101, 3, 42);
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp),
        Some(3),
        "player 1 is skipped: no special object"
    );
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::Agressive),
        Some(1),
        "the campaign slot 21 would name player 1"
    );
    // A new goal 7 on the camp: the init stores slot 21's answer.
    w.ai_change_goal(9, 7);
    let c = &w.ai.clans[&9];
    let GoalDetail::Agressive(a) = &c.goal.detail else {
        panic!("the Agressive detail");
    };
    assert_eq!(a.enemy_player, 3, "stored from slot 21");
    assert_eq!(w.goal_enemy_player(&c.goal, PLAYER_CLAN), Some(3));
}

/// A multiplayer goal's player who loses the last object after readiness stays the enemy
/// (0x007708E0 re-asks slot 21 only while the stored slot is not live, and never once ready):
/// the stored slot at +0xF8 keeps its value.
#[test]
fn a_multiplayer_goal_keeps_its_player_after_the_last_object_is_lost() {
    let mut w = mp_world();
    let claim = |w: &mut World, id: u16, owner: u16, x: u16| {
        let mut m = crate::rts::monument::Monument::placed(&crate::rts::objects::SpecialObject {
            id,
            kind: 0x303,
            cell: Cell::new(x, 60),
            angle: 0,
            capacity: 0,
        });
        m.owner = owner;
        w.rts.monuments.insert(id, m);
    };
    w.set_clan(1, 0);
    w.set_clan(3, 0);
    claim(&mut w, 101, 3, 42);
    w.tick = 21;
    w.creature_pass();
    w.ai_change_goal(9, 7);
    for t in [31u64, 41] {
        w.tick = t;
        w.creature_pass();
    }
    let ready = |w: &World| match &w.ai.clans[&9].goal.detail {
        GoalDetail::Agressive(a) => (a.ready, a.enemy_player),
        _ => (false, 0),
    };
    assert_eq!(ready(&w), (true, 3), "ready on the stored slot 3");
    // Player 3 loses the last object.
    w.rts.monuments.remove(&101);
    assert_eq!(
        w.enemy_player(PLAYER_CLAN, GoalKind::AgressiveMp),
        None,
        "a fresh slot 21 call now finds nobody"
    );
    for t in [51u64, 61, 71, 81] {
        w.tick = t;
        w.creature_pass();
    }
    assert_eq!(
        ready(&w),
        (true, 3),
        "the goal stays ready and keeps its stored player"
    );
    assert_eq!(
        w.goal_enemy_player(&w.ai.clans[&9].goal, PLAYER_CLAN),
        Some(3)
    );
}

/// 0x00772AE0 (ai225): a non-zero `AttackGroupSize` launches a wave only when the surplus above
/// `MinimalHomePointCrew` equals it exactly - a smaller surplus returns before the launch and a
/// larger one falls past it; with size 0 the whole surplus leaves. Shipped Agressive tables set
/// 1..10 on 17 campaign maps (P102, P109, P110, P111, P115, P12, P201, p203, P207, P209, p21,
/// P211, P213, p62, P7, P77, P11).
#[test]
fn a_fixed_attack_group_size_waves_only_on_the_exact_surplus() {
    let run = |members: u16, size: f64| -> Option<usize> {
        let mut w = world();
        let mut script = AiScript::default();
        let clan: AiTable = [
            ("Goal", number(4.0)),
            ("MinimalHomePointCrew", number(1.0)),
            ("MaximalHomePointCrew", number(10.0)),
            ("ScoutGroupSize", number(0.0)),
            ("AttackGroupSize", number(size)),
            ("AttackWaitTime", number(1.0)),
            ("Enemy", table(&[("Clan", number(5.0))])),
            (
                "HomePoint",
                table(&[("x", number(30.0)), ("y", number(30.0))]),
            ),
            (
                "AreaRange",
                table(&[
                    ("x1", number(10.0)),
                    ("y1", number(10.0)),
                    ("x2", number(50.0)),
                    ("y2", number(50.0)),
                ]),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        script.clans.insert(9, clan);
        w.set_ai_script(script);
        for i in 1..=members {
            w.insert(i, figure(ORC, 9, 29 + i, 30));
        }
        // Enemy clan 5's figure gives the wave a peak to march to in its sector.
        w.insert(9, figure(ORC, 5, 20, 20));
        for t in [11u64, 21, 31, 41, 51] {
            w.tick = t;
            w.creature_pass();
        }
        w.ai.clans[&9]
            .goal
            .groups
            .values()
            .find(|g| g.kind == goals::kind::ATTACK)
            .map(|g| g.members.len())
    };
    assert_eq!(run(4, 3.0), Some(3), "surplus 3 == size 3");
    assert_eq!(run(3, 2.0), Some(2), "surplus 2 == size 2");
    assert_eq!(run(4, 2.0), None, "surplus 3 > size 2");
    assert_eq!(run(4, 4.0), None, "surplus 3 < size 4");
}

/// 0x0077B200 (ai225): the Attack activity's leader cell is the formation's walk cell
/// (0x0070EE40): the target map and the influence peak are read in that cell's sector, not the
/// figure's. The formation's walk is ordered (FormationWalk to the raw drawn target, mode 0)
/// only when the leader cell is not (0, 0), farther than 5 cells from the target (squared
/// distance 26, 0x0077A980) and in the same sector (0x006BC930); within 5 cells nothing is
/// ordered. Until the leader has reached the formation's own target (the form-up, 0x0070EF9B)
/// no new target is chosen.
#[test]
fn an_attack_activity_reads_the_formations_leader_cell_and_gates_the_formation_walk() {
    let mut w = split_world();
    // The figure stands in sector 1; its formation's leader cell is in sector 2.
    w.insert(1, figure(ORC, 4, 10, 10));
    w.figure_mut(1).unwrap().group_leader = 1;
    let fid = w
        .formations
        .create(crate::formation::kind::LOOSE)
        .expect("a formation");
    {
        let fm = w.formations.get_mut(fid).expect("the formation");
        fm.leader = (40, 10);
        fm.target = (40, 10);
    }
    w.figure_mut(1).unwrap().formation = fid;
    // Enemy clan 5's figure in sector 2: its block's corner is (40, 8), 2 cells from the leader.
    w.insert(9, figure(ORC, 5, 42, 10));
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let id = w.make_group(
        &mut goal,
        goals::kind::ATTACK,
        1,
        Activity::attack(5, Area::default()),
    );
    let g = goal.groups.get_mut(&id).unwrap();
    g.members.insert(1);
    g.leader = 1;
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(10, 10),
            range: 3,
        },
        enemy: 5,
        no_scout: Vec::new(),
    };
    let target_of = |goal: &Goal| match &goal.groups[&id].activity {
        Activity::Attack { preset, .. } => *preset,
        _ => panic!("an attack activity"),
    };
    // One pass draws the peak (40, 8), within 5 cells of the leader (40, 10): no
    // FormationWalk is ordered and the formation target stays (40, 10). The map has one entry,
    // so the draw takes one random word with bound 0x006AD200(1 >> 1).
    let mut expect = w.rng;
    let _ = expect.draw(0);
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, expect, "the target choice draws one random word");
    assert_eq!(
        w.formation(fid).unwrap().target,
        (40, 10),
        "a drawn target within 5 cells of the leader orders no formation walk"
    );
    assert_eq!(
        target_of(&goal),
        Cell::default(),
        "the drawn target is not stored in the activity's pre-set point"
    );
    // Enemy far in the same sector: block (6, 1)'s corner (48, 8), over 5 cells from the leader.
    // The peak is read in the leader cell's sector (2), not the figure's (1).
    w.figure_mut(9).unwrap().cell = Cell::new(50, 10);
    let mut expect = w.rng;
    let _ = expect.draw(0);
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, expect, "every pass past the gate draws again");
    assert_eq!(
        w.formation(fid).unwrap().target,
        (48, 8),
        "farther than 5 cells in the same sector: FormationWalk to the raw target"
    );
    // The formation has not reached its own target: the gate returns before the target choice,
    // so no random word is drawn and nothing is ordered.
    w.formations.get_mut(fid).unwrap().target = (40, 40);
    let rng = w.rng;
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, rng, "leader not at the formation target: no draw");
    assert_eq!(w.formation(fid).unwrap().target, (40, 40));
}

/// 0x0077B200 / 0x0077A9E0 (ai225): the target chooser is called on every pass past the arrival
/// gate, so the wave redraws while it stands at its target and takes one random word per draw.
/// A FormationWalk to a changed draw overwrites the formation's target and clears its plan
/// (0x0070EACC); the group still walked and arrives at the cell it was last sent to. The
/// pre-set point at +0x48/+0x4C (0x0077B150, the Defensive alarm cell) is returned once and
/// cleared without a draw.
#[test]
fn an_attack_wave_redraws_each_pass_and_still_arrives() {
    let mut w = split_world();
    // Two members in sector 2 as a loose formation; the first trigger lays them out.
    for i in 1..=2u16 {
        w.insert(i, figure(ORC, 4, 35 + i, 10));
    }
    let fid = w
        .formations
        .create(crate::formation::kind::LOOSE)
        .expect("a formation");
    w.add_to_formation(1, fid);
    w.add_to_formation(2, fid);
    w.step_formations();
    let f = w.formation(fid).unwrap();
    assert_eq!(f.leader, (36, 10), "the layout takes the members' centre");
    assert_eq!(f.target, (36, 10), "laid out with no walk target yet");
    // One enemy player figure in sector 2: block (6, 5)'s corner is (48, 40), far from the
    // formation and in its sector.
    player_at(&mut w, 9, 52, 40);
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let id = w.make_group(
        &mut goal,
        goals::kind::ATTACK,
        2,
        Activity::attack(PLAYER_CLAN, Area::default()),
    );
    let g = goal.groups.get_mut(&id).unwrap();
    g.members.insert(1);
    g.members.insert(2);
    g.leader = 1;
    g.formation = fid;
    for i in 1..=2u16 {
        w.figure_mut(i).unwrap().group_leader = 1;
    }
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(10, 10),
            range: 3,
        },
        enemy: PLAYER_CLAN,
        no_scout: Vec::new(),
    };
    // First pass past the gate: one draw, and the formation is sent to the distant peak.
    let mut expect = w.rng;
    let _ = expect.draw(0);
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, expect);
    assert_eq!(w.formation(fid).unwrap().target, (48, 40));
    // While the leader is farther than 5 cells from the formation target the gate returns
    // before the draw: no random word, no change of target.
    let rng = w.rng;
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, rng, "gated pass draws nothing");
    assert_eq!(w.formation(fid).unwrap().target, (48, 40));
    // Walk the formation until the arrival gate opens (squared distance <= 26).
    let mut steps = 0;
    loop {
        w.step_formations();
        steps += 1;
        let f = w.formation(fid).unwrap();
        let (dx, dy) = (
            i32::from(f.target.0) - i32::from(f.leader.0),
            i32::from(f.target.1) - i32::from(f.leader.1),
        );
        if dx * dx + dy * dy <= 26 || steps > 2000 {
            break;
        }
    }
    assert!(steps <= 2000, "the formation reached the gate of (48, 40)");
    // At the gate every pass draws again: two passes take two random words, and the draw
    // (48, 40) lies within 5 cells, so nothing is ordered and the walk goes on.
    for _ in 0..2 {
        let mut expect = w.rng;
        let _ = expect.draw(0);
        assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
        assert_eq!(w.rng, expect, "one random word per pass past the gate");
        assert_eq!(w.formation(fid).unwrap().target, (48, 40));
    }
    // Move the enemy so the draw changes: block (4, 4)'s corner (32, 32), still sector 2. The
    // changed draw orders FormationWalk and the formation target becomes the new cell.
    w.figure_mut(9).unwrap().cell = Cell::new(34, 34);
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(
        w.formation(fid).unwrap().target,
        (32, 32),
        "a changed draw retargets the marching group"
    );
    // The group still arrives: keep redrawing on every pass while the formation walks.
    for _ in 0..4000 {
        w.step_formations();
        if w.tick.is_multiple_of(10) {
            let _ = w.run_activity(&view, &mut goal, id, 1);
        }
        w.tick += 1;
        if w.formation(fid).unwrap().arrived() {
            break;
        }
    }
    let f = w.formation(fid).unwrap();
    assert!(f.arrived(), "the group arrives at its target");
    assert_eq!(f.leader, (32, 32));
}

/// 0x0077B150 / 0x0077A9E0 (ai225): the pre-set point both wave launchers hand the activity
/// (the Defensive alarm target; the Agressive launcher always passes (0, 0)) is used once
/// without a random draw and then cleared; the next pass past the gate draws from the map.
#[test]
fn a_wave_uses_its_preset_point_once_and_then_draws() {
    let mut w = split_world();
    player_at(&mut w, 9, 52, 40);
    w.insert(1, figure(ORC, 4, 10, 10));
    w.figure_mut(1).unwrap().group_leader = 1;
    let fid = w
        .formations
        .create(crate::formation::kind::LOOSE)
        .expect("a formation");
    {
        let fm = w.formations.get_mut(fid).unwrap();
        fm.leader = (40, 10);
        fm.target = (40, 10);
    }
    w.figure_mut(1).unwrap().formation = fid;
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let mut activity = Activity::attack(PLAYER_CLAN, Area::default());
    if let Activity::Attack { preset, .. } = &mut activity {
        *preset = Cell::new(40, 20);
    }
    let id = w.make_group(&mut goal, goals::kind::ATTACK, 1, activity);
    let g = goal.groups.get_mut(&id).unwrap();
    g.members.insert(1);
    g.leader = 1;
    g.formation = fid;
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(10, 10),
            range: 3,
        },
        enemy: PLAYER_CLAN,
        no_scout: Vec::new(),
    };
    // The pre-set point (40, 20) is beyond 5 cells of the leader and same sector: FormationWalk to
    // it, the point is cleared, and no random word is drawn.
    let rng = w.rng;
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, rng, "the pre-set point takes no draw");
    assert_eq!(w.formation(fid).unwrap().target, (40, 20));
    let preset = match &goal.groups[&id].activity {
        Activity::Attack { preset, .. } => *preset,
        _ => panic!("an attack activity"),
    };
    assert_eq!(
        preset,
        Cell::default(),
        "the point is cleared after one use"
    );
    // Past the arrival gate the map is drawn: one word.
    w.formations.get_mut(fid).unwrap().leader = (40, 20);
    let mut expect = w.rng;
    let _ = expect.draw(0);
    assert_eq!(w.run_activity(&view, &mut goal, id, 1), status::GOING_ON);
    assert_eq!(w.rng, expect);
    assert_eq!(
        w.formation(fid).unwrap().target,
        (48, 40),
        "the map draw sends the wave to the enemy peak"
    );
}

/// 0x00775D70 / 0x00777A10 with 0x0076C990 -> 0x0069AF70 (AI-01-55, AI-01-60): a goal 7 / 8
/// clan's home point is its entry `clan - 2` of the map's creep-camp spawn objects (type 0x9ED),
/// in cell order y then x; a missing entry or an entry at (0, 0) is the map's middle.
#[test]
fn a_goal_7_home_point_is_the_clans_spawn_camp_in_cell_order() {
    let mut w = world();
    w.set_ai_script(AiScript {
        free_agressive: Some(free_agressive()),
        ..AiScript::default()
    });
    // Three clans 4, 5, 6 (entries 2, 3, 4 of the list).
    for (slot, clan) in [(1u16, 4u8), (2, 5), (3, 6)] {
        let mut f = figure(ORC, clan, 10 + slot, 30);
        f.stats.agility.base = 10 * slot;
        w.insert(slot, f);
    }
    // The spawn camps, listed out of order: cell order by y then x is (20,5), (5,10), (10,30),
    // so clan 4 -> index 2 (10,30), clan 5 -> index 3 (none: middle), clan 6 -> index 4 (none).
    for (id, cell) in [
        (1u16, Cell::new(10, 30)),
        (2, Cell::new(20, 5)),
        (3, Cell::new(5, 10)),
    ] {
        let ok = w.map_objects.place_at(
            id,
            crate::objects::MapObject {
                id,
                kind: 0x9ED,
                cell,
                angle: 0,
                script_id: 0,
                xdata: std::collections::BTreeMap::new(),
                dialog: false,
            },
        );
        assert!(ok, "camp object {id} placed");
    }
    // A non-camp object is not a home point.
    w.map_objects.place_at(
        4,
        crate::objects::MapObject {
            id: 4,
            kind: 0x123,
            cell: Cell::new(1, 1),
            angle: 0,
            script_id: 0,
            xdata: std::collections::BTreeMap::new(),
            dialog: false,
        },
    );
    w.tick = 11;
    w.creature_pass();
    for clan in [4u8, 5, 6] {
        w.ai_change_goal(clan, 7);
    }
    for (clan, expected) in [
        (4u8, Cell::new(10, 30)),
        (5, Cell::new(32, 32)),
        (6, Cell::new(32, 32)),
    ] {
        let c = &w.ai.clans[&clan];
        assert_eq!(c.home.cell, expected, "clan {clan} home");
    }
}

/// 0x0077B200 (round 2 rest239): the Attack run only clears the AI flags and returns 5 for a
/// formation member that is not its leader; the engine body has no direct building or stone
/// strike order (ours had one before the member test). A non-leader standing beside an enemy
/// building therefore gets no attack order.
#[test]
fn a_non_leader_wave_member_beside_an_enemy_building_gets_no_strike_order() {
    let mut w = split_world();
    for i in 1..=2u16 {
        w.insert(i, figure(ORC, 4, 35 + i, 10));
    }
    let fid = w
        .formations
        .create(crate::formation::kind::LOOSE)
        .expect("a formation");
    w.add_to_formation(1, fid);
    w.add_to_formation(2, fid);
    for i in 1..=2u16 {
        w.figure_mut(i).unwrap().group_leader = 1;
    }
    let mut player = figure(ORC, 0, 40, 10);
    player.owner = CAMPAIGN_PLAYER;
    w.insert(9, player);
    w.rts.records.insert(
        7,
        crate::rts::construction::BuildingRecord {
            cell: Cell::new(36, 10),
            owner: CAMPAIGN_PLAYER,
            kind: 1,
            health: 100,
            life_max: 100,
            level: 1,
            ..Default::default()
        },
    );
    let mut goal = goals::empty_goal(GoalKind::Agressive);
    let id = w.make_group(
        &mut goal,
        goals::kind::ATTACK,
        2,
        Activity::attack(PLAYER_CLAN, Area::default()),
    );
    {
        let g = goal.groups.get_mut(&id).unwrap();
        g.members.insert(1);
        g.members.insert(2);
        g.leader = 1;
        g.formation = fid;
    }
    assert_eq!(
        w.goal_enemy_player(&goal, PLAYER_CLAN),
        Some(CAMPAIGN_PLAYER),
        "the player slot resolves"
    );
    let view = ClanView {
        id: 4,
        home: HomePoint {
            cell: Cell::new(10, 10),
            range: 3,
        },
        enemy: PLAYER_CLAN,
        no_scout: Vec::new(),
    };
    assert_eq!(w.run_activity(&view, &mut goal, id, 2), status::GOING_ON);
    let f = w.figure(2).unwrap();
    assert_eq!(
        f.next_job.id,
        JobId::NONE,
        "the non-leader got no building attack order"
    );
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);
    assert!(
        f.flags & figure_flags::AGGROED != 0,
        "its figure flag was set"
    );
    assert_eq!(w.figure(1).unwrap().next_job.id, JobId::NONE);
}

/// Round 2 rest239, item A: an Attack wave's own orders (`0x0077B200`) are only the formation
/// walk; the damage comes from each member's battle check: the race `Flags` bit 5 building pass
/// (`RACE-01-10`, `0x0075C5C1`) for buildings and the stone retarget scan (`0x0075EDA1`,
/// `RTS-01-66`/`-118`) for a held monument/bindstone, which asks no race bit. A formation
/// member on its slot (or an Attack wave member, activity 3) reaches that check, so removing
/// `strike_building` must not stop the stone blow:
///   * race 100 (flags bit 5) razes the hall and the hut and damages the monument;
///   * race 109 (flags 0x4a, no bit 5) razes neither building but still damages the monument.
///
/// This is the test to run once with our `ai/activities.rs` and once with main's (3fc666a79)
/// file swapped in: main's `strike_building` also razes the two buildings with race 109.
#[test]
fn a_wave_razes_buildings_with_bit5_and_only_the_stone_without_it() {
    use crate::rts::construction::building_flags;
    use crate::rts::objects::SpecialObject;
    use crate::rts::Monument;
    use crate::world::GridPlanner;

    const HALL: u8 = 1;
    const HUT: u8 = 4;
    const MONUMENT: u16 = 100;
    const POWER: u32 = 100;

    fn wave_world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::NOTHING, 500),
            (JobId::GOTO, 790),
            (JobId::WALK_TO_ATTACK_BUILDING, 790),
            (JobId::WALK_TO_ATTACK_MONUMENT, 790),
            (JobId::HIT_TARGET, 1300),
        ]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        let row = |faction: u16| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 20,
            hear_range: 5,
            aggro_range: 100,
            group_size_max: 7,
            ai_flags: 2,
            ..RaceBattle::default()
        };
        // Race 0/1 = the player's side; 100 (orc) carries bit 5, 109 (spider) does not.
        w.set_battle_rules(BattleRules::from_rows(
            &[(0, row(1)), (1, row(1)), (100, row(2)), (109, row(2))],
            &[((1, 2), -100), ((2, 1), -100)],
        ));
        w.handlers
            .spells
            .set_race_flags(100, crate::race::flags::ATTACKS_BUILDINGS);
        w.handlers.spells.set_race_flags(109, 0);
        w.enable_creature_ai();
        let mut catalog = crate::rts::catalog::RtsCatalog::default();
        for (id, life) in [(HALL, 120u16), (HUT, 80u16)] {
            catalog.buildings.insert(
                id,
                crate::rts::catalog::BuildingDef {
                    id,
                    race: 1,
                    life,
                    cost: Vec::new(),
                    ..crate::rts::catalog::BuildingDef::default()
                },
            );
        }
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        w
    }

    fn wave_figure(race: u8, clan: u8, x: u16, y: u16) -> Figure {
        let mut f = figure(race, clan, x, y);
        f.owner = 0;
        f.job.task = 11;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.flags = job_flags::CHECK_BATTLE;
        f.stats.strength.base = 100;
        f.stats.life.base = 200;
        f.stats.stamina.base = 100;
        f.stats.walk_speed.base = 100;
        f.stats.agility.base = 50;
        f.melee.min_damage = 5;
        f.melee.max_damage = 5;
        f.melee.min_range = 1;
        f.melee.max_range = 1;
        f
    }

    fn complete(w: &mut World, kind: u8, cell: Cell) -> u16 {
        let id = w
            .place_building(CAMPAIGN_PLAYER, kind, cell, 0, &[])
            .unwrap();
        let rec = w.rts.records.get_mut(&id).unwrap();
        rec.flags |= building_flags::COMPLETE;
        rec.build_up = 0;
        rec.build_max = 0;
        rec.health = rec.life_max;
        rec.life_current_max = rec.life_max;
        id
    }

    let run = |race: u8, monument_at: Cell| -> (usize, u32) {
        let mut w = wave_world();
        // The player's base: a hall, a hut and a claimed monument, no defenders.
        let hall = complete(&mut w, HALL, Cell::new(30, 25));
        let hut = complete(&mut w, HUT, Cell::new(40, 25));
        let mut m = Monument::placed(&SpecialObject {
            id: MONUMENT,
            kind: 0x303,
            cell: monument_at,
            angle: 0,
            capacity: 1,
        });
        m.owner = CAMPAIGN_PLAYER;
        m.power = POWER as u16;
        m.power_max = POWER as u16;
        w.rts.monuments.insert(MONUMENT, m);
        // One Agressive clan of four figures of `race`, with a home point and area round the map.
        let clan: AiTable = [
            ("Goal", number(4.0)),
            ("MinimalHomePointCrew", number(0.0)),
            ("MaximalHomePointCrew", number(10.0)),
            ("ScoutGroupSize", number(0.0)),
            ("MaximalNumberScoutGroups", number(0.0)),
            ("AttackGroupSize", number(0.0)),
            ("AttackWaitTime", number(1.0)),
            ("AttackFrequency", number(1000.0)),
            ("Enemy", table(&[("Clan", number(28.0))])),
            (
                "HomePoint",
                table(&[("x", number(5.0)), ("y", number(25.0))]),
            ),
            (
                "AreaRange",
                table(&[
                    ("x1", number(0.0)),
                    ("y1", number(0.0)),
                    ("x2", number(60.0)),
                    ("y2", number(60.0)),
                ]),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut script = AiScript::default();
        script.clans.insert(9, clan);
        w.set_ai_script(script);
        for (slot, x) in [(1u16, 4u16), (2, 5), (3, 6), (4, 7)] {
            w.insert(slot, wave_figure(race, 9, x, 25));
        }
        let mut planner = GridPlanner;
        let ticks = 5 * 60 * crate::TICKS_PER_SECOND;
        let mut max_drop = 0u32;
        for _ in 0..ticks {
            w.step(&mut planner);
            if let Some(m) = w.rts.monuments.get(&MONUMENT) {
                max_drop = max_drop.max(POWER.saturating_sub(u32::from(m.power)));
            }
        }
        let lost = [hall, hut]
            .into_iter()
            .filter(|id| w.rts.records.get(id).is_none_or(|r| r.health == 0))
            .count();
        let damage = max_drop;
        println!(
            "rest239 wave race={race} bit5={} buildings_lost={lost} monument_damage={damage}",
            race == 100
        );
        (lost, damage)
    };

    let (bit5_lost, bit5_damage) = run(100, Cell::new(35, 20));
    assert_eq!(
        bit5_lost, 2,
        "the bit-5 race razes the hall and the hut through the battle check's building pass"
    );
    assert!(
        bit5_damage > 0,
        "the bit-5 race also damages the held monument through the stone scan"
    );
    let (plain_lost, plain_damage) = run(109, Cell::new(35, 20));
    assert_eq!(
        plain_lost, 0,
        "a race without bit 5 cannot melee-attack buildings (no strike order exists in 0x0077B200)"
    );
    assert!(
        plain_damage > 0,
        "the stone scan asks no race bit: the no-bit-5 wave still damages the monument"
    );
}
