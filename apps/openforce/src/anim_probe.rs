// SPDX-License-Identifier: GPL-3.0-or-later
//! `OPENFORCE_ANIM_PROBE=<file.csv>` (ANIM-FPS, anim19): one line per rendered frame with what the
//! frame's animation clocks were - the wall time, the sim tick and its alpha, and for the few
//! figures nearest the camera the drawn position, the clip and the pose frame last uploaded.
//! A value that changes only every Nth frame is a stepping animation. Off unless the variable is
//! set; a review aid, never read by the game.

use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Sink {
    out: std::io::BufWriter<std::fs::File>,
    start: Instant,
    frame: u64,
}

fn sink() -> &'static Mutex<Option<Sink>> {
    static SINK: OnceLock<Mutex<Option<Sink>>> = OnceLock::new();
    SINK.get_or_init(|| {
        let file = std::env::var_os("OPENFORCE_ANIM_PROBE")
            .and_then(|path| std::fs::File::create(path).ok());
        Mutex::new(file.map(|f| Sink {
            out: std::io::BufWriter::new(f),
            start: Instant::now(),
            frame: 0,
        }))
    })
}

/// Whether the probe is on.
pub fn on() -> bool {
    sink().lock().is_ok_and(|s| s.is_some())
}

/// Write one frame's line: `frame,wall_ms,<fields...>`.
pub fn frame(fields: &str) {
    if let Ok(mut guard) = sink().lock() {
        if let Some(s) = guard.as_mut() {
            let ms = s.start.elapsed().as_secs_f64() * 1000.0;
            let _ = writeln!(s.out, "{},{ms:.3},{fields}", s.frame);
            s.frame += 1;
            if s.frame % 120 == 0 {
                let _ = s.out.flush();
            }
        }
    }
}
