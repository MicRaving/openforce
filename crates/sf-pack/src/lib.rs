// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-pack — OpenForce's own asset archive (`docs/spec/ASSETS-04-PACK.md`).
//!
//! Layer 1 (the format layer, beside `sf-io`, whose readers it uses; `sf-assets` reads the
//! game folder through this crate's `gamedata::FileSource` trait). The game reads its assets
//! as many small files: the install's `.pak` archives and
//! loose files, the unpacked corpus and the curated game folder (`%LOCALAPPDATA%\OpenForce\
//! gamedata`: `textures/`, `textures_hd/`, `models_hd/`, `faces/`). An archive turns that into
//! **one open file, one read per entry**: no per-file `CreateFile`, no directory walk, and the
//! entries that compress are stored zstd-compressed at a fast level.
//!
//! # What is here
//!
//! * [`format`] — the container: one header, a sorted index, per-entry payloads. Parse,
//!   write, and the hash that says an entry read back is the entry written.
//! * [`archive`] — the reader: an opened archive, a lookup by name, and a positioned read
//!   that is safe from several threads at once (every read opens its own handle; nothing is
//!   shared mutably).
//! * [`writer`] — the packer: entries in, archive out, deterministically.
//! * [`patch`] — the rewrite: drop and replace entries, copy the rest by range
//!   (`ASSETS-04-PACK-12`).
//!
//! # The two invariants this crate lives by
//!
//! 1. **No panics on input.** An archive is untrusted bytes like every original format
//!    (`AGENTS.md`, rule "No panics on input"): every offset, count and length is bounded against the file before
//!    it is used or allocated, a name that is not UTF-8 is refused, and a payload that fails
//!    its hash or its zstd frame is an error, never a guess.
//! 2. **The index is the truth.** A name resolves by binary search over the sorted index;
//!    an entry's payload is read at its recorded offset and length, and its stored hash is
//!    checked against the bytes before they are handed out.

pub mod archive;
pub mod format;
pub mod patch;
// The ZIP-readable side of a pack (local headers before the payloads, a central directory
// appended): every writer writes it, every OFPACK reader ignores it (`docs/FORMATS.md` §7A).
pub mod polyglot;
pub mod stream;
pub mod writer;
// A small ZIP reader (central directory, ZIP64, stored and deflated members): the setup's mod
// packs and the packaging tool's pinned tool download both read archives of that shape.
pub mod zip;

pub use archive::{
    bytes_read, set_read_hook, Archive, ArchiveEntry, EntryReader, Source, StoredEntry,
};
pub use format::{
    Compression, Crc32, EntryRecord, Header, PackError, MAX_ENTRIES, MAX_ENTRY_BYTES,
    MAX_NAME_BYTES, PACK_EXTENSION, PACK_MAGIC, PACK_VERSION,
};
pub use patch::{compose_archive, patch_archive, ComposeEntry, PatchFile, PatchPlan, PatchReport};
pub use polyglot::{file_has_zip_directory, has_zip_directory, ZipWriter};
pub use stream::{pack_files, verify_files, StreamInput, StreamReport};
pub use writer::{EntryInput, PackWriter, PackedEntry, MIN_COMPRESS_BYTES, ZSTD_LEVEL};
