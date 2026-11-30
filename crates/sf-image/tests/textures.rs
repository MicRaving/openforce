// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-05b — texture decoder tests: positive controls, re-encode stability, negative controls
//! and a deterministic fuzz loop.
//!
//! Every image here is **authored in code** — no game data is committed (`Rust/AGENTS.md`
//! §4.2). The positive controls pin exact pixel values for each block codec and for each
//! container variant; the negative controls show every gate failing on seeded bad input
//! (§4.10); the fuzz loop asserts that no byte string can abort a read (§4.4). The corpus
//! census lives in `tests/corpus.rs` and skips when `SPELLFORCE_CORPUS` is unset.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_image::dds::{encode_masked_surface, Dds};
use sf_image::tga::{has_v2_footer, Tga};
use sf_image::{decode, decode_dds, decode_tga, detect, DecodedImage, ImageFormat, PixelFormat};

// ---------------------------------------------------------------------------------------------
// Authored containers.
//
// Both writers emit exactly what the format (and the corpus writer's quirks) require, so a
// decoder bug shows up as a wrong pixel rather than as a schema error.
// ---------------------------------------------------------------------------------------------

/// The channel masks the corpus's uncompressed `.dds` files carry.
const MASK_R: u32 = 0x00ff_0000;
const MASK_G: u32 = 0x0000_ff00;
const MASK_B: u32 = 0x0000_00ff;
const MASK_A: u32 = 0xff00_0000;

/// `DDSCAPS2_CUBEMAP` plus all six face flags, as the one cube map in the corpus carries.
const CUBEMAP_CAPS2: u32 = 0x0000_fe00;

/// A `.dds` under construction.
struct DdsSpec {
    width: u32,
    height: u32,
    mips: u32,
    four_cc: [u8; 4],
    bits: u32,
    masks: [u32; 4],
    caps2: u32,
    payload: Vec<u8>,
    /// The nonstandard `caps3 = "DDSX"` tail the corpus writer leaves in 1,223 files.
    ddsx: bool,
}

impl DdsSpec {
    fn compressed(width: u32, height: u32, mips: u32, four_cc: [u8; 4], payload: Vec<u8>) -> Self {
        Self {
            width,
            height,
            mips,
            four_cc,
            bits: 0,
            masks: [0; 4],
            caps2: if mips > 0 { 0x0040_1008 } else { 0x0000_1000 },
            payload,
            ddsx: false,
        }
    }

    fn rendered(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(128 + self.payload.len());
        out.extend_from_slice(b"DDS ");
        out.extend_from_slice(&124u32.to_le_bytes());
        out.extend_from_slice(&0x000a_1007u32.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // pitch / linear size: unused on decode
        out.extend_from_slice(&0u32.to_le_bytes()); // depth
        out.extend_from_slice(&self.mips.to_le_bytes());
        out.extend_from_slice(&[0u8; 44]); // reserved1
        out.extend_from_slice(&32u32.to_le_bytes()); // pixel-format block size
        let pf_flags: u32 = if self.four_cc != [0; 4] {
            0x0000_0004
        } else {
            0x0000_0041
        };
        out.extend_from_slice(&pf_flags.to_le_bytes());
        out.extend_from_slice(&self.four_cc);
        out.extend_from_slice(&self.bits.to_le_bytes());
        for mask in self.masks {
            out.extend_from_slice(&mask.to_le_bytes());
        }
        out.extend_from_slice(&0x0040_1008u32.to_le_bytes()); // caps
        out.extend_from_slice(&self.caps2.to_le_bytes());
        let (caps3, caps4, reserved2) = if self.ddsx {
            (*b"DDSX", 0xffff_ffffu32, 0xffff_ffffu32)
        } else {
            ([0; 4], 0, 0)
        };
        out.extend_from_slice(&caps3);
        out.extend_from_slice(&caps4.to_le_bytes());
        out.extend_from_slice(&reserved2.to_le_bytes());
        if self.four_cc == *b"DX10" {
            out.extend_from_slice(&[0u8; 20]); // a DX10 header we refuse to interpret
        }
        out.extend_from_slice(&self.payload);
        out
    }
}

/// A `.tga` under construction.
struct TgaSpec {
    width: u16,
    height: u16,
    bits: u8,
    image_type: u8,
    descriptor: u8,
    id: Vec<u8>,
    payload: Vec<u8>,
    footer: bool,
}

impl TgaSpec {
    fn rendered(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(self.id.len() as u8);
        out.push(0); // no colour map
        out.push(self.image_type);
        out.extend_from_slice(&0u16.to_le_bytes()); // colour map first
        out.extend_from_slice(&0u16.to_le_bytes()); // colour map length
        out.push(0); // colour map entry size
        out.extend_from_slice(&0u16.to_le_bytes()); // x origin
        out.extend_from_slice(&0u16.to_le_bytes()); // y origin
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.push(self.bits);
        out.push(self.descriptor);
        out.extend_from_slice(&self.id);
        out.extend_from_slice(&self.payload);
        if self.footer {
            // The v2 footer puts the two directory offsets *before* the signature.
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(b"TRUEVISION-XFILE.\0");
        }
        out
    }
}

/// Pack an 8-bit RGB triple to 5:6:5.
fn pack565(r: u8, g: u8, b: u8) -> u16 {
    (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3)
}

/// The cyclic index pattern `0,1,2,3` over one block's sixteen texels.
const CYCLE4: [u8; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3];

/// The alpha index pattern `0..8` repeated, for BC3 blocks with a full alpha table.
const CYCLE8: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];

/// A BC1 block: two endpoints and sixteen 2-bit indices, texel-major.
fn bc1_block(c0: u16, c1: u16, indices: [u8; 16]) -> [u8; 8] {
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    let mut bits: u32 = 0;
    for (i, index) in indices.iter().enumerate() {
        bits |= u32::from(index & 0x3) << (2 * i);
    }
    out[4..8].copy_from_slice(&bits.to_le_bytes());
    out
}

/// A BC2 block: sixteen explicit 4-bit alphas, then a BC1 colour block.
fn bc2_block(alphas: [u8; 16], c0: u16, c1: u16, indices: [u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, alpha) in alphas.iter().enumerate() {
        out[i / 2] |= (alpha & 0x0f) << (4 * (i % 2));
    }
    let colour = bc1_block(c0, c1, indices);
    out[8..16].copy_from_slice(&colour);
    out
}

/// A BC3 block: two alpha endpoints, sixteen 3-bit alpha indices, then a BC1 colour block.
fn bc3_block(a0: u8, a1: u8, alphas: [u8; 16], c0: u16, c1: u16, indices: [u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0] = a0;
    out[1] = a1;
    let mut bits: u64 = 0;
    for (i, index) in alphas.iter().enumerate() {
        bits |= u64::from(index & 0x7) << (3 * i);
    }
    let low = bits.to_le_bytes();
    out[2..8].copy_from_slice(&low[..6]); // 48 indices, not 64
    let colour = bc1_block(c0, c1, indices);
    out[8..16].copy_from_slice(&colour);
    out
}

/// The RGBA texel at `(x, y)`.
fn px(img: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    [
        img.pixels[i],
        img.pixels[i + 1],
        img.pixels[i + 2],
        img.pixels[i + 3],
    ]
}

// ---------------------------------------------------------------------------------------------
// DXT block codecs.
// ---------------------------------------------------------------------------------------------

#[test]
fn dxt1_interpolates_four_colours_and_one_bit_alpha() {
    // 8x4: block 0 is white/black (four-colour form), block 1 is black/white (one-bit alpha).
    let mut payload = bc1_block(pack565(255, 255, 255), pack565(0, 0, 0), CYCLE4).to_vec();
    payload.extend_from_slice(&bc1_block(pack565(0, 0, 0), pack565(255, 255, 255), CYCLE4));
    let spec = DdsSpec::compressed(8, 4, 1, *b"DXT1", payload);
    let img = decode_dds(&spec.rendered()).expect("DXT1 decodes");

    assert_eq!(img.format, PixelFormat::Bc1);
    assert_eq!(img.width, 8);
    assert_eq!(img.mip_levels, 1);
    // Four-colour form: 255, 0, (2·255+1)/3 = 170, (255+1)/3 = 85.
    assert_eq!(px(&img, 0, 0), [255, 255, 255, 255]);
    assert_eq!(px(&img, 1, 0), [0, 0, 0, 255]);
    assert_eq!(px(&img, 2, 0), [170, 170, 170, 255]);
    assert_eq!(px(&img, 3, 0), [85, 85, 85, 255]);
    // One-bit-alpha form: index 2 is the midpoint, index 3 is transparent black.
    assert_eq!(px(&img, 4, 0), [0, 0, 0, 255]);
    assert_eq!(px(&img, 5, 0), [255, 255, 255, 255]);
    assert_eq!(px(&img, 6, 0), [128, 128, 128, 255]);
    assert_eq!(px(&img, 7, 0), [0, 0, 0, 0]);
}

#[test]
fn dxt5_carries_interpolated_alpha_and_colour() {
    let payload = bc3_block(
        255,
        0,
        CYCLE8,
        pack565(255, 255, 255),
        pack565(0, 0, 0),
        CYCLE4,
    );
    let spec = DdsSpec::compressed(4, 4, 1, *b"DXT5", payload.to_vec());
    let img = decode_dds(&spec.rendered()).expect("DXT5 decodes");

    // The whole raster, in file order: texel i has alpha index i and colour index i / 4.
    let mut alphas = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            alphas.push(px(&img, x, y));
        }
    }
    let expected_alpha = [255, 0, 219, 182, 146, 109, 73, 36];
    for (i, texel) in alphas.iter().enumerate() {
        let want = expected_alpha[i % 8];
        assert_eq!(texel[3], want, "texel {i} alpha");
    }
    // Colour follows the four-colour interpolation, row by row.
    assert_eq!(alphas[0], [255, 255, 255, 255]);
    assert_eq!(alphas[1], [0, 0, 0, 0]);
    assert_eq!(alphas[2], [170, 170, 170, 219]);
    assert_eq!(alphas[3], [85, 85, 85, 182]);
    assert_eq!(alphas[7], [85, 85, 85, 36]);
}

#[test]
fn dxt3_carries_explicit_four_bit_alpha() {
    let payload = bc2_block(
        [0, 1, 15, 8, 2, 3, 4, 5, 0, 1, 15, 8, 2, 3, 4, 5],
        pack565(255, 255, 255),
        pack565(0, 0, 0),
        CYCLE4,
    );
    let spec = DdsSpec::compressed(4, 4, 1, *b"DXT3", payload.to_vec());
    let img = decode_dds(&spec.rendered()).expect("DXT3 decodes");

    assert_eq!(img.format, PixelFormat::Bc2);
    // A 4-bit channel scales to 8 bits by replication: 1 → 17, 15 → 255, 8 → 136.
    assert_eq!(px(&img, 0, 0), [255, 255, 255, 0]);
    assert_eq!(px(&img, 1, 0), [0, 0, 0, 17]);
    assert_eq!(px(&img, 2, 0), [170, 170, 170, 255]);
    assert_eq!(px(&img, 3, 0), [85, 85, 85, 136]);
}

#[test]
fn dxt_block_decoders_refuse_short_blocks() {
    assert!(sf_image::dxt::bc1_block(&[0u8; 7]).is_none());
    assert!(sf_image::dxt::bc2_block(&[0u8; 15]).is_none());
    assert!(sf_image::dxt::bc3_block(&[0u8; 15]).is_none());
}

// ---------------------------------------------------------------------------------------------
// Uncompressed DDS.
// ---------------------------------------------------------------------------------------------

#[test]
fn uncompressed_dds_reads_channel_masks() {
    let mut payload = Vec::new();
    for i in 0..16u8 {
        payload.extend_from_slice(&[i, i.wrapping_mul(3), i.wrapping_mul(5), i.wrapping_mul(7)]);
    }
    let spec = DdsSpec {
        width: 4,
        height: 4,
        mips: 0,
        four_cc: [0; 4],
        bits: 32,
        masks: [MASK_R, MASK_G, MASK_B, MASK_A],
        caps2: 0,
        payload,
        ddsx: false,
    };
    let img = decode_dds(&spec.rendered()).expect("32-bit decodes");

    assert_eq!(img.format, PixelFormat::Masked { bits: 32 });
    assert_eq!(img.mip_levels, 1, "a zero mip count is one surface");
    // The stored order is B, G, R, A.
    assert_eq!(px(&img, 0, 0), [0, 0, 0, 0]);
    assert_eq!(px(&img, 1, 0), [5, 3, 1, 7]);
    assert_eq!(px(&img, 3, 3), [75, 45, 15, 105]);
}

#[test]
fn uncompressed_dds_without_alpha_mask_decodes_opaque() {
    // 64 of the corpus's 71 uncompressed files declare no alpha channel; its byte is then
    // meaningless and must not be mistaken for transparency.
    let payload = vec![1, 2, 3, 0xFF, 1, 2, 3, 0x00];
    let spec = DdsSpec {
        width: 2,
        height: 1,
        mips: 0,
        four_cc: [0; 4],
        bits: 32,
        masks: [MASK_R, MASK_G, MASK_B, 0],
        caps2: 0,
        payload,
        ddsx: false,
    };
    let img = decode_dds(&spec.rendered()).expect("decodes");
    assert_eq!(px(&img, 0, 0), [3, 2, 1, 255]);
    assert_eq!(px(&img, 1, 0), [3, 2, 1, 255]);
}

#[test]
fn uncompressed_dds_24_bit_round_trips_through_pixels() {
    let payload: Vec<u8> = (0..12u8).collect();
    let spec = DdsSpec {
        width: 2,
        height: 2,
        mips: 0,
        four_cc: [0; 4],
        bits: 24,
        masks: [MASK_R, MASK_G, MASK_B, 0],
        caps2: 0,
        payload,
        ddsx: false,
    };
    let bytes = spec.rendered();
    let img = decode_dds(&bytes).expect("24-bit decodes");
    assert_eq!(img.format, PixelFormat::Masked { bits: 24 });
    assert_eq!(px(&img, 0, 0), [2, 1, 0, 255]);
    assert_eq!(px(&img, 1, 1), [11, 10, 9, 255]);

    // The inverse encoder reproduces the stored bytes exactly.
    let re = encode_masked_surface(&img.pixels, [MASK_R, MASK_G, MASK_B, 0], 24)
        .expect("24-bit masks are byte-invertible");
    assert_eq!(re, spec.payload);
}

// ---------------------------------------------------------------------------------------------
// Mip chains, cube maps, writer quirks.
// ---------------------------------------------------------------------------------------------

#[test]
fn dds_records_the_mip_chain_and_sizes_each_level() {
    let payload = vec![0xFFu8; 24]; // three 4x4 DXT1 levels
    let spec = DdsSpec::compressed(4, 4, 3, *b"DXT1", payload);
    let bytes = spec.rendered();
    let dds = Dds::parse(&bytes).expect("parses");
    let img = dds.decode().expect("decodes");

    assert_eq!(img.mip_levels, 3);
    assert_eq!(dds.mip_dimensions(0), Some((4, 4)));
    assert_eq!(dds.mip_dimensions(1), Some((2, 2)));
    assert_eq!(dds.mip_dimensions(2), Some((1, 1)));
    assert_eq!(dds.mip_dimensions(3), None);
    assert_eq!(dds.surface_bytes(0), Some(8));
    assert_eq!(dds.surface_bytes(1), Some(8));
    assert_eq!(dds.total_surface_bytes().expect("chain"), 24);
}

#[test]
fn dds_truncated_mip_chain_is_a_parse_error() {
    let payload = vec![0xFFu8; 16]; // two levels, not three
    let spec = DdsSpec::compressed(4, 4, 3, *b"DXT1", payload);
    let err = decode_dds(&spec.rendered()).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
    assert!(
        err.to_string().contains("24"),
        "names the byte count: {err}"
    );
}

#[test]
fn dds_cube_map_reports_six_faces() {
    let block = bc1_block(pack565(255, 0, 0), pack565(0, 0, 0), [0u8; 16]);
    let payload = [block; 6].concat();
    let spec = DdsSpec {
        caps2: CUBEMAP_CAPS2,
        ..DdsSpec::compressed(4, 4, 1, *b"DXT1", payload)
    };
    let bytes = spec.rendered();
    let dds = Dds::parse(&bytes).expect("parses");
    let img = dds.decode().expect("decodes");

    assert_eq!(img.faces, 6);
    assert_eq!(img.width, 4);
    assert_eq!(dds.total_surface_bytes().expect("six faces"), 48);
    assert_eq!(px(&img, 0, 0), [255, 0, 0, 255], "mip 0 is face 0");

    // Five faces is a truncated cube map.
    let short = DdsSpec {
        caps2: CUBEMAP_CAPS2,
        ..DdsSpec::compressed(4, 4, 1, *b"DXT1", [block; 5].concat())
    };
    assert!(decode_dds(&short.rendered()).is_err());
}

#[test]
fn dds_writer_quirks_survive_the_round_trip() {
    // The corpus writer leaves "DDSX" in caps3 and 0xffffffff behind it, and puts a wrong
    // value in the unused rgb_bit_count of DXT3 headers. Both are noise; both must survive.
    // DXT3 blocks are 16 bytes: 8 of alpha and 8 of colour.
    let payload = [bc2_block(CYCLE4, pack565(255, 255, 255), pack565(0, 0, 0), CYCLE4); 3].concat();
    let spec = DdsSpec {
        ddsx: true,
        bits: 256,
        ..DdsSpec::compressed(4, 4, 3, *b"DXT3", payload)
    };
    let bytes = spec.rendered();
    let dds = Dds::parse(&bytes).expect("parses");
    assert!(dds.header.has_ddsx_marker());
    assert_eq!(dds.header.pixel_format.rgb_bit_count, 256);
    assert_eq!(dds.encode(), bytes, "every header word is preserved");
    assert_eq!(decode_dds(&bytes).expect("decodes").width, 4);
}

// ---------------------------------------------------------------------------------------------
// Targa.
// ---------------------------------------------------------------------------------------------

#[test]
fn tga_uncompressed_32_bit_bottom_up() {
    // Four distinct texels; the file's first row is the bottom row of the image.
    let payload = vec![1, 2, 3, 4, 10, 20, 30, 40, 11, 21, 31, 41, 12, 22, 32, 42];
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x08,
        id: Vec::new(),
        payload,
        footer: false,
    };
    let img = decode_tga(&spec.rendered()).expect("TGA decodes");
    assert_eq!(img.format, PixelFormat::TgaTrueColour { bits: 32 });
    assert_eq!(px(&img, 0, 0), [31, 21, 11, 41]);
    assert_eq!(px(&img, 1, 0), [32, 22, 12, 42]);
    assert_eq!(px(&img, 0, 1), [3, 2, 1, 4]);
    assert_eq!(px(&img, 1, 1), [30, 20, 10, 40]);
}

#[test]
fn tga_uncompressed_32_bit_top_down() {
    let payload = vec![1, 2, 3, 4, 10, 20, 30, 40, 11, 21, 31, 41, 12, 22, 32, 42];
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x28, // top row first, 8 alpha bits
        id: Vec::new(),
        payload,
        footer: false,
    };
    let img = decode_tga(&spec.rendered()).expect("TGA decodes");
    assert_eq!(px(&img, 0, 0), [3, 2, 1, 4]);
    assert_eq!(px(&img, 1, 1), [32, 22, 12, 42]);
}

#[test]
fn tga_uncompressed_24_bit_and_greyscale() {
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 24,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        footer: false,
    };
    let img = decode_tga(&spec.rendered()).expect("24-bit TGA decodes");
    assert_eq!(img.format, PixelFormat::TgaTrueColour { bits: 24 });
    assert_eq!(px(&img, 0, 0), [9, 8, 7, 255]);
    assert_eq!(px(&img, 1, 1), [6, 5, 4, 255]);

    let grey = TgaSpec {
        width: 2,
        height: 2,
        bits: 8,
        image_type: 3,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0, 64, 128, 255],
        footer: false,
    };
    let img = decode_tga(&grey.rendered()).expect("greyscale decodes");
    assert_eq!(img.format, PixelFormat::TgaGreyscale);
    assert_eq!(px(&img, 0, 0), [128, 128, 128, 255]);
    assert_eq!(px(&img, 1, 0), [255, 255, 255, 255]);
}

#[test]
fn tga_rle_mixes_raw_and_run_packets() {
    // 4x2 = 8 texels: a raw packet of two, then a run of six.
    let mut payload = vec![0x01, 9, 8, 7, 6, 4, 3, 2, 1]; // raw: two BGR? pixels at 32-bit
    payload = vec![0x01, 9, 8, 7, 6, 4, 3, 2, 1];
    assert_eq!(payload.len(), 9);
    // Rewrite so the raw packet and the run pixel are 32-bit each.
    let mut built = vec![0x01, 1, 2, 3, 4, 5, 6, 7, 8];
    built.extend_from_slice(&[0x85, 9, 9, 9, 9]);
    let spec = TgaSpec {
        width: 4,
        height: 2,
        bits: 32,
        image_type: 10,
        descriptor: 0x00,
        id: Vec::new(),
        payload: built,
        footer: false,
    };
    let img = decode_tga(&spec.rendered()).expect("RLE TGA decodes");
    // Source row 0 is the image's bottom row: raw packet fills it left to right.
    assert_eq!(px(&img, 0, 1), [3, 2, 1, 4]);
    assert_eq!(px(&img, 1, 1), [7, 6, 5, 8]);
    // The run of six fills the rest of the row and the top row.
    assert_eq!(px(&img, 2, 1), [9, 9, 9, 9]);
    assert_eq!(px(&img, 3, 0), [9, 9, 9, 9]);
}

#[test]
fn tga_v2_footer_is_preserved_verbatim() {
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x08,
        id: Vec::new(),
        payload: vec![0u8; 16],
        footer: true,
    };
    let bytes = spec.rendered();
    assert!(has_v2_footer(&bytes));
    let tga = Tga::parse(&bytes).expect("parses");
    assert_eq!(tga.trailing.len(), 26, "the footer is not image data");
    tga.decode().expect("decodes");
    assert_eq!(tga.encode(), bytes);
}

// ---------------------------------------------------------------------------------------------
// Detection.
// ---------------------------------------------------------------------------------------------

#[test]
fn detect_names_each_container() {
    assert_eq!(detect(b"DDS \x7c\x00\x00\x00"), Some(ImageFormat::Dds));
    assert_eq!(detect(b"nothing here at all"), None);
    assert!(detect(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).is_some());
    assert!(detect(&[]).is_none());

    let spec = TgaSpec {
        width: 1,
        height: 1,
        bits: 32,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0, 0, 0, 0],
        footer: false,
    };
    assert_eq!(detect(&spec.rendered()), Some(ImageFormat::Tga));
    // A truncated TGA is not detected as one.
    let mut cut = spec.rendered();
    cut.truncate(10);
    assert_eq!(detect(&cut), None);
}

#[test]
fn decode_dispatches_on_the_container() {
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4],
        footer: false,
    };
    let img = decode(&spec.rendered()).expect("dispatches");
    assert_eq!(img.width, 2);
    assert!(decode(b"not an image at all").is_err());
    assert!(decode(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).is_err());
}

// ---------------------------------------------------------------------------------------------
// Re-encode stability.
// ---------------------------------------------------------------------------------------------

/// Every container this build decodes, as authored bytes.
fn authored_containers() -> Vec<(&'static str, Vec<u8>)> {
    let dxt1 = DdsSpec::compressed(
        4,
        4,
        1,
        *b"DXT1",
        bc1_block(0xF800, 0x001F, CYCLE4).to_vec(),
    );
    let dxt5 = DdsSpec::compressed(
        8,
        8,
        2,
        *b"DXT5",
        [bc3_block(200, 40, CYCLE8, 0xF800, 0x001F, CYCLE4); 5].concat(),
    );
    let plain32 = DdsSpec {
        width: 2,
        height: 2,
        mips: 0,
        four_cc: [0; 4],
        bits: 32,
        masks: [MASK_R, MASK_G, MASK_B, MASK_A],
        caps2: 0,
        payload: (0..16u8).collect(),
        ddsx: false,
    };
    let cube = DdsSpec {
        caps2: CUBEMAP_CAPS2,
        ..DdsSpec::compressed(
            4,
            4,
            1,
            *b"DXT1",
            [bc1_block(0xFFFF, 0x0000, [0; 16]); 6].concat(),
        )
    };
    let tga32 = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x08,
        id: Vec::new(),
        payload: (0..16u8).collect(),
        footer: false,
    };
    let tga24 = TgaSpec {
        width: 2,
        height: 2,
        bits: 24,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: (0..12u8).collect(),
        footer: false,
    };
    vec![
        ("dxt1", dxt1.rendered()),
        ("dxt5", dxt5.rendered()),
        ("plain32", plain32.rendered()),
        ("cube", cube.rendered()),
        ("tga32", tga32.rendered()),
        ("tga24", tga24.rendered()),
    ]
}

/// The `index`-th authored container's bytes.
fn authored(index: usize) -> Vec<u8> {
    authored_containers().remove(index).1
}

#[test]
fn reencode_is_byte_identical_for_every_supported_variant() {
    for (name, bytes) in authored_containers() {
        let dds = Dds::parse(bytes.as_slice());
        let re = if let Ok(dds) = dds {
            assert_eq!(dds.encode(), bytes, "{name}: header and payload verbatim");
            assert_eq!(
                dds.decode().expect("decodes").raw,
                bytes,
                "{name}: raw kept"
            );
            dds.encode()
        } else {
            let tga = Tga::parse(bytes.as_slice()).expect("parses");
            assert_eq!(tga.encode(), bytes, "{name}: every span verbatim");
            tga.encode()
        };
        assert_eq!(re, bytes, "{name}: re-encode is byte-identical");
    }
}

#[test]
fn reencode_gate_fails_on_seeded_bad_input() {
    // §4.10: a gate that cannot fail is not a gate. If the header reader dropped a word, the
    // re-encode would differ — so prove it can differ.
    let bytes = authored(2); // the 32-bit uncompressed DDS
    let dds = Dds::parse(bytes.as_slice()).expect("parses");

    let mut corrupt = bytes.clone();
    corrupt[76] ^= 0xFF; // pixel-format block size
    assert_ne!(
        Dds::parse(corrupt.as_slice()).expect("parses").encode(),
        bytes
    );

    let mut corrupt = bytes.clone();
    let last = bytes.len() - 1;
    corrupt[last] ^= 0xFF; // inside the pixel payload
    assert_ne!(
        Dds::parse(corrupt.as_slice()).expect("parses").encode(),
        bytes
    );

    let mut corrupt = bytes.clone();
    corrupt[100] ^= 0xFF; // the blue channel mask
    assert_ne!(
        Dds::parse(corrupt.as_slice()).expect("parses").encode(),
        bytes
    );

    let _ = dds;
}

#[test]
fn parse_decode_reencode_decode_is_pixel_stable() {
    for (name, bytes) in authored_containers() {
        let first = decode(bytes.as_slice()).expect("first decode");
        let re = if let Ok(dds) = Dds::parse(bytes.as_slice()) {
            dds.encode()
        } else {
            Tga::parse(bytes.as_slice()).expect("parses").encode()
        };
        let second = decode(re.as_slice()).expect("second decode");
        assert_eq!(first.pixels, second.pixels, "{name}: identical pixels");
        assert_eq!(first.raw, second.raw, "{name}: identical raw");
        assert_eq!(first.width, second.width);
        assert_eq!(first.mip_levels, second.mip_levels);
        assert_eq!(first.faces, second.faces);
    }
}

#[test]
fn pixels_reencode_into_the_stored_bytes() {
    // The uncompressed paths are exactly invertible: the decoded RGBA8 is enough to rebuild
    // the container's own pixel bytes.
    let bytes = authored(2); // 32-bit uncompressed DDS
    let dds = Dds::parse(bytes.as_slice()).expect("parses");
    let img = dds.decode().expect("decodes");
    let re = encode_masked_surface(&img.pixels, dds.header.pixel_format.masks, 32).expect("masked");
    assert_eq!(re, dds.payload);

    let tga_bytes = authored(4); // 32-bit TGA
    let tga = Tga::parse(tga_bytes.as_slice()).expect("parses");
    let img = tga.decode().expect("decodes");
    assert_eq!(
        tga.payload_from_pixels(&img.pixels),
        Some(tga.image_data.to_vec())
    );

    // A run-length stream is not a function of its pixels, and says so.
    let rle = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 10,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0x83, 1, 2, 3, 4], // one run packet of four texels
        footer: false,
    };
    let rle_bytes = rle.rendered();
    let tga = Tga::parse(rle_bytes.as_slice()).expect("parses");
    assert_eq!(tga.payload_from_pixels(&[0u8; 16]), None);
    assert_eq!(tga.decode().expect("rle decodes").width, 2);
}

// ---------------------------------------------------------------------------------------------
// Negative controls. Every one of these must be an error that names the format — never a
// panic, never a silent success.
// ---------------------------------------------------------------------------------------------

#[test]
fn truncated_dds_names_the_shortfall() {
    let err = decode_dds(&[0u8; 100]).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
    assert!(
        err.to_string().contains("128"),
        "names the header size: {err}"
    );

    let spec = DdsSpec::compressed(64, 64, 1, *b"DXT1", vec![0xAA; 8]);
    let err = decode_dds(&spec.rendered()).expect_err("must refuse");
    assert!(
        err.to_string().contains("truncated"),
        "names the payload: {err}"
    );
}

#[test]
fn bad_magic_and_bad_header_size_are_refused() {
    let mut bytes = authored(0);
    bytes[0] = b'X';
    assert!(decode_dds(&bytes).is_err(), "wrong magic");

    let mut bytes = authored(0);
    bytes[4] = 100; // header size
    let err = decode_dds(&bytes).expect_err("must refuse");
    assert!(err.to_string().contains("header size"), "{err}");
}

#[test]
fn unknown_four_cc_names_the_format() {
    let spec = DdsSpec::compressed(4, 4, 1, *b"DXT2", vec![0u8; 8]);
    let err = decode_dds(&spec.rendered()).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);
    assert!(err.to_string().contains("XT2"), "names the FourCC: {err}");

    let spec = DdsSpec::compressed(4, 4, 1, *b"DX10", vec![0u8; 8]);
    let err = decode_dds(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("DX10"), "names the variant: {err}");
}

#[test]
fn zero_dimension_and_volume_textures_are_refused() {
    let spec = DdsSpec {
        width: 0,
        height: 4,
        ..DdsSpec::compressed(4, 4, 1, *b"DXT1", vec![0u8; 8])
    };
    let err = decode_dds(&spec.rendered()).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);

    let mut bytes = authored(0);
    bytes[24] = 4; // depth
    let err = decode_dds(&bytes).expect_err("must refuse");
    assert!(err.to_string().contains("volume"), "names it: {err}");
}

#[test]
fn tga_families_and_shapes_are_refused_with_a_name() {
    // Colour-mapped.
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 8,
        image_type: 1,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0u8; 8],
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);
    assert!(err.to_string().contains("colour mapped"), "{err}");

    // 16-bit true colour.
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 16,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0u8; 8],
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("16 bits per pixel"), "{err}");

    // Zero dimensions.
    let spec = TgaSpec {
        width: 2,
        height: 0,
        bits: 32,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: Vec::new(),
        footer: false,
    };
    assert!(decode_tga(&spec.rendered()).is_err());

    // Right-to-left storage.
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 2,
        descriptor: 0x10,
        id: Vec::new(),
        payload: vec![0u8; 16],
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("right-to-left"), "{err}");
}

#[test]
fn tga_truncated_pixel_data_is_refused() {
    let spec = TgaSpec {
        width: 4,
        height: 4,
        bits: 32,
        image_type: 2,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0u8; 40], // 64 needed
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("truncated"), "{err}");

    assert!(decode_tga(&[0u8; 12]).is_err(), "shorter than the header");
}

#[test]
fn tga_corrupt_rle_packet_is_refused() {
    // A packet that overruns the declared image.
    let spec = TgaSpec {
        width: 4,
        height: 2,
        bits: 32,
        image_type: 10,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0x88, 1, 2, 3, 4], // claims nine texels of an eight-texel image
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("more than 8 texels"), "{err}");

    // A raw packet that runs past the end of the stream.
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 10,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0x03, 1, 2, 3], // claims four raw texels, one pixel present
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);

    // A stream that ends early.
    let spec = TgaSpec {
        width: 2,
        height: 2,
        bits: 32,
        image_type: 10,
        descriptor: 0x00,
        id: Vec::new(),
        payload: vec![0x00, 1, 2, 3, 4], // one texel of four
        footer: false,
    };
    let err = decode_tga(&spec.rendered()).expect_err("must refuse");
    assert!(err.to_string().contains("RLE stream ended"), "{err}");
}

// ---------------------------------------------------------------------------------------------
// Fuzz: 10,000 deterministic mutations per authored image, no external crates.
// ---------------------------------------------------------------------------------------------

/// A xorshift64 generator: deterministic, no dependencies, never zero.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut bytes = seed.to_vec();
    let operations = 1 + (rng.next() % 3) as usize;
    for _ in 0..operations {
        if bytes.is_empty() {
            break;
        }
        // Half the time touch the header (where the interesting decisions live), otherwise
        // the payload.
        let header_biased = rng.next() & 1 == 0;
        let limit = if header_biased {
            bytes.len().min(160)
        } else {
            bytes.len()
        };
        let at = (rng.next() as usize) % limit;
        match rng.next() % 3 {
            0 => {
                if let Some(byte) = bytes.get_mut(at) {
                    *byte ^= (rng.next() & 0xff) as u8;
                }
            }
            1 => {
                if let Some(byte) = bytes.get_mut(at) {
                    *byte = (rng.next() & 0xff) as u8;
                }
            }
            _ => {
                let cut = (rng.next() as usize) % bytes.len();
                bytes.truncate(cut);
            }
        }
    }
    bytes
}

#[test]
fn fuzzed_images_never_panic() {
    let seeds = authored_containers();
    for (name, seed) in &seeds {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ sf_core::hash::fnv1a64(name.as_bytes()));
        for _ in 0..10_000 {
            let bytes = mutate(seed, &mut rng);
            // Every path, and none of them is allowed to abort.
            let _ = detect(&bytes);
            let _ = decode_dds(&bytes);
            let _ = decode_tga(&bytes);
            if let Ok(dds) = Dds::parse(bytes.as_slice()) {
                let re = dds.encode();
                assert_eq!(
                    re.len(),
                    dds.raw.len(),
                    "{name}: re-encode keeps the length"
                );
                let _ = dds.decode();
            }
            if let Ok(tga) = Tga::parse(bytes.as_slice()) {
                let re = tga.encode();
                assert_eq!(
                    re.len(),
                    tga.raw.len(),
                    "{name}: re-encode keeps the length"
                );
                if let Ok(img) = tga.decode() {
                    let _ = tga.payload_from_pixels(&img.pixels);
                }
            }
        }
    }
}
