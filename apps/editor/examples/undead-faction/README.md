# Undead - an example faction built in the Factions editor

This folder holds the Undead example as a **recipe**: `recipe.json` carries only what the mod's
author made - the new keys, the game row each copied row comes from (chunk and key), and the
fields that differ: the mod's own values, names and texts. Copying is the rule, so a copied
field's name is never spelled out: a copied row comes across whole except the fields the recipe
names (one row per line; the `only` exception, a strict subset, is not used here). It holds no
game data: every copied value is a reference into the player's install, so nothing the game
ships is committed here.

The complete mod project (the `.sfedit` project, `sfmod.json`, the overlays, the copied Lua model
rows, the footprints, `ai/profiles.json`, `layout/factions.json`) is **built at run time** from
the recipe and the player's install by `crate::faction::undead_example::build(install, folder)`
in the editor crate, and never committed: a built project is mostly the game's own rows, and
committing them would commit game data. The test
`faction::undead_example::tests::the_built_project_equals_the_committed_files` proves the
builder's output reproduces the mod the scenario built.

The mod itself is what the editor scenario `apps/editor/scenarios/undead146_faction.scn` builds
in the editor: the Dark Elf kit copied with the wizard, its eight roster units replaced by eight
undead units from the game's library (skeletons, spectre, zombie, ghoul, lichking; copied engine
meshes by name) with their own plan icons, 22 buildings take the game's undead building models
(148/149/153/210/211: Grave, Bone Tower, Crypt, Great Bone Towers), the race's workers wear
skeleton body items 453/499, every building and unit is priced in Stone and Wood, every name and
description is rewritten with no `(copy)` left, an AI profile is saved and the balance block reads
**balanced 14 / 14**.

To build the example project yourself, open it the way a modder does: the editor's
**Open the Undead example…** button (on the start page, and on the Factions page) asks for an
empty folder, builds the project from the recipe against your install on a background job and
opens it; without a game folder it says so, and a folder that already holds files is refused -
the example never overwrites your own edits. From the command line the same entrance is
`openforce-editor --undead-example DIR`. In a scripted run the entrance is the step
`undead:open=DIR` (the acceptance scenario `apps/editor/scenarios/undead184_example.scn`
opens the example and shows the Factions page and one unit). The fixtures the game scenarios
play are generated the same way, under `target/undead146/mods_undead146` and
`target/faction167/mods_faction167`:

```powershell
cargo test -p editor --bin editor generate_undead_fixture -- --ignored
```

What it is, what was added to the editor to build it and what gaps remain are recorded in
`docs/EDITOR-GUIDE.md` section 5.2; how a modder uses the editor is the same section.
