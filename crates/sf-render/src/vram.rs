// SPDX-License-Identifier: GPL-3.0-or-later
//! What the GPU holds, by category (`docs/spec/PERF-01.md`, the map-change VRAM soak).
//!
//! Two views of the same memory:
//!
//! - [`DeviceVram::of`]: the device's allocator report, every live allocation the driver backs,
//!   grouped by its label ([`category_of`]). This is the truth, including resources no renderer
//!   owns any more (a leak shows here and nowhere else). `None` on a backend without reports.
//! - [`texture_bytes`]: the size of one texture as its format, extent and mip chain say, so a
//!   renderer can split its own textures by where they came from (the curated BC7, the shipped
//!   blocks, the decoded RGBA8).
//!
//! Resources are freed only once the GPU is done with them and the device was polled:
//! [`settle`] waits for that, so a report taken after it counts what is really resident.

use std::collections::BTreeMap;

/// The categories of [`category_of`], in report order.
pub const CATEGORIES: [&str; 13] = [
    "textures",
    "staging",
    "meshes",
    "figure arenas",
    "skinning",
    "faces",
    "cloth",
    "effects",
    "terrain",
    "shadow maps",
    "sky and water",
    "targets",
    "other",
];

/// The category of an allocation, by the label its resource was created with. The scene's own
/// textures are labelled with their file name (no `sf-render` prefix), so anything else without
/// the prefix is a scene texture.
pub fn category_of(label: &str) -> &'static str {
    let Some(rest) = label.strip_prefix("sf-render ") else {
        return if label.starts_with("(wgpu internal)") && label.contains("taging") {
            "staging"
        } else if label.starts_with("Unlabeled") || label.starts_with("(wgpu") {
            "other"
        } else {
            "textures"
        };
    };
    let starts = |p: &str| rest.starts_with(p);
    if starts("figure vertices") || starts("figure indices") {
        "figure arenas"
    } else if starts("vertices: ") || starts("indices: ") {
        "meshes"
    } else if starts("skin") {
        "skinning"
    } else if starts("face") {
        "faces"
    } else if starts("cloth") {
        "cloth"
    } else if starts("effect") {
        "effects"
    } else if starts("ground layers") || starts("terrain") || starts("light map") {
        "terrain"
    } else if starts("shadow") {
        "shadow maps"
    } else if starts("sky") || starts("fluid") || starts("water") || starts("sea grid") {
        "sky and water"
    } else if starts("target")
        || starts("depth")
        || starts("scene")
        || starts("fog veil")
        || starts("godray")
        || starts("reflection")
        || starts("readback")
    {
        "targets"
    } else {
        "other"
    }
}

/// The device's live allocations, by category: `(count, bytes)` each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceVram {
    pub categories: BTreeMap<&'static str, (u64, u64)>,
    /// Bytes handed to live allocations.
    pub allocated: u64,
    /// Bytes the allocator holds from the driver (its blocks, used or not).
    pub reserved: u64,
}

impl DeviceVram {
    /// The device's allocator report, grouped; `None` when the backend gives none.
    pub fn of(device: &wgpu::Device) -> Option<DeviceVram> {
        let report = device.generate_allocator_report()?;
        Some(DeviceVram::from_allocations(
            report.allocations.iter().map(|a| (a.name.as_str(), a.size)),
            report.total_allocated_bytes,
            report.total_reserved_bytes,
        ))
    }

    /// Group `(label, bytes)` allocations.
    pub fn from_allocations<'a>(
        allocations: impl IntoIterator<Item = (&'a str, u64)>,
        allocated: u64,
        reserved: u64,
    ) -> DeviceVram {
        let mut categories = BTreeMap::new();
        for (name, size) in allocations {
            let entry = categories.entry(category_of(name)).or_insert((0u64, 0u64));
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(size);
        }
        DeviceVram {
            categories,
            allocated,
            reserved,
        }
    }

    /// The bytes of one category (0 when it has none).
    pub fn bytes(&self, category: &str) -> u64 {
        self.categories.get(category).map_or(0, |c| c.1)
    }

    /// One line per category in [`CATEGORIES`] order, MiB, then the totals.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = CATEGORIES
            .iter()
            .filter_map(|c| {
                self.categories
                    .get(c)
                    .map(|(n, b)| format!("{c:<14} {n:6} alloc {:9.1} MiB", mib(*b)))
            })
            .collect();
        out.push(format!(
            "{:<14} {:>6}       {:9.1} MiB allocated, {:.1} MiB reserved",
            "total",
            "",
            mib(self.allocated),
            mib(self.reserved)
        ));
        out
    }
}

/// The name of the report a measuring step asked for ([`ask_report`]).
static ASKED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static ANY_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ask the thread that owns the device for one line, `measure NAME gpu: ...`, after its next
/// frame (the scenario step `measure`).
pub fn ask_report(name: &str) {
    if let Ok(mut asked) = ASKED.lock() {
        *asked = Some(name.to_string());
        ANY_ASKED.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Print the report [`ask_report`] asked for, if any; called after each frame.
pub(crate) fn answer(device: &wgpu::Device) {
    if !ANY_ASKED.swap(false, std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let Some(name) = ASKED.lock().ok().and_then(|mut a| a.take()) else {
        return;
    };
    match DeviceVram::of(device) {
        Some(v) => eprintln!(
            "measure {name} gpu: allocated={:.0} reserved={:.0} | {}",
            mib(v.allocated),
            mib(v.reserved),
            v.lines().join(" | ")
        ),
        None => eprintln!("measure {name} gpu: no allocator report"),
    }
}

/// Bytes as MiB.
pub fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// The bytes a texture's chain holds as its format packs it (one layer per array slice, one
/// sample each; a multisampled target is counted per sample).
pub fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    let format = texture.format();
    let (bw, bh) = format.block_dimensions();
    let block = u64::from(
        format
            .block_copy_size(None)
            .or_else(|| format.block_copy_size(Some(wgpu::TextureAspect::DepthOnly)))
            .unwrap_or(4),
    );
    let layers = u64::from(texture.depth_or_array_layers().max(1));
    let samples = u64::from(texture.sample_count().max(1));
    (0..texture.mip_level_count())
        .map(|level| {
            let w = (texture.width() >> level).max(1);
            let h = (texture.height() >> level).max(1);
            u64::from(w.div_ceil(bw)) * u64::from(h.div_ceil(bh)) * block
        })
        .sum::<u64>()
        * layers
        * samples
}

/// The bytes of queued writes after which an upload flushes ([`UploadFlush`]).
pub const FLUSH_BYTES: u64 = 256 << 20;

/// Bounds the staging an upload holds. `Queue::write_texture` and `write_buffer` copy the data
/// into staging memory that lives until the next submit has run; an upload that writes a whole
/// map before any submit holds the map twice (Greyfell with HD: 4974 MiB allocated before the
/// first frame, 2338 MiB of it staging; PERF-01-VRAM). After every [`FLUSH_BYTES`] of writes the
/// pending writes are submitted and waited for, so the staging is recycled.
#[derive(Default)]
pub struct UploadFlush {
    queued: u64,
}

/// How much of a map's streamed textures one hand-over slice fills (PERF-01-SCENE-47): the window
/// does this much in a frame and presents the loading screen for the rest. `bytes` 0 and `ms` 0
/// mean "no limit" (a whole upload in one call).
#[derive(Clone, Copy, Debug, Default)]
pub struct SliceBudget {
    /// Stop after this many bytes of textures (0: no byte limit).
    pub bytes: u64,
    /// Stop after this many milliseconds (0: no time limit).
    pub ms: f64,
}

impl UploadFlush {
    /// The bytes written since the last flush.
    pub fn queued_bytes(&self) -> u64 {
        self.queued
    }

    /// `bytes` more were written; flush when the queue holds [`FLUSH_BYTES`] or more.
    pub fn wrote(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: u64) {
        self.queued = self.queued.saturating_add(bytes);
        if self.queued >= FLUSH_BYTES {
            queue.submit(std::iter::empty());
            settle(device);
            self.queued = 0;
        }
    }
}

/// Wait until the GPU has finished every submission, so the resources dropped before it are
/// returned to the allocator.
pub fn settle(device: &wgpu::Device) {
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_fall_into_the_report_categories() {
        assert_eq!(category_of("texture/grass_01.dds"), "textures");
        assert_eq!(category_of("sf-render figure vertices 3"), "figure arenas");
        assert_eq!(category_of("sf-render vertices: tree_oak"), "meshes");
        assert_eq!(category_of("sf-render effect layers"), "effects");
        assert_eq!(category_of("sf-render face slots"), "faces");
        assert_eq!(category_of("sf-render cloth mesh"), "cloth");
        assert_eq!(category_of("sf-render skin source"), "skinning");
        assert_eq!(category_of("sf-render ground layers"), "terrain");
        assert_eq!(category_of("sf-render shadow"), "shadow maps");
        assert_eq!(category_of("sf-render fluid waves"), "sky and water");
        assert_eq!(category_of("sf-render scene depth"), "targets");
        assert_eq!(category_of("Unlabeled buffer"), "other");
        assert_eq!(category_of("(wgpu internal) Staging"), "staging");
        assert_eq!(category_of("(wgpu internal) Pre Pass"), "other");
        for c in [
            "textures",
            "meshes",
            "figure arenas",
            "effects",
            "faces",
            "cloth",
        ] {
            assert!(CATEGORIES.contains(&c));
        }
    }

    #[test]
    fn grouping_sums_counts_and_bytes() {
        let v = DeviceVram::from_allocations(
            [("a.dds", 10), ("b.dds", 5), ("sf-render cloth", 7)],
            22,
            64,
        );
        assert_eq!(v.categories.get("textures"), Some(&(2, 15)));
        assert_eq!(v.bytes("cloth"), 7);
        assert_eq!(v.bytes("effects"), 0);
        assert_eq!(v.lines().len(), 3);
    }
}
