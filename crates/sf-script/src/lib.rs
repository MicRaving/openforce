// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-script - the tolua bridge and the script side of the engine API (WP-07).
//!
//! Layer 4, one step above [`sf_lua`] (`docs/ARCHITECTURE.md` §2): the Lua 4.0 runtime runs the
//! shipped scripts, and this crate is what those scripts call when they ask the engine for
//! something. The register it installs is the measured one: **757 declarations - 443 class
//! methods across 49 classes plus 314 free functions** (`evidence/script_api_surface.csv`,
//! from the parent's name register; the census is re-measured in tests here).
//!
//! Three things this crate deliberately does **not** do:
//!
//! * it does not invent a name. Every class, method and free function it registers comes from
//!   [`surface`], and a binding whose name the register does not list is refused at
//!   registration time;
//! * it does not invent an argument count. [`Arity`] separates an un-recovered count
//!   ([`Arity::Unknown`], what the binding layer carries), a **lower bound measured from the
//!   official scripts' call sites** ([`Arity::Observed`], [`observed`]), a count recovered from
//!   the original wrapper ([`Arity::Known`], none yet) and the count of a binding written here
//!   ([`Arity::Host`], the worked examples only);
//! * it does not let a script hold a pointer. A script-visible object is a `userdata` carrying
//!   an [`ObjectHandle`], resolved through a [`Registry`]; a stale or wrong-class handle is a
//!   Lua error, never a dereference.
//!
//! Declarations with no implementation yet raise a specific error when called -
//! `script API not bound yet: CGdFigure.GetACBase (0067ca79)` - so an unimplemented corner of
//! the register is loud at the exact call that wanted it rather than a nil that a script could
//! quietly branch on.
//!
//! The host layer beside it (`host`) covers the rest of what the shipped scripts call: the 765
//! globals no shipped chunk defines, the 186 members the corpus reads on the 126
//! table-shaped ones, and the 14 + 3 + 0 members it reaches on the values a class table's `new`
//! returns (the local flow, the interprocedural one and the constant-keyed table one, kept as
//! separate tables); `tests/member_corpus.rs`, `tests/instance_corpus.rs`,
//! `tests/interproc_corpus.rs` and `tests/table_corpus.rs` re-derive those surfaces from the
//! installation.
//!
//! ```
//! use sf_lua::State;
//! use sf_script::{server_of, ScriptServer};
//!
//! let mut st = State::new();
//! sf_lua::install(&mut st);
//! let server = ScriptServer::with_demonstrations().unwrap();
//! server.install(&mut st).unwrap();
//!
//! // A bound method needs a live object of its class, so the host registers one first.
//! let handle = server
//!     .register_object("CUtlConfigFile", Box::new(sf_script::demo::ConfigFileObject::new()))
//!     .unwrap();
//! st.set_global("cfg", server.handle_value(handle));
//!
//! sf_lua::run(&mut st, "doc", b"cfg:SetString('mode', 'skirmish')").unwrap();
//! let out = sf_lua::run(&mut st, "doc", b"return cfg:GetString('mode')").unwrap();
//! assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"skirmish");
//!
//! // And an unimplemented declaration says so.
//! let err = sf_lua::run(&mut st, "doc", b"return CGdFigure.GetACBase()").unwrap_err();
//! assert!(err.message.contains("script API not bound yet"));
//! # let _ = server_of(&st);
//! ```

pub mod arity;
pub mod binding;
pub mod camera_program;
pub mod census;
pub mod cutscene_cue;
pub mod declared_table;
pub mod demo;
pub mod handle;
pub mod host;
pub mod host_scan;
pub mod host_surface_table;
pub mod instance_scan;
pub mod instance_surface_table;
pub mod interproc_scan;
pub mod interproc_surface_table;
pub mod lua_blocks;
pub mod member_scan;
pub mod member_surface_table;
pub mod motion_spline;
pub mod observed;
pub mod observed_table;
pub mod server;
pub mod surface;
pub mod table_surface_table;

pub use arity::Arity;
pub use binding::{not_bound_message, Target};
pub use camera_program::{
    parse as parse_camera_program, CameraArg, CameraCall, CameraScript,
    ParseError as CameraProgramError,
};
pub use cutscene_cue::{
    campaign_slot, shipped_stems, shipped_triggers, triggers, CampaignSlot, CueRefusal,
    CutsceneFile, CutsceneTrigger, TriggerKind, CAMPAIGN_SLOTS, CAMPAIGN_SLOT_COUNT,
    CUTSCENE_DIRECTORY, CUTSCENE_EXTENSION, SHIPPED_CUTSCENE_FILES,
};
pub use demo::ConfigFileObject;
pub use handle::{ClassTag, ObjectHandle, Registry, ScriptObject};
pub use host::{
    arity_of, find as find_host, find_instance_member, find_member, install as install_host,
    install_globals as install_host_globals,
    install_interproc_instances as install_host_interproc_instances,
    install_local_instances as install_host_local_instances,
    install_members as install_host_members, install_stub as install_host_stub,
    install_stub_globals as install_host_stub_globals,
    install_stub_members as install_host_stub_members, interproc_members_of, is_host_member,
    is_host_name, is_instance_class, HostApi, HostInstallReport, HostShape, MemberShape, StubHost,
};
pub use lua_blocks::long_strings;
pub use motion_spline::{
    parse as parse_motion_spline, MotionSpline, ParseError as MotionSplineError, PerPointVerb,
    SplinePoint, PER_POINT_VERBS,
};
pub use observed::{
    observed_arities, observed_arity, CallForm, CallSite, NameIndex, ObservationSet,
};
pub use server::{server_of, InstallReport, ScriptServer, HANDLE_TAG, HOST_KEY};

/// Errors from this crate are the Lua runtime's, re-exported so a caller needs one import.
pub use sf_lua::{LuaError, LuaErrorKind};
/// Fallible work here returns `R<T>`.
pub type R<T> = sf_lua::R<T>;

/// Install the whole register into a fresh host, and keep that host alive inside the state.
///
/// Every declaration gets a home; the 757 of them that have no implementation raise
/// `script API not bound yet: ...` when a script calls them. [`install_with_demonstrations`]
/// also binds the three worked examples of [`demo`].
///
/// `install` the Lua runtime's own library first (`sf_lua::install`), as the game does: the
/// register shares `type` and `foreach` with it, and those two names are then left in place.
pub fn install(st: &mut sf_lua::State) -> R<InstallReport> {
    ScriptServer::new().install(st)
}

/// [`install`], plus the worked bindings of [`demo`].
pub fn install_with_demonstrations(st: &mut sf_lua::State) -> R<InstallReport> {
    ScriptServer::with_demonstrations()?.install(st)
}
