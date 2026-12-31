OpenForce - Windows
===================

This folder holds three programs:

  openforce.exe         the game
  openforce-setup.exe   the setup programme
  openforce-editor.exe  the modding editor (maps, data, campaigns, scripts; packs mods)

and the notices in NOTICE.txt.

You can also download only openforce-<version>-windows-x86_64-setup.exe (the setup on its own):
when the game or the editor is missing beside it or in the install location, it downloads
them from the release of its own version. It never replaces a file that is there.

The mod that ships with OpenForce (restored content) is inside the setup: an install adds it to
your mods folder as one file, switched on with every option off; switch parts on in the game's
Options > Mods. The texture upscaler (Real-ESRGAN) and the face template (ICT-FaceKit) are not
included: the setup downloads them from their own repositories when you upscale or fit heads
yourself.

OpenForce does not contain any game data. It plays the SpellForce: Platinum Edition (v1.66)
installation you already own, so keep that installation where it is; it is only ever read.

First start
-----------

1. Run `openforce-setup.exe`.
2. The setup lists every installation it found (beside itself, in its settings file, in the
   installer's registry entry, and in your Steam libraries). Pick yours, or type the folder that
   holds `pak/`.
3. Choose the install location (default: the folder the setup is in; pick an empty folder with
   about 25 GB free, e.g. `D:\OpenForce`). The setup makes a complete copy of the game there
   (about 8.4 GiB) and writes the converted textures, HD models, faces, audio and cutscenes into
   the same folder; your own installation is never written to.
4. Tick what to convert (textures, the texture upscaling factor, the HD models, the cutscenes'
   audio and video), then press Install. Expect a few hours the first time (the install notes in
   docs/INSTALL.md give the measured times); the cutscene conversion needs ffmpeg. The setup
   remembers the paths, so the game finds everything afterwards.
5. Run `openforce.exe` from the install location.

The conversion can be stopped and continued at any time: each stage saves what it finished.
Running the setup again after a Steam update converts only what changed and removes outputs the
newer setup no longer uses.

Repairing a folder an older tool (or another program) converted
--------------------------------------------------------------

Running the setup again refreshes everything a newer converter would write differently: each
stage re-checks its own manifest, so a new HD-model converter (`sf-meshhd`), or a newer texture,
sound or cutscene tool, re-converts only its own stale files.

The one thing a plain re-run keeps is the upscaled HD texture sources (`textures_hd/*.png`): a
source whose content is unchanged is not replaced, even if another program made it (for example
too dark). To replace them, tick **Re-create HD texture sources** before pressing Convert, or pass
`--recreate-hd-sources` on the command line:

    openforce-setup.exe --run --recreate-hd-sources

That regenerates every `textures_hd/*.png` from your installation and reconverts them; the
converted install textures are re-checked in the same run.

Playing without the setup
-------------------------

Copy `openforce.exe` into your SpellForce Platinum folder and run it there: the game finds the
installation beside itself. Without a conversion it plays the original art straight from the
installation's archives; the setup adds the converted textures, HD models and cutscenes.

Saves and settings
------------------

The OpenForce folder holds the programs; everything of SpellForce 1 is in its `sf1` folder. The
settings live in sf1\openforce.cfg. Saves go to Documents\OpenForce, or - for a portable install -
into sf1\saves when that folder exists. An install made with 0.3.0 or earlier is moved into `sf1`
when you open the setup.
The full guide: https://github.com/MicRaving/openforce/blob/main/docs/USER-GUIDE.md

Requirements
------------

Windows 10 or newer, a DirectX 12 capable GPU, and the SpellForce: Platinum Edition installation.
The cutscene conversion needs ffmpeg on PATH (or `SPELLFORCE_FFMPEG`); the game itself does not.

Licence
-------

GPL-3.0-or-later; see LICENSE.txt. "SpellForce" is a trademark of its owners and is used here
only to say what the program is compatible with.
