-- ai_change_goal.scn: one event, in the form of a map's own script. Clan 4 is the third creep camp of
-- a coop map (the camps are the clans from 2 on); goal 8 is the defensive goal of a free game's camp,
-- where the map's spawn script gives every camp the attacking one, 7.
function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)

	BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)

	OnOneTimeEvent
	{
		Conditions = {},
		Actions =
		{
			ChangeGoal{Clan = 4, Goal = 8},
		},
	}

	EndDefinition()

end
