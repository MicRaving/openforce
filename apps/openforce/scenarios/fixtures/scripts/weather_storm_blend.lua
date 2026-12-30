-- weather_activate.scn: the call a map's or a mod's script makes. `AtmoWeather(weather, time)` of the
-- console's ConWeatherInit.lua is `Atmosphere:WeatherActivate(weather, time or 0, 1)`.
function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)
	Atmosphere:WeatherActivate(2, 1, 1)
	BeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)
	EndDefinition()
end
