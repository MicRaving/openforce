# Nightfall spells (sample)

A worked sample mod for OpenForce: seven spell lines of its own, two orb enchant spells, their
data rows, and two buildings through the SFSF building JSON. Everything here is written by the
OpenForce project (GPL-3.0-or-later); it carries no third-party mod content and no game data.

It is the reference sample of the mod format: the *ideas* of a custom spell/building mod,
expressed as `sfmod.json` + `data/<chunk>.json` + `script/*.lua` + `sfsf/<id>/buildings/*.json`.

## Install and play

1. Copy this folder into `<install>/mods/` (the install is the folder with `openforce.exe`), or
   import it as one `.ofpak` on the setup's Mods page.
2. Add it to `<install>/mods/mods.json` (or enable it on the Mods page):

   ```json
   { "mods": [ { "id": "sample-nightfall-spells", "path": "sample-nightfall-spells" } ] }
   ```

3. Start a game. The script registers the spell lines at every platform load; the rows and the
   two buildings are folded into `GameData.cff` when the world loads.

The spells are cast from the game in the usual ways once they are on a figure: `setup spell` in
the scenario harness, a `FigureCastSpell` script action, or a spell item memorised into the
spell bar. The sample ships no spell item (chunk 2018) and no icon or text row for its own
lines - those are the editor's text and art views - so add a spell item of your own to put one
on a bar. The two orbs work by being worn: their `data/2014.json` rows make them weapon effects,
and a ranged blow with one equipped rolls the always-proc chance.

## What is in the folder

| file | what |
|---|---|
| `sfmod.json` | the manifest: id, licence, the claimed spell lines and the script entry |
| `script/mod/nightfall.lua` | the behaviour, on the SFSF-shaped Lua surface (`docs/SFSF-PORTING.md`) |
| `data/2002.json` | the spell rows (chunk 2002, 76 bytes each) |
| `data/2054.json` | the rows of the seven own lines (chunk 2054, 75 bytes each) |
| `data/2014.json` | the orbs' weapon-effect spells (chunk 2014, `row_sets` – one key owns three rows) |
| `data/2003.json`, `data/2015.json`, `data/2063.json` | the two orb items, their weapon blocks and the weapon type they use |
| `sfsf/sample-nightfall-spells/buildings/*.json` | the two buildings in SFSF's own building format |
| `README.md` | this page |

## The seven own spell lines

Lines 243..249 are free in the shipped database: chunk 2054 has no row above 242, and no chunk
2002 row names them. (Line 242 is *not* used here: the shipped data already carries an empty
placeholder row for it and one spell row, 3548, so a mod that took 242 would replace that
spell's behaviour.)

| line | spell row | job | name | params (ten `u32`s in the row's `Params` field) |
|---|---|---|---|---|
| 243 | 9001 | own | Sweeping Strikes | `[0]` 30000 = duration ms, `[1]` 50 = cleave percent |
| 244 | 9002 | own | Thorn Armament | `[0]` 20 = mana per blow, `[1]` 9007 = the sub-spell |
| 245 | 9003 | own | Mass Recall | `[0]` 20 = radius in cells around a monument, `[1]` 8 = at most N warriors |
| 246 | 9004 | own | Empower Rune | `[0]` 250 = rune power per step, `[1]` 1000 = step in ms, `[2]` 3 = steps |
| 247 | 9005 | 14 Pain | Orb of Pain | `[0]` 8 = damage (the engine's Pain body reads it) |
| 247 | 9015 | 14 Pain | Orb of Pain, rank 3 | `[0]` 10 = damage (figures from level 5 on; same line) |
| 247 | 9016 | 14 Pain | Orb of Pain, rank 5 | `[0]` 12 = damage (figures from level 10 on) |
| 248 | 9006 | 51 Thorns | Orb of Thorns | `[0]` 6 = power (the engine's Thorns body reads it) |
| 248 | 9017 | 51 Thorns | Orb of Thorns, rank 5 | `[0]` 8 = power |
| 249 | 9007 | 14 Pain | Thorn Burst (the sub-spell) | `[0]` 12 = damage |

`Params` is a `Raw(40)` field in the overlay, so it is a 40-byte hex string: ten little-endian
`u32`s, left to right (`SkillReq`, the ability prerequisite, is the other raw field, 12 bytes).

What each one does, and which engine rule sits behind it:

* **243 Sweeping Strikes** – a self-buff for params[0] ms. While it runs, every melee blow of the
  caster also strikes every hostile in the *nine cells* around the blow's target for params[1] %
  of the blow (`Toolbox.DealDamage(..., 0, 0, 0)`: physical, melee, not a damage tick). The framework walked nine cell
  offsets; the surface has one area query, so the script asks `Figures.InArea(x, y, 2)` and keeps
  the figures within one cell on both axes – the same nine cells.
* **244 Thorn Armament** – an aura on the caster. It ends when the caster has less than params[0]
  mana (checked every ten ticks); each melee blow spends params[0] mana and casts params[1] at
  the blow's target (`Toolbox.SubMana`, `Toolbox.AddSpellToFigure`).
* **245 Mass Recall** — for each race monument the caster's player holds (`SFSF.Monuments.Owned`,
  which lists race monuments only - a bindstone and the hero monument answer no race), every
  living warrior of that player within params[0] cells (at most params[1], each figure once) is
  put on a free cell by the caster. `Figure.IsWarrior` is the engine's kind-byte test 9..=12;
  `Figure.Teleport` is the engine's placement search (nearest free standing
  cell, rings 0 and 10, the job cancelled).
* **246 Empower Rune** – all of the caster's mana at the first tick, then params[0] rune power for
  its player every params[1] ms, params[2] times (`Player.AddRunePower`, the engine's adder,
  capped at the maximum).

## The two orbs: own lines that borrow a vanilla job

A new line can run an existing vanilla *job* — the body, not the line. The original engine's
AddSpell switch maps a line to a job, but SFSF replaces AddSpell and runs a
per-line type handler, and that handler writes the slot's `spell_job`: the SFSF API offers no
declarative form, only `linkTypeHandler` plus a C++ function that assigns the id. Ours is the
declaration:

```lua
SFSF.Spells.Register(247, { id = "...", job = SFSF.Spells.GetJob(kGdSpellLinePain) })
-- the line now runs Pain's body (GetJob answers 14)
```

That is what the orbs use. `job = 14` is Pain (a bolt for params[0]) and
`job = 51` is Thorns; the rows in `data/2002.json` are ours, so the *progression*
is ours too, and the engine body reads whichever row was cast. Lines 247/248 also ship a rank-3
row (9015) and rank-5 rows (9016/9017): `getLeveledSpellID` picks the highest row whose
requirement is within the figure's rank, exactly as it does for a vanilla line, so one mod line
grows 1..20 without a row on a shipped line. (The rank is the level table's `AbilityMax`: 1 at
level 1, 3 at level 5, 5 at level 10, 20 at level 48. A row of rank 0 is never picked, so the base
rows ask for rank 1;
[`docs/SFSF-PORTING.md`](../../../docs/SFSF-PORTING.md) describes the surface.)

The sample's rows 9005/9006 are ours; the body is the game's. What is left is the *proc*: the
orbs always apply, which is SFSF's `linkEnchantChanceHandler` returning `10000`. The script's
`enchant_chance` handler does exactly that, gated on the effect's own line, and passes every
other enchant through with the engine's number. The engine's rule is
`dex * 5 + int * 5 + 500` on a 0..10000 scale (the weapon-enchant roll at the tail of the
attack); `10000` is "always".

The items (`9008` Orb of Pain, `9009` Orb of Thorns) are ranged weapons: `ItemType2` 12 is what
makes a weapon shoot (`crates/sf-game/src/units.rs`), their reach and damage are chunk 2015, and
the new weapon type 22 is a chunk 2063 row. The orbs' effect spells are chunk 2014 rows, one
`row_sets` entry per item because that chunk holds three rows per item key.

## The two buildings, through the SFSF reader

`sfsf/sample-nightfall-spells/buildings/thorn_hut.json` (id 214) and `empower_hall.json` (id 215)
are SFSF's own building format, read unchanged: the
reader converts them, at database load and in load order, into ordinary rows of chunk 2029
(the building row), 2030 (one collision outline per `collisions` entry, points in 1/140 cell
units) and 2031 (the `resources` list as goods costs). The footprint catalogue then knows the
buildings' collision masks, exactly as it knows a shipped building's.

Building ids 214/215 are free in the shipped data (2029 stops at 213), and the JSON's
`building_required` makes the hall need the hut. The `race` is the sample race 111.

**Not shipped, and why:** a building still needs a race's *build plan* to appear in a build menu.
The engine's mod loader does not open chunks 2025/2026 (the plan/upgrade tables), so a mod cannot
add a plan through the engine's path; here the text overlay can write them, but that is a race
edit (2022 row, 2023 faction cells, 2027 extension row) and belongs to the editor's *New race*
work, not to a spell sample. As shipped, the two buildings exist as
rows and outlines (visible to the editor and to every lookup), and are not buildable in a match.

## Writing your own

* Read `docs/MODS.md` (sections 3a, 4, 4a/4b) for the folder format, the overlay merge, the
  script entries and `claims`, and `docs/SFSF-PORTING.md` for the Lua surface.
* The script dialect is the engine's Lua 4: `getn(t)` not `#t`, `1`/`0` not `true`/`false`,
  `floor`/`abs` are globals, and a function cannot capture a local from an outer scope. A file
  that starts with `--!lua55` is parsed as Lua 5.5 instead.
* Handlers run inside the sim's step: a read sees the state at the start of the call, a write is
  queued and applied at a fixed point after it, and a handler never draws from the sim's RNG
  (use `Events.Random`). Each call has an instruction budget of 100 000 steps.
* `Spells.Register` with a job handler (`on_type`/`on_tick`/`on_end`) **claims** the line: list
  it in `sfmod.json` `claims.spell_lines` so the mod list shows the replacement and two mods
  claiming one line are reported. A line with a vanilla job also needs `replace = 1`.
* `job = <vanilla job id>` makes a line run an existing body (the engine's Pain is 14, Fire Burst
  1, Summon 23, Thorns 51 - `docs/SFSF-PORTING.md` 1). Don't type the number: read it with
  `SFSF.Spells.GetJob(kGdSpellLinePain)`. It is the declarative form of SFSF's type
  handler writing `spell_job`, and it takes no `on_type`/`on_tick`/`on_end` of its own. The
  line's rows then carry the progression; `getLeveledSpellID` picks the highest row within the
  figure's rank (its level's `AbilityMax`).
* A registration with only `enchant_chance`/`on_hit`/`on_damage` claims no job; it adds a before
  handler on the event bus and must pass other events through.
* `SFSF.Toolbox.DealDamage(src, dst, amount, is_spell, is_ranged, extra)` is the engine's
  dealDamage without the toolbox handle: `is_spell` 1 = magic (no armour, spell-wound rules),
  `is_ranged` 1 = a shot (Steel Skin blocks it; Endurance, Durability and the thorn shields only
  answer melee), `extra` 1 = a damage-over-time tick (no fresh aggro message). Physical melee is
  `0, 0, 0`; the SFSF C++ example's `(figtoolbox, src, dst, dmg, 1, 0, 0)` is
  `DealDamage(src, dst, dmg, 1, 0, 0)` here.

## What proves it

* `apps/openforce/tests/sample_nightfall.rs` loads this folder as a mod set over the install's
  `GameData.cff` and through the manifest's script entry - the same path a platform load takes -
  and has one test per spell plus the data rows, the buildings and the orbs' proc chance. It
  skips cleanly without `SPELLFORCE_INSTALL`.
* `apps/openforce/scenarios/modsample14.scn` plays it in the real window: the mod is in the mod
  set, Greyfell's human monument is claimed, three warriors are recalled to the hero, and a
  sweeping blow cleaves the goblins around its target.
