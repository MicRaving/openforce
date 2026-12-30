-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "lost-rewards", platform 16 Whisper (RESTORE-02-37).
--
-- Two of the Whisper (the whispering city's) item rewards are raised under a misspelled name:
-- the platform script raises "FluesterndeStadt1Item2" and "FluesterndeStadt1Item3"
-- (script/p16/n0.lua:172 and :185) while the reward table keys the rows
-- "FluesterndeStadt2Item2" and "FluesterndeStadt3Item3" (GdsQuestRewards.lua:257-258, 250 XP
-- each). The names are exact variable keys (the helpers compose "gr" .. Name,
-- GdsVariables.lua:17-19), so the two rows never fire: 500 XP are lost.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the
-- platform's scripts) raises the correctly spelled flag when the misspelled one comes on, so
-- the platform's own reward system pays its own row, once each. Each correct twin is raised
-- nowhere else in the shipped scripts, so nothing pays twice.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "FluesterndeStadt1Item2", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "FluesterndeStadt2Item2" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "FluesterndeStadt1Item3", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "FluesterndeStadt3Item3" },
	},
}

EndDefinition()

end
