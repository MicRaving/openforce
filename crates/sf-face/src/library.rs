// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime access to the converted face data (FACE-01-08): tracks and rigs from
//! `<gamedata>/faces/`, with the fallbacks the game needs so missing data never breaks it:
//! a track that is absent (or stale) is analysed from the clip on the spot (about 10 ms per
//! second of speech), a rig that is absent means "no face animation" for that mesh. One log line
//! per kind is the caller's business ([`FaceLibrary::misses`]).

use crate::convert::{lip_relative, rig_relative, speech_bank};
use crate::dsp::Mono;
use crate::lipsync::{analyse, ANALYZER_VERSION};
use crate::rig::FaceRig;
use crate::track::{fnv1a64, LipTrack};
use sf_assets::gamedata::{GamedataDir, Sources};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The sources of the face data of `gamedata`: the session's asset layers, the loose
/// `faces/` folder and the installer's `faces.ofpak` (the setup's "Pack data folders" removes
/// the loose folder once the pack verified, so a plain file read finds nothing - the owner's
/// 11-24 "no facial animation"). Cached: opening a pack reads its index (11,000 files for the
/// faces), so the sources are rebuilt only when the folder or the layers change.
pub fn face_sources(gamedata: &Path) -> Sources {
    type Slot = Option<(PathBuf, u64, Sources)>;
    static CACHE: Mutex<Slot> = Mutex::new(None);
    let generation = sf_assets::gamedata::layers_generation();
    let Ok(mut slot) = CACHE.lock() else {
        return Sources::for_dir(&GamedataDir::at(gamedata));
    };
    if let Some((dir, built, sources)) = slot.as_ref() {
        if dir == gamedata && *built == generation {
            return sources.clone();
        }
    }
    let sources = Sources::for_dir(&GamedataDir::at(gamedata));
    *slot = Some((gamedata.to_path_buf(), generation, sources.clone()));
    sources
}

/// The bytes of `faces/<relative>` in the game folder's sources.
pub fn read_face_file(sources: &Sources, relative: &str) -> Option<Vec<u8>> {
    sources.read(&format!("faces/{relative}"))
}

/// How a track was obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackSource {
    /// Read from the converted folder.
    Converted,
    /// Analysed now from the clip (no converted track, or one made from other bytes).
    Analysed,
}

/// Counts of fallbacks, for one log line per kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Misses {
    pub tracks_analysed: usize,
    pub rigs_missing: usize,
}

/// The face data of one game folder.
pub struct FaceLibrary {
    faces: Option<Sources>,
    rigs: HashMap<String, Option<Arc<FaceRig>>>,
    misses: Misses,
}

impl FaceLibrary {
    /// Open the face data of the game folder `gamedata` (`faces/` loose, in `faces.ofpak` or in
    /// a layer; `None` = no converted data at all; everything falls back).
    pub fn open(gamedata: Option<PathBuf>) -> Self {
        Self {
            faces: gamedata.map(|g| face_sources(&g)).filter(|s| !s.is_empty()),
            rigs: HashMap::new(),
            misses: Misses::default(),
        }
    }

    pub fn misses(&self) -> Misses {
        self.misses
    }

    /// The track of a clip, given its virtual path and bytes. `None` only when the clip
    /// cannot be decoded.
    ///
    /// A converted clip - the `.opus` twin of an MP3 (`sf_audio::cues::opus_twin`) - is keyed by
    /// its bank and tag, not by a hash of the bytes handed in: its track was analysed from the
    /// MP3 the twin was made from, so the track's own `source_hash` names bytes this call does not
    /// have. A clip the install still serves as an MP3 keeps the hash check (a changed clip is
    /// analysed anew, and the conversion rewrites the track anyway).
    pub fn track(&mut self, virtual_path: &str, clip: &[u8]) -> Option<(LipTrack, TrackSource)> {
        let hash = fnv1a64(clip);
        let converted = virtual_path.to_ascii_lowercase().ends_with(".opus");
        if let (Some(faces), Some((bank, tag))) = (&self.faces, speech_bank(virtual_path)) {
            if let Some(track) = read_face_file(faces, &lip_relative(bank, &tag))
                .and_then(|b| LipTrack::decode(&b).ok())
                .filter(|t| {
                    t.analyzer_version == ANALYZER_VERSION && (converted || t.source_hash == hash)
                })
            {
                return Some((track, TrackSource::Converted));
            }
        }
        let decoded = sf_audio::decode::decode(clip).ok()?;
        self.misses.tracks_analysed += 1;
        Some((
            analyse(&Mono::from_decoded(&decoded), hash).track,
            TrackSource::Analysed,
        ))
    }

    /// The rig of a mesh stem, cached; `None` when the mesh has no converted rig.
    pub fn rig(&mut self, stem: &str) -> Option<Arc<FaceRig>> {
        if let Some(r) = self.rigs.get(stem) {
            return r.clone();
        }
        let rig = self.faces.as_ref().and_then(|f| {
            let bytes = read_face_file(f, &rig_relative(stem))?;
            let text = String::from_utf8(bytes).ok()?;
            FaceRig::from_json(&text).ok().map(Arc::new)
        });
        if rig.is_none() {
            self.misses.rigs_missing += 1;
        }
        self.rigs.insert(stem.to_string(), rig.clone());
        rig
    }
}
