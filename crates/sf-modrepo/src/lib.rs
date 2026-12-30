// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-modrepo - the mod repository: signed index and root, trust, resolver, download,
//! verify, transaction, apply decision, cache and bundles (MODREPO, `docs/spec/MOD-REPO.md`).
//!
//! # Where this crate sits, and why
//!
//! **Layer 7** in `xtask/src/layers.rs` (the table there is the gate). It reads `sf-mod`
//! (layer 6: the file formats, load list, package verify, compatibility, the journal and
//! recovery) and `sf-fetch` (layer 0: the bounded HTTPS get and resumable verified
//! download). Its readers are the setup programme (10), sfkit and the editor (9) - all
//! strictly above it. `apps/openforce` never links it: the game stays offline and the
//! offline gate refuses that edge (MODREPO-01-153).
//!
//! # What is here
//!
//! * [`text`], [`limits`] - the validation primitives and every bound, one constant per rule.
//! * [`minisig`] - multi-signature minisign boxes and threshold verification.
//! * [`root`] - `root.json`, its role thresholds and the n+1 chain with rotation.
//! * [`index`] - `index.json`, `revoked.json`, release statements and the effective
//!   yank/revocation sets.
//! * [`trust`] - `.repo/trust.json`: repositories, pinned roots, serials and author pins.
//! * [`default_roots`] - the compiled-in default root (a placeholder until the ceremony).
//!
//! No panics on input (the workspace lints): every document is bounded before it is parsed
//! and every failure is a typed message, never an unwind (MODREPO-01-159).

pub mod cache;
pub mod default_roots;
pub mod download;
pub mod handover_flow;
pub mod index;
pub mod install;
pub mod limits;
pub mod minisig;
pub mod refresh;
pub mod resolve;
pub mod root;
pub mod store;
pub mod text;
pub mod trust;

/// The repository identity record a state row, a handover and the trust store share
/// (MODREPO-01-99).
pub use sf_mod::repo_state::RepoRef;
