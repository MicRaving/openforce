# Developer menu

Our own test tooling, **not engine behaviour**. It exists to check visuals and systems quickly
without playing to the spot. Code: retired (`play/devmenu.rs` is no longer in the tree); renderer hooks:
`crates/sf-render/src/devtweak.rs`.

## Opening it

In the game window press **Ctrl+Insert** (again, or Escape, to close). It does not open during a
cutscene or the death screen. While open it takes every key (and the mouse over its panel), so nothing of those reaches
the game; the game keeps running behind it.

Keys: Up/Down choose a row; Left/Right change a value (Shift = x10, Ctrl = x100); digits type a
number into the chosen row (Backspace edits); Enter runs a `>` action row. Keys never reach the game.

Mouse: click a row to choose it; `-`/`+` (or `<`/`>`) step a value (Shift x10, Ctrl x100); the value
box of a number is a slider (click or drag); a choice or switch changes on a click in its box; a
green action row runs on a click anywhere on it; the wheel or the bar at the right scrolls; `x` at
the top right closes. While the pointer is over the panel the game sees it as having left the
window (no hover, no clicks, no wheel zoom); a click anywhere else reaches the game as usual.

## What it offers

Visual rows (presentation only, the sim never reads them):

| row | effect |
|---|---|
| Time of day | draws the light, sky, HUD clock at this hour; `auto` follows the game clock. The sim's own time of day (battle-AI sight, scripts) is **not** changed. In a scenario run the row stands over the script's `set hour` pin: using it (or a `handover` of a `--devtweak` run) hands the light to the frame's day, which is the row's hour, or the game clock on `auto` |
| Sun / Moon / Ambient / Shadow intensity | scale the sun (day) or moon (night) light, the sky/cloud colours and the ambient light; 1.00 = the tables' value. Defaults (2026-11-27): sun 1.00, moon 1.30, ambient 0.80 by day and by night, faded over the dusk/dawn ramps; an Ambient value moved off its default sets day and night alike. Shadow strength multiplies the light's shadow depth (1.00 = the light's own, 2.00 = a full shadow) |
| Wind direction, strength, gustiness | the render wind override (water, clouds, foliage sway); strength `auto` gives the weather back |
| Weather | clear, overcast, rain, storm, snow, fog: the environment director's top priority, over a script's forced kind and the map's machine; `auto` hands it back (a script's hold that still runs takes over) |
| Rain / Snow intensity | forces the precipitation density `0..1`; `auto` = the weather's own |
| Game speed | 0.25x, 0.5x, 1x, 2x, 4x, 8x: the fixed-step clock multiplies real time by it, so the sim runs that many times faster or slower in wall time. The sim's own tick stays the fixed 10 Hz (deterministic); interpolation and audio read the same ticks, and the per-frame step count is capped (`FixedStep`, `MAX_STEPS_PER_FRAME`) |

Sim rows (each Enter queues a command; see below):

| row | effect |
|---|---|
| Fog of war | off reveals everything for the player's seat (the 3-D veil and the minimap both go clear, through the existing reveal-all path) and saves the seat's grid; on puts the grid back |
| Unit, Amount, Owner, Spawn | `World::spawn_figure` on free cells around the avatar (Owner 1 = you, 0 = neutral; the menu's field is the engine's player slot). <!-- public-words: allow the menu's own field label "Owner" --> **Unit** is a catalogue of the unit table's spawnable rows (`CreoID != 0`), stepped only through valid ids and shown as `1161 (Goblin Warrior)`; the spawned figure gets the engine's clan (`World::assign_ai_clan`), so a hostile one joins the strategy AI and fights like a map placement |
| Cell X/Y, Teleport avatar | `World::teleport_player` (nearest free standing cell); the fields open on the avatar's cell |
| Invincible | the engine's UNKILLABLE flag on the avatar (restores life to 90% below 10%) |
| Restore life and mana | clears the avatar's damage and mana use |
| XP | `World::award_xp`, then empty awards until the level stops rising: an award gains at most one level, so the tool repeats the check and the hero reaches the level its total names |
| Item / rune id, Count | adds to the avatar's backpack (runes are items; use a rune item id) |
| Spell item id | `World::give_spell_item` into the spell book |
| Copper | adds to the purse |
| Gold, Give gold | adds gold to the avatar's purse in gold units (1 gold = 10,000 copper, `loot::split_copper`) |
| Goods kind, Goods amount, Give goods, Fill all goods | adds the amount of one good, or of every good (kind `0` = all), to the player's RTS stock: the goods array the HUD's resource bar shows (`GameUi::resource_side`: the bank flag, else the monument's race, else the avatar's). The kind list is the goods table (chunk 2044) by name. **Fill all goods** raises every good to 99,999 (richer stocks stay) |
| Fast build and production | a world dev flag (`RtsState::dev_fast_build`, per player, off by default, saved in the world extras image version 5): the player's buildings need one stroke (like the script's `SetBuildingFastBuildMode`, which stays separate) and production ends on the next tick |
| Ignore requirements | a world dev flag (`RtsState::dev_ignore_requirements`, per player, off by default, saved): placement skips the required building (2029 `DependentBuildingID`) and army-unit production skips the required buildings and the producer-worker check (2001). Costs still apply; use **Give goods** for free play. The build and production menus read the same checks, so those entries show enabled. The engine has no other gate on these menus: a hero summon needs a hero in the slot (there is no record to conjure without one) and a research (2036) has no prerequisite beyond its building, goods and the held/pending check, so nothing else is waived. The unit entries in the production menu use the same flag (`rtsplay.rs` alerts) |

The Economy rows are the last ones (a new `ECONOMY` head after `WORLD`). A scenario reaches a row by
its label (`devmenu row TEXT`) rather than by a count of Down presses, so a row
inserted above another cannot move the selection out from under it. The panel is taller than 1080
lines now and scrolls at 1080p (the layout test checks a 4K window for "every row, no scroll bar").
| Script flag, Set flag | sets a global script variable (listed from the variables the scripts have set so far) to 1; use it to reach a script-triggered cutscene |
| Map, Travel there | the campaign's own bind-point travel to a platform; **Map** lists only the campaign platforms whose `.map` the install has, with their names, and the arrival is the map's **first start point** (chunk 0x37), not a chosen cell (campaign games only) |

## Lighting lab
A section of the same panel for judging Lighting Extreme live.
Start the game with `--devtweak` (a scenario: `set devtweak on`) and press **F11**: the panel opens on
the **Lighting lab page**, F11 again closes it. Ctrl+Insert opens the cheat menu as always. The lab's
rows (its own table and the tuning registry's) are a page of their own: the cheat menu
shows one row, `> Lighting lab page`, in their place, and the lab page's first row, `> Back to the
cheat menu`, returns. The **Time of day** row stands on both pages. A player-facing subset of the same
numbers is the Graphics > Expert page.

Rows: Lighting level (High / Extreme), Shadows level, Pause the clock, Sky intensity, GTAO strength and
radius, Bounce strength, Eye adaptation on/off with the fixed exposure and the adaptation's min / max,
Tone curve on/off, Saturation, Contrast, Bloom strength and threshold, Fire-light luminance and
height, Lantern luminance, Effect-light gain and clamp, Light-grid reach, Shadow softness, Volumetric
beam and shaft gain, Fog density; the sun, moon, ambient and shadow rows and the time of day are
the visual rows above. Each lab row shows its **default** (dim, beside the label) and its value turns
yellow when it is off the default. Step with Left/Right (Shift x10, Ctrl x100) or the mouse; **Del
resets the chosen row**; `> Reset all lab rows`; `> Print values` writes every lab value (and its
default) to the game log and to `lighting-lab-values.txt` in the log folder, to send back;
`> Save as defaults` writes `lighting-lab-defaults.txt` there (never the settings), which a
`--devtweak` game reads when the lab first opens.

The rows are process-wide render overrides (`sf_render::devtweak::Lab`); a row at its default leaves the
frame as shipped, and the sim never reads one. The Bloom rows act only while the cautious bloom is on
(`Graphic.Bloom`; `set bloom on` in a scenario). Parts of the renderer can add rows without editing
the panel: a `&[devtweak::Param]` (name, default, range, get, set) listed in `devtweak::REGISTRIES` is
shown after the lab's own rows.

Scenario: the lighting lab review scenario (night, Extreme, Shadows High, the review's places within a short pan of each
other, then `handover`).

## Separation from the sim

* The menu state lives in the app (`Game::devmenu`), never in `World`. The fog switch's one
  snapshot (the seat's grid, to put back) is app state too.
* Visual rows write process-wide render overrides (`sf_render::devtweak`, the wind override,
  `devtweak::set_weather`, `scenario::set_dev_hour`) or the app's fixed-step clock (the game
  speed, `devmenu::speed_scale` read by `FixedStep::advance`). They are neutral by default, so
  golden captures and scenario runs are unchanged unless the menu is used.
* Sim rows never mutate the world from the UI. Enter pushes a `DevCommand`; `Game::step_once`
  applies the queue at the start of the next tick, before `World::step`, using the world's public
  operations. A replay that records the commands reproduces them.
* A save made after Invincible / items / spawns contains their effects; this is a test tool.

## Layout and proof

* The code is `apps/openforce/src/play/devmenu/`: `mod.rs` (the menu, its rows, the input and the
  painter), `layout.rs` (the pure geometry), `catalogue.rs` (the spawnable-unit and existing-map
  pick lists), `commands.rs` (the `DevCommand` queue and its world operations) and `tests.rs`.
* The panel is its own picture above every other layer (`LiveFrame::top`, drawn after the HUD),
  at the window's left edge, as tall as the window allows and scrolling past that. Its geometry is
  the pure `Layout`, shared by the painter and the hit test (unit-tested at 1920x1080 down to
  800x600).
* The windowed proof is `apps/openforce/scenarios/devmenu3_r40.scn` (review, no golden): it opens
  the panel, switches the fog off and on, sets the game speed, shows a named unit and travels to
  Liannon, asserting `fog.enabled`, `devmenu.row` and `map.platform` between the captures.
* The headless proof of the spawn's AI is `crates/sf-game/tests/devmenu_spawn_ai.rs`: a spawned
  enemy fights the avatar and joins a strategy clan.

## Open

* There is no direct "play cutscene N" call: cutscenes are started by the scripts, so the menu
  offers script flags. A named-cutscene list needs a script-side hook.
* Items and spells are still typed as ids; units have a name lookup and a spawnable list (items
  and spells need the same from their tables).
* The fog switch can only turn the fog back **on** for a seat that had a tracked grid; on a map
  whose fog was never tracked, "off" already shows everything and there is nothing to restore.
