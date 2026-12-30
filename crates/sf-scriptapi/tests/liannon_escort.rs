// SPDX-License-Identifier: GPL-3.0-or-later
//! QUEST-001 / QUEST-011: Liannon's "Escort the soldiers" chain (quests 16 -> 17 -> 262) played
//! through the real script and dialog path, with no flag set by hand: Celen's dialog starts the
//! escort, the five troopers march, the goblins at the portal are struck down, the player talks to
//! a trooper at the portal keep and takes its answer, the trooper walks to the gate, and the gate
//! opens on `pfQuestGetToEloniSolved` (`p1/n1608.lua`, `p1/n0.lua`, `p1/n3132.lua`).
//!
//! What is staged (game progress before the escort, not the escort's own flags): quest 14 active,
//! the Snarf quest's player flag and the dagger already handed over. Skips when the install or
//! the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut, Talk};
use sf_scriptapi::ScriptApi;

/// `kDbQuestStateActive` / `kDbQuestStateSolved` (`engine_consts.rs`).
const ACTIVE: u8 = 3;
const SOLVED: u8 = 4;
/// The escort's control points (`n1406.lua`, `n1608.lua`).
const ROUTE: [(u16, u16); 13] = [
    (112, 117),
    (108, 122),
    (97, 130),
    (91, 132),
    (88, 135),
    (85, 147),
    (87, 155),
    (85, 161),
    (82, 166),
    (83, 171),
    (82, 177),
    (81, 183),
    (72, 199),
];
const CELEN: u32 = 1392;
const TROOPERS: [u32; 5] = [1406, 1608, 1609, 1610, 1611];
const GOBLINS: [u32; 5] = [2862, 1617, 1695, 1693, 1698];

/// A player flag of the script's variable table (`None`: never written).
fn player_flag(run: &Run, name: &str) -> Option<i32> {
    run.api
        .export_player_state()
        .vars
        .rows
        .iter()
        .find(|r| r.player != 0 && r.name.trim_start_matches("pf") == name)
        .map(|r| r.int_value)
}

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let map = common::corpus_map("map/campaign/001_liannon.map")?;
        let doc = sf_map::MapDocument::load(&map).ok()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
        let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
        world.platform = 1;
        world.place_campaign_objects(&doc);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.populate_from_map(&doc, &units);
        let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
        let mut hero = units.build_avatar(
            &sf_game::AvatarChoice::default(),
            &sf_game::StarterKit::default(),
            at,
        );
        hero.cell = at;
        hero.destination = at;
        let avatar = world.free_slot()?;
        world.insert(avatar, hero);
        world.start_idle(avatar);
        world.units = Some(units);
        let api = ScriptApi::new(&install, 1).expect("script host");
        Some(Run { world, api, avatar })
    }

    fn step(&mut self) -> Vec<DialogOut> {
        // The avatar is kept alive for the run: its life is refilled before every step, and a
        // death that landed between two steps (a 152-damage hit from a camp woken by the escort's
        // goblin fights) is undone completely - the die job (41) would otherwise leave a corpse
        // that rots and frees the slot while the figure stands (COMBAT-01-40's 35-cell bound is
        // what lets the camp at (93,122) reach the avatar parked at Celen's cell).
        let dying = self.world.figure(self.avatar).is_some_and(|f| {
            f.has_flag(figure_flags::DEAD) || f.job.id == sf_game::job::JobId::DIE
        });
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.stats.life.used = 0;
            f.flags &= !figure_flags::DEAD;
        }
        if dying {
            self.world.start_idle(self.avatar);
        }
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
        self.api.take_dialog()
    }

    /// Every trooper that stands gets its life back.
    fn heal_troopers(&mut self) {
        for n in TROOPERS {
            if let Some(f) = self
                .world
                .find_npc(n)
                .and_then(|i| self.world.figure_mut(i))
            {
                if !f.has_flag(figure_flags::DEAD) {
                    f.stats.life.used = 0;
                }
            }
        }
    }

    fn run(&mut self, ticks: u64) {
        let end = self.world.tick + ticks;
        while self.world.tick < end {
            self.step();
        }
    }

    /// The avatar stands on a free cell next to `cell` (the walk is not what is tested here).
    fn avatar_near(&mut self, cell: Cell) {
        let near = self.world.spawn_cell(cell, &[cell]);
        if let (Some(to), Some(f)) = (near, self.world.figure_mut(self.avatar)) {
            f.cell = to;
            f.destination = to;
        }
    }

    /// The player right-clicks `npc`: the avatar is ordered to talk and the world raises
    /// `DialogStarted` when it has arrived (`ingame.rs` then sends message 0x1F5A). Returns
    /// whether the dialog started.
    fn click_talk(&mut self, npc: u32) -> bool {
        let slot = self.world.find_npc(npc).expect("npc on the map");
        self.world.order_talk(self.avatar, slot);
        for _ in 0..300 {
            self.step();
            for e in self.world.take_events() {
                if matches!(e, sf_game::handlers::GameEvent::DialogStarted { npc: n, .. } if n == slot)
                {
                    return true;
                }
            }
        }
        false
    }

    /// One conversation as the app plays it: the player talks to `npc` (message 0x1F5A), each
    /// line the script sends is shown, a forced continuation is taken, and `choose` picks from
    /// an offered list (`None` closes the dialog). Returns the lines shown.
    fn talk(&mut self, npc: u32, choose: &dyn Fn(&Talk) -> Option<u32>) -> Vec<String> {
        self.api.dialog_event(npc, DialogEvent::Begin);
        let mut shown = Vec::new();
        let mut quiet = 0;
        for _ in 0..400 {
            let out = self.step();
            if out.is_empty() {
                quiet += 1;
                if quiet > 40 {
                    break;
                }
                continue;
            }
            quiet = 0;
            for o in out {
                match o {
                    DialogOut::End { .. } => {
                        self.api.dialog_event(npc, DialogEvent::End);
                        self.step();
                        return shown;
                    }
                    DialogOut::Talk { talk, .. } => {
                        shown.push(talk.message.tag.clone());
                        let forced = talk.answers.iter().find(|a| a.forced).map(|a| a.id);
                        let pick = forced.or_else(|| choose(&talk));
                        match pick {
                            Some(id) => self.api.dialog_event(npc, DialogEvent::Answer(id)),
                            None => {
                                self.api.dialog_event(npc, DialogEvent::End);
                                self.step();
                                return shown;
                            }
                        }
                    }
                }
            }
        }
        self.api.dialog_event(npc, DialogEvent::End);
        self.step();
        shown
    }

    fn quest(&self, id: u32) -> u8 {
        self.api
            .quest_rows()
            .iter()
            .find(|q| q.quest == id)
            .map_or(0, |q| q.state as u8)
    }

    fn dump(&self, label: &str) {
        if std::env::var_os("SFSA_VERBOSE").is_none() {
            return;
        }
        let troops: Vec<_> = TROOPERS
            .iter()
            .map(|n| {
                self.world
                    .find_npc(*n)
                    .and_then(|i| self.world.figure(i))
                    .map(|f| (f.cell.x, f.cell.y, f.job))
            })
            .collect();
        eprintln!(
            "[{label}] t{} q14 {} q15 {} q16 {} q17 {} q262 {} troops {:?} flags {:?}",
            self.world.tick,
            self.quest(14),
            self.quest(15),
            self.quest(16),
            self.quest(17),
            self.quest(262),
            troops,
            self.api
                .global_vars()
                .iter()
                .filter(|(k, v)| **v != 0
                    && (k.contains("Troop")
                        || k.contains("Portal")
                        || k.contains("Q16")
                        || k.contains("Q17")
                        || k.contains("EinerGeht")))
                .collect::<Vec<_>>(),
        );
    }
}

/// Run `f` on a thread with a big stack (the Lua host recurses deeply).
fn big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// What one escort run found.
struct Escort {
    /// The troopers that offered their dialog at the portal (`EnableDialog` marked them).
    talkable: Vec<u32>,
    /// The tick quest 17 became solved and where the answered trooper stood then.
    solved_at: (u64, Cell),
    /// The tick the answer was taken.
    answered_at: u64,
}

/// The chain, from Celen's dialog to the open gate. `pick` chooses which talkable trooper the
/// player answers (`None`: the first). No escort flag is set by hand: the quest is staged only up
/// to what Celen's dialog needs (quest 14 active, the Snarf quest's player flag), and the player's
/// part is played through the world's talk order and the dialog messages the app sends.
fn begin_escort(run: &mut Run) {
    run.run(200);
    // The progress before the escort: the Snarf quest is done and its dagger is with Celen.
    run.api
        .eval(
            r#"m = GdsMain:CreateStateMachine("_NPC_1", 1, 1, 0, 0)
        a = m:CreateState("a"); b = m:CreateState("b"); t = a:CreateTransition("t", b)
        t:AddAction(QuestBegin{QuestId = 14, SubQuestActivate = TRUE})
        t:AddAction(SetPlayerFlagTrue{Name = "Q65HasDaggerAndQuest"})"#,
        )
        .unwrap();
    run.run(60);

    // Celen's dialog: the dagger answer (12), then the forced walk 13 -> 14 -> 15 starts the
    // escort (`n1392.lua`).
    let celen = run.world.find_npc(CELEN).unwrap();
    let at = run.world.figure(celen).unwrap().cell;
    run.avatar_near(at);
    assert!(run.click_talk(CELEN), "the avatar reached Celen");
    run.talk(CELEN, &|t| {
        t.answers.iter().find(|a| a.id == 12).map(|a| a.id)
    });
    assert_eq!(run.quest(16), ACTIVE, "Celen's dialog began quest 16");
    assert_eq!(run.api.global_flag("gfPortalTroopsSpawning"), Some(1));
}

fn clear_route(run: &mut Run) {
    // The player fights along the escort route: everything there that is not an NPC with a
    // dialog (and not one of the troopers) is struck down, the portal goblins included.
    let foes: Vec<u16> = run
        .world
        .figures()
        .filter(|(i, f)| {
            let near = ROUTE
                .iter()
                .any(|(x, y)| f.cell.x.abs_diff(*x) <= 9 && f.cell.y.abs_diff(*y) <= 9);
            near && !f.is_free()
                && *i != run.avatar
                && !f.has_flag(figure_flags::HAS_DIALOG)
                && !TROOPERS.contains(&f.npc_id)
        })
        .map(|(i, _)| i)
        .collect();
    for g in foes {
        run.world.deal_damage(run.avatar, g, 30_000);
    }
    for n in GOBLINS {
        if let Some(g) = run.world.find_npc(n) {
            run.world.deal_damage(run.avatar, g, 30_000);
        }
    }
}

fn march_to_arrival(run: &mut Run, gate: Cell) {
    // The march, the avatar by the portal keep: the troopers spawn, walk the control points and
    // stand on their guard cells; the first on its cell solves 16 and activates 17.
    run.avatar_near(Cell::new(69, 202));
    let mut waited = 0;
    while run.quest(16) != SOLVED && waited < 6000 {
        run.run(50);
        waited += 50;
    }
    run.run(60);
    run.dump("arrived");
    assert_eq!(run.quest(16), SOLVED, "the troops arrived: quest 16 solved");
    assert_eq!(
        run.quest(17),
        ACTIVE,
        "quest 16 activated 17 (ActivateNextQuest)"
    );
    assert_eq!(run.api.global_flag("gfQ17TroopsAtPortal"), Some(1));
    assert_eq!(
        run.world.map_objects.at(gate).map(|o| o.kind),
        Some(2013),
        "the Eloni gate is still shut"
    );
}

fn escort(pick: Option<u32>) -> Option<Escort> {
    let mut run = Run::start()?;
    let gate = Cell::new(66, 203);
    begin_escort(&mut run);
    clear_route(&mut run);
    march_to_arrival(&mut run, gate);
    finish_escort(run, pick, gate)
}

/// From the arrival: the talkable troopers, the player's answer, the walk to the gate.
fn finish_escort(mut run: Run, pick: Option<u32>, gate: Cell) -> Option<Escort> {
    // Who can be clicked: the troopers `EnableDialog` marked.
    let talkable: Vec<u32> = TROOPERS
        .iter()
        .copied()
        .filter(|n| {
            run.world
                .find_npc(*n)
                .and_then(|i| run.world.figure(i))
                .is_some_and(|f| {
                    f.has_flag(figure_flags::HAS_DIALOG) && !f.has_flag(figure_flags::DEAD)
                })
        })
        .collect();
    assert!(
        !talkable.is_empty(),
        "a trooper at the portal offers its dialog"
    );
    let trooper = match pick {
        Some(n) if talkable.contains(&n) => n,
        Some(_) => {
            return Some(Escort {
                talkable,
                solved_at: (0, gate),
                answered_at: 0,
            })
        }
        None => talkable[0],
    };

    // The player clicks the trooper and takes its answer (answer 1 of `n1608.lua` and its
    // siblings): it sets `IchSollDasPortalAufmachen` and the trooper walks to the gate.
    assert!(run.click_talk(trooper), "the avatar reached the trooper");
    let shown = run.talk(trooper, &|t| t.answers.first().map(|a| a.id));
    assert_eq!(
        shown.first().map(String::as_str),
        Some("leonidarTrooper001"),
        "the trooper greets with its 'we made it' line: {shown:?}"
    );
    let answered_at = run.world.tick;
    let mut solved_at = None;
    for _ in 0..800 {
        run.step();
        if run.quest(17) == SOLVED {
            let cell = run
                .world
                .find_npc(trooper)
                .and_then(|i| run.world.figure(i))
                .map(|f| f.cell);
            solved_at = Some((run.world.tick, cell.unwrap_or(gate)));
            break;
        }
    }
    run.run(300);
    run.dump("solved");
    let solved_at = solved_at.expect("quest 17 was solved after the answer");
    assert_eq!(run.quest(262), ACTIVE, "quest 262 begun");
    assert_ne!(
        run.world.map_objects.at(gate).map(|o| o.kind),
        Some(2013),
        "the Eloni gate opened"
    );
    Some(Escort {
        talkable,
        solved_at,
        answered_at,
    })
}

#[test]
fn the_escort_chain_opens_the_eloni_gate_through_the_dialogs() {
    let Some(first) = big_stack(|| escort(None)) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    // Every trooper that offers a dialog carries the same answer: each opens the gate.
    let mut done = vec![first.talkable[0]];
    for n in first.talkable.clone() {
        if done.contains(&n) {
            continue;
        }
        let e = big_stack(move || escort(Some(n))).expect("corpus present");
        assert_ne!(
            e.solved_at.0, 0,
            "trooper {n} was talkable and its answer ran"
        );
        done.push(n);
    }
    assert!(
        done.len() >= 2,
        "more than one trooper offers the dialog: {done:?}"
    );
    // The arrival path decided it, not the 8-second fallback of `n0.lua`: the answered trooper
    // stood on the gate cell (66,203) the tick quest 17 was solved (`n1608.lua`).
    let (tick, cell) = first.solved_at;
    assert_eq!(cell, Cell::new(66, 203), "the trooper arrived at the gate");
    assert!(tick > first.answered_at);
}

/// QUEST-001, the retry path: the whole escort dies on the march. The engine cannot reset quest 16
/// (`QuestChangeState` takes only states 1..3, 0x0062C5E0, so `n0.lua:221`'s `StateUnknown` does
/// nothing and quest 16 stays active), which leaves two ways on, both tested here:
/// * Celen's "the men are dead" (answer 18) hangs on `Q16AttemptFailed`, which the toggle of
///   `n0.lua:241` sets and clears in turn (its on-condition, quest 15 active, and its
///   off-condition, quest 16 active, both hold): the player talks until it is offered. The test
///   records how often it was; it does not require it.
/// * The designed fallback `n0.lua:169`: five troopers dead, the portal goblins dead and the
///   avatar within 6 of (68,202) solve 15/16/17, begin 262 and set the flag: the gate opens.
fn retry_escort() -> Option<()> {
    let mut run = Run::start()?;
    let gate = Cell::new(66, 203);
    begin_escort(&mut run);
    // The march begins once all five stand at the muster point (`PortalTroopsWalking`); they set
    // off, and on the way - away from the muster, where a corpse would restart the toggle - they
    // fall (the player did not escort them).
    let mut waited = 0;
    while run.api.global_flag("gfPortalTroopsWalking") != Some(1) && waited < 3000 {
        run.run(25);
        waited += 25;
    }
    run.run(450);
    for n in TROOPERS {
        let slot = run.world.find_npc(n).expect("the trooper spawned");
        assert!(
            run.world.figure(slot).unwrap().cell.x < 118,
            "trooper {n} is on its way"
        );
        run.world.deal_damage(run.avatar, slot, 30_000);
        run.run(15);
    }
    run.run(200);
    eprintln!(
        "RETRY dead counter {:?}",
        run.api.global_flag("gcNumTroopsDead")
    );
    // The retry's `QuestBegin{15}` writes Unknown to the other steps of quest 15 (SCRIPT-01-76).
    assert_ne!(run.quest(16), ACTIVE, "quest 16 left Active with the retry");

    // `Q16AttemptFailed` belongs to the toggle of `n0.lua` 241-259: its on-side (quest 15 active,
    // 262 unknown) and its off-side (quest 16 active, 262 unknown) hold together, because
    // `QuestChangeState{16, StateUnknown}` is a no-op in the engine (0x0062C5E0 takes states 1..3),
    // so the flag is up only until the off-guard's polled answer is refreshed (SCRIPT-01-63).
    let mut up = Vec::new();
    for _ in 0..140 {
        run.run(1);
        if player_flag(&run, "Q16AttemptFailed") == Some(1) {
            up.push(run.world.tick);
        }
    }
    // Recorded, not required: the retry event takes the machine over once the five are dead, so
    // the toggle behind it is not tested again and the flag stays in the phase it had when the
    // fifth fell (up or down by the tick of the last death; `the_failed_escort_is_retried_end_to_
    // end` pins the up case, this test the portal fallback that works in both).
    eprintln!("RETRY flag Q16AttemptFailed up at ticks {up:?}");

    // Celen: how often is "the men are dead" offered?
    let celen = run.world.find_npc(CELEN).unwrap();
    let at = run.world.figure(celen).unwrap().cell;
    let mut offered_in = Vec::new();
    for _ in 0..10 {
        run.avatar_near(at);
        assert!(run.click_talk(CELEN), "the avatar reached Celen");
        let offered = std::cell::RefCell::new(Vec::new());
        run.talk(CELEN, &|t| {
            offered.borrow_mut().extend(t.answers.iter().map(|a| a.id));
            None
        });
        offered_in.push(offered.into_inner().contains(&18));
        run.run(7);
    }
    eprintln!("answer 18 offered per try: {offered_in:?}");

    // The fallback: the player clears the portal and stands there.
    clear_route(&mut run);
    run.avatar_near(Cell::new(68, 202));
    let mut waited = 0;
    while run.quest(17) != SOLVED && waited < 1200 {
        run.run(20);
        waited += 20;
    }
    assert_eq!(run.quest(17), SOLVED, "n0.lua:169 solved 17");
    assert_eq!(run.quest(262), ACTIVE, "n0.lua:169 begun 262");
    run.run(400);
    assert_ne!(
        run.world.map_objects.at(gate).map(|o| o.kind),
        Some(2013),
        "the Eloni gate opened"
    );
    Some(())
}

/// L3-3 / QUEST-001, the retry: after all five troopers fall on the march, the shipped toggle of
/// `n0.lua` 241-259 raises `Q16AttemptFailed` and Celen offers "The men are dead!" (answer 18,
/// `n1392.lua` 116-129). No flag is set by hand: the deaths, the toggle and the dialog are the
/// shipped ones.
///
/// The rest of the chain is asserted too: answers 18 -> 19 -> 20 (forced continuations, so their
/// lines `celenFell012`/`celenFell013` are the proof), the flag cleared, the second group of
/// `n1608.lua` 21-37 standing again, and its march solving quest 16 and activating 17.
fn retry_end_to_end(delay: u64) -> Option<bool> {
    let mut run = Run::start()?;
    begin_escort(&mut run);
    let mut waited = 0;
    while run.api.global_flag("gfPortalTroopsWalking") != Some(1) && waited < 3000 {
        run.run(25);
        waited += 25;
    }
    run.run(450);
    // The five fall on the march, one after the other (the player did not escort them). GDS-L, the
    // original played by the owner, shows what follows (SCRIPT-01-76): the retry event (`n0.lua`
    // 221) fires twice (t+0 and t+26 of the first), quest 16 leaves Active, the toggle's on-side
    // (`n0.lua` 241) raises `Q16AttemptFailed` 60 ticks after the second fire, and nothing lowers
    // it again - its off-side needs quest 16 active - until Celen's answer 20 begins quest 16.
    let died_at = run.world.tick;
    for n in TROOPERS {
        let slot = run.world.find_npc(n).expect("the trooper spawned");
        run.world.deal_damage(run.avatar, slot, 30_000);
        run.run(15);
    }
    let mut last = (
        player_flag(&run, "Q16AttemptFailed"),
        run.quest(15),
        run.quest(16),
    );
    let mut changes = vec![(run.world.tick, last)];
    let mut up = None;
    for _ in 0..700 {
        run.run(1);
        let now = (
            player_flag(&run, "Q16AttemptFailed"),
            run.quest(15),
            run.quest(16),
        );
        if now != last {
            changes.push((run.world.tick, now));
            last = now;
        }
        if now.0 == Some(1) && up.is_none() {
            up = Some(run.world.tick);
        }
    }
    let retries: Vec<u64> = run
        .api
        .fired()
        .iter()
        .filter(|f| f.npc == 0 && f.tick > died_at && f.transition.contains("GlobalEvent"))
        .map(|f| f.tick)
        .collect();
    eprintln!(
        "RETRY died_at {died_at}; (flag, q15, q16) changes {changes:?}; global fires {retries:?}"
    );
    let up = up.expect("the shipped toggle set Q16AttemptFailed after the five fell");
    assert_ne!(
        run.quest(16),
        ACTIVE,
        "the retry took quest 16 out of Active"
    );
    assert_eq!(run.quest(15), ACTIVE, "quest 15 re-begun");
    assert_eq!(
        player_flag(&run, "Q16AttemptFailed"),
        Some(1),
        "the flag stays up (t{up}) once the toggle raised it"
    );
    run.run(delay);
    let celen = run.world.find_npc(CELEN).unwrap();
    let at = run.world.figure(celen).unwrap().cell;
    run.avatar_near(at);
    assert!(run.click_talk(CELEN), "the avatar reached Celen");
    let seen = std::cell::RefCell::new(Vec::new());
    let shown = run.talk(CELEN, &|t| {
        seen.borrow_mut().extend(t.answers.iter().map(|a| a.id));
        [18, 19, 20, 3]
            .into_iter()
            .find(|id| t.answers.iter().any(|a| a.id == *id))
    });
    let offered = seen.into_inner();
    eprintln!("retry: flag up at t{up}, answers offered {offered:?}");
    assert!(
        offered.contains(&18),
        "Celen offers \"The men are dead!\" while Q16AttemptFailed is up: {offered:?}"
    );

    // The chain behind it (`n1392.lua` 437-475): 18 -> 19 -> 20 are forced continuations, so the
    // menu only ever shows 18 and the final 3 - the lines are what proves them.
    assert!(
        shown.iter().any(|t| t == "celenFell012") && shown.iter().any(|t| t == "celenFell013"),
        "answers 18 -> 19 -> 20 ran: {shown:?}"
    );
    assert_eq!(
        player_flag(&run, "Q16AttemptFailed"),
        Some(0),
        "answer 20 cleared the flag"
    );

    // The second group: the troopers' respawn (`n1608.lua` 21-37) needs quest 16 active and
    // `PortalTroopsSpawning`, both set by answer 20.
    let alive = |run: &Run, n: u32| {
        run.world
            .find_npc(n)
            .and_then(|i| run.world.figure(i))
            .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
    };
    // Answer 20 begins quest 16 again, and the retry event (`n0.lua` 221) is still true while the
    // five lie dead: its own poll of quest 16 races the troopers' respawn polls (interval 20,
    // `n1608.lua` 21-37). In the original the respawn won (GDS-L: the five are back within 14
    // ticks of answer 20 and the retry never fires again). Which poll is due first depends on
    // the phases of the two, so the caller tries several moments of the talk (`delay`).
    run.run(300);
    if !TROOPERS.iter().all(|n| alive(&run, *n)) {
        return Some(false);
    } // And it marches the way the first one did, to the portal keep.
    clear_route(&mut run);
    let mut waited = 0;
    while run.quest(16) != SOLVED && waited < 8000 {
        run.run(50);
        waited += 50;
    }
    run.run(60);
    eprintln!(
        "retry: delay {delay}: after the second march q15 {} q16 {} q17 {}",
        run.quest(15),
        run.quest(16),
        run.quest(17)
    );
    assert_eq!(run.quest(16), SOLVED, "the second march arrived");
    assert_eq!(run.quest(17), ACTIVE, "quest 17 follows the arrival");
    eprintln!("retry: second march solved quest 16 {waited} ticks after the second group stood");
    Some(true)
}

#[test]
fn the_failed_escort_is_retried_end_to_end() {
    // Several moments of the talk, one run each. The retry is the shipped race of two polls, so a
    // run can lose it (the retry puts quest 16 out of Active again before the respawn sees it);
    // at least one moment wins it and plays the whole second march.
    let mut won = Vec::new();
    for delay in [0u64, 10, 20, 30, 40, 50, 60] {
        match big_stack(move || retry_end_to_end(delay)) {
            None => {
                eprintln!("skipped: install or corpus map not found");
                return;
            }
            Some(true) => won.push(delay),
            Some(false) => {}
        }
    }
    eprintln!("retry: the second group stood for the talk delays {won:?}");
    assert!(!won.is_empty(), "no moment of the talk wins the race");
}

/// SIM-22 (QUEST-01-8 stall 2): the five troopers fall **in one tick** - a single area spell, or a
/// fight that takes two at once. Every one of the five must reach the counter, or `n0.lua:169`'s
/// fallback (`IsGlobalCounter{NumTroopsDead, IsGreaterOrEqual, 5}`) can never hold and the chain
/// stalls for a real player. The shipped death path counts them: each trooper's `DeathActions`
/// (`IncreaseGlobalCounter{Name = "NumTroopsDead"}` on `n1xxx.lua`'s `Respawn`) is on the
/// `Respawn - Die - DYING - DEAD` transition that its own machine reaches from the death event
/// (`CGdsFigureDeadEvent`, `GdsRespawnSystem.lua:398-431`).
///
/// The moment matters: a trooper whose machine fires one of its `DailyJobSequence` transitions in
/// the same pump as the death used to lose the death event (the latch was set in the state the
/// machine left). At +300 after the march starts, 1608 fires `Arrived - 004 - 005` in the death
/// pump; before the fix the counter read 4 of 5 (see `PumpState::deaths_this_pump` and
/// `pump::fire`). Four moments of the march are played, every one must count all five.
#[test]
fn all_five_troopers_falling_in_one_tick_are_all_counted() {
    big_stack(|| {
        for delay in [0u64, 150, 300, 600] {
            let Some(mut run) = Run::start() else {
                eprintln!("skipped: install or corpus map not found");
                return;
            };
            begin_escort(&mut run);
            let mut waited = 0;
            while run.api.global_flag("gfPortalTroopsWalking") != Some(1) && waited < 3000 {
                run.run(25);
                waited += 25;
            }
            run.run(delay);
            // The five fall together, before a single pump runs between them.
            for n in TROOPERS {
                let slot = run.world.find_npc(n).expect("the trooper is alive");
                assert!(
                    run.world
                        .figure(slot)
                        .is_some_and(|f| !f.has_flag(figure_flags::DEAD)),
                    "trooper {n} is alive before the blow"
                );
                run.world.deal_damage(run.avatar, slot, 30_000);
            }
            run.run(200);
            eprintln!(
                "ONE-TICK dead counter at +{delay}: {:?}",
                run.api.global_flag("gcNumTroopsDead")
            );
            assert_eq!(
                run.api.global_flag("gcNumTroopsDead"),
                Some(5),
                "every trooper that fell in the one pump was counted (march +{delay})"
            );
        }
    });
}

#[test]
fn a_dead_escort_still_opens_the_gate_through_the_portal_fallback() {
    let done = big_stack(retry_escort);
    if done.is_none() {
        eprintln!("skipped: install or corpus map not found");
    }
}

/// The avatar stays at Celen the whole march (a player who sends the troopers ahead). Nothing in
/// the chain reads the avatar before the dialog: quest 16 is solved all the same.
#[test]
fn the_arrival_does_not_need_the_avatar_near() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            return;
        };
        begin_escort(&mut run);
        clear_route(&mut run);
        let mut waited = 0;
        while run.quest(16) != SOLVED && waited < 6000 {
            run.run(50);
            waited += 50;
        }
        assert_eq!(run.quest(16), SOLVED, "the troopers arrived on their own");
    });
}

/// Before the march ends no trooper offers a dialog (`RemoveDialog` at the spawn, `EnableDialog` only
/// at the guard cell), so a player cannot start the answer too early.
#[test]
fn no_trooper_offers_a_dialog_during_the_march() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            return;
        };
        begin_escort(&mut run);
        clear_route(&mut run);
        let mut seen = 0;
        for _ in 0..40 {
            run.run(25);
            if run.quest(16) == SOLVED {
                break;
            }
            seen += TROOPERS
                .iter()
                .filter(|n| {
                    run.world
                        .find_npc(**n)
                        .and_then(|i| run.world.figure(i))
                        .is_some_and(|f| f.has_flag(figure_flags::HAS_DIALOG))
                })
                .count();
        }
        assert_eq!(seen, 0, "no trooper was clickable before the arrival");
    });
}

/// A save in the middle of the march: the script state is exported, a fresh host imports it, and
/// the chain finishes (the world and the troopers' walk jobs are the same object here; the
/// script side is what is tested).
#[test]
fn a_script_save_in_the_middle_of_the_march_keeps_the_chain() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            return;
        };
        let gate = Cell::new(66, 203);
        begin_escort(&mut run);
        clear_route(&mut run);
        run.run(600);
        assert_ne!(run.quest(16), SOLVED, "still marching");
        let chunks = run.api.export_chunks().expect("the script chunks export");
        let install = common::install_root().unwrap();
        let mut fresh = ScriptApi::new(&install, 1).expect("script host");
        fresh.import_chunks(&chunks).expect("the chunks import");
        run.api = fresh;
        march_to_arrival(&mut run, gate);
        let e = finish_escort(run, None, gate).expect("the chain finishes after the load");
        assert_ne!(e.solved_at.0, 0);
    });
}

/// G2-6/G2-7 (= L6): the march does not walk back to an earlier waypoint after a fight.
///
/// The troopers' walk is `GdsDailyJobSequence.lua`: the script issues a `Goto` (its `GotoNormal`,
/// a plain walk) to each control point and re-issues it from the "Remind" self-transition when
/// the figure is idle again after a fight. The engine's script goto runs the order cancel
/// (`DoCmdScriptGoto` 0x006FD07C -> 0x006FA3CE), which empties the figure's base point
/// (0x006B67C0 with the zero cell), so a fight called off on the way stands the figure down where
/// it is; only the first fight after a goto marks a base point (0x006FA35B) and the walk home is
/// then to that fight's own cell. Our host emptied the base point only for a continuous goto
/// (mode 2, SCRIPT-01-B1), so a waypoint walker kept the cell of its first fight and every later
/// fight walked it back there - 32 cells and 20..47 s in the playtest, on the way to the portal.
///
/// The goblins of the road (the respawn camps at (88,148)/(83,174)/(70,201)) are left alive, so
/// the troopers fight on the way with no flag set by hand. What is measured, with the arc length
/// along the route (`ROUTE`) as the march's progress: the furthest backward step from the best
/// progress reached so far, and the same for the target of a walk home (job 6) during the march.
#[test]
fn the_march_walks_on_forward_after_every_fight() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            return;
        };
        begin_escort(&mut run);
        // The player waits by the portal keep (the arrival test's own place). He is not part of
        // what is measured here; since AUTO-DEF (COMBAT-01-37) the idle avatar answers a goblin
        // inside its own blow's reach there, which shifts this run's rolls on the shared random
        // stream but not the rule under test (the troopers' walk home).
        //
        // The troopers are healed every tick, as the avatar is: whether five soldiers without the
        // player's help outlive the goblins at the portal is the fight's luck, not the march's rule.
        // Over 120 seeds they all fell in 18 marches before FIG-JOB-59 and in 39 with it (a pack
        // finishes off its wounded: 0x0075B7CE's wound factor, scored again at each blow's end).
        run.avatar_near(Cell::new(69, 202));
        // Arc length of the march's polyline up to the point nearest to `at`.
        let progress = |at: Cell| -> f64 {
            let (mut best, mut best_d) = (0.0f64, f64::MAX);
            let mut walked = 0.0f64;
            for pair in ROUTE.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let (ax, ay) = (f64::from(a.0), f64::from(a.1));
                let (bx, by) = (f64::from(b.0), f64::from(b.1));
                let (px, py) = (f64::from(at.x), f64::from(at.y));
                let (dx, dy) = (bx - ax, by - ay);
                let len = dx.hypot(dy);
                let t = (((px - ax) * dx + (py - ay) * dy) / (len * len)).clamp(0.0, 1.0);
                let (qx, qy) = (ax + dx * t, ay + dy * t);
                let d = (px - qx).hypot(py - qy);
                if d < best_d {
                    best_d = d;
                    best = walked + len * t;
                }
                walked += len;
            }
            best
        };
        let mut best = [0.0f64; 5];
        let mut worst_drop = [(0.0f64, 0u64); 5];
        let mut worst_home = [(0.0f64, 0u64); 5];
        let mut fought = false;
        let mut base_kept = None;
        let mut solved_at = None;
        for _ in 0..1500 {
            for _ in 0..10 {
                run.heal_troopers();
                run.step();
            }
            for (k, n) in TROOPERS.iter().enumerate() {
                let Some(f) = run.world.find_npc(*n).and_then(|i| run.world.figure(i)) else {
                    continue;
                };
                let p = progress(f.cell);
                best[k] = best[k].max(p);
                let drop = best[k] - p;
                if drop > worst_drop[k].0 {
                    worst_drop[k] = (drop, run.world.tick);
                }
                if f.job.id.0 == 6 {
                    // The walk home: its target must not be an earlier part of the route. The
                    // job walks to the record's own walk cell (the give-up 0x006F471A writes it
                    // beside the job). The base point the cell is measured from is *not* the
                    // walk's target: a script goto's order cancel empties it in place
                    // (0x006FA3CE, SCRIPT-01-B3) while job 6 still carries its walk cell, so the
                    // cleared zero would read as the route's start. Compare it only while it
                    // survives - a kept (earlier fight's) base point is caught here too.
                    let home = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
                    let back = best[k] - progress(home);
                    if back > worst_home[k].0 {
                        worst_home[k] = (back, run.world.tick);
                    }
                    let base = f.destination;
                    if base != Cell::default() {
                        let back = best[k] - progress(base);
                        if back > worst_home[k].0 {
                            worst_home[k] = (back, run.world.tick);
                        }
                    }
                }
                if matches!(f.job.id.0, 39 | 40 | 105 | 111 | 124) {
                    fought = true;
                }
                // A script goto's cancel emptied the base point: no post to walk back to.
                if f.job.id == sf_game::JobId::GOTO
                    && f.job.flags & sf_game::job::job_flags::SCRIPT_GOTO != 0
                    && f.destination != Cell::default()
                {
                    base_kept.get_or_insert((*n, f.cell, f.destination, run.world.tick));
                }
            }
            if run.quest(16) == SOLVED {
                solved_at = Some(run.world.tick);
                break;
            }
        }
        eprintln!(
            "MARCH solved at {solved_at:?}; furthest progress {:?}; worst backward step {:?}; \
             worst walk-home {:?}; a script goto kept a base point: {base_kept:?}",
            best.map(|b| b.round()),
            worst_drop.map(|d| d.0),
            worst_home.map(|d| d.0)
        );
        assert!(fought, "the troopers met the goblins of the road");
        assert!(
            solved_at.is_some(),
            "the march reached the portal keep (quest 16 solved)"
        );
        assert_eq!(
            base_kept, None,
            "a script goto left the figure's base point in place (the order cancel empties it)"
        );
        for (k, n) in TROOPERS.iter().enumerate() {
            // A trooper that chased a goblin (job 39) and then stands down walks back to the cell of
            // its fight chain's first blow: the hate arms reach 35 cells from the base point
            // (0x0075B500 with 0x23), so 35 is the engine's bound on that walk. The stale-post
            // defect (a base point kept across the script's gotos, SCRIPT-01-B3) is caught by the
            // base_kept assertion above, not by this distance.
            assert!(
                worst_drop[k].0 <= 35.0,
                "trooper {n} walked {:.1} cells back from its furthest point at tick {}",
                worst_drop[k].0,
                worst_drop[k].1
            );
            assert!(
                worst_home[k].0 <= 35.0,
                "trooper {n} was sent home {:.1} cells back from its furthest point at tick {} \
                 (the cell of an earlier fight, not of this one)",
                worst_home[k].0,
                worst_home[k].1
            );
        }
    });
}

/// The player's figures stand on the troopers' guard cells (the portal keep is where the player
/// waits): a trooper whose cell is held by a figure that stays put cannot stand on it, and
/// `FigureInRange{Range = 0}` never holds. Reported, not asserted as a rule: the outcome is printed
/// and the test pins what the host does today.
#[test]
fn guard_cells_held_by_other_figures() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            return;
        };
        begin_escort(&mut run);
        clear_route(&mut run);
        for (_n, (x, y)) in [
            (1406u32, (70u16, 200u16)),
            (1608, (68, 200)),
            (1610, (66, 200)),
            (1609, (70, 202)),
            (1611, (70, 204)),
        ] {
            let slot = run.world.free_slot().unwrap();
            run.world.insert(
                slot,
                sf_game::Figure {
                    owner: 1,
                    cell: Cell::new(x, y),
                    destination: Cell::new(x, y),
                    ..sf_game::Figure::default()
                },
            );
            run.world.start_idle(slot);
        }
        let mut waited = 0;
        while run.quest(16) != SOLVED && waited < 3000 {
            run.run(50);
            waited += 50;
        }
        eprintln!("GUARD quest 16 after {waited}: {}", run.quest(16));
    });
}
