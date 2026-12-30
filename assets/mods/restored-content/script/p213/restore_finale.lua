-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "quest-book", platform 213 The Bone Temple (RESTORE-02-38).
--
-- The campaign's last quests are never closed: quest 1005 "The Final Battle" and its step 1010
-- (begun at script/p213/n0.lua:22 and script/p213/n10984.lua:275) and quests 1087 "In the
-- Shadow of the Phoenix" and 1096 (begun at script/p201/n0.lua:997 / script/p202/n0.lua:1484
-- and script/p213/n0.lua:359) have no `QuestSolve` in any shipped script - the extro cutscene
-- ends the game (`CGdsEndGame`, script/p213/n32592_CutsceneExtro.lua:160 and :269) with them
-- open in the book. Both extro variants set the global flag "g_P213_BelialNachHause"
-- (Belial is sent home, :106 and :215) as their last story state before the end.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the
-- platform's scripts) marks the four rows solved once that flag comes on: the session's last
-- autosave, written after the extro, holds a quest book without them open. Only the rows'
-- states change: a `QuestSolve` pays nothing (the quest table has no reward column and no
-- reward flag is raised here), no text is written, and nothing else reads the four rows.
--
-- A later `QuestBegin` of a step re-opens a solved parent (the engine's own rule). The quest
-- 1005 step begins that need a dialog cannot run after the flag (the extro cutscene holds the
-- player until `EndGame`). The one begin without a dialog is step 1007 (script/p213/n0.lua:78,
-- once, when a Mantis camp falls); the second event closes it and 1005 again should it come
-- after the flag, or be open still when the flag comes.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "g_P213_BelialNachHause", UpdateInterval = 10 },
	},
	Actions =
	{
		QuestSolve { QuestId = 1005 },
		QuestSolve { QuestId = 1010 },
		QuestSolve { QuestId = 1087 },
		QuestSolve { QuestId = 1096 },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "g_P213_BelialNachHause", UpdateInterval = 10 },
		QuestState { QuestId = 1007, State = StateActive },
	},
	Actions =
	{
		QuestSolve { QuestId = 1007 },
		QuestSolve { QuestId = 1005 },
	},
}

EndDefinition()

end
