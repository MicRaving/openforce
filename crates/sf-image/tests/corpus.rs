// SPDX-License-Identifier: GPL-3.0-or-later
//! The WP-05b corpus census: every `.dds` and `.tga` the installation carries, decoded.
//!
//! `AGENTS.md`, rule "Never commit game data": the corpus is never committed and this test **skips** when
//! `SPELLFORCE_CORPUS` is unset or not a directory. The population is `unpacked\texture`
//! (4,421 `.dds` + 2,167 `.tga`, nested) and `unpacked\cursor` (33 `.tga`), with a
//! whole-corpus sweep behind it that also covers the 7 height-map `.tga` under
//! `Editor\HeightMaps`.
//!
//! The counts below are pinned so a decoder regression moves the census (a census that
//! cannot fail is not a census). The positive control in `census_gate_fails_on_seeded_bad_input`
//! proves it: one corrupted copy of a real file must be refused.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_image::dds::Dds;
use sf_image::tga::{has_v2_footer, Tga};
use sf_image::{detect, ImageFormat};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where the corpus lives, or `None` when this machine has none.
fn corpus_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    root.is_dir().then_some(root)
}

/// Every file under `dir` with `extension`, in a deterministic order.
fn collect(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some(extension) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// What the census measured, per container family.
#[derive(Default)]
struct Census {
    dds_by_format: BTreeMap<&'static str, usize>,
    dds_by_mips: BTreeMap<u32, usize>,
    dds_by_dimensions: BTreeMap<(u32, u32), usize>,
    dds_cube_maps: usize,
    dds_ddsx_markers: usize,
    dds_zero_mip_field: usize,
    dds_payload_trailing: usize,
    tga_by_format: BTreeMap<&'static str, usize>,
    tga_by_dimensions: BTreeMap<(u32, u32), usize>,
    tga_top_down: usize,
    tga_with_footer: usize,
    tga_with_alpha: usize,
    files: usize,
    failures: Vec<(PathBuf, String)>,
}

impl Census {
    fn tally_dds(&mut self, path: &Path, bytes: &[u8]) {
        self.files += 1;
        let Ok(dds) = Dds::parse(bytes) else {
            self.failures
                .push((path.to_path_buf(), "header did not parse".to_string()));
            return;
        };
        if dds.header.is_cube_map() {
            self.dds_cube_maps += 1;
        }
        if dds.header.has_ddsx_marker() {
            self.dds_ddsx_markers += 1;
        }
        if dds.header.mip_map_count == 0 {
            self.dds_zero_mip_field += 1;
        }
        match dds.decode() {
            Ok(img) => {
                *self.dds_by_format.entry(img.format.label()).or_insert(0) += 1;
                *self.dds_by_mips.entry(img.mip_levels).or_insert(0) += 1;
                *self
                    .dds_by_dimensions
                    .entry((img.width, img.height))
                    .or_insert(0) += 1;
                if img.pixels.len() != (img.width * img.height * 4) as usize {
                    self.failures.push((
                        path.to_path_buf(),
                        format!("pixel buffer is {} bytes", img.pixels.len()),
                    ));
                }
                if img.raw != bytes {
                    self.failures
                        .push((path.to_path_buf(), "raw payload was altered".to_string()));
                }
                if dds.total_surface_bytes().unwrap_or(0) < dds.payload.len() as u64 {
                    self.dds_payload_trailing += 1;
                }
            }
            Err(err) => self.failures.push((path.to_path_buf(), format!("{err}"))),
        }
    }

    fn tally_tga(&mut self, path: &Path, bytes: &[u8]) {
        self.files += 1;
        if has_v2_footer(bytes) {
            self.tga_with_footer += 1;
        }
        let parsed = Tga::parse(bytes);
        match parsed.and_then(|tga| tga.decode()) {
            Ok(img) => {
                if let Ok(tga) = Tga::parse(bytes) {
                    if tga.header.is_top_down() {
                        self.tga_top_down += 1;
                    }
                    if tga.header.descriptor & 0x0f != 0 {
                        self.tga_with_alpha += 1;
                    }
                }
                *self.tga_by_format.entry(img.format.label()).or_insert(0) += 1;
                *self
                    .tga_by_dimensions
                    .entry((img.width, img.height))
                    .or_insert(0) += 1;
                if img.pixels.len() != (img.width * img.height * 4) as usize {
                    self.failures.push((
                        path.to_path_buf(),
                        format!("pixel buffer is {} bytes", img.pixels.len()),
                    ));
                }
                if img.raw != bytes {
                    self.failures
                        .push((path.to_path_buf(), "raw payload was altered".to_string()));
                }
            }
            Err(err) => self.failures.push((path.to_path_buf(), format!("{err}"))),
        }
    }
}

fn report(title: &str, census: &Census) {
    println!("--- {title}: {} files", census.files);
    println!("  dds formats: {:?}", census.dds_by_format);
    println!("  dds mip levels: {:?}", census.dds_by_mips);
    println!("  dds dimensions: {:?}", census.dds_by_dimensions);
    println!(
        "  dds cube maps: {}, DDSX markers: {}, zero mip field: {}, payload trailing: {}",
        census.dds_cube_maps,
        census.dds_ddsx_markers,
        census.dds_zero_mip_field,
        census.dds_payload_trailing
    );
    println!("  tga formats: {:?}", census.tga_by_format);
    println!(
        "  tga dimensions: {} distinct, top-down: {}, footer: {}, alpha: {}",
        census.tga_by_dimensions.len(),
        census.tga_top_down,
        census.tga_with_footer,
        census.tga_with_alpha
    );
    println!("  failures: {}", census.failures.len());
    for (path, err) in census.failures.iter().take(10) {
        println!("    {}: {err}", path.display());
    }
}

#[test]
#[ignore = "heavy: decodes the texture corpus, over 1 min"]
fn texture_and_cursor_decode_completely() {
    let Some(root) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS unset or not a directory");
        return;
    };

    let texture = root.join("texture");
    let cursor = root.join("cursor");
    let mut census = Census::default();

    let dds_files = collect(&texture, "dds");
    let mut tga_files = collect(&texture, "tga");
    tga_files.extend(collect(&cursor, "tga"));
    tga_files.sort();

    for path in &dds_files {
        let bytes = std::fs::read(path).expect("readable");
        assert_eq!(detect(&bytes), Some(ImageFormat::Dds), "{}", path.display());
        census.tally_dds(path, &bytes);
    }
    for path in &tga_files {
        let bytes = std::fs::read(path).expect("readable");
        assert_eq!(detect(&bytes), Some(ImageFormat::Tga), "{}", path.display());
        census.tally_tga(path, &bytes);
    }

    report("texture + cursor", &census);
    assert_eq!(census.failures.len(), 0, "every texture decodes");
    assert_eq!(dds_files.len(), 4421, "the documented dds population");
    assert_eq!(tga_files.len(), 2200, "2,167 texture + 33 cursor");

    // The DXT-variant histogram the renderer needs.
    let formats = &census.dds_by_format;
    assert_eq!(formats.get("DXT1").copied().unwrap_or(0), 2531);
    assert_eq!(formats.get("DXT3").copied().unwrap_or(0), 1563);
    assert_eq!(formats.get("DXT5").copied().unwrap_or(0), 256);
    assert_eq!(formats.get("RGBA8").copied().unwrap_or(0), 71);
    assert_eq!(
        formats.values().sum::<usize>(),
        4421,
        "no variant outside the histogram"
    );

    // The mip census: 320 files declare `mipMapCount = 0` and carry one surface.
    assert_eq!(census.dds_zero_mip_field, 320);
    assert_eq!(census.dds_by_mips.get(&1).copied().unwrap_or(0), 320);
    assert_eq!(census.dds_by_mips.len(), 8, "mip counts 1,6,7,8,9,10,11,12");
    assert_eq!(
        census.dds_cube_maps, 2,
        "landscape_lake_cube.dds and water\\cube.dds"
    );
    assert_eq!(census.dds_ddsx_markers, 1223);

    // The dimension census: powers of two, 32 to 2048.
    let dimensions = &census.dds_by_dimensions;
    assert_eq!(dimensions.get(&(512, 512)).copied().unwrap_or(0), 2189);
    assert_eq!(dimensions.get(&(256, 256)).copied().unwrap_or(0), 1561);
    assert_eq!(dimensions.get(&(1024, 1024)).copied().unwrap_or(0), 407);
    assert_eq!(dimensions.len(), 7, "only powers of two are present");

    // Targa: true colour only, 32 or 24 bits. Descriptor 0x08 declares 8 alpha bits (2,169
    // 32-bit files), 0x28 additionally sets top-down (12), and 12 of the 19 24-bit files
    // carry a misleading 0x08 with no alpha byte at all.
    assert_eq!(
        census.tga_by_format.get("BGRA8").copied().unwrap_or(0),
        2181
    );
    assert_eq!(census.tga_by_format.get("BGR8").copied().unwrap_or(0), 19);
    assert_eq!(census.tga_with_footer, 2172, "2,172 v2 footers");
    assert_eq!(census.tga_top_down, 12, "descriptor 0x28");
    assert_eq!(census.tga_with_alpha, 2193, "descriptor 0x08 and 0x28");
}

#[test]
#[ignore = "heavy: decodes every corpus texture, about 1 min"]
fn whole_corpus_textures_decode() {
    let Some(root) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS unset or not a directory");
        return;
    };
    let mut census = Census::default();
    for path in collect(&root, "dds") {
        let bytes = std::fs::read(&path).expect("readable");
        census.tally_dds(&path, &bytes);
    }
    for path in collect(&root, "tga") {
        let bytes = std::fs::read(&path).expect("readable");
        census.tally_tga(&path, &bytes);
    }
    report("whole corpus", &census);
    assert_eq!(census.failures.len(), 0, "every texture decodes");
    assert_eq!(
        census.dds_by_format.values().sum::<usize>(),
        4421,
        "the manifest's dds population"
    );
    assert_eq!(
        census.tga_by_format.values().sum::<usize>(),
        2207,
        "the manifest's tga population, including the 7 editor height maps"
    );
}

/// The census gate, shown to fail: a corrupted copy of a real file is refused, so "zero
/// failures" means something (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[test]
fn census_gate_fails_on_seeded_bad_input() {
    let Some(root) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS unset or not a directory");
        return;
    };
    let texture = root.join("texture");
    let dds_files = collect(&texture, "dds");
    let tga_files = collect(&texture, "tga");
    let (dds, tga) = (&dds_files[0], &tga_files[0]);

    // A truncated DDS header.
    let bytes = std::fs::read(dds).expect("readable");
    let truncated = &bytes[..64];
    assert!(
        sf_image::decode_dds(truncated).is_err(),
        "truncated dds refused"
    );

    // A corrupted DDS magic.
    let mut corrupt = bytes.clone();
    corrupt[0] ^= 0xFF;
    assert!(sf_image::decode_dds(&corrupt).is_err(), "bad magic refused");

    // A truncated TGA (its pixel data cut short).
    let bytes = std::fs::read(tga).expect("readable");
    let truncated = &bytes[..bytes.len() / 2];
    assert!(
        sf_image::decode_tga(truncated).is_err(),
        "truncated tga refused"
    );

    // A TGA header pointing at a family we refuse.
    let mut corrupt = bytes.clone();
    corrupt[2] = 1; // colour mapped
    assert!(sf_image::decode_tga(&corrupt).is_err(), "refused by family");

    // And the untouched files still decode, so the gate is not merely always-failing.
    assert!(
        sf_image::decode_tga(&bytes).is_ok(),
        "the original tga decodes"
    );
}

/// The block-compressed form (RENDER-01-22): every BC1/BC2/BC3 file slices into its own mip
/// surfaces, the mip-0 decode is the decode path's own texels, and an opaque block texture is
/// smaller than the same file decoded — the fact the native upload path trades on. The 71
/// uncompressed DDS and the two cube maps are refused, as they must be (they have no block
/// form the GPU samples here).
#[test]
#[ignore = "heavy: decodes every BC texture twice, minutes"]
fn every_bc_file_slices_into_blocks_and_decodes_the_same_texels() {
    let Some(root) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS unset or not a directory");
        return;
    };
    let dds_files = collect(&root.join("texture"), "dds");
    if dds_files.is_empty() {
        println!("skip: no texture dds files");
        return;
    }
    let mut native = 0usize;
    let mut refused = 0usize;
    let mut opaque_smaller = 0usize;
    let mut opaque_checked = 0usize;
    for path in &dds_files {
        let bytes = std::fs::read(path).expect("readable");
        let dds = Dds::parse(&bytes).expect("the container parses");
        match sf_image::BlockImage::from_dds(&dds) {
            Ok(blocks) => {
                native += 1;
                assert_eq!(
                    blocks.levels.len() as u32,
                    dds.header.mip_levels(),
                    "{}: one surface per declared level",
                    path.display()
                );
                for (level, surface) in blocks.levels.iter().enumerate() {
                    let (w, h) = dds.mip_dimensions(level as u32).expect("level in range");
                    assert_eq!(
                        (surface.width, surface.height),
                        (w, h),
                        "{} level {level}",
                        path.display()
                    );
                    let want = sf_image::blocks::surface_bytes(w, h, blocks.format)
                        .expect("a representable surface");
                    assert_eq!(
                        surface.data.len(),
                        want,
                        "{} level {level} block bytes",
                        path.display()
                    );
                }
                let from_blocks = blocks.decode_mip0().expect("the blocks decode");
                let decoded = dds.decode().expect("the container decodes");
                assert_eq!(
                    from_blocks.pixels,
                    decoded.pixels,
                    "{}: the block decode is the decode path's texels",
                    path.display()
                );
                if blocks.alpha.is_fully_opaque() {
                    opaque_checked += 1;
                    let rgba8 = decoded.width as usize * decoded.height as usize * 4;
                    if blocks.bytes() < rgba8 {
                        opaque_smaller += 1;
                    }
                }
            }
            Err(_) => {
                refused += 1;
                // Only the containers with no block form may be refused.
                let format = dds.pixel_format().expect("a known pixel format");
                assert!(
                    !format.is_block_compressed() || dds.header.is_cube_map(),
                    "{}: a plain block format was refused",
                    path.display()
                );
            }
        }
    }
    println!(
        "block form: {native} native, {refused} refused (uncompressed + cube maps); \
         {opaque_smaller}/{opaque_checked} opaque textures smaller than RGBA8"
    );
    assert_eq!(native + refused, dds_files.len());
    assert!(native > 4_000, "the BC population ({native}) is the bulk");
    assert!(refused < 100, "only the uncompressed and cube files refuse");
    assert!(
        opaque_checked > 2_000 && opaque_smaller == opaque_checked,
        "every opaque block texture is smaller than its RGBA8 decode"
    );
}
