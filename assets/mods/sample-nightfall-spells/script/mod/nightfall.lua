-- SPDX-License-Identifier: GPL-3.0-or-later
--
-- Nightfall spells (sample) - the behaviour half of assets/mods/sample-nightfall-spells.
--
-- Written for OpenForce's SFSF-shaped Lua surface (docs/SFSF-PORTING.md): one registration per
-- spell line, the handlers the framework calls, and the sim's own actions for the writes. The
-- rows are the mod's `data/2002.json` and `data/2054.json`; the buildings are its SFSF JSON.
--
-- The dialect is the engine's Lua 4, which the official scripts and every mod event script run
-- in: no true/false (use 1/0), getn(t) for #t, floor and abs are globals, `local` works inside
-- one function but a function cannot capture a local from an outer scope.
--
-- This file is the manifest's `scripts` entry ("platform": "*"): it runs once at every platform
-- load, after the platform's own scripts and before the first tick's dispatch
-- (docs/spec/EVENTS-01.md 4.9). Registrations are code, not save data: the file runs again on
-- every load, in the same order, and a line registered twice is claimed once (the first
-- registration wins, docs/SFSF-PORTING.md 4).
--
-- The four lines 243..246 are free in the shipped GameData.cff (2054 has no row above 242 and
-- no 2002 row names them). Line 242 is *not* taken by this sample: it carries an empty
-- placeholder row and one spell row (3548) already, so its behaviour is the shipped game's.
-- Lines 247..249 (the orbs' own lines, below) are free for the same reason. Every line the
-- sample registers is its own: none of them borrows a *shipped* line, and none re-points one.

-- 243 Sweeping Strikes - a self-buff (the row casts on its caster) that lasts params[0] ms.
-- While it runs, each melee blow of the caster also strikes every hostile in the eight cells
-- around the blow's target for params[1] percent of the blow.
--
-- The C++ framework's version walked the world's nine cell offsets of the target; our surface
-- has one area query (Figures.InArea, a radius in cells), so this asks for radius 2 and keeps
-- the cells whose offset from the target is at most 1 on both axes - the same nine cells.
SFSF.Spells.Register(243, {
    id = "sample-nightfall-spells",
    on_type = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        slot:SetX(1, 0)
        -- Arm counts ticks; 10 ticks are one second, as the porting table's formula states.
        slot:Arm(floor(row.params[0] * 10 / 1000))
    end,
    on_tick = function(slot)
        -- The buff's time is up (the only thing that ends it).
        slot:Done()
    end,
    on_hit = {
        [4] = function(e)
            if e.blow ~= "melee" or e.damage == 0 then
                return e.damage
            end
            local idx = SFSF.Toolbox.GetSpellIndexOfType(e.attacker, 243, 0)
            if idx == 0 then
                return e.damage
            end
            local row = SFSF.Spell.Row(SFSF.Toolbox.SpellOfSlot(idx))
            local cleave = floor(row.params[1] * e.damage / 100)
            if cleave == 0 then
                return e.damage
            end
            local at = SFSF.Figure.Position(e.target)
            local around = SFSF.Figures.InArea(at.x, at.y, 2)
            for i = 1, getn(around) do
                local f = around[i]
                local there = SFSF.Figure.Position(f)
                if f ~= e.target and f ~= e.attacker
                   and abs(there.x - at.x) <= 1 and abs(there.y - at.y) <= 1
                   and SFSF.Toolbox.CheckHostile(e.attacker, f) == 1
                   and SFSF.Toolbox.IsTargetable(f) == 1 then
                    -- 0, 0, 0: a physical melee blow (the framework's dealDamage flags are
                    -- is_spell, is_ranged, extra - all three spelled out here).
                    SFSF.Toolbox.DealDamage(e.attacker, f, cleave, 0, 0, 0)
                end
            end
            return e.damage
        end,
    },
})

-- 244 Thorn Armament - an aura on the caster. It stays while the caster has at least params[0]
-- mana (checked every ten ticks); each of the caster's melee blows spends params[0] mana and
-- casts the sub-spell params[1] at the blow's target. Short of mana, the aura ends.
--
-- The mana check uses the figureAPI's current mana (figures/damage reads); SubMana and
-- AddSpellToFigure are the toolbox's writes and apply at the end of the tick's dispatch.
SFSF.Spells.Register(244, {
    id = "sample-nightfall-spells",
    tags = { 1 },
    on_type = function(slot)
        slot:SetX(1, 0)
        slot:Arm(10)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        if SFSF.Figure.Mana(slot.caster) < row.params[0] then
            slot:Done()
            return
        end
        slot:Arm(10)
    end,
    on_hit = {
        [2] = function(e)
            if e.blow ~= "melee" or e.damage == 0 then
                return e.damage
            end
            local idx = SFSF.Toolbox.GetSpellIndexOfType(e.attacker, 244, 0)
            if idx == 0 then
                return e.damage
            end
            local row = SFSF.Spell.Row(SFSF.Toolbox.SpellOfSlot(idx))
            if SFSF.Figure.Mana(e.attacker) < row.params[0] then
                SFSF.Toolbox.EndSpell(idx)
            else
                SFSF.Toolbox.SubMana(e.attacker, row.params[0])
                SFSF.Toolbox.AddSpellToFigure(row.params[1], e.attacker, e.target)
            end
            return e.damage
        end,
    },
})

-- 245 Mass Recall - the army answers the caster. For every race monument the caster's owner
-- holds, every living warrior of that owner within params[0] cells of it (at most params[1],
-- each figure once) is put on a free standing cell by the caster.
--
-- The engine reads behind the calls: Monuments.Owned is a race-monument walk (a bindstone and
-- the hero monument answer no race), IsWarrior is the kind byte 9..=12 test at 0x005C1510, and
-- Figure.Teleport is the engine's placement search 0x0074E9A0 (the nearest free cell, rings
-- 0 and 10, the figure's job cancelled). The C++ framework called figureTeleportTo by address;
-- the surface carries the same search as a sim action.
SFSF.Spells.Register(245, {
    id = "sample-nightfall-spells",
    on_type = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local owner = SFSF.Figure.Owner(slot.caster)
        local at = SFSF.Figure.Position(slot.caster)
        local monuments = SFSF.Monuments.Owned(owner)
        local taken = {}
        local sent = 0
        for m = 1, getn(monuments) do
            local near = SFSF.Figures.InArea(monuments[m].x, monuments[m].y, row.params[0])
            for i = 1, getn(near) do
                local f = near[i]
                if sent < row.params[1] and f ~= slot.caster and taken[f] == nil
                   and SFSF.Figure.Owner(f) == owner
                   and SFSF.Figure.IsWarrior(f) == 1 then
                    taken[f] = 1
                    SFSF.Figure.Teleport(f, at.x, at.y)
                    sent = sent + 1
                end
            end
        end
        SFSF.Log.Info("mass recall: " .. sent .. " warrior(s) to the caster")
        slot:Done()
    end,
})

-- 246 Empower Rune - the caster pays all its mana at once; then params[0] rune power is added to
-- its owner every params[1] ms, params[2] times.
--
-- The engine's adder is 0x006A2AD0 (capped at the maximum); the surface exposes it as
-- Player.AddRunePower. The scratch key counts the steps, as the framework's addToXData did.
SFSF.Spells.Register(246, {
    id = "sample-nightfall-spells",
    on_type = function(slot)
        slot:SetX(1, 0)
        slot:Arm(0)
    end,
    on_tick = function(slot)
        local row = SFSF.Spell.Row(slot.spell)
        local step = slot:AddX(1, 1)
        if step == 1 then
            -- The whole current mana, read before the write lands.
            SFSF.Toolbox.SubMana(slot.caster, SFSF.Figure.Mana(slot.caster))
        end
        if step <= row.params[2] then
            SFSF.Player.AddRunePower(SFSF.Figure.Owner(slot.caster), row.params[0])
            slot:Arm(floor(row.params[1] * 10 / 1000))
        else
            slot:Done()
        end
    end,
})

-- 247/248/249 Orb of Pain, Orb of Thorns, Thorn Burst - own lines that borrow a vanilla job.
--
-- `job = <id>` is the SFSF shape of "my line runs the engine's body": the framework's type
-- handler wrote the slot's `spell_job`, our registration names the job instead
-- (docs/SFSF-PORTING.md 1, spec SPELL-01-41). The number is not typed in:
-- `SFSF.Spells.GetJob(line)` reads it from the engine's own switch for a vanilla line, named with
-- the engine's `kGdSpellLine*` constant. Pain (line 18) gives job 14 (0x007418C0: a bolt for
-- params[0]) and line 61 (kGdSpellLineThornShieldDamage) gives job 51, Thorns; the rows in
-- data/2002.json are ours, so the sample's rows carry the progression
-- and the engine's body reads whichever row was cast. Line 247 also ships a rank-3 row (9015)
-- and a rank-5 row (9016): the engine's lookup (getLeveledSpellID, 0x0066DE20) picks the
-- highest row within the figure's rank (the level table's AbilityMax: 3 at level 5, 5 at
-- level 10), so one line grows 1..20 without touching a shipped line.
--
-- This registration also answers the weapon-enchant proc roll (linkEnchantChanceHandler, the
-- tail of 0x006E0B00). The engine's own chance is dex * 5 + int * 5 + 500 on a 0..10000 scale;
-- the mod's orbs always proc, and any other enchant keeps the engine's number (the handler is
-- asked for every weapon effect, so it must pass the others through).
SFSF.Spells.Register(247, {
    id = "sample-nightfall-spells",
    job = SFSF.Spells.GetJob(kGdSpellLinePain),
    enchant_chance = function(e)
        if e.line == 247 or e.line == 248 then
            return 10000
        end
        return e.chance
    end,
})

SFSF.Spells.Register(248, {
    id = "sample-nightfall-spells",
    job = SFSF.Spells.GetJob(kGdSpellLineThornShieldDamage),
})

SFSF.Spells.Register(249, {
    id = "sample-nightfall-spells",
    job = SFSF.Spells.GetJob(kGdSpellLinePain),
})
