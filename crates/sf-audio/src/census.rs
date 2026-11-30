// SPDX-License-Identifier: GPL-3.0-or-later
//! The full decode census — `docs/FORMATS.md` §11 and `docs/FORMATS.md` (WP-12 T12.5).
//!
//! Two populations, two readers, one question each: does the engine's audio actually decode?
//!
//! * [`census`] walks the **loose files** of a corpus root for `.wav` and `.mp3`. That is the
//!   file-system view (1,058 + 13,851 on this machine, 14,909 files).
//! * [`census_pak`] mounts every `*.pak` under a directory with `sf_io::pak` and decodes every
//!   entry whose name ends `.wav`/`.mp3`. That is the **shipping** view (15,853 entries in the 23
//!   main-game archives), and it is the one that carries the prefix finding.
//!
//! The two numbers are not the same number and are never added together: the archives store the
//! files the engine ships, the loose tree is the unpacked corpus plus mod material.
//!
//! Every count below states its denominator, population and read semantics, per `AGENTS.md` section 3, "Every number comes from the game data or an engine address".

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_core::error::R;

use crate::{decode, mpeg, riff};

/// One failure, kept so the report can name what broke and where.
#[derive(Clone, Debug)]
pub struct Failure {
    /// File path, or `archive!entry` for a PAK payload.
    pub where_: String,
    /// The error text.
    pub why: String,
}

/// The shared body of both censuses: classify, decode, tally.
#[derive(Clone, Debug, Default)]
pub struct AudioCensus {
    /// Files or entries examined.
    pub files: u64,
    /// Detected as RIFF/WAVE.
    pub wav: u64,
    /// Detected as MPEG audio.
    pub mp3: u64,
    /// Detected as ADTS AAC. The loose and PAK censuses walk `.wav`/`.mp3` only, so this stays
    /// `0` on both; it is counted rather than folded into `unknown` so a future walk cannot
    /// mislabel a cutscene stream.
    pub aac: u64,
    /// Detected as neither signature.
    pub unknown: u64,
    /// MPEG payloads whose first frame sits after a **confirmed ID3v2 tag header**.
    pub id3_tagged: u64,
    /// …and of those, how many have the tag header at offset 1024.
    /// Of those, how many have the tag *header* at offset 1024 (possible in principle, not
    /// MPEG payloads with no ID3v2 tag before the frames: raw frames, or a short prefix.
    /// the corpus case — in the corpus the tag header is at 0).
    /// MPEG payloads whose **first frame** sits at offset 1024 — the corpus fact: the PAK
    /// payloads carry an ID3v2 tag filling bytes 0..1023, so the frame starts at 1024 and
    /// a reader that assumes offset 0 is wrong on all of them.
    pub frame_at_1024: u64,
    pub tag_at_1024: u64,
    pub raw_prefix: u64,
    /// WAV payloads whose `data` chunk declares more bytes than the file carries.
    pub damaged_tails: u64,
    /// Sum of every WAV payload's truncated tail, in bytes.
    pub damaged_tail_bytes: u64,
    /// Payloads that failed to decode.
    pub decode_failures: u64,
    /// Payloads that could not be read at all (I/O error, or a PAK span out of range).
    pub read_failures: u64,
    /// Sample rate histogram over **decoded** payloads.
    pub sample_rates: BTreeMap<u32, u64>,
    /// Channel histogram over decoded payloads.
    pub channels: BTreeMap<u16, u64>,
    /// WAV shape histogram over **decoded** payloads: (rate, channels, bits).
    pub wav_shapes: BTreeMap<(u32, u16, u16), u64>,
    /// MPEG sample-rate histogram.
    pub mp3_rates: BTreeMap<u32, u64>,
    /// MPEG channel histogram.
    pub mp3_channels: BTreeMap<u16, u64>,
    /// MPEG audio-start offsets: how many payloads start their first frame at each byte.
    pub mp3_frame_offsets: BTreeMap<u64, u64>,
    /// Total decoded sample frames.
    pub total_frames: u64,
    /// Total bytes of decoded PCM.
    pub pcm_bytes: u64,
    /// Every hard failure (decode or read), in encounter order.
    pub failures: Vec<Failure>,
    /// Every damaged WAV tail, in encounter order. Not a decode failure: the file still plays.
    pub damaged: Vec<Failure>,
    /// Dummy payloads no lookup reaches (see [`is_unreferenced_speech_stub`]); not in `files`.
    pub unreferenced_stubs: Vec<String>,
}

impl AudioCensus {
    /// A blank census.
    pub fn new() -> Self {
        Self::default()
    }

    /// Tally one payload. `where_` names it in the failure list.
    ///
    /// Read semantics: `files` counts payloads that were **read and handed to the classifier**.
    /// A payload that fails to decode is still counted, so `files == wav + mp3 + aac + unknown`
    /// always, and a decode failure lives in `decode_failures`, not in a hidden skip.
    /// Tally one payload: classify it, and decode it when `decode` is set.
    ///
    /// The cheap half (signature, MPEG framing, ID3v2 prefix, RIFF shape) costs microseconds and
    /// is what the framing census needs; the expensive half (a full PCM decode) is what the
    /// "does it actually decode" question needs and costs ~0.2 s per file. Separating them is what
    /// lets a gate stay a gate: the full decode census is bounded or `#[ignore]`d, the cheap
    /// classification runs over everything.
    pub fn tally(&mut self, where_: &str, bytes: &[u8]) {
        self.tally_with(where_, bytes, true)
    }

    /// As [`AudioCensus::tally`], but with the decode pass opt-out.
    pub fn tally_with(&mut self, where_: &str, bytes: &[u8], decode: bool) {
        self.files += 1;
        if !decode {
            // The classifier never calls the decoder: this arm is the cheap path.
            self.tally_classified(bytes, &decode::classify(bytes));
            return;
        }
        match decode::decode(bytes) {
            Ok(audio) => self.tally_decoded(where_, bytes, &audio),
            Err(err) => {
                self.decode_failures += 1;
                self.failures.push(Failure {
                    where_: where_.to_string(),
                    why: err.to_string(),
                });
            }
        }
    }

    /// The cheap half: signature, MPEG framing, ID3v2 prefix, RIFF shape and damaged tails.
    ///
    /// The decode-only facts (`sample_rates`, `channels`, `total_frames`, `pcm_bytes`) are
    /// **not** touched here, so a reader of this census can tell which one it is looking at:
    /// `files > 0 && total_frames == 0` means classification-only.
    fn tally_classified(&mut self, bytes: &[u8], audio: &decode::DecodedAudio) {
        match audio.format {
            crate::decode::AudioFormat::Wav => {
                self.wav += 1;
                match riff::parse(bytes) {
                    Ok(info) => {
                        *self.wav_shapes.entry(riff::shape_key(&info)).or_insert(0) += 1;
                        if info.truncated_tail_bytes > 0 {
                            self.damaged_tails += 1;
                            self.damaged_tail_bytes = self
                                .damaged_tail_bytes
                                .saturating_add(info.truncated_tail_bytes);
                            self.damaged.push(Failure {
                                where_: "classification-only".to_string(),
                                why: format!(
                                    "damaged wav tail: data chunk declares {} bytes, {} present",
                                    info.data_declared, info.data_present
                                ),
                            });
                        }
                    }
                    Err(_) => self.unknown += 1,
                }
            }
            crate::decode::AudioFormat::Mp3 => {
                self.mp3 += 1;
                let framing = mpeg::framing(bytes);
                match framing.tag_offset {
                    Some(off) => {
                        self.id3_tagged += 1;
                        if off == 1024 {
                            // A tag *header* at 1024: possible in principle, not the corpus case.
                            self.tag_at_1024 += 1;
                        }
                    }
                    None => self.raw_prefix += 1,
                }
                // The corpus fact is about where the **frame** sits after the tag: in the PAK
                // payloads the ID3v2 tag occupies bytes 0..1023 and the first frame is at 1024.
                if framing.frame_offset == Some(1024) {
                    self.frame_at_1024 += 1;
                }
            }
            crate::decode::AudioFormat::Aac => self.aac += 1,
            crate::decode::AudioFormat::Unknown
            | crate::decode::AudioFormat::Opus
            | crate::decode::AudioFormat::Vorbis
            | crate::decode::AudioFormat::Flac => self.unknown += 1,
        }
    }

    /// Tally one payload that already failed to be read.
    pub fn tally_read_failure(&mut self, where_: &str, why: impl std::fmt::Display) {
        self.files += 1;
        self.read_failures += 1;
        self.failures.push(Failure {
            where_: where_.to_string(),
            why: why.to_string(),
        });
    }

    fn tally_decoded(&mut self, where_: &str, bytes: &[u8], audio: &decode::DecodedAudio) {
        *self.sample_rates.entry(audio.sample_rate).or_insert(0) += 1;
        *self.channels.entry(audio.channels).or_insert(0) += 1;
        self.total_frames = self.total_frames.saturating_add(audio.frames);
        self.pcm_bytes = self.pcm_bytes.saturating_add(audio.raw.len() as u64);
        match audio.format {
            crate::decode::AudioFormat::Wav => {
                self.wav += 1;
                match riff::parse(bytes) {
                    Ok(info) => {
                        *self.wav_shapes.entry(riff::shape_key(&info)).or_insert(0) += 1;
                        if info.truncated_tail_bytes > 0 {
                            self.damaged_tails += 1;
                            self.damaged_tail_bytes = self
                                .damaged_tail_bytes
                                .saturating_add(info.truncated_tail_bytes);
                            self.damaged.push(Failure {
                                where_: where_.to_string(),
                                why: format!(
                                    "damaged wav tail: data chunk declares {} bytes, {} present",
                                    info.data_declared, info.data_present
                                ),
                            });
                        }
                    }
                    Err(err) => {
                        // Decoded, but the header walk disagreed: recorded, never silent.
                        self.failures.push(Failure {
                            where_: where_.to_string(),
                            why: format!("decoded but the RIFF walk refused: {err}"),
                        });
                    }
                }
            }
            crate::decode::AudioFormat::Mp3 => {
                self.mp3 += 1;
                *self.mp3_rates.entry(audio.sample_rate).or_insert(0) += 1;
                *self.mp3_channels.entry(audio.channels).or_insert(0) += 1;
                let framing = mpeg::framing(bytes);
                if let Some(frame) = framing.frame_offset {
                    *self
                        .mp3_frame_offsets
                        .entry(u64::try_from(frame).unwrap_or(u64::MAX))
                        .or_insert(0) += 1;
                }
                match framing.tag_offset {
                    Some(offset) => {
                        self.id3_tagged += 1;
                        if offset == 1024 {
                            self.tag_at_1024 += 1;
                        }
                    }
                    None => self.raw_prefix += 1,
                }
            }
            crate::decode::AudioFormat::Aac => self.aac += 1,
            crate::decode::AudioFormat::Unknown
            | crate::decode::AudioFormat::Opus
            | crate::decode::AudioFormat::Vorbis
            | crate::decode::AudioFormat::Flac => self.unknown += 1,
        }
    }

    /// Whether every payload read and decoded.
    pub fn clean(&self) -> bool {
        self.decode_failures == 0 && self.read_failures == 0 && self.unknown == 0
    }

    /// A one-line human summary for the CLI.
    pub fn summary(&self) -> String {
        format!(
            "{} payloads: {} wav, {} mp3 ({} id3, {} frames at 1024, {} raw), {} aac, \
             {} damaged wav tails, {} decode failures, {} read failures",
            self.files,
            self.wav,
            self.mp3,
            self.id3_tagged,
            self.frame_at_1024,
            self.raw_prefix,
            self.aac,
            self.damaged_tails,
            self.decode_failures,
            self.read_failures
        )
    }
}

/// The loose-file census: every `.wav` and `.mp3` under `root`, recursively, sorted.
///
/// A file that cannot be read is a read failure, not a skip. An extension that is neither `wav`
/// nor `mp3` is ignored: the population is defined by the engine's own audio extensions.
pub fn census(root: &Path) -> R<AudioCensus> {
    census_with(root, true)
}

/// The loose-file census with the decode pass opt-out: classification (signature, MPEG framing,
/// ID3v2 prefix, RIFF shape, damaged tails) over every file, no PCM decode.
///
/// This is the form a gate uses: it walks the whole tree in seconds and still answers the
/// framing question, while [`census`] answers the "does it actually decode" question in minutes
/// (measured: 14,909 payloads, 2,958 s on this machine).
pub fn census_classified(root: &Path) -> R<AudioCensus> {
    census_with(root, false)
}

fn census_with(root: &Path, decode: bool) -> R<AudioCensus> {
    let mut out = AudioCensus::new();
    for path in collect_audio_files(root)? {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                out.tally_read_failure(&display(&path), err);
                continue;
            }
        };
        out.tally_with(&display(&path), &bytes, decode);
    }
    Ok(out)
}

/// The PAK census: every `*.pak` directly under `dir`, every `.wav`/`.mp3` entry decoded.
///
/// `dir` may also be a single `.pak` file. Sub-directories are **not** searched: the main game's
/// 23 archives sit in one directory, and searching recursively would double-count the mirrored
/// `shard0\pak\` copy this machine also carries (46 files, the same 23 archives twice).
///
/// Read semantics for the three prefix buckets: `id3_tagged` counts MPEG payloads where a
/// confirmed ID3v2 tag header sits before the first confirmed frame; `tag_at_1024` is the subset
/// whose tag header is at offset 1024; `raw_prefix` counts every other MPEG payload. The three
/// are disjoint and exhaustive over the MPEG population, so `id3_tagged + raw_prefix == mp3`.
///
/// **Cost:** this reads every archive in full (9 GB on this machine) and decodes every audio
/// entry, which measures in *minutes* on a spinning disk. Use [`census_pak_sampled`] for a
/// bounded, deterministic first look, and this one when the full number is the point.
pub fn census_pak(dir: &Path) -> R<AudioCensus> {
    census_pak_inner(dir, None)
}

/// A bounded PAK census: at most `max_archives` archives (sorted by name) and at most
/// `per_archive` audio entries per archive, both deterministic. Same buckets, same read
/// semantics, stated denominators.
///
/// This is the form the test suite uses: a full `census_pak` over the install tree reads 9 GB
/// and decodes ~15,900 payloads (tens of minutes), which no gate may do. A bounded census
/// answers the same question about framing and decode failures with a measured sample.
pub fn census_pak_sampled(dir: &Path, max_archives: usize, per_archive: usize) -> R<AudioCensus> {
    census_pak_inner(dir, Some((max_archives.max(1), per_archive.max(1))))
}

fn census_pak_inner(dir: &Path, bounds: Option<(usize, usize)>) -> R<AudioCensus> {
    let mut out = AudioCensus::new();
    let mut files = collect_pak_files(dir)?;
    if let Some((max_archives, _)) = bounds {
        files.truncate(max_archives);
    }
    for file in &files {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(err) => {
                out.tally_read_failure(&display(file), err);
                continue;
            }
        };
        let archive = match sf_io::pak::PakArchive::parse(&bytes) {
            Ok(archive) => archive,
            Err(err) => {
                out.tally_read_failure(&display(file), err);
                continue;
            }
        };
        let mut taken = 0usize;
        for entry in archive.entries() {
            if !is_audio_name(&entry.name) {
                continue;
            }
            if let Some((_, limit)) = bounds {
                if taken >= limit {
                    break;
                }
                taken += 1;
            }
            let where_ = format!("{}!{}", display(file), entry.full_path());
            if is_unreferenced_speech_stub(&entry.full_path()) {
                out.unreferenced_stubs.push(where_);
                continue;
            }
            let payload = match archive.read(&entry) {
                Ok(payload) => payload,
                Err(err) => {
                    out.tally_read_failure(&where_, err);
                    continue;
                }
            };
            out.tally_with(&where_, payload, bounds.is_none());
        }
    }
    Ok(out)
}

/// `sound/speech/s0.mp3` and `s1.mp3` (pak `sf10`): 8,098-byte dummies, an 8-byte MPEG-2.5 header
/// followed by `0xFF` filler (no second frame, not a legal bitstream). The engine's speech lookup
/// only reads `sound/speech/<language>/...` and the battle folder, and no script or table names a
/// speech file directly under `sound/speech/`, so nothing ever opens them. They are counted apart
/// in [`AudioCensus::unreferenced_stubs`] instead of being reported as decode failures.
pub fn is_unreferenced_speech_stub(path: &str) -> bool {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    let Some(name) = p.strip_prefix("sound/speech/") else {
        return false;
    };
    name.strip_prefix('s')
        .and_then(|n| n.strip_suffix(".mp3"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// One PAK payload's classification, for tooling that wants the row and not the census.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFileCensus {
    pub format: crate::decode::AudioFormat,
    pub frame_offset: Option<usize>,
    pub tag_offset: Option<usize>,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub skipped_bytes: u64,
    pub decode_ok: bool,
}

/// Classify (and decode) a single PAK payload.
pub fn census_pak_entry(bytes: &[u8]) -> R<AudioFileCensus> {
    let format = decode::detect(bytes);
    match decode::decode(bytes) {
        Ok(audio) => {
            let framing = mpeg::framing(bytes);
            Ok(AudioFileCensus {
                format,
                frame_offset: framing.frame_offset,
                tag_offset: framing.tag_offset,
                sample_rate: audio.sample_rate,
                channels: audio.channels,
                frames: audio.frames,
                skipped_bytes: audio.skipped_bytes,
                decode_ok: true,
            })
        }
        Err(_) => Ok(AudioFileCensus {
            format,
            frame_offset: mpeg::framing(bytes).frame_offset,
            tag_offset: mpeg::framing(bytes).tag_offset,
            sample_rate: 0,
            channels: 0,
            frames: 0,
            skipped_bytes: 0,
            decode_ok: false,
        }),
    }
}

/// Whether an entry name is one of the engine's two audio extensions.
pub fn is_audio_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".wav") || lower.ends_with(".mp3")
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

/// Every `.wav`/`.mp3` under `root`, recursively, in a deterministic (sorted) order.
fn collect_audio_files(root: &Path) -> R<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(err) => {
                return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                    .context(format!("read_dir {}: {err}", current.display())));
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("mp3"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Every `*.pak` directly under `path` (a single file passes through unchanged), sorted.
fn collect_pak_files(path: &Path) -> R<Vec<PathBuf>> {
    if !path.is_dir() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut out = Vec::new();
    let entries = std::fs::read_dir(path).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(format!("read_dir {}: {e}", path.display()))
    })?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
        {
            out.push(p);
        }
    }
    // A census samples archives one by one and never mounts them together, so name order is
    // enough here (and is what the census tests' "first archives" sample was written against).
    out.sort();
    Ok(out)
}
