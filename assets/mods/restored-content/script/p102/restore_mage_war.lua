-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "mage-war", platform 102 (RESTORE-02-9, RESTORE-02-31).
--
-- Quest 740 (a step under quest 633, the three magicians) has a title and a text in the
-- database, but no script begins or solves it. The platform's own events carry the whole fight
-- it describes: handing the fetish over solves 643, sets P102_PlayerJoinsMageN and makes the two
-- other mages attack, and P102_MageNWonWar comes on when both rivals are dead and the player's
-- mage lives. The reward is paid by that mage's own dialog. This add-on only records the step:
-- begun when 643 is solved, solved when the chosen mage wins, unsolvable when he dies (our
-- choice).

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 643, State = StateSolved, UpdateInterval = 10 },
		QuestState { QuestId = 740, State = StateUnknown },
		IsGlobalFlagFalse { Name = "P102_Mage1WonWar" },
		IsGlobalFlagFalse { Name = "P102_Mage2WonWar" },
		IsGlobalFlagFalse { Name = "P102_Mage3WonWar" },
	},
	Actions =
	{
		QuestBegin { QuestId = 740 },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 740, State = StateActive, UpdateInterval = 10 },
		ODER
		(
			IsGlobalFlagTrue { Name = "P102_Mage1WonWar", UpdateInterval = 10 },
			IsGlobalFlagTrue { Name = "P102_Mage2WonWar", UpdateInterval = 10 },
			IsGlobalFlagTrue { Name = "P102_Mage3WonWar", UpdateInterval = 10 }
		),
	},
	Actions =
	{
		QuestSolve { QuestId = 740 },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 740, State = StateActive, UpdateInterval = 10 },
		IsGlobalFlagTrue { Name = "P102_PlayerJoinsMage1", UpdateInterval = 10 },
		Negated(FigureAlive { NpcId = 6968, UpdateInterval = 10 }),
	},
	Actions =
	{
		QuestChangeState { QuestId = 740, State = StateUnsolvable },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 740, State = StateActive, UpdateInterval = 10 },
		IsGlobalFlagTrue { Name = "P102_PlayerJoinsMage2", UpdateInterval = 10 },
		Negated(FigureAlive { NpcId = 6969, UpdateInterval = 10 }),
	},
	Actions =
	{
		QuestChangeState { QuestId = 740, State = StateUnsolvable },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 740, State = StateActive, UpdateInterval = 10 },
		IsGlobalFlagTrue { Name = "P102_PlayerJoinsMage3", UpdateInterval = 10 },
		Negated(FigureAlive { NpcId = 6970, UpdateInterval = 10 }),
	},
	Actions =
	{
		QuestChangeState { QuestId = 740, State = StateUnsolvable },
	},
}

EndDefinition()

end
