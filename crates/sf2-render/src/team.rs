// SPDX-License-Identifier: GPL-3.0-or-later
//! Player colours (`SF2-RENDER-TEAM`): the table of `base\data\teamColors.xml` and the bake that
//! paints a figure's team-coloured texels on the CPU.
//!
//! The mask is the specular map's alpha: where it is 0 the game paints the player's colour
//! (`SF2-ASSETS-MATERIAL`). How the game mixes the two is **unread**; the formula here is a
//! stand-in of ours, stated on [`bake`].

use sf_render::error::{err, ErrorKind, R};

/// Where the table is in the mount.
pub const TEAM_COLOURS_PATH: &str = "base/data/teamColors.xml";

/// Which of the file's two colours of a slot is used: the RTS skirmish's or the campaign's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Palette {
    /// `colorRTS`.
    #[default]
    Rts,
    /// `colorRPG`.
    Rpg,
}

/// The player colour table.
#[derive(Debug, Clone, PartialEq)]
pub struct TeamColours {
    /// The file's `num` attribute.
    pub declared: u32,
    /// The file's `emissive` attribute; read, not applied (`SF2-RENDER-TEAM`).
    pub emissive: f32,
    rts: Vec<[u8; 3]>,
    rpg: Vec<[u8; 3]>,
}

impl TeamColours {
    /// Read the `playerColors` element of the file. Comments are skipped.
    ///
    /// # Errors
    ///
    /// No `playerColors` element, or a `color` without two readable `0xRRGGBB` values.
    pub fn parse(bytes: &[u8]) -> R<Self> {
        let bad = |why: &str| err(ErrorKind::Parse, format!("teamColors.xml: {why}"));
        let text = without_comments(&String::from_utf8_lossy(bytes));
        let (_, rest) = text
            .split_once("<playerColors")
            .ok_or_else(|| bad("no playerColors element"))?;
        let (head, body) = rest
            .split_once('>')
            .ok_or_else(|| bad("the playerColors tag does not end"))?;
        let body = body.split("</playerColors>").next().unwrap_or(body);
        let declared = attribute(head, "num")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad("no num"))?;
        let emissive = attribute(head, "emissive")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad("no emissive"))?;
        let mut rts = Vec::new();
        let mut rpg = Vec::new();
        for element in body.split("<color ").skip(1) {
            let element = element.split('>').next().unwrap_or(element);
            let colour = |name| {
                attribute(element, name)
                    .and_then(rgb)
                    .ok_or_else(|| bad("a color without a 0xRRGGBB value"))
            };
            rts.push(colour("colorRTS")?);
            rpg.push(colour("colorRPG")?);
        }
        Ok(Self {
            declared,
            emissive,
            rts,
            rpg,
        })
    }

    /// Colour slots in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rts.len()
    }

    /// Whether the table has no slot.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rts.is_empty()
    }

    /// The colour of a slot.
    #[must_use]
    pub fn colour(&self, slot: u8, palette: Palette) -> Option<[u8; 3]> {
        let table = match palette {
            Palette::Rts => &self.rts,
            Palette::Rpg => &self.rpg,
        };
        table.get(usize::from(slot)).copied()
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        out.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, tail)| tail);
    }
    out.push_str(rest);
    out
}

/// The quoted value of `name` inside a tag's attribute text (spaces around `=` allowed).
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some((_, after)) = rest.split_once(name) {
        let after_name = after.trim_start();
        if let Some(value) = after_name.strip_prefix('=') {
            return value.trim_start().strip_prefix('"')?.split('"').next();
        }
        rest = after;
    }
    None
}

fn rgb(value: &str) -> Option<[u8; 3]> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    if hex.len() != 6 {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// A decoded RGBA8 picture.
#[derive(Debug, Clone, Copy)]
pub struct Rgba<'a> {
    /// Texels along `x`.
    pub width: u32,
    /// Texels along `y`.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: &'a [u8],
}

impl Rgba<'_> {
    fn texel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let at = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?
            .checked_mul(4)?;
        self.pixels
            .get(at..at.checked_add(4)?)
            .and_then(|p| <[u8; 4]>::try_from(p).ok())
    }
}

/// Whether the specular map paints anything: some texel's alpha is below 255.
#[must_use]
pub fn has_mask(specular: Rgba<'_>) -> bool {
    specular
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[3] < 255)
}

fn luma(p: [u8; 4]) -> f32 {
    0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])
}

/// Paint `team` into the colour map where the specular map's alpha says so.
///
/// **Our stand-in** (`SF2-RENDER-TEAM`; the game's shader is unread): the painted share of a texel
/// is `m = 1 - specular.a / 255` (the specular map is sampled nearest when its size differs); the
/// painted colour is `team * luma(colour) / L`, clipped to 255, where `L` is the `m`-weighted mean
/// luma of the drawn texels, so the painted area averages the team colour and keeps the colour
/// map's folds and seams; the result is `lerp(colour, painted, m)`. Alpha is the colour map's.
///
/// # Errors
///
/// A picture whose bytes do not match its size.
pub fn bake(colour: Rgba<'_>, specular: Rgba<'_>, team: [u8; 3]) -> R<Vec<u8>> {
    for picture in [colour, specular] {
        let want = (picture.width as usize)
            .saturating_mul(picture.height as usize)
            .saturating_mul(4);
        if picture.pixels.len() != want || want == 0 {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "a {}x{} picture holds {} bytes",
                    picture.width,
                    picture.height,
                    picture.pixels.len()
                ),
            ));
        }
    }
    let scale = |at: u32, from: u32, to: u32| {
        u32::try_from(u64::from(at) * u64::from(to) / u64::from(from.max(1))).unwrap_or(0)
    };
    let share = |x: u32, y: u32| {
        let alpha = specular
            .texel(
                scale(x, colour.width, specular.width),
                scale(y, colour.height, specular.height),
            )
            .map_or(255, |p| p[3]);
        1.0 - f32::from(alpha) / 255.0
    };
    let (mut sum, mut weight) = (0.0f64, 0.0f64);
    for y in 0..colour.height {
        for x in 0..colour.width {
            let Some(texel) = colour.texel(x, y) else {
                continue;
            };
            if texel[3] >= 128 {
                let m = share(x, y);
                sum += f64::from(m * luma(texel));
                weight += f64::from(m);
            }
        }
    }
    let mean = if weight > 0.0 {
        (sum / weight) as f32
    } else {
        0.0
    };
    let mut out = Vec::with_capacity(colour.pixels.len());
    for y in 0..colour.height {
        for x in 0..colour.width {
            let texel = colour.texel(x, y).unwrap_or([0; 4]);
            let m = share(x, y);
            let shade = if mean > 0.0 { luma(texel) / mean } else { 1.0 };
            for (base, paint) in texel.iter().zip(team) {
                let painted = (f32::from(paint) * shade).min(255.0);
                let base = f32::from(*base);
                out.push((base + (painted - base) * m).round().clamp(0.0, 255.0) as u8);
            }
            out.push(texel[3]);
        }
    }
    Ok(out)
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

    const XML: &[u8] = br#"<?xml version="1.0"?>
<colors>
  <playerColors num = "2" emissive = "0.8">
    <color colorRTS="0x266CCB" colorRPG="0x010203"/>
    <!-- <color colorRTS="0xffffff" colorRPG="0xffffff"/> -->
    <color colorRTS="0x01d606" colorRPG="0x168685"/>
  </playerColors>
  <other><color colorRTS="0x000000" colorRPG="0x000000"/></other>
</colors>"#;

    #[test]
    fn the_table_reads_both_palettes_and_skips_comments_and_other_elements() {
        let table = TeamColours::parse(XML).unwrap();
        assert_eq!((table.declared, table.len()), (2, 2));
        assert_eq!(table.emissive, 0.8);
        assert_eq!(table.colour(0, Palette::Rts), Some([0x26, 0x6C, 0xCB]));
        assert_eq!(table.colour(0, Palette::Rpg), Some([1, 2, 3]));
        assert_eq!(table.colour(1, Palette::Rpg), Some([0x16, 0x86, 0x85]));
        assert_eq!(table.colour(2, Palette::Rts), None);
        assert!(TeamColours::parse(b"<colors/>").is_err());
    }

    #[test]
    fn only_the_masked_texels_are_painted_and_they_average_the_team_colour() {
        // 4x1: two masked texels of different brightness, two unmasked.
        let colour = [
            100, 100, 100, 255, 200, 200, 200, 255, 9, 8, 7, 255, 50, 60, 70, 0,
        ];
        let mask = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255];
        let picture = |pixels| Rgba {
            width: 4,
            height: 1,
            pixels,
        };
        assert!(has_mask(picture(&mask[..])));
        let opaque = mask[8..16].repeat(2);
        assert!(!has_mask(Rgba {
            width: 4,
            height: 1,
            pixels: &opaque,
        }));
        let out = bake(picture(&colour), picture(&mask), [30, 90, 150]).unwrap();
        // Mean luma of the painted texels is 150: the two shade the team colour by 2/3 and 4/3.
        assert_eq!(&out[0..4], &[20, 60, 100, 255]);
        assert_eq!(&out[4..8], &[40, 120, 200, 255]);
        assert_eq!(&out[8..], &colour[8..], "unmasked texels and alpha stay");
        let other = bake(picture(&colour), picture(&mask), [200, 0, 0]).unwrap();
        assert_ne!(out, other);
    }

    #[test]
    fn a_smaller_mask_is_sampled_nearest_and_a_wrong_size_is_refused() {
        let colour = [100u8; 16];
        let mask = [0, 0, 0, 0];
        let out = bake(
            Rgba {
                width: 2,
                height: 2,
                pixels: &colour,
            },
            Rgba {
                width: 1,
                height: 1,
                pixels: &mask,
            },
            [10, 20, 30],
        )
        .unwrap();
        // The colour map's alpha (100) is under the drawn threshold: no mean, shade 1.
        assert_eq!(&out[12..], &[10, 20, 30, 100]);
        let short = Rgba {
            width: 2,
            height: 2,
            pixels: &mask,
        };
        assert!(bake(short, short, [0; 3]).is_err());
    }
}
