// SPDX-License-Identifier: GPL-3.0-or-later
//! The **lighting lab** section of the developer menu (ours, `RENDER-01-R37-xlab36-1`, owner
//! 2026-12-09): the Extreme light's numbers edited live. Every row is a process-wide render
//! override (`sf_render::devtweak::Lab`, the light scales, `quality`); the sim never reads one and
//! none is written into the player's settings. "Save as defaults" writes a separate dev file next
//! to the game's log, which a `--devtweak` start reads back.
//!
//! F11 opens the menu on this section; it works only when the game was started with `--devtweak`
//! (a scenario asks for it with `set devtweak on`).

use super::{rows, DevMenu, Id, Kind, ALL_ROWS, EXTRA_IDS};
use sf_render::devtweak::{self, Lab, Param, LAB_COUNT, LAB_ROWS};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Allow the lab's F11 key (`--devtweak`).
pub(crate) fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the lab's F11 key is allowed.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The name of the file the lab writes its values and defaults to.
pub(crate) const VALUES_FILE: &str = "lighting-lab-values.txt";
pub(crate) const DEFAULTS_FILE: &str = "lighting-lab-defaults.txt";

/// The registry's parameters, as the rows list them (read once).
fn extras() -> &'static [Param] {
    static PARAMS: std::sync::OnceLock<Vec<Param>> = std::sync::OnceLock::new();
    PARAMS.get_or_init(devtweak::params)
}

/// The registry parameter a row shows, if it is one.
pub(super) fn extra_param(id: Id) -> Option<&'static Param> {
    let at = EXTRA_IDS.iter().position(|e| *e == id)?;
    extras().get(at)
}

/// Every row the lab manages (its own table's and the registry's): id, label, default, switch.
fn managed() -> Vec<(Id, &'static str, f32, bool)> {
    let mut out: Vec<(Id, &'static str, f32, bool)> = Vec::new();
    for (i, r) in LAB_ROWS.iter().enumerate() {
        if let Some((id, _, _)) = ALL_ROWS.get(Id::LSky as usize + i) {
            out.push((*id, r.label, r.def, r.toggle));
        }
    }
    for (id, p) in EXTRA_IDS.iter().zip(extras()) {
        out.push((*id, p.name, p.def, p.toggle));
    }
    out
}

/// Whether the lab manages this row (a lab row or a registry row).
pub(super) fn is_managed(id: Id) -> bool {
    lab_index(id).is_some() || extra_param(id).is_some()
}

/// The index of a lab number/switch row in the renderer's table.
pub(super) fn lab_index(id: Id) -> Option<usize> {
    let first = Id::LSky as usize;
    (id as usize).checked_sub(first).filter(|i| *i < LAB_COUNT)
}

/// The renderer's key of a row.
pub(super) fn lab_key(id: Id) -> Option<Lab> {
    lab_index(id).and_then(|i| LAB_ROWS.get(i)).map(|r| r.key)
}

/// A lab switch's default (0 for any other switch).
pub(super) fn toggle_default(id: Id) -> f32 {
    lab_index(id)
        .and_then(|i| LAB_ROWS.get(i))
        .map_or(0.0, |r| r.def)
}

/// The value a row starts at and "reset" returns to.
pub(super) fn row_default(id: Id, kind: &Kind) -> Option<f32> {
    match (id, kind) {
        (Id::LabLighting, _) => Some(1.0),
        (Id::LabShadows, _) => Some(2.0),
        (Id::LabPause, _) => Some(0.0),
        (_, Kind::Num { def, .. }) => Some(*def),
        (_, Kind::Toggle) if lab_index(id).is_some() => Some(toggle_default(id)),
        _ if extra_param(id).is_some() => extra_param(id).map(|p| p.def),
        _ => None,
    }
}

/// How a lab number is written (two decimals; a switch as on/off).
pub(super) fn format_value(v: f32) -> String {
    format!("{v:.2}")
}

/// The dim "default" text beside a lab row's label (empty for any other row).
pub(super) fn default_text(index: usize) -> String {
    match rows().get(index) {
        Some((id, _, Kind::Toggle)) if is_managed(*id) => {
            let def = row_default(*id, &Kind::Toggle).unwrap_or(0.0);
            if def != 0.0 { "def on" } else { "def off" }.to_string()
        }
        Some((id, _, Kind::Num { def, .. })) if is_managed(*id) => {
            format!("def {}", format_value(*def))
        }
        _ => String::new(),
    }
}

impl DevMenu {
    /// Whether the chosen row is a lab row that stands off its default (for the highlight).
    pub(super) fn off_default(&self, index: usize) -> bool {
        match rows().get(index) {
            Some((id, _, kind)) if is_managed(*id) => {
                row_default(*id, kind).is_some_and(|d| (self.v(*id) - d).abs() > 1e-4)
            }
            _ => false,
        }
    }

    /// Write the lab's rows into the renderer (called with the other visual rows).
    pub(super) fn apply_lab(&mut self) {
        for (i, row) in LAB_ROWS.iter().enumerate() {
            let Some((id, _, _)) = ALL_ROWS.get(Id::LSky as usize + i) else {
                continue;
            };
            devtweak::set_lab(row.key, self.v(*id));
        }
        for (id, p) in EXTRA_IDS.iter().zip(extras()) {
            (p.set)(self.v(*id).clamp(p.min, p.max));
        }
        sf_render::quality::set_extreme_lights(self.v(Id::LabLighting) >= 1.0);
        sf_render::quality::set_shadows(match self.v(Id::LabShadows) as u32 {
            0 => sf_render::quality::Shadows::Simple,
            1 => sf_render::quality::Shadows::Normal,
            _ => sf_render::quality::Shadows::High,
        });
        // "Pause the clock": the hour row takes the hour the frame was drawn at, and the row goes
        // back to auto when the pause ends. The sim's own clock never stops.
        let paused = self.v(Id::LabPause) != 0.0;
        if paused && !self.pause_applied {
            let hour = (self.hour_now.rem_euclid(24.0) * 4.0).round() / 4.0;
            self.set(Id::Hour, hour.clamp(-0.25, 23.75));
            self.pause_applied = true;
            crate::scenario::set_dev_hour(Some(self.v(Id::Hour)));
        } else if !paused && self.pause_applied {
            self.set(Id::Hour, -0.25);
            self.pause_applied = false;
            crate::scenario::set_dev_hour(None);
        }
    }

    /// Put the chosen row back to its default (the Delete key).
    pub(super) fn reset_selected(&mut self) {
        let Some((id, _, kind)) = rows().get(self.sel) else {
            return;
        };
        if let Some(def) = row_default(*id, kind) {
            self.set(*id, def);
            if let Some(key) = lab_key(*id) {
                devtweak::reset_lab(key);
            }
            if let Some(p) = extra_param(*id) {
                (p.set)(p.def);
            }
            self.note = format!("reset: {}", rows().get(self.sel).map_or("", |r| r.1));
            self.touch(*id);
            self.visuals_dirty = true;
        }
    }

    /// Put every lab row back to its default.
    pub(super) fn reset_lab_rows(&mut self) {
        for (id, _, def, _) in managed() {
            self.set(id, def);
        }
        self.set(Id::LabPause, 0.0);
        devtweak::reset_lab_all();
        self.visuals_dirty = true;
        self.note = "lab rows reset".to_string();
    }

    /// The lab's values as `label = value (default d)` lines, for the log and the file.
    pub(super) fn lab_report(&self) -> String {
        let mut out = String::new();
        let mut line = |label: &str, value: String, def: String| {
            out.push_str(&format!("{label} = {value} (default {def})\n"));
        };
        let light = LIGHTING_NAMES
            .get(self.v(Id::LabLighting) as usize)
            .copied()
            .unwrap_or("?");
        line("Lighting level", light.to_string(), "Extreme".to_string());
        let shadow = SHADOW_NAMES
            .get(self.v(Id::LabShadows) as usize)
            .copied()
            .unwrap_or("?");
        line("Shadows level", shadow.to_string(), "High".to_string());
        let hour = self.v(Id::Hour);
        line(
            "Time of day",
            if hour < 0.0 {
                "auto".to_string()
            } else {
                format_value(hour)
            },
            "auto".to_string(),
        );
        for id in [Id::Sun, Id::Moon, Id::Ambient, Id::Shadow] {
            if let Some((_, label, kind)) = ALL_ROWS.iter().find(|r| r.0 == id) {
                let def = row_default(id, kind).unwrap_or(0.0);
                line(label, format_value(self.v(id)), format_value(def));
            }
        }
        for (id, label, def, toggle) in managed() {
            let show = |v: f32| {
                if toggle {
                    if v != 0.0 {
                        "on".to_string()
                    } else {
                        "off".to_string()
                    }
                } else {
                    format_value(v)
                }
            };
            line(label, show(self.v(id)), show(def));
        }
        out
    }

    /// The `label=value` lines a "save as defaults" file holds (only the lab's own rows).
    pub(super) fn defaults_text(&self) -> String {
        let mut out = String::new();
        for (id, label, _, _) in managed() {
            out.push_str(&format!("{label}={}\n", self.v(id)));
        }
        out.push_str(&format!("Lighting level={}\n", self.v(Id::LabLighting)));
        out.push_str(&format!("Shadows level={}\n", self.v(Id::LabShadows)));
        out
    }

    /// Take the `label=value` lines of a defaults file into the rows.
    pub(super) fn take_defaults(&mut self, text: &str) -> usize {
        let mut taken = 0;
        for line in text.lines() {
            let Some((label, value)) = line.split_once('=') else {
                continue;
            };
            let Ok(value) = value.trim().parse::<f32>() else {
                continue;
            };
            let found = ALL_ROWS.iter().find(|r| r.1 == label.trim());
            if let Some((id, _, kind)) = found {
                let ok = is_managed(*id) || matches!(id, Id::LabLighting | Id::LabShadows);
                if ok && !matches!(kind, Kind::Head | Kind::Action) {
                    self.set(*id, value);
                    taken += 1;
                }
            }
        }
        if taken > 0 {
            self.visuals_dirty = true;
        }
        taken
    }

    /// The Print values action: the log and a file under the log folder.
    pub(super) fn print_values(&mut self) {
        let text = self.lab_report();
        for line in text.lines() {
            crate::gamelog::write_line(&format!("lighting lab: {line}"));
        }
        self.note = match write_dev_file(VALUES_FILE, &text) {
            Some(path) => format!("values written: {}", path.display()),
            None => "values printed to the log (no log folder for a file)".to_string(),
        };
    }

    /// The Save as defaults action: a separate dev file, never the settings.
    pub(super) fn save_defaults(&mut self) {
        let text = self.defaults_text();
        self.note = match write_dev_file(DEFAULTS_FILE, &text) {
            Some(path) => format!("defaults saved: {}", path.display()),
            None => "no folder to save the defaults in".to_string(),
        };
    }

    /// Say, under the list, when the chosen registry row changes the picture (`xtune::condition`,
    /// the audit of lane xpanel44: many rows act only at night, or with the HDR chain on, or on
    /// the terrain), so a row that "does nothing" says why.
    pub(super) fn condition_note(&mut self) {
        let Some((id, _, _)) = rows().get(self.sel) else {
            return;
        };
        if let Some(knob) = extra_param(*id).and_then(|p| sf_render::xtune::find(p.name)) {
            self.note = format!("acts: {}", sf_render::xtune::condition(knob.key));
        }
    }

    /// Show the registry's real values (a part may have moved its own since the menu last opened).
    pub(super) fn sync_registry(&mut self) {
        for (id, p) in EXTRA_IDS.iter().zip(extras()) {
            self.set(*id, (p.get)().clamp(p.min, p.max));
        }
        // The lab's own rows too: the Graphics > Expert page (`sf_ui::options_expert`) writes
        // some of them, and writing the menu's stale value back would undo the player's choice.
        for (i, row) in LAB_ROWS.iter().enumerate() {
            if let Some((id, _, _)) = ALL_ROWS.get(Id::LSky as usize + i) {
                self.set(*id, devtweak::lab(row.key));
            }
        }
    }

    /// Read the dev defaults file once, when a `--devtweak` game first opens the panel.
    pub(super) fn load_defaults_once(&mut self) {
        if self.defaults_loaded {
            return;
        }
        self.defaults_loaded = true;
        if let Some(dir) = dev_dir() {
            if let Ok(text) = std::fs::read_to_string(dir.join(DEFAULTS_FILE)) {
                let n = self.take_defaults(&text);
                self.note = format!("{n} saved defaults loaded");
            }
        }
    }
}

const LIGHTING_NAMES: [&str; 2] = ["High", "Extreme"];
const SHADOW_NAMES: [&str; 3] = ["Simple", "Normal", "High"];

/// The folder the dev files live in: the game's log folder, else a `logs` folder beside the exe.
fn dev_dir() -> Option<std::path::PathBuf> {
    crate::gamelog::log_dir().or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("logs")))
    })
}

fn write_dev_file(name: &str, text: &str) -> Option<std::path::PathBuf> {
    let dir = dev_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, text).ok()?;
    Some(path)
}
