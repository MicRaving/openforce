-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "skerg-path", platform 207 (RESTORE-02-9, RESTORE-02-32).
--
-- Quest 984 (a step under quest 981, the third fortress; it sends the player to a creature near
-- the caves) has a title and a text in the database, but no script begins or solves it. The
-- platform already puts Skerg (npc 10993) by the caves once the avatar has died twice in the
-- lever maze (the flag g_p207_Avatar_Tot), and his dialog offers the help for a price, setting
-- g_p207_Skerg_Hilf_Avatar. This add-on records the step: begun when Skerg appears, solved when
-- the help is agreed, unsolvable when the lever riddle (983) is solved first. Those three
-- triggers are our choice.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 983, State = StateActive, UpdateInterval = 10 },
		IsGlobalCounter { Name = "g_p207_Avatar_Tot", Value = 2, Operator = IsGreaterOrEqual, UpdateInterval = 10 },
		QuestState { QuestId = 984, State = StateUnknown },
		IsGlobalFlagFalse { Name = "g_p207_Skerg_Hilf_Avatar" },
	},
	Actions =
	{
		QuestBegin { QuestId = 984 },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 984, State = StateActive, UpdateInterval = 10 },
		IsGlobalFlagTrue { Name = "g_p207_Skerg_Hilf_Avatar", UpdateInterval = 10 },
	},
	Actions =
	{
		QuestSolve { QuestId = 984 },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 984, State = StateActive, UpdateInterval = 10 },
		QuestState { QuestId = 983, State = StateSolved, UpdateInterval = 10 },
		IsGlobalFlagFalse { Name = "g_p207_Skerg_Hilf_Avatar" },
	},
	Actions =
	{
		QuestChangeState { QuestId = 984, State = StateUnsolvable },
	},
}

EndDefinition()

end
