# OpenForce documentation

This is the documentation of the public OpenForce source snapshot: how to install and play,
the setup, the editor and mods, and the reference a contributor needs. The research notes and
the project's development documents are not part of this snapshot.

Start with [`../README.md`](../README.md) for the download, the short install and the build,
then [`INSTALL.md`](INSTALL.md) for the setup and the converted game folder.

## For players and modders

| document | what it is |
|-|-|
| [INSTALL.md](INSTALL.md) | installing OpenForce, the setup and the converted game folder |
| [USER-GUIDE.md](USER-GUIDE.md) | the setup, every setting, saves, mods and troubleshooting |
| [MODS.md](MODS.md) | writing, testing and packaging mods |
| [MODDING-COMPAT.md](MODDING-COMPAT.md) | which SFSF and classic mods load, and what differs |
| [SFSF-PORTING.md](SFSF-PORTING.md) | porting an SFSF mod idea to the OpenForce Lua surface |
| [EDITOR-GUIDE.md](EDITOR-GUIDE.md) | the modding suite: maps, data, campaigns, scripts and packing |
| [HRT.md](HRT.md) | the HRT x2/x4 high-resolution texture packs |
| [CONFIG-REFERENCE.md](CONFIG-REFERENCE.md) | every tuning key of `tuning.conf` |
| [DEVMENU.md](DEVMENU.md) | the in-game developer menu |

## What is still missing

The player-facing list of everything that is not finished yet, or differs from the
original on purpose, is [`MISSING.md`](MISSING.md).

## For working on the code

| document | what it is |
|-|-|
| [ARCHITECTURE.md](ARCHITECTURE.md) | the crates, the layers and the command surface |
| [RELEASE.md](RELEASE.md) | building the artifacts and what the release workflow does with a tag |
| [ASSETS.md](ASSETS.md) | the committed test fixtures and their licences |
| [ATTRIBUTION.md](ATTRIBUTION.md) | third-party works and their licences |

The ground rules for contributions are in [`../CONTRIBUTING.md`](../CONTRIBUTING.md),
and [`../NOTICE`](../NOTICE) lists the third-party material.

This index is generated with the snapshot; its links cover only the documents above.
