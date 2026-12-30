// SPDX-License-Identifier: GPL-3.0-or-later
//! sfkit as a library: one command registry, three fronts over it.
//!
//! `docs/AGENT_SURFACE.md` §3 fixes the contract: the CLI, the JSON control channel and the
//! MCP server are three transports of the **same** vocabulary, and `command.list` /
//! `command.help` make that vocabulary discoverable. This crate holds the registry
//! ([`commands`]), the shared JSON-lines request shape ([`wire`]) and the two driving fronts
//! ([`control`], [`mcp`]); the binary in `main.rs` is the CLI front and starts the other two.
//!
//! The point of the library split is that the integration tests in `tests/fronts.rs` can start
//! the real socket and stdio fronts in process and prove, for every registry command, that all
//! three reach it (`docs/ARCHITECTURE.md` section 5).

pub mod assets_convert;
pub mod audio;
pub mod audio_convert;
pub mod commands;
pub mod control;
pub mod curated_audit;
pub mod digest;
pub mod face;
pub mod face_insert;
pub mod face_speakers;
pub mod face_template;
// The converted folder's files, loose or sealed in its `.ofpak`: what a re-run reads its record
// and its current outputs from (`docs/spec/ASSETS-04-PACK.md`).
pub mod folder_files;
pub mod game;
pub mod hdcombine;
pub mod hdmesh;
pub mod hdrepair;
pub mod jobs;
pub mod lua;
pub mod mcp;
pub mod mods;
pub mod mods_repo;
pub mod mp;
pub mod pack;
pub mod packwrite;
pub mod parity;
pub mod perf;
pub mod play;
pub mod probe;
pub mod session;
pub mod sfsf_port;
pub mod skirmish;
pub mod ui;
pub mod video;
pub mod walk;
pub mod wire;
