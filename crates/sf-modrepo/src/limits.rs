// SPDX-License-Identifier: GPL-3.0-or-later
//! Every numeric bound of `docs/spec/MOD-REPO.md`, one typed constant per rule.
//!
//! The spec states each bound as its own rule ID so a test can assert one limit without
//! asserting a whole document (MODREPO-01-06, -159). The parsers in this crate check the
//! bound *before* allocating or indexing by the count it guards (AGENTS.md hard rule 4);
//! the constants live here so the test that names an ID and the parser that enforces it
//! read the same number.

/// The largest uncompressed `index.json` (16 MiB, MODREPO-01-39).
pub const INDEX_MAX_RAW: u64 = 16 * 1024 * 1024;
/// The largest compressed `index.json.zst` (16 MiB, MODREPO-01-40).
pub const INDEX_MAX_ZSTD: u64 = 16 * 1024 * 1024;
/// The largest decoded index (64 MiB, MODREPO-01-41).
pub const INDEX_MAX_DECODED: u64 = 64 * 1024 * 1024;
/// The largest zstd window an index frame may declare (8 MiB, MODREPO-01-42).
pub const ZSTD_MAX_WINDOW: u64 = 8 * 1024 * 1024;
/// The compression-ratio ceiling: decoded at most `16 * compressed` (MODREPO-01-43).
pub const ZSTD_MAX_RATIO: u64 = 16;
/// The JSON nesting depth accepted by every document parser (MODREPO-01-44).
pub const MAX_JSON_DEPTH: usize = 32;
/// The most mods one index may list (MODREPO-01-45).
pub const MAX_INDEX_MODS: usize = 20_000;
/// The most releases one mod may list (MODREPO-01-46).
pub const MAX_RELEASES_PER_MOD: usize = 200;
/// The most URLs one release may list (MODREPO-01-47).
pub const MAX_URLS_PER_RELEASE: usize = 16;
/// The longest URL, of any kind (MODREPO-01-48).
pub const MAX_URL_BYTES: usize = 2048;
/// The most parts a large release may be split into (MODREPO-01-50).
pub const MAX_PARTS: usize = 64;
/// The most dependencies one release may declare (MODREPO-01-51).
pub const MAX_DEPENDS: usize = 64;
/// The most conflicts one release may declare (MODREPO-01-52).
pub const MAX_CONFLICTS: usize = 64;
/// The most `load_after` ids one release may declare (MODREPO-01-53).
pub const MAX_LOAD_AFTER: usize = 64;
/// The most author keys one mod may list (MODREPO-01-54).
pub const MAX_AUTHOR_KEYS: usize = 8;
/// The longest mod or repository name (MODREPO-01-55).
pub const MAX_NAME_BYTES: usize = 80;
/// The longest summary (MODREPO-01-56).
pub const MAX_SUMMARY_BYTES: usize = 160;
/// The longest description (MODREPO-01-57).
pub const MAX_DESCRIPTION_BYTES: usize = 8192;
/// The longest changelog (MODREPO-01-58).
pub const MAX_CHANGELOG_BYTES: usize = 2048;
/// The most authors one mod may list (MODREPO-01-59).
pub const MAX_AUTHORS: usize = 8;
/// The longest author name (MODREPO-01-59).
pub const MAX_AUTHOR_BYTES: usize = 80;
/// The most tags one mod may carry (MODREPO-01-60).
pub const MAX_TAGS: usize = 8;
/// The longest tag (a closed-list word, MODREPO-01-07, -60).
pub const MAX_TAG_BYTES: usize = 32;
/// The longest mod id (MODREPO-01-35, -61).
pub const MAX_ID_BYTES: usize = 64;
/// The longest version text (MODREPO-01-35, -62).
pub const MAX_VERSION_BYTES: usize = 32;
/// The longest licence expression (MODREPO-01-37).
pub const MAX_LICENCE_BYTES: usize = 64;
/// The most mirrors one root may list (MODREPO-01-16, -68).
pub const MAX_MIRRORS: usize = 8;
/// The most keys one role may list (MODREPO-01-67).
pub const MAX_ROLE_KEYS: usize = 16;
/// The most keys one root document's `keys` map may hold; ours: four roles at their own
/// maximum, so no real root is ever near it.
pub const MAX_ROOT_KEYS: usize = 64;
/// The longest public key string (MODREPO-01-11, -67).
pub const MAX_KEY_BYTES: usize = 256;
/// The most blocks one `.minisig` file may hold (MODREPO-01-69).
pub const MAX_SIG_BLOCKS: usize = 8;
/// The largest one signature block (MODREPO-01-69).
pub const MAX_SIG_BLOCK_BYTES: usize = 16 * 1024;
/// The largest whole `.minisig` file (MODREPO-01-69).
pub const MAX_SIG_FILE_BYTES: usize = 128 * 1024;
/// The longest `signature` string of a release entry (MODREPO-01-66).
pub const MAX_RELEASE_SIGNATURE_BYTES: usize = 16 * 1024;
/// The largest release (64 parts of 2 GiB, MODREPO-01-65).
pub const MAX_RELEASE_SIZE: u64 = 137_438_953_472;
/// The largest one part (GitHub's 2 GiB asset ceiling, MODREPO-01-28, -65).
pub const MAX_PART_SIZE: u64 = 2_147_483_648;
/// The largest `revoked.json` (MODREPO-01-71).
pub const REVOKED_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most yanked entries `revoked.json` may list (MODREPO-01-71).
pub const MAX_REVOKED_YANKED: usize = 20_000;
/// The most revoked keys `revoked.json` may list (MODREPO-01-71).
pub const MAX_REVOKED_KEYS: usize = 256;
/// The most key transfers `revoked.json` may list (MODREPO-01-71).
pub const MAX_REVOKED_TRANSFERS: usize = 20_000;
/// The longest reason text (MODREPO-01-71, -72).
pub const MAX_REASON_BYTES: usize = 160;
/// The largest `trust.json` (MODREPO-01-80).
pub const TRUST_MAX_BYTES: u64 = 1024 * 1024;
/// The most repositories one trust store may hold; ours, a typed bound like the spec's.
pub const MAX_TRUST_REPOS: usize = 64;
/// The most author pins one repository may hold; ours (one per installed mod at most).
pub const MAX_AUTHOR_PINS: usize = 4096;
/// The largest `root.json` one refresh reads (a root is small; the index bound is far above).
pub const ROOT_MAX_BYTES: u64 = 256 * 1024;
/// The most root versions one refresh walks before it stops (ours: a bound on a hostile
/// mirror that keeps answering `root/<n>.json`; a real chain is a handful).
pub const MAX_ROOT_CHAIN_STEPS: u64 = 64;
/// The largest `index.json.minisig` or `root.json.minisig` (MODREPO-01-69).
pub const ROOT_SIG_MAX_BYTES: u64 = MAX_SIG_FILE_BYTES as u64;
/// The largest `index.meta.json` (MODREPO-01-81).
pub const INDEX_META_MAX_BYTES: u64 = 4 * 1024;
/// The largest `.part.json` resume record (MODREPO-01-82).
pub const PART_RECORD_MAX_BYTES: u64 = 4096;
/// The default cache budget (2 GiB, MODREPO-01-90).
pub const CACHE_BUDGET_DEFAULT: u64 = 2 * 1024 * 1024 * 1024;
/// How long a `.part` and its record may sit before GC removes them (14 days, MODREPO-01-90).
pub const PART_MAX_AGE_SECS: u64 = 14 * 24 * 60 * 60;
/// The most mods one bundle may carry; ours, bounded like the handover's 256.
pub const MAX_BUNDLE_MODS: usize = 256;
/// The largest `pending-apply.json` (MODREPO-01-89).
pub const PENDING_MAX_BYTES: u64 = 64 * 1024;
/// The most actions `pending-apply.json` may list (MODREPO-01-89, sf-mod's own bound).
pub const MAX_PENDING_ACTIONS: usize = 256;
/// The largest handover file (MODREPO-01-144).
pub const HANDOVER_MAX_BYTES: u64 = 256 * 1024;
/// The most target mods a handover may list (MODREPO-01-144).
pub const MAX_HANDOVER_MODS: usize = 256;
/// The largest `state.json` (MODREPO-01-78).
pub const STATE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The largest `mods.json` (sf-mod's own bound, MODREPO-01-119).
pub const LOAD_LIST_MAX_BYTES: u64 = 256 * 1024;
/// The largest restore point (4 MiB state + 256 KiB list, MODREPO-01-84).
pub const PROFILE_MAX_BYTES: u64 = STATE_MAX_BYTES + LOAD_LIST_MAX_BYTES + 64 * 1024;
/// The largest release download one policy allows (the release bound, MODREPO-01-65).
pub const MAX_DOWNLOAD_BYTES: u64 = MAX_RELEASE_SIZE;
