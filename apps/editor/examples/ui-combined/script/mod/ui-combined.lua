-- ui-combined: the Lua handlers the combined UI's document names (ui/screens.json).
-- Every scripted button of the document names one of these functions. They run in the mod's
-- own sandbox, like every mod script, and under the same instruction budget as an event
-- handler. The HUD's buttons are the game's own actions (the document's `action`), so none of
-- them needs a handler; the menus' buttons name these.
ui = {}

function ui.continue()
    return "Continue the latest save"
end

function ui.campaigns()
    return "Campaigns"
end

function ui.freegame()
    return "Free game"
end

function ui.custom()
    return "Custom campaigns"
end

function ui.load()
    return "Load game"
end

function ui.settings()
    return "Settings"
end

function ui.credits()
    return "Credits"
end

function ui.exit()
    return "Exit"
end

function ui.resume()
    return "Resume"
end

function ui.save()
    return "Save game"
end

function ui.statistics()
    return "Statistics"
end

function ui.idle()
    GdsMain:SetVariableInt("gfUiIdleRan", GlobalVariable, 1)
    return "Idle worker"
end

function ui.army()
    GdsMain:SetVariableInt("gfUiArmyRan", GlobalVariable, 1)
    return "Army"
end

function ui.mainmenu()
    return "Main menu"
end

function ui.quit()
    return "Quit"
end
