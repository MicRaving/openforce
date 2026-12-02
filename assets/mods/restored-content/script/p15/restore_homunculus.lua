-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "homunculus-233", platform 15 (RESTORE-02-4,
-- RESTORE-02-23).
--
-- The homunculus chain on the Howling Mounds: the sleeping creature (npc 3316) begins 183 and
-- 231, and its fourth answer sets Q183HomunculusAlive and solves 232 and 183, but no script
-- begins 233, so the chain's next step never opens; 234 has a begin (on picking up the Humming
-- Obsidian, item 2166) and no solver. The obsidian is dropped at 100 % by unit 720, a Dream
-- Thief, and no campaign map places it. The awake creature is npc 2480, placed as unit 964 and
-- spawned by its own SpawnOnlyWhen on Q183HomunculusAlive, and its reward flag Homunculus (300
-- XP and item 740 in the reward table) is paid by its third and fourth answers.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the platform's
-- scripts) fills the three gaps the data leaves, each as our choice: 233 begins when 232 is
-- solved; Q183HomunculusAwake is raised from Q183HomunculusAlive (the pair of flag names the
-- platform's own script waits for); one Dream Thief appears beside the cave when 233 opens, the
-- data's only source of the obsidian; 234 closes when the homunculus is won. Off, nothing runs.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

-- 232 is solved by the creature's own fourth answer without activating the next quest step, so
-- its step 233 is never begun.
OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 232, State = StateSolved },
		QuestState { QuestId = 233, State = StateUnknown },
	},
	Actions =
	{
		QuestBegin { QuestId = 233 },
	},
}

-- The name pair: the creature's dialog sets Q183HomunculusAlive, while the platform waits for
-- Q183HomunculusAwake to change the creature to the awake model (unit 964).
OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "Q183HomunculusAlive", UpdateInterval = 10 },
		IsGlobalFlagFalse { Name = "Q183HomunculusAwake" },
	},
	Actions =
	{
		SetGlobalFlagTrue { Name = "Q183HomunculusAwake" },
	},
}

-- The Humming Obsidian's only source: one Dream Thief (unit 720, npc 0) by the cave, so the
-- chain's own obsidian event can begin 234.
OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 233, State = StateActive, UpdateInterval = 10 },
		IsGlobalFlagFalse { Name = "TraumdiebP15Spawned" },
	},
	Actions =
	{
		Spawn { X = 204, Y = 330, NpcId = 0, UnitId = 720 },
		SetGlobalFlagTrue { Name = "TraumdiebP15Spawned" },
	},
}

-- 234 has no solver in any script; it closes on the reward the awakened creature already pays.
OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 234, State = StateActive, UpdateInterval = 10 },
		IsRewardFlagTrue { Name = "Homunculus", UpdateInterval = 10 },
	},
	Actions =
	{
		QuestSolve { QuestId = 234 },
	},
}

EndDefinition()

end
