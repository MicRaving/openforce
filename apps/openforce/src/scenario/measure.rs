// SPDX-License-Identifier: GPL-3.0-or-later
//! The step `measure` (PERF-01-R27-measure208-1): one line of numbers for one state of a rig.
//!
//! `measure start` begins a stretch, `measure NAME` ends it and prints what it cost: the wall
//! time, the frames, the process's memory, the scene's size and the cloth. The GPU's memory
//! follows in a line of its own, written by the thread that owns the device. The scripts of
//! `target/review/perf207` read both.

use std::time::Instant;

/// A running stretch: when it began and its frames' wall times, ms.
#[derive(Default)]
pub struct Stretch {
    began: Option<Instant>,
    last: Option<Instant>,
    frames: Vec<f32>,
}

/// The scene's size: meshes, nodes, bytes of vertices and indices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneSize {
    pub meshes: usize,
    pub nodes: usize,
    pub bytes: usize,
}

impl Stretch {
    /// Begin anew.
    pub fn start(&mut self) {
        let now = Instant::now();
        *self = Stretch {
            began: Some(now),
            last: Some(now),
            frames: Vec::new(),
        };
        sf_render::cloth::reset_switch_counts();
    }

    /// A frame begins (the driver calls it for every frame).
    pub fn frame(&mut self) {
        if let Some(last) = self.last.as_mut() {
            let now = Instant::now();
            self.frames
                .push(now.duration_since(*last).as_secs_f32() * 1000.0);
            *last = now;
        }
    }

    /// The line of this stretch.
    pub fn line(&self, name: &str, scene: SceneSize) -> String {
        let seconds = self.began.map_or(0.0, |t| t.elapsed().as_secs_f32());
        let [p50, p95, p99, max] = shares(&self.frames);
        let m = crate::process_memory::read();
        let mib = |bytes: usize| bytes as f64 / f64::from(1u32 << 20);
        let [running, resting, unseen] = sf_render::cloth::figure_counts();
        let c = sf_render::cloth::switch_counts();
        format!(
            "measure {name}: seconds={seconds:.1} frames={} p50={p50:.2} p95={p95:.2} p99={p99:.2} \
             max={max:.2} ws={:.0} ws_peak={:.0} private={:.0} private_peak={:.0} meshes={} \
             nodes={} mesh_mib={:.1} cloth_running={running} cloth_resting={resting} \
             cloth_unseen={unseen} cloth_margin={} cloth_up={} cloth_down={} cloth_back={}",
            self.frames.len(),
            mib(m.working_set),
            mib(m.peak_working_set),
            mib(m.private),
            mib(m.peak_private),
            scene.meshes,
            scene.nodes,
            mib(scene.bytes),
            c.in_margin,
            c.up,
            c.down,
            c.back,
        )
    }
}

/// The median, the 95th and 99th percentile and the maximum.
fn shares(times: &[f32]) -> [f32; 4] {
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    let last = sorted.len().saturating_sub(1);
    [0.5, 0.95, 0.99, 1.0].map(|share: f32| {
        sorted
            .get((last as f32 * share).round() as usize)
            .copied()
            .unwrap_or(0.0)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_shares_come_from_the_sorted_frames() {
        let times: Vec<f32> = (0..=100).rev().map(|n| n as f32).collect();
        assert_eq!(shares(&times), [50.0, 95.0, 99.0, 100.0]);
        assert_eq!(shares(&[7.0]), [7.0; 4]);
        assert_eq!(shares(&[]), [0.0; 4]);
    }

    #[test]
    fn frames_count_only_between_start_and_the_line() {
        let mut s = Stretch::default();
        s.frame();
        assert!(s.frames.is_empty(), "no stretch runs yet");
        s.start();
        s.frame();
        s.frame();
        let line = s.line(
            "army",
            SceneSize {
                meshes: 3,
                nodes: 4,
                bytes: 1 << 20,
            },
        );
        assert!(line.starts_with("measure army: seconds=0.0 frames=2 "));
        assert!(line.contains(" meshes=3 nodes=4 mesh_mib=1.0 "));
    }
}
