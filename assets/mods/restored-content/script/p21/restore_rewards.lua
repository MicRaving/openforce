-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "lost-rewards", platform 21 Farlorn's Hope (RESTORE-02-37).
--
-- The shard-plate reward is raised under a misspelled name: the menhir dialog raises
-- "ShardAutum" (script/p21/n3841.lua:60) while the reward table keys the row "ShardAutumn"
-- (GdsQuestRewards.lua:310, 400 XP). The names are exact variable keys (the helpers compose
-- "gr" .. Name, GdsVariables.lua:17-19), so the row never fires: 400 XP are lost.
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
		IsRewardFlagTrue { Name = "ShardAutum", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "ShardAutumn" },
	},
}

EndDefinition()

end
