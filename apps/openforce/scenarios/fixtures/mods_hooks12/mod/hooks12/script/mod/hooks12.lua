-- modhooks12: the sample mod's entry script (sfmod.json "scripts"). It runs once at the
-- platform load, after the map's own scripts; the scenario reads the global flag it sets.
GdsMain:SetVariableInt("gfModHooks12Loaded", GlobalVariable, 1)
SFSF.Log.Info("modhooks12 sample script loaded")
