// SPDX-License-Identifier: GPL-3.0-or-later
//! Print the cue-resolution census over a corpus root — the measurement behind
//! `evidence/wave-o-12-audio-cues.md`, runnable by anyone with an installation.
//!
//! Read-only: it mounts the tree, resolves the shipped cue references through the mount, and
//! prints the value / denominator / population. It writes nothing.
//!
//! ```text
//! cargo run -p sf-audio --example cue_census -- <corpus_root>
//! # <corpus_root> defaults to %SPELLFORCE_CORPUS%, then game_data\unpacked.
//! ```

use std::path::PathBuf;

use sf_audio::cues::{census_cues, census_population, BattleSounds};
use sf_io::vfs::Vfs;

fn corpus_root() -> Option<PathBuf> {
    let arg = std::env::args().nth(1).filter(|a| !a.is_empty());
    if let Some(a) = arg {
        let p = PathBuf::from(a);
        return p.is_dir().then_some(p);
    }
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then_some(known)
}

fn main() {
    let Some(root) = corpus_root() else {
        println!("skip: no corpus root (pass one as argv[1] or set SPELLFORCE_CORPUS)");
        return;
    };
    println!("cue census over {}", root.display());

    let mut vfs = Vfs::new();
    if let Err(e) = vfs.add_directory("", &root) {
        println!("could not mount {}: {e}", root.display());
        return;
    }
    // The population and the battle set are the library's, so this example and the test that
    // pins its number measure the same thing (`sf_audio::cues::census_population`).
    let population = census_population(&vfs);
    let battle = population.battle;
    match vfs.read_virtual("sound/speech/battle/sounds.txt") {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let from_file = BattleSounds::from_sounds_txt(&text);
            println!(
                "  battle set: {} stems from the directory, {} lines in sounds.txt, {} union",
                BattleSounds::from_mount(&vfs).len(),
                from_file.len(),
                battle.len()
            );
        }
        Err(e) => println!("  no battle sounds.txt: {e}"),
    }

    let refs = population.refs;
    if refs.is_empty() {
        println!("no cue references found under the mount");
        return;
    }
    let census = census_cues(&vfs, &refs, &battle);
    println!("{}", census.summary());
    println!(
        "  population: {} sample references (sounds.txt) + {} speech stems (sound/speech/*.mp3)",
        census.total - population.speech_refs,
        population.speech_refs
    );
    for (kind, name) in census.misses.iter().take(20) {
        println!("  miss: {} {name}", kind.label());
    }
}
