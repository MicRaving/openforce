-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "coldmark-lore", platform 10 (RESTORE-02-3,
-- RESTORE-02-22).
--
-- Skarvig Ironbeard (npc 2177, Southern Windwalls) has a conversation answer about the Coldmark
-- (answer 22) that is offered only under the player flag "Q139ColdmarkInfoGiven" while quest 139
-- is active; the platform mirrors that flag into Q139ColdmarkQuestion with a toggle event. No
-- script of the platform sets the flag, so the answer is unreachable. Which event tells the
-- player about the Coldmark is not recorded anywhere; this add-on definition (our own code, run
-- as a machine of a private npc id after the platform's scripts) chooses the quest's own
-- beginning as that moment. Off, nothing runs and the flag stays unset as the original leaves it.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		QuestState { QuestId = 139, State = StateActive, UpdateInterval = 10 },
		IsPlayerFlagFalse { Name = "Q139ColdmarkInfoGiven" },
	},
	Actions =
	{
		SetPlayerFlagTrue { Name = "Q139ColdmarkInfoGiven" },
	},
}

EndDefinition()

end
