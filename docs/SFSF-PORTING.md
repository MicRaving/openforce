# SFSF-PORTING — how an SFSF mod idea becomes an OpenForce Lua mod

The Spellforce Spell Framework's mods are C++ against a native ABI. OpenForce re-expresses that
API as Lua (option B of the assessment): an OpenForce mod is a **Lua script** (the format
[`MODS.md`](MODS.md) section 4 loads) that registers per-spell handlers and uses the SFSF-shaped
families. This page is the port's map: what renames, what changes shape, what has no equivalent.

Everything the families offer nests under **one new global, `SFSF`** — the official scripts' own
words (`Figure` is one of them, a number after the platform load) must stay untouched, and `SFSF`
is free. The scripts run in the **Lua 4 dialect** the engine's own scripts use: there is no
`true`/`false` (use `1`/`0` and `~= nil`), `getn(t)` replaces `#t`, `floor` is a global, and a
function cannot capture a `local` from an outer scope (use globals).

## 1. The shape

```lua
SFSF.Spells.Register(242, {           -- registerSpell(242) + every link*Handler in one table
    replace = 1,                      -- required when the line has a vanilla handler
    on_type  = function(slot) ... end,  -- linkTypeHandler: runs once, at the add
    on_tick  = function(slot) ... end,  -- linkEffectHandler: every pass with to_do == 0
    on_end   = function(slot) ... end,  -- linkEndHandler: before the slot is released
    on_refresh = function(slot) ... end,-- linkRefreshHandler
    on_hit   = { [4] = function(e) return e.damage end },  -- linkOnHitHandler phase 4
    on_damage = function(e) return e.amount end,           -- linkDealDamageHandler (pre)
    enchant_chance = function(e) return e.chance end,      -- linkEnchantChanceHandler (0..10000)
    ai = { single = function(e) return 80 end },           -- linkSingleTargetAIHandler
    tags = {1},                                            -- applySpellTag
})
-- A line of the mod's own that runs an existing vanilla body on the line's own rows (the
-- declarative form of a type handler writing the slot's spell_job):
SFSF.Spells.Register(247, { job = SFSF.Spells.GetJob(kGdSpellLinePain) })
                                      -- GetJob answers 14, the engine's Pain
SFSF.Buildings.Register(222, {        -- registerBuilding(222) + linkBuilding*Handler
    tags = {7},                       -- applyBuildingTag
    on_done = function(e) ... end,    -- linkBuildingDoneHandler (building.done, after)
    on_entry = function(e) return 1 end,  -- linkBuildingEntryHandler (0 refuses the worker)
})
```

A handler that **returns a number** is the SFSF shape: the on-hit/damage handlers return the new
damage, the enchant handler the weapon-enchant proc's chance on SFSF's 0..10000 scale (`10000` =
always procs; the engine rule, and SFSF's default handler, is `dex * 5 + int * 5 + 500`), the AI
handler the rank (0 refuses the cast), the entry handler accept/refuse. The enchant handler is
asked at the **weapon effect's roll** (`spells/damage.rs`, the engine's weapon-enchant tail), not at a
spell's resist roll. Writes queue and the sim applies them at a fixed point after the handler — a
read never sees a later write of the same call.

## 2. The spelljob slot

The `slot` table the job handlers receive (the twin of the `active_spell_list[i]` pointer +
`setXData`/`getXData`/`addToXData`):

| twin | engine (SFSF) |
|---|---|
| `slot.spell`, `slot.line`, `slot.index` | the slot's spell id, line, index |
| `slot.caster`, `slot.target` | `spell->source.entity_index`, `spell->target.entity_index` |
| `slot.tx`, `slot.ty` | the target position |
| `slot.x` | the slot's scratch (`SpellDataKey`), keyed 0..63 |
| `slot:GetX(n)` / `slot:SetX(n, v)` / `slot:AddX(n, d)` | `getXData` / `setXData` / `addToXData` (AddX returns the new value) |
| `slot:Arm(ticks)` | writing `to_do_count`; `(interval_ms * 10) / 1000` is the engine's formula |
| `slot:Done()` | `setEffectDone` (+ `removeDLLNode`, which the sim does) |
| `slot:Aggro()` | `figureAggro` |

The scratch keys are `0x80 + n` in the slot's spell data, saved with the spell table. The C++
examples keep state in the spell's target fields (controlled_summons' summon); ours go in a
scratch key instead (`Toolbox.SpawnUnit(unit, x, y, owner, key)` stores the new figure there). <!-- public-words: allow the SFSF API's own parameter name -->

## 3. The families (the section-1 table, compressed)

| SFSF | OpenForce |
|---|---|
| `getResourceSpellData` | `SFSF.Spell.Row(spell)` — `.params[0..9]`, `.mana`, `.line`, `.min_range`, `.max_range` |
| `getChanceToResistSpell` | `SFSF.Spell.ResistChance(caster, target, spell)` |
| `getRandom` | `Events.Random(100)` — the mod's own stream, never a sim stream |
| `figuresCheckHostile` / `isTargetable` | `SFSF.Toolbox.CheckHostile(a, b)` / `SFSF.Toolbox.IsTargetable(f)` |
| `dealDamage` | `SFSF.Toolbox.DealDamage(src, dst, amount, is_spell, is_ranged, extra)` - the toolbox handle is implicit; the last three are the engine's flags (1 = magic, 1 = a shot, 1 = a damage-over-time tick) |
| `hasSpellOnIt` / `getSpellIndexOfType` | `SFSF.Toolbox.HasSpellOnIt(f, line)` / `.GetSpellIndexOfType(f, line, except)` |
| `addSpellToFigure` / `removeSpellFromList` | `SFSF.Toolbox.AddSpellToFigure(spell, src, dst)` / `.EndSpell(slot)` |
| `addUnit` / `subMana` | `SFSF.Toolbox.SpawnUnit(unit, x, y, owner, key)` / `SFSF.Toolbox.SubMana(f, n)` | <!-- public-words: allow the SFSF API's own parameter name -->
| `getCurrentStat` / `getCurrentHealth` / ... | `SFSF.Figure.Stat(f, "strength" | "armor" | ...)` / `.Health(f)` / `.Mana(f)` / `.HealthPercent(f)` / `.IsAlive(f)` / `.Owner(f)` / `.Position(f)` | <!-- public-words: allow the SFSF API's own call name -->
| `isWarrior` (a plugin's own helper) | `SFSF.Figure.IsWarrior(f)` — a living figure of kind 9..=12 |
| `figureTeleportTo` (called by RVA in a plugin) | `SFSF.Figure.Teleport(f, x, y)` — the nearest free standing cell to the point (rings `{0, 10}`), job cancelled, idle |
| a monument walk (a plugin's own loop) | `SFSF.Monuments.Owned(player)` — `{object, x, y}` for the player's race monuments, slot order |
| `runepower_current += n` (a plugin's field write) | `SFSF.Player.RunePower(owner)` / `.AddRunePower(owner, n)` (capped at the maximum) | <!-- public-words: allow the SFSF API's own parameter name -->
| `addBonusMultToStatistic` (armor) | `SFSF.Figure.AddArmor(f, delta)` / `.SubArmor(f, delta)` (the twin removes what it added) |
| the iterator family (12 calls) | one `SFSF.Figures.InArea(x, y, radius)` returning the figure ids |
| `hasSpellTag` / building tags | `SFSF.Toolbox.HasSpellTag(line, tag)` / `.HasBuildingTag(kind, tag)` (the tags the registration declared) |
| `logDebug`/`Info`/`Warning` | `SFSF.Log.Info(text)` (and Warning/Debug) |
| `setBuildingXData`, effect records (`addEffect`, `setEffectXData`, `tryEndEffect`) | not bound yet — a `-- TODO` in the port |
| `getTargetsRectangle`, visuals (`addVisualEffect`) | not bound yet (the visual effects are the render side's) |
| `uiAPI` | not portable here (the widget classes are the original's) |

## 4. Rules that come with the port

- **Determinism**: the handlers run inside the sim's step at fixed points, in registration order
  (mods in load order); a handler never draws from a sim RNG stream (`Events.Random` is the
  mod's own), never reads a clock, and runs under an instruction budget of 100 000 steps.
- **A vanilla line needs `replace = 1`** and the replacement is per mod: declare the line in the
  manifest's `"claims"` (`docs/MODS.md` 4) so the mod list and the conflict report show it.
- **`job = <vanilla job id>` borrows an existing body** for a line of your own: the registration
  is the declarative form of SFSF's type handler writing the slot's `spell_job`, so the line runs
  the engine's handler with the row of whichever spell was cast — its own rows therefore carry
  the progression (the Pain body reads `params[0]`, the summon body `params[2]`, and
  `getLeveledSpellID` picks the row a figure's level meets). The ids are the
  engine's (Fire Burst 1, Healing 2, Pain 14, Summon 23, Thorns 51, …). Read one with
  `SFSF.Spells.GetJob(line)`: it answers the job the engine's AddSpell switch gives a vanilla line,
  0 for a line with none, and takes the original's own
  `kGdSpellLine*` constants (line 61 is `kGdSpellLineThornShieldDamage`). It reads the **vanilla**
  table: a mod's `Register` does not change the answer. The exe names no job ids (there is no
  `kGdSpellJob*`), so we define no such globals. SFSF has no Lua API, so there is nothing to
  clash with; in the original game `SFSF` is nil. A `job` registration
  takes no `on_type`/`on_tick`/`on_end` of its own, and re-pointing a line that already has a
  vanilla job needs `replace = 1`. Lines that merely add `on_hit`/`on_damage`/`enchant_chance`
  claim no job at all.
- **The four on-hit phases** fire at the same emission point in the order 1..4 (the engine's
  four phases are not all modelled); the `blow` field says melee/ranged, which replaces the
  C++'s `getTargetAction` checks. A spell blow that is also ranged reads `"spell"` (SFSF's
  `is_ranged` is the `DealDamage` flag, not part of the phase payload).
- **Queued writes land at the end of the tick's dispatch** — the C++'s mid-blow damage (the
  iceblade split, the arrow reflection) lands one fixed point later, in the same tick.
- ** Registrations are code, not save data**: on load the scripts run again in the same order.

## 5. The tool

```
sfkit sfsf-port --file <mod>.cpp --out target/
```

writes `<stem>_twin.lua` — the `Register` skeleton with the handler names in place and the
`api->` calls rewritten by the table above — and `<stem>_port.json`, the report: every rewritten
call, every handler link, and every **TODO** line (the struct-field accesses and the unbound
families). The tool translates only the mechanical part; the handler bodies are skeletons, and a
hand port finishes them against the tables on this page. Expect a port to be small: the
largest simple examples are 130-190 lines.

## 6. The twins (what already runs)

Every example whose behaviour the stages cover has a Lua twin under
`crates/sf-scriptapi/tests/sfsf_*.rs`, run headless against the corpus map: template,
persistent_damage, aoe_instant, aoe_persistent, controlled_summons, multiple_auras, iceblade,
heavy_strikes, simple_damage, rapid_fire, arrow_reflection, aoe_freeaim, rock_bullet_reim,
shield_wall, interference, dwarf_tower, orc_lumbermill, orc_quarry — **18 of the 19 examples**
(`scaling_towers` patches engine code by address, which a reimplementation has no equivalent of;
its feature — tower stat scaling — would be a sim rule).
