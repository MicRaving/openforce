// SPDX-License-Identifier: GPL-3.0-or-later
//! The heavy tile art: a packed sound's **waveform strip** and a movie's **first frame**
//! (EDT-10).
//!
//! A picture decodes in a few milliseconds with the import manager's decoder, but an MP3 has to
//! be decoded and a movie has to be read out of its archive and run through the video decoder.
//! Both therefore happen on [`Decoder`]'s own thread, one request at a time, and the hub draws the
//! kind's glyph until the answer is there (`super::AssetsState::tile_art`).
//!
//! # The rules this module keeps
//!
//! * **The crates that already exist.** A waveform is `sf_audio::decode`'s decoded samples; a
//!   first frame is `sf_render::video::decode_stream` handed the bytes of the entry the media
//!   library found, stopped after the first picture. No second decoder, no ffmpeg.
//! * **Bounded.** A sound over [`MAX_SOUND_BYTES`] is not decoded (its tile keeps the play glyph
//!   and its duration is unknown), a movie stream over [`MAX_MOVIE_BYTES`] is not read, the first
//!   frame is shrunk to [`TILE_SIDE`] and the strip is [`COLUMNS`] columns. One decode runs at a
//!   time; a request is only made for a tile that is on screen.
//! * **Cached.** The hub keeps each answer by file key until the catalogue is read again, so a
//!   tile is decoded once, not once per frame.
//! * **A failure is remembered.** A sound or movie that does not decode is not asked again (the
//!   hub keeps it in `art_failed`), one broken file cannot cost a decode per frame.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::media::library::Origin;

/// How many columns a waveform strip draws.
pub const COLUMNS: usize = 56;
/// The longest sound the strip decodes, in bytes.
pub const MAX_SOUND_BYTES: usize = 8 * 1024 * 1024;
/// The longest movie stream the first frame reads, in bytes.
pub const MAX_MOVIE_BYTES: usize = 96 * 1024 * 1024;
/// The first frame's longer side, pixels.
pub const TILE_SIDE: usize = 96;

/// A sound's waveform: one peak per column, the length and the decoded form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waveform {
    /// One column per bucket: the peak's absolute amplitude, 0..=255.
    pub peaks: Vec<u8>,
    /// The sound's length in seconds (0 when the header states none).
    pub seconds: u32,
    /// `wav, 2 ch, 44100 Hz`.
    pub label: String,
}

/// A movie's first picture, shrunk for a tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// What a raw `.bik` container's header says (edkit26): the tile's facts, read without decoding
/// anything (Bink is transcoded, not decoded in-tree — `docs/DECISIONS.md` D7/D21a).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BikFacts {
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    /// `n/d` fps as the header declares it.
    pub fps: String,
    /// Whole seconds, the header's frames / fps.
    pub seconds: u64,
    pub audio: bool,
}

/// What the thread decoded for one tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Art {
    Waveform(Waveform),
    Movie(FirstFrame),
    /// A raw `.bik`'s container facts: there is no picture to show until the setup's video step
    /// converts the file, but the header's own numbers already say what the movie is.
    Bik(BikFacts),
}

/// One decode request.
#[derive(Clone, Debug)]
pub enum Job {
    /// Decode `bytes` (already read from the pack or the mod) into a strip.
    Sound {
        key: String,
        name: String,
        bytes: Vec<u8>,
    },
    /// Read the movie's stream from its origin and decode the first picture.
    Movie {
        key: String,
        origin: Origin,
        stem: String,
    },
    /// Read a raw `.bik` entry and parse its container header (edkit26).
    Bik { key: String, bytes: Vec<u8> },
}

/// One decoded answer.
#[derive(Clone, Debug)]
pub struct Done {
    pub key: String,
    /// `None` when the file does not decode; the hub remembers it as such.
    pub art: Option<Art>,
}

/// The strip of a sound: decode with `sf_audio`, bucket the samples into [`COLUMNS`] peaks.
pub fn waveform(name: &str, bytes: &[u8]) -> Option<Waveform> {
    if bytes.len() > MAX_SOUND_BYTES {
        return None;
    }
    let decoded = sf_audio::decode::decode(bytes).ok()?;
    if decoded.frames == 0 || decoded.sample_rate == 0 || decoded.channels == 0 {
        return None;
    }
    let channels = usize::from(decoded.channels);
    let frames = usize::try_from(decoded.frames).ok()?;
    let interleaved = decoded.raw.as_chunks::<2>().0;
    let mut peaks = vec![0u8; COLUMNS];
    for (column, peak) in peaks.iter_mut().enumerate() {
        let from = column.saturating_mul(frames) / COLUMNS;
        let to = ((column + 1).saturating_mul(frames) / COLUMNS).max(from + 1);
        let mut loudest = 0i32;
        for frame in from..to.min(frames) {
            for channel in 0..channels {
                let at = frame.saturating_mul(channels).saturating_add(channel);
                if let Some(sample) = interleaved.get(at) {
                    loudest = loudest.max(i32::from(i16::from_le_bytes(*sample)).abs());
                }
            }
        }
        // The absolute peak of an i16 is at most 32768; one byte keeps the strip's shape.
        *peak = (loudest / 256).min(255) as u8;
    }
    let seconds = decoded
        .duration_us()
        .map_or(0, |us| u32::try_from(us / 1_000_000).unwrap_or(u32::MAX));
    let label = format!(
        "{}, {} ch, {} Hz",
        decoded.format.label(),
        decoded.channels,
        decoded.sample_rate
    );
    let _ = name;
    Some(Waveform {
        peaks,
        seconds,
        label,
    })
}

/// The movie's first picture, shrunk to [`TILE_SIDE`]: the stream is decoded until the first
/// picture and the decoder is then stopped by the error the visitor returns.
pub fn first_frame(stream: &[u8]) -> Option<FirstFrame> {
    if stream.len() > MAX_MOVIE_BYTES {
        return None;
    }
    let mut picture = None;
    let _ = sf_render::video::decode_stream(stream, |frame| {
        picture = Some(frame);
        Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Internal).context("first frame"))
    });
    let frame = picture?;
    let rgba8 = frame.picture.to_rgba();
    let (width, height) = (rgba8.width as usize, rgba8.height as usize);
    if width == 0
        || height == 0
        || rgba8.rgba8.len() < width.saturating_mul(height).saturating_mul(4)
    {
        return None;
    }
    let scale = TILE_SIDE as f32 / width.max(height) as f32;
    let (out_w, out_h) = if scale < 1.0 {
        (
            ((width as f32 * scale) as usize).max(1),
            ((height as f32 * scale) as usize).max(1),
        )
    } else {
        (width, height)
    };
    let mut out = Vec::with_capacity(out_w.saturating_mul(out_h).saturating_mul(4));
    for y in 0..out_h {
        let sy = (y * height / out_h).min(height - 1);
        for x in 0..out_w {
            let sx = (x * width / out_w).min(width - 1);
            let at = (sy * width + sx) * 4;
            match rgba8.rgba8.get(at..at + 4) {
                Some(texel) => out.extend_from_slice(texel),
                None => out.extend_from_slice(&[0, 0, 0, 255]),
            }
        }
    }
    Some(FirstFrame {
        width: out_w,
        height: out_h,
        rgba: out,
    })
}

/// The movie's video bytes and length, read from the same origin the player reads.
pub fn movie_stream(origin: &Origin, stem: &str) -> Option<Vec<u8>> {
    for extension in ["av1", "h264"] {
        if let Some(bytes) = origin.read(stem, extension) {
            if bytes.len() <= MAX_MOVIE_BYTES {
                return Some(bytes);
            }
        }
    }
    None
}

/// A raw `.bik`'s header facts (edkit26): the container is parsed, nothing is decoded — Bink is
/// transcoded by the setup's video step, never decoded in-tree (`docs/DECISIONS.md` D7/D21a).
pub fn bik_facts(bytes: &[u8]) -> Option<BikFacts> {
    if bytes.len() > MAX_MOVIE_BYTES {
        return None;
    }
    let bik = sf_io::bik::Bik::parse(bytes).ok()?;
    let fps = format!("{}/{}", bik.fps_numerator(), bik.fps_denominator().max(1));
    let seconds = (bik.frame_count() as f64 * f64::from(bik.fps_denominator().max(1))
        / f64::from(bik.fps_numerator().max(1)))
    .round() as u64;
    Some(BikFacts {
        width: bik.width(),
        height: bik.height(),
        frames: bik.frame_count(),
        fps,
        seconds,
        audio: !bik.audio_tracks().is_empty(),
    })
}

/// The decoding thread: one request at a time, its answers picked up by the frame.
pub struct Decoder {
    tx: Sender<Job>,
    rx: Receiver<Done>,
}

impl Decoder {
    /// Start the thread. `None` when the platform refuses one: the hub then leaves the tiles'
    /// glyphs and never blocks the window on a decode.
    pub fn spawn() -> Option<Decoder> {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (answers, rx) = mpsc::channel::<Done>();
        let spawned = std::thread::Builder::new()
            .name("assets-art".to_string())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let done = match job {
                        Job::Sound { key, name, bytes } => Done {
                            key,
                            art: waveform(&name, &bytes).map(Art::Waveform),
                        },
                        Job::Movie { key, origin, stem } => Done {
                            key,
                            art: movie_stream(&origin, &stem)
                                .and_then(|stream| first_frame(&stream))
                                .map(Art::Movie),
                        },
                        Job::Bik { key, bytes } => Done {
                            key,
                            art: bik_facts(&bytes).map(Art::Bik),
                        },
                    };
                    if answers.send(done).is_err() {
                        break;
                    }
                }
            });
        spawned.ok().map(|_| Decoder { tx, rx })
    }

    /// Ask for one decode. `false` when the thread is gone.
    pub fn send(&self, job: Job) -> bool {
        self.tx.send(job).is_ok()
    }

    /// Every answer ready now, without waiting.
    pub fn poll(&self) -> Vec<Done> {
        let mut out = Vec::new();
        while let Ok(done) = self.rx.try_recv() {
            out.push(done);
        }
        out
    }
}

/// The path a movie asset's origin names (the pack or the `videos/` folder).
pub fn movie_origin(file: &std::path::Path) -> Option<Origin> {
    if file.as_os_str().is_empty() {
        return None;
    }
    let extension = file
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("ofpak" | "pak") => Some(Origin::Pack(PathBuf::from(file))),
        _ if file.is_dir() => Some(Origin::Dir(PathBuf::from(file))),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_waveform_is_one_peak_per_column_and_the_sounds_length() {
        // A 1 s stereo 8000 Hz square wave: every column is loud.
        let frames = 8000u32;
        let mut bytes = Vec::new();
        let data_len = frames * 2 * 2;
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&(8000u32 * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let sample: i16 = if (i / 20) % 2 == 0 { 20_000 } else { -20_000 };
            bytes.extend_from_slice(&sample.to_le_bytes());
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let wave = waveform("sound/test.wav", &bytes).expect("decodes");
        assert_eq!(wave.peaks.len(), COLUMNS);
        assert_eq!(wave.seconds, 1);
        assert!(wave.label.contains("8000 Hz"), "{}", wave.label);
        assert!(wave.peaks.iter().all(|peak| *peak > 50), "{:?}", wave.peaks);
        // A file that is not audio is no waveform, not a panic.
        assert!(waveform("sound/x.wav", b"not audio").is_none());
    }

    #[test]
    fn an_oversized_sound_is_not_decoded() {
        let big = vec![0u8; MAX_SOUND_BYTES + 1];
        assert!(waveform("sound/big.wav", &big).is_none());
    }

    #[test]
    fn a_movie_origin_is_its_pack_or_folder() {
        let pack = std::path::Path::new("D:/install/videos.ofpak");
        assert!(matches!(movie_origin(pack), Some(Origin::Pack(_))));
        let folder = std::env::temp_dir();
        assert!(matches!(movie_origin(&folder), Some(Origin::Dir(_))));
        assert!(movie_origin(std::path::Path::new("D:/nope.intro")).is_none());
    }

    /// A raw `.bik`'s tile facts (edkit26): the container is parsed, nothing is decoded. Bytes
    /// that are not a Bink container are refused, not a panic.
    #[test]
    fn bik_facts_refuse_bytes_that_are_not_bink() {
        assert!(bik_facts(b"not a bink file").is_none());
        assert!(bik_facts(b"").is_none());
        assert!(bik_facts(&[0u8; 64]).is_none());
    }

    /// A packed `videos.ofpak` with a converted pair whose video stream is a genuine H.264
    /// picture, encoded here with openh264 (the decoder's own family). The test follows the hub's
    /// exact path: `movie_origin` -> the origin's `read` -> `first_frame`, so the movie tile's
    /// first-frame route is proven on a real stream without committing one (EDT-10).
    #[test]
    fn a_packed_movie_pair_decodes_its_first_frame() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        let (width, height) = (64usize, 64usize);
        // A bright grey picture (Y = 200, U = V = 128): a frame that decoded to black would pass
        // a mere "a frame came back" check, so the pixels are asserted too.
        let mut planes = vec![128u8; 3 * width * height / 2];
        planes[..width * height].fill(200);
        let yuv = YUVBuffer::from_vec(planes, width, height);
        let mut encoder = Encoder::new().expect("an H.264 encoder");
        let stream = encoder.encode(&yuv).expect("the picture encodes").to_vec();
        assert!(!stream.is_empty(), "the encoder produced a stream");

        let dir = std::env::temp_dir().join(format!("sfedit-art-movie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pack = dir.join("videos.ofpak");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("videos/intro.h264", stream));
        writer.add(sf_pack::EntryInput::new("videos/intro.opus", vec![0u8; 8]));
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();

        let origin = movie_origin(&pack).expect("a pack origin");
        let read = movie_stream(&origin, "intro").expect("the packed stream");
        let frame = first_frame(&read).expect("the first frame");
        assert!(frame.width <= TILE_SIDE && frame.height <= TILE_SIDE);
        assert_eq!(frame.rgba.len(), frame.width * frame.height * 4);
        let mean = frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
            .sum::<u32>()
            / u32::try_from(frame.rgba.len() / 4).unwrap_or(1);
        assert!(mean > 30, "the first frame came back dark: mean {mean}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Writes the committed movie tile fixture of `assettile26_movie.scn`: one 128 x 72 H.264
    /// picture of our own (colour bars over a dark ground), no game data in it. Run by hand when
    /// the fixture should change:
    /// `cargo test -p editor --bin editor write_movie_tile_fixture -- --ignored`.
    #[test]
    #[ignore = "by hand: writes the committed fixture (under a second)"]
    fn write_movie_tile_fixture() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        let (width, height) = (128usize, 72usize);
        // Four vertical bars of distinct chroma and brightness above a dark strip.
        let bars: [(u8, u8, u8); 4] = [
            (180, 90, 200),
            (150, 60, 90),
            (110, 200, 100),
            (200, 128, 128),
        ];
        let bar = |x: usize| bars[(x * 4 / width).min(3)];
        let mut planes = vec![0u8; width * height];
        for y in 0..height {
            for x in 0..width {
                planes[y * width + x] = if y < 56 { bar(x).0 } else { 40 };
            }
        }
        for channel in 0..2 {
            for y in 0..height / 2 {
                for x in 0..width / 2 {
                    let (_, u, v) = bar(x * 2);
                    let colour = if y * 2 < 56 { [u, v][channel] } else { 128 };
                    planes.push(colour);
                }
            }
        }
        let yuv = YUVBuffer::from_vec(planes, width, height);
        let mut encoder = Encoder::new().expect("an H.264 encoder");
        let stream = encoder.encode(&yuv).expect("the picture encodes").to_vec();
        let frame = first_frame(&stream).expect("the stream decodes");
        assert!(frame.width <= TILE_SIDE);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scenarios/fixtures/movie/videos");
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join("tile_fixture.h264"), &stream).expect("written");
    }
    /// The thread decodes a synthetic sound and answers with its key.
    #[test]
    fn the_thread_answers_with_the_key_it_was_given() {
        let Some(decoder) = Decoder::spawn() else {
            println!("skip: no thread on this platform");
            return;
        };
        let mut bytes = Vec::new();
        let data_len = 400u32 * 2;
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend_from_slice(&vec![0u8; data_len as usize]);
        assert!(decoder.send(Job::Sound {
            key: "sound/silence.wav".to_string(),
            name: "sound/silence.wav".to_string(),
            bytes,
        }));
        let mut answers = Vec::new();
        for _ in 0..200 {
            answers = decoder.poll();
            if !answers.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].key, "sound/silence.wav");
        assert!(matches!(answers[0].art, Some(Art::Waveform(_))));
    }
}
