// SPDX-License-Identifier: GPL-3.0-or-later
//! Off-frame work: a worker thread lists a screen's textures and decodes its pictures.
//!
//! A frame asks and never waits. One worker owns an [`Inventory`] (the install's mesh index, built
//! on the worker) and an [`Assets`]; it answers a screen's listing first and the pictures the
//! grid asks for after it. [`Decoder::poll`] turns whatever finished into the panel's state and
//! egui textures.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use crate::import::texture::decode;

use super::inventory::{Assets, Inventory, ScreenTextures};

/// A decoded picture, kept at the size the UI draws it.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The picture's own size in texels (before any shrink).
    pub source_width: u32,
    pub source_height: u32,
    /// The file's own format (`BC3`, `TGA true colour 32`, ...).
    pub format: String,
    pub width: u32,
    pub height: u32,
    /// The share of texels that are not (nearly) transparent, 0 to 1.
    pub visible: f32,
    /// `width * height * 4` RGBA8 bytes, row 0 on top.
    pub rgba: Vec<u8>,
}

impl Picture {
    /// Whether the file's alpha is empty (almost no texel above the cut-off): the game's art of
    /// that kind is drawn without alpha, so the panel draws it opaque by default.
    pub fn alpha_empty(&self) -> bool {
        self.visible < ALPHA_EMPTY_BELOW
    }
}

/// The share of visible texels below which a picture's alpha counts as empty.
pub const ALPHA_EMPTY_BELOW: f32 = 0.02;

/// The picture with every alpha set to opaque.
pub fn opaque_rgba(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for texel in out.as_chunks_mut::<4>().0 {
        texel[3] = 255;
    }
    out
}

/// One job for the worker.
enum Job {
    /// List screen `index`'s textures.
    Screen { index: usize },
    /// Decode one picture.
    Picture {
        key: String,
        path: String,
        /// The longest side the worker keeps (it samples the source).
        max_side: u32,
    },
}

/// A finished job.
enum Answer {
    Screen {
        index: usize,
        screen: ScreenTextures,
    },
    Picture {
        key: String,
        picture: Result<Picture, String>,
    },
}

/// The screens and pictures of one panel, worked off the frame.
pub struct Decoder {
    install: Option<PathBuf>,
    mod_dir: Option<PathBuf>,
    jobs: Option<Sender<Job>>,
    results: Option<Receiver<Answer>>,
    /// Picture keys asked for (in flight or finished), so a frame asks once.
    requested: BTreeSet<String>,
    pictures: BTreeMap<String, Option<Picture>>,
    /// Why a picture could not be made.
    reasons: BTreeMap<String, String>,
    textures: BTreeMap<String, egui::TextureHandle>,
    /// For a picture whose alpha is empty: the texture with its alpha as stored.
    alpha_textures: BTreeMap<String, egui::TextureHandle>,
    /// Screens asked for since the worker last answered.
    screens_asked: BTreeSet<usize>,
    /// Finished screen listings the panel has not taken yet.
    screens: Vec<(usize, ScreenTextures)>,
    /// How many decodes the worker has not answered yet.
    outstanding: usize,
    /// Textures made so far (unique debug names).
    made: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new(None, None)
    }
}

impl Decoder {
    /// How many picture decodes may be queued at once: a grid asks for the tiles it shows, the
    /// rest follow as answers arrive.
    pub const MAX_OUTSTANDING: usize = 12;

    pub fn new(install: Option<PathBuf>, mod_dir: Option<PathBuf>) -> Decoder {
        Decoder {
            install,
            mod_dir,
            jobs: None,
            results: None,
            requested: BTreeSet::new(),
            pictures: BTreeMap::new(),
            reasons: BTreeMap::new(),
            textures: BTreeMap::new(),
            alpha_textures: BTreeMap::new(),
            screens_asked: BTreeSet::new(),
            screens: Vec::new(),
            outstanding: 0,
            made: 0,
        }
    }

    /// Point the decoder at another install or mod: the pictures and listings of the old one are
    /// dropped and a stale worker is left to drain.
    pub fn set_source(&mut self, install: Option<PathBuf>, mod_dir: Option<PathBuf>) {
        if self.install == install && self.mod_dir == mod_dir {
            return;
        }
        self.install = install;
        self.mod_dir = mod_dir;
        self.jobs = None;
        self.results = None;
        self.requested.clear();
        self.pictures.clear();
        self.reasons.clear();
        self.textures.clear();
        self.alpha_textures.clear();
        self.screens_asked.clear();
        self.screens.clear();
        self.outstanding = 0;
    }

    /// Ask for screen `index`'s textures. One ask per listing: a screen already asked for asks
    /// nothing until its answer arrives.
    pub fn request_screen(&mut self, index: usize) {
        if self.screens_asked.contains(&index) {
            return;
        }
        self.screens_asked.insert(index);
        let Some(sender) = self.worker().cloned() else {
            self.screens.push((index, ScreenTextures::default()));
            return;
        };
        if sender.send(Job::Screen { index }).is_err() {
            self.screens.push((index, ScreenTextures::default()));
        }
    }

    /// Take the screen listings that finished since the last call.
    pub fn take_screens(&mut self) -> Vec<(usize, ScreenTextures)> {
        let mut out = Vec::new();
        while let Some(answer) = self.screens.pop() {
            self.screens_asked.remove(&answer.0);
            out.push(answer);
        }
        out.reverse();
        out
    }

    /// Forget one file's pictures (after it was replaced or restored).
    pub fn forget(&mut self, path: &str) {
        let preview = format!("preview:{path}");
        self.pictures.remove(path);
        self.pictures.remove(&preview);
        self.reasons.remove(path);
        self.reasons.remove(&preview);
        self.textures.remove(path);
        self.textures.remove(&preview);
        self.alpha_textures.remove(path);
        self.alpha_textures.remove(&preview);
        self.requested.remove(path);
        self.requested.remove(&preview);
    }

    /// Whether a picture key was asked for.
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn is_requested(&self, key: &str) -> bool {
        self.requested.contains(key)
    }

    /// Ask for `path` under `key`, kept to `max_side` texels. A key already asked for asks
    /// nothing; a full queue drops the request (the next frame asks again).
    pub fn request(&mut self, key: &str, path: &str, max_side: u32) {
        if self.requested.contains(key) || self.outstanding >= Decoder::MAX_OUTSTANDING {
            return;
        }
        self.requested.insert(key.to_string());
        let Some(sender) = self.worker().cloned() else {
            self.pictures.insert(key.to_string(), None);
            return;
        };
        if sender
            .send(Job::Picture {
                key: key.to_string(),
                path: path.to_string(),
                max_side,
            })
            .is_err()
        {
            self.pictures.insert(key.to_string(), None);
        } else {
            self.outstanding += 1;
        }
    }

    /// The texture of a key, once its decode finished.
    pub fn texture(&self, key: &str) -> Option<&egui::TextureHandle> {
        self.textures.get(key)
    }

    /// The texture of a key with its alpha as the file stores it (only kept for a picture whose
    /// alpha is empty; any other picture's [Decoder::texture] already has it).
    pub fn texture_with_alpha(&self, key: &str) -> Option<&egui::TextureHandle> {
        self.alpha_textures
            .get(key)
            .or_else(|| self.textures.get(key))
    }

    /// The picture of a key, once its decode finished (its size and format live here).
    pub fn picture(&self, key: &str) -> Option<&Picture> {
        self.pictures.get(key).and_then(Option::as_ref)
    }

    /// Why the key's decode failed, once it did.
    pub fn reason(&self, key: &str) -> Option<&str> {
        self.reasons.get(key).map(String::as_str)
    }

    /// Whether the key's decode came back empty (the file could not be read or decoded).
    pub fn failed(&self, key: &str) -> bool {
        matches!(self.pictures.get(key), Some(None))
    }

    /// Take every finished job and make its egui texture. Call once at the start of the panel.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(results) = &self.results else {
            return;
        };
        loop {
            match results.try_recv() {
                Ok(Answer::Screen { index, screen }) => {
                    self.screens.push((index, screen));
                }
                Ok(Answer::Picture { key, picture }) => {
                    self.outstanding = self.outstanding.saturating_sub(1);
                    let picture = match picture {
                        Ok(picture) => Some(picture),
                        Err(why) => {
                            self.reasons.insert(key.clone(), why);
                            None
                        }
                    };
                    if let Some(picture) = &picture {
                        let size = [picture.width as usize, picture.height as usize];
                        // A file whose alpha is empty is drawn without it by default; the
                        // texture with its alpha as stored is kept for the preview's toggle.
                        let drawn = if picture.alpha_empty() {
                            opaque_rgba(&picture.rgba)
                        } else {
                            picture.rgba.clone()
                        };
                        let name = format!("uiskin-{}", self.made);
                        self.made += 1;
                        self.textures.insert(
                            key.clone(),
                            ctx.load_texture(
                                name,
                                egui::ColorImage::from_rgba_unmultiplied(size, &drawn),
                                egui::TextureOptions::LINEAR,
                            ),
                        );
                        if picture.alpha_empty() {
                            let name = format!("uiskin-alpha-{}", self.made);
                            self.made += 1;
                            self.alpha_textures.insert(
                                key.clone(),
                                ctx.load_texture(
                                    name,
                                    egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba),
                                    egui::TextureOptions::LINEAR,
                                ),
                            );
                        }
                    }
                    self.pictures.insert(key, picture);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.outstanding = 0;
                    break;
                }
            }
        }
    }

    /// The worker's sender, started on first use. `None` without an install: there is nothing to
    /// read.
    fn worker(&mut self) -> Option<&Sender<Job>> {
        if self.jobs.is_some() {
            return self.jobs.as_ref();
        }
        let install = self.install.clone()?;
        let mod_dir = self.mod_dir.clone();
        let (job_tx, job_rx) = channel::<Job>();
        let (result_tx, result_rx) = channel::<Answer>();
        std::thread::Builder::new()
            .name("uiskin-pictures".to_string())
            .spawn(move || {
                let assets = Assets::open(Some(&install), mod_dir.as_deref());
                let mut inventory: Option<Inventory> = None;
                while let Ok(job) = job_rx.recv() {
                    let answer = match job {
                        Job::Screen { index } => {
                            let listed = inventory
                                .get_or_insert_with(|| {
                                    Inventory::open(Some(&install), mod_dir.as_deref())
                                })
                                .screen(index)
                                .clone();
                            Answer::Screen {
                                index,
                                screen: listed,
                            }
                        }
                        Job::Picture {
                            key,
                            path,
                            max_side,
                        } => Answer::Picture {
                            key,
                            picture: assets
                                .read(&path)
                                .ok_or_else(|| {
                                    "the file is not in the mod, the install or its paks"
                                        .to_string()
                                })
                                .and_then(|bytes| shrink(&path, &bytes, max_side)),
                        },
                    };
                    if result_tx.send(answer).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        self.jobs = Some(job_tx);
        self.results = Some(result_rx);
        self.jobs.as_ref()
    }
}

/// Decode a picture and shrink it (nearest texel) to fit `max_side`.
fn shrink(path: &str, bytes: &[u8], max_side: u32) -> Result<Picture, String> {
    let picture = decode(path, bytes).map_err(|e| e.to_string())?;
    let (sw, sh) = (picture.width as usize, picture.height as usize);
    if sw == 0 || sh == 0 {
        return Err("the picture has no texels".into());
    }
    let step = sw
        .max(sh)
        .div_ceil(usize::try_from(max_side.max(1)).unwrap_or(usize::MAX))
        .max(1);
    let (tw, th) = ((sw / step).max(1), (sh / step).max(1));
    let mut rgba = Vec::with_capacity(tw.saturating_mul(th).saturating_mul(4));
    for y in 0..th {
        for x in 0..tw {
            let at = (y * step * sw + x * step) * 4;
            rgba.extend_from_slice(picture.rgba.get(at..at + 4).unwrap_or(&[0, 0, 0, 0]));
        }
    }
    let seen = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|texel| texel[3] > 8)
        .count();
    let visible = seen as f32 / (rgba.len() / 4).max(1) as f32;
    Ok(Picture {
        visible,
        source_width: picture.width,
        source_height: picture.height,
        format: picture.source,
        width: tw as u32,
        height: th as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 8x4 RGBA PNG of one colour.
    fn solid_png(w: u32, h: u32, texel: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            let data: Vec<u8> = (0..w * h).flat_map(|_| texel).collect();
            writer.write_image_data(&data).expect("data");
        }
        buf
    }

    #[test]
    fn a_picture_shrinks_to_the_longest_side() {
        let png = solid_png(8, 4, [10, 20, 30, 255]);
        let picture = shrink("a.png", &png, 4).expect("decodes");
        assert_eq!((picture.source_width, picture.source_height), (8, 4));
        assert_eq!((picture.width, picture.height), (4, 2));
        assert_eq!(picture.rgba.len(), 4 * 2 * 4);
        assert_eq!(picture.rgba.first(), Some(&10));
        // A picture that already fits is kept whole.
        let picture = shrink("a.png", &png, 64).expect("decodes");
        assert_eq!((picture.width, picture.height), (8, 4));
        // The format is the file's own, not its extension.
        assert!(picture.format.contains("PNG"), "{}", picture.format);
    }

    #[test]
    fn an_empty_alpha_is_drawn_opaque_and_a_real_one_is_kept() {
        // All-transparent texels: empty alpha, shown without it.
        let png = solid_png(4, 4, [200, 10, 10, 0]);
        let picture = shrink("a.png", &png, 64).expect("decodes");
        assert!(picture.alpha_empty());
        let opaque = opaque_rgba(&picture.rgba);
        assert!(opaque.as_chunks::<4>().0.iter().all(|t| t[3] == 255));
        assert_eq!(opaque.first(), Some(&200), "the colour is kept");
        // Opaque or half-visible art is not empty.
        let solid = shrink("b.png", &solid_png(4, 4, [1, 2, 3, 255]), 64).expect("decodes");
        assert!(!solid.alpha_empty());
        let half = shrink("c.png", &solid_png(4, 4, [1, 2, 3, 128]), 64).expect("decodes");
        assert!(!half.alpha_empty());
    }

    #[test]
    fn garbage_does_not_decode() {
        assert!(shrink("x.tga", b"not a picture", 64).is_err());
        assert!(shrink("empty.tga", &[], 64).is_err());
    }

    #[test]
    fn a_decoder_without_an_install_answers_absent_instead_of_waiting() {
        let mut decoder = Decoder::new(None, None);
        decoder.request("texture/x.tga", "texture/x.tga", 64);
        assert!(decoder.is_requested("texture/x.tga"));
        assert!(decoder.failed("texture/x.tga"));
        assert!(decoder.texture("texture/x.tga").is_none());
        // A screen with no install lists nothing at once.
        decoder.request_screen(0);
        let answers = decoder.take_screens();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers.first().map(|(index, _)| *index), Some(0));
        assert!(answers
            .first()
            .is_some_and(|(_, screen)| screen.textures.is_empty()));
    }
}
