-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "dwarf-traders", platform 21 (RESTORE-02-19,
-- RESTORE-02-29).
--
-- The merchant table gives these dwarf traders a full stock (chunk 2041/2042), but no map places
-- them and no script spawns them. A unit of chunk 2041 trades when clicked, so a placement is
-- all they need. The spot beside the people they trade among is our choice.
--
-- This add-on definition (our own code, run as a machine of a private npc id after the platform's
-- scripts) spawns them once. Off, nothing runs.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagFalse { Name = "RestoredTradersP21" },
	},
	Actions =
	{
		-- Bo Fellgard
		Spawn { X = 292, Y = 207, NpcId = 0, UnitId = 990 },
		-- Sandric Uthargand
		Spawn { X = 301, Y = 209, NpcId = 0, UnitId = 991 },
		SetGlobalFlagTrue { Name = "RestoredTradersP21" },
	},
}

EndDefinition()

end
