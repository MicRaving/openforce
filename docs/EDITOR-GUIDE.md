# OpenForce editor guide

This guide is for people who make mods: new maps, changed units, new spell effects, scripts,
cutscenes and replaced interface pictures. You do not need to know how to program, except in the
Scripts tab. To play mods, read [`USER-GUIDE.md`](USER-GUIDE.md). The rules for the mod folder itself
(files, load order, packages) are in [`MODS.md`](MODS.md).

The words on buttons are quoted exactly as the editor shows them, so you can search this page for
what you see on the screen.

## 1. Install and first start

**What you need**

- SpellForce: Platinum Edition, v1.66, installed. The editor only reads it. It never writes into
  the installation, so your game stays as it was.
- The editor program, `openforce-editor` (Windows: `openforce-editor.exe`). Keep it in the same
  folder as the game program `openforce`, because the **Play** button starts the game from there.

**First start**

1. Start the editor. A window opens with a title bar at the top, the section rail on the left and
   an empty map area in the middle.
2. If the editor does not know where SpellForce is installed, a line under the title bar says
   **Choose your SpellForce folder to start**. Type or paste the folder (the one that contains
   `data`, for example `C:\Games\SpellForce`) and press **Use this folder**.
3. If the folder is wrong, the line tells you why in words ("That folder does not exist", or "That
   folder has no data\GameData.cff"). Fix it and try again.
4. The editor remembers the folder in a small settings file (`OpenForce\editor-settings.json` under
   your application data folder, `%APPDATA%` on Windows). You are asked once.

The editor finds the game folder the way the game does: `SPELLFORCE_INSTALL`, the folder beside the
editor's own program, the game's settings file, the installers' registry keys, the Steam libraries,
then the remembered folder (and a map you opened brings its own tree). If you start the editor
beside `openforce.exe`, as in point 2 above, the question does not appear.

**Both install layouts work.** The original tree (`pak\`) and the packed install the setup writes
since 0.1.6 (`base.ofpak`, `textures.ofpak`, `textures_hd.ofpak`, `models_hd.ofpak`,
`faces.ofpak`, `audio.ofpak`, `map.ofpak`, `videos.ofpak`, `patches\*.ofpak`, `mods\*.ofpak`,
beside the loose `data\`, `script\` and `modding\`) are read through the same resolver the game
uses: the base pack and the patches, the folder packs, and the converted audio. The editor also
points the game's *curated folder* at the install, so the HD textures, the subdivided models, the
faces and the converted sounds you see in the game are what the editor previews.

The game folder is asked once, in **Settings** (rail, bottom), and every section reads it. A section
that still has a folder field (Data, Particles, Cinematics) starts from the same folder when the
editor knows it; Campaign has none. If one is empty, type the folder there and press the
tab's **Load** button.

## 2. The window

```
+--------------------------------------------------------------------------+
| OF OpenForce Editor  [project chip]  Undo Redo Save    Check mod  Play F5 |  title bar
+----+------------------------------------------------+--------------------+
| W  |                                                | Map painting       |
| o  |                                                | Show tiles         |
| r  |            the section's main area             | Buildings          |
| l  |          (the 3-D map on Maps)                 | Units, Objects     |
| d  |                                                |                    |
|    |                                                |                    |
| Game data ...                                                             |
+----+------------------------------------------------+--------------------+
| Problems | History | Output                    Problems, History, Output |  dock
+--------------------------------------------------------------------------+
| Game data loaded · Maps · my-first-mod · English            ready        |  status
+--------------------------------------------------------------------------+
```

**The title bar** is the row across the top.

- The **OpenForce Editor** mark and the **project chip** come first. The chip shows your project's
  name, its version and a dot: green when everything is saved, amber when there are unsaved
  changes, grey ("not saved yet") for a new project with no file and no edit. Click the name for the project menu: **New project**, **Open project…**, **Open map…**, **New map…**,
  **Start page**, **Save as…**, **Settings…**, **Sound and video…**, **Close the project** and
  **Close the editor**.
- **Undo** and **Redo** are icon buttons; hover one to hear which edit it would take back and on
  which section.
- **Save** (Ctrl+S) saves everything: the project, the map, the tables, the quests and
  dialogs, the cutscenes, the scripts, the effects, the UI layouts, the skins, the factions
  (their rows and the AI profile they write into `ai/profiles.json`) and the saved game's quest
  book. Files an editor changed wait for this one Save; the status line names what is unsaved.
  Undo and redo reach every section that edits (their licence steps and the Project page's
  name, version and dependencies included). Two corners stay outside: the save game's quest
  book undoes on its own page only, and the Assets hub's **removals** are not undoable — a
  removed asset's files wait for the Save, and **Discard** at the save-first question keeps
  them.
- **Leaving with unsaved work.** Opening another project, New, **Close the project** and closing
  the editor (the menu or the window's X) ask first in a modal window that blocks the editor behind
  it: **Save and continue**, **Discard the changes** or **Cancel**, with the list of what would be
  lost (the saved game's edited quest book included). Save writes everything and then goes on;
  Discard throws the edits away and goes on; Cancel stays where you are.
- **Search anything, or run a command…** (Ctrl+K) opens the command palette; Ctrl+P opens the same
  window on everything instead (see 4.1).
- At the right edge: **Check mod**, followed by the number of errors and warnings it found, the
  **(i)** button (the keyboard shortcuts, F1) and the amber **Play** button with its key (F5), which
  says what it will start - a map, the campaign or the free game, chosen on the **Project** page's
  **Play** card (section 5.8). Check mod and Play say why when they cannot act yet:
  Check mod needs a saved project, Play needs an open map (or a map named in the project file).
- A greyed-out button always says why when you hover over it (for example "Everything is saved").

**The section rail** is the column of icons on the left, in four groups:

- **World**: **Maps**, **Campaign**, **Cutscenes**.
- **Game data**: **Game data**, **Factions**, **Spells**.
- **Content**: **Effects**, **Scripts**, **Assets**.
- **Project**: **Project**.

A small number on an item counts the problems the dock holds for that section: red for errors,
amber when there are only warnings (Maps, Campaign, Scripts, Factions, and Project for the
package check).

The one you are on is amber, with a bar at its left edge. Hover an item for what it holds; the
status line also names it. **Settings** at the bottom opens the Settings tab in the main area
(section 10): the game folder, the interface scale, the language, autosave and the recent
projects. It is an ordinary tab: it opens beside the sections, remembers its page, switches away
when you pick another section, and Ctrl+, (Go to Settings) or the command palette opens it too.
**Factions** opens its own editor (section 5.2); **Spells** opens its own editor (section 5.11);
Assets opens the Assets section (section 5.9): the browser over your mod's and the game's
pictures, sounds, models and videos, the import page, and the interface skins and layouts tools.
Older parts of this guide still call Game data "Data",
Cutscenes "Cinematics", Effects "Particles" and Project "Mod settings": those older names keep
working in the command line (`--section`) and in scripted runs.

**One game folder, one mod folder.** The editor asks for your SpellForce folder once (under the
title bar on the first start, or in **Settings**), and a project's folder is its mod. No section
asks for either path again: their load buttons read the folders the editor already knows.

**The file dialog** is a small window with one text field: type or paste the full path of the file
and press **OK** (or Enter), or press **Browse...** to choose it in the system's own file dialog.
Places that ask for a folder or a file (the game folder in Settings, a project, a map, a saved
game, an import, a package) have a **Browse...** button beside their text field in the same way;
typing or pasting a path still works. For **Open map** the field starts on the game's
`map\campaign\000_Greyfell.map`, so you can edit the name to open another map. An **Open map**
dialog of a project also lists the maps of your mod above the field, one click each: the maps it
ships (under `maps\`) first, marked **the mod's**, then the game maps it overrides (under `map\`),
marked **overrides the game's**.

**The dock** under the working area has three tabs:

- **Problems** is one list every check feeds, live: the open map's lint, **Check mod**'s package
  check, the quest page's book and map flow, the open script's syntax, the faction completeness
  rules, the mod's effect scripts and the open effect's save check, and the Assets hub and Import
  page (a mod file with no licence, a queued import missing its licence, a failed import). A
  syntax error in the game's read-only script is a note, not an error, and adds no badge count.
  The dock's **Works in the original?** switch adds the export-for-the-original
  window's modding-compatibility rules to **Check mod** while it is on; each finding names its
  row of `docs/MODDING-COMPAT.md`.
  Rows read errors first, then warnings, then notes; each names where it is and what it says,
  and its **Go** opens that place (the map cell, the table row, the quest, the script line, the map
  file, the Effects editor, the Assets hub or its Import page). A row with a **Fix** repairs it in
  one click - today the mod manifest (`sfmod.json`), which a **Fix** rewrites from the project and
  then checks again. Errors and warnings count beside the tab's name and beside **Check mod** in
  the title bar.
- **History** is the project's own list of named steps: painting a map stroke, changing a table
  value, renaming a building in the Factions view. The step you are on is marked; the steps above
  it are applied, the dimmed ones below it can be redone. Click a step to jump to it: the editor
  takes the steps between back (or brings them forward again) and shows the section that owns it.
  The **Undo**/**Redo** buttons here are the same ones as in the title bar, on the same list.
  Every editor that can be undone feeds it (Map, Game data, Factions, Spells, Effects, Cutscenes,
  Campaign, Scripts). An effect edit is one step ("Ember: particle count"; a drag or a typed name is
  one step), and so is a spell assignment ("Pain hit: DefaultBlack -> Ember"). Campaign joined the
  list: every quest, text and dialog edit is one named campaign step. Spells joined it:
  every level edit is one step named after the line ("Pain: mana 15 -> 17"), and the editor
  has no Undo row of its own.
- **Output** keeps the editor's messages, newest at the bottom, in colour (errors red). The same
  lines, with every panic, go to the editor's log file (`editor.log`, in the folder the game logs
  to: see section 9).

**The Maps section's three panes.** The 3-D map is in the centre with the **tool strip** in its
top-left corner (see 5.1) and the **minimap** floating in its top-right corner: it shows the whole
map with a frame for what the camera sees, and a click moves the camera there. Under the minimap
stand the overlay toggles (tile colours, passability, the lint marks, the blocking footprint). The
bottom-left chip says what a click does now, the cell under the pointer and its height.

**The palette** (left) holds the three placement palettes **Buildings**, **Units** and **Objects**
as tabs, with the starred **Favourites**, the **Recently used** types and the catalogue's icon grid
(search, categories and "placed on this map" included). A type can be clicked (then click the map)
or dragged into the 3-D view. Drag a bar's edge inwards to fold it away, and out again to bring it
back.

**The inspector** (right) is the selected thing and the tool you hold: the active tool's settings,
the placement toggles (**Allow overlap**, **Show blocking footprint**), the selected element with its
row in the game data, and the map-wide settings under one **Map** heading (view, overlays, climate,
minimap picture, lint, map file). Nothing there starts folded.

**The status line** at the bottom shows whether the game's data is loaded (and in red or amber when
no game folder is known), the section you are on, the project file ("(no file yet)" until you save),
the mod name and version, whether the project is saved, how long ago the newest autosave snapshot
was written ("autosaved 5 min ago", only when one exists), the last edit, what you are holding for
placing, and the newest message. An error is shown in red. When nothing happened it says "ready".
At its right edge it names the language the text tables are read in (English, the game's own).
A long message keeps its state word and its file's name and shortens only the folder path in the
middle (`Created C:\…\maps\e2_Saltmarch.map`), so it never draws over the texts at the left; the
full line is on its hover.

**Empty sections tell you what to do first.** The Maps section with no map says "Open a map to start
editing it" with an **Open a map…** button. Game data, Campaign, Effects, Cutscenes and Spells name
the game folder they read and offer their **Load** button; with no game folder yet they say to
choose one in **Settings**.

**The Ember Forge skin.** The editor uses one dark palette and one set of controls in every section.
Amber means a primary action or a value you changed; blue means selection or information; red is
only for errors. Body text is 13 pt, captions 11 pt, ordinary rows are 30 pt high and rows with a
picture are 44 pt. Buttons and rail items carry named icons; hover an icon-only button to learn what
it does. In Game data details, a changed value is amber, shows the value it **was**, and has a reset
arrow. Its label explains the game meaning on hover. These are look-and-feel changes only: every
command, save path and editing step is the same. Its look and its panels are the editor's own
design; this guide describes what each one does.

## 3. Your first mod, step by step

This takes about ten minutes. It changes the terrain of the first campaign map, places a unit, makes
one unit stronger and plays the result.

1. **Start a project.** On the start page press **New project…** (or *Start page → New project*,
   or a template). Type a name and the folder that will hold everything the mod contains, pick a
   template (or **Blank mod**) and press **Create project**. The editor writes `my-first-mod.sfedit`
   and the mod's `sfmod.json` there and opens the project on the template's section. The folder is
   proposed for you: `<the OpenForce installation>\mods\<the mod id of the name>`, the folder the
   game loads mods from, and it follows the name while you type it. Type another folder if you want
   the mod somewhere else (an existing mod folder still opens from the start page). A template
   other than **Blank mod** writes a starter kit too (a sample map with one unit, and the quest, the
   copied race, the spell tweak or the copied unit it is about; section 5.8), so the new project
   holds something to look at and play at once. A project you opened before is on the start page's
   **Recent projects** list.
2. *(Optional)* **Adjust the name.** In the **Project** section you can change **Mod name (id)**,
   **Display name** and **Version** (for example `0.1.0`). The folder stays the project's folder.
3. **Save.** Press **Ctrl+S**. Everything is written into the project's folder; if you have not
   made a project of your own yet, the editor asks for its folder here instead. Do this *before*
   you edit, so every later edit lands in your mod folder and not in a scratch folder.
4. **Open a map.** *File → Open map…*, then press **OK** to take the suggested `000_Greyfell.map`.
   The Map tab shows the 3-D map and the minimap floats in its top-right corner. The original map
   file is never changed: your edits are saved as a copy in your mod's `maps` folder.
5. **Look around.** Right-drag turns the camera, middle-drag moves the map, and the mouse wheel
   zooms. Click the minimap to jump.
6. **Paint heights.** In the tool strip (the view's top-left corner) click **Sculpt** (key **1**).
   Pick **Raise**, **Lower**, **Smooth** or **Flatten**, set **Size (cells)** and **Strength** in the
   inspector, and drag with the left mouse button on the map. A second click on **Sculpt** lets the
   tool go and the pointer selects again.
7. **Paint grounds.** Click **Paint** in the strip (key **2**). Type a word in **Search** (for
   example `sand`) or open a group, pick a ground and left-drag over the map. Click **Tiles** in the
   Map toolbar above the view to see every cell's tile type as a flat colour when you need to be
   precise.
8. **Place something.** Pick the **Buildings**, **Units** or **Objects** tab in the palette (left),
   or click **Place** in the strip (key **B**), which opens the palette. Each palette is sorted into
   folding groups (units by role and race, buildings by race and job, objects by kind), every entry
   shows its picture and its name, and the search box finds a name anywhere. Click one: the palette
   says "Holding …". Move over the map and click to put it down, or drag the entry straight into the
   3-D view and let go. Where it cannot stand (water for a unit or a building, another unit on the
   cell, a building's ground covered by another building) the marker turns red, the cursor shows a
   stop sign and the inspector says why; nothing is placed. **Ctrl + mouse wheel** turns it before
   you place it. Click the same entry again (or press **Esc**) to stop placing. The types you used
   last wait under **Recently used**, and a right-click on a tile stars it for **Favourites**. A
   **Start points** (**S**) or **Portals** (**P**) click places one of those instead; the inspector
   names the start point.
9. **Select and move.** Click **Select** in the strip (key **V**) - or let go of a ground tool - then
   click a placed thing to select it. **Shift+click**
   adds or removes more; drag on empty ground to draw a box around several. Drag a selected thing
   and everything selected moves with it, cell by cell. **Del** removes the selection, **Ctrl+D**
   copies a thing, **Esc** clears the selection. Each of these is one step of **Undo**.
    **Building new shapes from pieces (kitbashing).** Walls, ruins, rocks and fences may sit on
    neighbouring cells at any angle so their models and outlines run into each other; the game
    blocks the merged ground and draws every piece. Tick **Allow overlap** in the inspector to let a
    building overlap another building or stand on a unit as well. Tick **Show blocking footprint**
    to tint the ground the pieces around the cursor or the selection block (amber: one piece, red:
    two or more). A record stores a whole cell and a whole-degree angle, nothing finer: the arrow
    keys nudge a cell, `[` and `]` turn by 15° (Shift: 1°). There is no size or height to set, and
    the game keeps only one object per cell, so a second object on an occupied cell is refused.
10. **Give one unit its own stats.** Select a placed unit. Under **Stats of this unit** the inspector
    lists its type's values. Change one (for example **Level**): only this unit gets it, and the
    value turns amber with a dot. **Reset** puts one value back, **Reset all** all of them.
11. **Change a unit in Data.** Open the **Data** tab, pick **Units**, search for a unit (the one you
   just placed shows up under the filter "placed on this map") and click it. Its values appear on
   the right with a 3-D model. Change a value, for example its level. A **reset** button next to a
   value puts back the game's own number.
12. **Save.** Press **Ctrl+S**. Everything is saved, the map included; the changed
    rows go into your mod folder as small data files (`data\…`) the game reads on top of its own
    tables. Saving the map also writes the units' own stats from step 10 there.
13. *(Optional)* **Save as...** (the project menu) writes the project and its tables into another
    folder you type there.
14. **Play in game.** Press **Play** in the title bar (or F5). The game starts on your map with your mod loaded.
    A second press of **Play** closes the first game window and starts a fresh one. The status line
    says "playing … (pid …)". The arrow just left of **Play** opens a small menu at the arrow with
    every map your project saved; pick one there to play that map instead of the open one.

If something does not work, go to section 9.

## 4. Shortcuts

| Keys | What it does |
|---|---|
| Ctrl+K | **Run a command**: every action of the editor, searchable |
| Ctrl+P | **Go to anything**: a map, a table, a row, a script, a faction, an effect, a cutscene, an asset, an NPC, a text or a spell line |
| F1 | Show every command and its key, and rebind any of them |
| Ctrl+Z / Ctrl+Y (or Ctrl+Shift+Z) | Undo / redo on the tab you are on |
| Ctrl+S | Save everything: project, map, tables, quests, dialogs, cutscenes, scripts, effects, layouts |
| Ctrl+O | Load a project or a map |
| Ctrl+1 … Ctrl+9 | The rail's first nine items: Maps, Campaign, Cutscenes, Game data, Factions, Spells, Effects, Scripts, Assets |
| Ctrl+Shift+P | Show the Problems dock |
| F7 | **Check mod**: check the saved project's files, links, scripts and mod conflicts |
| F5 | Play on the map |
| V, 1, 2, 3, B, S, P, M (Map tab) | The tool strip's tools: Select, Sculpt, Paint, Water, Place, Start points, Portals, Measure (section 5.1) |
| Alt+1 … Alt+4 (Map tab) | The sculpt brush: Raise, Lower, Smooth, Flatten (also in the Sculpt inspector, with size and strength). Like the tool keys and T, they do nothing while you type in a field |
| T (Map tab) | Toggle **Show tiles** |
| Esc (Map tab) | Let go of the thing you are holding for placing; with nothing held, clear the selection |
| Shift+click / drag on empty ground (Map tab) | Add a placed thing to the selection / select everything in a box |
| Del (Map tab) | Delete the selected placed things |
| Ctrl+D (Map tab) | Copy the selected placed thing |
| Ctrl+C / Ctrl+V (Map tab) | Copy the selected placed things with their relative layout to the clipboard / paste them at the cursor - one step, judged by the same placement rule; the clipboard survives a map change, so a camp can be copied into another map |
| Tab (Map tab) | Cycle through the things under the cursor |
| Ctrl + mouse wheel | Turn the held or selected placed thing in steps of 15° (hold Shift for 1°) |
| `[` / `]` (Map tab) | Turn the held or selected placed thing by 15° (Shift: 1°) |
| Arrow keys (Map tab) | Nudge the selected placed things one cell (right = +x, down = +y on the map) |
| Ctrl+F (in a section) | **Find in this section**: focus its search field (Maps, Game data, Factions, Spells, Effects, Campaign's Texts view, Cutscenes, Scripts, Assets, Settings) |
| Del (in a section) | **Delete** the selection where the section has that action: a placed thing (Map), the selected quest of the book (Campaign's Quests view), a timeline block (Cutscenes), a chosen import of this mod (Assets, asks again to confirm) |
| F2 (in a section) | **Rename**: focus the name field of the selected row (Game data), quest (Campaign's Quests view) or effect (Effects) |
| Ctrl+D (in a section) | **Duplicate** the selection where the section has that action: a placed thing (Map), the selected row (Game data), a faction (Factions opens the Duplicate dialog), a quest (Campaign's Quests view), an effect (Effects), a cutscene (Cutscenes), a spell line (Spells) |
| Ctrl+F / Ctrl+G (Scripts) | Find / go to line |
| Ctrl+Space (Scripts) | Offer completions for the game's script functions |
| W A S D, Q E, arrow keys, Shift (Cinematics, free fly) | Move, change height, turn, go faster |
| Ctrl+Enter (Cutscenes) | Apply the subtitle or name text you are typing into a timeline action (Enter breaks the line instead) |
| Arrow keys, Enter, Esc (Ctrl+P window) | Move the selection / open the chosen thing / close the window |

The keys follow the tab you are on: Undo on the Campaign tab undoes the campaign editor's last
step (the project History), on the Map tab the map's last edit (terrain or placement, whichever
came last). While a text field has the keyboard it keeps Ctrl+Z/Ctrl+Y (its own text undo), the
section's Find/Delete/Rename/Duplicate keys, the Map tab's Esc/Del/Ctrl+D/Tab/arrows and the
Cutscenes timeline's Esc/Del and free-fly camera keys. The section commands are in the command
palette (Ctrl+K) too; on a tab without that action they say why in the status line instead of doing
nothing.

### 4.1 Run a command (Ctrl+K) and go to anything (Ctrl+P)

The search box in the title bar (or **Ctrl+K**) opens the command palette: type a few letters of
what you want to do — *save*, *check*, *faction*, *output*, *audio* — and press Enter. Every row
shows the command, the place it belongs to and its key. **Ctrl+P** opens the same window with
everything instead of the commands: the rail's sections, the five tables, every named unit,
building, item, object and spell line, the races, the campaign's quests, the maps of the game folder
and your mod, the scripts, your mod's effects, the cutscene scripts, the Assets hub's files, the
NPCs (each platform's `n<NPC>.lua`), the text table's rows and the spell lines. Typing `orc grunt`
finds the unit; Enter opens it in Game data with that row selected. A quest's row opens its map and
the Quests view, a spell line opens the Spells editor on that line, a text row opens in Game data,
an effect in Effects, a cutscene in Cutscenes and an asset in the Assets hub.
A command that cannot act yet (Play without a map, Check mod without a saved project) says why in
the status line instead of doing nothing.

### 4.2 Rebind a key (F1)

**F1** opens the keyboard overlay: every command, its group, its key, and a **Rebind** button.
Press **Rebind**, then the key you want; **Reset** gives one command its default back and **Reset
all keys** gives every one of them back. The same list is in the **Settings** tab's **Editor** page,
**Keyboard shortcuts** fold, with **Change** and **Reset** on each row. The keys are saved with the editor's settings
(`editor-settings.json`), so they last between runs. Two rules: one key belongs to one command
(rebinding a key that another command had takes it away from that command, and the overlay says
which one lost it), and a key needs Ctrl or Alt unless it is an F-key - otherwise typing in a text
field would trigger commands. A section command (Find, Delete, Rename, Duplicate) may also use a
named key that types no text, such as Delete or an arrow key; it only fires in a section that
answers it and never while a text field has the keyboard.

## 5. The sections

### 5.1 Maps

The 3-D map is in the centre. Camera: right-drag turns, middle-drag moves, the wheel zooms.

**The tool strip** (the column in the view's top-left corner) is what a click on the map does. Each
button names its single key, and a second click on the active ground tool lets it go and **Select**
takes over (so the pointer never paints by accident):

| Tool | Key | The click does |
|---|---|---|
| **Select** | V | pick an element, Shift+click adds, drag moves, Del deletes |
| **Sculpt** | 1 | the height brushes |
| **Paint** | 2 | the ground/tile brush |
| **Water** | 3 | add water on dry ground, select water to change it |
| **Measure** | M | click two cells: the view shows the distance in walk steps, nothing is changed |
| **Place** | B | place the type the palette holds (opens the Buildings palette when nothing is held) |
| **Start points** | S | place a start point (chunk `0x37`); its **Name** is in the inspector |
| **Portals** | P | place a portal record (chunk `0x23`) |

**The inspector** (right pane) is contextual and nothing in it starts folded. It shows the active
tool's settings first, then the placement toggles and the selected element, then the map-wide
settings:

- **Sculpt** - the four brushes (**Raise**, **Lower**, **Smooth**, **Flatten**), **Size (cells)** and
  **Strength** (the edge of the ring fades out smoothly). Raise and lower move the ground at about
  400 height units per second at Strength 1; the rate follows the real time, so a slow frame moves
  it as far as a fast one (the original editor has no time-scaled rate to match - ours is stated in
  `terrain/brush.rs`).
- **Paint** - the grounds this map can use, **grouped** (Grass and plants, Earth and mud, Rock and
  stone, Sand and desert, Snow and ice, Lava and ash, Roads and floors, Other), each as a picture of
  its texture, with a **Search** field. In the tile view the tile-id picker and a legend take over.
- **Water** - one gesture: **click dry ground to add water there**, **click water to select it**.
  **Depth of new water** is how far above the clicked ground the surface stands. The list names the
  areas "Water 1, 2 ..." with the surface level and size (a click on a row also flies the camera
  there). For the selected water you can change the **Depth** (it applies when you let go of the
  field), nudge the **Surface** by -100/-10/+10/+100, or **Remove this water**; everything is undoable.
- **Measure** - the two ends, the distance and **Clear the line**.
- **Placement** - the mouse's mode, the held type's refusal at the cell under the pointer, **Allow
  overlap** (kitbashing) and **Show blocking footprint**.
- **Selection** - the selected element (next paragraph) and, folded under it, its type's table row.
- **Map** - the **Textured/Tiles** switch, **Overlays** (**Passability** tints the cells units cannot
  walk on and lists the reasons), **Climate**, **Minimap picture**, **Lint** and **Map file**.

**The floating corner controls** (over the view) are the minimap (click it to move the camera), the
overlay toggles (tile colours, passability, the lint marks, the blocking footprint) and the status
chip (the active tool, the cell and its height, the measure line).

**The Map toolbar** (above the view) names the map, switches Textured/Tiles, rebuilds the minimap and
shows the **lint chip**: "Lint: clean", "Lint: N issue(s)" or "Lint: changed" once the map changed
after the last run. The lint runs by itself shortly after every edit and its findings are in the
dock's **Problems** tab; the chip's click runs it again at once.

**New map** (*File → New map…*, also in the command palette) makes a blank map from the game's own
options: the **size** (256, 512 or 1024 cells a side, the sizes the shipped maps use), the base
**ground** (the ground table's 31 texture slots, each named by the install's own texture kind and
shown as a small swatch of the texture — EDNAV-1), a flat **height** and the **climate** (the eight
shipped weather types). It is written at once under the project's `maps/` folder (or the path you
type), listed as the project's content and opened in the Map tab. An existing file is refused, never
overwritten.

**Show tiles**: unticked, the map is drawn as the game draws it; ticked, every cell is a flat colour
for its tile type.

**Terrain and placed things** (the rule): sculpting never deletes or moves placed things - they
follow the new ground. Painting never erases the ground under a placed thing (those cells keep their
ground and the status line says how many). Water cannot be started on an object or building, and a
water level that would flood a building, portal or start point is refused with the cell named; if a
sculpt stroke lets water reach one, the water's entry in the list shows a warning, and objects and
units standing in water are counted.

**Placing** works through the palette pane's three tabs, **Buildings**, **Units** and **Objects**,
which share one catalogue with the Game data section. There are also monuments, portals and start
points for the map.
Each palette folds its entries into groups taken from the game data: buildings by race, then by
job (woodcutter, mine, production…); units by role (army unit, creature, hero, NPC, worker), then
by race; objects by kind (tree, stone, chest, corpse, decoration…), then by the game's own object
group. Typing in the search box or choosing a category opens every group that still has a match.
Every entry shows its picture and its name; hovering shows its categories. **Recently used** keeps
the last eight types of that palette at the top. Clicking the held entry again lets go of it.

**Drag and drop, and favourites.** A type can be dragged from the palette into the 3-D view: it is
held while the button is down (its ghost and its refusal follow the pointer) and released over the
map places it once; a refused drop says why and keeps the type held. A right-click on a tile stars
it, and the **Favourites** row above the grid holds the starred types of that tab, first in the pane
on every map (a right-click on a favourite unstars it; the star beside the pane's title stars the
type that is held). The favourites are kept for the session, not yet in the settings file.

A placement never covers something silently: a unit or a start point needs ground a figure can
stand on and a cell no other unit holds; a building needs its whole footprint on dry, open ground,
clear of other buildings and units; an object, monument or portal needs a cell no other one of its
kind holds, and in water it is placed with a note (a fish shoal belongs there). A refused cell turns
the marker red and says why next to the cursor and in the inspector.

**Selecting** is the **Select** tool (or any moment when something is held for placing): click,
**Shift+click** to add or remove, drag on empty ground for a box. The inspector shows the selected
thing; with several selected it says how many, and a drag or **Del** takes them all.

**A placed unit as a story character.** The inspector's **Story character** gives the selected unit
its **NPC id**, the number quests and dialogs name it by (**Free id** picks the first unused id
from 62000, **Clear** removes it), and its **Side**: neutral wildlife or one of the map's NPC
clans. A unit a quest should have you defeat needs both an id and an NPC clan; save the map and
pick it again in the quest editor to see it in the character pickers.

**A placed unit's own stats.** The inspector's **Stats of this unit** lists the unit type's values
(level, the six attributes, resistances, speeds, size, armour, experience, coins). Change one and
only this placed unit gets it: the editor makes a copy of the type for this unit in your mod's data
files (the map stores which type a unit is, never its stats), and the copy keeps the type's name,
look, equipment, spells and loot. Changed values are amber with a dot, the type's value is on hover,
**Reset** puts one back and **Reset all** gives the unit its type again. A copied unit (Ctrl+D)
shares the changes until you change one of the two. Buildings and objects have no per-instance
stats: their footprint and model belong to their type, so the inspector shows the type's values and
the fields the map keeps for one building (its player slot, level and facing).

### 5.2 The Factions editor

The **Factions** rail item is one screen for a whole race: pick it on the left, work through its
tabs in the middle, and watch the **Completeness** column on the right.

- **The list** groups the project's own races first, then the six playable races, then the
  creature and neutral races (a race added by a mod owns an extension row, which is what puts it in
  the first group). Every row shows the faction's mark (its crest on its colour) and its
  completeness (**9 / 12 done**). Type in **Find a faction** to narrow it. **New faction…** opens
  the four-step wizard. **Duplicate faction…** in the header is the same wizard, pre-set to copy
  the faction on show. One **Undo** takes the whole faction away.
- **New faction… in four steps.** **Template** picks what to start from (the six shipped races,
  another mod faction, or **Blank faction**: a small headquarters, one worker rune with its
  creature and three start buildings, nothing else). **Identity** sets the name, the colour and the
  crest. **Kit** chooses what a copy takes along (army units and their creatures, research,
  relations). **Review** lists the ids the creation will write (race, diplomacy faction, every
  building/unit/creature/item/text pair, the relation cells and the checklist score) — the real
  allocation run on a preview, so Create writes exactly what the review named.
- **Overview** names what the faction is: its race row (2022), its diplomacy faction, what it was
  copied from, the AI default and the kit's size. Its **Balance against the six** block compares
  the kit's 14 measures with the range of the six playable races, measured live from the same
  tables: buildings, start roots, build-tree depth, roster units, research rows, unit spell rows,
  goods spent (at least two), cheapest/dearest/average building cost, cheapest/dearest/average
  unit cost and worker runes, with a badge per row and a balanced count (the `faction.balance`
  probe prints the same verdict).
- **Roster** lists the monument board (the units a monument offers) and the race's other units.
  Select a unit to change its **training cost** (2028: a goods picker and an amount per row), the
  **buildings it requires** (2001 - the engine reads them as all-of: every listed building must
  stand complete before the unit can start) or **Remove unit** (its plan item,
  requirement rows, costs, equipment, spells, loot, engine row and unit row in one History step).
  The unit's **Spells** (2026) and its creature's spells (2067) are picked here too: the combo
  lists the game's spell rows by their spell line's name, a click adds one and a row's cross
  removes one, each set in one History step (the buttons beside them open the raw rows in Game
  data). **Add a unit from the game**
  under the list copies one of the game's units into this race (its creature, costs, equipment and
  a monument plan row) as one History step; a double click adds it, and `faction:add=unit,ID` does
  the same in a script.
- **Buildings & tech** is the graph described under Game data below: requirement edges, the node
  inspector, costs, produced units, research and the loop/missing/unreachable marks. **Add a
  building from the game** under the graph copies one building of the game into this race with its
  costs, ground outline and engine role - as a start root, or (when a node is selected) requiring
  that node. The copied model and footprint are written by the next Save. The inspector's
  **Produce a unit** and **Add research** pickers attach a product to the selected building;
  **Add research** copies a shipped research row (cost, time, icon, texts and the engine family
  row) onto the building. A research product's own **cost columns** (the seven goods), its
  **research time** and its **icon mesh** are edited in the inspector itself (the faction-editor
  gaps: they were Game-data-only), and a copied research row can be **deleted** there (its row
  and its engine-family row in one step, Ctrl+Z brings it back). The inspector's **Model** picker
  chooses the building's
  `script/sql_building.lua` row from the shipped building library (with its mesh names shown):
  the engine role (2033 `EngineBuilding`) stays, the 2030 footprint follows the chosen model (or,
  when that model has no footprint, the footprint of the building whose engine role it plays),
  and the 2029 rotation centre/angle follow the model. A scripted run edits the same fields with
  `faction:add=upgrade,SOURCE,BUILDING`, `faction:building-model=BUILDING,SOURCE`,
  `faction:building-cost=ID,GOOD,AMOUNT,...`, `faction:requires=BUILDING,REQUIRES` and
  `faction:life=BUILDING,N`; `faction:unit-cost=ID,GOOD,COUNT,...` and
  `faction:unit-at=UNIT,BUILDING` set a unit's costs and its required building (the 2001 row:
  the building that must exist before the unit can be produced), `faction:remove=unit,ID`
  removes it, `faction:icon=ITEM,MESH` sets a plan item's icon mesh, and
  `faction:rename-building/unit/upgrade/item/object=ID,NAME` (or
  `faction:name=TEXTID,*,WORDS`) rewrites a row's name in every language; renaming a building or
  unit also renames its own plan items (2003 `BuildingID`/`UnitID` rows of the race). A
  `faction:place-start-kit[=SEAT]` step places the start kit's buildings (AI & start) into the
  open map's starting-buildings chunk (0xB) around its first start point, owned by `SEAT` (1 by
  default) and of the faction's race. A `faction:scroll=N` step scrolls the roster's
  details or the tech inspector to its section (the scenario captures' way past the fold).
- **Economy** sets the **small, medium and large headquarters** (the first edit writes the race's
  own extension row) and shows the **worker cap** those raise (20 without one, then 30, 40, 50),
  the monument object (who raises the worker), the worker rune, the **Worker body** picker (plain
  and employed figure-part items: the six races' engine pair by default, or the race's own pair
  in chunk 2038 - the Undead choose Skeleton Normal 453 and Ashbone 499), the goods the kit spends
  and the engine's start resources. The cap and the army caps are engine constants: no faction
  row stores them. A scripted step sets the body pair with `faction:worker-body=PLAIN[,EMPLOYED]`.
- **Relations** is the faction's own row of the diplomacy table: one value per other faction, with
  **Hostile / Neutral / Friendly** presets (the engine compares the sign). The cells other factions
  aim at this one are shown below, read-only, because they belong to their row.
- **Look & names** is the faction's identity. Pick its **colour** (a palette or a `#rrggbb` field)
  and its **crest** (the editor's own symbols): the mark shows in the list, the header, the wizard
  and the try dialog. Then every name and description the faction references - its own name, its
  buildings', units', runes', plans' and upgrades' and the monument object's - with **one field per language** the game data
  carries; **Fill missing** writes the English words into every language a row lacks, and each edit
  is one named History step. The names check also fails while any name or description still
  carries the wizard's `(copy)` suffix, and the tab shows a `(copy)` badge with the count. The
  bottom of the tab names the plan icons (the check fails on a plan with no resolvable 2012
  picture, such as an empty mesh or the game's `ui_oth_dummy` red-cross placeholder) and the units
  whose portrait has no equipment or head yet, with **Open row** for the Game data row. Colour and
  crest are the
  project's presentation (the engine has no per-race colour or crest column): they live in
  `layout/factions.json` inside the project, and **Save** writes it with the rest. The game does
  not read them; they are there for projects that want to show them.
- **AI & start** edits how a computer player of this race plays a free game, then shows the race's
  start buildings and monument type. Every field starts **Automatic** (the difficulty and the
  race's data decide). You can override the **defence** (Light, Choke points, Fortified), shift the
  **attack margin**, the **first raid** and the **home crew** within fixed limits, list buildings
  the seat should build first (a **build order**; they never skip a tier or a requirement) and weigh
  the units of its **preferred army** (1 to 5). None of it changes reaction time or costs.
  **Reset to Automatic** drops the race's overrides. Each change is one History step, and **Save**
  writes them to the mod's `ai/profiles.json`, which the game reads when a free game starts. A file
  the editor cannot read is shown as such and left untouched.
- **Try on a skirmish map** in the header writes a copy of a free-game map with this faction in the
  human seat (its name text as the seat's label) into the project's `map/lanfreegame/`, saves the
  project and starts the game on it (`openforce --freegame <stem>`, the project mounted as the mod)
  with the free game's ready-made hero. **Write the map only** does the copy without starting the
  game; the map is then in the mod's own Free Game list.
- The **Roster** and **Buildings & tech** tabs show how many units and buildings the race has; the
  header and Overview spell out the units as e.g. *8 army + 6 engine/summon unit(s)* when the kit
  also carries the race's engine units (titan, towers, swarm, siege), so they agree with the
  roster's monument-board count.
- **Completeness** (with a bar for the share of checks that pass) runs the twelve checks the moment something changes: race row and relations,
  headquarters, worker, monument, building costs, reachability, army costs, start buildings, names,
  icons, relations and the AI default. **Fix** jumps to the tab that owns a failure and selects the
  object; the names and icons checks open **Look & names**, where their rows are edited. The same
  findings feed the Problems dock for the factions your project changes (for a faction that only has an
  AI profile, the AI check alone); the Completeness column says when its checks are not listed there.

Every change here is a normal table change: **Save** (Ctrl+S) writes it with the rest of the
project, and **Undo** / **Redo** work as everywhere else. Each edit is also one named step in the
project's **History** (the dock below), so you can see what you changed and jump back to it.
**New faction…**, **Duplicate faction…** and **Validate the faction** are also in the command
palette (Ctrl+K), so you can reach them without leaving the keyboard.

**The Undead example** (`apps/editor/examples/undead-faction/`) is a faction built end to end in
this editor by the scenario `apps/editor/scenarios/undead146_faction.scn`: the Dark Elf kit is
copied with the wizard, its eight roster units are removed and replaced by eight undead units
from the game's library (skeletons, spectre, zombie, ghoul, lichking; copied engine meshes by
name) with their own plan icons, 17 buildings take the game's undead building models
(148/149/153/210/211: Grave, Bone Tower, Crypt, Great Bone Towers), the race's workers wear
skeleton body items 453/499 (chunk 2038), every building and unit is priced in Stone and Wood,
every name and description (including the monument, headquarters, worker runes and plan items) is
rewritten with no `(copy)` left, an AI profile is saved and the balance block reads **balanced
14 / 14** with 12 / 12 completeness checks. The example ships as a recipe (`recipe.json`: the
mod's own keys, the game rows each copy comes from, its own names and texts - no game data);
the full mod project is built from the recipe against your install at run time
(`crate::faction::undead_example::build` in the editor crate). **Open the Undead example** and
look at it: the start page's **Open the Undead example…** button (and the same button on the
Factions page) asks for an empty folder, builds the complete project from the recipe against
your install on a background job, and opens it like any project. Without a game folder the
editor says so: the example builds from your install, so set the game folder first. A folder
that already holds files is refused - the example never overwrites your own edits. From the
command line the same entrance is `openforce-editor --undead-example DIR`. The example's story
and what it covers are described in its README (`apps/editor/examples/undead-faction/README.md`).

### 5.3 Game data

The Game data section edits the game's tables (`GameData.cff`), and shows the result of your change.

- **Friendly view** (the first switch) is the catalogue: one search, one chip per kind - **Units**,
  **Heroes**, **Buildings**, **Items**, **Objects**, **Spells** - with how many rows each holds.
  - **One search** above the chips matches the name, id, subtitle and every category label of every
    kind (all words must occur, case-insensitive). The list shows the current kind; when the search
    finds rows in other kinds, an **Also in** line under it names them with their counts - click it
    to switch kind and keep the search. There is no second search box anywhere in Game data.
  - **Filters** under the chips: **Placed on this map** (only the rows your open map uses),
    **Changed by me** (only the rows this project changed, with the count) and one menu per
    category group of the kind - Race, Role, Kind, Subtype, School, Group, Function, Loot - with
    each label's count. Several labels of one group are alternatives; across groups every chosen
    group must be met. **clear filters** resets search and filters.
  - Click a row. Its values appear in the centre, and the inspector on the right shows what names
    it and what you changed. A row reached from somewhere else (a search hit, **Go to anything**, a
    problem's **Go**, a new copy) is scrolled into view at once.
  - **Multi-select**: Ctrl+click adds or removes a row, Shift+click takes the range from the last
    pick. With two or more selected, a bar above the values says how many and offers **Set for all**
    (choose a field, type its value, **Apply**) and **Reset selected**. Both are one undo step and
    one History row for the whole selection; the list marks every changed row with a **changed**
    badge. **Clear selection** keeps the list and drops the selection.
  - **Used by** (inspector) lists the rows of other tables that name this one - an item that summons
    the unit, the unit's spell and equipment rows, the building's costs and outline - grouped by
    table and clickable: a catalogue row opens there, a child table opens in **Raw tables** at that
    row. The number beside the heading is how many links the panel lists (a table with more says
    so). **Placed on this map** appears above the list when the map uses the row.
  - **My changes** (inspector) lists the selected row's edited fields with the game's value, the
    icon and the value you set, and a reset arrow per field.
  - **Compare with original** (above the values) shows the selected row as a two-column table,
    **Original** beside **Mine**, with a reset per changed field; **Show every field** also lists
    the unchanged ones. It is the row-wide view of the amber "was X" mark the property rows carry.
  - A changed value is amber and shows the value it **was** on its right; its property row has a
    reset arrow. **Reset everything** puts the whole entry back. **Undo** / **Redo** in the title
    bar (and the History dock) cover table edits like every other editor's.
  - **Name** renames the entry (the words the game shows, in the language you are viewing).
  - **Show advanced** in the values panel also lists the id, flag and raw-byte fields; by default
    the plain values are shown with their unit ("percent of the model", "100 = normal", "copper (100
    copper = 1 silver)"). The list and the pickers show the game's own icon for each row.
  - **Duplicate as new** copies an entry (a unit with its creature, costs, loot, equipment, spells and
    name; an item with its stats; a building with its costs) to the next free id and selects the copy,
    so "a stronger version of this unit" is one click and a few numbers.
  - **Cost to build** (buildings) and **Cost to train** (units) are lists with a goods picker; a merchant
    unit also has **Sells (merchant stock)** with an item picker and the stock count. A refused value is
    explained in red under the buttons.
  - **Items**: you can replace the item's icon picture (PNG, DDS or TGA) in the inspector. The new
    picture and its quad wait for **Save** like every other edit, so **Discard** takes them back. Chests
    show their drop table, and you can add or remove drop slots.
  - **Times are seconds.** Build, research, cast and recast times are stored in milliseconds (the game
    runs 10 ticks a second); the property rows edit them as seconds ("4.5 s").
  - **Spells** opens the spell editor (section 5.11) as an in-tab alias of its own rail item: the
    levels' values, the effect each cue plays and its hooks.
- **Raw tables** (the second switch) lists every table in the database, including the ones the
  catalogue does not show (equipment, text, child row sets). Search by number, name or value, and
  pick a table with **Other table**. Every field is one property row in the same look the catalogue
  uses: the plain-language label, one value cell and the reset arrow, with the game's value shown as
  "was X" once you change it; the label's hover text names the table, the raw column and the storage
  kind. Text fields take the whole cell. Child tables under a row keep their compact grid. The toolbar
  has **Reset row**, **Add row**, **Show changes**, the display language and a line saying the changes
  are saved with the project.

**The Factions view of Game data is gone.** Its races, relation matrix and build tree live in the
**Factions** rail item (section 5.2): the race list, the Relations tab and the Buildings & tech tab.
The old **Build trees** switch is gone with it; the catalogue's **Buildings** chip shows the building
rows, and the Factions editor draws the tree.

Ctrl+S (or **Save**) writes every table change into the saved project's folder together with the
project and the map. The spell editor writes its part the same way: it has no Save button of its
own (section 5.11).

#### Build trees and new factions

The build tree is the **Factions** editor's **Buildings & tech** tab (section 5.2): one box per
building of the selected race, an edge from a building to each building that needs it, and the node
inspector. **New factions** are made there too, with the one **New faction** command; the old
**New race** button is gone. Building ids are bytes, so the command refuses politely when the
project has no free building ids left.

The rows land in your mod's `data` files with **Save**; copied building
and monument model registrations are written to the mod's own `script/sql_building.lua` and
`script/sql_object.lua`. In game, the new race's monument produces its worker. The worker can
raise copied building rows, and a copied building keeps the source's ground outline: its
footprints are written as complete outline sets in the mod's `data\2030.json` (buildings) and
`data\2057.json` (monuments), one set per copied id (see [`MODS.md`](MODS.md) section 3a).
Resource and workplace roles for copied building ids are still an engine limitation.

### 5.4 Effects

The particle editor makes and changes visual effects (the spell visuals).

On the left, **Your mod's effects** lists what your mod itself adds (**new**) or alters
(**changed**) beside the game's, and which spells use each one. Click an entry to open it. Under it,
**Changed spell cues** lists every spell moment your mod points somewhere else
("Pain hit: DefaultBlack -> Ember"); click one to change it. The list includes work that still waits
for Save.

1. Press **Load effects** (it reads the game folder the editor knows).
2. Pick a shipped effect from the list (use **find an effect**) to copy it, or press **A new effect**
   (or **Start a new effect**) to start from one simple particle.
3. The left side shows the effect as a tree: objects, their movies, tracks and elements. Click a
   row and its settings appear, with units in the labels (world units, seconds, 0 to 1 for colour).
   The track curves can be dragged.
4. The 3-D preview plays the effect. **Play/Pause**, **Restart**, **Speed**, **Frame effect** (zoom to
   fit the whole effect), **Frame each moment** (on by default: the camera follows the drawing, so a
   small burst fills the view while it burns; the wheel zooms relative to that) and **Placement** (on a figure, or a point on the ground) help you judge it.
5. Type a new name (letters, digits and underscore) and press **Ctrl+S**. The editor
   checks the file by loading it again before it trusts it.
6. **Assign to a spell...** opens a dialog: pick the spell line (search by name or number), the
   moment (**When it plays**: cast, hit, resolve, aura and so on) and the effect (the one you are
   editing, one of your mod's or one of the game's). The dialog shows what the line plays now and
   what it will play, then press **Assign**. The game chooses a spell's visual by line and moment,
   not by level, so the change applies to every level of the spell. A line whose visual is fixed in
   the game's code is refused and the dialog says why. An unsaved effect is saved into your mod as
   part of assigning it. The assignment waits for **Ctrl+S** like every edit, and one **Undo** takes
   it back.

The project must be saved first, because the effect is written into your mod folder.

### 5.5 Campaign

Use **Campaign** on the rail to look at and change the campaign: the order of maps, the doors
between maps, quests, dialogs and texts. It is **one editor**: the list on the left, the selected
record in the centre and its inspector on the right, three panes in the same look as every other
editor. The four views sit in one segment row at the top of the list:

- **Maps**: the chain in table order (the start map marked `>`, the hidden tutorial apart) and the
  **map flow** - the maps in wrapped rows, one row per step from the start, the start marked,
  an unreachable map red; each card names the portals that leave it, and a locked one says what
  opens it (the quest and hero level, or the map's own script). Click a map's portal line (or
  its row in the list) to set what opens that portal: **when a quest is solved** (search it) and/or
  **at hero level** (0 = any). The inspector shows the selected map's doors, what carries over to the
  next map under **Doors**; **Add map**, **Link unit** and **NPC script** beside it hold the forms.
  **Link unit** has no fields: its button shows the Map tab, where the selected unit's NPC id and
  side are set under **Story character** and saved with the map. The **Check** names maps no portal reaches,
  portals that lead nowhere, gates that wait for an unknown quest and gates that do not close the way
  (the line names the leaking cells; close them in the Map tab).
- **Quests**: the selected map's quest book. Pick a quest to edit it in the centre; the game's own
  quests the map's scripts name are listed under **The game's own quests** and open read-only with
  their texts and steps (their **Edit title** / **Edit detail** buttons open the one text draft).
- **Dialogs**: the selected map's NPCs. Pick one to read its tree; the inspector holds **Add a line**,
  **Quest action** (type one call such as `QuestSolve{QuestId = 9001}` and press **Add the action**;
  it lands at the end of the handler's Actions table and the whole script is checked before it is
  written) and **New handler**.
- **Texts**: the text table's ids, a search and **Only the texts not yet translated**; pick an id to
  see it in every language and edit it in the draft. A language with no text reads
  "untranslated" with an amber badge - the game would otherwise show the script's German fallback.

Things that apply to all four views:

1. The toolbar names the **campaign folder** (the campaign you are editing, e.g. `Campaign`,
   `Campaign2`), the **language** and an amber **waits for Save** badge while an edit is unwritten.
   The game folder is the one in Settings and the mod folder is your project's; this tab asks for
   neither. **Load campaign** is only there before the data is read (or after a different game
   folder was set).
2. **Save** (Ctrl+S) writes **every** edit: the quest book, its texts, the scripts that run it, a
   dialog line or handler, a text row, a removed quest and a portal lock. There is no Write button
   on any view. A second Save with nothing changed writes nothing.
3. **Undo / Redo** are the title bar's and the History dock's: every campaign edit is **one named
   step** there (new quest “The Keeper's Gate”, "text 4711 (English): edited", "npc 3260:
   add a dialog line"), whichever editor made the step before it. A sentence typed in one field is
   one step (changes within a second join). The chain forms (add a map, the first map of a new
   campaign, a new NPC script) are one step each too, and their write waits
   for the Save like every other. **Link unit** writes nothing: it sends you to the Map tab, where
   the unit's NPC id and side are edited with the map and saved with it.
4. **Go to anything** (Ctrl+P) searches the campaign's quests by name next to maps, tables, rows,
   scripts and factions; picking one opens its map and the quest in the Quests view.
5. The old page names still work in scripts and this guide: **Maps and dialogs** is the Maps,
   Dialogs and Texts views, **Quest editor** is Quests, **Map progression** is the Maps view's map
   flow (`quests:page=browse|quests|progression`).

#### The quest editor (the Quests view)

1. Pick the **map** in the Maps view first. Its characters (units that have an NPC id; select a
   placed unit in the Map tab and give it one under **Story character** in the inspector), its
   portals and its start points become the choices of the objectives.
2. Press **New quest**. Type its **Name** and **Description** (what the quest book shows). Tick **Story
   quest** for a main quest. It starts with **no objective**: add the first one under Objectives.
3. **Begins**: "when the map starts", or press **+ is solved** and search for the quest that must be done
   first (a quest of this map or one of the game's). **Leads on to** adds a follow-up: the quest you pick
   begins once this one is solved.
4. **Objectives** run in order; the player sees each one as a step in the quest book. Add one with the
   buttons under the list: **Talk to** (pick the character, type what they say and what the player
   answers), **Defeat** (pick the character; it must be an enemy), **Collect** (search an item, the
   amount), **Reach a place** (pick a start point, a portal or a character's spot, or type x and y, and the
   distance), **Deliver to** (an item, the amount and the character who takes it). The **Up** / **Down** reorder,
   **Remove** removes. The text field is the step's line in the quest book.
5. **Reward**: experience, gold, silver, copper and items (searched by name).
6. Red lines are errors that block the Save; yellow lines are hints. The inspector's **This quest's
   entry** edits the quest table's row directly; **Remove quest** waits for the Save too, so Undo can
   take it back before then.
7. **Flow** shows the quests in wrapped rows, one per step from the start; a card names the
   quests it follows. Click a card to edit it.

#### The map flow (the Maps view)

1. The view reads the campaign's maps and draws them in wrapped rows, one row per step from the
   start; each map names the portals that leave it. A map no portal reaches is drawn red.
2. The gate that locks a portal is the original's rule: a gate in front of it. The gate already
   standing near the portal is used; when there is none, a gate is placed beside the portal - move
   it in the Map tab so it closes the only way to the portal.
3. The line under the picture says whether the chosen gate really closes the way.

#### A saved game's quest book

**Open a save game…** in the toolbar shows **Edit a saved game's quests** as a fold above the
editor. It edits a saved game's quest states: choose the saved game file (`.sav`) with
**Browse...** (or type it) and press **Open**; change a quest's state or counter, give a new file
name in **Save changes as** and press **Write the edited save** - or press the one **Save**
(Ctrl+S), which writes it too. The save that was read is never overwritten, and an edited book
that is not written yet is part of the unsaved work the Close question lists.

### 5.6 Cutscenes

This tab plays the game's cutscenes and lets you correct camera points.

- Open **Cutscenes** from the rail. The **list on the left** holds the open script's cutscenes
  (each with its length and number of steps) and, under **Scripts**, every cutscene script the game
  folder carries; the filter above it searches both. A cutscene is a Lua script with a
  `CreateCutScene` table. The game folder is the one set in Settings (the project's); the mod
  folder is your project's folder, so this tab has no folder field of its own.
- The picture opens on the scene's **first camera frame**, not black, and the header names the map
  the cutscene plays on (**This cutscene's map: 003_leafshade**). The map is found from the game
  folder by the cutscene's platform; if it is missing, check the game folder in Settings.
- Under the picture is the **timeline**: one row per track (camera, actors, text and speech,
  effects, sound, script events), the blocks at their times, a ruler, the playhead and the
  timeline's verbs (Delete, Wait here, Snap, Length, Zoom, Add row).
- The row under the picture: **Play** / **Pause**, **|< Start**, **< Step** and **Step >** (jump to
  the previous or next step), a **speed** slider (0.25 to 4) and the playhead slider you can drag
  to scrub. The line below shows the time, the step number and the number of actors.
- **Speech**: spoken lines play from the game's sound files at speed 1, also when you start in the
  middle of a line (it plays from the right point). **Mute speech** silences them; the subtitles
  stay. Subtitles show the speaker's name.
- **Cutscene camera** is the view the game would use. **Free fly** lets you look around yourself:
  **W A S D** move, **Q E** go down and up, the arrow keys turn, **Shift** is faster. **Take the
  cutscene camera's place** hands the camera back.
- **Camera points**: the camera's flight is a curve through points. Drag a marker in the picture or
  select a point from the list to change its position, time and look-at; **Insert a point after**,
  **Remove point**, **Add camera point here** (from the free-fly view) and **Move point** write
  the change. Your changes go into your mod's copy of the script, never into the original; use
  **Copy the spline for this scene** / **Make this scene's own copy** first if the camera program is
  shared with other scenes. The step times and the text and speech of a line can be changed in
  the same way (**Move step**, **Write line**). The **Text** field of a line is a box that wraps and
  keeps line breaks (Enter breaks the line; clicking away or Ctrl+Enter applies it). Undoing a new
  camera also deletes the spline file it wrote, and **Set the start trigger** changes only the
  condition of its own kind and leaves the scene's other start conditions alone.

#### Creating new cutscenes

You build a cutscene from blocks on the timeline. Save the project first: new cutscenes are written
into your mod folder.

1. **New cutscene** (right bar, top): give it a title and the platform (map) it plays on. The map
   list is every campaign map the editor can find - your mod's own maps included - plus every
   platform that already has a cutscene script. The editor writes
   `script\p<N>\n0_Cutscene<Title>.lua` into your mod and adds the line that makes
   the game load it to your mod's copy of the platform's `n0.lua`. A new scene starts with a
   **default camera**: a short flight circling the first actor (or the middle of the map), so the
   picture is never black.
2. **When the scene starts** (right bar): pick the start trigger, for example "When the map
   starts" or one of the game's own conditions such as "a player unit comes into range". Fields
   that need a map cell have **Pick in the scene view**: click the ground in the picture.
3. **Blocks** (right bar): every kind of event the game's cutscenes use, grouped (Camera, Actors,
   Text and speech, Effects, Sound, Script events) with how often the original game uses it. Type
   in **Find a block** to search. **Presets** add a whole pattern at once, for example "Two actors
   talk" or "Actor walks to a point".
4. **Timeline**: drag a block onto a row at the time you want (or click the block, then the row).
   Drag a block to move it in time or to another actor's row; drag the right edge of an effect to
   make it longer or shorter. Shift + click adds a block to the selection, Ctrl + click toggles
   one, and a drag in the empty timeline draws a box around the blocks it touches; **Delete**
   removes
   them. **Snap** lines blocks up with each other and with whole seconds; **Length (s)** sets the
   scene's length; **Add row** adds an actor row.
5. **Block settings** (right bar): select a block to see all its settings, for example the actor
   (by name), the target cell (**Pick in the scene view**), the text tag and text of a line, its
   colour and the speech file (**Pick a speech file** lists the game's speech). **Apply** writes the
   change, **Revert** throws it away, **Delete block** removes it.
6. **Camera**: in a camera block's settings, **New camera for this scene** makes the scene its own
   camera flight. Then fly to a viewpoint with **Free fly** and press **Add camera point here**;
   each point's time, position and look-at can be changed in the camera points list.
7. Press **Play** to watch the result with speech and walking actors. Every timeline edit is one
   step in the project **History** (bottom dock): **Undo** / **Redo** in the title bar or the dock
   (Ctrl+Z / Ctrl+Y) take back any edit, whichever editor made it, and a click on a History row
   jumps to that step. This tab has no Undo row of its own.

The game starts your cutscene the next time the map loads with your mod (Play in the title bar).

### 5.7 Scripts

The Scripts section edits the game's Lua scripts and your mod's own.

- The **tree** on the left has **This mod** first (your own scripts, its folders open) and **The
  game** below (the shipped scripts, its folders folded; the filter opens the ones that match).
  **Rescan** reads the folders again after a file changed outside the editor.
- A game script is read-only: it shows a lock and says "(game, read-only)" above the code. Click
  it to read it, then **type in it**: the first change makes your mod's copy at the same path
  (e.g. `script\p1\Ai.lua`) and applies the change to the copy. There is no separate override
  button. The tree marks your copy **override** and the game's script **overridden** - your copy is
  what the game runs. A game script your mod already overrides opens your copy when you type in it,
  so the game's text can never overwrite changes you made in your copy.
- **Save** (Ctrl+S, the section's button and the title bar's alike) is the editor's one project
  Save: it writes the script with every other edit. It writes a file once; a save with nothing
  changed writes nothing. Long lines scroll sideways inside the code box; a tree row whose name is
  cut shows it whole on hover.
- **Undo** and **Redo** are the project's own (title bar, dock or Ctrl+Z / Ctrl+Y): every edit is
  one named step in the **History** dock, whichever editor made it. A typed run is one step. The
  section has no undo row of its own. Opening another script forgets the earlier script's steps.
- Syntax findings are not shown in a box inside the section: after half a second without typing
  (or on Save) they go to the **Problems** dock with their line. **Go** opens that line in the code
  view. The section's own line says "Syntax OK" or how many problems there are, with a **Show in
  Problems** button. The packaging check runs the same test.
- **Find** (Ctrl+F) and **Replace** / **Replace all**; **Go to line** (Ctrl+G) types a line number.
  Ctrl+Space offers the game's script functions while you type.
- **Code** shows the script as text. **Blocks** shows it as blocks: the common statements with their
  parameters as fields (add one with **+ block**, move with **up** / **down**, **remove**), and
  everything else kept as code. A change in the block view is the same as typing the text, and
  Undo works across both. **Reparse** reads the text again.

#### The block bar and typed fields

In **Blocks** view a bar on the right offers everything the game's scripts can do, so you never
have to memorise a command or a variable name:

- **Patterns** insert a whole ready-made structure as ordinary blocks: a one-time event, a quest
  step that solves one quest and begins the next, "player enters an area", a timer, a spawn, a
  dialog with answers, and setting a flag. Hover a pattern to read what it gives you.
- The intent groups (**Quests**, **Dialog**, **Spawn**, **Cutscene**, **Conditions**, **Actions**,
  **Events**, **Variables**) list the game's calls in plain language - "Quest state" rather than
  `QuestState` - with the Lua name beside it. A click inserts the call with all of its fields and
  sensible defaults filled in. **All calls by family** lists the game's full register for
  everything else.
- The search field on top filters every list at once.
- **Variables** lists the names your script sets. **Declare a variable** adds one; **rename**
  renames it everywhere in the script (whole words only, never inside a text line).

A field shows what kind of value it takes: **yes/no** values are a checkbox, a **choice** is a
dropdown of the values the shipped scripts use, a **unit type**, **item**, **spell** or
**building** has a **pick…** button that searches the game's catalogue by name, and a
**variable** field offers the names your script declares. Everything else is a text field; a
field marked **advanced** is one the shipped scripts never use, so there is nothing to suggest.

A script you never touched prints back exactly as it was - opening it in Blocks and saving
changes nothing. Your edits change only the blocks you touched.

### 5.8 Project

The **Project** rail item is your project's home page: what the mod contains, the live check, and
what **Play** starts. Under it stands the project file itself and the package.

- **What this mod contains** counts the project's folder, area by area: **Maps** (the `.map` files
  under `maps/`), **Units** (the units placed on those maps and the unit rows your mod changes),
  **Spells** (the spell rows and spell lines you changed), **Scripts** (the `.lua` files under
  `script/`, your own and your overrides), **Quests** (the quests your mod adds to a map's quest
  book), **Assets** (pictures, sounds, models and videos your mod ships), **Factions** (the race rows
  you change), **Effects** (the effects your `object/` scripts save), **Cutscenes** (the cutscene
  scripts under `script/`), **Dialogs** (the NPC dialog scripts, `n<NPC>.lua`) and **Layouts** (the
  interface layouts under `ui/layout/`). Each row's **Open** goes to the editor that owns it. The
  counts are read when the page opens and after each Save; a file that cannot be read is named
  under the list instead of being counted.
- **Live check** is the same list as the **Problems** dock: the open map's lint, the export check,
  the open script's syntax, the quest book and the faction rules. **Check the mod now** runs the
  export check (it is the title bar's **Check mod**); every row's **Go** opens the place it names
  (the map cell, the table row, the quest, the script line, the map file), and a row with a **Fix**
  repairs it in one click. The page shows the first twelve findings; the dock below lists them all.
  Entering the page runs the export check once, so it opens on the project's current state.
- **Play** is what the **Play** button (F5) starts, kept in the project file:
  - **Start** - **A map** (the usual), **The campaign** or **Free game**. The campaign and the free
    game start the game at its own menu with your mod loaded; a map starts the full game on it at
    once (its scripts, HUD and in-game menu, as a campaign or free-game start runs, with the default
    hero).
  - **Map** - the map Play starts: **The map that is open**, or one the project already saved.
  - **Install** - the SpellForce folder this project is played and read with. Empty means the
    editor's own game folder (Settings). When it names a folder, the editor adopts it as its game
    folder on opening the project, so every section reads that install.
  - **Language** - the language your mod's texts are written in. Changing it changes the editor's
    one language setting too.
  - **Play now** saves everything and starts the game as the card says. The title bar's Play button
    and its arrow name the same target.

**Project file and package** (below the hub) holds the file's own fields: **Mod name (id)**,
**Display name**, **Version**, **Needs these mods** (one mod id per line) and **Content files**,
which the editor fills in as you save maps and scripts. A note says "The project is valid." or
tells you what stops it from being saved or packaged. **Package and publish** is section 6.
**Interface skins** and **Interface layouts** are edited in **Content → Assets** (section 5.9);
this page has the **Open the interface tools** button to it.

**Reopening puts you back.** The project file keeps the tab and the selected item you had when you
last saved (a table row, a spell line, a quest, a race, an open script, an asset). Opening the
project again shows that tab with that item selected. A tab switch updates that bookkeeping in the
project file at once (only the `.sfedit`, never the mod's files); the selected item is written with
the next Save. The editor's own settings reopen the last project, its map and the camera at start
(section 10); the project file carries its own place, so a project you open from the start page
comes back where you left it too.

**Templates write a starter kit.** A project made from a template is not an empty skeleton: every
template except **Blank mod** writes a generated sample map (64 × 64 cells, flat ground, a start
point and one unit) and lists it as content, so Play has something to start. On top of that the
template adds what it is about: **Quest with dialog** a quest with one "reach a place" objective in
the first campaign map's book, **New faction (copy a race)** a copied playable race, **Spell with a
new effect** a spell row whose mana is raised, and **Re-balance units and items** a copied unit with
a stronger armour value. Every piece is an ordinary edit you can change or remove; **Blank mod**
still starts empty.

### 5.9 Assets: your files and the game's

**Assets** (in the **Content** group of the rail) is one section with five pages: **All assets**,
**Import**, **Interface skins**, **Interface layouts** and **Packs (.ofpak)**. The left pane lists the pages and the four
kinds with their counts.

#### Browsing

**All assets** lists every file your mod and the game hold as tiles: **Pictures** (the mod's KTX2,
DDS, TGA and PNG files and the game's textures), **Sounds & speech** (the media player's own list, so
every sound it can play is here), **Models** (`mesh/` and `skinning/`) and **Videos** (the game's
movies and your mod's). The first line of a tile is its licence and author when your mod imported
the file, else its form and size; **This mod only** hides the game's files, the search filters by
name, form and licence, and more than 240 matches say so and ask you to narrow the search.

Click a tile to open the inspector: where the file comes from (**This mod** or **Game files**), its
kind, form and size, its licence, author and date, and what the file plays as. A picture shows a
large preview; a sound shows its waveform and length in the tile and on the inspector, and **Play
the sound** plays it (the player below is the same one **Sound and video…** uses, section 5.10); a
movie has **Play the movie**, and a movie that was converted shows its first picture in the tile
while one that is still the original `.bink` says so. A file your mod imported can be removed
here (**Remove…**, it asks first): the file, its sidecar and its record leave the mod together.

**Several tiles at once.** A plain click chooses one tile; **Ctrl+click** adds or removes one;
**Shift+click** takes every tile between the last click and this one. While more than one is chosen
the inspector shows how many, their names, and the forms below, which then apply to all of them.

**The shortlist.** **Add to the shortlist** in the inspector stars a tile (the star shows on it), and
the multi-selection's panel stars or un-stars all of them. **Favourites only** in the left pane shows
just the starred files. The shortlist is saved in the project file, so it comes back when you open
the project again; starring a tile counts as a project edit and waits for **Save**.

**Licence and credit for several files.** Below the asset's facts the inspector has one licence,
author and attribution form for every chosen file that your mod imported. **Set on the chosen
files** writes the three fields into each file's record in `imports.json`; a game file or a file
placed by hand has no record to correct and is skipped, and a selection of only such files says so.
Like every editor write it is written by **Save** (Ctrl+S) and **Discard** leaves the records as
they were.

**Where is this used.** The bottom of the inspector lists the places the game names the chosen file:
the game-data rows whose model field holds a model's name, the meshes whose materials draw a
picture, the cue of the game's sound table (`script/DrwSound.lua`) that lists a sound, and the Lua
scripts that mention it. Click a place to jump to it: a row opens in **Game data** (Raw tables), a
mesh becomes the hub's own selection, a script opens in **Scripts**. The line above the list says
how many files were read; the scan stops at a limit on a huge install and says so, so treat a short
list as "nothing found among the files it read", not as a proof that nothing uses the file.

#### Importing

The **Import** page takes your own pictures, sounds and models:

1. **Drop the files anywhere on the section**, or type a path and press **Add**. The editor guesses
   what each file is from its bytes and shows a preview (a picture thumbnail, the format and length
   of a sound, the joints and textures of a model).
2. Fill in the **licence** (for example `CC0`, `CC-BY-4.0` or `own work`) and the **author** once for
   the batch, and tick **I may use these files under this licence**. Both fields are required and
   nothing enters the mod without the tick; the mod records them in `imports.json` beside the file.
   A file your mod already imported keeps its licence, so it is asked only once per asset.
3. **Apply to the queue** fills the queued files with the batch's licence; a file that already has
   one shows it in green, a file that still needs one in yellow.
4. Press **Import all**. The results below say what each file became; a file that fails stays in the
   queue with the reason. The files and their `imports.json` records wait for **Save** (Ctrl+S), so
   **Discard** leaves the mod as it was; the Assets pages already list and preview them. **In the
   mod** lists every finished import with a **Remove** that asks
   first (the file, its sidecar and its record leave together).
5. **Name a new model for the game** (a folding section) ties an imported model to a table row: pick
   what it is for (item, head, object or building), type the row's number, choose the fields to name
   and a short model name, then **Write into the mod's table**. Only that row changes.

The drop target is the whole section: drag files from Explorer over it and they land in the queue,
whichever page you were on. The project must be saved first: the import goes into the mod folder.

#### Interface skins

The game's interface pictures, sorted by screen, as thumbnails. Pick a screen and a texture to see
it large, next to the shipped file. To replace it, type the path of a PNG, DDS or TGA picture and
press **Replace…**. The picture is stored under the original's own name and file type in your mod's
`texture` folder — at **Save** (Ctrl+S), like every other edit: **Discard** takes it back.
**Restore original** removes your replacement at that Save. A
different picture size gets a warning, not a refusal. The project must be saved first so there is a
mod folder to write into.

#### Interface layouts

The page has two tools: **Buttons** (the game's own screens, moved) and **Whole UI** (a mod's
own interface, authored).

**Buttons.** Pick a screen (HUD, Main menu, Custom campaigns); it is drawn with the game's own art on the
1024 x 768 canvas, with an outline on every button (blue: as in the game, green: changed, yellow:
picked; the name appears beside the picked or hovered one). Drag a button to move it, or type x, y,
width and height; for the HUD's Options, Monument, Formation and Inventory buttons choose what the
button does from the **Action** list (the game's own actions only; the button then wears that
action's picture). The HUD's portrait and command slots are fixed. **Save layout** stages
`ui/layout/<screen>.json` with only the changed buttons and says so in the status line
("Staged …; Save writes it"); **Save** (Ctrl+S) writes it into the mod folder, and a screen with
nothing changed stages the file's removal. **Reset control** and **Reset all** undo. The project
must be saved first. The format is in `docs/MODS.md` section 10.

**Whole UI.** The second tool authors a whole interface instead of moving existing buttons: a
document of screens and elements, written to `ui/screens.json` of the mod (see `docs/MODS.md`,
section 10).

- **Screens.** Pick a screen from the document, or type a name and press **New screen**. The
  screen's **Base** says what it draws over (the HUD, a menu, or nothing), its **Scale** is `ui`
  (design units that grow with the window: about 1.5 at 1080p, 2.0 at 1440p/4K, so a wider screen
  shows more and not a bigger frame) or `fixed` (the old 1024 x 768 canvas), and its title is what
  the lists show.
- **Resolution and UI scale.** The canvas previews the screen at 1920x1080, 2560x1440,
  3840x2160 or 3440x1440; the **UI scale** slider is the player's multiplier (0.5 to 3.0).
- **Elements.** **Add** puts an element of that kind on the screen: panel, button, label, image,
  bar, list, minimap, portrait, action grid, dial (the day/night sun-and-moon strip beside a
  clock) or custom (the name field beside the palette names it;
  empty, the kind names it). The canvas draws every element where the game would, the topmost
  under a click is picked, and a drag moves it; the grid is 100 design units.
- **The element's fields.** Name, kind, anchor (nine places of the screen or of its parent),
  x, y, width, height, text, font face (4-9), art name (the game's own UI art), colour
  (`#rrggbb` or `#rrggbbaa`), tooltip, value (a bar's percent), visible, the window widths
  it shows at (in design units), **Inset** (draw the art as a nine-slice with that corner
  inset: corners whole, edges stretched along one axis) and **Live source** (the game value
  the element shows: `resource.0`, `clock`, `selection.life`, `party.0.name`, `quest.0`, … -
  the text, bar, picture and enabled state come from the game each frame). **Action** binds
  one of the game's HUD commands, a control-group tab (`group.1` .. `group.6`), **Idle**
  (`idle-worker`), **Army** (`army`), a quick command of the selection (`mode.move`,
  `mode.attack`, `mode.patrol`, `mode.hold`, `mode.role`, `stop`), the build menu (`build-menu`,
  a floating panel of its own) or a main-menu button (`menu.continue`,
  `menu.campaign-1` .. `-3`, `menu.freegame`, `menu.custom`, `menu.settings`, `menu.credits`,
  `menu.exit`). A button's **tooltip** is shown in the game: its first line is the title.
- **Host-drawn elements.** A minimap, portrait, action grid or dial draws the game's own content;
  its children draw **over** it (a frame art and a level badge on a portrait, a count on a
  multi-selection cell). An action grid shows one row (the selection's commands) and a second
  only when the avatar also has quick spells; its colour, border and padding frame only the
  rows it shows. Useful sources: `portrait.multi.0` .. `11` (with `.count`) and
  `portrait.multi.any` for the multi-selection (tick **fit** on its panel and the frame ends at
  the last group shown), `commands.quick` and `mode.attack.on` for a
  quick-command column, `build` / `build.open`, `quest.update` / `quest.head` / `quest.any` for one quest place, `workers.idle.count`,
  `feed.any` for a notice feed that disappears when empty. An element whose source is
  `build.panel` draws nothing itself: it is where the build panel opens (its right edge and top)
  and how tall the panel may get; a longer board scrolls. A one-line text too wide for its element
  ends in `...`; switch on wrapping to show all of it.
- **Frames and text.** **Border** draws a closed frame of that colour inside the element (the
  width beside it, in design units; the corners always meet), **Padding** keeps the element's
  text and children that far from its edges, **Bar fill** draws a bar as two plain colours (its
  colour is the track), **wrap** breaks a label's text onto more lines at its width, and
  **canvas (fixed)** measures one element on the 1024 x 768 canvas (a menu button laid exactly
  into the frame the menu picture bakes in). An element with its own colour or border draws no
  piece of the game's art under it; a transparent colour (`#00000000`) groups children and
  draws nothing. A label with **Bar fill** and **Border** is a badge (its fill under the text).
  Children nest four levels deep at most; a deeper one is dropped when the game reads the file.
- **A replacing main menu.** A `main-menu` screen with `main-menu` in **Replaces** is the whole
  menu in the game: the original buttons are hidden and the document's `menu.*` buttons run the
  menu (Continue is disabled without a save, the add-on campaigns hide when not installed).
- **Replaces.** The screens' header names the game screens the document draws instead of
  (`hud` by default for a HUD screen): the original screen's picture and hit tests are skipped,
  not merely covered. An empty field is an overlay.
- **Lua handlers.** A scripted element names a function of the mod's Lua scripts with
  **Lua handler**: the list holds every global function found under the project's `script/`
  folder (the file each comes from is what the picker read), a typed name is accepted, and a name
  the scripts do not define is marked. In the game the click runs it in the mod's sandbox under
  the event handler's instruction budget; it may return a line the HUD shows.
- **Undo and Save.** Every edit is one **Undo** step (**Redo** puts it back). **Save document**
  stages the file for the one Save (Ctrl+S), which writes it into the mod folder; the exported
  `.ofpak` carries it with the rest of the mod.

The project must be saved first, so the document has a mod folder. `apps/editor/examples/ui-combined/`
is a worked example: the combined HUD (compact clusters with the world between them: resources
top left; day/night dial, clock, build, inventory and menu top right; the square portrait with
its quick-command column bottom left; the one-row action grid and the multi-selection bottom
centre; the minimap with the original monument, formation, idle and army buttons bottom right),
main menu, load/save, settings and Escape screens with their Lua handlers.

#### Packs (.ofpak)

Type a pack's path and press **Open** to browse one `.ofpak` at a time: a folder tree of its
entries, each with its compression (stored or zstd), sizes and crc32 hash. Pick an entry to see
its facts and, when it is text, a preview of it; a **picture** entry draws itself and a **sound**
entry draws its waveform with its length, both decoded from the pack
without extracting (a large entry still needs **Extract selected** — it writes it under the folder
you name, keeping its archive name as its path).
**Stage removal** and **Stage replacement** (from a file you name) and **Stage addition** (a new
entry name and its file) collect changes; **Save to new pack** writes them to the pack named in
**Save as** — verified entry by entry and written atomically, so the pack you opened is never
half-changed — and the page then browses the saved pack. A pack written by current tools also
opens in 7-Zip as a ZIP archive: stored entries extract there everywhere, zstd entries in 7-Zip
24.01 or newer.

The old names still work: **Import** opens the Import page, and **UI** (the old names for the two
tools under Project) opens Interface skins.

### 5.10 Hearing the game's sounds and watching its movies

**Sound and video…** in the project chip's menu opens the **Sound and video** window. Closing it silences it. It reads
the install exactly as the game does, so an archive-only install (`base.ofpak`, `audio.ofpak`,
`videos.ofpak`) works, and your mod's own files are included.

**Sounds.** The list holds every sound under `sound/`: effects, unit and combat sounds, spells,
interface sounds, ambience, music and speech, each once (a converted `.opus` is the sound that
plays, as in the game). Type part of a name in **Search**, or pick a group (the groups follow the
file names: `atmo_` ambience, `battle_` `step_` `idle_` `work_` units and combat, `spell_`, `ui_`,
`object_`, music tracks, spoken lines). **Play** starts a sound through the audio device and
**Stop** ends it; below the list are the file's format, a position bar, **Stop**, **Volume** and **Loop**.
A sound that cannot be read or decoded says so in a line under the window instead of failing silently.
Elsewhere in the editor a **Listen** button plays a sound through the same voice, for example beside
each file in the cinematic editor's **Pick a speech file** list and beside the found speech file of a line.

**Videos.** The **Videos** page lists the movies of `videos.ofpak`, a loose `videos` folder and your
mod's `videos` folder. **Play** opens one; **Pause**/**Play**, the seek bar and **Volume** control it.
The picture and sound are the ones the game's player decodes (AV1 or H.264 video, Opus or AAC sound),
and the sound is the clock. A seek decodes again from the start of the movie up to the new position
(the picture reads "loading" for a moment; long movies take a few seconds). A movie that is still
the original Bink file is listed but cannot play until the setup's video step has converted it.

For scripted runs the step `media:STEP` drives the window: `open`, `page=sounds|videos`,
`search=TEXT`, `category=ambience|units|spells|interface|world|music|speech|other|all`,
`play=NAME` (a sound's name or a part of it), `stop`, `loop=0|1`, `volume=0.0-1.5`,
`video=STEM`, `pause`, `resume`, `seek=SECONDS`.

### 5.11 The Spells editor

**Spells** in the rail's Game data group opens the spell editor. It is a section of its own: three
panes in the same look as Game data and Factions. The Game data tab's **Spells** chip shows the
same editor if you are already there (an older name, kept working), and the start page's **Spell
with a new effect** template opens that chip.

- **Spell lines** (left): the line's search matches its name in the language you are viewing, its
  handle (`ui_spell_…`) and its id. **Changed only** keeps the lines with an edit. The lines are
  grouped by magic school (fire, ice, black, mind, elemental, no school); the school of the rows
  at the top stays pinned while you scroll. Each line says how many spell rows it has and their
  requirement levels, as the data has them (Pain: "21 rows · levels 1..20, 101"; the second
  Decay line, 17, is an unused record: "unused: no spell rows"). The selected line is amber and
  a **changed** badge marks a line you edited.
- **The line** (centre): its school, rows and their levels, handle, flags (aura, portrait icon) and the
  handler the game runs, with the handler's shape and the values it reads. Below it the **level
  rows**: one row per level with mana, cast time, recast time, range, target relation, target kind,
  effect power, effect range and the **Params** switch. A value is edited in place; times are
  seconds (10 ticks a second), and **Show advanced** switches to stored milliseconds and every
  `Parameter n`. The table is wider than the centre pane on a 1280-wide window: the bars under it
  are always visible, so scrolling sideways reaches the last columns (**Target**, **Effect range**,
  **Params**, **Reset**). The **Effect values** grid under the table edits the selected level's handler
  parameters with their plain names ("Damage", "Interval", …). **Reset** on a row puts that level
  back; **Reset line** above the panes puts every level back in one step.
- **Visual effects** (right): the cues the line plays, one entry per moment the engine emits a
  record - **cast**, **resolve**, **hit (a figure)**, **hit (the world)**, **damage over time**,
  **resisted**, **resolve (self)** - each with the effect name the game's register table gives the
  line's record type. **Preview** plays that effect in a live 3-D preview at the top of the centre
  pane (the same preview the Effects editor uses; **Stop preview** ends it). **Show in Effects**
  opens the effect in the Effects editor: it copies the shipped effect first (its name gets
  `Copy`), so the game's own effect is never overwritten. **What the cue draws** shows the effect's
  object tree, movie and tracks. The `hit = "…"` field under a cue is the line's own entry in the
  mod's copy of the effect register script: type another effect's name and **Apply to the mod**
  writes it; the rest of the file stays the game's. A record type the register file does not name
  in a `SpellEffect` table is read-only and says so.
- **One Save, one History.** The editor has no Save or Undo button of its own. **Save** (Ctrl+S)
  writes the spells with the tables, the map and the scripts; the line above the panes says whether
  an edit is waiting. Every level edit is one named step in the dock's **History** ("Pain: mana 15
  -> 17"), and Ctrl+Z / Ctrl+Y there take exactly that step; a click on the step shows this editor.
- **Scripted runs** use `spells:load=INSTALL`, `spells:line=ID`, `spells:set=SPELL,FIELD,VALUE`,
  `spells:cue=LINE,KIND,NAME`, `spells:effect=LINE,KIND`, `spells:preview=LINE,KIND[,SECONDS|peak]`
  and `spells:stop`, for captures and for checking a value without a person at the keyboard.

## 6. Sharing a mod

Everything for sharing is in **Mod settings → Package and publish**. Save the project first.

1. **Mods folder (for the conflict check)** – the folder with `mods.json`, usually filled in from your
   game folder. The check uses it to find mods that change the same rows as yours.
2. **Output folder** – leave empty for a `dist` folder beside the project.
3. Press **Check**. It lists findings in three colours. A red **error** blocks the export, a yellow
   *warning* does not. It looks at: the mod's `sfmod.json`, each content file (maps are checked with
   the same lint as in the Map tab), the data files, imports, scripts (syntax) and conflicts with
   other mods.
4. Press **Export .ofpak**. It writes `<mod id>-<version>.ofpak`, one file that holds the whole mod.
   The project file, older packages, temporary files, hidden files and the `dist` folder are left
   out. Send this file to other players.
5. **Publish into the game** writes the same package into the game's own mods folder as
   `<mod id>.ofpak`, so the game loads it at its next start. Press **Publish**; when the mod's
   earlier package is there, the editor asks first and **Replace** overwrites exactly that one
   file (other files in the folder are never touched). The mod id is the one in your
   `sfmod.json`, the same id the editable folder carries, so one mod is never loaded twice. While
   the editable folder `<mods folder>\<name>\` exists, the game uses that folder copy instead of
   the package: publish to play a mod you do not keep as a folder, or after you move the folder
   away.

**Installing a package** (yours or someone else's), in **Install a package**:

1. Type the path of the `.ofpak` and the mods folder to install it in.
2. Press **Install**. The editor checks the package, copies it to `<mods folder>\<id>.ofpak` and
   adds it to `mods.json` as enabled. It never overwrites a package that is already there: remove
   the old one first.

Players can also install by putting the `.ofpak` into their mods folder and listing it in
`mods.json`. See [`MODS.md`](MODS.md) for the rules and the load order.

### Publishing to the mod repository

OpenForce has a community mod repository (the signed index the setup's browser reads, see
[`MODS.md`](MODS.md) section 11). **The editor uploads nothing and makes no network call.** You
host the `.ofpak` yourself (for example as a GitHub release asset); the editor signs it and writes
the files the submission form asks for. The steps are in **Mod settings → Package and publish**:

1. **Export .ofpak** as above (the check must pass). Publish signs the exported
   `<mod id>-<version>.ofpak` in your output folder.
2. **Originals hash list.** The check compares your mod against the hashes of the original game
   files. Ask a maintainer for `originals.sha256` (or make one yourself from a clean install:
   `sfkit command call mods.repo.originals-hashlist --params '{"dir": "<install>"}'` — hashes
   only, never the files), or put it at `%APPDATA%\OpenForce\originals.sha256` (Linux/macOS:
   `~/.config/OpenForce/originals.sha256`) and leave the field empty. With a list set, the check
   **refuses** a file byte-identical to an original game file, a converted output of an original
   (`textures_hd/*.ktx2`, `models_hd/*.glb`, `audio/*.opus` in `converted.sha256`), a whole
   `data\GameData.cff` (or a `.cff` holding 32 or more tables) and an edited derivative (a mod
   file at an original's path or at the path a stock setup converts to from an original - those
   are refused for now). The repository's CI runs the same check as a hard gate.
3. **Author key.** Choose a password (at least 8 characters) and press **Create author key**. The
   editor stores a password-protected Ed25519 minisign key pair in
   `%APPDATA%\OpenForce\publisher\` (`~/.config/OpenForce/publisher/` on Linux/macOS) as
   `author.key` (secret) and `author.pub` (public). **Back up both files now and keep them safe**:
   the first accepted submission pins `author.pub` to your mod id on every player's machine, and
   only a release signed by that key updates the mod automatically (a lost key needs an
   index-signed key transfer that players confirm). An existing key is never overwritten.
4. **Release details.** Fill in the name, summary, description, authors, **licence (an SPDX
   expression such as `CC-BY-4.0` — required)**, whether the release may be mirrored
   (`redistributable`; when off, the repository only links your URL and never mirrors or archives
   the file), kind, tags (from the fixed list), optional homepage, and the **download URLs** where
   you host the `.ofpak` (one `https://` URL per line, up to 16). `Requires OpenForce` is `*` or
   `>=X.Y.Z`; the changelog is optional.
5. Press **Publish release**. The editor verifies the package, hashes it (SHA-256 and mod hash;
   a package over 2 GiB gets parts of 2 GiB), signs the six-line release statement with your
   author key and writes two files beside the package:
   - `<mod id>-<version>.release.json` — your mod's index entry carrying this release (metadata,
     author key id, size, SHA-256, mod hash, URLs, signature);
   - `<mod id>-<version>.ofpak.minisig` — the detached minisign signature over the package bytes.
6. Upload the `.ofpak` to the URL(s) you gave, then press **Open submission form** and paste the
   contents of the `.release.json`, the single line of `author.pub` and tick the submission terms
   (they are your licence, your rights, no original game data, no native code). The repository's CI
   fetches the package, checks its size,
   SHA-256, mod hash, package verify, your signature and the originals check, and opens a pull
   request with `mods/<id>.json`. **Open my release page** opens the public page of your mod once
   the repository is live. The repository's own address is in the fields under the panel's
   defaults while the community repository is being set up.
7. Updates: bump the version in the project, export and publish again with the same author key
   and submit the new record. An update signed by your pinned key merges automatically; a new mod
   is reviewed by a maintainer first. Never reuse a version for different package bytes.
8. **What the editor still refuses:** native code (`.asi`, `.dll`, `.exe`), a package whose id or
   version does not match the manifest, a URL that is not `https://`, a missing or malformed
   licence, and an empty author key password. No token or account exists in the editor (D13).

### Export for the original SpellForce

The `.ofpak` package is for OpenForce. To run a mod in the **original** SpellForce 1.66, use
**Export for the original SpellForce...** (the project chip's menu, or Ctrl+K). Save first: the
export reads the saved files. Choose an empty folder outside the game and the mod, then the parts:

- **Game files** - maps, scripts, textures, models, sounds and the campaign list, laid out as in
  the game folder. A map saved as `maps\<name>_edited.map` is written to the original map's path.
  With **DDS and WAV** on, KTX2 pictures become DDS and other sound formats become WAV.
- **data\GameData.cff** - your game's database with the mod's data edits. **It holds the original
  game's data: use it in your own game only, never share it, never put it into your mod.**
- **SFSF plugin stub** - C++ for the SpellForce Script Framework: your `job =` spell lines and
  custom buildings. You compile it yourself; the editor does not.

The report lists what was written and, for everything left out or changed, the row of
[`MODDING-COMPAT.md`](MODDING-COMPAT.md) that says why. Two files on one path refuse the whole
export. Copy the files into your game folder yourself, after a backup. Turn on
**Works in the original?** (the Problems dock) to have **Check mod** report the same limits while
you work.

## 7. Working with a project

- A project is a `.sfedit` file. Its folder is the mod. Keep one folder per mod.
- **New project…** (start page or the project menu) asks for a name and a folder in one step and
  writes the project and its `sfmod.json`; the folder is proposed under the installation's
  `mods\` as `<mod id>` and follows the name, and the start page lists the projects you opened last.
- The project file also keeps where you left it: the tab and the selected item of the last Save
  (section 5.8). Opening the project again returns to them, whichever way you open it.
- The **Play** card on the Project page (section 5.8) stores what the Play button starts - a map,
  the campaign or the free game - with the install and the language, in the same project file.
- **Save** (Ctrl+S) saves everything the editor holds, the open map included. **Save as…** (project menu) saves the project
  under a new name or folder.
- A map you edit is saved as `<mod folder>\maps\<name>_edited.map`. The original stays untouched.
- If a project has no saved file yet, edits that need a mod folder (table changes, scripts,
  effects, skins) ask you to save it first.
- Undo and redo follow the active tab. The map keeps one history for terrain, water and
  placement.
- **Autosave** writes a snapshot of the project and its text files into `<mod folder>\.autosave\`
  every two minutes while there are unsaved changes, and keeps the last ten. The snapshot holds what
  you have not saved yet — the dialog, quest, cutscene or script you were editing is in it with the
  text on screen — so a crash does not cost that work. **Settings** tab → **Autosave**
  turns it off, changes the interval and the count, writes one now, and restores one. A snapshot is
  never part of a package. Imported pictures, models, sounds and videos are not copied into a
  snapshot: they are inputs, not edits.
- **Closing and starting.** Unless you turn it off in **Settings** tab → **Startup**, the editor reopens the
  project you had, its map, the camera and the section when it starts. **Start page** in the project
  menu shows the start page again; **Close the project** asks about unsaved work (Save, Discard or
  Cancel) and returns there.

## 8. What the editor never does

- It never changes the installation's game files. The only things it writes there are your mods,
  under the installation's mods folder: a new mod's own folder and the package **Publish** writes.
- It never changes the original map: it saves an edited copy in the mod.
- It never overwrites a saved game: the quest book writes to a new file.
- It does not ship any game data. Everything it shows is read from your own installation.
- It makes no network call and uploads nothing. Publishing signs the package locally and writes
  the release record beside it; the **Open my release page** and **Open submission form** buttons
  only open your own browser.

## 9. Troubleshooting

**"Choose your SpellForce folder to start" stays on screen.** The folder you typed has no
`data\GameData.cff`, or is neither layout (no `pak\` folder and no `base.ofpak`). Use the game's
own folder, not a subfolder.

**The Data, Campaign, Effects, Cutscenes or Spells section shows its data is not loaded.** That
section has not read the game's data yet. Press its **Load** button. The editor finds the game
folder itself when you start it with the `SPELLFORCE_INSTALL` environment variable set, and
otherwise remembers the folder you typed under the title bar or chose in **Settings**.

**Pictures are missing (icons, models, ground textures).** Art is read from the installation's loose
files, its `.pak` archives or its `base.ofpak`, and the converted art from the folder packs
(`textures.ofpak`, `textures_hd.ofpak`, `models_hd.ofpak`, `faces.ofpak`, `audio.ofpak`). If the
folder is wrong or only partly installed, you see blanks and a message like "the install's art
does not open". Check the game folder. For the HD art the game uses, run the setup program once
(see [`USER-GUIDE.md`](USER-GUIDE.md)).

**A script is greyed out and Save does not work.** Scripts from the installation are read-only.
Type in the script: the first change makes your mod's own copy and lands there; Save then writes
the copy. If your mod already overrides that script, the editor opens your copy instead of changing
it from the game's text.

**Save is greyed out.** Nothing is unsaved: the tooltip says "Everything is saved". A project
without a file yet saves through the Save dialog the first time.

**Play says "play failed".** The editor looks for `openforce.exe` (or the older `spellforce.exe`) in its own
folder, or in `target\<profile>` above it. Put the editor and the game program together.
Also check that the map was saved: a map that failed to save cannot be played.

**Export .ofpak is greyed out.** The check found an error. Read the red lines: they name the file
and what is wrong (a missing file, a script with a syntax error, a data file that does not parse).
Fix it and press **Check** again.

**My table change does not show in the game.** Table changes only reach the mod through **Save
changes to mod**. Check that the file `data\<number>.json` exists in your mod folder, and that the
mod is listed and enabled in `mods.json`. Another mod later in the list may change the same row;
the package check names such conflicts.

**A change I made looks wrong and I cannot find it.** Undo (Ctrl+Z) walks back through the active
tab's edits. **Reset row** (All tables) or the small **reset** next to a value puts the game's own
value back.

**I lost work and did not save.** Leaving with unsaved work (New, Open, Close the project, the
editor's close) asks first, so this should not happen by accident; **Discard** is the one answer
that throws the edits away. If it did: open the **Settings** tab (rail, bottom), its **Autosave** page, and look under the snapshot list:
every two minutes a snapshot was written while you worked. Pick the newest one you want and press
**Restore**: its files replace what is in the mod folder, the project and the map are read again,
and files you made after the snapshot stay. If no snapshot is listed, autosave was off or the
project had no unsaved edits.

**Where is the editor's log?** The editor keeps no console window in a release build: everything
it prints, and every crash, goes to `editor.log` in the folder the game writes its logs to - the
`logs` folder beside the editor program (in the OpenForce folder), or `%LOCALAPPDATA%\OpenForce\logs`
when that folder cannot be written. The `OPENFORCE_LOG_DIR` environment variable names another
folder. Each start moves the previous `editor.log` aside as `editor-<date>-<time>.log` and keeps the
newest ten runs, so an old log of a problem is still there after you restart. The dock's **Output**
tab holds the same messages of this run.

## 10. The Settings tab

**Settings** is the last item of the rail (Ctrl+, or Go to Settings in the command palette opens
it too). It opens as an ordinary tab in the main area, not a separate window, and it is the one
place for the editor's own choices. Its pages sit across the top and the page you last looked at
is remembered between visits and runs; the search field beside the title filters every page at
once (all of the query's words must match a setting's name, hint or keywords; **Clear** returns
to the page). Choosing another section switches away from the tab like any other section;
nothing stays floating over the workspace.

- **Project**: the **Game folder** the editor reads (with **Change**, and whether it reads and
  whether it is a `pak` tree or a packed install), the **Mod folder** of the open project, and
  **Open project…** / **Save as…**.
- **Editor**: the **Interface scale** (80–200 %, applied at once; 100 % resets it), the
  **Language** the game's texts are read in (the one language setting: the pickers in **All tables**,
  Campaign and Cutscenes read and change the same value, so a choice in one shows in the others and
  in the status line), and the **Keyboard shortcuts** fold: one row per
  command with its key, **Change** (press the new key; Esc cancels), **Reset** and **Reset all
  keys**. The F1 overlay shows the same map.
- **Autosave**: on/off, every how many minutes, how many snapshots to keep, **Autosave now**, and
  the snapshot list with **Restore** per snapshot.
- **Startup**: whether the last project, map and camera reopen at start, **Show the start page**
  and **New project…**.
- **Recent projects**: the list the start page shows and **Clear the list** (the files stay).

Everything is remembered in `%APPDATA%\OpenForce\editor-settings.json` (`~/.config/OpenForce/` on
other systems) as soon as it changes, including the Settings page last shown.
