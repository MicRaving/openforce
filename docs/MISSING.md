# What is still missing

OpenForce plays the three campaigns, the free game and skirmishes end to end. The list below names
what is not finished yet, or still differs from the original, in plain words. It changes as the
work lands; the changelog says what each release brought closer.

## Gameplay

- A hut's quest character can outlive the hut it belongs to.
- The hover box drawn for a figure can hide a broken pick box, so an aimed click lands beside it.
- The hero panel can leave a stale box behind after some key presses.
- Whether the original applies a save's statistics record when it loads is unconfirmed.
- A window left open does not always redraw correctly after a save is loaded.
- A multiplayer game never says that a player has left, and says that another player was defeated only when your own game ends.

## Campaigns

- A cutscene's lines can begin one tick early or late compared with the original.
- The intro's first conversion still takes about 47 seconds; it now starts at the campaign click and runs while the character is created, so a fast start can still wait for it.

## Multiplayer

- The LAN server browser lists the games it finds (name, map and difficulty, players, ping, the version mark and a password lock); the original's sortable headers and its online lobby are not reproduced, and the original's internet service no longer exists. A game over the internet is joined with the host's join code.
- Play across the internet has not been tried; the proof is two windows on one machine.

## Editor

- A copied building cannot be built in a match, and a race's build plan cannot be made yet.
- A mod whose scripts ship only compiled cannot be migrated to the new Lua; source scripts are converted.

## Graphics

- The Surface relief setting changes nothing yet: the setup does not make the files it draws.
- A ready-made pack of the high-detail figures for Extreme model quality is not published; the setup builds them from your game files.
- The original's own terrain level-of-detail scheme is not reproduced (no building or figure LOD exists in the engine).
- Building and figure shadows and the terrain's texture repeat are incomplete.
- The per-part LakeWave effect the lake's bump window plays is not drawn.
- One map (Shiel) shows a distorted ground with white covers that has not been reproduced.
- High-resolution hair can look perforated at the strand edges, and a few slivers remain at the parting of a modelled face.
- A high-resolution model's load still hitches, and walls can show streaks.
- The camera's eye smoothing on sloped ground, the third-person pivot and the terrain average around the focus are incomplete.
- Loading a large saved game with high-resolution textures takes about 15 seconds, and it can use about 4 GB of memory.
- At 4K the cloth physics option still costs noticeable frame time close up; figures that are small or out of sight no longer pay for it.

## Sound

- The ambient one-shots are picked per landscape block rather than per region of the map: two disjoint regions of one landscape sound are one block in ours.
- A cutscene's audio runs through a second mixer and can contend with the game's.
