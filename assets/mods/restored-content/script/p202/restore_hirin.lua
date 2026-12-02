-- SPDX-License-Identifier: GPL-3.0-or-later
-- restored-content, layer "hirin-epilogue", platform 202 (RESTORE-02-1,
-- RESTORE-02-20).
--
-- Hirin, the Messenger of the Gods (npc 11083, City of Souls), carries the closing exchange of
-- the Ereon story: answers 33-37, offered only under the flag "g_213EreonFree", which his own
-- dialog tests many times and no script of the game ever sets. The flag's name pair is the one
-- the Bone Temple's finale sets when Darius is freed: "g_P213_DariusFrei". This add-on
-- definition (our own code, run as a machine of a private npc id after the platform's scripts)
-- raises the epilogue's flag once that finale has been played. With the layer off nothing runs;
-- the flag was set by no script, so the campaign is the original's.

function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

OnOneTimeEvent
{
	Conditions =
	{
		IsGlobalFlagTrue { Name = "g_P213_DariusFrei", UpdateInterval = 10 },
		IsGlobalFlagFalse { Name = "g_213EreonFree" },
	},
	Actions =
	{
		SetGlobalFlagTrue { Name = "g_213EreonFree" },
	},
}

-- The end of the scene. Hirin's last line hands the player a thanks from the gods, and the
-- closing answer ends the talk (the designers left only a placeholder npc flag for despawning
-- him, which nothing reads). The thanks are experience, once (our choice); Hirin stays where he
-- stands. The npc flag belongs to Hirin's own machine, so the condition is built under his npc
-- id.
local OwnNpcId = NpcId
NpcId = 11083
local HirinHasSaidFarewell = IsNpcFlagTrue { Name = "TBD_InsertHirinDespawnStuffHere", UpdateInterval = 10 }
NpcId = OwnNpcId

OnOneTimeEvent
{
	Conditions =
	{
		HirinHasSaidFarewell,
		IsGlobalFlagFalse { Name = "RestoredHirinThanks" },
	},
	Actions =
	{
		TransferXP { XP = 500, Flag = Give },
		SetGlobalFlagTrue { Name = "RestoredHirinThanks" },
	},
}

EndDefinition()

end
