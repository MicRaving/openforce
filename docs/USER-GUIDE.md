# OpenForce user guide

This guide is for players. To work on the code, read [`CONTRIBUTING.md`](../CONTRIBUTING.md).

## 1. What you need

- **SpellForce: Platinum Edition, v1.66.** The Steam and GOG versions already are v1.66; patch a
  retail installation first. OpenForce reads the installation and never writes to it. Keep it
  installed.
- **Windows 10/11 x64** with a DirectX 12 GPU, **Linux x64** (Vulkan), or **macOS** (Metal).
- About **20 GB** of free disk space for a full conversion with HD textures and models. Without
  the conversion, OpenForce needs nothing beyond its own files.
- For the cutscenes: `ffmpeg` on `PATH` or named in `SPELLFORCE_FFMPEG`. The setup needs it to
  convert them. After the conversion the game no longer does; without the conversion, the game
  uses `ffmpeg` to play the original Bink videos and skips them when `ffmpeg` is missing.

## 2. The setup programme

`openforce-setup` turns your installation into OpenForce's game folder. It never touches the
installation itself. Run it with no arguments for the window, or with `--run` to convert from the
command line.

The window is one page: the **Original game** and **Install location** at the top (a folder icon each,
**Update vX** at the right), the **Assets** rows (Textures, HD models, Faces, Videos, Audio - one
source each: Download, 7z, Workshop, Convert or Copy), the **Mods** section, and at the bottom the
**Install** and **Import mods** buttons with their bars. [INSTALL.md](INSTALL.md) describes every
control, the Nexus Mods asset packs and how a downloaded pack is recognised.

The setup is also the launcher, and it always opens on this window. With a finished install a
**Play** button at the bottom right starts the game and waits for it, and **Open folder** at the top
shows the install. When a program update is waiting, a box under the title shows it: the
**Install program updates automatically after OpenForce quits** setting (on by default), **Install
now** when that is off, and any setup stages the release changed.

| stage | what it does |
|---|---|
| install | records where the game and the converted folder are (the settings file) |
| textures | converts the textures to BC7/KTX2 and, with an upscale factor, builds sharper HD versions (`--upscale 2` is the default; `4`, `8`, `4/2`, `8/2` or `--no-upscale`) |
| HD models | subdivides the figure and object meshes into smoother HD models (`--no-models` to skip) |
| faces | converts the speech tracks and fits the speaking faces onto the HD models, then inserts the speakers |
| audio | converts sounds and music to Ogg Opus at the highest quality setting (`--no-audio`) |
| videos | converts the cutscenes to H.264 + Opus, with the black bars cropped (`--no-videos`) |

Useful options:

```text
--original DIR          the SpellForce installation (default: the one the setup finds)
--location DIR          where OpenForce is installed (default: the setup's own folder)
--texture-pack P        a texture pack (a Steam Workshop .pak, a NexusMods .zip, or a folder)
--model-pack P          a model pack for the HD models
--figure-segments N     HD figure detail: 3 segments per edge (default) or 4 (High: 3.5x the triangles, a 500 MB set); changing it converts the figures again
--music-pack P          a high-quality music pack
--recreate-hd-sources   rebuild the upscaled texture sources even when they exist
--asset-pack P          an OpenForce pack from Nexus Mods (.7z, .zip, .ofpak or a folder), placed as it is (repeatable)
--pack-info             print the pack-info.json stamps of the install's HD packs
--list                  print the installations found and quit
```

You can stop the conversion and continue it later: each stage remembers what it finished. After a
game update, run the setup again; it converts only what changed. If the HD ground or foliage looks
too dark, an older tool made the sources. Fix it with `openforce-setup --run --recreate-hd-sources`.

## 3. Starting the game

Run `openforce` (Windows: `openforce.exe`). It finds the installation in this order:
1. the `--install` flag;
2. `SPELLFORCE_INSTALL`;
3. the `sf1` folder beside the exe, then the folder the exe is in;
4. the settings file;
5. the installer's registry entry;
6. the Steam libraries.

If the exe sits in the SpellForce folder itself, it plays straight from there.

**The folders.** The OpenForce folder holds the programs and the licence texts. Everything else that
belongs to SpellForce 1 is in **`sf1`** below it: the packs, your settings, saves, mods, languages and
logs. An install made with 0.3.0 or earlier keeps all of that beside the programs and plays on as it
is; the setup of 0.3.1 moves it into `sf1` the first time you open it, provided the game and the
editor are closed. Nothing is copied or converted again. If a file is in use, everything stays where
it was and the next start of the setup tries again. An older `openforce.exe` (0.3.0 or earlier) does
not know the `sf1` folder and will not find a moved install.

## 4. Settings

All settings are on the options screen (*Menu → Options*). They are saved in
**`sf1\openforce.cfg`** beside `openforce.exe` (beside the exe itself in an install made before
0.3.1 that was not moved yet, see below). An older `Documents\OpenForce\openforce.cfg` is read once and then left
alone. `OPENFORCE_CONFIG` names another file. Every key is listed in
[`CONFIG-REFERENCE.md`](CONFIG-REFERENCE.md).

The dialog has five tabs — **General**, **Graphics**, **Game**, **Controls** and **Mods** — and
**Reset** on General puts every page back to its defaults. Every row is one `Section.Key` line in
`openforce.cfg`; the tables below name that key, the choices and the default (marked *). A row
marked "next start" only takes effect when the game starts again.

### General

| setting | key | choices |
|---|---|---|
| Text language | `Language.Text` | German, English, French, Spanish, Italian, Russian, Polish — starts at the install's language |
| Speech language | `Language.Audio` | the same seven; a language whose speech is not on this machine is greyed |
| Scroll at the screen edge | `UserInterface.BorderScroll` | off / on* |
| Scroll with the right button held | `UserInterface.RMBScroll` | off / on* |
| Edge-scroll speed | `UserInterface.BorderScrollSpeed` | 500 … 2000 (1000*) |
| Invert the zoom keys | `UserInterface.InvertZoomKey` | off* / on |
| Invert mouse look | `UserInterface.InvertMouselook` | off* / on |
| Camera turns north by itself | `UserInterface.AutoNorth` | off / on* |
| Dialog countershot camera | `Graphic.DialogCamera` | off / on* |
| General volume | `Sound.VolumeMaster` | 0 … 100 (100*; 0 is off) |
| Music, effects, ambient, speech volume | `Sound.VolumeMusic`, `Sound.VolumeSFX`, `Sound.VolumeEnv`, `Sound.VolumeSpeech` | 0 … 100 (100*) |
| Speaker type | `Sound.SpeakerType` | 2 speakers / headphones* / surround / 4 speakers |
| Varied sounds | `Sound.Variety` | off / on* (steps by ground, layered collapses and fires, more animal cries, slight pitch changes of blows and work; flock calls when the birds are on) |

The text language changes every text at once, in a running game too. Russian and Polish draw with
their own font sheets (`font_fonttable_ru_*`, `_pl_*`); without them the entries are greyed
("Needs the Russian language files"). The speech language covers the spoken lines and the movies:
one install holds one language's recordings, so put another one's files in
**`<install>\languages\<tag>\`** (`ger`, `eng`, `fra`, `spa`, `ita`, `rus`, `pol`) — the loose
`sound\speech\…` and `videos\…` tree, or the language depot's `*.pak` files. The setup's **Import
speech** does this for you: choose where the recordings come from (another SpellForce installation
or a disc folder of any language), press **Import speech** (it converts only that language's
recordings into the folder), repeat it for more languages, and the panel lists what is imported
with its size. **Remove** asks first, and deletes only the files the setup wrote - a folder the
setup did not create (marked "not imported by the setup") is never deleted, and anything else in an
imported folder stays and is named. A line missing there plays in the install's language, and
cutscene timing always follows the install's recordings, so every language plays the same ticks.

### Graphics

| setting | key | choices |
|---|---|---|
| Window size | `Graphic.ScreenResolution` | 1920×1080*, 1920×1200, 2560×1080, 2560×1440, 2560×1600, 3440×1440, 3840×2160 (a size saved from the older, smaller list becomes 1920×1080 unless it is still offered) |
| Window mode | `Graphic.WindowMode` | windowed / borderless* / fullscreen |
| VSync | `Graphic.VSync` | off / on* |
| Reflections | `Graphic.Reflections` | simple (no mirror) / half / full* |
| Anisotropic filtering | `Graphic.Anisotropy` | bilinear / trilinear / 2× / 4×* / 8× (next map or start) |
| Texture quality | `Graphic.TextureLevel` | low (the top mip dropped) / medium (the shipped art) / high (the HD textures)* — next start |
| Model quality | `Graphic.ModelLevel` | low / middle / high (subdivided)* / extreme (4-segment figures; the setup converts the figures, the page says when it must run again) — next start |
| Facial animation | `Graphic.FacialAnimation` | off / simple (procedural faces) / full* |
| Lighting | `Graphic.LightingLevel` | simple (the original's light) / moderate* / high (the modern sun, moon and spell lights) — next start |
| Shadows | `Graphic.ShadowLevel` | simple (blobs) / normal / high* — next start |
| Cloth physics | `Graphic.ClothPhysics` | off* / on (capes and robes swing) |
| Weather effects | `Graphic.WeatherEffects` | off / on* (greyed under the classic sky) |
| HDR output | `Graphic.Hdr` | off / on* (on = HDR wherever the display offers it; next start) |
| Classic water | `Graphic.ClassicWater` | off* / on (the original's water) |
| Classic sky | `Graphic.ClassicSky` | off* / on (the original's sky and weather) |
| Dynamic buildings | `Graphic.BuildingCollapse` | on* = buildings are put together part by part while they are built and break into debris when they fall / off = they rise from the ground and sink into it, as in the original |
| Birds in the sky (restored) | `Graphic.Birds` | off* / on (restored content: the original's cut bird flies in flocks over the map; drawing only, applied at once) |
| Traces on the ground | `Graphic.GroundTraces` | off* / on (footprints in snow, sand and mud, scorch marks of fire, blood; drawing only, applied at once) |
| More varied figures | `Graphic.FigureVariety` | off* / on (figures of one kind differ a little in size, monsters and creatures also in shade and wear; many units have a second way to fall, trolls gesture when they talk; drawing only, applied at once) |

HDR adds no bloom by itself: the picture keeps the original's look with brighter highlights (the
"Next start" rows read their new value when the game starts again). The high texture and model
levels need the converted HD art (the setup's textures and HD-model stages).

### Graphics effects (the Graphics page's third column)

OpenForce's own look settings, with the full text of each on hover; all of them are off in the
shipped look (the **Expert...** button in the column's first place opens the lighting sliders, below):

| setting | key | choices |
|---|---|---|
| Anti-aliasing | `Graphic.PostAA` | off* (the original's stair-stepped edges) / FXAA (smooth edges; the HUD is never blurred) |
| Sharpness | `Graphic.Sharpness` | off* / low / high (contrast-adaptive, gives back the crispness the anti-aliasing takes) |
| Ambient occlusion | `Graphic.Ao` | off* / on (a small contact darkening where objects meet the ground and each other) |
| Bloom | `Graphic.Bloom` | off* / on (only the light well above white glows: fires, spells, highlights) — next start |
| Foliage backlight | `Graphic.FoliageBacklight` | off* / on (the crowns glow from within when the sun stands behind them) |
| Snow detail on objects | `Graphic.ObjectSnowDetail` | off* / on (a detailed snow cover on the still objects: a ragged edge, the stone showing through) |
| Surface relief | `Graphic.NormalMaps` | off* / low / medium / high (relief the generated normal maps give the ground, buildings, worn equipment and rocks; the maps must be in the HD tier, and a change lands on the next map) |

The optional bloom is a separate, cautious glow that only shows on light well above white; the
ambient occlusion adds a thin contact darkening where an object meets the ground, in a
building's inner corners and under its eaves, on the ambient light only — neither is on in the
shipped look.

#### Expert lighting (Graphics > Expert...)

The **Expert...** button opens twelve sliders that fine-tune Lighting Extreme: eye adaptation,
contrast, saturation, bloom strength, bounce light, fire and lantern light, night brightness, fog
density, shadow softness, occlusion strength, glow in the air and lit windows. Each shows its value
and a gold mark where its default stands, has a hover text, and `Reset expert settings` puts all of
them back. They are stored as `Expert.<Key>` in hundredths (for example `Expert.Contrast = 112`) and
act at once. **Most of them act at Lighting Extreme only** (the page says so); the two glow rows act
at night. The wind-blown leaves-and-dust setting that stood in this column is gone.

### Game

| setting | key | choices |
|---|---|---|
| Campaign difficulty | `UserInterface.GameMode` | normal* / low / high |
| AI knowledge | `Game.AiKnowledge` | fair* (a computer player only knows what its units have seen) / faithful (through the fog, as in the original) — next start |
| Avatar fights on its own | `Game.AvatarAutoAttack` | off* / attack only / attack and cast |
| Heroes fight on their own | `Game.HeroAutoAttack` | off / attack only / attack and cast* |
| Health bars | `Graphic.HealthBars` | always / when hurt* / on key (Alt) / never |
| Units draw through trees and buildings | `Graphic.ShowUnitsBehind` | off / on* (the original's flat shades) |
| Global building menu | `UserInterface.GlobalBuildMenu` | off / on* |
| Command bar above the portrait | `UserInterface.CommandBar` | off / on* |
| Extended tooltips | `UserInterface.ExtendedTooltips` | off / on* (the long tooltips of runes and plans; see below) |
| Show where workers deliver | `Game.DropPoint` | off / on* |
| Extended status icons | `UserInterface.ExtendedStatusIcons` | off* / on (up to 18 buffs and 18 debuffs with their times) |
| Units call out enemy scouts | `Game.ScoutVoices` | off* / on |
| Units answer attack orders | `Game.AttackVoices` | off* / on |
| Friendly auras on allies | `Game.AlliedAuras` | off* / on (changes the rules; a save keeps the value it was made with) |
| Spread large group orders over ticks | `Game.OrderStagger` | off* / on (a big order's figures plan over several ticks; off is the original's rule) |
| Formations fight on the way | `Game.FormationFight` | off* / on (a group attack-move that keeps its formation lets members fight what they meet on the way and return to their slots; off is the original's rule that breaks the formation) |
| Extra hints | `Game.ExtraHints` | on* / off (OpenForce's own information lines in tooltips, the quest page and the travel window: next worker time, where a gatherer carries its load, on which map a quest's next step continues; display only) |

The avatar's auto-attack row starts at **off**, as the original's avatar behaves: it stands when
shot from beyond its reach and still hits back at an enemy that comes into its own reach (the
original's stand-ground - "off" never leaves your hero defenceless). Turn it to "attack only" or
"attack and cast" and an idle avatar walks
at an enemy that shot it from out of reach (a move order or hold position still wins). A settings
file that already holds a value keeps it.

`UserInterface.ExtendedTooltips` decides whether the long tooltips appear at all (off shows only
the short hints; the key can be toggled in play). Two of them are worth knowing:

- **A rune** (in the backpack, on the rune board, at a merchant, in loot) shows what the original's
  tooltip shows: the creature's name and level, the casting time, a hero rune's abilities, the
  attributes, resistances and speeds, and the general text, in the original's colours.
- **A plan** (a unit plan or a building plan, on the plan page, the plan board, at a merchant or in
  loot) shows more than the original does: the stats of what it makes, its cost, the buildings it
  needs and its description, then the plan's own text. This one is OpenForce's own addition.

`Graphic.HealthBars` "on key" is the original's rule: the bars of figures you do not own appear
while you hold Alt, and Alt can be rebound on the Controls page.

`Game.OrderStagger` is off, because off is the original: a group order plans every figure's path
in the tick the command arrives, so the figures all start together. On, one tick makes at most
three of those start-of-walk plans and the other figures stand for a tick or two until theirs
comes, which keeps a 150-figure order from pausing the game for about a tenth of a second on the
order's tick. The later figures plan from where they stand on their own tick, so their paths can
differ from the original's; a multiplayer game uses the host's value. The setting rides in the
world and the save, so a save taken while figures waited finishes their plans after the load.

`Game.FormationFight` is off, because the original's walking formation does not fight and any
attack-move breaks it figure by figure. On, an attack-move that is one whole formation (the command
tool or Ctrl + right click) keeps the formation: a member that sees an enemy fights it, the leader
waits while a member fights or is more than three cells from its slot, and the member walks back to
its slot when the fight ends. A plain walk still ends a fighting march, patrol and other
attack-moves behave as before, and a network game uses the host's value. The setting is part of
the world and the save.

`Game.ExtraHints` is on and only adds lines of information; it changes no rule and no simulation.
It can be switched off in a running game. The lines are: how long the next worker takes and why
the wait grows, how many steps an own gatherer's load is carried, and on which maps the next step
of an open quest continues (in the quest page and on the matching bind points in the travel
window). Nothing is guessed: a quest line appears only when at most three maps answer and all of
them are known.

### Controls

The Controls tab lists every game action with its mouse and keyboard bindings; click a binding and
press the new key. The file stores them as text, one line per action you changed:

```conf
Keys.Quicksave = "F7"
```

The binding names and their defaults are the tab's list. A few defaults worth knowing: **B** opens
the build menu, and **Numpad -** / **Numpad +** / **Numpad \*** choose the game speed - 0.5x, 0.75x,
1x, 1.5x, 2x or 3x - in a single-player game (a network game refuses them with a notice, and every
new game starts at 1x; a note under the top bar shows a speed other than 1x). **Dissolve formation**
has no default key. All of these can be rebound on the tab.

### Mods

| setting | key | choices |
|---|---|---|
| Ragdoll corpses | `Graphic.Ragdolls` | off* / on |

The **Mods** button opens the rows a loaded mod offers (its own settings, each with the mod's name).
A mod's `sfmod.json` options appear on this tab: a switch is a checkbox, a choice a drop-down, a
number a slider. Each is stored in `openforce.cfg` as `Mods.<mod id>.<key>`.
The tab once also held the picture rows: they now sit on Graphics.

A mod may change game rules, but only through its own `tuning.conf` (see
[`MODS.md`](MODS.md) §6). Your `openforce.cfg` always wins over a mod's suggestion for the
settings it holds.

### Every row, as the game lists them

The tables above explain the rows in words. This one is generated from the game's own options
table, so it names every key the dialog writes, its default and whether it acts at once.

<!-- options-table:begin (generated; do not edit) -->

All 61 option rows, read from `SPECS` in `crates/sf-ui/src/options.rs`. The Mods tab also lists the rows each loaded mod offers.

| page | row | key | control | default | acts |
|---|---|---|---|---|---|
| General | 0 | `Language.Text` | choice (TextLanguage) | the install's language | at once |
| General | 1 | `Language.Audio` | choice (AudioLanguage) | the install's language | at once |
| General | 2 | `UserInterface.BorderScroll` | off / on | 1 | at once |
| General | 3 | `UserInterface.RMBScroll` | off / on | 1 | at once |
| General | 4 | `UserInterface.BorderScrollSpeed` | slider 500..2000 | 1000 | at once |
| General | 5 | `UserInterface.InvertZoomKey` | off / on | 0 | at once |
| General | 6 | `UserInterface.InvertMouselook` | off / on | 0 | at once |
| General | 7 | `UserInterface.AutoNorth` | off / on | 1 | at once |
| General | 8 | `Graphic.DialogCamera` | off / on | 1 | at once |
| General | 9 | `Sound.VolumeMaster` | slider 0..100 | 100 | at once |
| General | 10 | `Sound.VolumeMusic` | slider 0..100 | 100 | at once |
| General | 11 | `Sound.VolumeSFX` | slider 0..100 | 100 | at once |
| General | 12 | `Sound.VolumeEnv` | slider 0..100 | 100 | at once |
| General | 13 | `Sound.VolumeSpeech` | slider 0..100 | 100 | at once |
| General | 14 | `Sound.SpeakerType` | choice (Speakers) | 1 | at once |
| General | 15 | `Sound.Variety` | checkbox | 1 | at once |
| Graphics | 0 | `Graphic.ScreenResolution` | choice (Resolution) | 0 | at once |
| Graphics | 1 | `Graphic.WindowMode` | choice (WindowMode) | 1 | at once |
| Graphics | 2 | `Graphic.VSync` | off / on | 1 | at once |
| Graphics | 3 | `Graphic.Reflections` | choice (Reflection) | 2 | at once |
| Graphics | 4 | `Graphic.Anisotropy` | choice (Filtering) | 3 | next start |
| Graphics | 5 | `Graphic.TextureLevel` | choice (TextureLevel) | 2 | at once |
| Graphics | 6 | `Graphic.ModelLevel` | choice (ModelLevel) | 2 | at once |
| Graphics | 7 | `Graphic.FacialAnimation` | choice (Facial) | 2 | at once |
| Graphics | 8 | `Graphic.LightingLevel` | choice (LightingLevel) | 1 | at once |
| Graphics | 9 | `Graphic.ShadowLevel` | choice (ShadowLevel) | 2 | at once |
| Graphics | 10 | `Graphic.ClothPhysics` | off / on | 0 | at once |
| Graphics | 11 | `Graphic.WeatherEffects` | checkbox | 1 | at once |
| Graphics | 12 | `Graphic.Hdr` | checkbox | 1 | next start |
| Graphics | 13 | `Graphic.ClassicWater` | checkbox | 0 | at once |
| Graphics | 14 | `Graphic.ClassicSky` | checkbox | 0 | at once |
| Graphics | 15 | `Graphic.BuildingCollapse` | checkbox | 1 | at once |
| Graphics | 16 | `Graphic.ExpertPage` | Kind::Page(crate::options_expert::MODE as u8) | 0 | at once |
| Graphics | 17 | `Graphic.PostAA` | choice (PostAa) | 0 | at once |
| Graphics | 18 | `Graphic.Sharpness` | choice (Sharpness) | 0 | at once |
| Graphics | 19 | `Graphic.Ao` | checkbox | 0 | at once |
| Graphics | 20 | `Graphic.Bloom` | checkbox | 0 | next start |
| Graphics | 21 | `Graphic.FoliageBacklight` | checkbox | 0 | at once |
| Graphics | 22 | `Graphic.ObjectSnowDetail` | checkbox | 0 | at once |
| Graphics | 23 | `Graphic.NormalMaps` | choice (NormalMaps) | 0 | at once |
| Graphics | 24 | `Graphic.Birds` | checkbox | 0 | at once |
| Graphics | 25 | `Graphic.GroundTraces` | checkbox | 0 | at once |
| Graphics | 26 | `Graphic.FigureVariety` | checkbox | 0 | at once |
| Game | 0 | `UserInterface.GameMode` | choice (Difficulty) | 0 | at once |
| Game | 1 | `Game.AiKnowledge` | choice (AiKnowledge) | 0 | next start |
| Game | 2 | `Game.AvatarAutoAttack` | choice (AutoAttack) | 0 | at once |
| Game | 3 | `Game.HeroAutoAttack` | choice (AutoAttack) | 2 | at once |
| Game | 4 | `Graphic.HealthBars` | choice (HealthLevel) | 1 | at once |
| Game | 5 | `Graphic.ShowUnitsBehind` | off / on | 1 | at once |
| Game | 6 | `UserInterface.GlobalBuildMenu` | off / on | 1 | at once |
| Game | 7 | `UserInterface.CommandBar` | off / on | 1 | at once |
| Game | 8 | `UserInterface.ExtendedTooltips` | off / on | 1 | at once |
| Game | 9 | `Game.OrderStagger` | checkbox | 0 | at once |
| Game | 10 | `Game.DropPoint` | off / on | 1 | at once |
| Game | 11 | `UserInterface.ExtendedStatusIcons` | off / on | 0 | at once |
| Game | 12 | `Game.ScoutVoices` | off / on | 0 | at once |
| Game | 13 | `Game.AttackVoices` | off / on | 0 | at once |
| Game | 14 | `Game.AlliedAuras` | checkbox | 0 | at once |
| Game | 15 | `Game.FormationFight` | checkbox | 0 | at once |
| Game | 16 | `Game.ExtraHints` | checkbox | 1 | at once |
| Mods | 0 | `Graphic.Ragdolls` | off / on | 0 | at once |

<!-- options-table:end -->

### Older settings files

A settings file written by an older version is read and carried over: `Graphic.HdTextures`,
`Graphic.TextureQuality`, `Graphic.HDModels`, `Graphic.ClassicLighting`, `Graphic.MirrorHalf`,
`Sound.Music`, `Sound.SFX` and `Sound.Speech` fold into the level and volume rows above, and the
keys that have no row any more (`Graphic.ShadowType`, `EnvironmentMapping`,
`EffectLightmap`, `FlatShades`, `ObjectFadeDistance`, `AvoidExcessiveFrameBuffering`,
`Graphic.Filtering`, `Graphic.GroundSharpness`, `Graphic.DetailFade`, `Sound.Channels`,
`Net.ConnectionSpeed`, `Net.BehindFirewall`) are dropped.

## 5. Saves

Saves and your campaign characters live in **`Documents\OpenForce`** by default. A **portable
install** keeps them beside the game instead: create a folder named `saves` in the `sf1` folder
next to `openforce.exe`. The setting `Game.SaveDir` names any other folder.

A save records which mods it was played with. Loading it under another mod set shows a warning;
the load still goes ahead.

**Older saves.** Saves from 0.2.5 and earlier load in 0.3.0. A base stored by an older save (one
from 0.2.5 or earlier) still stands for one more visit to its map and is removed the next time
you leave that map; after that the map's original base is back. An older save's empty chests clear
their loot mark when loaded, and an active bind point from a save older than this version falls
back to the last entry of its list. Other differences of older saves are filled with their
neutral value (for example Formations fight on the way is off). Maps saved by the original game
still load and resume running spells, effects, fallen buildings, selection and groups.

## 6. Mods

A mod is a folder, or a packed `.ofpak` file, that overrides game data, scripts, textures, models,
sounds or tuning keys. To enable mods:

1. Put the mod folders or `.ofpak` files somewhere, usually into `sf1\mods` of the OpenForce folder
   (`mods` inside the SpellForce installation when you play straight from there).
2. Write **`mods.json`** beside that `mods` folder (or into the folder `OPENFORCE_MODS_ROOT`
   names), listing them in load order. Later entries override earlier ones:

   ```json
   { "mods": [
       { "id": "better-ui", "path": "mods/better-ui" },
       { "id": "hard-mode", "path": "mods/hard-mode.ofpak", "enabled": true }
   ] }
   ```

Without `mods.json` you get the plain game. At startup the game prints the mods it loaded and their
combined hash. Mods are made with the editor (`openforce-editor`), which can also install a
packaged mod for you. [`MODS.md`](MODS.md) has the full rules.
To make a mod, read the [editor guide](EDITOR-GUIDE.md).

**A mod you unpack yourself works too.** Unpack a download into its own folder under `mods\` -
Resurrection's `SpellForce Resurrection 3.0\` folder inside `mods\resurrection\` is fine, the
wrapper folder is looked through. The game finds it without an `sfmod.json`, gives it a "not
converted" badge and lists it where it belongs: an overhaul (a new `GameData.cff` or campaign maps)
on Custom Campaigns, a map pack in the map lists, anything else (textures, scripts, sounds) as a
mod that loads switched on. It uses its original files; convert it in the setup (**Convert** on
its row) for HD textures and faster loading. One mod in several versions stays one entry: a
converted package wins over the unpacked folder, then the higher version.

### The Mods page

`openforce-setup --mods` (the **Mods** section of the setup window) lists the mods of this install in load order: later
mods override earlier ones, and a mod's files are used **instead of the game's** for the paths it
contains. Tick a mod to switch it on, use the arrows to move it; the order is written to `mods.json`
as you click - switching, ticking and ordering are instant, nothing is converted again. **Enable
all** / **Disable all** switch every mod (enable-all leaves out mods the check calls incompatible and
overhauls). The **trash can** on a mod's row deletes it (it asks first; only files inside `mods\` go). The **reload** circle looks through the Steam Workshop and the mods folder again and asks Steam for the item titles again. Dependency and order problems are listed in words
under the list; **Show conflicts** lists every *file* two switched-on mods both contain (the last
one in the list wins it) and the database rows two mods write.

**Every mod is its own package.** **Import** adds a mod to the **import queue**; **Import mods** (at the bottom) converts the queue, one mod at a time, and **Install** runs the asset stages and then the queue. **Import** takes a Steam Workshop item folder, a NexusMods
`.zip` or `.7z` (a 1.9 GB overhaul archive is unpacked in a stream, with a progress bar), a `.pak`, an
`.ofpak` or a folder. The setup converts it with the same conversion the game's own files get -
textures to the game's texture format with the HD upscale you chose in the Textures row (finished
HD textures are only encoded), models to HD models, music to Opus audio, scripts and data stored as
they are - and writes **one `.ofpak` into `mods\`**, listed switched off. The Import mods block at the bottom shows
the progress and the time left, and **Stop** (in the Import mods block) keeps the finished part for the next try. Nothing of the
game's own converted files is touched, so turning a mod off gives you the unmodded game again with no
work. Converting again is only needed when the mod itself changes (**Update**, see below) or when you
change the upscale or figure detail in the Assets rows (the row then offers **Reconvert**).
The package costs about the size of the converted files (an HD texture pack: roughly the size of its
converted textures); the unpacked work folder (`modpacks\mod-build`) is removed when the package is written.
Native plugins (`.asi`, `.dll`) are never put in a package.

**Compatibility.** Each mod shows a badge and a one-line reason; **Details** (and hovering the badge)
list every reason. *compatible*: everything in it is something OpenForce loads. *partly*: some of it
works (for example files OpenForce cannot read are ignored, or script conditions OpenForce does not
implement yet). *incompatible*: it cannot work here (native code, a `GameData.cff` OpenForce cannot
read, screens built with the original's Lua UI). *not needed*: OpenForce already has what the mod
adds - for the Workshop item "Time Control Keys" the game speed: the game has its own speed keys
(**Numpad - / + / \***, 0.5x to 3x in a single-player game; see Controls), and pressing
**Ctrl+Insert** in a game opens the developer menu with a separate game-speed factor (0.25x to 8x)
on top. Ticking an incompatible mod asks first.
An **overhaul** (it replaces `GameData.cff` and/or the original campaign maps, such as
"SpellForce Resurrection") or a **custom campaign** is recognised and imported the same way; for
now it loads like any other mod, and it is meant to be mounted only for that variant once the
campaign loader lands.

**Details** also shows the title, author, version and description of the mod's `sfmod.json`, its
size and files, the Workshop item or archive it came from, and **Open folder**. (Delete a mod with the
trash can on its row.)

**Steam Workshop section.** Below the mod list, every item you are subscribed to is listed with its
kind (texture pack, model pack, music pack, mod), its size and what it holds; the Steam libraries are
found by themselves (all of them). Steam's files are only read, never changed. The **reload** circle
asks Steam for the items' names (it sends the item ids and nothing else; without it the id is
shown). **Import** queues an item to be converted into a mod as above (**Queued** while it waits); once imported the row says "in the list as
..." and the button becomes **Re-import**; when Steam changed the item since (its size or date), the
button reads **Update** and the row says "changed on Steam". An item with no files is shown as
"empty - nothing to install". A `.wav` fix pack works as a mod too: the `.wav` files are stored and
replace the originals by load order.
### Updates

The **Downloads** tab: **Check for updates** asks GitHub for the latest release, **Update**
downloads `openforce-<tag>-windows-x86_64.zip`, checks its size and its `SHA256SUMS` line, and
replaces the programs (the running setup moves itself aside first). Saves, settings, mods and
converted files are never touched. Nothing is replaced if a check fails.

**HD textures** opens the Nexus Mods files page; download the `.7z` there and the setup picks it up
from your Downloads folder (or choose it with **Pick the .7z...**). Nexus gives direct downloads to
logged-in players only, and its mod-manager links need your personal API key, which this programme
never asks for. **Soundtrack** reads the Steam Workshop item if you are subscribed, else opens it in
Steam and checks again. Both are then converted by **Install**. **HD figures** are not published yet.

The community **High Res Textures** (HRT) can be your HD textures: pick the set in the Textures row
(`.7z`, `.zip`, folder or the Steam Workshop items). The setup makes one `textures_hd.ofpak`
from it (about 4.9 GB) instead of a second full set beside your HD pack; see [INSTALL.md](INSTALL.md).
## 7. Troubleshooting

| symptom | what to do |
|---|---|
| "no installation found" | run `openforce-setup --list`; if your game isn't listed, pass `--install "<folder with pak\>"` to the game, or put `openforce.exe` into the SpellForce folder |
| the game names a stale conversion stage | run `openforce-setup` again; it reconverts only what is stale |
| dark or blotchy HD ground | `openforce-setup --run --recreate-hd-sources` |
| cutscene videos are skipped | run the setup's videos stage (needs `ffmpeg` once), or put `ffmpeg` on `PATH` so the game can play the original Bink files |
| the window is black on an old GPU | update the GPU driver; OpenForce needs DirectX 12, Vulkan or Metal |
| something plays differently from the original | check [`MISSING.md`](MISSING.md) first; otherwise please open an issue with a screenshot and the save |

## 8. What is still being finished

LAN and online play run through the free game: one player hosts, the others join by address. The
original's server browser, its in-game player list and a few of its network checks are still being
finished. [`MISSING.md`](MISSING.md) has the full list of what is
known to be missing or different, grouped by area.
