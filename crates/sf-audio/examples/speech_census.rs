// SPDX-License-Identifier: GPL-3.0-or-later
//! The speech census: the four shipped banks, the language rule, and the PC class — the
//! measurement behind `evidence/wave-r-12-audio.md`.
//!
//! Read-only; it writes nothing.
//!
//! ```text
//! cargo run -p sf-audio --example speech_census -- [--corpus <root>] [--pak <pak dir>]
//! ```
//!
//! * `--corpus` defaults to `%SPELLFORCE_CORPUS%`, then `game_data\unpacked`. It is the loose
//!   tree; the census over it is the cheap one.
//! * `--pak <dir>` additionally mounts every archive **by its name table** (`pak_index`), so the
//!   same census runs over the *shipped* layout for ~3 MB of reads instead of the corpus's
//!   3.17 GB. The two mounts are reported separately and never added together.

use std::collections::BTreeSet;
use std::path::PathBuf;

use sf_audio::speech::{
    bank_counts, census_pc, census_pc_answers, language_banks, npc_tags, pc_answers, pc_tags,
    resolve_speech, AnswerVoice, LangId, PcAnswer, SpeechBank,
};
use sf_io::vfs::Vfs;

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

fn corpus_root() -> Option<PathBuf> {
    if let Some(a) = arg("--corpus") {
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
        println!("skip: no corpus root (pass --corpus <dir> or set SPELLFORCE_CORPUS)");
        return;
    };
    let mut vfs = Vfs::new();
    if let Err(e) = vfs.add_directory("", &root) {
        println!("could not mount {}: {e}", root.display());
        return;
    }
    println!("speech census over the loose tree {}", root.display());
    report(&vfs, &root);

    if let Some(pak_dir) = arg("--pak") {
        let pak_dir = PathBuf::from(pak_dir);
        let mut pak_vfs = Vfs::new();
        match sf_audio::mount_pak_indices(&mut pak_vfs, &pak_dir) {
            Ok(mount) => {
                println!();
                println!(
                    "speech census over the SHIPPED archives {} (name tables only)",
                    pak_dir.display()
                );
                println!(
                    "  name-table mount: {} archives, {} entries, {} bytes read; {} skipped",
                    mount.archives,
                    mount.entries,
                    mount.bytes_read,
                    mount.skipped.len()
                );
                for (path, why) in mount.skipped.iter().take(5) {
                    println!("    skipped: {path}: {why}");
                }
                report(&pak_vfs, &pak_dir);
            }
            Err(e) => println!("  pak index mount failed: {e}"),
        }
    }
}

fn report(vfs: &Vfs, where_: &std::path::Path) {
    for count in bank_counts(vfs) {
        println!("  bank {:<10} {:>6} files", count.bank.label(), count.files);
    }
    match LangId::from_mount(vfs) {
        Ok(langid) => println!(
            "  langid.lua: ClientLanguage -> {} ({})",
            langid.client_language.tag(),
            language_where(langid.client_language)
        ),
        Err(e) => println!("  no langid.lua in this mount: {e}"),
    }
    let langs = language_banks(vfs);
    let named: Vec<String> = langs
        .iter()
        .map(|(l, n)| format!("{}={}", l.tag(), n))
        .collect();
    println!(
        "  files under a language-named directory: {}",
        named.join(" ")
    );

    // The dialogue tags, over every shipped script the mount carries.
    let keys = vfs.keys();
    let mut pc: BTreeSet<String> = BTreeSet::new();
    let mut npc: BTreeSet<String> = BTreeSet::new();
    let mut scripts = 0usize;
    let mut unreadable = 0usize;
    for key in &keys {
        if !key.ends_with(".lua") {
            continue;
        }
        let is_script = key.starts_with("script/") || key.starts_with("object/");
        if !is_script {
            continue;
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            unreadable += 1;
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        scripts += 1;
        if let Ok(tags) = pc_tags(&text) {
            for tag in tags {
                pc.insert(tag);
            }
        }
        if let Ok(tags) = npc_tags(&text) {
            for tag in tags {
                npc.insert(tag);
            }
        }
    }
    println!(
        "  {scripts} scripts read ({unreadable} unreadable) under {}",
        where_.display()
    );

    let pc_list: Vec<String> = pc.iter().cloned().collect();
    let census = census_pc(vfs, &pc_list);
    println!("  PC class: {}", census.summary());
    println!(
        "    population: {} distinct non-empty `Answer`/`OfferAnswer` tags",
        census.total
    );

    // The same population by what the answer *says*: a stage direction is not a voice cue, so the
    // naming rule's coverage has two denominators and they are never added together.
    let answers = pc_answer_population(vfs);
    let voices = census_pc_answers(vfs, &answers);
    println!("  PC answers: {}", voices.summary());
    for tag in &voices.spoken_misses {
        println!("    spoken miss: {tag}");
    }
    let mut npc_resolved = 0usize;
    for tag in &npc {
        if resolve_speech(vfs, SpeechBank::Npc, tag).is_ok() {
            npc_resolved += 1;
        }
    }
    println!(
        "  NPC class (control): {npc_resolved} of {} distinct non-empty `Say` tags resolve in \
         sound/speech/",
        npc.len()
    );
    // The two readings the earlier note compared: the NPC rule on the PC tags, and the PC bank.
    let npc_rule_on_pc = pc
        .iter()
        .filter(|tag| resolve_speech(vfs, SpeechBank::Npc, tag).is_ok())
        .count();
    println!(
        "  the same PC tags under the NPC rule (sound/speech/<tag>.mp3): {npc_rule_on_pc} of {}",
        pc.len()
    );
    for tag in census.misses.iter().take(10) {
        println!("    miss: {tag}");
    }
    if let Ok(resolved) = resolve_speech(vfs, SpeechBank::PcFemale, "darius001PC") {
        println!("  darius001PC -> {}", resolved.virtual_path);
    }
}

/// The PC answer population over the mount, one entry per distinct tag — the census the voice
/// classes are counted over.
fn pc_answer_population(vfs: &Vfs) -> Vec<PcAnswer> {
    let mut by_tag: std::collections::BTreeMap<String, AnswerVoice> =
        std::collections::BTreeMap::new();
    for key in vfs.keys() {
        if !key.ends_with(".lua") || !(key.starts_with("script/") || key.starts_with("object/")) {
            continue;
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let Ok(answers) = pc_answers(&text) else {
            continue;
        };
        for answer in answers {
            by_tag
                .entry(answer.tag)
                .and_modify(|voice| *voice = (*voice).min(answer.voice))
                .or_insert(answer.voice);
        }
    }
    by_tag
        .into_iter()
        .map(|(tag, voice)| PcAnswer { tag, voice })
        .collect()
}

fn language_where(language: sf_audio::Language) -> String {
    format!(
        "index {} of 0..=4 (0=ger,1=eng,2=fra,3=spa,4=ita)",
        language.index()
    )
}
