# What is still missing

OpenForce plays the three campaigns, the free game and skirmishes end to end. The list below names
what is not finished yet, or still differs from the original, in plain words. It changes as the
work lands; the changelog says what each release brought closer.

## Gameplay

- A hut's quest character can outlive the hut it belongs to.
- Healing at a food store and a monument's own regeneration follow no known rule yet.
- The hover box drawn for a figure can hide a broken pick box, so an aimed click lands beside it.
- The hero panel can leave a stale box behind after some key presses.
- Whether the original applies a save's statistics record when it loads is unconfirmed.
- A save and load across the Shiel maps with a window open has not been made to work yet.
- A monument's saved slots do not record which cells they occupy, as the original's do.
- The messages shown when a team is defeated are not all the original's.

## Campaigns

- The hero board's drop rules are not exact: which items the board takes and whose slot rule applies are still read only approximately.
- A cutscene's lines can begin one tick early or late compared with the original.
- The first cutscene conversion is slow: the intro is prefetched on first use and takes about 47 seconds.

## Multiplayer

- The original's server browser and join screen are not reproduced: games are hosted and joined by address.
- The in-game player list lacks its race icons, and the team chat is not complete.
- Play across the internet has not been tried; the proof is two windows on one machine.

## Editor

- A copied building cannot be built in a match, and a race's build plan cannot be made yet.
- A campaign's extra map and link buttons sit below the fold at a small window size.
- A mod whose scripts ship only compiled cannot be migrated to the new Lua; source scripts are converted.

## Graphics

- The shock wave's push on plants and rain falls short: its reach is counted in ground cells but applied as world distance.
- Effect meshes cast no shadows and take no fog.
- The original's own level-of-detail scheme is not reproduced.
- Building and figure shadows and the terrain's texture repeat are incomplete.
- A second water pass the original draws at half the fog colour is missing, and the lit water has not been seen in a capture.
- A map's climate does not yet choose its figures' cold or warm clothing.
- The ground reads flatter and brighter than the original's.
- One map (Shiel) shows a distorted ground with white covers that has not been reproduced.
- High-resolution hair can look perforated at the strand edges, and a few slivers remain at the parting of a modelled face.
- A high-resolution model's load still hitches, and walls can show streaks.
- The camera's eye smoothing on sloped ground, the third-person pivot and the terrain average around the focus are incomplete.
- The minimap and the interface still cost more frame time than they should in busy scenes, and a large high-resolution map can take about 20 seconds to load and use about 3.5 GB of memory.

## Sound

- The ambient one-shots are picked per category rather than per region of the map.
- A cutscene's audio runs through a second mixer and can contend with the game's.
- A refused equip gives no error sound.
