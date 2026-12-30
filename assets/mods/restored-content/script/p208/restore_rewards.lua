-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "lost-rewards", platform 208 Blazing Stones (RESTORE-02-37).
--
-- Twelve of the platform's reward flags are raised under a misspelled name and so pay nothing:
-- the five princess rescues and the seven wolf camps carry a trailing space in their
-- `SetRewardFlagTrue` calls (script/p208/n9500.lua:93, n9499.lua:90, n9498.lua:93, n9497.lua:92,
-- n9496.lua:92 and n0.lua:375, :391, :407, :423, :439, :455, :471), while the reward table's rows
-- (GdsQuestRewards.lua, QuestRewardsP208, lines 688-699) are keyed without it. The names are
-- exact variable keys (the helpers compose "gr" .. Name, GdsVariables.lua:17-19, and the engine
-- compares variable names as strings), so the rows never fire: 32,500 XP are lost.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the
-- platform's scripts) raises the correctly spelled flag when the misspelled one comes on, so
-- the platform's own reward system pays its own row - the table's XP, once each (the reward
-- events latch, and a repeated raise of either spelling is idempotent). Each correct twin is
-- raised nowhere else in the shipped scripts, so nothing pays twice.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Prinzessin1Befreit ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Prinzessin1Befreit" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Prinzessin2Befreit ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Prinzessin2Befreit" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Prinzessin3Befreit ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Prinzessin3Befreit" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Prinzessin4Befreit ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Prinzessin4Befreit" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Prinzessin5Befreit ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Prinzessin5Befreit" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp1Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp1Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp2Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp2Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp3Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp3Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp4Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp4Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp5Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp5Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp6Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp6Zerstoert" },
	},
}

OnOneTimeEvent
{
	Conditions =
	{
		IsRewardFlagTrue { Name = "Wolfcamp7Zerstoert ", UpdateInterval = 10 },
	},
	Actions =
	{
		SetRewardFlagTrue { Name = "Wolfcamp7Zerstoert" },
	},
}

EndDefinition()

end
