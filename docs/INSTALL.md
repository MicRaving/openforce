<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Installing OpenForce

OpenForce needs your own **SpellForce: Platinum Edition v1.66** installation (Steam, GOG or
retail). It is only ever read.

The sections up to *Linux and macOS* are written for Windows; the setup window is the same
everywhere.

## What you need

* Either the release zip (`openforce-<tag>-windows-x86_64.zip`), unzipped anywhere, **or only
  `openforce-<tag>-windows-x86_64-setup.exe`** (the setup on its own; rename it
  `openforce-setup.exe` if you like). The zip holds the game, the editor and the setup. When the
  setup finds the game or the editor missing in its folder or in the install location, it downloads
  them by itself from the release of its own version (about 20 MB; it checks the size and the
  checksum, never replaces a file that is there, and shows the progress on its page; Install waits
  until it is done). If you are offline it says so and offers Retry and the release page; nothing
  else in the setup is blocked. On Linux and macOS the package already carries the programs
  ([Linux and macOS](#linux-and-macos)).
* The mod that ships with OpenForce, *Restored original content*, is inside the setup: an install
  writes it into your mods folder as one file (`mods\restored-content.ofpak`) and lists it
  **switched on, with every one of its twelve options off** - so the game plays as the original until
  you switch parts on in the game's **Options > Mods**.
* The extra recordings of the **Varied sounds** option (steps by ground, rubble, animal cries; 2.9 MB) are
  inside the setup too: an install writes them to `audio_extra\` with a `LICENSES.txt` that names their
  authors (CC0 and CC BY 4.0). After a program update the launcher writes them when it opens, or the
  game's own update check does in the background (at most every 12 hours); you hear them from the next
  start of the game. Without them the game plays its original steps.
* The two third-party tools are not in the download. When you upscale the textures yourself, the
  setup downloads Real-ESRGAN (BSD-3-Clause) and the 4x LSDIR Compact C3 model (CC-BY-4.0, by Helaman)
  from their own repositories, and when you fit the speaking
  heads yourself it downloads ICT-FaceKit (MIT) and makes the face template from it (about 130 MB);
  both are checked against pinned checksums, and a ready-made pack from Nexus Mods needs neither.
  A failed download says which repository to get the tool from by hand.
* About **20 GB** free on the drive you install to (the game's data plus the converted archives;
  the finished install is about 9 GB and the upscaler's working images are removed at the end).
* `ffmpeg` on PATH (or `SPELLFORCE_FFMPEG`) for the cutscene conversion. The game itself does not need it
  once the cutscenes are converted.

## Install

1. Run `openforce-setup.exe`. The window shows the installation it found as **Original game**
   (the folder icon opens a folder picker if it is another one).
2. Set the **Install location** to an **empty folder** of your own (e.g. `D:\OpenForce`; the second
   folder icon).
3. Leave the **Game content** rows on **Build from my game files** (textures with the x2 upscale, HD
   models, faces, videos, audio) - or use **Get the pack** for a row, see *The setup window* below -
   and press **Install**. Stop and continue at any time: each stage keeps what it finished.
4. Start **`<install location>\openforce.exe`** (for example `D:\OpenForce\openforce.exe`). The
   setup's last line says the same: `To play, start <install location>\openforce.exe`. The game
   finds everything beside itself; no environment variable or path setting is needed.

Without a window (scripted install):

```
openforce-setup.exe --run --original "<your SpellForce Platinum folder>" --location D:\OpenForce
```

Progress goes to the console that started it (stderr), the exit code is 0 only when nothing failed.
A file the original ships broken (the two speech placeholders `sound\speech\s0.mp3` and `s1.mp3`,
which nothing in the game opens) is logged as `warning:` and is not a failure.

The install location itself holds only the programs and the licence texts; everything below is in its
**`sf1`** folder. (An install made with 0.3.0 or earlier has it all beside the programs. The setup
moves it into `sf1` when it opens and the game and the editor are closed: a few renames, nothing is
copied. If a file is in use, everything stays where it was until the next start of the setup.)

What the `sf1` folder holds: the original's **game files** (`map/`, `mod/`, `modding/`),
the converted cutscenes in `videos.ofpak`, and one archive for everything the game read from the
original's `pak\` folder (`base.ofpak` - the original's archives are never copied), beside the
converted folders sealed as `textures.ofpak`, `textures_hd.ofpak`, `models_hd.ofpak`,
`faces.ofpak`, `audio.ofpak` and `map.ofpak`. **`data/` and `script/` are not copied**: the setup
records your original installation in `openforce-setup.json` and the game reads those two folders
from there (they are the database and the official scripts, about 0.2 GB and ten thousand files;
`data/` alone is the 100 MB `GameData.cff`). Keep the original installed - the game reads it; if
that folder is gone it says which folder it needs and asks you to install the original again and
re-run the setup. When the source cannot be read at install time, the setup copies those two
folders instead, so the install still works. No
`pak\`, no loose converted folder and no upscaler PNG stays in the install. The original's
`Editor`, `Manual`, `modlauncher`, `miles` sound plug-ins, `sfsf` or a second `shard0` tree are
not copied either: OpenForce reads none of them.
Scratch files live in `.work` while the setup runs and are removed when it finishes; a step that
stopped keeps its scratch so the next run resumes, and the log says so. A delivery's fix reaches
an install through `patches\` (`.ofpak` files beside the setup programme); the setup verifies each
and installs it under `<install location>\sf1\patches\`.

The setup records the install in `<install location>\sf1\openforce.cfg`, the file the game reads. Your
`Documents\OpenForce\openforce.cfg`, if you have one, is copied there once (your options carry
over) and never changed.
Add `--no-videos` to leave the cutscenes for later, `--no-upscale` for a much shorter run
(the x2 texture upscale is the longest stage). Add `--dry-run` to any `--run` command to print
what a run would do - which files would be copied, which textures, HD sources, models, faces and
sounds are stale, which cutscenes would be encoded, which folders would be repacked - and write
nothing. On an install that is already current every stage says it would write nothing, in
seconds: that is the check before an update.

## Linux and macOS

Both packages carry the game, the setup and the editor. **Start the setup first, then the game.**

| | Linux (Flatpak) | macOS (`.dmg`) |
|---|---|---|
| install the package | `flatpak install openforce-<tag>-linux-x86_64.flatpak` | drag the three apps to **Applications**; the first start of each is right-click, **Open** (they are not notarised) |
| 1. convert your installation | menu entry **OpenForce Setup** (`flatpak run --command=openforce-setup com.openforce.OpenForce`) | **OpenForce Setup** |
| 2. play | menu entry **OpenForce** (`flatpak run com.openforce.OpenForce`), or the setup's **Play** | **OpenForce**, or the setup's **Play** |
| maps and mods | menu entry **OpenForce Editor** ([editor guide](EDITOR-GUIDE.md)) | **OpenForce Editor** |
| settings and the offered install location | `~/.var/app/com.openforce.OpenForce/data/OpenForce/` (`openforce.cfg`, `gamedata/`) | `~/.local/share/OpenForce/` (`openforce.cfg`, `gamedata/`) |

* In the setup, check **Original game** (pick the folder with the folder icon when it was not
  found; the Flatpak reaches your home folder only), keep or change the **Install location** (a
  folder of your own, never inside the app) and press **Install**. The location is recorded in the
  settings file, where the game and the editor read it. If an earlier package converted into a
  folder of your own, choose that folder again: the setup keeps what is current and records it.
* If you start the game first and nothing is converted yet, it opens the setup instead. To play an
  installation without converting it, start the game from a terminal with `--install "<folder>"`.
* The programs are not copied into the install location, and they do not update themselves: install
  the new package from the release page.
* The cutscene conversion needs `ffmpeg`. An app started from the macOS Finder does not search
  Homebrew's folders: start the setup from a terminal
  (`"/Applications/OpenForce Setup.app/Contents/MacOS/openforce-setup"`), or set the **Videos** row
  aside.

## The setup window

One window, top to bottom (it scrolls, and works from 800 x 600 up):

* **Original game** and **Install location**, each with a folder icon; **Update v0.x** at the top
  right asks GitHub for the newest OpenForce release (the game, the editor and this installer),
  downloads it, checks its SHA-256, replaces the programs and restarts the setup. The button turns
  green and says **Update to vX** when there is a newer one. There is no **Open folder** button.
* **Game content**: one row each for **Textures**, **HD models**, **Faces**, **Videos** and
  **Audio**. Each row has two choices:
  * **Ready-made pack** (recommended for the three parts that have one) - a finished pack **placed as
    it is** (no conversion). **Get the pack** offers the sources in order: **ModDB** first, then
    **Nexus Mods**, and, for the HD textures and the Music & sound row, the **Steam Workshop** items.
    The page opens in your browser, the file you download is picked up from your Downloads folder and
    read by what it holds, and **Choose file...** picks one by hand. The HD textures need both
    Workshop items, **Part 1** (2687895448) and **Part 2** (2686959980), when you take them from
    Steam. A pack whose `pack-info.json` stamp is older than this setup is refused with *get the
    newer pack, or build from your game files*. A row with no pack yet is built from your game's
    files.
  * **Build from my game files** - converted from your own install. **Textures** reveal the upscale
    (*Don't upscale*, x2 preselected, x4, x8, x4 then halved, x8 then halved), **HD models** the
    *High-detail figures* box; **Videos** are converted to H.264. *Copy* (the original files as they
    are) is a command-line-only source, not a choice in the window.

  The choices are saved in `openforce-setup.json` (the `choices` key of the setup manifest, in the
  install location) and come back the next time; a command line with plan flags (`--no-textures`,
  `--upscale 4`, ...) starts from those flags instead.
* **Voice languages** (folded away): **Recordings from** (this original game, another SpellForce
  installation, or a disc folder of any of the seven languages), the language to import, and the list
  of languages already added beside the game with their file count and size and a **Remove** button.
  **Import speech** converts only that one language's recordings into one `languages\<tag>.ofpak`
  (Opus) and runs nothing else; repeat it with another source for the other languages. A language the
  panel did not write itself is marked **not imported by the setup** and is never deleted; **Remove**
  asks first and deletes only the files the import wrote - anything else in the folder stays and is
  named. The game's **Speech language** row then offers every imported language and switches without a
  restart. Enough disk space is checked first; **Stop** ends the conversion between batches and the
  next run continues where it stopped.
* **Mods** (folded away): the installed mods in load order (badges, details, arrows, a **trash can**
  per mod that deletes it after asking - only inside `mods\`), the Steam Workshop list, and one button
  bar: **Import** (adds a mod to the queue), **Enable all**, **Disable all**, **Show conflicts**, and
  the **reload** circle. Above the list, **Included with OpenForce** shows the mod that comes with the
  program, *Restored original content*, with its description and version and its state. An install
  writes it into your `mods\` folder as one file (`restored-content.ofpak`) and lists it **switched on
  with every switch off**; pick its switches in the game's **Options > Mods**. Your own choice is
  kept, and a mod you removed is not put back by an install; **Add** puts it back, and **Update**
  replaces the file with a newer one.
* **Advanced** (folded away): pack the data folders into `.ofpak` files, recreate the HD texture
  sources, and a pointer to the command-line options (`--help`).
* At the bottom, **one progress area** (the overall bar, the stage list, and the converting mod's own
  bar) and **one primary button**: **Install** on a fresh install, **Apply changes** when the install
  is current, **Stop** while it runs. **Install / Apply changes** runs the game content above and then
  any pending mod work - there is no separate **Import mods** button. A stage whose choices did not
  change since the last run is marked **up to date** and is not run again: a mod change (switching a
  mod on or off, or a new folder in `mods\`) runs only the mods step, which registers the set in
  `mods.json` and records it. Beside the button, **Play** (when the install is ready) and **Close**.

`openforce-setup --mods` and `--downloads` open the same window scrolled to the Mods and the
Assets section.

The speech languages also work without the window:
`openforce-setup --run --import-speech --speech-source <folder> [--speech-language <tag>]` imports
one language (the source's own `langid.lua` names it unless you name one), `--list-speech` prints
what is imported with the size of each, and `--remove-speech <tag> --yes` removes one (without
`--yes` it refuses and names the folder and its size). Only the files the setup wrote are deleted;
anything else in the folder stays and is printed as `kept <name>`.

### Ready-made texture sets (HRT)

To use the community High Res Textures (HRT) as the HD textures, pick the set in the **Textures**
row: the Nexus `.7z`, a `.zip`, the unpacked folder, or the two Steam Workshop items. The setup
makes **one** `textures_hd.ofpak` of it. HRT's picture is used wherever HRT has one. Where it has
none, a picture of an HD pack you already have fills the gap if the game would draw it; otherwise
the original picture is drawn. HRT x2 needs about 4.9 GB and half an hour to an hour to convert; it replaces the
former HD pack instead of lying beside it. If you installed HRT earlier as extra files
(`patches\hrt-x2*.ofpak`), they still take precedence: tick **Remove the old HRT packs**
(`--remove-hrt-patches`) to delete them once the new pack holds all their pictures, or delete
them yourself. The combined pack is for your own computer; HRT comes with no permission to pass
it on. Details: [HRT.md](HRT.md).

### The Nexus Mods packs (mod 100)

A fourth pack, `models_hd_extreme.ofpak`, is optional: the figures at 4 segments per edge, which the
game's Model quality *Extreme* draws (without them that entry is greyed). Give the setup the file
(with the HD model pack or later) and tick *High-detail figures*. It is not published yet; with your
own files the same box, under *Build from my game files*, converts the 4-segment figures.

The HD textures, the HD models and the faces are published as asset packs: each is one `.ofpak` in a
`.7z` (or all three in one `.7z`). The setup recognises a downloaded file by **what it holds**, not
by its name - a `.7z` or `.zip` with a member called `textures_hd.ofpak`, `models_hd.ofpak` or
`faces.ofpak` (in any folder), a bare `.ofpak` whose entries sit under `textures_hd/`,
`models_hd/` or `faces/`, or a folder with such files. Installing a pack **places the `.ofpak`
into the install as it is** (no conversion, no re-pack), records the stage in
`openforce-setup.json` and skips the local Real-ESRGAN upscale, the model conversion and the face fit
for it. The Textures row still converts the game's own textures (a few minutes).

A pack is accepted only when it matches the converters this setup ships. Its **stamp** is read from
`pack-info.json` - inside the `.ofpak` (`<folder>/pack-info.json`), or beside it in the `.7z`
or folder (`pack-info.json` or `<pack>.pack-info.json`; in a `.7z` put it **first**, so it is
read without unpacking the pack):

```json
{ "format": 1, "pack": "models_hd", "tool": "sf-meshhd 11",
  "settings": "building+nature+figure figure_segments 3", "setup_version": "0.3.0" }
```

`tool` is the stage's tag in the maker's `openforce-setup.json` (`texfmt-8 bc7-basic alpha-repair
soft-edge decontam cutout-mask zstd3`, `sf-meshhd 11`, `faceinsert/28.3`). An older tag is refused (*this pack is older than this setup - convert instead
or get the newer pack*), a newer one too (*update the setup*). **`openforce-setup --pack-info`**
prints the three stamps of an install (read from its manifest) to save as the upload's
`<pack>.pack-info.json`. Without a stamp the pack is judged by its files' own markers (KTX2 written
by the OpenForce converter, `OFM1` version 1 and the `openforce.hdmesh.v1` schema, the face rig
version, the lip-sync magic and the face heads' cut contract, version 3) and recorded as this setup's converter; the packs written so far carry no
tool version in their files, so an unstamped pack cannot be told from an older one - **stamp new
uploads**. A `.zip` member over 1 GiB is not unpacked (use `.7z` or the bare `.ofpak`).

Command line: `--asset-pack FILE` (repeatable) takes the same files.

## How long it takes

The copy, models, faces, audio, pack and cutscene rows were measured (2026-11-23) on a
mid-range PC **while eleven other build jobs shared it**, so a quiet machine
should be faster. The HD texture rows come from a Real-ESRGAN run (an RX 7800 XT) with
the texture upscaler the setup downloads: the first install upscales every source on the GPU, and
that pass is the long stage.

| stage | time |
|---|---|
| copy the game (8.4 GiB, 22,412 files) | 15 min |
| HD textures: the upscale of 4,666 sources (Real-ESRGAN, GPU) | about 3-4 h on a mid/high-end GPU, shorter the fewer sources are stale (a second run only makes what changed) |
| HD textures: encoding them for the game | about 1.5 h (runs after the upscale, on the CPU) |
| HD models (5,070) | 14 min |
| faces (10,964 speech tracks, 117 heads) | 1 h 37 min |
| audio (12,264 files) | 1 h 20 min |
| pack the data folders | 9 min |
| cutscenes (7 videos, H.264) | 5 min |
| **whole run (stages overlap)** | **about 5 h 45 min, the HD textures the long stage** |

The bar and the time left follow the upscale itself: after its first few textures the rate is the
one your GPU reaches (input megapixels per second), so the time left does not stand at a fixed
number for hours. Without a Vulkan-capable GPU the upscale falls back to a CPU filter and is much
shorter, because it costs a fraction of the model's work per texture.

A second run only converts what changed (copy: 28 s).

## Cutscenes

The seven cutscenes are converted to H.264 + Opus: about five minutes for all seven (the AV1
conversion of earlier versions took about an hour and left about 53 MB less). If a cutscene is not
converted yet, the game converts it when it is first needed and you wait (a few seconds to a
minute; without ffmpeg the movie is skipped). A conversion that was interrupted is redone on the
next run: a cutscene only counts as converted when its `.crop` record, written last, is there. The
setup's bar and time estimate follow ffmpeg's own progress inside a clip.

A re-run keeps the cutscenes an install already has, including the AV1 pairs an earlier version
wrote (the game still plays them). Remove them to convert again.

## One thing outside the install folder

The game keeps a cache of unpacked maps and its logs under `%LOCALAPPDATA%\OpenForce`
(`OPENFORCE_MAP_CACHE`, `--log-dir` move them). Saves go to `Documents\OpenForce` unless a
`saves` folder sits beside `openforce.exe`. `--keep-hd-sources` also puts the texture upscaler's
PNG working images there (`hd-sources`), instead of deleting them after the encode: a later
converter fix then needs no new upscale. The cache is about 6 GB on a full x2 run.

## The launcher and updates

`openforce-setup.exe` is also the launcher. It always opens on the setup window described above
(there is no separate Play screen). With a finished install the bottom row has a **Play** button: it
starts `openforce.exe` and waits for it (the status line says when it is running and when it has
closed). **Update** at the top asks the release feed and installs what it finds on the same press.
Each programme's Explorer details name
it: `openforce.exe` and `openforce-setup.exe` are **OpenForce**, `editor.exe` is **OpenForce
Editor**, all at the same version (the setup's window title and usage text call it OpenForce too).

**Program updates install automatically** after OpenForce quits. The game starts a short,
detached update check on its own (at most once per 12 hours per install - the record is
`updates/checked.json` in the install folder, so an install whose converted data sits in the older
`gamedata` subfolder still asks once); when a newer release exists it writes
`updates/pending.json` into the game folder and the main menu (and the free-game panel) shows one
line: `OpenForce <tag> is available - it installs when you quit`, with **Later** and **Details**.
With automatic installation turned off the line says `OpenForce <tag> is available - open Details
to install it` instead, because then nothing installs on quit. **Details** opens the setup window
on the install folder, with the pending release, its stages and the setting in a box under the
title. Nothing pops up, nothing
interrupts play, no save is touched. A helper waits for the game and every other
OpenForce/editor programme of this install to end, then checks the release's `SHA256SUMS` and the
zip's size again and replaces only the programmes (the old files are kept as `<name>.exe.old`
until the next start). Saves, settings, your `mods\` folder and converted data are never touched. A failed apply
leaves the programmes as they were and keeps the marker with the reason.

That box's checkbox **Install program updates automatically after OpenForce quits** controls
this; it is stored in `openforce.cfg` as

```
Update.InstallAutomatically = "1"
```

(default on; `"0"` turns it off). With it off the box shows **Install now** and the detached
helper leaves the marker alone.

**Setup stages (data, HD packs) are never downloaded automatically.** A release may list the stages
it changed with their sizes; the box lists them and fetches nothing until you press
**Download** for a stage (it is saved into your Downloads folder; pick it in its row under Assets,
then press Install) or use the rows yourself. The list is the release's own
`stages.json` asset, written by `release.yml` from `packaging/windows/stages.json` (it names the
changed stages and, when a pack is attached, the file whose download URL the launcher resolves).

A folder the update cannot be written to (for example an install under `Program Files`) says so on
the setup window and offers **Restart as administrator to install the update**. Only the launcher
elevates, and only for the apply; the game never does.

### Testing a release against a local feed

A release can be tried before it is published. The default feed is
`https://api.github.com/repos/MicRaving/openforce/releases/latest`; `--feed URL` and
`OPENFORCE_UPDATE_FEED=URL` point one run at any release JSON without changing that default:

```
# a "new" release: the programmes zipped, its hash, and a release listing
Compress-Archive -Path target\debug\openforce-setup.exe,target\debug\openforce.exe `
                 -DestinationPath feed\openforce-v0.2.3-windows-x86_64.zip
(Get-FileHash feed\openforce-v0.2.3-windows-x86_64.zip -Algorithm SHA256).Hash.ToLower() `
  + "  openforce-v0.2.3-windows-x86_64.zip" | Set-Content feed\SHA256SUMS
# release.json: tag_name v0.2.3, the zip and SHA256SUMS as assets with their real sizes
# (and, when a setup stage changed, a stages.json asset built like packaging/windows/stages.json)
python -m http.server 8765 --bind 127.0.0.1 --directory feed
```

Then, for a test install made by an older build (say 0.1.9):

```
openforce-setup.exe --check-pending --feed http://127.0.0.1:8765/release.json --location D:\TestInstall
openforce-setup.exe --apply-pending --location D:\TestInstall      # or start OpenForce and quit
```

The check writes `D:\TestInstall\updates\pending.json`; the apply verifies the sums and size,
replaces the programmes, keeps the old ones as `.exe.old` and removes the marker. When the marker
waits in another folder than the programmes (the older `D:\TestInstall\gamedata` layout), both
commands take `--updates D:\TestInstall\gamedata` beside `--location D:\TestInstall`. The game's
own hook does the same with `OPENFORCE_UPDATE_FEED` set and `OPENFORCE_UPDATE_DIR` pointed at the
test install's folder; `OPENFORCE_SETUP` names the setup binary of a build tree.
