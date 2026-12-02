-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "fixed-flags", platform 111 (RESTORE-01-3).
--
-- The platform's own script tests one spelling of the "camps destroyed" flag (the word with an
-- o-umlaut, stored as a Latin-1 byte) in the four obelisk events and sets another spelling (the
-- umlaut written as "oe") when all four camps are out. The two spellings name one flag; nothing
-- sets the first, so the four obelisk events never see the camps as destroyed. This add-on
-- definition (our own code, run as a machine of a private npc id after the platform's scripts)
-- raises the umlaut spelling when the ASCII one comes on.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "SpawnCampsZerstoertP111", UpdateInterval = 10 },
	},
	Actions =
	{
		-- \246 is the Latin-1 byte of the o-umlaut, as the original file spells it.
		SetGlobalFlagTrue { Name = "SpawnCampsZerst\246rtP111" },
	},
}

EndDefinition()

end
