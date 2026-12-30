-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "lost-rewards", platform 32 Sharrowdale (RESTORE-02-37).
--
-- The gate-circle reward is raised under a misspelled name: the Soulforger gate dialog raises
-- "KreisSchluss2Tor3" (script/p32/n4651.lua:73) while the reward table keys the row
-- "KreisSchluss3Tor3" (GdsQuestRewards.lua:373, 2,000 XP). The names are exact variable keys
-- (the helpers compose "gr" .. Name, GdsVariables.lua:17-19), so the row never fires: 2,000 XP
-- are lost.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the
-- platform's scripts) raises the correctly spelled flag when the misspelled one comes on, so
-- the platform's own reward system pays its own row, once. The correct twin is raised nowhere
-- else in the shipped scripts, so nothing pays twice.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "KreisSchluss2Tor3", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "KreisSchluss3Tor3" },
	},
}

EndDefinition()

end
