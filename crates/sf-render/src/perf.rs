// SPDX-License-Identifier: GPL-3.0-or-later
//! Frame timing (ours, perf-r38): where a frame's CPU and GPU time goes.
//!
//! * **CPU spans.** [`GpuRenderer::render_to`](crate::gpu::GpuRenderer::render_to) closes a
//!   named span after each of its steps (preparation, culling, the instance stream, encoding,
//!   submission); [`GpuRenderer::last_timings`](crate::gpu::GpuRenderer::last_timings) returns
//!   the last frame's.
//! * **GPU passes.** With `OPENFORCE_GPU_PROFILE=1` the device is asked for timestamp queries
//!   (when the adapter has them) and the renderer writes one timestamp after each pass; the
//!   difference of two neighbours is the GPU time of the pass between them. Reading them back
//!   waits for the frame, so only a benchmark asks ([`GpuTimer::read`]).
//!
//! Nothing here changes what is drawn.

use std::sync::Mutex;
use std::time::Instant;

/// The most timestamps one frame writes.
const MAX_MARKS: u32 = 32;

/// Whether `OPENFORCE_GPU_PROFILE=1` asks for the GPU pass timings (read once).
pub fn gpu_profile_requested() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_GPU_PROFILE").ok().as_deref() == Some("1"))
}

/// The device features the GPU timings need, of those the adapter has; empty unless requested.
pub fn profile_features(adapter: wgpu::Features) -> wgpu::Features {
    if !gpu_profile_requested() {
        return wgpu::Features::empty();
    }
    adapter.intersection(
        wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES,
    )
}

/// The wall time of a build's stages (the scene build's note, PERF-01): each `lap` closes the
/// stage since the last one.
pub struct StageClock {
    last: Instant,
    laps: Vec<(&'static str, f64)>,
}

impl StageClock {
    pub fn start() -> StageClock {
        StageClock {
            last: Instant::now(),
            laps: Vec::new(),
        }
    }

    /// Close the stage `name`.
    pub fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        self.laps
            .push((name, now.duration_since(self.last).as_secs_f64() * 1e3));
        self.last = now;
    }

    /// `"<title>: a 12.0 ms, b 3.4 ms"`.
    pub fn note(&self, title: &str) -> String {
        let parts: Vec<String> = self
            .laps
            .iter()
            .map(|(name, ms)| format!("{name} {ms:.1} ms"))
            .collect();
        format!("{title}: {}", parts.join(", "))
    }
}

/// The CPU spans of one frame: each a name and its milliseconds, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spans {
    pub spans: Vec<(&'static str, f64)>,
}

/// A running span clock: [`SpanClock::lap`] closes the span since the previous lap.
pub struct SpanClock {
    last: Instant,
    spans: Spans,
}

impl Default for SpanClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SpanClock {
    pub fn new() -> Self {
        Self {
            last: Instant::now(),
            spans: Spans::default(),
        }
    }

    /// Close the span `name` (the time since the last lap or the start).
    pub fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        let ms = now.saturating_duration_since(self.last).as_secs_f64() * 1000.0;
        self.last = now;
        self.spans.spans.push((name, ms));
    }

    pub fn finish(self) -> Spans {
        self.spans
    }
}

/// The GPU's timestamps of one frame: written after each pass, resolved at the frame's end.
pub struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    /// The marks written this frame, by query index: the name of the pass each one closes.
    marks: Mutex<Vec<&'static str>>,
    /// Whether timestamps may be written inside a pass (the effects' share of a pass).
    inside_passes: bool,
    period_ns: f32,
}

impl GpuTimer {
    /// A timer, when the device has the timestamp features.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let features = device.features();
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !features.contains(needed) {
            return None;
        }
        let bytes = u64::from(MAX_MARKS) * wgpu::QUERY_SIZE as u64;
        Some(Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("sf-render timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: MAX_MARKS,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render timestamp resolve"),
                size: bytes,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render timestamp read"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            marks: Mutex::new(Vec::new()),
            inside_passes: features.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
            period_ns: queue.get_timestamp_period(),
        })
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, Vec<&'static str>> {
        self.marks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start a frame: the first timestamp, the origin of the first pass.
    pub fn begin(&self, encoder: &mut wgpu::CommandEncoder) {
        self.marks().clear();
        self.mark(encoder, "begin");
    }

    /// Close the pass `name` in the encoder (between passes).
    pub fn mark(&self, encoder: &mut wgpu::CommandEncoder, name: &'static str) {
        let mut marks = self.marks();
        let index = marks.len() as u32;
        if index < MAX_MARKS {
            encoder.write_timestamp(&self.set, index);
            marks.push(name);
        }
    }

    /// Close the share `name` inside a pass (when the device allows it).
    pub fn mark_in_pass(&self, pass: &mut wgpu::RenderPass<'_>, name: &'static str) {
        if !self.inside_passes {
            return;
        }
        let mut marks = self.marks();
        let index = marks.len() as u32;
        if index < MAX_MARKS {
            pass.write_timestamp(&self.set, index);
            marks.push(name);
        }
    }

    /// Copy the frame's timestamps out (the frame's last command).
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        let count = self.marks().len() as u32;
        if count == 0 {
            return;
        }
        encoder.resolve_query_set(&self.set, 0..count, &self.resolve, 0);
        let bytes = u64::from(count) * wgpu::QUERY_SIZE as u64;
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, bytes);
    }

    /// Wait for the frame and read each pass's GPU milliseconds, in order (a pass named twice
    /// is summed).
    pub fn read(&self, device: &wgpu::Device) -> Vec<(&'static str, f64)> {
        let marks = self.marks().clone();
        if marks.len() < 2 {
            return Vec::new();
        }
        let bytes = marks.len() as u64 * wgpu::QUERY_SIZE as u64;
        let slice = self.read.slice(..bytes);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let Ok(mapped) = slice.get_mapped_range() else {
            return Vec::new();
        };
        let stamps: Vec<u64> = mapped
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_le_bytes(*b))
            .collect();
        drop(mapped);
        self.read.unmap();
        let mut out: Vec<(&'static str, f64)> = Vec::new();
        for (k, name) in marks.iter().enumerate().skip(1) {
            let (Some(a), Some(b)) = (stamps.get(k - 1), stamps.get(k)) else {
                continue;
            };
            let ms = b.saturating_sub(*a) as f64 * f64::from(self.period_ns) / 1.0e6;
            match out.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 += ms,
                None => out.push((name, ms)),
            }
        }
        out
    }
}

/// A persistent offscreen target for a benchmark: the frame is drawn by one renderer frame
/// after frame, as the window draws it, without a swap chain.
pub struct BenchTarget {
    target: wgpu::Texture,
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl BenchTarget {
    /// The colour format the renderer must be built for.
    pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    /// The sRGB colour target and the depth of a `width` x `height` frame.
    pub fn new(context: &crate::gpu::GpuContext, width: u32, height: u32) -> Self {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let texture = |label, format, usage| {
            context.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let target = texture(
            "sf-render bench target",
            Self::FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            "sf-render bench depth",
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        Self {
            view: target.create_view(&wgpu::TextureViewDescriptor::default()),
            depth: depth.create_view(&wgpu::TextureViewDescriptor::default()),
            target,
            width: size.width,
            height: size.height,
        }
    }

    /// Draw one frame of `scene`.
    pub fn render(
        &self,
        context: &crate::gpu::GpuContext,
        renderer: &crate::gpu::GpuRenderer,
        scene: &crate::scene::Scene,
    ) {
        renderer.render_to(
            &context.device,
            &context.queue,
            scene,
            &self.view,
            &self.depth,
            self.width,
            self.height,
        );
    }

    /// Wait until the GPU has finished every submitted frame.
    pub fn wait(context: &crate::gpu::GpuContext) {
        let _ = context.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    /// The last frame, read back.
    pub fn read(&self, context: &crate::gpu::GpuContext) -> crate::error::R<crate::gpu::Frame> {
        let rgba8 = crate::gpu::read_texture_rgba8(
            &context.device,
            &context.queue,
            &self.target,
            self.width,
            self.height,
        )?;
        Ok(crate::gpu::Frame {
            width: self.width,
            height: self.height,
            rgba8,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_clock_names_its_laps_in_order() {
        let mut clock = SpanClock::new();
        clock.lap("a");
        clock.lap("b");
        let spans = clock.finish();
        let names: Vec<&str> = spans.spans.iter().map(|s| s.0).collect();
        assert_eq!(names, vec!["a", "b"]);
        assert!(spans.spans.iter().all(|s| s.1 >= 0.0));
    }
}
