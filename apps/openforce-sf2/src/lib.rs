// SPDX-License-Identifier: GPL-3.0-or-later
//! The SpellForce 2 game window (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-STAGE`; the window itself is
//! OpenForce's, not an engine rule).
//!
//! The library holds the whole app so that it runs headless in tests: [`app::Sf2Game`] is a
//! [`sf_render::LiveApp`] over a [`sf2_save::CampaignGame`] and a [`sf2_render::stage::MapStage`].
//! The `openforce-sf2` binary only reads arguments and hands the app to `sf_render::run_live`.
//!
//! Public face for a scenario driver: [`app::Sf2Game`] (events through [`sf_render::LiveApp`]),
//! [`app::Sf2Game::probe`] ([`probe::Probe`]) and the aim calls [`app::Sf2Game::aim_ground`],
//! [`app::Sf2Game::aim_avatar`] and [`app::Sf2Game::aim_figure`]. The harness itself is
//! [`scenario`] (`docs/TESTING.md`, "The SF2 scenarios").

pub mod app;
pub mod audio;
pub mod boot;
pub mod camera;
pub mod clock;
pub mod cutscene;
pub mod cutscene_screen;
pub mod font;
pub mod input;
pub mod overlay;
pub mod probe;
pub mod scenario;
pub mod text;

pub use app::{GameOptions, RunStats, Sf2Game};
pub use audio::{Audio, AudioProbe};
pub use boot::{BootError, BootOptions, Install};
pub use probe::{AvatarProbe, CameraProbe, Probe};
