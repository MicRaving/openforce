// SPDX-License-Identifier: GPL-3.0-or-later
//! Play a streaming music cue through the real front and capture it, and print the music census
//! the shipped scripts define — the measurement behind `evidence/wave-r-12-audio.md`.
//!
//! Read-only on the installation. The WAV and its metadata sidecar are written to `--out`
//! (default: the system temp directory), never into the repository.
//!
//! ```text
//! cargo run -p sf-audio --example music_stream -- \
//!     [--corpus <root>] [--cue <stem>] [--out <dir>]
//! ```
//!
//! * `--corpus` defaults to `%SPELLFORCE_CORPUS%`, then `game_data\unpacked`.
//! * `--cue` defaults to `spellforce` — the base-game main-menu track
//!   (`SndTracks.lua:47`, `SndAddTrack{Id = 5, File = "spellforce.mp3", Type = "MainMenu"}`).
//! * The capture renders at the cue's own decoded shape, so it is the decoder's PCM (the exact
//!   path); the sidecar records that as `exact: true`.

use std::path::PathBuf;

use sf_audio::stream::{
    default_plan, ms, FirstPick, MusicEvent, ScriptFlags, SelectionInput, StreamLibrary,
};
use sf_audio::{capture, cue_candidates, decode, BattleSounds, CueKind, OutputFormat};
use sf_io::vfs::Vfs;

const TRACK_LIST: &str = "script/sndtracks.lua";
const TRANSITIONS: &str = "script/sndtracktransitions.lua";
/// `SndTracks.lua:328-330`: the arena domination track, whose `arena.mp3 → arena.mp3`
/// self-transition (`SndTrackTransitions.lua:81-91`) is the worked loop example.
const ARENA_TRACK: u32 = 240;
/// The base-game main-menu track (`SndTracks.lua:47`).
const MAIN_MENU_TRACK: u32 = 5;

fn corpus_root() -> Option<PathBuf> {
    if let Some(arg) = arg("--corpus") {
        let p = PathBuf::from(arg);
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

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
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
    println!("music census over {}", root.display());

    // Read the scripts **before** any archive is mounted: the archives carry the *compiled*
    // scripts, and the declarative source is the loose tree's (the GPL release's twin).
    let (Ok(track_bytes), Ok(trans_bytes)) =
        (vfs.read_virtual(TRACK_LIST), vfs.read_virtual(TRANSITIONS))
    else {
        println!("skip: no {TRACK_LIST} / {TRANSITIONS} in the corpus");
        return;
    };
    let track_text = String::from_utf8_lossy(&track_bytes).into_owned();
    let trans_text = String::from_utf8_lossy(&trans_bytes).into_owned();

    // With `--pak`, the archives are mounted *over* the loose tree, so the cue resolves and reads
    // out of the shipped archive — the shipping view (`Vfs` precedence: the later mount wins).
    if let Some(pak_dir) = arg("--pak") {
        match sf_audio::mount_pak_indices(&mut vfs, std::path::Path::new(&pak_dir)) {
            Ok(mount) => println!(
                "  + archives: {} archives, {} entries, {} bytes of name tables read, {} skipped",
                mount.archives,
                mount.entries,
                mount.bytes_read,
                mount.skipped.len()
            ),
            Err(e) => println!("  pak index mount failed: {e}"),
        }
    }

    let library =
        match StreamLibrary::from_scripts(&track_text, &trans_text, ScriptFlags::platinum()) {
            Ok(l) => l,
            Err(e) => {
                println!("could not parse the track list: {e}");
                return;
            }
        };

    let ids: Vec<u32> = (0..=300u32)
        .filter(|id| library.track(*id).is_some())
        .collect();
    let loops = ids.iter().filter(|id| library.is_loop(**id)).count();
    println!(
        "  track list: {} tracks, {} types, {} transitions; {} of {} tracks repeat by a \
         self-transition",
        library.track_count(),
        library.type_count(),
        library.transitions().len(),
        loops,
        ids.len()
    );
    let types: Vec<String> = [
        "Movie",
        "MainMenu",
        "PlatformOpener",
        "PlatformPlain",
        "LocationOpener",
        "LocationLoop",
        "Combat",
        "Death",
        "Battle",
        "Night",
        "DominationOpener",
        "DominationLoop",
    ]
    .iter()
    .filter_map(|name| {
        library
            .track_type(name)
            .map(|t| format!("{}={}", t.name, t.priority))
    })
    .collect();
    println!("  types (priority): {}", types.join(" "));

    for id in [200u32, 111, MAIN_MENU_TRACK, 17, 205, 33] {
        if let Some(track) = library.track(id) {
            println!(
                "  track {id}: {} type {} volume {} loop {}",
                track.virtual_path(),
                track.track_type,
                track.volume,
                library.is_loop(id)
            );
        }
    }

    // The map the capture is for: 000_Greyfell, the prologue (`SndTracks.lua:566`).
    let map = r"map\Campaign\000_Greyfell.map";
    if let Some(plain) = library.plain_for(map) {
        println!(
            "  plain for {map}: opener {:?} plain {:?} waits_for_cutscene {}",
            plain.opener_id, plain.plain_id, plain.opener_waits_for_cutscene
        );
    }

    // The selection rule on a game-running, noon, non-combat frame.
    let input = SelectionInput {
        game_running: true,
        bink_running: false,
        avatar_dead: false,
        plain_music: true,
        platform_time: 0.5,
        map: Some(map),
        region: None,
        current_track: None,
        combat_track: None,
        events: &[MusicEvent::PlatformEntered],
    };
    let mut pick = FirstPick;
    let selection = library.select(&input, 0, None, &mut pick);
    println!(
        "  selection (in game, noon, platform entered): track {:?} reason {:?} interrupts {}",
        selection.track, selection.reason, selection.interrupts
    );

    // The arena self-transition, planned end to end: this is what "looping" is in this data.
    if let Some(transition) = library.loop_transition(ARENA_TRACK) {
        let track = library.track(ARENA_TRACK);
        let length_ms = 2_551_000; // arena.mp3's length is the track's own business; a nominal value
        let plan = transition.plan(0, 0, length_ms, track.map(|t| t.volume).unwrap_or(1.0));
        println!(
            "  arena loop: matched {} start_at {} ms, skip_to {} ms, next_transition {} ms, {} fades",
            plan.matched,
            plan.start_at_ms,
            plan.skip_to_ms,
            plan.next_transition_ms,
            plan.fades.len()
        );
        if let Some(effect) = transition.effects.first() {
            println!(
                "    first effect {:?} start {} ms (ms(0,54,800) = {} ms)",
                effect.kind,
                effect.start_ms,
                ms(0, 54, 800)
            );
        }
    }
    let no_entry = default_plan(0, 30_000, 60_000, 1.0);
    println!(
        "  no-transition fallback: start_at {} ms, next_transition {} ms (gap {} ms)",
        no_entry.start_at_ms,
        no_entry.next_transition_ms,
        sf_audio::stream::DEFAULT_GAP_MS
    );

    let cue = arg("--cue").unwrap_or_else(|| "spellforce".to_string());
    let battle = BattleSounds::empty();
    let candidates = cue_candidates(CueKind::Stream, &cue, &battle);
    println!("  stream cue '{cue}' candidates: {}", candidates.join(", "));
    let resolved = match sf_audio::resolve_cue(&vfs, CueKind::Stream, &cue, &battle) {
        Ok(r) => r,
        Err(e) => {
            println!("  {e}");
            return;
        }
    };
    println!(
        "  resolved: {} (mount {:?}, stored {:?} B)",
        resolved.virtual_path, resolved.mount_id, resolved.stored_len
    );
    let bytes = match sf_audio::read_cue(&vfs, CueKind::Stream, &cue, &battle) {
        Ok(b) => b,
        Err(e) => {
            println!("  {e}");
            return;
        }
    };
    let audio = match decode::decode(&bytes) {
        Ok(a) => a,
        Err(e) => {
            println!("  decode failed: {e}");
            return;
        }
    };
    let format = match OutputFormat::of(&audio) {
        Ok(f) => f,
        Err(e) => {
            println!("  {e}");
            return;
        }
    };
    let captured = match capture::capture(&audio, format, None, None, Default::default()) {
        Ok(c) => c,
        Err(e) => {
            println!("  capture failed: {e}");
            return;
        }
    };

    let out_dir = arg("--out")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        println!("  could not create {}: {e}", out_dir.display());
        return;
    }
    let stem = cue.replace(['\\', '/'], "_");
    let wav_path = out_dir.join(format!("{stem}.wav"));
    let json_path = out_dir.join(format!("{stem}.json"));
    if let Err(e) = std::fs::write(&wav_path, &captured.wav) {
        println!("  could not write {}: {e}", wav_path.display());
        return;
    }

    let loops_self = library.is_file_loop(&resolved.virtual_path);
    let sidecar = format!(
        concat!(
            "{{\n",
            "  \"cue\": \"{cue}\",\n",
            "  \"cue_kind\": \"stream\",\n",
            "  \"virtual_path\": \"{path}\",\n",
            "  \"read_bytes\": {stored},\n",
            "  \"decoded\": {{ \"format\": \"{fmt}\", \"sample_rate\": {rate}, \"channels\": {ch}, ",
            "\"frames\": {frames}, \"skipped_bytes\": {skipped} }},\n",
            "  \"output\": {{ \"sample_rate\": {orate}, \"channels\": {och}, \"frames\": {oframes}, ",
            "\"pcm_hash\": {hash} }},\n",
            "  \"exact\": {exact},\n",
            "  \"loop\": {loops_self},\n",
            "  \"engine\": {{ \"track_list\": \"script/SndTracks.lua\", ",
            "\"transitions\": \"script/SndTrackTransitions.lua\", ",
            "\"transition_lead_ms\": {lead}, \"source\": \"music_stream example\" }}\n",
            "}}\n"
        ),
        cue = cue,
        path = resolved.virtual_path,
        stored = bytes.len(),
        fmt = audio.format.label(),
        rate = audio.sample_rate,
        ch = audio.channels,
        frames = audio.frames,
        skipped = audio.skipped_bytes,
        orate = captured.format.sample_rate,
        och = captured.format.channels,
        oframes = captured.frames,
        hash = format_args!("{}", captured.pcm_hash),
        exact = captured.report.is_exact(),
        loops_self = loops_self,
        lead = sf_audio::stream::TRANSITION_LEAD_MS,
    );
    if let Err(e) = std::fs::write(&json_path, sidecar) {
        println!("  could not write {}: {e}", json_path.display());
        return;
    }
    println!(
        "  captured {} frames at {} -> {} (+ {})",
        captured.frames,
        captured.format.label(),
        wav_path.display(),
        json_path.display()
    );
}
