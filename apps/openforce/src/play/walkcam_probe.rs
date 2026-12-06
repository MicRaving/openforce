// SPDX-License-Identifier: GPL-3.0-or-later
//! The close-up walk probe: with `OPENFORCE_WALKCAM_PROBE=<file>` set, every drawn frame in third
//! person appends one CSV row with the numbers the avatar and the camera were drawn from (cell,
//! motion curve, drawn point, ground, pivot, eye, the avatar on screen, the posed mesh on screen,
//! the clip), so a "glitch now and then" can be measured. Read only.

use super::*;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

const HEADER: &str = "wall,dt,tick,alpha,third,cell_x,cell_y,job,countdown,anim,curve_x,curve_y,\
drawn_x,drawn_y,body_z,cell_z,pivot_x,pivot_y,pivot_z,eye_x,eye_y,eye_z,yaw,pull,heading,\
screen_x,screen_y,rect_cx,rect_bottom,clip,clip_t,evading,goal_x,goal_y,dir_x,dir_y,drawn_dist,\
keys,flags,next_job,next_flags,walk_x,walk_y,direction,wait";

fn sink() -> Option<&'static Mutex<std::fs::File>> {
    static SINK: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    SINK.get_or_init(|| {
        let path = std::env::var_os("OPENFORCE_WALKCAM_PROBE")?;
        let mut file = std::fs::File::create(path).ok()?;
        writeln!(file, "{HEADER}").ok()?;
        Some(Mutex::new(file))
    })
    .as_ref()
}

impl Game {
    /// Append this frame's row (nothing without the environment variable).
    pub(super) fn walkcam_probe(&self, viewport: (u32, u32), dt: f32) {
        let Some(sink) = sink() else { return };
        if !self.camera.third_person {
            return;
        }
        let (Some(f), Some(motion)) = (self.figure(self.hero), self.motions.get(&self.hero)) else {
            return;
        };
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        let wall = START.get_or_init(std::time::Instant::now).elapsed();
        let curve = motion.position();
        let drawn = self.drawn_point(self.hero, curve);
        let (_, _, body_z) = sf_render::drawn_position(&self.live.heights, drawn);
        let cell_z = f32::from(self.world.grid.height(f.cell)) * sf_render::std_camera::HEIGHT_UNIT;
        let screen = self.screen_of(self.hero, viewport).unwrap_or((-1.0, -1.0));
        let rect = self
            .figure_body_rect(self.hero, viewport)
            .map_or((-1.0, -1.0), |(x0, _, x1, y1)| ((x0 + x1) * 0.5, y1));
        let (clip, clip_t) = self
            .poses
            .get(&self.hero)
            .and_then(|p| p.clip)
            .map_or((String::new(), 0.0), |(k, t)| (format!("{k:?}"), t));
        let eye = self.view.eye;
        let pivot = Vec3::new(
            self.camera.target[0],
            self.camera.target[1],
            self.camera.pivot_z,
        );
        let line = self.walk_guide.map_or(([0.0, 0.0], (0, 0)), |g| g.parts());
        let Ok(mut file) = sink.lock() else { return };
        let _ = writeln!(
            file,
            "{:.5},{:.5},{},{:.4},{},{},{},{},{},{},{:.5},{:.5},{:.5},{:.5},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.5},{:.4},{:.4},{:.2},{:.2},{:.2},{:.2},{},{:.4},{},{},{},{:.4},{:.4},{:.4},{},{},{},{},{},{},{},{}",
            wall.as_secs_f64(),
            dt,
            self.sim_tick(),
            self.fixed.alpha(),
            u8::from(self.camera.third_person),
            f.cell.x,
            f.cell.y,
            f.job.id.0,
            f.countdown,
            f.anim_length,
            curve[0],
            curve[1],
            drawn[0],
            drawn[1],
            body_z,
            cell_z,
            self.camera.target[0],
            self.camera.target[1],
            self.camera.pivot_z,
            eye.x,
            eye.y,
            eye.z,
            self.camera.yaw,
            self.hero_pull(),
            self.drawn_heading(self.hero, f),
            screen.0,
            screen.1,
            rect.0,
            rect.1,
            clip,
            clip_t,
            u8::from(self.walk_evade.is_some()),
            line.1 .0,
            line.1 .1,
            line.0[0],
            line.0[1],
            (eye - pivot).length(),
            self.walk_axis(),
            f.job.flags,
            f.next_job.id.0,
            f.next_job.flags,
            f.job.walk_to.0,
            f.job.walk_to.1,
            f.direction.index(),
            u8::from(f.has_flag(sf_game::figure::figure_flags::WALK_JOB_WAIT)),
        );
    }
}
