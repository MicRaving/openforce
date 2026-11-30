# SFSF attribution record

Rule (**when in doubt, attribute**): a file whose code follows an
SFSF function's logic or structure carries `// Adapted from SFSF ...` and is named in `NOTICE`. A
file that only re-reads a format or data layout, or cites an address, a name, a flag or a value,
needs no header. Reviewed: the 44 `.rs` files that mention SFSF without a header; the four that
do adapt SFSF's logic carry the header and are listed below.

## Moved to "adapts" (header added)

| file | verdict and reason |
|---|---|
| `crates/sf-game/src/script_events.rs` | ADAPTS. The before-phase questions (four on-hit phases in fixed order, the spell-damage phase, the weapon-enchant proc chance, the physical-effect landing) follow the structure of SFSF's `sf_onhit/damage/enchant/phys_effect_hook.c`. |
| `crates/sf-scriptapi/src/sfsf/mod.rs` | ADAPTS. The Lua families, call names and the per-spell-line registration shape follow the `src/api/*_functions.h` surface one call to one call. |
| `apps/sfkit/src/sfsf_port.rs` | ADAPTS. Its mapping tables are SFSF's registration calls and `xxxAPI->call` names. |
| `crates/sf-mod/src/campaign.rs` | ADAPTS. Its own doc says it implements the framework's discovery and validation rules (`sf_campaign_module.c`, `sf_campaign_loader.c`, `sf_campaign_hook.c`). |

## Stays "cites" (no header), one line each

| file | reason |
|---|---|
| `crates/sf-mod/src/screens.rs` | Reads the `sfsf/screens.json` layout (flat map -> mesh name); the limits are layout constants. Format only. |
| `crates/sf-mod/src/footprint.rs` | Reads the building JSON layout; applying a row is the game side's. Format only. |
| `crates/sf-mod/src/{lib,loadorder,manifest,scripts}.rs`, `crates/sf-mod/tests/{campaign,scripts}.rs` | Name SFSF ids, the campaign folder and the `sfsf.asi` bootstrap string; the logic is OpenForce's. |
| `crates/sf-scriptapi/src/{events,loader,runtime}.rs` | Plumbing for the `sfsf` module (inboxes, registries, phase ids); no SFSF function's logic. The adopted-phase mapping is OpenForce's design over the attributed `sfsf/mod.rs`. |
| `crates/sf-scriptapi/tests/{face_head_hook,sfsf_common/mod}.rs` | Test of our own `SFSF.Face.*` call; shared helpers for the twin tests. |
| `crates/sf-game/src/{combat,effects,figure,handlers,ranged,rts/goods}.rs`, `spells/{mind,modjobs,necro,scenarios}.rs` | Cite SFSF flag/line/good names (`UNKILLABLE`, `kGdSpellLineIlluminate`, `get_resource_id`) beside the engine address the rule comes from; the code states the engine rule. |
| `crates/sf-ai/src/brain/{hero,mod}.rs` | A seam (spell-ranking hook) that the SFSF twins sit on; no SFSF code. |
| `crates/sf-luamigrate/src/lib.rs`, `apps/sfkit/src/{commands,lua,main}.rs` | A 4.0 -> 5.5 Lua source migrator and its CLI; "SFSF-style mods" is a use case. |
| `crates/sf-ui/src/{charcreate,custom,loading}.rs`, `apps/openforce/src/shell/{custom,menu}.rs`, `play/{face,selection}.rs`, `scenario/script.rs`, `console.rs`, `apps/editor/src/spells/jobinfo.rs`, `xtask/src/assets.rs` | Cite a colour value, a job name, an avatar-type rule or a script call name; no logic taken. |

The table above is the whole record: a file appears here once it has been read against its SFSF
original. A cites file moves up the moment it copies SFSF's logic rather than the engine's rule.
