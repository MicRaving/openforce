// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf2-inspect campaign --start sw|ds [--travel P302]...` - start a campaign headless and walk
//! its portals (`SF2-WORLD-TRAVEL`). The installs come from `SPELLFORCE2_INSTALL` (and its
//! sibling variables, `SF2-PRODUCTS-PROFILE`).
//!
//! Each `--travel` runs the map's scripts for two seconds, takes the portal of the current map
//! that leads to the named map, forces it open if a script keeps it shut, puts the avatar on it
//! and uses it.

use std::process::ExitCode;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::PortalLink;
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_save::{CampaignGame, Journey};

/// Steps the scripts run on a map before the portal is used.
const SETTLE_STEPS: u32 = 20;

pub fn run(args: impl Iterator<Item = String>) -> ExitCode {
    let mut args = args;
    let mut start: Option<Campaign> = None;
    let mut travel = Vec::new();
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--start", Some(value)) => start = campaign_named(&value),
            ("--travel", Some(value)) => travel.push(value),
            _ => return usage(),
        }
    }
    let Some(campaign) = start else {
        return usage();
    };
    match walk(campaign, &travel) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: sf2-inspect campaign --start sw|ds [--travel P302]...");
    ExitCode::FAILURE
}

fn campaign_named(name: &str) -> Option<Campaign> {
    match name.to_ascii_lowercase().as_str() {
        "sw" => Some(Campaign::ShadowWars),
        "ds" => Some(Campaign::DragonStorm),
        "fid" => Some(Campaign::FaithInDestiny),
        "dlc" => Some(Campaign::Dlc),
        "dotp" => Some(Campaign::DemonsOfThePast),
        "survival" => Some(Campaign::Survival),
        _ => None,
    }
}

fn walk(campaign: Campaign, travel: &[String]) -> Result<(), String> {
    let mount = Installs::from_env()
        .open_campaign(campaign)
        .map_err(|e| e.to_string())?;
    let stack = LayerStack::from_mount(&mount).map_err(|e| e.to_string())?;
    let mount = Rc::new(mount);
    let files: sf2_save::campaign::Files = Rc::new(move |key: &str| mount.read(key).ok());
    let mut game = CampaignGame::start(campaign, Rc::new(stack), files, 0x5F32_0001, None)
        .map_err(|e| e.to_string())?;
    println!("{}: new game", campaign.name());
    if let Some(leg) = game.journey().first() {
        print_leg(leg);
    }
    print_map(&game);
    for target in travel {
        for _ in 0..SETTLE_STEPS {
            if let Some(leg) = game.step().map_err(|e| e.to_string())? {
                print_leg(&leg);
            }
        }
        let leg = take_portal(&mut game, target)?;
        print_leg(&leg);
        print_map(&game);
    }
    let visited: Vec<&str> = game.visited().collect();
    println!("working set: {} platform(s) {visited:?}", visited.len());
    let (world, scripts) = game.hashes();
    println!("state hashes: world {world:016x}, scripts {scripts:016x}");
    Ok(())
}

/// Use the current map's portal to the map whose file name starts with `target`.
fn take_portal(game: &mut CampaignGame, target: &str) -> Result<Journey, String> {
    let wanted = target.to_ascii_lowercase();
    let leads = |link: &PortalLink| {
        link.target_map
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|file| file.to_ascii_lowercase().starts_with(&wanted))
    };
    let link = game
        .game()
        .world()
        .portals()
        .iter()
        .find(|link| leads(link))
        .cloned()
        .ok_or_else(|| format!("{} has no portal to {target}", game.map()))?;
    let world = game.game_mut().world_mut();
    let tag = world.entity(link.entity).and_then(|e| e.tag.clone());
    let counter = world.portal_counter(link.entity).unwrap_or(0);
    if counter != 0 {
        let tag = tag.as_deref().ok_or("a shut portal without a tag")?;
        println!("  portal {tag}: disable counter {counter}, forced open");
        for _ in 0..counter.max(0) {
            world.switch_portals(tag, true);
        }
        for _ in counter..0 {
            world.switch_portals(tag, false);
        }
    }
    let at = world
        .entity(link.entity)
        .map(|e| [e.position[0], e.position[2]])
        .ok_or("the portal object is gone")?;
    let avatar = *world
        .party_members(sf2_game::DEFAULT_PLAYER)
        .first()
        .ok_or("no avatar")?;
    world.teleport(avatar, at);
    // A script that forbade travel is forced as well.
    world.script_flags_mut().set_travel(true);
    world
        .use_portal(avatar, link.entity)
        .map_err(|e| format!("the portal refused: {e:?}"))?;
    println!(
        "  portal {tag:?} -> {} at {}",
        link.target_map, link.target_point
    );
    game.pending_travel()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no travel followed".to_owned())
}

fn print_leg(leg: &Journey) {
    if leg.from.is_empty() {
        println!("start: {}", leg.to);
    } else {
        println!(
            "travel: {} -> {} at {} ({})",
            leg.from,
            leg.to,
            leg.point,
            if leg.restored { "restored" } else { "fresh" }
        );
    }
}

fn print_map(game: &CampaignGame) {
    let world = game.game().world();
    println!(
        "  map {}: {} entities, {} portals, {} script build failures",
        game.map(),
        world.entities().len(),
        world.portals().len(),
        game.build_failures().len()
    );
    let party = world.party(sf2_game::DEFAULT_PLAYER);
    for figure in &party.figures {
        println!(
            "  party: unit {}/{} level {} tag {}",
            figure.unit.category,
            figure.unit.id,
            figure.level,
            figure.tag.as_deref().unwrap_or("-")
        );
    }
    println!(
        "  xp {:?}, {} item stacks, {} goods, {} quests, {} travel stones",
        party.xp,
        party.items.len(),
        party.goods.len(),
        party.quests.len(),
        party.stones.len()
    );
}
