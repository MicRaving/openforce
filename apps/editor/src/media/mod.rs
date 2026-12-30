// SPDX-License-Identifier: GPL-3.0-or-later
//! The media window: hear every sound the editor lists and watch the game's movies.
//!
//! **Sounds.** The window lists every sound the install and the mod hold - effects, unit and combat
//! sounds, spells, interface sounds, ambience, music and speech - found through the editor's
//! audio source (`crate::cinematic::audio::Source`): the base pack, the converted `audio.ofpak`
//! (the `.opus` twin first, as the game's cue reader resolves it), the enabled mods' audio and
//! the loose folders. A sound is decoded with the game's decoders (`sf_audio`), converted to the
//! device's shape and played through the audio device ([`voice::Voice`]) with a volume, a loop
//! flag and a position bar. Other panels that name a sound put a **Listen** button beside it and ask the
//! editor to play it through the same voice (the cinematic speech picker does).
//!
//! **Movies.** The setup's converted pairs in `videos.ofpak` (and a mod's own `videos/` folder)
//! play with Play/Pause, a seek bar and a volume ([`video::VideoPlayer`]): the game's decoders
//! (`sf_render::video`, rav1d / openh264), the sound cut to the length the container declared, and
//! the device's position as the clock.
//!
//! The window is opened from the project chip's **Sound and video…** entry and by the `media:`
//! script step.

pub mod library;
pub mod video;
pub mod voice;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use library::{Category, Library, Movie};
use video::{Phase, VideoPlayer};
use voice::{Decoded, Voice};

/// The window's two pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Sounds,
    Videos,
}

/// A sound that is loading or playing.
struct NowPlaying {
    name: String,
    /// `mp3 44100 Hz stereo`, once decoded.
    label: String,
    seconds: f64,
}

/// The media window's state.
pub struct MediaState {
    pub open: bool,
    pub page: Page,
    pub search: String,
    pub category: Option<Category>,
    library: Option<((PathBuf, Option<PathBuf>), Library)>,
    voice: Voice,
    now: Option<NowPlaying>,
    loading: Option<(String, Receiver<Result<Decoded, String>>)>,
    video: Option<VideoPlayer>,
    /// The seek bar's value while the pointer holds it.
    scrub: Option<f64>,
    pub note: Option<String>,
    /// Every sound started in this run, in order (the scenario's evidence and the log).
    pub started: Vec<String>,
}

impl Default for MediaState {
    fn default() -> Self {
        MediaState {
            open: false,
            page: Page::Sounds,
            search: String::new(),
            category: None,
            library: None,
            voice: Voice::new(),
            now: None,
            loading: None,
            video: None,
            scrub: None,
            note: None,
            started: Vec::new(),
        }
    }
}

/// The time `m:ss`.
pub fn clock_text(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    format!("{}:{:04.1}", (seconds as u64) / 60, seconds % 60.0)
}

impl MediaState {
    /// Open the window on a page.
    #[cfg(test)]
    fn show_page(&mut self, page: Page) {
        self.open = true;
        self.page = page;
    }

    /// Mount the install and the mod once per pair; a different pair lists again.
    pub fn ensure_library(&mut self, install: Option<&Path>, mod_dir: Option<&Path>) {
        let key = (
            install.map(Path::to_path_buf).unwrap_or_default(),
            mod_dir.map(Path::to_path_buf),
        );
        if self.library.as_ref().is_some_and(|(have, _)| *have == key) {
            return;
        }
        let library = Library::open(&key.0, key.1.as_deref());
        self.library = Some((key, library));
    }

    /// The listed sounds and movies, once [`MediaState::ensure_library`] has run: the Assets
    /// hub browses the same list the player reads, so a name a tile shows always plays.
    pub fn library(&self) -> Option<&Library> {
        self.library.as_ref().map(|(_, library)| library)
    }

    /// The sound a script step or a panel names: the exact name, `sound/` + name, then the name
    /// with an extension, then the first listed sound that contains it.
    pub fn find_sound(&self, name: &str) -> Option<String> {
        let library = self.library()?;
        let wanted = name.trim().to_ascii_lowercase().replace('\\', "/");
        let has = |candidate: &str| library.sounds.iter().any(|s| s.name == candidate);
        let mut tries = vec![wanted.clone(), format!("sound/{wanted}")];
        for extension in ["wav", "mp3", "opus"] {
            tries.push(format!("sound/{wanted}.{extension}"));
            tries.push(format!("{wanted}.{extension}"));
        }
        if let Some(found) = tries.into_iter().find(|t| has(t)) {
            return Some(found);
        }
        library
            .sounds
            .iter()
            .find(|s| s.name.contains(&wanted))
            .map(|s| s.name.clone())
    }

    /// The bytes of a listed sound, for a reader that is not the player (the Assets hub's
    /// waveform strip). `None` when the library does not hold it.
    pub fn sound_bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.library()
            .and_then(|library| library.source.read_sound(name))
    }

    /// Start a sound by its listed name: read it through the audio source, decode it on a thread
    /// and hand it to the device when it is ready.
    pub fn play_sound(&mut self, name: &str) {
        let Some(bytes) = self.library().and_then(|l| l.source.read_sound(name)) else {
            self.note = Some(format!("{name}: no file for this sound"));
            eprintln!("editor: media: {name}: no file for this sound");
            return;
        };
        self.play_bytes(name, bytes);
    }

    /// Start a sound from its own bytes (the pack page's entry payload, read and crc-verified
    /// from the archive): decode on a thread, hand it to the device when it is ready.
    pub fn play_bytes(&mut self, name: &str, bytes: Vec<u8>) {
        let format = self.voice.format();
        if !self.voice.has_device() {
            self.note = self.voice.note().map(str::to_string);
        }
        self.voice.stop();
        self.now = None;
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("media-sound-decode".to_string())
            .spawn(move || {
                let _ = tx.send(voice::decode(&bytes, format));
            });
        match spawned {
            Ok(_) => self.loading = Some((name.to_string(), rx)),
            Err(error) => self.note = Some(format!("cannot start the sound decoder: {error}")),
        }
    }

    /// Stop the sound.
    pub fn stop_sound(&mut self) {
        self.voice.stop();
        self.loading = None;
        self.now = None;
    }

    /// The sound playing (or loading) now.
    pub fn playing_name(&self) -> Option<&str> {
        self.loading
            .as_ref()
            .map(|(name, _)| name.as_str())
            .or_else(|| self.now.as_ref().map(|n| n.name.as_str()))
    }

    /// Open a movie from the list.
    pub fn play_movie(&mut self, stem: &str) {
        let Some(movie) = self
            .library()
            .and_then(|l| l.movies.iter().find(|m| m.stem.eq_ignore_ascii_case(stem)))
            .cloned()
        else {
            self.note = Some(format!("no movie named {stem}"));
            return;
        };
        self.stop_sound();
        let volume = self.voice.volume;
        match VideoPlayer::open(movie, Voice::new()) {
            Ok(mut player) => {
                player.set_volume(volume);
                eprintln!("editor: media: movie {stem} opened");
                self.note = None;
                self.video = Some(player);
            }
            Err(refusal) => {
                eprintln!("editor: media: {refusal}");
                self.note = Some(refusal);
                self.video = None;
            }
        }
    }

    /// One frame's work: feed the device, collect a decoded sound, advance the movie. Returns
    /// whether the window wants another frame soon.
    pub fn tick(&mut self, ctx: &egui::Context) -> bool {
        let mut busy = false;
        self.voice.pump();
        if let Some((name, rx)) = self.loading.as_ref() {
            match rx.try_recv() {
                Ok(Ok(decoded)) => {
                    let name = name.clone();
                    eprintln!(
                        "editor: media: sound {name}: {} , {:.2} s, device {}",
                        decoded.label,
                        decoded.seconds,
                        self.voice
                            .device_name()
                            .unwrap_or_else(|| "none".to_string())
                    );
                    self.voice.play(decoded.samples, 0.0);
                    self.now = Some(NowPlaying {
                        name: name.clone(),
                        label: decoded.label,
                        seconds: decoded.seconds,
                    });
                    self.started.push(name);
                    self.loading = None;
                    self.note = self.voice.note().map(str::to_string);
                }
                Ok(Err(error)) => {
                    eprintln!("editor: media: sound {name}: {error}");
                    self.note = Some(format!("{name}: {error}"));
                    self.loading = None;
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => self.loading = None,
            }
        }
        if self.now.is_some() {
            if self.voice.finished() {
                self.now = None;
            } else {
                busy = true;
            }
        }
        if let Some(player) = self.video.as_mut() {
            if player.update(ctx) {
                busy = true;
            }
        }
        busy
    }

    /// Draw the window (a no-op while it is closed).
    pub fn window(&mut self, ctx: &egui::Context, install: Option<&Path>, mod_dir: Option<&Path>) {
        if !self.open {
            // A sound another panel's Listen button started goes on with the window closed.
            if self.tick(ctx) {
                ctx.request_repaint_after(std::time::Duration::from_millis(8));
            }
            return;
        }
        self.ensure_library(install, mod_dir);
        let mut open = true;
        egui::Window::new("Sound and video")
            .open(&mut open)
            .default_pos([24.0, 56.0])
            .resizable(true)
            .default_size([780.0, 640.0])
            .show(ctx, |ui| self.contents(ui));
        if !open {
            // Closing the window silences it: the sound stops and the movie is dropped.
            self.open = false;
            self.stop_sound();
            self.video = None;
        }
        if self.tick(ctx) {
            ctx.request_repaint_after(std::time::Duration::from_millis(8));
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.page, Page::Sounds, "Sounds");
            ui.selectable_value(&mut self.page, Page::Videos, "Videos");
            if let Some(library) = self.library() {
                ui.weak(format!(
                    "{} sounds, {} movies",
                    library.sounds.len(),
                    library.movies.len()
                ));
            }
        });
        ui.separator();
        match self.page {
            Page::Sounds => self.sounds_page(ui),
            Page::Videos => self.videos_page(ui),
        }
        if let Some(note) = self.note.clone() {
            ui.add_space(4.0);
            ui.colored_label(ui.visuals().warn_fg_color, note);
        }
    }

    /// The sound library as the Assets hub's Browse page shows it when the kind is Sounds
    /// (EDAUD-25): the search over the library's names, the groups and the play/stop list, the
    /// shared player's bar under it. The window calls the same panel.
    pub fn sounds_panel(&mut self, ui: &mut egui::Ui) {
        self.sounds_page(ui);
    }

    /// The movie library, the same fold (EDAUD-25).
    pub fn videos_panel(&mut self, ui: &mut egui::Ui) {
        self.videos_page(ui);
    }

    fn sounds_page(&mut self, ui: &mut egui::Ui) {
        let counts = self.library().map(Library::counts).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label("Search");
            crate::ui::widgets::search_field(ui, &mut self.search, "Part of a name, e.g. titan");
            let selected = self
                .category
                .map_or_else(|| "All groups".to_string(), |c| c.label().to_string());
            egui::ComboBox::from_id_salt("media-category")
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.category, None, "All groups");
                    for (category, count) in &counts {
                        ui.selectable_value(
                            &mut self.category,
                            Some(*category),
                            format!("{} ({count})", category.label()),
                        );
                    }
                });
        });
        let needle = self.search.trim().to_ascii_lowercase();
        let category = self.category;
        let rows: Vec<(String, Category)> = self
            .library()
            .map(|library| {
                library
                    .sounds
                    .iter()
                    .filter(|s| category.is_none_or(|c| s.category == c))
                    .filter(|s| {
                        needle.is_empty() || crate::ui::widgets::search_matches(&needle, &s.name)
                    })
                    .map(|s| (s.name.clone(), s.category))
                    .collect()
            })
            .unwrap_or_default();
        ui.weak(format!("{} shown", rows.len()));
        let playing = self.playing_name().map(str::to_string);
        let mut start: Option<String> = None;
        let mut stop = false;
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        let list_height = (ui.available_height() - 110.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(list_height)
            .auto_shrink([false, false])
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for (name, category) in rows.get(range).unwrap_or(&[]) {
                    ui.horizontal(|ui| {
                        let is_playing = playing.as_deref() == Some(name.as_str());
                        let label = if is_playing { "Stop" } else { "Play" };
                        if ui
                            .add_sized([48.0, 0.0], egui::Button::new(label))
                            .clicked()
                        {
                            if is_playing {
                                stop = true;
                            } else {
                                start = Some(name.clone());
                            }
                        }
                        let shown = name.strip_prefix("sound/").unwrap_or(name);
                        let text = egui::RichText::new(shown);
                        let text = if is_playing { text.strong() } else { text };
                        ui.label(text);
                        ui.weak(category.label());
                    });
                }
            });
        if stop {
            self.stop_sound();
        }
        if let Some(name) = start {
            self.play_sound(&name);
        }
        ui.separator();
        self.sound_bar(ui);
    }

    fn sound_bar(&mut self, ui: &mut egui::Ui) {
        match (&self.loading, &self.now) {
            (Some((name, _)), _) => {
                ui.label(format!("Loading {name} ."));
            }
            (None, Some(now)) => {
                let position = self.voice.position().unwrap_or(0.0).min(now.seconds);
                ui.label(format!("{}  -  {}", now.name, now.label));
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} / {}",
                        clock_text(position),
                        clock_text(now.seconds)
                    ));
                    let fraction = if now.seconds > 0.0 {
                        (position / now.seconds) as f32
                    } else {
                        0.0
                    };
                    ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).desired_width(360.0));
                });
            }
            (None, None) => {
                ui.weak("Press Play beside a sound.");
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Stop").clicked() {
                self.stop_sound();
            }
            ui.label("Volume");
            ui.add(
                egui::Slider::new(&mut self.voice.volume, 0.0..=1.5)
                    .show_value(false)
                    .fixed_decimals(2),
            );
            ui.checkbox(&mut self.voice.looping, "Loop");
            if let Some(device) = self.voice.device_name() {
                ui.weak(format!("Output: {device}"));
            }
        });
    }

    fn videos_page(&mut self, ui: &mut egui::Ui) {
        let movies: Vec<Movie> = self
            .library()
            .map(|library| library.movies.clone())
            .unwrap_or_default();
        if movies.is_empty() {
            ui.label(
                "No movies found: the install has no videos.ofpak and no videos folder, and the \
                 mod has none.",
            );
        }
        let open_stem = self.video.as_ref().map(|v| v.movie.stem.clone());
        let mut start: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("media-movies")
            .max_height(150.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for movie in &movies {
                    ui.horizontal(|ui| {
                        let current = open_stem.as_deref() == Some(movie.stem.as_str());
                        let button = ui.add_enabled(
                            movie.playable(),
                            egui::Button::new(if current { "Restart" } else { "Play" }),
                        );
                        if button.clicked() {
                            start = Some(movie.stem.clone());
                        }
                        ui.label(egui::RichText::new(&movie.stem).strong());
                        ui.weak(movie.detail());
                    });
                }
            });
        if let Some(stem) = start {
            self.play_movie(&stem);
        }
        ui.separator();
        self.video_stage(ui);
    }

    /// The open movie: the picture, Play/Pause, the seek bar, the volume and the notes.
    fn video_stage(&mut self, ui: &mut egui::Ui) {
        let Some(player) = self.video.as_mut() else {
            ui.weak("Pick a movie to watch it.");
            return;
        };
        let size = player
            .picture_size()
            .map_or(egui::vec2(720.0, 576.0), |(w, h)| {
                egui::vec2(w as f32, h as f32)
            });
        let width = ui.available_width().min(size.x).max(240.0);
        let shown = egui::vec2(width, width * size.y / size.x.max(1.0));
        let (rect, _) = ui.allocate_exact_size(shown, egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, crate::ui::style::EMBER_FORGE.black);
        if let Some(texture) = player.texture() {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                crate::ui::style::EMBER_FORGE.white,
            );
        } else if player.phase() == Phase::Loading {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "loading .",
                egui::FontId::proportional(16.0),
                crate::ui::style::EMBER_FORGE.mute,
            );
        }
        let phase = player.phase();
        ui.horizontal(|ui| {
            let label = match phase {
                Phase::Playing => "Pause",
                Phase::Loading => "Loading",
                _ => "Play",
            };
            if ui
                .add_enabled(
                    phase != Phase::Loading && phase != Phase::Failed,
                    egui::Button::new(label),
                )
                .clicked()
            {
                if phase == Phase::Playing {
                    player.pause();
                } else {
                    player.resume();
                }
            }
            let duration = player.duration().max(0.001);
            let mut value = self
                .scrub
                .unwrap_or_else(|| player.position().min(duration));
            let slider = ui.add(
                egui::Slider::new(&mut value, 0.0..=duration)
                    .show_value(false)
                    .smart_aim(false),
            );
            if slider.dragged() {
                self.scrub = Some(value);
            } else if slider.drag_stopped() || (slider.changed() && self.scrub.is_none()) {
                self.scrub = None;
                player.seek(value, matches!(phase, Phase::Playing | Phase::Ended));
            }
            ui.label(format!(
                "{} / {}",
                clock_text(self.scrub.unwrap_or_else(|| player.position())),
                clock_text(player.duration())
            ));
        });
        ui.horizontal(|ui| {
            ui.label("Volume");
            let mut volume = player.volume();
            if ui
                .add(
                    egui::Slider::new(&mut volume, 0.0..=1.5)
                        .show_value(false)
                        .fixed_decimals(2),
                )
                .changed()
            {
                player.set_volume(volume);
            }
            if let Some((w, h)) = player.picture_size() {
                ui.weak(format!("{w}x{h}, {:.2} fps", player.fps()));
            }
            ui.weak(match phase {
                Phase::Loading => "decoding",
                Phase::Playing => "playing",
                Phase::Paused => "paused",
                Phase::Ended => "ended",
                Phase::Failed => "failed",
            });
            if player.sound_pending() {
                ui.weak("(sound decoding)");
            } else if !player.has_sound() && player.movie.audio.is_some() {
                ui.weak("(no sound: no output device or the sound did not decode)");
            }
        });
        if let Some(note) = player
            .note
            .clone()
            .or_else(|| player.voice_note().map(str::to_string))
        {
            ui.colored_label(ui.visuals().warn_fg_color, note);
        }
    }

    /// The player alone, without either list: the sound's progress bar and the open movie. The
    /// Assets hub draws this beside a sound or a movie it previews, so both panels play through
    /// the same device and decoders.
    pub fn player(&mut self, ui: &mut egui::Ui) {
        self.sound_bar(ui);
        if self.video.is_some() {
            ui.separator();
            self.video_stage(ui);
        }
    }

    /// One step of the window's script vocabulary (`media:STEP`): `open`, `close`,
    /// `page=sounds|videos`, `search=TEXT`, `category=ID|all`, `play=NAME`, `stop`, `loop=0|1`,
    /// `volume=0.0-1.5`, `video=STEM`, `pause`, `resume`, `seek=SECONDS`.
    pub fn apply_step(
        &mut self,
        step: &str,
        install: Option<&Path>,
        mod_dir: Option<&Path>,
    ) -> Result<(), String> {
        let step = step.trim();
        let (verb, value) = step
            .split_once('=')
            .map_or((step, ""), |(verb, value)| (verb.trim(), value.trim()));
        self.ensure_library(install, mod_dir);
        match verb {
            "open" => self.open = true,
            "close" => self.open = false,
            "page" => {
                self.open = true;
                self.page = match value {
                    "sounds" => Page::Sounds,
                    "videos" => Page::Videos,
                    other => return Err(format!("media page `{other}`: sounds or videos")),
                };
            }
            "search" => {
                self.open = true;
                self.page = Page::Sounds;
                self.search = value.to_string();
            }
            "category" => {
                self.open = true;
                self.page = Page::Sounds;
                self.category = if value.eq_ignore_ascii_case("all") {
                    None
                } else {
                    Some(
                        Category::from_id(value)
                            .ok_or_else(|| format!("no sound group `{value}`"))?,
                    )
                };
            }
            "play" => {
                self.open = true;
                self.page = Page::Sounds;
                let name = self
                    .find_sound(value)
                    .ok_or_else(|| format!("no sound named `{value}` in the install"))?;
                self.play_sound(&name);
            }
            "stop" => self.stop_sound(),
            "loop" => self.voice.looping = matches!(value, "1" | "true" | "on" | ""),
            "volume" => {
                let volume: f32 = value
                    .parse()
                    .map_err(|_| format!("media volume `{value}` is not a number"))?;
                self.voice.volume = volume.clamp(0.0, 1.5);
            }
            "video" => {
                self.open = true;
                self.page = Page::Videos;
                self.play_movie(value);
                if let Some(note) = self.note.clone() {
                    return Err(note);
                }
            }
            "pause" => self.video.as_mut().ok_or("no movie is open")?.pause(),
            "resume" => self.video.as_mut().ok_or("no movie is open")?.resume(),
            "seek" => {
                let seconds: f64 = value
                    .parse()
                    .map_err(|_| format!("media seek `{value}` is not a number of seconds"))?;
                let player = self.video.as_mut().ok_or("no movie is open")?;
                let play = player.wants_play();
                player.seek(seconds, play);
                eprintln!("editor: media: seek to {seconds:.1} s (play afterwards: {play})");
            }
            other => {
                return Err(format!(
                    "unknown media step `{other}`; known: open, close, page=, search=, category=, \
                     play=, stop, loop=, volume=, video=, pause, resume, seek="
                ))
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    fn wav(frames: usize) -> Vec<u8> {
        let data: Vec<u8> = (0..frames)
            .flat_map(|i| {
                let value: i16 = if (i / 8) % 2 == 0 { 6_000 } else { -6_000 };
                value.to_le_bytes()
            })
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&22_050u32.to_le_bytes());
        out.extend_from_slice(&44_100u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    /// A packed install with two sounds (one with a converted twin) and no movies.
    fn install(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("editav12-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/GameData.cff"), b"x").unwrap();
        let mut base = PackWriter::new();
        base.add(EntryInput::new("sound/step_zzfixture_01.wav", wav(4_000)));
        base.add(EntryInput::new(
            "sound/zzfixture_bad.mp3",
            b"not really".to_vec(),
        ));
        std::fs::write(root.join("base.ofpak"), base.finish().unwrap()).unwrap();
        root
    }

    #[test]
    fn the_window_lists_the_installs_sounds_and_finds_one_by_a_stem() {
        let root = install("list");
        let mut media = MediaState::default();
        media.ensure_library(Some(&root), None);
        let names: Vec<&str> = media
            .library()
            .unwrap()
            .sounds
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert!(names.contains(&"sound/step_zzfixture_01.wav"), "{names:?}");
        assert_eq!(
            media.find_sound("step_zzfixture_01").as_deref(),
            Some("sound/step_zzfixture_01.wav")
        );
        assert_eq!(
            media.find_sound("zzfixture_0").as_deref(),
            Some("sound/step_zzfixture_01.wav"),
            "a part of a name finds the first match"
        );
        assert_eq!(media.find_sound("nothing like it"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sound_decodes_on_its_thread_and_a_bad_one_is_a_note() {
        let root = install("play");
        let mut media = MediaState {
            voice: Voice::with_sink(Box::new(sf_audio::sink::MemorySink::with_format(
                sf_audio::playback::OutputFormat::new(48_000, 2).unwrap(),
            ))),
            ..MediaState::default()
        };
        media.ensure_library(Some(&root), None);
        let ctx = egui::Context::default();
        media.play_sound("sound/step_zzfixture_01.wav");
        for _ in 0..400 {
            media.tick(&ctx);
            if !media.started.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(media.started, ["sound/step_zzfixture_01.wav"]);
        // The second file is not audio: a note, nothing started.
        media.play_sound("sound/zzfixture_bad.mp3");
        for _ in 0..400 {
            media.tick(&ctx);
            if media.note.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(media
            .note
            .as_deref()
            .unwrap_or("")
            .contains("zzfixture_bad"));
        assert_eq!(media.started.len(), 1);
        media.play_sound("sound/missing.wav");
        assert!(media.note.as_deref().unwrap().contains("no file"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_steps_drive_the_window_and_refuse_nonsense() {
        let root = install("steps");
        let mut media = MediaState::default();
        media.apply_step("open", Some(&root), None).unwrap();
        assert!(media.open);
        media
            .apply_step("category=units", Some(&root), None)
            .unwrap();
        assert_eq!(media.category, Some(Category::Units));
        media
            .apply_step("search=zzfixture", Some(&root), None)
            .unwrap();
        assert_eq!(media.search, "zzfixture");
        media.apply_step("volume=0.5", Some(&root), None).unwrap();
        assert!((media.voice.volume - 0.5).abs() < f32::EPSILON);
        assert!(media
            .apply_step("category=nope", Some(&root), None)
            .is_err());
        assert!(media
            .apply_step("play=zzz-no-such", Some(&root), None)
            .is_err());
        assert!(media.apply_step("pause", Some(&root), None).is_err());
        assert!(media.apply_step("fly", Some(&root), None).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_window_draws_for_both_pages() {
        let root = install("draw");
        let mut media = MediaState::default();
        let ctx = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        for page in [Page::Sounds, Page::Videos] {
            media.show_page(page);
            let mut output = ctx.run_pass(input(), |ctx| {
                media.window(ctx, Some(&root), None);
            });
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty(), "{page:?} draws");
        }
        assert_eq!(clock_text(75.4), "1:15.4");
        let _ = std::fs::remove_dir_all(&root);
    }
}
