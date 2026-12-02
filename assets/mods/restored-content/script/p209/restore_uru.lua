-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "uru-ereon", platform 209 (RESTORE-02-2,
-- RESTORE-02-21).
--
-- Uru's answer 105, in which the player asks whether Darius is Ereon's guardian, is offered only
-- under "g_sP209EreonTold" (tested in every branch of the earlier answer), a flag no script
-- sets; its sibling g_sP209ClockworkTold is set by his dialog. The flag means the player knows
-- Darius is Ereon's guardian - the knowledge the Bone Temple's finale creates. This add-on
-- definition (our own code, run as a machine of a private npc id after the platform's scripts)
-- raises it once that finale has been played. Off, the flag is written by no script, so the
-- campaign is the original's.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "g_P213_DariusFrei", UpdateInterval = 10 },
		IsGlobalFlagFalse { Name = "g_sP209EreonTold" },
	},
	Actions =
	{
		SetGlobalFlagTrue { Name = "g_sP209EreonTold" },
	},
}

EndDefinition()

end
