# What is still missing

OpenForce plays the three campaigns, the free game and skirmishes end to end. The list below names
what is not finished yet, or still differs from the original, in plain words. It changes as the
work lands; the changelog says what each release brought closer.

## Gameplay

- The Linux and macOS packages build, but the game has not been played on either system yet.
- Dynamic buildings is on by default. The frame when a building starts can hitch briefly and it can use more graphics memory; switch it off on the Graphics page for the original's short rise from the ground.

## Campaigns

- Cutscene speech lines can end a tick earlier or later than in the original, although the opening's lines all start on the same tick as the original.
- The first conversion of a campaign intro takes about 47 seconds; it starts when the campaign is chosen and runs while the character is created, so a very fast start can still wait for it.

## Multiplayer

- The original's online lobby and its internet service are not reproduced; games over the internet use the host's join code. The LAN browser has the original's grid, status marks, scroll bar and name order.
- Play across two real PCs (LAN or internet) has not been tried; the proofs are loopback and two windows on one machine.
- Closing the window in a LAN game should say goodbye at once, but that is unproven in a real LAN game.
- When players join over LAN with different gameplay mods or options, the join warning lists the differences, but the options are not carried over; set them alike.

## Editor

- A copied building still takes its resource and workplace roles from the nearest shipped building; it cannot bring its own roles yet.
- The editor converts source scripts to the new Lua; a mod shipped only as compiled scripts cannot be converted there yet.
- The setup's mod browser has no public mod repository yet; add mods as files in the mods folder for now.

## Graphics

- Surface relief needs relief maps that come with an HD texture pack; the setup does not make them, so with a pack that lacks them the setting changes nothing.
- The new ready-made HD texture pack and a ready-made high-detail figure pack for Extreme model quality are not part of this release; the setup builds HD textures and figures from your own game files.
- The setup does not yet fetch the extra asset packs from Steam Workshop.
- The original's terrain level-of-detail scheme, including distant texture repeat, is not reproduced; buildings and figures have no level-of-detail models in the original.
- The per-part lake wave effect the original plays on lakes is not drawn.
- One map (Shiel) has shown a distorted ground with white covers that has not been reproduced.
- High-resolution hair can look perforated at the strand edges, and a few slivers remain at the parting of a modelled face.
- A high-resolution model that appears during play can hitch while its files load, and at Surface relief High some rocky ground can show streaky highlights.
- Loading the largest maps and saved games still takes several seconds, and a large saved game can use several gigabytes of memory.
- At 4K the cloth physics option still costs noticeable frame time close up; figures that are small or out of sight no longer pay for it.
- Some shadow and effect details are missing: arrow shadows, script effects on map objects and the fog around particle billboards. At Lighting Extreme a swaying tree's shadow can trail the tree slightly in a storm.
- Water reflections with HD textures, a full-size mirror, the sea and HDR output have not been checked in a window, and their cost has not been measured on its own.

## Sound

- An intro movie's picture and sound can be up to 40 ms apart, usually about 15 ms.
