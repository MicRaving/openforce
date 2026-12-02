// SPDX-License-Identifier: GPL-3.0-or-later
//! The speech banks, the language rule and the PC class (WP-12 T12.3, `docs/PARITY.md` §4).
//!
//! The bank paths and the language rule are the shipped data's; these tests pin them against the
//! corpus and give every check a negative control. Corpus tests **skip** when the corpus is
//! absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_audio::speech::{
    bank_counts, census_pc, census_pc_answers, language_banks, npc_tags, pc_answers, pc_tags,
    resolve_speech, resolve_speech_relaxed, AnswerVoice, LangId, Language, PcAnswer, SpeechBank,
};
use sf_audio::{BattleSounds, CueKind};
use sf_io::vfs::Vfs;

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

fn mount(root: &Path) -> Vfs {
    let mut vfs = Vfs::new();
    vfs.add_directory("", root).expect("mount the corpus");
    vfs
}

/// The four banks exist where the shipped layout puts them, and the counts are real counts.
#[test]
fn the_banks_are_where_the_shipped_layout_puts_them() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let counts = bank_counts(&vfs);
    let get = |bank: SpeechBank| {
        counts
            .iter()
            .find(|c| c.bank == bank)
            .map(|c| c.files)
            .unwrap_or(0)
    };
    println!(
        "banks: npc={} female={} male={} messages={}",
        get(SpeechBank::Npc),
        get(SpeechBank::PcFemale),
        get(SpeechBank::PcMale),
        get(SpeechBank::Messages)
    );
    // The loose tree on this machine: 6266 / 2367 / 2371 / 1230.
    assert!(get(SpeechBank::Npc) > 6_000, "the NPC bank ships");
    assert!(
        get(SpeechBank::PcFemale) > 2_300,
        "the female PC bank ships"
    );
    assert!(get(SpeechBank::PcMale) > 2_300, "the male PC bank ships");
    assert_eq!(get(SpeechBank::Messages), 1_230, "the messages bank ships");

    // The negative control: a mount that carries nothing reports 0 for every bank, so the
    // instrument is not an always-yes.
    let empty = Vfs::new();
    for count in bank_counts(&empty) {
        assert_eq!(
            count.files,
            0,
            "{} must be 0 on an empty mount",
            count.bank.label()
        );
    }
}

/// The language is an index, not a path component: `langid.lua` names it, and no bank directory
/// is named after one.
#[test]
fn the_language_rule_is_an_index_and_not_a_path_component() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);

    // Positive: the shipped `langid.lua` reads as English.
    let langid = LangId::from_mount(&vfs).expect("the corpus carries sound/speech/langid.lua");
    assert_eq!(langid.client_language, Language::English);
    assert_eq!(langid.client_language.index(), 1);
    assert_eq!(langid.client_language.tag(), "eng");

    // The check that can fail: every language-named directory is empty. If a corpus ever grew
    // `sound/speech/fra/`, this number would move instead of hiding.
    let langs = language_banks(&vfs);
    assert_eq!(langs.len(), Language::ALL.len());
    for (language, files) in &langs {
        println!("  language {}: {} files", language.tag(), files);
        assert_eq!(
            *files,
            0,
            "no bank is named after language {} ({}); the speech path carries no language",
            language.tag(),
            language.index()
        );
    }

    // Negative: an index no engine slot covers is refused, not defaulted. Slots 5 (Russian)
    // and 6 (Polish) are the 1.61 additions and read like the other five (0x00AFECE0).
    assert_eq!(Language::from_index(5), Some(Language::Russian));
    assert_eq!(Language::from_index(6), Some(Language::Polish));
    assert_eq!(
        LangId::parse("ClientLanguage = 5").unwrap().client_language,
        Language::Russian
    );
    assert_eq!(
        LangId::parse("ClientLanguage = 6").unwrap().client_language,
        Language::Polish
    );
    assert_eq!(Language::from_index(7), None);
    assert!(LangId::parse("ClientLanguage = 7").is_err());
    assert!(LangId::parse("LangId = { }").is_err());
}

/// The PC class resolves in the PC banks and **not** under the NPC rule — the class distinction
/// that takes the class from 0 to most of its tags.
#[test]
fn the_pc_class_resolves_in_the_pc_banks_and_not_under_the_npc_rule() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);

    let female = resolve_speech(&vfs, SpeechBank::PcFemale, "darius001PC").expect("female bank");
    assert_eq!(female.virtual_path, "sound/speech/female/darius001pc.mp3");
    let male = resolve_speech(&vfs, SpeechBank::PcMale, "darius001PC").expect("male bank");
    assert_eq!(male.virtual_path, "sound/speech/male/darius001pc.mp3");

    // The NPC line of the same speaker lives under the root, not the bank.
    let npc = resolve_speech(&vfs, SpeechBank::Npc, "darius001").expect("npc");
    assert_eq!(npc.virtual_path, "sound/speech/darius001.mp3");

    // The negative control for the class rule: the **NPC** cue kind does not find the PC tag, so
    // the two classes are genuinely different rules and not one rule with a fallback.
    let battle = BattleSounds::empty();
    assert!(
        sf_audio::resolve_cue(&vfs, CueKind::Speech, "darius001PC", &battle).is_err(),
        "the NPC speech rule must not resolve a PC tag"
    );
    // …and the new kind does, which is what the 2,174-of-2,786 census measures.
    assert!(sf_audio::resolve_cue(&vfs, CueKind::SpeechPc, "darius001PC", &battle).is_ok());
}

/// A PC tag with no recording is a clean refusal that names both banks.
#[test]
fn a_pc_tag_with_no_recording_is_refused_with_both_banks() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    // An object's answer (`Answer{Tag = "altar001PC"}`) — the player's reply was never recorded
    // for every interactable, and these are part of the 612-tag miss population.
    let err =
        resolve_speech(&vfs, SpeechBank::PcFemale, "altar001PC").expect_err("nothing ships that");
    let text = err.to_string();
    assert!(text.contains("altar001PC"), "names the tag: {text}");
    assert!(
        text.contains("female"),
        "names the female candidate: {text}"
    );
    // The refusal of the PC cue kind names **both** banks, because that is the rule.
    let battle = BattleSounds::empty();
    let both = sf_audio::resolve_cue(&vfs, CueKind::SpeechPc, "altar001PC", &battle)
        .expect_err("nothing ships that");
    let both_text = both.to_string();
    assert!(both_text.contains("sound/speech/female/altar001pc.mp3"));
    assert!(both_text.contains("sound/speech/male/altar001pc.mp3"));
    // An empty tag is refused before any lookup.
    assert!(resolve_speech(&vfs, SpeechBank::PcFemale, "   ").is_err());
}

/// The PC census, with its denominator, its population, and a real miss population.
#[test]
fn the_pc_census_reports_its_denominator_and_has_a_miss_population() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);

    // The population: every non-empty `Answer`/`OfferAnswer` tag of every shipped dialogue
    // script, deduplicated. Bounded so the test stays a test.
    const MAX_SCRIPTS: usize = 20_000;
    let mut pc: BTreeSet<String> = BTreeSet::new();
    let mut npc: BTreeSet<String> = BTreeSet::new();
    let mut scripts = 0usize;
    for key in vfs.keys() {
        if scripts >= MAX_SCRIPTS {
            break;
        }
        if !key.ends_with(".lua") || !(key.starts_with("script/") || key.starts_with("object/")) {
            continue;
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        scripts += 1;
        if let Ok(tags) = pc_tags(&text) {
            pc.extend(tags);
        }
        if let Ok(tags) = npc_tags(&text) {
            npc.extend(tags);
        }
    }
    assert!(
        scripts > 5_000,
        "the corpus carries the dialogue scripts: {scripts}"
    );
    let pc_list: Vec<String> = pc.iter().cloned().collect();
    assert!(
        pc_list.len() > 2_000,
        "the PC class has a real population: {}",
        pc_list.len()
    );

    let census = census_pc(&vfs, &pc_list);
    println!("PC CENSUS: {}", census.summary());
    println!(
        "  population: {} distinct tags over {scripts} scripts",
        census.total
    );
    assert_eq!(census.total, pc_list.len());
    assert!(
        census.fraction() > 0.5,
        "most PC tags resolve in a bank: {}",
        census.summary()
    );
    // The negative control: the instrument has real misses, so it is not an always-yes.
    assert!(
        !census.misses.is_empty(),
        "the census has a real miss population: {}",
        census.summary()
    );

    // The class control: the same tags under the NPC rule resolve **none** — the whole point of
    // the bank. If this ever became nonzero, the two rules would have merged.
    let npc_rule_on_pc = pc_list
        .iter()
        .filter(|tag| resolve_speech(&vfs, SpeechBank::Npc, tag).is_ok())
        .count();
    assert_eq!(
        npc_rule_on_pc, 0,
        "no PC tag resolves under the NPC rule on this corpus"
    );

    // The NPC class itself is the control group: it resolves under the NPC rule.
    let npc_list: Vec<String> = npc.iter().cloned().collect();
    let npc_resolved = npc_list
        .iter()
        .filter(|tag| resolve_speech(&vfs, SpeechBank::Npc, tag).is_ok())
        .count();
    println!(
        "NPC CONTROL: {npc_resolved} of {} distinct `Say` tags resolve in sound/speech/",
        npc_list.len()
    );
    assert!(
        npc_resolved * 2 > npc_list.len(),
        "most NPC tags resolve: {npc_resolved}/{}",
        npc_list.len()
    );
}

/// The aliases are the two witnessed tag irregularities and nothing else: they resolve eight
/// spoken tags (five player-character ones, and the NPC class also has the map-separator form) and
/// **never** move a tag the exact rule already resolves.
#[test]
fn the_alias_rule_never_moves_a_tag_the_exact_rule_resolves() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let answers = pc_answer_population(&vfs);

    let mut exact = 0usize;
    let mut moved = Vec::new();
    let mut alias_only = Vec::new();
    for answer in &answers {
        if !answer.voice.is_voiced() {
            continue;
        }
        let Ok(direct) = resolve_speech(&vfs, SpeechBank::PcFemale, &answer.tag) else {
            let relaxed = resolve_speech_relaxed(&vfs, SpeechBank::PcFemale, &answer.tag)
                .or_else(|_| resolve_speech_relaxed(&vfs, SpeechBank::PcMale, &answer.tag));
            if let Ok(served) = relaxed {
                alias_only.push(served.virtual_path);
            }
            continue;
        };
        let Ok(relaxed) = resolve_speech_relaxed(&vfs, SpeechBank::PcFemale, &answer.tag) else {
            moved.push(answer.tag.clone());
            continue;
        };
        assert_eq!(
            direct.virtual_path, relaxed.virtual_path,
            "'{}' must keep its exact recording",
            answer.tag
        );
        exact += 1;
    }
    println!("alias-only: {alias_only:?}");
    assert_eq!(
        exact, 2_173,
        "the exact rule resolves these and is unchanged"
    );
    assert!(moved.is_empty(), "nothing loses its recording: {moved:?}");
    assert_eq!(
        alias_only,
        vec![
            "sound/speech/female/uriasp209_002pc.mp3".to_string(),
            "sound/speech/female/uriasp209_005pc.mp3".to_string(),
            "sound/speech/female/uriasp209_007pc.mp3".to_string(),
            "sound/speech/female/uriasp209_008pc.mp3".to_string(),
            "sound/speech/female/sickhermit010pc.mp3".to_string(),
        ],
        "the five witnesses of the two irregularities"
    );

    // The negative control: an alias is a candidate, not a wildcard. A tag that shares the shape of
    // a witness but has no recording resolves nowhere, both ways.
    assert!(resolve_speech(&vfs, SpeechBank::PcFemale, "Urias209_001PC").is_err());
    assert!(resolve_speech_relaxed(&vfs, SpeechBank::PcFemale, "Urias209_001PC").is_err());
    assert!(resolve_speech_relaxed(&vfs, SpeechBank::PcFemale, "sickHermit999").is_err());
    assert!(resolve_speech_relaxed(&vfs, SpeechBank::PcFemale, "   ").is_err());
}

/// The banks resolve through the **shipped archives** too, and the mount costs megabytes instead
/// of the corpus's gigabytes.
#[test]
fn the_shipped_archives_are_indexed_by_name_table_alone_and_serve_a_bank() {
    let Some(pak_dir) = install_pak_dir() else {
        println!("skip: no installation's pak directory");
        return;
    };
    let mut vfs = Vfs::new();
    let mount = sf_audio::mount_pak_indices(&mut vfs, &pak_dir).expect("the pak directory reads");
    println!(
        "PAK INDEX MOUNT: {} archives, {} entries, {} bytes read, {} skipped",
        mount.archives,
        mount.entries,
        mount.bytes_read,
        mount.skipped.len()
    );
    assert!(mount.skipped.is_empty(), "{:?}", mount.skipped);
    assert_eq!(mount.archives, 23, "the main-game corpus is 23 archives");
    assert_eq!(mount.entries, 59_587, "and 59,587 entries");

    // The affordability claim, with teeth: the payloads are a thousand times the name tables.
    let payload_bytes: u64 = std::fs::read_dir(&pak_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .map(|x| x.eq_ignore_ascii_case("pak"))
                        .unwrap_or(false)
                })
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0);
    println!("  archives hold {payload_bytes} bytes of payload");
    assert!(payload_bytes > 3_000_000_000, "the corpus is ~3.17 GB");
    assert!(
        mount.bytes_read.saturating_mul(1_000) < payload_bytes,
        "the index reads at least 1000x less than a full mount: {} vs {payload_bytes}",
        mount.bytes_read
    );

    // The shipped layout's banks, over the archives rather than the loose tree.
    for count in bank_counts(&vfs) {
        println!(
            "  pak bank {:<10} {:>6} files",
            count.bank.label(),
            count.files
        );
    }
    let female = bank_counts(&vfs)
        .iter()
        .find(|c| c.bank == SpeechBank::PcFemale)
        .map(|c| c.files)
        .unwrap_or(0);
    assert_eq!(female, 2_367, "the shipped female PC bank");

    // A PAK-backed **read**: the entry resolves and its bytes decode — the index carries absolute
    // offsets, so the read seeks into the archive exactly as a full mount does.
    let audio = sf_audio::load_cue_mounted(
        &vfs,
        CueKind::SpeechPc,
        "darius001PC",
        &BattleSounds::empty(),
    )
    .expect("the shipped PC recording decodes out of the archive");
    assert!(audio.frames > 0);
    println!(
        "  darius001PC out of the PAK: {} frames, {} Hz, {} ch, {} skipped bytes",
        audio.frames, audio.sample_rate, audio.channels, audio.skipped_bytes
    );

    // The negative control: a directory of garbage is skipped, not mounted.
    let scratch = std::env::temp_dir().join(format!("sf-audio-pak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("create scratch");
    std::fs::write(scratch.join("bogus.pak"), b"not an archive").expect("write");
    let mut bad = Vfs::new();
    let mount = sf_audio::mount_pak_indices(&mut bad, &scratch).expect("scan");
    assert_eq!(mount.archives, 0);
    assert_eq!(mount.skipped.len(), 1, "the bogus archive is recorded");
    let _ = std::fs::remove_dir_all(&scratch);
}

/// `%SPELLFORCE_INSTALL%\pak` when the install is present, else the tree this repository carries.
fn install_pak_dir() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .map(|p| p.join("pak"))
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\gamefiles_shard\pak");
    known.is_dir().then(|| known.to_path_buf())
}

/// The PC answer population over every shipped dialogue script, one entry per distinct tag, merged
/// with the same rule [`pc_answers`] uses inside one script.
fn pc_answer_population(vfs: &Vfs) -> Vec<PcAnswer> {
    const MAX_SCRIPTS: usize = 20_000;
    let mut by_tag: std::collections::BTreeMap<String, AnswerVoice> =
        std::collections::BTreeMap::new();
    let mut scripts = 0usize;
    for key in vfs.keys() {
        if scripts >= MAX_SCRIPTS {
            break;
        }
        if !key.ends_with(".lua") || !(key.starts_with("script/") || key.starts_with("object/")) {
            continue;
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        scripts += 1;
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
    assert!(scripts > 5_000, "the corpus carries the scripts: {scripts}");
    by_tag
        .into_iter()
        .map(|(tag, voice)| PcAnswer { tag, voice })
        .collect()
}

/// The 612 misses are not a naming rule: 606 of them are answers that were never lines. The
/// classifier is corroborated on the **NPC** class, which it was not fitted to, and the exact rule
/// is left exactly where it was.
#[test]
fn the_pc_misses_are_stage_directions_and_not_a_naming_rule() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let answers = pc_answer_population(&vfs);

    let mut unvoiced = 0usize;
    let mut spoken = 0usize;
    for answer in &answers {
        if answer.voice.is_voiced() {
            spoken += 1;
        } else {
            unvoiced += 1;
        }
    }
    assert_eq!(answers.len(), 2_786, "the measured PC population");
    assert_eq!(spoken, 2_180, "the tags with something to say");
    assert_eq!(
        unvoiced, 606,
        "601 stage directions, 1 empty, 4 placeholders"
    );

    let census = census_pc_answers(&vfs, &answers);
    println!("PC ANSWERS: {}", census.summary());
    println!("  spoken misses: {:?}", census.spoken_misses);

    // The exact rule is untouched: 2,174 of 2,786, the figure the cue census quotes — 2,173 of
    // them spoken and one a `...` line that does have a recording.
    assert_eq!(census.spoken_exact, 2_173, "the exact rule's coverage");
    // Five spoken tags only an alias reaches, and two reach nothing at all.
    assert_eq!(census.spoken_alias, 5, "the two witnessed irregularities");
    assert_eq!(
        census.spoken_misses,
        vec![
            "bonealtarP101_017PC".to_string(),
            "bonealtarP101_047PC".to_string()
        ],
        "the two answers with text and no recording anywhere"
    );
    // The control: only **one** tag of the unvoiced class resolves (`flinkP204_042PC`, a `...`
    // line that does have a file), so the classifier is not a fitted partition of the miss list —
    // a real recording on a "not a line" answer shows here instead of hiding.
    assert_eq!(
        census.unvoiced_resolved, 1,
        "one placeholder has a recording, no stage direction or empty answer does"
    );

    // The residual: the two spoken misses are one script's crafting menu. `script\p101\n7514.lua`
    // carries 30 `OfferAnswer`s for the bone altar, 28 of them parenthetical; the two without
    // parentheses are the same kind of menu label, and **no `bonealtar*` recording exists at all**
    // — so the pair is the class test's known false positive, not a missing voice.
    let bonealtar: Vec<&PcAnswer> = answers
        .iter()
        .filter(|a| a.tag.to_lowercase().starts_with("bonealtar"))
        .collect();
    assert_eq!(
        bonealtar.len(),
        30,
        "the one crafting-menu script's answers"
    );
    assert_eq!(
        bonealtar
            .iter()
            .filter(|a| a.voice == AnswerVoice::StageDirection)
            .count(),
        28,
        "28 of the 30 carry the parentheses"
    );
    let bonealtar_spoken: Vec<&str> = bonealtar
        .iter()
        .filter(|a| a.voice.is_voiced())
        .map(|a| a.tag.as_str())
        .collect();
    assert_eq!(
        bonealtar_spoken,
        vec!["bonealtarP101_017PC", "bonealtarP101_047PC"],
        "and the two that do not are exactly the residual spoken misses"
    );
    for answer in &bonealtar {
        assert!(
            resolve_speech(&vfs, SpeechBank::PcFemale, &answer.tag).is_err(),
            "the altar has no voice at all: {}",
            answer.tag
        );
    }

    // The independent class: the same test on `Say` predicts that class's misses too. Of the
    // 1,022 parenthetical `Say` tags only ten resolve — diary pages and a reward line that really
    // are narrated. Counted per **tag** with the same merge rule as the PC population, so these
    // are the figures the module docs quote.
    let mut say_class: std::collections::BTreeMap<String, AnswerVoice> =
        std::collections::BTreeMap::new();
    for key in vfs.keys() {
        if !key.ends_with(".lua") || !(key.starts_with("script/") || key.starts_with("object/")) {
            continue;
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let Ok(calls) = sf_audio::declarative_calls(&text, sf_audio::ScriptFlags::platinum())
        else {
            continue;
        };
        for call in calls {
            if call.name != "Say" {
                continue;
            }
            let Some(tag) = call.fields.get("Tag").map(|t| t.trim()) else {
                continue;
            };
            if tag.is_empty() {
                continue;
            }
            let voice = call
                .fields
                .get("String")
                .map(|s| AnswerVoice::classify(s))
                .unwrap_or(AnswerVoice::Spoken);
            say_class
                .entry(tag.to_string())
                .and_modify(|seen| *seen = (*seen).min(voice))
                .or_insert(voice);
        }
    }
    let mut say_parenthetical = (0usize, 0usize);
    let mut say_spoken = (0usize, 0usize);
    for (tag, voice) in &say_class {
        let hit = u8::from(resolve_speech(&vfs, SpeechBank::Npc, tag).is_ok());
        if *voice == AnswerVoice::StageDirection {
            say_parenthetical = (
                say_parenthetical.0 + usize::from(hit),
                say_parenthetical.1 + 1,
            );
        } else if voice.is_voiced() {
            say_spoken = (say_spoken.0 + usize::from(hit), say_spoken.1 + 1);
        }
    }
    println!(
        "  Say class: {} tags, parenthetical {}/{} resolve, spoken {}/{} resolve",
        say_class.len(),
        say_parenthetical.0,
        say_parenthetical.1,
        say_spoken.0,
        say_spoken.1
    );
    // Exact, so the module docs cannot drift from the corpus: 5,564 distinct `Say` tags, of which
    // 1,022 are stage directions (10 resolve) and 4,534 are spoken (4,497 resolve).
    assert_eq!(say_class.len(), 5_564, "the control's tag population");
    assert_eq!(
        say_parenthetical,
        (10, 1_022),
        "1.0 % of parenthetical Say tags resolve"
    );
    assert_eq!(
        say_spoken,
        (4_497, 4_534),
        "99.2 % of spoken Say tags resolve"
    );
    assert!(
        say_parenthetical.1 > 500,
        "the control class has a population"
    );
    assert!(
        say_parenthetical.0 * 20 < say_parenthetical.1,
        "a stage direction is not a voice cue in the NPC class either: {}/{}",
        say_parenthetical.0,
        say_parenthetical.1
    );
    assert!(
        say_spoken.0 * 100 > say_spoken.1 * 98,
        "and a spoken Say nearly always resolves: {}/{}",
        say_spoken.0,
        say_spoken.1
    );
}
