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
fn only_animals_join_clan_zero_and_npcs_and_owned_figures_join_none() {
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
    assert_eq!(w.ai.member_of.get(&2), None);
    assert_eq!(w.ai.member_of.get(&3), None);
    assert_eq!(w.ai.member_of.get(&4), None);
    assert_eq!(w.ai.clans[&0].race, ANY_RACE);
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
        w.attack_target(PLAYER_CLAN, Area::default(), Cell::new(36, 12)),
        Cell::new(40, 8),
        "the densest player block's corner, in the wave's sector"
    );
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Area::default(), Cell::new(10, 10)),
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
        w.attack_target(PLAYER_CLAN, Area::default(), from),
        Cell::new(40, 8),
        "a tie keeps the first block in the scan"
    );
    // One more figure in the next block makes it the peak.
    player_at(&mut w, 8, 43, 20);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Area::default(), from),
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
        w.attack_target(PLAYER_CLAN, Area::default(), Cell::new(36, 12)),
        Cell::new(40, 8),
        "the corpse is still in the block list"
    );
    w.figure_mut(2).unwrap().owner = 0xFFFF;
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Area::default(), Cell::new(36, 12)),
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
        w.attack_target(5, Area::default(), Cell::new(36, 12)),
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
        w.attack_target(PLAYER_CLAN, Area::default(), Cell::new(189, 278)),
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

/// The player-of-clan find with two human teams (0x00775C80 / 0x00777920, AI-01-36, MP-02-07):
/// `Player` (28) names the first live player of team byte 0, `Player2` (29) the first of team
/// byte 1; a team nobody plays names nobody. A wave of each clan aims at its own team's
/// player, and when team 0's first player falls the next of the team takes its place.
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
    // Without a lobby every player clan but `Player` is empty: the campaign's single player.
    avatar_of(&mut w, 9, CAMPAIGN_PLAYER, 16);
    assert_eq!(w.enemy_player(PLAYER_CLAN), Some(CAMPAIGN_PLAYER));
    assert_eq!(w.enemy_player(PLAYER_CLAN + 1), None);
    assert_eq!(w.enemy_player(5), None, "an AI clan is no player");
    // Two human teams: owners 1 and 3 in team byte 0, owner 2 in team byte 1.
    w.set_clan(1, 0);
    w.set_clan(2, 1);
    w.set_clan(3, 0);
    avatar_of(&mut w, 10, 2, 20);
    avatar_of(&mut w, 11, 3, 24);
    assert_eq!(w.enemy_player(PLAYER_CLAN), Some(1));
    assert_eq!(w.enemy_player(PLAYER_CLAN + 1), Some(2));
    assert_eq!(w.enemy_player(PLAYER_CLAN + 2), None, "nobody plays team 2");
    let from = Cell::new(10, 10);
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Area::default(), from),
        Cell::new(16, 8),
        "`Player` hunts team 0's players; the peak is the first densest block's corner"
    );
    assert_eq!(
        w.attack_target(PLAYER_CLAN + 1, Area::default(), from),
        Cell::new(16, 8),
        "`Player2` reads team 1's layer only (its player at 20, 10 is in block 16, 8)"
    );
    // Team 0's first player falls and its slot is released: the find moves on to its team-mate,
    // and the released corpse no longer counts in team 0's influence layer.
    if let Some(f) = w.figure_mut(9) {
        f.flags |= crate::figure::figure_flags::DEAD;
        f.owner = 0xFFFF;
    }
    assert_eq!(w.enemy_player(PLAYER_CLAN), Some(3));
    assert_eq!(
        w.attack_target(PLAYER_CLAN, Area::default(), from),
        Cell::new(24, 8)
    );
}
