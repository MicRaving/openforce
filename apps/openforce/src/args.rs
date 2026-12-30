// SPDX-License-Identifier: GPL-3.0-or-later
//! A tiny argument parser for the game binary: `--key value`, `--flag`, and one optional
//! positional command. No external crate: the surface is small and an unknown option must be
//! **refused**, not ignored — a typo that silently runs with defaults is the defect the command
//! registry already refuses at its dispatch point (`docs/AGENT_SURFACE.md` §3).

use sf_render::{err, ErrorKind, R};
use std::collections::{BTreeMap, BTreeSet};

/// The options that take a value.
pub const VALUE_OPTIONS: &[&str] = &[
    "frames",
    "steps",
    "tick",
    "width",
    "height",
    "title",
    "map",
    "object-mesh",
    "object-texture",
    "figure-mesh",
    "figure-skin",
    "figure-skeleton",
    "figure-animation",
    "figure-texture",
    "terrain-texture",
    "texture-root",
    "run-dir",
    "dir",
    "out",
    "metadata",
    "spec",
    "install",
    "hero",
    "walk",
    "figure",
    "max-frames",
    "corpus",
    "talk-npc",
    "load",
    "save-dir",
    // The folders the save/load lists read besides the save root (`;`-separated): a scenario's
    // save fixture points them at copies of retail saves (kb-r63c, item 1).
    "save-sources",
    "save-at",
    "hud-shots",
    "scenario",
    "input",
    // The settings file to read and write (a lane's A/B; the shell already reads the value).
    "config",
    // The tuning file (round 47): the numbers under the options, `docs/CONFIG-REFERENCE.md`.
    "tuning",
    // A live playtest session: serve the scenario driver on a loopback address (`127.0.0.1:PORT`,
    // port 0 picks one) instead of reading a script file (`docs/TESTING.md`).
    "serve",
    // The warm runner's batch (`docs/TESTING.md`, "Warm runner"): a file naming the scenarios
    // this one process plays after `--scenario`'s own, one per line, each from the freshly loaded
    // world. `cargo xtask scenarios` writes it.
    "warm",
    // The folder of the game's log and crash files for this run (the default is `<exe>\logs`, the
    // openforce folder, with `%LOCALAPPDATA%\OpenForce\logs` only when that cannot be written;
    // `OPENFORCE_LOG_DIR` does the same). A scenario, `--serve` or smoke run writes no game log
    // unless one of the two is given.
    "log-dir",
    // Start the free game on this map stem at once (the editor's "Try on a skirmish map", EDT-04):
    // the free-game screen needs no click and the window is in the game.
    "freegame",
    // Start the full game on this map file at once (the editor's Play), skipping the menus: the
    // game's own load with the map's Lua scripts, the HUD and the in-game menu.
    "start-map",
    // Join a LAN host at start (MODREPO-01-149): boots, opens the LAN join screen, connects.
    "join-lan",
];

/// The options that are a bare flag.
pub const FLAG_OPTIONS: &[&str] = &[
    "headless",
    "placeholder",
    "help",
    "no-border-scroll",
    "smoke",
    "no-audio",
    "no-art",
    "autostart",
    "talk",
    "reload",
    "no-scripts",
    "loot",
    "feedback",
    "xp",
    "rts",
    "quests",
    "cast",
    "charwin",
    "shot",
    "cutscene",
    "effects",
    "stress",
    "no-intro",
    "realtime",
    // Round 47: no tuning file at all (`docs/CONFIG-REFERENCE.md` defaults).
    "no-tuning",
    // A new game starts the tutorial map as if the "Skip Prologue" box were unchecked
    // (`shell/options.rs` -> `ShellOptions::tutorial`, UI-01-41). The same dead read as the two
    // below, found by `every_option_the_code_reads_is_one_the_parser_accepts`.
    "tutorial",
    // The portal's cloaked map change is on in a normal start; this turns it off
    // (`shell/options.rs`, CAMPAIGN-01-20). Read there since round 41, never accepted here.
    "no-cloak",
    // Open the window borderless-fullscreen whatever the settings' window row says
    // (`shell/options.rs`); the settings file's own `Window.Mode` is the permanent way.
    "fullscreen",
    // A release exe has no console window of its own: this opens one (or uses the terminal it
    // was started from) and shows the log lines there too (`gamelog.rs`).
    "console",
    // The lighting lab: F11 opens the developer menu on its lighting rows (`docs/DEVMENU.md`).
    "devtweak",
];

/// The parsed command line.
#[derive(Clone, Debug, Default)]
pub struct Args {
    /// The first positional token, when it is a command (`sheet`).
    pub command: Option<String>,
    /// Remaining positional tokens (e.g. the sheet subcommand).
    pub positional: Vec<String>,
    values: BTreeMap<String, String>,
    flags: BTreeSet<String>,
}

impl Args {
    /// Parse `argv` (without the program name). An unknown option is refused.
    pub fn parse(argv: &[String]) -> R<Args> {
        let mut args = Args::default();
        let mut i = 0usize;
        while let Some(token) = argv.get(i) {
            i = i.saturating_add(1);
            let Some(rest) = token.strip_prefix("--") else {
                if args.command.is_none() {
                    args.command = Some(token.clone());
                } else {
                    args.positional.push(token.clone());
                }
                continue;
            };
            // `--key=value` or `--key value` or `--flag`.
            let (key, inline) = match rest.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (rest.to_string(), None),
            };
            if key == "version" {
                args.flags.insert(key);
                continue;
            }
            if FLAG_OPTIONS.contains(&key.as_str()) {
                if inline.is_some() {
                    return Err(err(
                        ErrorKind::Schema,
                        format!("--{key} is a flag and takes no value"),
                    ));
                }
                args.flags.insert(key);
                continue;
            }
            if !VALUE_OPTIONS.contains(&key.as_str()) {
                return Err(err(
                    ErrorKind::Schema,
                    format!(
                        "unknown option --{key}; known options: {}",
                        known_options().join(", ")
                    ),
                ));
            }
            let value = match inline {
                Some(v) => v,
                None => {
                    let next = argv.get(i).ok_or_else(|| {
                        err(
                            ErrorKind::Schema,
                            format!("--{key} needs a value (--{key} <value>)"),
                        )
                    })?;
                    i = i.saturating_add(1);
                    next.clone()
                }
            };
            args.values.insert(key, value);
        }
        Ok(args)
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn flag(&self, key: &str) -> bool {
        self.flags.contains(key)
    }

    pub fn u64_of(&self, key: &str) -> R<Option<u64>> {
        match self.value(key) {
            None => Ok(None),
            Some(v) => v.parse::<u64>().map(Some).map_err(|_| {
                err(
                    ErrorKind::Schema,
                    format!("--{key} expects an integer, got '{v}'"),
                )
            }),
        }
    }

    pub fn u32_of(&self, key: &str) -> R<Option<u32>> {
        match self.value(key) {
            None => Ok(None),
            Some(v) => v.parse::<u32>().map(Some).map_err(|_| {
                err(
                    ErrorKind::Schema,
                    format!("--{key} expects an integer, got '{v}'"),
                )
            }),
        }
    }
}

fn known_options() -> Vec<String> {
    let mut out: Vec<String> = FLAG_OPTIONS.iter().map(|s| format!("--{s}")).collect();
    out.extend(VALUE_OPTIONS.iter().map(|s| format!("--{s} <value>")));
    out.push("--version".to_string());
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn parse(s: &[&str]) -> R<Args> {
        Args::parse(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn values_flags_and_positionals_parse() {
        let args = parse(&[
            "sheet",
            "render",
            "--spec",
            "s.json",
            "--frames=5",
            "--headless",
        ])
        .unwrap();
        assert_eq!(args.command.as_deref(), Some("sheet"));
        assert_eq!(args.positional, vec!["render".to_string()]);
        assert_eq!(args.value("spec"), Some("s.json"));
        assert_eq!(args.u64_of("frames").unwrap(), Some(5));
        assert!(args.flag("headless"));
    }

    /// The negative control: a typo must be refused, never silently defaulted.
    #[test]
    fn an_unknown_option_is_refused() {
        let e = parse(&["--frame", "5"]).unwrap_err().to_string();
        assert!(e.contains("unknown option --frame"), "{e}");
    }

    /// PLAYTEST-017: the parser and the readers agree. `--no-cloak` and `--fullscreen` were read
    /// by the shell but refused here, so nothing could ever set them.
    #[test]
    fn the_two_dead_options_are_accepted_and_reach_their_readers() {
        let args = parse(&["--no-cloak", "--fullscreen", "--console", "--log-dir", "L"]).unwrap();
        assert!(args.flag("no-cloak"));
        assert!(args.flag("fullscreen"));
        assert!(args.flag("console"));
        assert_eq!(args.value("log-dir"), Some("L"));
        // Absent, they read false (the cloak stays on, the window row decides the mode).
        let none = parse(&["--no-audio"]).unwrap();
        assert!(!none.flag("no-cloak") && !none.flag("fullscreen"));
        // A flag takes no value.
        let e = parse(&["--no-cloak=1"]).unwrap_err().to_string();
        assert!(e.contains("takes no value"), "{e}");
    }

    /// Every option name the app reads through the `Args` accessors (`flag`, `value`, `u64_of`,
    /// `u32_of` called on a variable named `args`, with a literal name) is one the parser
    /// accepts, as the right kind: a name that is read but not listed can never be set
    /// (PLAYTEST-017).
    #[test]
    fn every_option_the_code_reads_is_one_the_parser_accepts() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 20, "the source tree was not found");
        let mut wrong: Vec<String> = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for (call, is_flag) in [
                ("args.flag(\"", true),
                ("args.value(\"", false),
                ("args.u64_of(\"", false),
                ("args.u32_of(\"", false),
            ] {
                for part in text.split(call).skip(1) {
                    let name: String = part.chars().take_while(|c| *c != '"').collect();
                    let ok = if is_flag {
                        FLAG_OPTIONS.contains(&name.as_str()) || name == "version"
                    } else {
                        VALUE_OPTIONS.contains(&name.as_str())
                    };
                    if !ok {
                        wrong.push(format!(
                            "{}: {call}{name}\")",
                            file.file_name().unwrap().to_string_lossy()
                        ));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "read but refused by the parser: {wrong:?}"
        );
    }

    #[test]
    fn a_value_option_without_a_value_is_refused() {
        let e = parse(&["--map"]).unwrap_err().to_string();
        assert!(e.contains("needs a value"), "{e}");
    }

    /// `--start-map FILE` starts the full game on a map (the editor's Play): a value option,
    /// distinct from `--map` (the developer's live view).
    #[test]
    fn start_map_takes_the_map_file() {
        let args = parse(&["run", "--start-map", "out/my.map"]).unwrap();
        assert_eq!(args.command.as_deref(), Some("run"));
        assert_eq!(args.value("start-map"), Some("out/my.map"));
        assert_eq!(args.value("map"), None);
        // Both may be given: `--start-map` is what starts the game, `--map` alone stays the
        // live view.
        let both = parse(&["--map", "view.map", "--start-map", "play.map"]).unwrap();
        assert_eq!(both.value("map"), Some("view.map"));
        assert_eq!(both.value("start-map"), Some("play.map"));
    }

    /// MODREPO-01-149: `--join-lan <addr:port>` is a value option the parser accepts.
    #[test]
    fn modrepo_01_149_join_lan_takes_the_address() {
        let args = parse(&["--join-lan", "192.168.1.20:4711"]).unwrap();
        assert_eq!(args.value("join-lan"), Some("192.168.1.20:4711"));
        assert!(parse(&["--join-lan"]).is_err(), "it needs an address");
    }
}
