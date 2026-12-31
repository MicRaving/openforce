# Changelog

## 0.3.1 - 2026-12-31

A tidier OpenForce folder, an editor that asks before it drops a map, and merchants that stay put.

### Changed
- **A tidy OpenForce folder**: it now holds only the programs and the licence texts. Everything of
  SpellForce 1 - packs, settings, saves, mods, languages, logs - is in the `sf1` folder below it. The
  setup moves an existing install when you open it with the game and the editor closed; nothing is
  converted again, and if a file is in use everything stays where it was. An `openforce.exe` of 0.3.0 or
  earlier does not find a moved install.

### Fixed
- **Network games**: on Windows, when a player's game was suddenly gone, the messages of the others
  could arrive many seconds late. They are read at once now.
- **Merchants**: a click on a merchant from afar no longer pushes him off his place; the hero stops in
  front of him and the trade window opens.
- **Editor**: opening or creating a map while the open map has unsaved changes asks first. Before, the
  changes and the undo history were lost without a question. Discard drops the map's changes only; other
  unsaved work of the project stays.

## 0.3.0 - 2026-12-31

Buildings rise part by part and break into debris, the world sounds more varied, the original's cut
birds fly again, prints and marks stay on the ground, figures differ a little, and you can change
the game speed: the 0.3.0 changes players notice first. Alongside them come formations that fight
on the way, extra hints in tooltips and the quest book, a much smoother interface, cutscene sound
that stays with the picture, and a large pass on combat, spells, workers, saves, network play and
the editor.

### New
- **Dynamic buildings** (Graphics > Dynamic buildings, **on by default**): every building you can
  build in the six races (119 kinds) is put together part by part while it is built and breaks
  into debris when it falls. Switched off, buildings rise from the ground and sink into it, as in
  the original. On it costs a longer hitch on the frame a building starts and more graphics memory
  (see Known).
- **Varied sounds** (General > Varied sounds, **on by default**): steps by ground, layered sounds of
  collapsing buildings and burning fires, more animal cries, slight pitch changes of blows and
  work, and flock calls when the birds are on. The setup installs 61 short extra recordings (with
  their authors and licences in `audio_extra/LICENSES.txt`); without them the original sounds play.
- **Birds in the sky (restored)** (Graphics, **off by default**): the original's cut bird flies
  again in flocks over the map, turning and keeping its height over roofs and cliffs. Drawing only,
  applied at once.
- **Traces on the ground** (Graphics, **off by default**): footprints shaped by the figure's race
  and body in snow, sand and mud, scorch marks of fire and blood; a blood pool begins once the body
  is down. Drawing only, applied at once.
- **More varied figures** (Graphics, **off by default**): figures of one kind differ a little in
  size; monsters and creatures also in shade and wear. Many units have a second way to fall, trolls
  gesture while they talk, and ragdoll falls follow the body's height. Drawing only, applied at once.
- **Game speed** (Controls, default keys **Numpad -**, **Numpad +** and **Numpad \***): 0.5x,
  0.75x, 1x, 1.5x, 2x or 3x. Single-player only; a new game starts at 1x, the choice is not saved,
  dialogs and cutscenes hold it at 1x, and a note under the top bar shows any speed other than 1x.
  In a network game the keys do nothing and say why once.
- **Formations fight on the way** (Game, **off by default**): an attack-move of a group that is one
  whole formation keeps its formation; members fight what they meet and walk back to their slots,
  and the leader waits for fighters and stragglers. A plain walk still ends a fighting march, and
  patrol and other attack-moves behave as before. A network game uses the host's value; the switch
  is saved.
- **Extra hints** (Game, **on by default**): OpenForce's own information lines that change no rule:
  how long the next worker takes and why the wait grows, how many steps an own gatherer carries its
  load, and on which maps the next step of an open quest continues (in the quest page and on the
  matching bind points in the travel window). Display only; can be switched off while playing.
- **Build menu key B**: the build menu now has a default key, listed on the Controls page and
  rebindable; a new **Dissolve formation** action has no default key.
- **Map info**: the free-game page shows the map's name and level area, and the versus page its
  maximum numbers of players and teams, in the original's labelled block.

### Mods
- **Restored original content** now has twelve options, all off by default. Two are new: **Lost quest
  rewards** pays the 19 quest rewards whose reward flags the shipped scripts misspell, and **Last
  quests closed at the ending** marks the final quests solved in the quest book. Restored wares read
  their item names from your own installation and fall back to English where a language lacks them.
- **An unpacked original SpellForce mod** is now found without a manifest and gets a "not converted"
  badge. It is listed where it belongs - an overhaul on Custom Campaigns, a map pack in the map
  lists, anything else as a mod switched on - and uses its original files; convert it in the setup
  for HD textures and faster loading. One mod in several versions stays one entry: a converted
  package wins over the unpacked folder, then the higher version.
- **Editor, whole interfaces**: the editor can author a complete screen layout (HUD replacement with
  live bindings, nine-slice frames, scripted UI buttons) and preview it on the game's own art. The
  bundled combined HUD is **an example mod only**; the game's default interface is unchanged.
- **Editor:** Settings moved into the main area as five searchable pages; project-wide undo/redo
  history; heavy loads, checks and publishing run in the background with Cancel; named places on
  maps, clickable objective rows and drag-to-reorder steps; copy/paste of placed things across
  maps; duplicate for quests, effects, cutscenes and spell lines; **F7 Check mod**; text is kept
  byte for byte when a cutscene is edited.
- **Editor:** **Play** starts the full game with scripts, HUD and menu; **Open the Undead example**
  builds a complete faction project from a compact recipe against your own installation; Game data
  rows can be deleted and reset with undo; a new map is written in a form the game loads; the Assets
  and Effects pages preview sound and report their own problems.
- **Mod packages**: `.ofpak` files are ordinary ZIP archives underneath, and the editor's Packs page
  and tools can inspect and build them.

### Closer to the original
- **Units grow with their level**: a unit's armour follows its level's factor again, a tower crew
  takes the player's avatar level when the tower finishes, and summoned creatures no longer count
  their armour twice.
- **Spells pick ranks by the level table**: weapon enchantments and arrow sub-spells use the ability
  maximum rank allowed at the figure's level, not its plain level or a high-rank row; tower shots
  use the crew's own level.
- **Spell endings**: Refresh ends the older spell properly, Fast Fighting's end takes back its plain
  bonus, chain and area spells keep their slot and go on after their first victim falls, and Mirage
  and Self Illusion copies retarget and outlive the spell.
- **Spell effects**: Sentinel chooses the least hurt figure, Darkness Area respects the enemy test,
  Charisma works on the caster, Tower Extinct and Fire Resistance use their original thresholds and
  sides, Slowness provokes on every run, Charm and Dominate Animal ask no friend, and a controlled
  target leaves its formation.
- **Damage handling**: melee, shots and spells share the original's stagger roll and run in slot
  order, with Conservation, Feign Death, Hypnosis and Death Grasp at their exact points and buildings
  skipped by towers.
- **Blows and shots**: every figure plays the blows, shots, casts, hurts and carry clips its own
  library registers; a shot's look comes from its shooter (stone, lava, ice, hammer, arrow, dragon
  breath); a missed shot still flies and deals nothing; a blow keeps its mark through a save.
- **Idle figures**: a standing figure cycles through its library's special idles after each clip's
  length, and a carrier stands with its load's own idle pose.
- **Workers and buildings**: builders claim the nearest free entry cell and face the building; a
  right click repairs a damaged building; finished workers walk to the monument's front and a
  monument below 80 % power stands still; club makers take their tools and put the hand tool down;
  a growing tree stops growing when the first stroke lands.
- **Bindstones**: each player has one active bind point; binding a stone again reactivates its
  earlier point; the bindstone window has only Bind and Travel; a claim and a reset restore their
  original power.
- **Midnight and the dark side**: the midnight army cap counts the dark side, an upgraded necromancer
  returns at midnight and an upgraded warlock leaves a Death Spider, both taken from their creature
  row.
- **Fog of war**: the avatar sees 80 cells and a lootable corpse 3 cells away; the fog veil follows
  the frame's light (dark at night, dimmer in a storm); script effects hide in the fog; minimap dots
  show another player only when in sight, your own always; far land is duller in overcast weather.
- **Versus maps and the lobby**: maps with team sections offer all their seats and team sizes (for
  example Ankbrand now 4 players and Ashvale 6), a held monument must be emptied before it can be
  claimed, and with a faction mod every lobby player picks a race apart from its start. Team
  hostility follows clans and then the race relation.
- **Sound**: cutscene sound plays through the game's own mixer; every map finds its own music rows;
  ambience follows the landscape and the terrain on screen; bird sounds are terrain ambience; the
  same-sound lock lasts the cue's length and cuts no voice; a killing blow rings the red ping and
  attack jingle while a script kill stays silent; an enemy scout shows its ring and plays its call.
- **Tooltips and pointer**: item, plan, rune, unit and ability tooltips use the original's lines and
  colours; the name above what the pointer marks has the engine's outline; the pointer's box has no
  title; equipment and creature gates match the original.
- **Portraits and panels**: portraits are unmirrored and lit as in the engine; women's portraits and
  armour meshes are corrected; the quick spell cell under the portrait no longer offers an enemy
  spell.
- **Book, labels and selection**: the quest book has the original's capital headings, blank lines
  and step order; captions, difficulty, lobby and imported-hero lines are translated; right-click
  selection order, portrait Shift/Ctrl group selection, click dust on the ground and the statistics
  page's team ribbon follow the original.
- **Visuals**: shadow edges follow the sun every frame, Extreme shadows use continuous cascades and
  soft blockers, ghost and shadow figures and glowing weapons take their authored colours and
  emissive values, sunsets use the original's contrast curve, ground decals lie on the terrain and
  alpha effects blend on screen values, birch crowns and hanging ice cast shadows, ring pulses and
  billboard fog work at every lighting level, object effects leave with their object, and the
  camera eases back after a dialog.
- **Faces and heads**: HD models use a smooth surface, and the fitted heads have their hair, brows,
  beards, eyes and mouths repaired with a thinner lower lash line; eyes take the painted iris colour
  and elves have their slanted eyes.
- **Smaller rules**: HoldPosition checks its slot and pet state; Space jumps to the newest attack
  ping; wave blows damage buildings by their race's rule; water floods keep their guards; weather
  switches take effect at once; the close-up avatar is drawn at an even pace in every direction.

### Changed
- **After the update the setup reconverts HD models and faces once** (new converter versions, and
  the fitted heads are cut to their hosts). Textures, audio and videos are not converted again. The
  extra sound recordings are written automatically when the launcher, game or setup next runs.
  Ready-made HD-model and face packs made for 0.2.5 carry the older converter stamps and are
  refused; build those two stages from your own game files (a pack for this setup must carry the
  new stamps). This release ships no new HD texture pack or Workshop item.
- **The interface no longer stalls on ordinary actions** (4K, measured on a quiet machine): hovering
  used to take up to 255-334 ms and now takes 3.5 ms at most; press and choose fell from 250-265 ms
  to 9-23 ms; build-menu queue and window resizing from 221-275 ms to 12-14 ms; choosing ten
  workers from 57-64 ms to 22-23 ms; preparing plans from 323-355 ms to 75 ms; opening the
  inventory or changing language from 225-275 ms to 98-105 ms (95 % of repaints under 13 ms).
- **Cutscene sound and picture stay together**: the first picture waits at most 25-29 ms for the
  sound, and picture against sound differs by about 15 ms on average, 40 ms at the extremes.
- **Surface relief** now also covers rocks (with an HD texture pack carrying the maps). The setup
  still does not build normal maps.
- **Saves**: saves from 0.2.5 and earlier load in 0.3.0. A base stored by an older save still stands
  for one more visit to its map and is removed when you leave that map again; then the map's
  original base is back. Older empty chests clear their loot mark when loaded, an active bind point
  from an older save falls back to the last entry of its list, and newer additions start neutral
  (for example Formations fight on the way is off). Saves made now also keep selection and control
  groups, action bars, pending building hits, the active bind point, the formation switch and
  falling buildings; imported heroes follow the engine's rules with their rune board slots.
- **Network play**: both players need the **same version** for a LAN or online game; 0.2.5 cannot
  join a 0.3.0 game. A deliberate leave is told to every player at once, the join handshake checks
  the sync settings, and the lobby carries each player's race and mod list. The game speed keys are
  refused in a network game.

### Fixed
- Cutscene speakers' portrait heads are no longer cut off at the top of the frame: 71 of 72
  speakers find their head in frame by a small lift, and one demon keeps its framing by design.
- A building placed after loading a save, or after travelling to a map that shares its textures, no
  longer stands completely black.
- The spells in the bottom bar keep their tooltips when the options are applied; they stayed
  without one until the bar changed.
- The black rectangle on Resurrection's Greyfell map is gone (short DDS mip chains are completed).
- No window survives a save load, the hero button follows item changes again, chests glow until
  their loot is taken, and an already-looted chest in an older save no longer glows.
- A cutscene's own lens is applied again while widescreen stays; the end-of-session save-failed
  message appears on the menu; rain ends in the land's fog; the camera returns after a dialog; a
  partially repainted build-menu footer is no longer clipped.
- On packed (compiled-script) installations 76 of the 240 sound rows were missing (wolves, frogs,
  further birds and winds); they load again. Flock calls play only over explored ground and on real
  running time, and fires and collapses use the corrected extra recordings.
- Saves taken from the original no longer gain stray worker or slot data when saved again; the 36
  tested saves resave identically.
- Setup: a stage that fails internally now ends as failed instead of hanging the whole install, Stop
  releases a stage waiting on another, a failed repack keeps the existing package, and archive paths
  trying to escape the target folder are refused before anything is written.
- Editor: undo/redo and placement keys no longer fire while typing in a field; a failed map write
  leaves the old file intact; cutscene text keeps its exact bytes; a nested mod folder with its own
  manifest is not mistaken for an old mod.

### Known
- The Linux and macOS packages are built but have still never been played.
- LAN and online play have been proven only over loopback and with two windows on one machine; a
  real two-PC game and the internet are unproven, and the window-close goodbye is unproven on a
  real LAN. Both players must run 0.3.0.
- Dynamic buildings is on by default: on the measured machine the frame a building starts peaked at
  315-476 ms against 151-204 ms switched off, and it took up to about 180 MiB more graphics memory in
  the test. A few building kinds keep small assembly-order quirks.
- The setup does not make normal maps; Surface relief only shows with an HD texture pack that
  carries them.
- Some speaking heads still keep the shipped face, and face quality remains under work.

## 0.2.5 - 2026-12-11

A new top lighting level, Extreme, with its own Expert page; cleaner HD textures and visible surface
relief; texture quality you can change while playing; upgrades that show on your units; mods the game
finds by itself; and fixes for fights, walking and the free game.

### New
- **Lighting Extreme** (Graphics page, off unless you choose it): light that pools and bounces off
  walls and ground, lanterns and fires that cast shadows, lit windows on every race's buildings at
  night, glowing air around lights, moonlit nights that stay dark. The Bloom switch applies here too.
  Extreme costs more graphics time than High (about 15-17 ms a frame at 4K on a mid-range card).
- **Spells and glowing effects light their surroundings at Extreme:** a cast lights the ground round
  the caster and the target, and fire, sparks and magic glows light what is near them; smoke and dust
  do not.
- **Graphics > Expert...**: sliders for exposure, contrast, saturation, bloom, bounce light, fire and
  lantern brightness, night brightness, fog, shadow softness and ambient occlusion, each with its
  default and a reset. Most act at Lighting Extreme; the page says which.
- **Ice and fire figures at Extreme:** the ice golem looks like glass; the fire elemental and the lava
  golem glow like embers.
- **Texture quality changes while you play.** Switching to or from High takes a few seconds with a
  short "Loading textures" note; the game keeps running.

### Mods
- **Mod folders load by themselves.** A mod folder or a `.ofpak` in the `mods` folder loads at the next
  start, switched on, without being listed first. A mod never loads twice: when a folder and a package
  hold the same mod, the folder is used.
- **The setup's Apply with only a mod change** now runs only the mod step, in seconds, instead of the
  whole setup.
- **Removing a mod in the setup keeps an editor project folder**; it removes only the packaged copies.
- **Editor:** no console window (its log is `editor.log` in the logs folder); new mods are created in
  `mods\<mod name>`; opening a map lists the mod's own maps first; *Publish* writes the mod straight into
  the `mods` folder, so the game loads it at its next start.

### Closer to the original
- **Upgrades show on your units:** a unit trained after its upgrade is the upgraded unit, with its own
  equipment (for example the cleric's shield). Units trained before keep their look, as in the original.
- **Melee fighters hit buildings and monuments from up close** instead of from several cells away.
- Light from standing lights (lanterns, torches, monuments) is no longer pushed out by spell flashes
  nearby.

### Changed
- **Cleaner HD textures.** The setup's upscale now smooths the original's compression blocks first and
  keeps only part of the upscaler's invented fine detail, so smooth ground, stone and roofs no longer
  get crunchy grain. The setup rebuilds the HD textures once after the update.
- **Surface relief is clearly visible** on ground, buildings and worn equipment (weapons, shields,
  helmets, armour pieces), with Low, Medium and High levels; faces and bodies keep their painted look.
  It needs an HD texture pack that carries the relief maps.
- **Lighting Extreme's nights and days:** a darker, moonlit night and a slightly stronger sun.
- Plants no longer poke through buildings standing on them.
- Minimap unit dots: the black ring around them is now a faint edge, so the colour reads clearly.
- The *Ambient particles* row is gone from the Graphics page.
- *Surface relief*'s tooltip now says it needs the HD textures, and that buildings follow at the next map.

### Fixed
- In a free game the computer's armies leave their base and attack again.
- The avatar and heroes no longer walk back to their last fight after you send them somewhere.
- Lighting Extreme no longer glows with Bloom switched off, and no longer blows out by day.

### Known
- The setup builds the HD textures but not the surface relief maps; those come with a ready-made HD
  texture pack.
- At Surface relief High some rocky ground can show streaky highlights.

## 0.2.4 - 2026-12-08

New optional graphics effects, building lights that light their surroundings again, a much faster HD
texture upscale with a better model, and fixes for selection and scrolling.

### New
- **Graphics effects**, in their own column of the Graphics page, all **off** unless you switch them on:
  ambient particles (leaves, dust and embers on the wind), anti-aliasing (FXAA) with sharpening, ambient
  occlusion, bloom (applies at the next start), foliage backlight, snow detail on objects, and surface relief
  (normal maps; see Known).
- **Wind:** plants bend in it instead of stretching, and with cloth physics on, capes and robes move with the
  same wind and gusts as the trees.
- **Model quality Extreme** (figures at four segments per edge) is greyed until that figure set is installed.
  Build it from your own game files with the setup's *High-detail figures* box; it is optional, and a ready-made
  pack for it is not published yet.

### Closer to the original
- Trees, stones and other resources can no longer be selected with the left click; right click still harvests.
- A claimed monument and a bindstone keep their blue ring, and a selected bindstone or unclaimed monument
  shows its picture in the lower left.
- Building lanterns burn at their full strength.

### Changed
- **Resolutions** now run from 1920x1080 to 3840x2160, with the 16:10 and ultrawide sizes in between. A smaller
  size saved earlier becomes 1920x1080.
- Elf and dark elf building lanterns are twice as bright at lighting Moderate and High (our choice, for the look).

### Faster
- **HD textures you make yourself upscale about five times faster** on the graphics card.

### HD textures you make yourself
- The setup now upscales with the 4x LSDIR Compact C3 model (downloaded when needed); figures and equipment
  are blended with a plain resize, so cloth and edges stay clean.
- Running the setup again upscales HD textures made with the old model once more. That is a long step. A
  downloaded texture pack is not changed.
- Textures of 1024 pixels keep their HD copy, and the ground no longer shows a regular grid.

### Fixed
- Buildings, torches and fires light the ground and walls around them again; lighting Moderate now draws these
  lights, and many more of them can shine at once.
- Scroll bars are drawn once instead of with doubled arrows, and the arrows, the track, the handle and the
  mouse wheel work in the bind point, save and load, quest book, build menu and Mods lists.
- The mouse wheel scrolls the Mods list in the in-game settings.

### For developers
- The renderer's standard shading takes an optional specular term and normal map per material, and the glTF
  container helpers are public.
- Faster tests: they run in parallel, and the full check plays the scenario suite once.

### Known
- Surface relief needs normal-map files. The new HD texture pack carries them; a texture set you make yourself
  with the setup does not have them yet, so there the setting changes nothing.
- The network protocol is the same as in 0.2.3.
- The Linux and macOS packages are built but still were never played.

## 0.2.3 - 2026-12-06

Fixes for what players found in 0.2.2, a simpler setup, HD textures everywhere they exist, and a reworked
free-game and network screen.

### New
- **A simpler setup:** one window. Each part (textures, HD models, faces, videos, audio) is either a
  ready-made pack or built from your game files; **Get the pack** opens ModDB, Nexus or (textures and the
  soundtrack) the Steam Workshop and picks the downloaded file up by itself. Expert options sit under
  Advanced, an estimate shows how long the install takes, and the progress appears only while it runs. An
  installed part shows as current or as an update.
- **The Mods tab** lists every mod with options in its own folding section, one line per option, the full
  text as a tooltip, and scrolls. The restored-content switches now appear in an installed (packaged) game.
- **Character creation hints:** hovering a skill, a specialisation, an attribute or a button shows its name and
  description at the bottom of the screen, as in the original (thanks for the report, #1).
- **Free game and network:** Free Game opens your newest character directly (Change avatar goes to the
  creation screen); the left bar holds difficulty, network type and that type's buttons; each computer player
  has its own difficulty. The lobby's network box always shows the join code (with Copy), your addresses and
  port, and plain advice when the router refuses to open the port (UDP only).
- Extra voice languages are installed as one package per language.
- **Linux:** the setup and the editor have their own menu entries, and all three have the OpenForce icon.
- **macOS:** the disk image carries three apps: OpenForce, OpenForce Setup and OpenForce Editor.
- **Linux and macOS:** a first start of the game with nothing converted opens the setup; the settings and the
  conversion live in your user folder, not inside the package.

### Fixed
- Hover and selection rings: fences, rocks and decorations get none; a chest has one ring of one colour.
- Gates and key chests whose dialog is used up no longer become talkable again after loading a save.
- Loot lights sit on the corpse again; claiming a bindstone or monument no longer sets it burning.
- Orc fishers fish (and every race's workers use their own work animations).
- A new hero starts with the combat art of its level-1 skill.
- The portrait in the lower left stays steady instead of playing every animation.
- The avatar's auto-attack follows its setting at both ends of a fight.
- RPG camera: steering with the keys no longer aims backwards or re-orders the walk; the camera no longer jumps
  at height steps; grass, bushes and flowers are drawn twice as far, with a softer fade, so they no longer pop
  into view.
- HD textures: effects, sky, clouds, water, lava and the minimap use their HD copies; the HD ground uses each
  ground's own full texture (the setup rebuilds an older pack's grounds once, about 1 h 45 min).
- Lakes under the fog of war darken like the ground, as in the original.
- Map previews sit on their pixel again.

### For developers
- The checkout's start script plays with the converted HD data (`..\OpenForce` or `target\goldendata`); the other
  launch scripts are gone.
- Scenario captures are drawn exactly once at their tick; the references were re-made from two identical runs.
- `cargo xtask scenarios` always uses its own checkout's scenarios; an opt-in warm runner (`--warm`) exists.
- Renderer additions: `Scene::set_visible`, a per-scene ground slope band, a sea at its own height, a lava
  texture slot.

### Known
- The network protocol changed (per-player difficulty): 0.2.3 cannot join 0.2.2 games.
- The ModDB packs are listed but await ModDB's approval; until then use Nexus or build from your game files.
- The Linux and macOS packages are built but still were never played.

## 0.2.2 - 2026-12-02

A short follow-up to 0.2.1: OpenForce's own texts in every language, faster map starts, less memory
with large saves, and steadier, faster tests for the project itself.

### New
- **OpenForce's own texts in every language the game ships** (German, French, Spanish, Italian, Polish and
  Russian beside English): the General, Graphics and Mods pages, our extra options and their values (window
  modes, health bars, AI knowledge, ...), the Controls page's actions and key names, the reset button's
  tip, Custom Campaigns and Quickload. Where the original has a matching word it is used (Allgemein, Grafik,
  ...). A mod can correct any of them with `ui/text/own_text.json`.

### Faster and lighter
- **Maps start faster:** the map's textures reach the graphics card in about 3 s instead of 5 (Greyfell),
  and the materials' shaders are built on four threads (about 1 s instead of 2).
- **Less memory with large saves:** the interface's art is kept compressed and released when unused; the
  large Sharrowdale save peaks at about 3.7 GB instead of 4.1-5.1 GB.
- Pointing at things costs less: the ground under the mouse is only computed when a figure is near.

### Fixed
- The HUD portrait of a tall figure with spikes above its head (item 2644) shows the head and chest again
  instead of an empty black box.

### For developers
- Test captures repeat byte for byte: cloth, weather, wind, the fog veil and faces follow the game's clock
  in scenario runs, not the frames drawn (29 of 30 sampled scenarios that differed now match).
- Faster tests: the slowest game tests run 8-12 times faster (their pixel scans reuse the frame caches);
  the scenario suite starts the longest scenarios first; `tools/golden/suite_profile.py` shows where a run's
  time goes; an opt-in intro fast-forward (`OPENFORCE_SCENARIO_FFWD=1`, not capture-neutral yet).
- The shared build cache restarts itself when its server lost its temp folder.

### Known
- The Linux and macOS packages are built but still were never played.
- The setup's downloads of the texture upscaler and the face template were not yet run against the real
  sources.

## 0.2.1 - 2026-12-02

The first public release. The source is now public with the player and modder documentation, and
this round brings multiplayer over IPv4 and IPv6, a much larger editor, and many engine-accuracy
fixes for combat, the computer player, saves and what you see on screen.

### New
- **The setup completes itself:** download only `openforce-<tag>-windows-x86_64-setup.exe` (or the zip).
  When the game or the editor is missing in the setup's folder or the install location, the setup
  downloads them from the release of its own version (size and checksum checked, nothing present is
  replaced, progress on its page). The texture upscaler (Real-ESRGAN) and the face template
  (ICT-FaceKit) are no longer shipped: the setup downloads each from its own repository when you
  upscale the textures or fit the speaking heads yourself (checked against pinned checksums).
- **Restored content is installed and active, every switch off:** the mod is inside the setup and every
  install writes it as one file (`mods\restored-content.ofpak`), listed switched on with all ten options off;
  switch parts on in Options > Mods. No `mods-included` folder any more.
- **Multiplayer:** IPv4 and IPv6, LAN discovery on both. A player whose game files differ from
  the host's is refused at the door, with the difference named. A player who stops answering leaves their
  seat. In-game chat, and a player list with ping times. An imported hero can join a LAN game.
- **Editor:**
  - a Project hub with an overview, a live check and the play settings;
  - faction Look & names (colour, crest, names in every language) and a four-step faction wizard that can try the new faction on a skirmish map;
  - an Effects editor that assigns effects to spells;
  - an asset browser with multi-select, favourites, a batch licence and "where is this used";
  - the Scripts, Effects, save-game and terrain panels share the same controls;
  - a quest starts empty, and quest edits can be undone step by step (quick edits of one kind count as one step).
- **Mods:**
  - a mod's own loading screen is shown in free games and custom campaigns, and its versus maps appear in the map lists;
  - a mod's free-game AI settings are used by the computer player, and a mod can give a race its own AI profile (`ai/profiles.json`).
- **OpenForce's own additions:** a home guard answers a lone raider, and banners move with the wind.
- **LAN browser:** the games on your local network are listed with map, players, ping and version, and a
  second click joins. Team chat, and the player list sits where the original puts it.
- **Restored content (off by default, per option in the mods page):** cut quests and traders, 26 cut spells and
  abilities as scrolls, unique equipment and hero runes, and 22 versus maps playable alone against the computer.
  One mod with ten switches; the scrolls, items and runes are its `restored-wares` switch, which takes effect
  after a restart. It comes with the program: the setup's Mods page lists it under **Included with OpenForce**
  (Add copies it into your mods folder, switched off; a newer version offers Update). The Windows zip, the
  Flatpak and the macOS app carry it beside the programs, never inside your mods folder.
- **HD textures:** the HUD draws HD icons, the ground is drawn from the ground's own files (so HD ground packs
  such as HRT reach it), and installing a ready-made set makes one pack instead of two.
- **Mods:** the faction editor's AI tab, a mod's loading screen also for the shipped campaigns, and speech-only
  imports in the setup, per language.
- **Setup:** opens straight on the setup page. The big Play screen is gone; Play, Open folder and
  the update notice are on the setup page.
- **Forced attack:** Alt + right click also targets friends and neutrals; Ctrl + right click forces the attack; Ctrl + right click on the ground is an attack-move.

### Faster
- Loading a map takes less than half as long with HD textures at 4K (Greyfell: 20 s before, under 8 s now; a large save
  with many buildings: 36 s before, about 15 s now), and a quickload about a third.
- A game holds much less memory: files are read once per load and textures, models and animations are shared. A large
  save with HD textures went from 8 GB to under 5 GB.
- Cloth physics (off by default) rests on figures that are small on screen or not visible.

### Closer to the original
- **Combat:** a failed chase makes the fighter idle and pick again at the end of the fight cycle; a spell's effects end with it; area spells and the retarget rules follow the engine; a fallen building still belongs to its player while it sinks and keeps burning as it falls.
- **The computer player:** the AI's area spells and its retargeting follow the engine; waves form up before they attack; the AI's state is part of the check that keeps multiplayer games in step.
- **Formations:** a formation walks its saved route, and two members swap places as in the original.
- **Saves:** more of the original's save chunks are read and written, an autosave is made when a session ends, and the load list shows the hero as that save has it.
- **Loot:** scroll drops use the original's spell-class filter, and sealed combat arts can't be memorised.
- **What you see:** ground shadows have the original's edge (its own 16 samples; before, the edge was 1.6 times as wide) and glide with the sun instead of jumping about twice a second; figures behind walls show the original's shine-through colours; rings and hover rings are sorted into the original's colour groups (the colours themselves are OpenForce's); the portrait plays the figure's own movement; the lake ripples the original's way.
- **Ground:** every ground picture was drawn upside down and from the small files meant for the far view; it is
  now the original's own file the right way up. Under the Original lighting the ground's colour follows the
  original's formula exactly, and under the Modern lighting bright ground no longer overexposes.
- **Selection:** the rings of figures, buildings, chests and objects are the original's, hidden behind walls; a
  click on a worker button selects that worker instead of adding him.
- **Units and orders:** long walks follow the original's route graph; forced orders may damage your own and allied
  buildings; a soldier's clothes show his player's team; a figure changed by a script keeps its race.
- **Heroes:** only the premade heroes have the auto-set button, as in the original, and all six of their plans work.
- **Portraits:** a selected unit and a speaker in a dialog are framed as in the original, head and chest.
- **Sound again:** work sounds fall on the stroke, the music ducks and refused equipment is heard as in the original.
- **Sound:** 3-D sounds respect their fall-off distance and the original's voice pools; equip and smithy sounds, and single ambient sounds, follow the original.

### Fixed
- The top bar's resource icons are cut out again (they had turned into black boxes).
- Water reflections are no longer cut off in a band when the camera is tilted a little, as in the close-up view; changing the reflection level in the options now takes effect on the water at once.
- Leaves, grass and hair had stepped, square edges in HD; they are smooth now, close up too.
- Shadows no longer look blocky or jump, and are up to twice as fine when zoomed in.
- A building's decal no longer floats when a neighbour is built, and debris sinks fully after a collapse.
- With HD textures some thorn and creosote bushes turned solid black and firs lost part of their shadow.
- A hero raised in OpenForce can be imported into the Phoenix campaign; the list left out OpenForce's own saves.
- The sea mirrors the fog of war above it, a grey rectangle at far coasts is gone, and wind and fog no longer jump
  after a quickload.
- A waiting hero's stats, the upgrade line of some buildings, tutorial hints, the loading line and the level on the
  experience bar show completely.
- Several messages at once in a free game are shown one after the other, and the rune board says why it refuses a rune.
- A new game's first save keeps the production queues; hunters keep their prey; the saves of the original keep
  their route table.
- A copied faction no longer replaces the water reeds of every map with its monument (make the faction again in
  mods made before).
- Linux: program names, file names in any case, the clipboard and the executable bit.
- The update banner no longer promises an installation when you quit if automatic updates are off, and its Details opens the launcher on the right folder.
- A click on an enemy that none of the selected figures may attack now walks them there, as in the original.
- Loading a LAN checkpoint keeps each player's own view.
- In free games, a team's win counts the players who took part, not closed seats.
- A figure changed into another unit keeps its head; a placed building site takes the level of the first selected figure.
- The end-of-session score screen, deleting quests, setting a hero's points with one click, and several wrong or missing words on screen.
- Editor: Russian and Polish texts are read and written in their own code page, and the sample map has its ground.
- Editor: autosave holds unsaved work, imports wait for Save, and fixes to the status bar, the Play popup, the campaign layout, the spells table and the cutscene map list.

### Known issues
- Two computers on a real network are not yet tested; only two games on one machine are.
- With three or more players in a LAN game, a chat line can arrive twice, once under the host's name.
- The Linux and macOS packages (game, setup and editor) are built for this release but were never played; the
  setup updates the programs on Windows only (Linux and macOS update by downloading the new package).
- See `docs/MISSING.md` for what is not built yet.

## 0.1.9 - 2026-11-28

The update that updates itself: OpenForce now tells you when a new version is out and installs it
after you quit. Alongside it, a round of engine-accuracy fixes for saves, buildings, combat and
what you see on screen, and three more editor packages.

### New
- **Updates.** OpenForce checks for a new version in the background (once every 12 hours) and shows
  one quiet line on the main menu and the free-game screen: "OpenForce <version> is available - it
  installs when you quit". The setup programme is now a **launcher** with a big Play button; it
  starts the game, waits, and applies the update when the game and the editor are closed. Program
  updates install automatically by default (a setting on the Play screen turns that off); converted
  data and HD texture stages are never downloaded silently - the launcher lists what changed and
  its size, and only downloads when you click. A failed update restores the previous programs.
- **Editor:** one **Game data** catalogue (one search, kind chips, multi-select with a single undo
  step for bulk edits, Used by, My changes, Compare, raw tables); **Cutscenes** is a
  list/viewport/timeline/inspector workspace that opens on the first camera frame; the **Assets**
  hub browses, imports with drag-and-drop and one licence answer, and holds the interface skins and
  layouts; **Campaign** is one editor (maps, quests, dialogs, texts) with one Save and the shared
  History.

### Closer to the original
- **Saves:** a formation survives save and load (the engine's own chunk, so a group walks on its
  slots again); the camera view is saved and restored; a load writes the statistics record the
  original writes.
- **Buildings:** a map building now takes its level from the map and its hit points from that
  level - 92 % of the campaign's buildings stand above level 1 and were falling too fast; a siege
  destructor now counts as three units in the army, a summoned titan as none.
- **Combat:** chasing follows the engine's may-move rule, its 40-cell leash and its base point; an
  alarm marks who has seen you and clears the looker's target; a group gives up from the engine's
  three sites; a changed unit keeps its level's weapon damage; a copied faction's monument makes
  the worker of its own rune.
- **What you see:** talk and halo marks sit on the right bone; attached effects fade and hide with
  their figure; the avatar and the titans get their Aura2 floor rings; work animations loop or play
  stretched per race; dialog portraits are the engine's two squares (NPC left, hero right); the
  camera smooths its ground probe and follows slopes at close zoom; the equipment doll uses the
  engine's slot rectangles; the selection ring, decals and shadow floor follow their rules.
- **Setup:** a ready-made HD pack now carries its per-output record, so the cut-out mask and a
  repair can reach it; repair re-makes only the flagged textures; the upscaler never falls back to
  the CPU silently.

### Faster
- Test binaries 494 -> 77 (one per package), cold build -35 %, full test suite -31 %.

### Known
- The update banner says the new version installs when you quit even if automatic updates are off in the launcher (the launcher then does not install it; press Update there). On an old install with the data in `<install>\gamedata`, the banner's Details opens the launcher on the wrong folder. Both are fixed in 0.2.0.
- The full window scenario suite and the golden re-baseline run **after** this release (it exists
  to test the updater); AI improvements and windowed campaign proof are deferred to the next one.

## 0.1.8 - 2026-11-26

The fixes from the 26 November playtest, a faster frame on big saves, and the editor's new frame.

### New
- **Editor:** a new frame around every editor - title bar with project, Save, Check mod and Play;
  a rail with the sections (Maps, Campaign, Cutscenes, Game data, Factions, Spells, Effects,
  Scripts, Assets, Project); a dock with Problems, History and Output.
  - **Start page and projects:** recent projects, templates, a New project dialog; one game folder
    set in **Settings** (interface scale, language, shortcuts, autosave); autosave snapshots in
    the mod's `.autosave/` (never packaged); the last session is restored.
  - **Problems:** one list fed by the map, package, quest, script and faction checks, live, with
    Go to the place and Fix where a fix exists.
  - **History:** one undo history across the editors, every step named, jump to any step.
  - **Command palette** (Ctrl+K), **Go to anything** (Ctrl+P), **F1** shortcut list with rebinding.
  - **Faction editor:** overview, roster, buildings and tech graph, economy, relations and a live
    completeness check; copy a race or start blank.
  - Windows and tooltips are no longer hidden behind the 3-D map view.
- **Mods:** add-on scripts also run after loading a save; a mod spell line can use an existing
  spell's effect with its own level rows (`SFSF.Spells.Register(line, { job = id })`);
  `SFSF.Toolbox.DealDamage` takes the original's spell, ranged and damage-over-time flags. A sample
  mod (`assets/mods/sample-nightfall-spells`) shows spells, enchanted orbs and buildings.

### Closer to the original
- **Blocked buttons** - spells, monument units, hero monument places, quick bar - show their own
  picture at half brightness, as the original, instead of a grey veil.
- **The mindbreaker's eye** sits on top of its tower (the tower's Shoot bone).
- **Long hair** no longer lets the modelled face show through on 27 of the 64 player heads,
  including the default new hero.

### Faster
- **Minimap:** 7.5 ms to 0.6 ms a frame at 1080p, 27 ms to 2 ms at 4K.
- **Selection rings and hover with large armies:** 22 ms to 7.5 ms a frame.

### Fixed
- **Setup:** ready-made HD packs chosen from a 7z or a download are now actually placed by an
  install or update run (before, only the dry run placed them); a Steam Workshop choice saved in
  the window also works from the command line; the Workshop scan looks in the right game's folder.
- **Editor:** a second click on the active Map painting tool lets it go, so the click selects and
  moves map elements again without folding the panel.

## 0.1.7 - 2026-11-26

The fixes from the 25 November playtest, the setup's "only what changed" rule made structural, mods that
run their own scripts, and the first wave of the editor redesign.

### New
- **Shift-click queues buildings:** each queued plan shows a greyed-out preview only you see, and
  turns into the real building site when a worker takes the job.
- **Rally flag on a character:** units produced in that building follow the character (always on;
  the setting is gone).
- **One build-menu button per race**, and M marks the cycled monument on the minimap.
- **Right-click removes a spell** from the spellbar in the inventory.
- **Light and dark resources are shown separately** (`light/dark` in every slot), as the original.
- **Produced units materialise** at the monument (the engine's appearing effect).
- **Blood** on damaging hits, red or black by race (client-side, as the original).
- **Speech import per language:** the setup imports and converts the speech of another language
  (the install's own language file decides; Steam's setting is a hint), as often as needed.
- **A `resources\` folder** with the original Lua script text and maps, for the editor.
- **Editor:** a Sound and video window (every sound and cutscene, with seek and volume), the
  "Ember Forge" skin with one icon set and shared widgets (edited values show the original value
  and a reset), and one "New faction" command that copies a whole race or starts blank, with a
  12-point completeness checklist. Archive-only installs are read like the game reads them.
- **Mods:** `sfmod.json` scripts run in the game; a mod's enchant-chance handler is asked at the
  weapon proc roll; teleport, owned-monument, warrior and rune-power actions; mod buildings get
  their outlines; a mod's SFSF `sfsf/` folder loads campaigns, screens and buildings unchanged.

### Closer to the original
- **Picking:** buildings are hit by their drawn model exactly, units keep a small grace area; a
  quick or thin drag selects what it touches and never takes summons.
- **Button art keeps its dark rims:** a draft colour key that cut near-black pixels out of unit,
  plan, quick-bar and resource icons is gone; claim places no longer show a black frame.
- **Dwarf and troll monuments** show the right statue; worker caps are per race, army caps per
  side, as the original.
- **Artisans walk into their building** with the walk animation; a food store with no load no
  longer pays food.
- **Titans and summons appear on the first free cell** around the building (the original's spiral
  search), not inside it.
- **Rain:** wet ground is damp, not oily, and dries together with everything on it.
- **Building decals** never write depth (overlapping decals cannot fight).

### Setup
- **An update redoes only what changed:** a current HD texture is never upscaled again, whether
  its source picture is present or not; faces, maps and archives are left alone when current. A
  second run on an up-to-date install writes nothing (about 2.5 minutes).
- **Game logs** are written to `logs\` beside `openforce.exe`.

### Faster
- **Effects outside the view are not built:** on a six-race save the effect stage fell from
  16 ms to 0.7 ms a frame (same picture, pixel for pixel).

## 0.1.6 - 2026-11-25

The fixes from the 24 November playtest, the archive-only game folder, mods and overhauls, and a
faster, quieter HUD.

### New
- **The game folder holds archives, not thousands of files:** the setup writes `base.ofpak`
  (what the game still needs from the original, now 0.6 GB instead of 1.9 GB), the converted
  textures, HD textures, HD models, faces, sound, maps and cutscenes as one archive each, plus
  `data` and `script`. Re-running the setup recognises what is already converted (minutes, no
  second upscale) and `--dry-run` shows what it would do. Small fixes can ship as patch archives.
- **Mods and overhauls:** every mod is imported as its own converted archive with a load order;
  overhauls and custom campaigns are played from the menu with their own data, maps and saves;
  Steam Workshop items are listed on the setup's Mods page.
- **Cutscenes are converted to H.264** (minutes instead of most of an hour); existing AV1
  conversions keep playing.
- **New setup layout:** folders and the update button on top, a choice per asset family
  (convert, copy, or the ready-made Nexus packs).
- **Option "Spread large group orders over ticks"** (off by default, as the original).

### Closer to the original
- **Fights sound like the original:** a war cry is a random pick that is often silent; archers no
  longer shout at every shot; a figure screams when a blow staggers it, not at every hit.
- **Workers hold their tool and hammer audibly** at every stroke; a plan picked on a worker's own
  row sends only the selected workers; the race button counts idle workers as the original does.
- **Selection** picks the nearest thing under the pointer, as the original.
- **A lost free game** says "You have been defeated" once and the world keeps running; the
  statistics appear when you leave.
- **Auto-attack off** still lets the hero defend itself where it stands.
- **Free game with an imported hero** from a character save.

### Faster
- **The game starts in about a second** with mods installed (it read every mod archive in full
  before: a minute and up to 20 GB).
- **The HUD repaints only what changed**, and every zone now repaints when its content changes:
  building construction bars, the monument bar, rune power, quest-book hover, pressed buttons,
  monument places and hero faces, plan arrows, a language change under the game menu.
- Figure and object animations step at the full frame rate again.

### Fixed
- **Sound survives a lost audio device** (a Bluetooth headset switched off): the game follows
  the Windows default device and keeps retrying; the map's ambience plays from the archives.
- **Spell bar, quick bar and face icons** show on an archive-only install; faces and lip-sync
  play from the archives.
- The HD ground's dark grid bands; letters such as œ, curly quotes and dashes in the base
  languages; rune power no longer carries across maps.
- The setup no longer hangs in the cutscene step and never deletes anything outside what it
  converted.
- Multiplayer: the router port mapping (UPnP) is found on machines with VPN adapters.

## 0.1.5 - 2026-11-23

The fixes found while checking 0.1.4 against its full scenario suite, and the first release whose
Windows, macOS and Linux builds come from the release workflow again.

### Fixed
- **A one-cell bindstone can be clicked again**, to select it or claim it; its click area had shrunk to a line.
- **Corpse collectors and gatherers no longer give up** when another figure stands where they meant to stand; they take a free side of the corpse or resource.
- **Building plans keep the order you got them in**, as the original's saves do; plans given by quests no longer jump between tiers.
- **Linux finds a GOG Galaxy install** of the original game.
- The release builds: the Windows, macOS and Linux packages build on the project's own machines again (they had failed since 0.1.3).

### New
- **Figure detail as a quality setting:** figures are converted with 3 segments per edge by default (about 20 % less GPU time for figures, 29 % fewer triangles); Model quality *Extreme* uses 4. The setup's "High-detail figures" box or `--figure-segments 3|4` chooses, and the Graphics tab says when the setup must run again.
- **The setup installs in one command** and reports how to start the game (`docs/INSTALL.md`).

## 0.1.4 - 2026-11-23

This release covers the playtest up to the start of Shiel, multiplayer, and the fixes of 22 and 23 November. The full scenario gate had not passed yet; the open scenario fixes follow in 0.1.5.

### Closer to the original
- **Saves from the original:** returning to a map you left in an original save now restores that map's state - figures, quests and loot - instead of rebuilding it from the start. Greyfell comes back as the save left it; the patrols and deer that the original spawns again on arrival still appear, but the enemies you killed stay dead and no cutscene replays.
- **Free-game computer players:** clans on goals 7 and 8 now act from the start, not only after a save and load. They keep their goal through a save. The first attack comes after 20 game minutes, as in the original, and a wave is every soldier above the home guard, not a fixed five.
- **Retail saves, rooms and loot:** control groups survive a save, a scroll is learned by dropping it on the rune board, and any of your figures in reach opens a chest. With nobody in reach, the selected figure walks to a chest or corpse and opens it on arrival.
- **Quests:** the Head hunt sub-quests finish when you hand the heads to Einar, as in the original. Solved quests leave the Active tab of the quest book once all their sub-quests are solved or failed.
- **Work and buildings:** workers pause briefly at a building's door; towers take their original crew of 4 to 6 builders; a worker drops what it is carrying when given a new job; upgrades stay on the map where you bought them; building upgrades are saved per map.
- **Portals, lava and grounds:** a click anywhere in a portal's circle walks the avatar there and travels once inside it; lava lakes are lava, not water; ground textures are drawn from one tier instead of mixing HD and low resolution.
- **Lights and effects:** a hit's light is visible again, flames grow with a building's damage, and in Modern lighting lanterns and torches light the ground and nearby objects.
- **Restored content:** an optional, off-by-default `restored-content` mod can fix a misspelled flag on Firefangs that stopped four obelisk events from firing.

### Fixed
- A right click on a blocked cell sends the whole selected group to the nearest free cells, instead of leaving them standing.
- The bottom-bar spell icons, the control-group tabs, the detail portrait, worker slots, menu tooltips and the mouse-over ring around monuments and bindstones draw correctly again.
- The Inventory button no longer freezes for over a second on first open.
- Crash files are written after a device loss during play, and a run no longer writes two files when it panics twice in one second.
- Buildings placed over a standing figure no longer leave a ghost building at the avatar, and building decals no longer fight the ground for depth.
- The quest book and the game menus, pre-game and creation screens use one widget tree; repainting a button now costs milliseconds instead of a full 4K redraw.
- After the tutorial, Greyfell starts with your own created hero again, with fresh plans, spellbook and purse, instead of the tutorial character's.
- Clouds no longer tear behind pillars and trees while the camera turns.
- The campaign's closing video opens at once; it is prepared in the background during the campaign when the movies were not converted at setup.
- A quickly drawn selection rectangle now selects.
- Buildings in a free-game base no longer trap the soldiers standing where they were placed, so every member of an attack wave marches.
- Multiplayer: the first order of a session is no longer lost, and long games no longer stall after 65,535 messages.

### New
- A setup that installs in one command (`cargo xtask package <dir>`, then `openforce-setup --run --original <install> --location <dir>`), with progress inside long video conversions, a clean resume after an interruption, settings beside the game, and a last line naming the exe (`docs/INSTALL.md`).
- A button to destroy your own building, with the original's confirmation; an unfinished building refunds part of its cost.
- Ctrl+click picks several stacks to buy or sell at a merchant at once.
- Building plans can be reordered on the inventory's plans page, and hovering a plan shows its full description.
- Units answer when selected, moved, set to work or ordered to attack, with the original's voices.
- Workers stand at their trees, rocks and building work places, with their tools meeting what they work on.
- Rounder high-poly figures, with no cracks along the seams.
- Double-tapping a control group number centres the view on it.

### Changed between the original and OpenForce on purpose
- Wind strength 3, moon intensity 1.50, ambient light 1.00 by default.
- FSR removed (no benefit). RealSR was evaluated and not adopted.
- A one-step Windows build script builds the current checkout, then starts the game in its own
  window and writes its output to a log file.
- Multiplayer is part of the Free Game: a lobby with LAN and internet hosts, teams, ready, chat, a shared map check and a firewall notice; the game runs in lockstep with a desync check, a host can save and load a session for everyone, a dropped player can rejoin, and a lost connection is shown and held. Only the host's hero progress survives a rejoin or a loaded session (the save format holds one player).

## 0.1.3 - 2026-11-21

This release closes a long stretch of work: the settings screen rebuilt, the
editor grown into a suite that builds a campaign, and a long list of rules brought to the
original's.

### The last fixes (2026-11-20 and 21)
- **Fleeing figures no longer jump:** a hurt figure that decided to retreat moved twice in one game
  tick or stood a cell ahead of where it was drawn; it now takes one step, as the original does,
  and limps only where its own animation set has a limp.
- **Units carry the original's kind**, so loaded soldiers count as army, the Liannon escort reaches
  the keep, and saves from earlier builds load with the right counts.
- **Saving:** a quicksave or autosave in a game loaded from one of the original's map saves no
  longer fails; such a load keeps the ground already explored; looted and bought items take the
  lowest free slot of their own inventory page; free games keep their computer players, every
  seat's heroes and the statistics through a save; returning to a map keeps its cutscenes, gates,
  razed buildings and looted chests.
- **Combat and RTS:** any of your units in reach loots a corpse; monuments and bindstones can be
  attacked, burn and are announced by voice; the avatar's auto-attack is off by default, as in the
  original; summons follow you and take no orders; a hit on one of your figures speaks the
  original's line, behind its speech gate; a coop map's computer seats start closed.
- **Scripts:** conditions are answered with the original's timing; a revisited map's conditions
  start fresh; the prologue's hero starts the campaign as created; Liannon's escort and the
  Eloni camps follow the original's spawn cadence.
- **Interface:** rune and plan tooltips are the original's, the version label sits where the
  original's does, Numpad 0 locks the forward walk in the shoulder view, Ctrl+Shift+L writes the
  shortcut list, and a movie that cannot play says so instead of being skipped silently.
- **Faster:** a loaded save draws its buildings during the load (the first tick went from about a
  second to 80 ms), worker models are prepared behind the loading screen, selection rings at 4K cost
  2.4 ms for 60 selected, and the HUD no longer repaints whole when a selected worker changes tools.
- **Licence:** every source file carries its `SPDX-License-Identifier` line, and the files adapted
  from SFSF name it.

### New
- **The settings screen, rebuilt** into five tabs — General, Graphics, Game, Controls and Mods —
  with **Reset** on General. Each graphics family is one level instead of a row of switches:
  reflections, texture quality, model quality, lighting and shadows. The window size, window mode
  and VSync now apply as you pick them.
- **Options the modding scene asked for**, each behind its own switch: a rally flag that follows a
  unit, the place where workers deliver, extended status icons with their time left, friendly auras
  on allies, units calling out enemy scouts and answering attack orders, sharper ground textures
  and a longer ground detail distance, and rebindable spell-slot keys (Alt+digit by default).
- **Health bars** (always, when hurt, on the Alt key, never), **units drawn through trees and
  buildings** (the original's flat shades), the **command bar** above the portrait, the global
  building menu, and **HDR output** on HDR monitors.
- **Classic water, classic sky and lighting**, and buildings that **break into pieces** when they
  fall instead of sinking.
- **The editor** is now a suite: a simple data editor (units, items, spells, buildings, factions,
  loot, relations, with name pickers, duplicate and reset), a **quest editor** with map progression,
  one Terrain panel (grouped grounds, water by click), placement palettes with rules and per-unit
  overrides, campaign packs that build, pack and install a playable mini-campaign, HUD layouts with
  button binding, script blocks and cinematics with camera splines.
- **The setup programme** packs the converted data into `.ofpak` archives, has the mods page and the
  update check, ships the face template it needs (`ict-facekit.ofpak`) and uses the GPU for texture
  upscaling (Real-ESRGAN, with a Lanczos fallback).
- **Free game and skirmish:** the free game starts on the character screen, with a statistics panel,
  per-player counters and the mods' own races.
- **Mods** can offer their own settings, which appear on the Mods tab under the mod's name.
- A **live playtest driver** (`openforce run --serve`) with an error and a cheat ledger, and a game
  log per run with rotation and a crash trail — developer tooling, not player-facing.

### Closer to the original
- **The prologue's portal now starts the campaign with the hero you created**, and every add-on
  start gets the slot's starter kit; a loaded game keeps exactly the bag it was saved with.
- **Scripted object changes follow the engine's object-type rule**, which had left about sixty
  add-on gates sealed; ChangeObject now takes the original's types.
- **Dialog and talk:** talk orders work on an idle or walking figure only, dialogs approach an
  object's own cell, a closed dialog releases its speech, and modelled heads are used in dialogs
  and cutscenes.
- **Combat:** the stagger roll draws per damaging blow as the engine does; a continuous scripted
  goto survives a fight; a follow order cancels the order in force; summons fight on the caster's
  side and K dismisses them; monuments and bindstones can be attacked and lost; upgrades cost the
  right goods; position spells are aimed at the ground; life and mana rescale when stamina or
  wisdom changes.
- **Campaign and RTS:** camp waves keep the original's sector rule, spawn counts follow the maps'
  Lua caps, a stone another player holds is claimed from its window, and the computer player
  attacks held stones.
- **The picture:** additive effects add in gamma space like the original, cloth keeps its authored
  clearance near limbs and collides with weapons, shields and nearby figures, a claimed monument
  draws its claim effect, the night moon and ambient light are the original's, and object talk and
  selection rings take their size from the object's own data.
- **Lua errors** on the console now name the file, line, context and traceback.
- **Saving:** spells, cooldowns and effect records are saved; script action fields survive a save;
  a save on a portal-reached map writes every player's live buildings; the player's goods and
  production counters are written in the writer's field order.
- **Saves and menus:** the save list is newest first with the last avatar preselected and a
  Quickload on the main menu; the tutorial scenario walks to its last state.

### Faster
- Role-playing map at 4K: 13.3 ms per frame before, 10.2-11.1 ms now; a map load went from about
  31 s to about 18 s; the first menu frame is quicker (measured on the test machine).
- Texture uploads peak at 4.8 GB of video memory instead of 6-8 GB; the HUD repaints only what
  changed (menus under 6 ms at 4K); the Campaign button's click dropped from seconds to about a
  tenth of a second at 720p after the first click.

### Fixed
- `date()` in Lua reads the epoch, not the wall clock, so replays stay reproducible.
- An information text stays until it is replaced or cleared, and its tags resolve to the install's
  language.
- Dropped figures that must not persist leave no reference behind in the save.
- The save list responds to Up/Down, and options words no longer look up our own text ids.
- A figure on a modelled head stays posed at any distance during dialogs and cutscenes.
- The character screen's sex buttons light up as chosen, and a picked predefined hero is active.

## 0.1.2 - 2026-11-10

### New
- **Modding:** the game loads folder mods and packed `.ofpak` mods through `mods.json` (data
  overlays, scripts, textures, models, sounds, tuning keys; a fixed load order and a mod-set hash).
  Saves record the mod set and warn when it differs. Mod scripts can register event handlers
  (`Events.On`) for figure, spell, item, level and building events.
- **The editor** (`openforce-editor`): edits maps (terrain, tiles, water, the minimap, placing
  every kind of entity), the game data (units, items, spells, buildings, factions, loot, relations)
  with 3-D previews, particles, campaigns, dialogs and quests, the quest state of save games,
  cinematics with camera splines, and scripts as code or blocks. It imports models (glTF), textures
  and sounds, and packs the result as a mod.
- **HDR output** on HDR monitors (`Graphic.Hdr`: off / auto / on), without bloom.
- **AI knowledge setting** (`Game.AiKnowledge`): computer players play *fair* (default) or know
  the whole map as in the original (*faithful*).
- **Portable installs:** a `saves` folder beside the exe keeps the saves and characters there;
  `openforce.cfg` lives beside the exe.
- **Setup:** a self-contained install beside the original game, Steam Workshop and NexusMods
  texture packs, one progress bar with the time left, parallel stages, texture upscale x2 by
  default, cutscenes as AV1 + Opus with the black bars cropped, audio as Opus at the highest
  quality.

### Closer to the original
- **Dialog portraits** use the engine's own camera: a fixed window on the figure instead of a
  close-up locked to the head, so they no longer rock. They play one of the speaker's talk
  variants per line, at 30 pictures a second.
- **Idle animations:** each standing figure plays the original's special idle, picked per figure as
  the engine picks it, with its voice.
- **Map colours:** the minimap and the free-game map previews no longer swap red and blue.
- **Buildings:** race lanterns at night, chimney smoke on working buildings and the farm animals;
  building flags and the occupied pennant; the rally flag, its fade and the waypoint flags.
- **Sky and weather:** the sun's halo and lens flares replace an invented light bleed; cloud
  layers drift as the engine does; the weather follows the engine's roll schedule (saved); the
  classic sky draws no modern clouds.
- **Rules:** the titan rule; monuments heal 2 % of their power every 60 ticks; the friend-enemy
  rule for every warrior; AggressionAdaptation; small groups give up when outnumbered; spells the
  engine lets a figure cast again; the script timing settled at two ticks per action.
- **Campaign:** scripted walks no longer stall (the Kathai opening); the travel window names
  add-on maps without their file prefix; work marks (sown fields, worked cells) survive a save.
- **Audio:** ambient bird and wildlife calls play (at a random 5-50 s interval until the engine's
  rate is measured); the hunter's bow shot; spell effects and placed objects (portals, obelisks,
  fires) play their own sound cues from the original's sound table.
- **Combat AI:** computer-controlled figures weigh their spells as the engine does, count enemies and
  friends in a spell's radius, and aim area spells at a building's entrance cells. Computer players
  stop attacking places they have already cleared, and an avatar no longer stalls on an unwalkable
  explore route.
- **Interface:** group portraits are framed as in the original; the selected figure's panel shows
  its level under the name, the gold health percentage and the original's thin life and mana lines;
  the save list keeps the original's order, warns when a mod's content changed, and wears the
  original's frames; the campaign screen shows each save's map picture.
- **Mod scripts** can react to casts, attacks, hits, deaths, auras, dispels and workers entering or
  leaving buildings, and can veto or change the action before it happens; their state is saved.
- **Saves** keep the monuments' power.

### Faster
- A same-map reload hands over in 0.26 s (was 7.4 s); quickload no longer rebuilds the effects
  (12-20 s saved); the game database takes 121 MiB (was 292 MiB); a map change shares the
  textures both maps use; the character screen redraws only what changed (7.5 s to 60-90 ms
  per click at 4K).

### Fixed
- A map change during a scene upload no longer hangs the game.
- A worker-built world now runs the player's tuning instead of the shipped defaults.
- Critical hits apply to melee blows only, not to shots.
- Taking items from a chest follows the game's own rule (reach, room in the bag, scroll
  replacement); a full bag leaves the rest in the chest.
- In a dialog, the listening hero's health bar no longer floats over the scene.

## 0.1.1 - 2026-11-08

First public build: the three campaigns, the free game and skirmish, saves, the setup programme,
HD textures and models, Windows / Linux (Flatpak) / macOS packages.
