// SPDX-License-Identifier: GPL-3.0-or-later
//! The words of the extra hints (ours, HINTS-01): information lines in the tooltips and boxes
//! the game already has. Each is translated through [`crate::own_text`]; `{}` takes the value.

/// The option's tooltip on the Game page.
pub const OPTION_TIP: &str =
    "Shows the next worker's time, how far gatherers carry goods and on which map a quest goes on.";
/// The worker command's tooltip while a worker is being made.
pub const NEXT_WORKER: &str = "Next worker ready in {} s";
/// The same with nothing being made.
pub const NEW_WORKER: &str = "A new worker takes {} s";
/// The line that says why the wait grows.
pub const RUNE_POWER: &str =
    "Each worker uses rune power, so workers made in a row take longer and longer.";
/// A gatherer's box: the delivery place's name, then the distance in cells.
pub const CARRIES: &str = "Carries to {}: {} steps";

/// The quest book's line: the maps of the quest's next step (HINTS-01-04).
pub const NEXT_STEP: &str = "Next step: {}";
/// What that line says for the map being played, in place of its name.
pub const THIS_MAP: &str = "on this map";

/// Every text of this module.
pub const TEXTS: [&str; 7] = [
    OPTION_TIP,
    NEXT_WORKER,
    NEW_WORKER,
    RUNE_POWER,
    CARRIES,
    NEXT_STEP,
    THIS_MAP,
];
