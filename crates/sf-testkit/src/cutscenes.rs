// SPDX-License-Identifier: GPL-3.0-or-later
//! The seven shipped cutscenes, pinned - what a transcoder must reproduce.
//!
//! The numbers are the **container's own** (ledger `WAE-06-I1`, `docs/FORMATS.md` §11): 14
//! shipped paths carry 7 distinct `BIKi` files under `videos\` and `shard0\videos\`, and each
//! states its frame count, picture size and whether it carries an audio track. The length is
//! `frames / fps`, at 25 fps for all seven.
//!
//! This table is the **expectation** side of the transcode acceptance (`docs/DECISIONS.md`
//! D7/D21a: the files must play correctly). A driver's report is checked against it, and a
//! disagreement names the field rather than printing a warning, so "the output is fine" cannot
//! be asserted by looking at a number that was never compared.
//!
//! It lives here, in layer 1, because it is data both the driver's own tests and a front's
//! tests must read without either crate depending on the other: [`Observed`] carries plain
//! numbers, not another crate's types.

use sf_core::error::{Error, ErrorKind, R};

/// One shipped cutscene, as its container states it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cutscene {
    /// File stem: `intro`, `intro2`, ..., `credits`.
    pub name: &'static str,
    /// Frames in the index.
    pub frames: usize,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Whether the header declares an audio track.
    pub audio: bool,
    /// Frames per second (25 in all seven).
    pub fps: u32,
}

impl Cutscene {
    /// The clip length the container states: `frames / fps`.
    pub fn duration_seconds(&self) -> f64 {
        if self.fps == 0 {
            return 0.0;
        }
        self.frames as f64 / f64::from(self.fps)
    }

    /// One line for a report.
    pub fn line(&self) -> String {
        format!(
            "{}: {} frames, {}x{}, {:.2} s, audio {}",
            self.name,
            self.frames,
            self.width,
            self.height,
            self.duration_seconds(),
            if self.audio { "yes" } else { "no" }
        )
    }
}

/// The seven distinct cutscenes, in the order `docs/FORMATS.md` §11 lists them.
///
/// `credits` is the only one with no audio track, and `extro2` the only 640x480 file.
pub const CUTSCENES: [Cutscene; 7] = [
    Cutscene {
        name: "credits",
        frames: 5_974,
        width: 720,
        height: 576,
        audio: false,
        fps: 25,
    },
    Cutscene {
        name: "extro",
        frames: 980,
        width: 720,
        height: 576,
        audio: true,
        fps: 25,
    },
    Cutscene {
        name: "extro2",
        frames: 9_901,
        width: 640,
        height: 480,
        audio: true,
        fps: 25,
    },
    Cutscene {
        name: "extro3",
        frames: 7_633,
        width: 720,
        height: 576,
        audio: true,
        fps: 25,
    },
    Cutscene {
        name: "intro",
        frames: 5_890,
        width: 720,
        height: 576,
        audio: true,
        fps: 25,
    },
    Cutscene {
        name: "intro2",
        frames: 1_566,
        width: 720,
        height: 576,
        audio: true,
        fps: 25,
    },
    Cutscene {
        name: "intro3",
        frames: 1_298,
        width: 720,
        height: 576,
        audio: true,
        fps: 25,
    },
];

/// The pinned row for a stem, if it is one of the seven.
pub fn by_name(name: &str) -> Option<&'static Cutscene> {
    CUTSCENES
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name.trim()))
}

/// Total frames the seven state (33,242).
pub fn total_frames() -> usize {
    CUTSCENES.iter().map(|c| c.frames).sum()
}

/// Total length the seven state, in seconds (1,329.68).
pub fn total_duration_seconds() -> f64 {
    CUTSCENES.iter().map(Cutscene::duration_seconds).sum()
}

/// What a transcode actually produced, in numbers a caller can read off any instrument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observed {
    /// Frames the producing instrument reports, when it reports a count.
    pub frames: Option<usize>,
    /// Picture width.
    pub width: u32,
    /// Picture height.
    pub height: u32,
    /// Whether the produced file carries an audio track.
    pub audio: bool,
    /// Length of the produced picture, in seconds.
    pub duration_seconds: f64,
}

/// Every disagreement between a pinned row and an observation, named by field.
///
/// Empty means the observation reproduces the pin. A raised tolerance cannot be spent on the
/// dimension or audio checks - those are exact.
pub fn disagreements(
    expected: &Cutscene,
    observed: &Observed,
    tolerance_seconds: f64,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(frames) = observed.frames {
        if frames != expected.frames {
            out.push(format!(
                "frames: {} states {}, produced {}",
                expected.name, expected.frames, frames
            ));
        }
    }
    if observed.width != expected.width || observed.height != expected.height {
        out.push(format!(
            "dimensions: {} states {}x{}, produced {}x{}",
            expected.name, expected.width, expected.height, observed.width, observed.height
        ));
    }
    if observed.audio != expected.audio {
        out.push(format!(
            "audio: {} states {}, produced {}",
            expected.name,
            if expected.audio {
                "a track"
            } else {
                "no track"
            },
            if observed.audio {
                "a track"
            } else {
                "no track"
            }
        ));
    }
    let want = expected.duration_seconds();
    if !observed.duration_seconds.is_finite() {
        out.push(format!(
            "duration: {} states {want:.3} s, produced a non-finite length",
            expected.name
        ));
    } else if (observed.duration_seconds - want).abs() > tolerance_seconds {
        out.push(format!(
            "duration: {} states {want:.3} s, produced {:.3} s (difference {:.3} s over the \
             {tolerance_seconds:.3} s tolerance)",
            expected.name,
            observed.duration_seconds,
            (observed.duration_seconds - want).abs()
        ));
    }
    out
}

/// [`disagreements`] as a refusal.
pub fn require(expected: &Cutscene, observed: &Observed, tolerance_seconds: f64) -> R<()> {
    let named = disagreements(expected, observed, tolerance_seconds);
    if named.is_empty() {
        return Ok(());
    }
    Err(Error::new(ErrorKind::Schema)
        .context(format!(
            "cutscene '{}' does not match its pinned row ({} disagreement(s))",
            expected.name,
            named.len()
        ))
        .context(named.join("; ")))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const TOLERANCE: f64 = 0.05;

    #[test]
    fn the_table_is_the_documented_population() {
        assert_eq!(CUTSCENES.len(), 7);
        assert_eq!(total_frames(), 33_242);
        assert!((total_duration_seconds() - 1_329.68).abs() < 0.005);
        assert_eq!(CUTSCENES.iter().filter(|c| c.audio).count(), 6);
        assert_eq!(CUTSCENES.iter().filter(|c| !c.audio).count(), 1);
        assert_eq!(
            CUTSCENES
                .iter()
                .filter(|c| c.width == 640 && c.height == 480)
                .count(),
            1
        );
        assert!(CUTSCENES.iter().all(|c| c.fps == 25));
        assert!(CUTSCENES
            .iter()
            .all(|c| c.width % 2 == 0 && c.height % 2 == 0));
    }

    #[test]
    fn every_pinned_row_is_readable_by_name() {
        for expected in &CUTSCENES {
            assert_eq!(by_name(expected.name).map(|c| c.name), Some(expected.name));
            assert_eq!(
                by_name(&expected.name.to_ascii_uppercase()).map(|c| c.name),
                Some(expected.name)
            );
        }
        assert!(by_name("intro4").is_none());
        assert!(by_name("").is_none());
    }

    #[test]
    fn an_agreeing_observation_passes_for_every_row() {
        for expected in &CUTSCENES {
            let observed = Observed {
                frames: Some(expected.frames),
                width: expected.width,
                height: expected.height,
                audio: expected.audio,
                duration_seconds: expected.duration_seconds(),
            };
            assert!(
                disagreements(expected, &observed, TOLERANCE).is_empty(),
                "{}",
                expected.line()
            );
            assert!(require(expected, &observed, TOLERANCE).is_ok());
        }
    }

    #[test]
    fn a_wrong_frame_count_is_refused_by_name() {
        let expected = by_name("intro").unwrap();
        let observed = Observed {
            frames: Some(expected.frames + 1),
            width: expected.width,
            height: expected.height,
            audio: expected.audio,
            duration_seconds: expected.duration_seconds(),
        };
        let named = disagreements(expected, &observed, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("frames:"), "{named:?}");
    }

    #[test]
    fn a_wrong_picture_size_is_refused_by_name() {
        let expected = by_name("extro2").unwrap();
        let (width, height) = (expected.height, expected.width);
        let observed = Observed {
            frames: None,
            width,
            height,
            audio: expected.audio,
            duration_seconds: expected.duration_seconds(),
        };
        let named = disagreements(expected, &observed, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("dimensions:"), "{named:?}");
    }

    #[test]
    fn a_wrong_audio_presence_is_refused_in_both_directions() {
        let silent = by_name("credits").unwrap();
        let noisy = Observed {
            frames: None,
            width: silent.width,
            height: silent.height,
            audio: true,
            duration_seconds: silent.duration_seconds(),
        };
        let named = disagreements(silent, &noisy, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("audio:"), "{named:?}");

        let with_audio = by_name("intro").unwrap();
        let silent_observation = Observed {
            frames: None,
            width: with_audio.width,
            height: with_audio.height,
            audio: false,
            duration_seconds: with_audio.duration_seconds(),
        };
        let named = disagreements(with_audio, &silent_observation, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("audio:"), "{named:?}");
    }

    #[test]
    fn a_wrong_duration_beyond_the_tolerance_is_refused() {
        let expected = by_name("intro3").unwrap();
        let observed = Observed {
            frames: None,
            width: expected.width,
            height: expected.height,
            audio: expected.audio,
            duration_seconds: expected.duration_seconds() + 0.1,
        };
        let named = disagreements(expected, &observed, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("duration:"), "{named:?}");
        assert!(require(expected, &observed, TOLERANCE).is_err());

        // Inside the tolerance it passes: the tolerance is real, not decoration.
        let inside = Observed {
            duration_seconds: expected.duration_seconds() + 0.01,
            ..observed
        };
        assert!(disagreements(expected, &inside, TOLERANCE).is_empty());
    }

    #[test]
    fn a_non_finite_length_is_refused_rather_than_compared() {
        let expected = by_name("extro").unwrap();
        let observed = Observed {
            frames: None,
            width: expected.width,
            height: expected.height,
            audio: expected.audio,
            duration_seconds: f64::NAN,
        };
        let named = disagreements(expected, &observed, TOLERANCE);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].starts_with("duration:"), "{named:?}");
    }
}
