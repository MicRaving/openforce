// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-mod — mods and content compatibility (WP-16, tasks T16.1–T16.4).
//!
//! # Where this crate sits, and why
//!
//! **Layer 6** in `xtask/src/layers.rs` (the table there is the gate). It reads `sf-io` and
//! `sf-pack` (the VFS and the PAK/ChunkFile/ofpak containers, layer 1), `sf-data`, `sf-map`
//! and `sf-assets` (the `GameData.cff` readers and the DES-family text readers, layer 2),
//! `sf-config` (the tuning registry, layer 0), `sf-lua` and `sf-game` (the script runtime
//! and the world it drives, layer 3), `sf-script`, `sf-ai` and the script surface
//! `sf-scriptapi` (layers 4-5), and it *drives* them. Every one of those is strictly below
//! layer 6, so the gate passes; nothing below this crate depends on it, which is what keeps
//! the data spine free of mod policy.
//!
//! # The editor's mod loader (M-E0)
//!
//! The editor and the game share one loader on top of the tasks below:
//!
//! * [`manifest`] — a mod's `sfmod.json`: its id, version, dependencies, soft load order and
//!   licence. **Ours** (the engine's `config.des` has none of these).
//! * [`loadorder`] — `mods.json` at the mount root names the enabled mods **in load order**
//!   (later wins); the plan validates duplicate ids, unknown ids, missing dependencies,
//!   dependency order and cycles, each a typed [`LoadError`] naming the mods involved. No list
//!   means no mods. It also builds the [`ConflictReport`] a UI renders.
//! * [`textoverlay`] — a mod's `data/<chunk id>.json` rows, merged over the baseline
//!   **per row and per field**; every row two mods write is recorded with its winner.
//! * [`tuning`] — a mod's `tuning.conf`: the tuning values it sets, collected in load order for
//!   `sf-config` to resolve (`docs/MODS.md` 6). Values the simulation reads may only come from
//!   here, never from the player's own file.
//! * [`runtime`] — the **one entry the game calls**: [`runtime::ModSet`] resolves the mount
//!   root, merges every mod's text overlays over `GameData.cff`, mounts each mod's file tree
//!   after the paks, and carries the stable mod-set hash a save or a log names.
//! * [`repo_state`], [`txn`], [`handover`], [`apply`] — the **file-only core of the mod
//!   repository** (MODREPO, `docs/spec/MOD-REPO.md` section 4): `.repo/state.json`, the
//!   lock + write-ahead journal + recovery, the bounded LAN handover list, and the hot
//!   classification with its `pending-apply.json` marker. Both programs use them; none of
//!   it touches a network (that is `sf-modrepo`'s half, above this crate).
//!
//! # The three tasks
//!
//! * [`discover`] — **T16.1**: find the mods an installation declares and build the mount
//!   list in the recorded order. The order is **imported** (`[RW]`, the `sfreslo` rewrite's
//!   disassembly of the boot loop) and is therefore an explicit parameter with the recorded
//!   value as its default, not a hardcoded assumption.
//! * [`overlay`] — **T16.2**: compose a mod's `GameData` over the base database. The chunk set
//!   is the engine's, **re-measured** from `0x0064C230` ([`loader`]); the record identity is
//!   **ours** (`docs/FORMATS.md` §4 records the mod-merge precedence as *open*), refined by the
//!   key widths the loaders read, and stated in [`overlay`]'s module doc.
//! * [`scripts`] — **T16.3**: load mod scripts through `sf-lua` in the recorded order, and
//!   make the mod's own effect — the globals it defines in the merged state — readable.
//!
//! **T16.4** (the compatibility matrix) is written prose in `evidence/wave-k-16-mods.md`; it
//! is a statement about what a native `.asi` plugin does that a loadable mod here cannot, not
//! code.
//!
//! # What this crate deliberately does not do
//!
//! It does not load, translate or emulate a native SFSF `.asi` plugin (`AGENTS.md`, rule "Never copy":
//! no third-party engine code or binaries). The example mod directory on this machine ships a
//! `.cpp` that builds such a plugin; it is treated as an artefact to describe, never as a
//! source. See T16.4 in the evidence file.

pub mod aiprofiles;
pub mod apply;
pub mod campaign;
pub mod compat;
pub mod config;
pub mod discover;
pub mod footprint;
pub mod handover;
pub mod inventory;
pub mod legacy;
pub mod loader;
pub mod loadorder;
pub mod manifest;
pub mod mapsource;
pub mod modfiles;
pub mod original;
pub mod overlay;
pub mod package;
pub mod repo_state;
pub mod runtime;
pub mod screens;
pub mod scripts;
pub mod sfsf;
pub mod textoverlay;
pub mod tuning;
pub mod txn;
pub mod variant;

pub use aiprofiles::{
    parse as parse_ai_profiles, read_dir as read_ai_profiles_dir, read_set as read_ai_profiles,
    section_path as ai_profile_path, AI_PROFILE_FILE, AI_PROFILE_MAX_BYTES,
};
pub use apply::{
    changes_gameplay, classify, HotCandidate, HotContext, HotVerdict, PendingAction, PendingApply,
};
pub use campaign::{
    default_openforce_dir, discover_campaigns, discover_campaigns_with_mods,
    discover_campaigns_with_packs, folder_violation, is_pack_path, is_plain_name, mount_payload,
    parse_manifest, payload_has, CampaignDef, CampaignEntry, CampaignList, CampaignOrigin,
    SkippedCampaign, AVATAR_TYPE_MAX, AVATAR_TYPE_MIN, CAMPAIGN_TYPE_BASE, MANIFEST_FILE,
    MANIFEST_MAX_BYTES, MAX_CAMPAIGNS, RESERVED_FOLDERS, SFSF_CAMPAIGNS_DIR,
};
pub use config::{ModConfig, ModRecord, MAX_CONFIG_BYTES, MAX_MODS};
pub use discover::{
    apply, discover, discover_candidates, hash_dir, hash_file, measure_dir, plan_mounts,
    source_hash, Discovery, ModListSource, ModSource, MountEntry, MountKind, MountOrder, MountPlan,
    MountReport, MountedEntry, PlanOptions, Shadowed, ASSETS_PAK_NAME, DATA_CFF_NAME,
    MOUNT_ORDER_RECORDED,
};
pub use handover::{Handover, HandoverHost, HandoverMod, HandoverReturn, HandoverTarget};
pub use inventory::{InstalledMod, Inventory};
pub use legacy::{
    canonical_id, classify as classify_legacy, detect as detect_legacy, scan as scan_legacy,
    strip_version, version_in, LegacyMod, LegacyScan, MAX_LEGACY_MODS,
};
pub use loadorder::{
    conflict_report, ConflictReport, LoadEntry, LoadError, LoadList, LoadPlan, PlannedMod,
    LOAD_LIST_NAME, LOAD_RULE, MAX_LOAD_ENTRIES,
};
pub use manifest::{
    is_plain_id, Dependency, ModAddon, ModKind, ModManifest, ModOption, ModOverlayBinding,
    ModVersion, OptionKind, MANIFEST_NAME, MAX_OPTIONS,
};
pub use mapsource::MapSources;
pub use modfiles::ModFiles;
pub use overlay::{
    identity_field, identity_key, overlay_database, IgnoredChunk, IgnoredReason, KeyWidth,
    MergedRecord, MergedTable, ModContribution, ModDatabase, OverlayReport, TableDelta,
    OVERLAY_RULE,
};
pub use repo_state::{repo_dir, PreviousMod, RepoMod, RepoRef, RepoState, StateOrigin};
pub use runtime::{
    mod_hashes_computed, mods_root, set_stored_options, stored_option, AddonLayer, ModIdentity,
    ModScript, ModSet, RUNTIME_RULE,
};
pub use scripts::{
    base_script_keys, new_script_state, run_scripts, GlobalValue, ScriptReport, ScriptRun,
    DEFAULT_BASE_SCRIPT, MAX_SCRIPT_BYTES,
};
pub use sfsf::{
    merge_screens, read_building_overlays, read_folder, read_screens, unknown_format_warnings,
    SfsfCampaign, SfsfFolder, MAX_SFSF_FILES, SFSF_DIR, SFSF_JSON_MAX_BYTES,
};
pub use textoverlay::{
    merge_text_overlays, FieldSet, FieldValue, ModOverlay, OutlineRow, OutlineSet,
    OverlayChunkDelta, OverlayRow, RowConflict, RowSet, RowWriter, TextMergeReport, TextOverlay,
    MAX_OUTLINES, MAX_OUTLINE_POINTS, OVERLAY_DIR, TEXT_MERGE_RULE,
};
pub use tuning::{layers as tuning_layers, TuningLayers, TUNING_FILE, TUNING_MAX_BYTES};
pub use txn::{
    pid_alive, ApplyPlan, FaultPoint, Journal, JournalStep, LockError, LockGuard, RecoveryReport,
    StepKind, TxnOp, TxnOpKind,
};
pub use variant::{DatabaseReport, Variant, VariantScan};
