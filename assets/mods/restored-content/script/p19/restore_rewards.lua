-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "lost-rewards", platform 19 Mulandir (RESTORE-02-37).
--
-- Three of the phoenix-shard rewards are raised under a misspelled name: the shard events raise
-- "DerPhoenix2Splitter2", "DerPhoenix2Splitter3" and "DerPhoenix2Splitter4"
-- (script/p19/n2850.lua:7677, :7723, :7769) while the reward table keys the rows
-- "DerPhoenix3Splitter2", "DerPhoenix4Splitter3" and "DerPhoenix5Splitter4"
-- (GdsQuestRewards.lua:288-290, 800 XP each) - the designer incremented the prefix, the script
-- kept the first shard's. The names are exact variable keys (the helpers compose "gr" .. Name,
-- GdsVariables.lua:17-19), so the three rows never fire: 2,400 XP are lost. The first shard's
-- flag ("DerPhoenix2Splitter1") is spelled as its row and pays as shipped.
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
		IsRewardFlagTrue { Name = "DerPhoenix2Splitter2", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "DerPhoenix3Splitter2" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "DerPhoenix2Splitter3", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "DerPhoenix4Splitter3" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "DerPhoenix2Splitter4", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "DerPhoenix5Splitter4" },
	},
}

EndDefinition()

end
