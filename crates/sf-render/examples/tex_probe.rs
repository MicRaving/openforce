// SPDX-License-Identifier: GPL-3.0-or-later
//! What a texture name answers, with the streaming load on and off (PERF-01-RAM's debugging
//! tool): `tex_probe <name> [name ...]` with `SPELLFORCE_INSTALL` set. Prints the texture's size,
//! format and whether it holds pixels, in each mode, and the bytes the streaming upload would
//! read for it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sf_render::Art;
use std::path::PathBuf;

fn main() {
    let install =
        PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    art.set_hd_textures(std::env::var("HD").is_ok_and(|v| v == "on" || v == "1"));
    for name in std::env::args().skip(1) {
        art.set_streaming(false);
        let plain = art.texture(&name);
        art.set_streaming(true);
        let streamed = art.texture(&name);
        let source = match art.source_bytes(&name) {
            Ok(sf_render::texture_source::Fetched::Raw(b)) => format!("raw {} B", b.len()),
            Ok(sf_render::texture_source::Fetched::Blocks(b)) => format!("blocks {} B", b.bytes()),
            Err(e) => format!("error {e}"),
        };
        let show = |t: &Option<sf_render::scene::TextureData>| match t {
            Some(t) => format!(
                "{}x{} {:?} pixels {}",
                t.width,
                t.height,
                t.pixel_format(),
                t.bytes()
            ),
            None => "none".to_string(),
        };
        println!(
            "{name}: plain [{}] streamed [{}] source [{source}]",
            show(&plain),
            show(&streamed)
        );
    }
}
