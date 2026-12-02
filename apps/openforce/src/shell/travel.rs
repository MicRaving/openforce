// SPDX-License-Identifier: GPL-3.0-or-later
//! The map change (CAMPAIGN-01-18): a portal's arrival names a platform through
//! `GameData.cff` tables 2053/2052, and a bind point names its platform directly
//! (CAMPAIGN-01-14); the player's state leaves the running world, the map being left is dumped,
//! and the loading screen builds the next map.
//!
//! What travels is the player database ([`sf_game::PlayerCarry`]): the avatar figure, the player's
//! summoned heroes and companions, and its account. The map's own dynamic state stays with the map
//! as a platform dump ([`sf_gamesave::platform::PlatformDump`], CAMPAIGN-01-08): figures,
//! buildings, RTS state, script machines, fog, loot and the clock. On a revisit the dump is
//! overlaid on the fresh `.map` (CAMPAIGN-01-09); the avatar comes from the player carry at the
//! arrival cell, not from the dump (CAMPAIGN-01-12).

use super::*;
use sf_gamesave::platform::{self, Capture, PlatformDump};

/// The cloaked map change (CAMPAIGN-01-20 draft, review): the pan in to the portal, the veil's
/// freeze over the close-up, and the pull back out on the new map. One leg at a time:
///
/// ```text
/// portal arrival ---- Pan (the flight on the game, the world holds) ----- Freeze (Loading)
///                                                                            |
/// the built map installs ---- Morph (the new map, the veil lifts) ------------+
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloakLeg {
    /// The pan in to the portal: the flight is on the old map's game, the world stands still
    /// (CAMPAIGN-01-18 item 7 starts at the portal, at the walk's end).
    Pan,
    /// The freeze: the last pan frame, the veil held over it while the load builds the map.
    Freeze,
    /// The pull back out on the new map, from the arrival portal's framing.
    Morph,
}

/// The cloaked map change's phases in seconds of camera time (the fixed clock's one tick and
/// a real window's frame time are the same flight clock; the review plays live).
pub(super) const PAN_SECONDS: f64 = 2.4;
/// The veil lifts over the pan's last 0.8 s: the world fades into the dark as the camera
/// arrives (the never-a-cut fade-in of the freeze is inside the pan).
pub(super) const PAN_VEIL_SECONDS: f64 = 0.8;
/// The pull back out: flight seconds, and the veil's unload across its first 1.2 s.
pub(super) const MORPH_SECONDS: f64 = 2.4;
pub(super) const MORPH_VEIL_SECONDS: f64 = 1.2;
/// The deep veil's held beat, in the freeze's own frames: even when the overlapped build
/// finished during the pan, the freeze keeps the screen dark this long before the pull back
/// out starts, so the change from map to map reads as one fade and never as a flicker
/// (CAMPAIGN-01-20's loading ask: the build runs behind the flight, the freeze is its tail).
pub(super) const FREEZE_BEAT_FRAMES: u32 = 8;
/// The close-up framing (game space): the camera sits this far before the portal, on its
/// facing normal, at a look-down height, and aims at the portal object's upper part. Both
/// flights run on this axis — the pan dollies in along it and the pull back out starts on
/// it — so the freeze and the pull back out hand over on the same front view (CAMPAIGN-01-20
/// review); the side is the one the viewer's approach point names.
const PORTAL_EYE_DISTANCE: f64 = 9.0;
/// How far out on the normal the front view's dolly begins: the flight's last stretch walks
/// this far along the axis, so the camera swings onto the normal and arrives head-on.
const PORTAL_AXIS_APPROACH: f64 = 6.0;
const PORTAL_EYE_HEIGHT: f64 = 2.0;
const PORTAL_AIM_HEIGHT: f64 = 3.0;

/// The portal's facing normal in game space, turned to the side `approach` names (a point
/// naming the viewer's side: the departure's player camera, the arrival's avatar cell). The
/// record's angle turns the model counter-clockwise in game x/y (`sf_render`
/// `object_transform`); the walk through the arch runs along its depth axis, so the front
/// view sits on `(-sin a, cos a)` — the chain maps walk it: Greyfell's portal 1117 (0°) is
/// crossed north-south, Eloni's 1140 (90°) west-east, Liannon's 1048 (95°) east-west. An
/// approach straight above (on the axis) keeps the normal's own side.
fn portal_front_normal(ground: [f64; 3], angle: u16, approach: [f64; 2]) -> [f64; 2] {
    let (s, c) = f64::from(angle).to_radians().sin_cos();
    let n = [-s, c];
    let side = if (approach[0] - ground[0]) * n[0] + (approach[1] - ground[1]) * n[1] < 0.0 {
        -1.0
    } else {
        1.0
    };
    [n[0] * side, n[1] * side]
}

/// The portal's front close-up from its record (`angle`) and the viewer's approach side:
/// `(eye, aim)`. The eye sits on the facing normal at the close-up distance, so the arch
/// fills the frame head-on and centred; the near side (the approach's) keeps the camera off
/// whatever the arch's far side grows there.
pub(super) fn portal_frame(
    ground: [f64; 3],
    angle: u16,
    approach: [f64; 2],
) -> ([f64; 3], [f64; 3]) {
    let n = portal_front_normal(ground, angle, approach);
    (
        [
            ground[0] + n[0] * PORTAL_EYE_DISTANCE,
            ground[1] + n[1] * PORTAL_EYE_DISTANCE,
            ground[2] + PORTAL_EYE_HEIGHT,
        ],
        [ground[0], ground[1], ground[2] + PORTAL_AIM_HEIGHT],
    )
}

/// Where the front view's dolly begins: the point on the facing normal one
/// [`PORTAL_AXIS_APPROACH`] farther out than the close-up, at the eye's height. A flight's
/// last points are the axis entry and the close-up, so the settled tangent — the direction
/// the camera moves as it arrives — is the normal itself.
fn portal_axis_entry(ground: [f64; 3], angle: u16, approach: [f64; 2]) -> [f64; 3] {
    let n = portal_front_normal(ground, angle, approach);
    let out = PORTAL_EYE_DISTANCE + PORTAL_AXIS_APPROACH;
    [
        ground[0] + n[0] * out,
        ground[1] + n[1] * out,
        ground[2] + PORTAL_EYE_HEIGHT,
    ]
}

/// A number for a camera file: the engine's files spell 0.4 decimals.
fn num(v: f64) -> String {
    format!("{v:.4}")
}

/// One spline point with its position and the look it holds, written as the engine's helpers
/// do (the binding stores the fifth argument as a Lua string, `sf_script::motion_spline`).
fn spline_point(pos: [f64; 3], target: [f64; 3], blend: f64) -> String {
    format!(
        "Camera:MotionSpline_AddSplinePoint( {} , {} , {} , 1 , [[Camera:ScriptSplineLookAtPosition({},{},{});Camera:ScriptSplineLookAtApproachingModifier({})]] )\n",
        num(pos[0]),
        num(pos[1]),
        num(pos[2]),
        num(target[0]),
        num(target[1]),
        num(target[2]),
        num(blend.clamp(0.0, 1.0))
    )
}

/// A spline of `(eye, look target, blend)` points; a blend of 1 means "the first frame after
/// this point looks at the target at once".
fn flight_spline(points: &[([f64; 3], [f64; 3], f64)]) -> String {
    let mut text = String::from("Camera:MotionSpline_Reset()\n");
    for (eye, target, blend) in points {
        text.push_str(&spline_point(*eye, *target, *blend));
    }
    text.push_str("Camera:MotionSpline_SetCorrection( 0.000000 )\n");
    text
}

/// The camera program that plays one spline over its whole window.
fn flight_program(path: &str, seconds: f64) -> String {
    format!(
        "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,{s},1,\"{path}\")\nCamera:ScriptStart()",
        s = num(seconds)
    )
}

/// The pan in to the portal (CAMPAIGN-01-20 review): program and spline file in one map for
/// [`Game::attach_cloak`]. `start` is where the pre-pan camera was: its eye, its heading, and
/// the ground point it was looking at — the avatar's ground, so the first frame keeps the view
/// the player already had. `close_eye`/`aim` are [`portal_frame`]'s front close-up and
/// `axis_entry` is [`portal_axis_entry`]'s: the look turns onto the arch early, the path
/// swings onto the facing normal, and the last stretch is a dolly in along it, so the settled
/// view is head-on and the settled tangent is the normal itself.
fn cloak_programs(
    start: ([f64; 3], [f64; 3], [f64; 3]),
    close_eye: [f64; 3],
    axis_entry: [f64; 3],
    aim: [f64; 3],
) -> std::collections::BTreeMap<String, String> {
    let (eye, _forward, look) = start;
    let arc = |t: f64| {
        [
            eye[0] + (close_eye[0] - eye[0]) * t,
            eye[1] + (close_eye[1] - eye[1]) * t,
            eye[2] + (close_eye[2] - eye[2]) * t,
        ]
    };
    let points = [
        (eye, look, 1.0),
        (arc(0.3), aim, 0.3),
        (arc(0.6), aim, 0.45),
        (axis_entry, aim, 0.45),
        (close_eye, aim, 0.45),
    ];
    std::collections::BTreeMap::from([(
        "ofcloak/cloak_pan.spline".to_string(),
        flight_spline(&points),
    )])
}

/// The pull back out on the new map (CAMPAIGN-01-20 review): from the arrival portal's front
/// close-up — the same framing the freeze held — to the exact standard view the new game
/// starts at, so the hand-back to play is seamless. The first stretch dollies back out along
/// the facing normal before the path swings away, mirroring the pan's arrival.
fn cloak_return_programs(
    close_eye: [f64; 3],
    axis_entry: [f64; 3],
    aim: [f64; 3],
    standard: ([f64; 3], [f64; 3]),
) -> std::collections::BTreeMap<String, String> {
    let (std_eye, std_forward) = standard;
    let arc = |t: f64| {
        [
            close_eye[0] + (std_eye[0] - close_eye[0]) * t,
            close_eye[1] + (std_eye[1] - close_eye[1]) * t,
            close_eye[2] + (std_eye[2] - close_eye[2]) * t,
        ]
    };
    // A look point past the eye along the standard forward gives the flight's last frame the
    // exact standard view (the direction, not a cell on the ground).
    let ahead = [
        std_eye[0] + std_forward[0] * 30.0,
        std_eye[1] + std_forward[1] * 30.0,
        std_eye[2] + std_forward[2] * 30.0,
    ];
    let points = [
        (close_eye, aim, 1.0),
        (axis_entry, aim, 0.35),
        (arc(0.35), aim, 0.18),
        (arc(0.7), ahead, 0.22),
        (std_eye, ahead, 0.25),
    ];
    std::collections::BTreeMap::from([(
        "ofcloak/cloak_out.spline".to_string(),
        flight_spline(&points),
    )])
}

/// A map change in progress: where the player goes and what they take.
#[derive(Clone, Debug)]
pub(super) struct Travel {
    /// The destination `.map` file.
    pub(super) map: PathBuf,
    /// The platform number the portal's row names (table 2053) or the bind point's entry.
    pub(super) platform: u32,
    /// The map's short name (table 2052's file) for the between-maps bar.
    pub(super) title: String,
    /// The arrival cell (table 2053's `TargetX/TargetY`, or the bind point's cell).
    pub(super) arrival: sf_game::Cell,
    pub(super) carry: sf_game::PlayerCarry,
    /// The player database's script state (variables and quest book, CAMPAIGN-01-12), put into
    /// the new platform before its scripts run.
    pub(super) script: Option<sf_gamesave::scripts::ScriptChunks>,
    /// The destination map's platform dump, when the campaign has been there before
    /// (CAMPAIGN-01-09): its figures, buildings, RTS state, scripts, fog and loot are overlaid on
    /// the freshly built map.
    pub(super) dump: Option<PlatformDump>,
    /// What the map just left could not keep (its dump failed, REVISIT-010): shown to the player
    /// when the destination installs.
    pub(super) lost: Vec<String>,
}

impl Shell {
    /// A portal arrival (event `0x1B`, CAMPAIGN-01-05): resolve the portal id through table 2053
    /// to a platform and table 2052 to the map file (CAMPAIGN-01-03), then take the player to it.
    pub(super) fn begin_travel(&mut self, change: sf_game::MapChange) -> R<()> {
        let tables = &self
            .boot
            .as_ref()
            .ok_or_else(|| err(ErrorKind::Schema, "a map change needs boot"))?
            .catalogs
            .campaign;
        let target = tables.target(change.portal_id).ok_or_else(|| {
            err(
                ErrorKind::Schema,
                format!("portal {} is not in the portal table", change.portal_id),
            )
        })?;
        self.begin_travel_to(
            target.platform,
            sf_game::Cell::new(target.x, target.y),
            format!("portal {}", change.portal_id),
        )
    }

    /// A bind point on another map (`0x1FBA`'s change-platform branch, CAMPAIGN-01-14): the
    /// destination is the entry's own platform and cell, not a portal row.
    pub(super) fn begin_travel_to(
        &mut self,
        platform: u32,
        arrival: sf_game::Cell,
        via: String,
    ) -> R<()> {
        let travel = self.prepare_travel_to(platform, arrival, via)?;
        // The frozen frame the shell already holds keeps the map visible; the old game goes so
        // the build worker starts from a clean process state.
        self.game = None;
        // The old map's save session is not the new map's: a save written there is a fresh save
        // of the new world (the player database is what travels, CAMPAIGN-01-12).
        self.session = None;
        self.travel = Some(travel);
        self.start_loading();
        Ok(())
    }

    /// Travel to a platform's map, arriving at its first start point (chunk `0x37`, J2 item 6):
    /// the dev menu's "travel there". The first start point is where a new game puts the avatar
    /// (SCRIPT-01-14) and the campaign's initial bind point (CAMPAIGN-01-04). A platform whose
    /// map the install lacks is refused, so only existing maps are offered and reached.
    pub(super) fn begin_travel_to_start(&mut self, platform: u32, via: String) -> R<()> {
        let file = self
            .boot
            .as_ref()
            .and_then(|boot| boot.catalogs.campaign.map_file(platform))
            .ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    format!("platform {platform} names no map file"),
                )
            })?
            .to_string();
        let map = self.resolve_map_file(&file)?;
        let start = sf_map::MapDocument::load(&map)
            .ok()
            .and_then(|doc| {
                doc.views
                    .start_points
                    .first()
                    .map(|p| sf_game::Cell::new(p.w0, p.w1))
            })
            .unwrap_or(sf_game::Cell::new(0, 0));
        self.begin_travel_to(platform, start, via)
    }

    /// The maps the dev menu may travel to (J2 item 5): every campaign platform whose `.map` the
    /// install has, with its readable name.
    pub(super) fn dev_map_picks(&self, tables: &sf_game::CampaignTables) -> Vec<(u32, String)> {
        let sources = MapSources::new(&self.map_roots());
        tables
            .platforms()
            .filter_map(|(platform, file)| {
                let rel = format!("map/{}.map", file.replace('\\', "/"));
                sources.contains(&rel).then(|| {
                    (
                        platform,
                        tables
                            .map_title(platform)
                            .unwrap_or_else(|| format!("Map {platform}")),
                    )
                })
            })
            .collect()
    }

    /// Everything a map change needs, taken from the running world while it still holds it: the
    /// destination's file, platform and title (tables 2053/2052), the player's carry (the avatar
    /// and its companions leave the world here — they ride in the build, CAMPAIGN-01-12), the
    /// map being left's dump, and the destination's dump when the campaign has been here before
    /// (CAMPAIGN-01-09). No shell phase changes: the caller installs the travel — the plain
    /// travel at once, the cloak's pan already, so the build runs behind the flight
    /// (CAMPAIGN-01-20's loading ask). `Err` leaves the world untouched, and the plain travel
    /// can take over.
    pub(super) fn prepare_travel_to(
        &mut self,
        platform: u32,
        arrival: sf_game::Cell,
        via: String,
    ) -> R<Travel> {
        let tables = &self
            .boot
            .as_ref()
            .ok_or_else(|| err(ErrorKind::Schema, "a map change needs boot"))?
            .catalogs
            .campaign;
        let file = tables
            .map_file(platform)
            .ok_or_else(|| {
                err(
                    ErrorKind::Schema,
                    format!("platform {platform} names no map file"),
                )
            })?
            .to_string();
        let map = self.resolve_map_file(&file)?;
        let title = tables
            .map_title(platform)
            .unwrap_or_else(|| platform::map_stem(&file).replace('_', " "));
        // Take everything the old map's dump needs out of the running game under one borrow.
        let (old_map, platform_no, script, host_scripts, fog, carry, not_kept) = {
            let Some(game) = self.game.as_deref_mut() else {
                return Err(err(ErrorKind::Schema, "no running map to leave"));
            };
            let player = game
                .hero_player()
                .ok_or_else(|| err(ErrorKind::Schema, "no player's figure to move"))?;
            let script = game.script().map(|api| api.export_player_state());
            // The avatar's slot, before the carry takes it: nothing the host keys by it goes into
            // the map's dump (SAVE-01-R10). The figures the scripts made `NotPersistant` stay out
            // of the dump too ("KillOnExit").
            let not_kept = game
                .script()
                .map(|api| api.non_persistent_figures())
                .unwrap_or_default();
            let avatar_slot: Vec<u16> = game
                .world_ref()
                .avatar()
                .into_iter()
                .chain(not_kept.iter().map(|(slot, _)| *slot))
                .collect();
            // The host's machine table and run state (0x1770 plus the pump blob); a host that
            // cannot export it leaves the dump without scripts, and the revisit reruns the map's
            // scripts from their start instead of restoring the machines.
            let host_scripts =
                game.script()
                    .and_then(|api| match api.export_chunks_leaving(&avatar_slot) {
                        Ok(chunks) => Some(chunks),
                        Err(e) => {
                            eprintln!(
                                "spellforce: note: the map's script state is not dumped: {e}"
                            );
                            None
                        }
                    });
            let fog = game.ui().and_then(|ui| ui.fog()).cloned();
            // The figures the scripts made `NotPersistant` leave the world first, and with them
            // every hate entry, job target, group, formation and spell that names them: the dump
            // never names a slot the next spawn can reuse (SAVE-01-R16).
            let dropped = platform::not_kept_slots(game.world_ref(), &not_kept);
            game.world_for_script().drop_figures(&dropped);
            let carry = game
                .world_for_script()
                .take_player_carry(player)
                .ok_or_else(|| {
                    err(
                        ErrorKind::Schema,
                        format!("player {player} has no avatar to move"),
                    )
                })?;
            let old_map = game.map_path().to_path_buf();
            let platform_no = game.world_for_script().platform;
            (
                old_map,
                platform_no,
                script,
                host_scripts,
                fog,
                carry,
                not_kept,
            )
        };
        // The map being left keeps its dynamic state: the avatar and its companions are out of the
        // world by now and stay with the player database, so they are not in the dump
        // (CAMPAIGN-01-12).
        let mut lost: Vec<String> = Vec::new();
        if let Some(line) = self.dump_map(&old_map, platform_no, host_scripts, fog, &not_kept) {
            self.note(format!("note: {line}"));
            lost.push(line);
        }
        // The global build queue of the map being left waits for the player's return (ours).
        let left_stem = platform::map_stem(&retail_map_path(&old_map));
        match self.game.as_deref().map(Game::plan_record) {
            Some(record) if !record.is_empty() => {
                self.plan_stash.insert(left_stem, record);
            }
            _ => {
                self.plan_stash.remove(&left_stem);
            }
        }
        let destination_stem = platform::map_stem(&file);
        let dump = self.dumps.get(&destination_stem).cloned();
        self.note(format!(
            "{via} -> platform {platform} ({}), arrival ({}, {}){}",
            map.display(),
            arrival.x,
            arrival.y,
            if dump.is_some() {
                ", restoring the map's dump"
            } else {
                ""
            }
        ));
        Ok(Travel {
            map,
            platform,
            title,
            arrival,
            carry,
            script,
            dump,
            lost,
        })
    }

    /// Capture the map being left into the session's dumps (CAMPAIGN-01-08). The world must not
    /// hold the avatar or its companions any more: they travel with the player carry. This is
    /// the one synchronous item of the travel that runs behind the freeze (the cloak's records
    /// its ms), so a review can see what the seam between leg and load really costs.
    ///
    /// `None` when the dump was kept; a failed capture returns the line the player is shown
    /// ([`settle_dump`]).
    fn dump_map(
        &mut self,
        map: &Path,
        platform_no: u32,
        scripts: Option<sf_gamesave::scripts::ScriptChunks>,
        fog: Option<sf_game::fog::FogOfWar>,
        not_kept: &[(u16, u16)],
    ) -> Option<String> {
        let since = Instant::now();
        let stem = platform::map_stem(&retail_map_path(map));
        let outcome = self.capture_dump(map, platform_no, scripts, fog, not_kept);
        if let Ok(dump) = &outcome {
            self.note(format!(
                "map dump: {} ({} chunks, {} script machines, fog {}, {} ms)",
                dump.stem,
                dump.chunks.len(),
                dump.scripts
                    .as_ref()
                    .map_or(0, |s| s.machines.entries.len()),
                if dump.fog.is_some() { "kept" } else { "none" },
                since.elapsed().as_secs_f64() * 1000.0,
            ));
        }
        settle_dump(&mut self.dumps, &stem, map, outcome)
    }

    fn capture_dump(
        &self,
        map: &Path,
        platform_no: u32,
        scripts: Option<sf_gamesave::scripts::ScriptChunks>,
        fog: Option<sf_game::fog::FogOfWar>,
        not_kept: &[(u16, u16)],
    ) -> R<PlatformDump> {
        let Some(game) = self.game.as_deref() else {
            return Err(err(ErrorKind::Schema, "no running map to dump"));
        };
        let doc = sf_map::MapDocument::load(map)
            .map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", map.display())))?;
        let map_path = retail_map_path(map);
        let database = self
            .boot
            .as_ref()
            .and_then(|boot| boot.catalogs.database.as_deref());
        // The figures the scripts spawned `NotPersistant` do not stay on a map being left
        // (SAVE-01-R10).
        platform::capture_leaving(
            Capture {
                world: game.world_ref(),
                doc: &doc,
                database,
                player: &self.player,
                map_path: &map_path,
                platform: platform_no,
                avatar: None,
                scripts,
                fog,
            },
            not_kept,
        )
        .map_err(|e| err(ErrorKind::Internal, format!("the platform dump: {e}")))
    }

    /// The `.map` file a table-2052 path names (`Campaign\001_liannon`): `map/<file>.map` under
    /// the corpus, then the install.
    pub(super) fn resolve_map_file(&self, file: &str) -> R<PathBuf> {
        let rel = format!("map/{}.map", file.replace('\\', "/"));
        MapSources::new(&self.map_roots())
            .find(&rel)
            .ok_or_else(|| {
                err(
                    ErrorKind::Io,
                    format!("the portal's map {rel} is not under the corpus or the install"),
                )
            })
    }

    /// A portal arrival with the cloak on (CAMPAIGN-01-20 draft): the camera pans in to the
    /// portal while the world stands still — and the next map's build already runs behind it
    /// (the loading ask): the travel is prepared here (the carry taken, the map dumped) and the
    /// worker spawned, so the flight's seconds do real loading work and the freeze holds only
    /// the build's tail. `false` leaves the plain travel to take over (the option is off, no
    /// game, no portal record, a change that cannot start with the pan).
    pub(super) fn cloak_begin(&mut self, change: sf_game::MapChange) -> bool {
        if !self.options.cloak {
            return false;
        }
        let flight = {
            let Some(game) = self.game.as_deref() else {
                return false;
            };
            let (eye, forward) = game.view_pose();
            let look = game
                .hero_cell()
                .map(|c| game.ground_at(c))
                .map(|g| [g[0], g[1], g[2] + 1.0]);
            let Some(record) = game.portal_object(change.portal_id) else {
                self.note(format!(
                    "cloak: portal {} has no record on the map; the plain travel plays",
                    change.portal_id
                ));
                return false;
            };
            let ground = game.ground_at(record.cell);
            let (start, (close_eye, aim), axis_entry) = (
                (eye, forward, look.unwrap_or([eye[0], eye[1], 0.0])),
                portal_frame(ground, record.angle, [eye[0], eye[1]]),
                portal_axis_entry(ground, record.angle, [eye[0], eye[1]]),
            );
            let programs = cloak_programs(start, close_eye, axis_entry, aim);
            eprintln!(
                "spellforce: cloak: the pan to the portal at ({}, {}) begins",
                record.cell.x, record.cell.y
            );
            programs
        };
        // Resolve the portal's row and take the travel now: the carry leaves the world (the
        // avatar has stepped through), the map being left is dumped, and the worker starts on
        // the build with the pan's first frame. Every boot reader above runs before the spawn
        // — the boot moves to the worker and comes back with the built game.
        let target = {
            let Some(boot) = self.boot.as_ref() else {
                self.note("cloak: a map change needs boot; the plain travel plays");
                return false;
            };
            match boot.catalogs.campaign.target(change.portal_id) {
                Some(target) => target,
                None => {
                    self.note(format!(
                        "cloak: portal {} is not in the portal table; the plain travel plays",
                        change.portal_id
                    ));
                    return false;
                }
            }
        };
        let travel = match self.prepare_travel_to(
            target.platform,
            sf_game::Cell::new(target.x, target.y),
            format!("portal {}", change.portal_id),
        ) {
            Ok(travel) => travel,
            Err(e) => {
                self.note(format!("cloak: the change cannot start with the pan: {e}"));
                return false;
            }
        };
        // The prologue's end is a new campaign start, decided before the worker takes anything
        // (PLAY-01-17, TUT-1): the prologue's carry never reaches the build.
        self.travel = self.prologue_gate(travel);
        self.spawn_load();
        // Timed from the pan's start, and only once the cloak is really running: a change that
        // fell back to the plain travel must not report a cloak cost.
        self.cloak_since = Some(Instant::now());
        if let Some(game) = self.game.as_deref_mut() {
            game.attach_cloak(
                &flight_program("ofcloak\\cloak_pan.spline", PAN_SECONDS),
                &flight,
                PAN_SECONDS,
                true,
            );
        }
        self.cloak = Some(CloakLeg::Pan);

        true
    }

    /// One in-game frame while a cloak leg runs (CAMPAIGN-01-20 draft): the veil over the frame
    /// on the flight's own camera time (the fixed tick in a scenario run, the window's real
    /// time in a live preview), and the hand-over pan -> freeze and the pull back's end.
    /// Frames without a cloak return unchanged.
    pub(super) fn cloak_ingame(&mut self, frame: LiveFrame, viewport: (u32, u32)) -> LiveFrame {
        let Some(leg) = self.cloak else {
            return frame;
        };
        // The flight's clock is where the veil and the switches live: the pan's shell shares
        // the clock the game's flight advances with.
        let secs = self
            .game
            .as_deref()
            .and_then(Game::cloak_clock)
            .unwrap_or(0.0);
        let mut frame = frame;
        match leg {
            CloakLeg::Pan => {
                // The veil rises over the pan's last stretch: the world dims as the camera
                // comes in.
                let ramp_start = PAN_SECONDS - PAN_VEIL_SECONDS;
                let veil = if secs > ramp_start {
                    f64::from(VEIL_DEEP) * ((secs - ramp_start) / PAN_VEIL_SECONDS).min(1.0)
                } else {
                    0.0
                };
                frame.marks = veil_layer(viewport, veil.round() as u8);
                if secs >= PAN_SECONDS {
                    // The freeze begins on this very frame: the close-up stays, the veil is at
                    // its deep alpha, and the build — running since the pan began — finishes
                    // behind it. The travel and the worker are already in flight; the freeze
                    // only switches the shell's phase and waits the build's tail out.
                    self.frozen_frame = Some(frame.clone());
                    self.cloak = Some(CloakLeg::Freeze);
                    // The old map's save session is not the new map's (CAMPAIGN-01-12); a save
                    // is refused mid-flight anyway.
                    self.session = None;
                    if let Some(since) = self.cloak_since {
                        let ms = since.elapsed().as_secs_f64() * 1000.0;
                        self.last_cloak_pan_ms = ms;
                        self.note(format!("cloak cost: the pan ran {ms:.0} ms of wall time"));
                    }
                    self.start_loading();
                }
            }
            CloakLeg::Morph => {
                // The veil unloads, continuous with the freeze's deep alpha.
                let veil = f64::from(VEIL_DEEP)
                    * ((MORPH_VEIL_SECONDS - secs) / MORPH_VEIL_SECONDS).clamp(0.0, 1.0);
                frame.marks = veil_layer(viewport, veil.round() as u8);
                if secs >= MORPH_SECONDS {
                    if let Some(game) = self.game.as_deref_mut() {
                        game.end_cloak();
                    }
                    self.cloak = None;
                    self.note("cloak: back to play");
                }
            }
            CloakLeg::Freeze => {}
        }
        frame
    }

    /// The built map has become the running one (CAMPAIGN-01-20 draft): the pull back out of
    /// the arrival portal's framing to the standard camera, over a live world. Runs only when
    /// the cloak's freeze handed over; on failure the plain play follows without a cloak.
    pub(super) fn cloak_arrive(&mut self) {
        if !self.options.cloak || !matches!(self.cloak, Some(CloakLeg::Freeze)) {
            return;
        }
        let flight = {
            let Some(game) = self.game.as_deref() else {
                return;
            };
            let Some(cell) = game.hero_cell() else {
                self.cloak = None;
                return;
            };
            // The portal next to the arrival cell is the close-up's subject: the arrival cell
            // itself is the arrival's grass (CAMPAIGN-01-05), a step or two off the gate. The
            // front close-up sits on the portal's own facing normal, on the side the avatar
            // arrived from — the same framing rule the departure's freeze held.
            let portal = game.nearest_portal_object(cell);
            let portal_ground = portal.map(|p| game.ground_at(p.cell));
            let standard = game.view_pose();
            let hero_ground = game.ground_at(cell);
            let from = [hero_ground[0], hero_ground[1]];
            match (portal, portal_ground) {
                (Some(p), Some(ground)) => {
                    eprintln!(
                        "spellforce: cloak: the pull back out of the portal at ({}, {}) begins",
                        p.cell.x, p.cell.y
                    );
                    let (close_eye, aim) = portal_frame(ground, p.angle, from);
                    let axis_entry = portal_axis_entry(ground, p.angle, from);
                    cloak_return_programs(close_eye, axis_entry, aim, standard)
                }
                _ => {
                    // No portal on the map: pull back out of the avatar's own framing.
                    let (eye, _) = standard;
                    let aim = [hero_ground[0], hero_ground[1], hero_ground[2] + 1.1];
                    let close_eye = [eye[0], eye[1] - 7.6, eye[2] - 1.0];
                    let out = [close_eye[0] - aim[0], close_eye[1] - aim[1]];
                    let l = (out[0] * out[0] + out[1] * out[1]).sqrt().max(1e-6);
                    eprintln!(
                        "spellforce: cloak: no arrival portal; the framing pulls out of the avatar"
                    );
                    cloak_return_programs(
                        close_eye,
                        [
                            close_eye[0] + out[0] / l * PORTAL_AXIS_APPROACH,
                            close_eye[1] + out[1] / l * PORTAL_AXIS_APPROACH,
                            close_eye[2],
                        ],
                        aim,
                        standard,
                    )
                }
            }
        };
        if let Some(game) = self.game.as_deref_mut() {
            game.attach_cloak(
                &flight_program("ofcloak\\cloak_out.spline", MORPH_SECONDS),
                &flight,
                MORPH_SECONDS,
                false,
            );
        }
        self.cloak = Some(CloakLeg::Morph);
    }
}

/// Record the outcome of a map's capture in the dump set. A capture keeps the map's new state; one
/// that failed leaves the set as it was, so the map's earlier dump (if any) is what a revisit
/// restores: an older state than the player left, which the returned line says (REVISIT-010; the
/// earlier text claimed the map "rebuilds from the .map", true only when no earlier dump
/// existed). `None` when the dump was kept.
pub(super) fn settle_dump(
    dumps: &mut std::collections::BTreeMap<String, PlatformDump>,
    stem: &str,
    map: &Path,
    outcome: R<PlatformDump>,
) -> Option<String> {
    match outcome {
        Ok(dump) => {
            dumps.insert(dump.stem.clone(), dump);
            None
        }
        Err(e) if dumps.contains_key(stem) => Some(format!(
            "{}: its state could not be saved ({e}); it comes back as it was at your earlier visit",
            map.display()
        )),
        Err(e) => Some(format!(
            "{}: its state could not be saved ({e}); it starts over when you return",
            map.display()
        )),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod settle_tests {
    use super::*;

    fn dump(stem: &str, tick: u8) -> PlatformDump {
        PlatformDump {
            version: platform::PLATFORM_DUMP_VERSION,
            stem: stem.into(),
            platform: 1,
            map_path: format!("map\\Campaign\\{stem}.map"),
            chunks: vec![platform::DumpChunk {
                id: 0x09,
                slot: 0,
                version: 3,
                payload: vec![tick].into(),
            }],
            scripts: None,
            fog: None,
            chests: Vec::new(),
            corpses: Vec::new(),
        }
    }

    #[test]
    fn a_failed_capture_is_reported_and_never_replaces_the_set_silently() {
        let mut dumps = std::collections::BTreeMap::new();
        let map = Path::new("map/campaign/001_liannon.map");
        // A capture that worked is stored and says nothing.
        assert!(settle_dump(&mut dumps, "001_liannon", map, Ok(dump("001_liannon", 1))).is_none());
        assert_eq!(dumps["001_liannon"].chunks[0].payload.as_slice(), [1]);
        // One that failed with an earlier dump in the set: the earlier dump stays and the line
        // says the map comes back older.
        let line = settle_dump(
            &mut dumps,
            "001_liannon",
            map,
            Err(err(ErrorKind::Parse, "the map does not load")),
        )
        .unwrap();
        assert!(line.contains("earlier visit"), "{line}");
        assert_eq!(dumps["001_liannon"].chunks[0].payload.as_slice(), [1]);
        // One that failed with no earlier dump: nothing is stored and the line says it starts
        // over (the old text "rebuilds from the map" held only for this case).
        let line = settle_dump(
            &mut dumps,
            "002_eloni",
            map,
            Err(err(ErrorKind::Parse, "the map does not load")),
        )
        .unwrap();
        assert!(line.contains("starts over"), "{line}");
        assert!(!dumps.contains_key("002_eloni"));
        // A later capture of the same map replaces the earlier one.
        assert!(settle_dump(&mut dumps, "001_liannon", map, Ok(dump("001_liannon", 9))).is_none());
        assert_eq!(dumps["001_liannon"].chunks[0].payload.as_slice(), [9]);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The two tables resolve Greyfell's portal 1117 to Liannon's file, exactly as table 2052
    /// spells it, and name both maps for the travel window (corpus test: skips without the
    /// install).
    #[test]
    fn portal_1117_names_liannon() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let tables = sf_game::CampaignTables::from_database(&db);
        let target = tables.target(1117).unwrap();
        assert_eq!((target.platform, target.x, target.y), (1, 114, 23));
        assert_eq!(
            tables.map_file(target.platform).unwrap().replace('\\', "/"),
            "Campaign/001_liannon"
        );
        assert_eq!(
            tables.platform_of_map("map\\Campaign\\001_liannon.map"),
            Some(1)
        );
        assert_eq!(
            tables.platform_of_map("D:/game_data/unpacked/map/campaign/000_Greyfell.map"),
            Some(63)
        );
        assert_eq!(tables.map_title(63).as_deref(), Some("Greyfell"));
        assert_eq!(tables.map_title(1).as_deref(), Some("Liannon"));
    }

    /// How much of the whole flow's wait is boot: the player database's own load, the one item
    /// the campaign rituals share between every map (corpus test; prints, does not pin).
    #[test]
    fn the_campaign_database_load_time() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let since = std::time::Instant::now();
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff"));
        if db.is_err() {
            eprintln!("skipped: no GameData.cff");
            return;
        }
        eprintln!(
            "spellforce: GameData.cff loaded in {:.0} ms (the boot's player database)",
            since.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// Where the shape helpers produce both flights' texts (no corpus needed): the pan's first
    /// spline point is the camera's own eye and look, the last is the portal's front close-up,
    /// the return flight ends on the standard view it was given, and the engine camera plays the
    /// synthesised programs without a note.
    #[test]
    fn the_cloak_flights_start_and_end_where_they_should() {
        let start = ([10.0, 0.0, 20.0], [10.0, 12.0, 24.0]);
        let ground = [28.0, 98.0, 3.0];
        let from = [start.0[0], start.0[1]];
        let (close_eye, aim) = portal_frame(ground, 90, from);
        let axis = portal_axis_entry(ground, 90, from);
        let play =
            |programs: &std::collections::BTreeMap<String, String>, path: &str, seconds: f64| {
                let mut camera = sf_render::cutscene_camera::CutsceneCamera::new();
                camera.run_program(&flight_program(path, seconds), &|p| {
                    programs.get(p).cloned()
                });
                assert!(camera.notes.is_empty(), "{:?}", camera.notes);
                camera.advance_to(seconds, &|_| None);
                camera.view().expect("the flight holds a view")
            };
        assert!(
            play(
                &cloak_programs((start.0, start.1, start.0), close_eye, axis, aim),
                "ofcloak\\cloak_pan.spline",
                PAN_SECONDS
            )
            .0
            .y < 100.0
        );
        let standard: ([f64; 3], [f64; 3]) = ([410.0, 440.0, 60.0], [-0.2, 0.6, -0.77]);
        let (eye, _) = play(
            &cloak_return_programs(close_eye, axis, aim, standard),
            "ofcloak\\cloak_out.spline",
            MORPH_SECONDS,
        );
        assert!((f64::from(eye.x) - standard.0[0]).abs() < 1e-3, "{eye:?}");
        assert!((f64::from(eye.z) - standard.0[2]).abs() < 1e-3, "{eye:?}");
        // The pan's last frame holds the front close-up.
        let (pan_eye, _) = play(
            &cloak_programs((start.0, start.1, start.0), close_eye, axis, aim),
            "ofcloak\\cloak_pan.spline",
            PAN_SECONDS,
        );
        assert!(
            (f64::from(pan_eye.x) - close_eye[0]).abs() < 1e-3,
            "{pan_eye:?}"
        );
    }

    /// The `(x, y, z)` of every `AddSplinePoint` in a generated motion-spline file.
    fn spline_points(text: &str) -> Vec<[f64; 3]> {
        text.lines()
            .filter_map(|line| line.split_once("AddSplinePoint( "))
            .filter_map(|(_, rest)| {
                let mut nums = rest
                    .split(" , ")
                    .filter_map(|word| word.trim().parse::<f64>().ok());
                Some([nums.next()?, nums.next()?, nums.next()?])
            })
            .collect()
    }

    /// The pose rule (CAMPAIGN-01-20 review): both front views — the pan's settled frame and
    /// the morph's opening one — sit on the portal's own facing normal, the eye at the
    /// close-up distance, the look perpendicular to the arch and through its centre, and for
    /// one portal the two are the same pose, so the freeze and the pull back out hand over on
    /// the same view. The pan's last stretch rides the axis: its final two spline points are
    /// on the normal, so the camera arrives head-on. Asserted on the flights, not captures.
    #[test]
    fn the_cloak_front_views_sit_on_the_portals_facing_normal() {
        // Eloni's portal 1140 stand: (363, 48) at angle 90°, the avatar arriving three cells
        // west (the scenario's second leg). 90° turns the model's depth axis to (-1, 0) and
        // the arrival names that side, so the front close-up sits 9 units west of the arch.
        let ground = [363.0 * 24.0, 48.0 * 24.0, 1.5];
        let arrival = [360.0 * 24.0, 48.0 * 24.0];
        let (close_eye, aim) = portal_frame(ground, 90, arrival);
        let axis = portal_axis_entry(ground, 90, arrival);
        assert!(
            (close_eye[0] - (ground[0] - 9.0)).abs() < 1e-9,
            "{close_eye:?}"
        );
        assert!((close_eye[1] - ground[1]).abs() < 1e-9, "{close_eye:?}");
        assert!(
            (close_eye[2] - (ground[2] + 2.0)).abs() < 1e-9,
            "{close_eye:?}"
        );
        assert_eq!(aim, [ground[0], ground[1], ground[2] + 3.0]);
        assert!(
            (axis[0] - (ground[0] - 15.0)).abs() < 1e-9 && (axis[1] - ground[1]).abs() < 1e-9,
            "{axis:?}"
        );

        // The pan settles on the close-up, looking east — perpendicular to the arch (the
        // look's in-game y is exactly level) and through the arch's ground point (centred).
        let start = ([ground[0] + 60.0, ground[1] - 45.0, 30.0], [0.0, 0.7, -0.7]);
        let pan = cloak_programs((start.0, start.1, start.0), close_eye, axis, aim);
        let mut camera = sf_render::cutscene_camera::CutsceneCamera::new();
        camera.run_program(
            &flight_program("ofcloak\\cloak_pan.spline", PAN_SECONDS),
            &|p| pan.get(p).cloned(),
        );
        camera.advance_to(PAN_SECONDS, &|_| None);
        let (pan_eye, pan_forward) = camera.view().expect("the pan holds a view");
        let v = |a: f32| f64::from(a);
        assert!((v(pan_eye.x) - close_eye[0]).abs() < 1e-3, "{pan_eye:?}");
        assert!((v(pan_eye.y) - close_eye[1]).abs() < 1e-3, "{pan_eye:?}");
        assert!((v(pan_eye.z) - close_eye[2]).abs() < 1e-3, "{pan_eye:?}");
        assert!(v(pan_forward.y).abs() < 1e-6, "{pan_forward:?}");
        assert!(v(pan_forward.x) > 0.99, "{pan_forward:?}");
        let cross = (ground[0] - v(pan_eye.x)) * v(pan_forward.y)
            - (ground[1] - v(pan_eye.y)) * v(pan_forward.x);
        assert!(cross.abs() < 1e-6, "the look misses the arch: {cross}");

        // The last two spline points ride the axis: the dolly in along the facing normal.
        let file = pan
            .get("ofcloak/cloak_pan.spline")
            .expect("the pan's spline file");
        let points = spline_points(file);
        let mut last_two = points.iter().rev().take(2);
        let (end, before) = (last_two.next().copied(), last_two.next().copied());
        for point in [end, before].into_iter().flatten() {
            let dy = point[1] - ground[1]; // the axis is (-1, 0): the y offset is the miss
            assert!(dy.abs() < 1e-9, "{point:?} is off the facing normal");
        }
        let end = end.unwrap_or([0.0; 3]);
        assert!((end[0] - close_eye[0]).abs() < 1e-9 && (end[2] - close_eye[2]).abs() < 1e-9);

        // The morph opens on the same pose: one camera step in, the eye is on the axis just
        // behind the close-up and looks exactly where the pan settled — the two front views
        // match, and the hand-over from the freeze is pixel-stable.
        let standard: ([f64; 3], [f64; 3]) = (
            [ground[0] - 4.0, ground[1] + 26.0, 25.0],
            [-0.15, -0.6, -0.78],
        );
        let back = cloak_return_programs(close_eye, axis, aim, standard);
        let mut camera = sf_render::cutscene_camera::CutsceneCamera::new();
        camera.run_program(
            &flight_program("ofcloak\\cloak_out.spline", MORPH_SECONDS),
            &|p| back.get(p).cloned(),
        );
        camera.advance_to(1.0 / 60.0, &|_| None);
        let (open_eye, open_forward) = camera.view().expect("the morph holds a view");
        // The flight's own first point IS the freeze's pose (the exact hand-over); one camera
        // step in, the eye has pulled a little back out along the axis and the view still
        // looks at the arch, perpendicular and centred, as the freeze's did.
        let morph_points = spline_points(
            back.get("ofcloak/cloak_out.spline")
                .expect("the morph's spline file"),
        );
        let first = morph_points.first().copied().unwrap_or([0.0; 3]);
        assert!(
            (first[0] - close_eye[0]).abs() < 1e-9
                && (first[1] - close_eye[1]).abs() < 1e-9
                && (first[2] - close_eye[2]).abs() < 1e-9,
            "{first:?} is not the freeze's close-up"
        );
        let second = morph_points.get(1).copied().unwrap_or([0.0; 3]);
        assert!(
            (second[0] - axis[0]).abs() < 1e-9 && (second[1] - axis[1]).abs() < 1e-9,
            "{second:?} does not open along the facing normal"
        );
        let (dx, dy) = (v(open_eye.x) - close_eye[0], v(open_eye.y) - close_eye[1]);
        assert!(
            (dx * dx + dy * dy).sqrt() < 2.5 && dy.abs() < 0.1,
            "the morph opens off the axis: ({dx}, {dy})"
        );
        assert!(v(open_forward.y).abs() < 0.02, "{open_forward:?}");
        let cross = (ground[0] - v(open_eye.x)) * v(open_forward.y)
            - (ground[1] - v(open_eye.y)) * v(open_forward.x);
        assert!(
            cross.abs() < 0.05,
            "the opening look misses the arch: {cross}"
        );
        assert!(
            (v(open_forward.z) - v(pan_forward.z)).abs() < 0.05,
            "the opening view's pitch differs from the freeze's: {open_forward:?} vs {pan_forward:?}"
        );
    }
}
