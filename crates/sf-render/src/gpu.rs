// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPU layer: one small abstraction over `wgpu`, plus the offscreen renderer.
//!
//! # The abstraction (D5's consequence)
//!
//! Everything above this module talks to [`RenderBackend`], not to `wgpu`. A second backend
//! stays possible: the trait's input is the device-less [`Scene`] and its output is a [`Frame`]
//! of RGBA8 bytes, so nothing above depends on a `wgpu` type. The offscreen path is the one the
//! capture uses, and it is the path a headless machine exercises.
//!
//! # No device required to build, test or load a scene
//!
//! A device is created **only** by [`GpuContext::create`], which the capture and the window call.
//! `Ok(None)` means "no adapter on this machine" — a skip with a reason, never a panic and never
//! a fabricated frame.
//!
//! # A frame (RENDER-01-05..11)
//!
//! * **Culling.** The view reaches as far as the fog lets anything show ([`crate::lighting::fog_end`]):
//!   the far plane sits there, and every node whose bounds lie beyond it or outside the view's
//!   frustum is left out. The terrain is cut into [`TERRAIN_CHUNK_CELLS`]-cell squares at upload,
//!   each culled on its own.
//! * **Instancing.** The visible nodes are grouped by mesh; one draw per submesh covers every
//!   node of the group, each node's placement read from the per-instance stream.
//! * **Shadows.** The sun's depth map ([`SHADOW_MAP_SIZE`]) holds the alpha-tested opaque parts
//!   of the objects, trees, buildings and figures around the view. What does not move (objects,
//!   buildings) is drawn into a kept map only when the sun's box moves (its centre snaps to
//!   [`SHADOW_SNAP`]-unit steps) or the sun turns; each frame copies it and adds the figures.
//! * **The main pass** draws the sky (`crate::shaders`), the terrain (the grounds blended per
//!   pixel, lit by the light map whose sun plane the shadow map darkens further), every opaque
//!   submesh, then the translucent ones back to front, all lit by the scene's ambient and
//!   directed light and seen through the fog. It is multisampled (4x where the adapter allows
//!   it, resolved into the target) and every texture is sampled with mipmaps and 16x anisotropic
//!   filtering.
//! * **The day.** [`GpuRenderer::set_day_fraction`] moves the sun, the light, the fog and the sky
//!   with the game clock, and re-sweeps the landscape light map's sun plane off the render thread.
//!
//! The light colours are factors in the original's gamma-encoded colour space; the shaders
//! raise them to 2.2 before they scale the (linear) texture colour, which is the same product
//! in the encoded space.

use crate::error::{err, ErrorKind, R};
use crate::lighting::{Lightmap, LightmapParams, SceneLight};
use crate::math::{Mat4, Vec3};
use crate::scene::{Blend, NodeKind, Scene, Vertex, VERTEX_BYTES};
use crate::terrain_blend::CellPaint;
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};

/// Which backend produced a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// The `wgpu` backend (D5).
    Wgpu,
    /// No backend (no adapter).
    None,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            BackendKind::Wgpu => "wgpu",
            BackendKind::None => "none",
        }
    }
}

/// One rendered frame in host memory: RGBA8, tightly packed, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

impl Frame {
    pub fn byte_len(&self) -> usize {
        self.rgba8.len()
    }
}

/// The renderer abstraction: a scene in, a frame out.
///
/// A backend is created from one scene and renders that scene; a call with a different scene is
/// refused rather than drawing with the wrong buffers.
pub trait RenderBackend {
    fn kind(&self) -> BackendKind;
    /// A human-readable description of the device, for the capture metadata.
    fn adapter_description(&self) -> String;
    /// Render the scene offscreen at the given size.
    fn render_offscreen(&self, scene: &Scene, width: u32, height: u32) -> R<Frame>;
}

/// Process exit code when the GPU ran out of memory (an environment problem, not a code bug).
/// The scenario harness and `shell_smoke` read it as `environment: GPU out of memory`.
pub const EXIT_GPU_OUT_OF_MEMORY: i32 = 87;
/// Process exit code when the GPU device was lost (driver reset, card removed).
pub const EXIT_GPU_DEVICE_LOST: i32 = 88;

static EXIT_ON_DEVICE_ERROR: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Make every device created from now on end the process cleanly on a GPU error (exit 87 for out
/// of memory, 88 for a lost device, 101 otherwise; see [`install_device_error_handlers`]). The game
/// and the editor call this once at start; tests do not, so their devices keep wgpu's panic and a
/// validation error fails only the test that caused it.
pub fn exit_on_device_errors() {
    EXIT_ON_DEVICE_ERROR.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A function the app registers to be told of a device error (its text and the exit code) just
/// before the process ends, so the error can be written down first (the live playtest's error
/// ledger, `apps/openforce/src/ledger.rs`). It returns `true` when it takes over ending the
/// process itself later (ROBUST-01-10: an error raised on the app's own thread cannot save from
/// inside the failed call); `false` lets the process end now with the error's code.
static DEVICE_ERROR_HOOK: std::sync::OnceLock<fn(&str, i32) -> bool> = std::sync::OnceLock::new();

/// Register the device-error hook (once; a second call is ignored).
pub fn set_device_error_hook(hook: fn(&str, i32) -> bool) {
    let _ = DEVICE_ERROR_HOOK.set(hook);
}

/// Tell the hook; the process ends here unless the hook deferred the end.
fn tell_device_error(text: &str, code: i32) {
    let deferred = DEVICE_ERROR_HOOK.get().is_some_and(|hook| hook(text, code));
    if deferred {
        return;
    }
    std::process::exit(code);
}

/// What an uncaptured wgpu error prints and the exit code it ends the process with: out-of-memory
/// is the machine's (87), any other error is a bug and ends as a panic would (101).
fn describe_device_error(error: &wgpu::Error) -> (String, i32) {
    match error {
        wgpu::Error::OutOfMemory { .. } => (
            "environment: GPU out of memory (wgpu reported Out of Memory)".to_string(),
            EXIT_GPU_OUT_OF_MEMORY,
        ),
        other => (format!("wgpu error: {other}"), 101),
    }
}
/// Make a device error end the process cleanly (developer tooling and robustness, ours).
///
/// wgpu's default turns every uncaptured error into a panic with a long backtrace; an
/// out-of-memory under several parallel game windows then looks like a bug in the code under test.
/// Out-of-memory and device loss now print one line and exit with a distinct code; every other
/// error prints one line and exits 101, the code a panic ends with (a validation error is a real
/// bug and still fails the run).
fn install_device_error_handlers(device: &wgpu::Device) {
    // Opt-in by the apps: a test binary keeps wgpu's per-test panic, so one validation error
    // fails one test instead of ending the whole binary.
    if !EXIT_ON_DEVICE_ERROR.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    device.on_uncaptured_error(std::sync::Arc::new(|error: wgpu::Error| {
        let (line, code) = describe_device_error(&error);
        eprintln!("{line}");
        tell_device_error(&line, code);
    }));
    device.set_device_lost_callback(|reason, message| {
        // A device dropped on purpose is not a loss.
        if matches!(reason, wgpu::DeviceLostReason::Destroyed) {
            return;
        }
        let line = format!("environment: GPU device lost ({reason:?}): {message}");
        eprintln!("{line}");
        tell_device_error(&line, EXIT_GPU_DEVICE_LOST);
    });
}

/// With `OPENFORCE_GPU_PROBE=<seconds>` set, print the device's allocated bytes every that many
/// seconds as `[gpu-probe] t=<s> allocated=<MB> reserved=<MB>` (developer measurement, ours).
fn spawn_vram_probe(device: &wgpu::Device) {
    let Some(secs) = std::env::var("OPENFORCE_GPU_PROBE")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
    else {
        return;
    };
    let device = device.clone();
    let start = std::time::Instant::now();
    let _ = std::thread::Builder::new()
        .name("gpu-probe".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            match device.generate_allocator_report() {
                Some(r) => {
                    let mb = |b: u64| b as f64 / 1_048_576.0;
                    // The five largest allocation groups by label, so a growth is named.
                    let mut groups: std::collections::BTreeMap<&str, (u64, usize)> =
                        std::collections::BTreeMap::new();
                    for a in &r.allocations {
                        let g = groups.entry(a.name.as_str()).or_default();
                        g.0 += a.size;
                        g.1 += 1;
                    }
                    let mut top: Vec<_> = groups.into_iter().collect();
                    top.sort_by_key(|(_, (size, _))| std::cmp::Reverse(*size));
                    let top: Vec<String> = top
                        .iter()
                        .take(5)
                        .map(|(n, (s, c))| format!("{n}x{c}={:.0}MB", mb(*s)))
                        .collect();
                    eprintln!(
                        "[gpu-probe] t={} allocated={:.1}MB reserved={:.1}MB blocks={} hd_textures={} hd_models={} converted={} raw={} top: {}",
                        start.elapsed().as_secs(),
                        mb(r.total_allocated_bytes),
                        mb(r.total_reserved_bytes),
                        r.blocks.len(),
                        crate::curated::hd_loads(),
                        crate::hd_models::hd_models_loaded(),
                        crate::curated::converted_loads(),
                        crate::curated::raw_loads(),
                        top.join(", ")
                    );
                }
                None => eprintln!(
                    "[gpu-probe] t={} no allocator report",
                    start.elapsed().as_secs()
                ),
            }
        });
}

/// The validation bits of [`wgpu::InstanceFlags`]: what makes the backend load its driver's own
/// validation layer (on Vulkan, `VK_LAYER_KHRONOS_validation`).
const DRIVER_VALIDATION_FLAGS: wgpu::InstanceFlags = wgpu::InstanceFlags::VALIDATION
    .union(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL)
    .union(wgpu::InstanceFlags::GPU_BASED_VALIDATION);

/// Whether an instance asks for its backend's validation layer. `wgpu`'s build default turns it
/// on in a debug build (`InstanceFlags::from_build_config`), which is what a developer wants.
static DRIVER_VALIDATION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(cfg!(debug_assertions));

/// Ask for the backend's own validation layer, or not, on the instances created from now on.
///
/// The editor's unit-test binary creates a GPU device on many threads at once. The Vulkan
/// validation layer from SDK 1.4.357 then dies in the mimalloc allocator it bundles: a thread's
/// first allocation inside the layer reaches `_mi_subproc` with the thread-local heap still
/// uninitialised and the layer reads a null pointer (fault address 0, `VkLayer_khronos_validation.dll`
/// +0xab64ad, `mi_thread_init` -> `_mi_subproc_heap_main` -> `_mi_subproc`). That is a defect in
/// the layer, not in a Vulkan call (the same calls pass on one thread, and 1600 thread inits in a
/// small probe do not fail), and the layer is a debugging aid: wgpu's own validation (naga plus
/// the API checks) stays on. Only a test binary turns it off; the game and the editor window keep
/// the debug default.
pub fn set_driver_validation(on: bool) {
    DRIVER_VALIDATION.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the instances created from now on ask for the backend's validation layer.
pub fn driver_validation() -> bool {
    DRIVER_VALIDATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// A live `wgpu` device.
#[derive(Clone)]
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    /// The render pipelines this device built, by target format and sample count (perf-r47): a
    /// scene rebuild reuses them instead of building them again.
    pipelines: PipelineCache,
}

impl GpuContext {
    /// Create a device, or `Ok(None)` when this machine has no adapter.
    pub fn create() -> R<Option<GpuContext>> {
        // Only the primary backends (Direct3D 12, Vulkan, Metal): the OpenGL fallback makes the
        // driver's own loader run at start, and a machine whose OpenGL component is damaged then
        // stops the process on the driver's modal error box ("LoadLibrary failed with error 126",
        // seen 2026-11-20 on an AMD driver) before any adapter is asked for.
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        if !driver_validation() {
            // The driver's own validation layer is a debugging aid, not something the renderer
            // needs to work; `set_driver_validation` explains who turns it off and why.
            descriptor.flags.remove(DRIVER_VALIDATION_FLAGS);
        }
        let instance = wgpu::Instance::new(descriptor);
        let adapter =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })) {
                Ok(adapter) => adapter,
                Err(_) => return Ok(None),
            };
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("sf-render"),
            // The shipped textures are BC blocks; a device that samples them natively gets
            // them natively (`docs/spec/RENDER-01-22.md`). Without the feature the upload
            // path decodes them instead, so it is requested only when the adapter has it.
            required_features: adapter
                .features()
                .intersection(wgpu::Features::TEXTURE_COMPRESSION_BC)
                | crate::perf::profile_features(adapter.features()),
            // `downlevel_defaults()` caps `max_texture_dimension_2d` at 2048, which a real
            // window surface can exceed on a large display (`Surface::configure` then fails a
            // validation check inside wgpu, which panics). The adapter's own maximum is always
            // supported, so it is requested; the window path additionally clamps the surface to
            // it (`crate::window`). The shadow map needs [`SHADOW_MAP_SIZE`] too.
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
                // The cloth pass (`crate::cloth`) reads six and the skinner one more storage
                // buffer in a compute stage; downlevel allows four.
                max_storage_buffers_per_shader_stage: adapter
                    .limits()
                    .max_storage_buffers_per_shader_stage
                    .min(8),
                ..wgpu::Limits::downlevel_defaults()
            },
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .map_err(|e| err(ErrorKind::Internal, format!("wgpu request_device: {e}")))?;
        install_device_error_handlers(&device);
        spawn_vram_probe(&device);
        let info = adapter.get_info();
        Ok(Some(GpuContext {
            instance,
            adapter,
            device,
            queue,
            info,
            pipelines: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }))
    }

    /// A one-line description of the device, e.g. `NVIDIA GeForce ... (Vulkan)`.
    pub fn description(&self) -> String {
        format!("{} ({:?})", self.info.name, self.info.backend)
    }
}

/// The `wgpu` backend: a context plus the uploaded scene resources.
pub struct WgpuBackend {
    context: GpuContext,
    renderer: GpuRenderer,
}

impl WgpuBackend {
    /// Create a backend and upload the scene, or `Ok(None)` when no adapter exists.
    pub fn create(scene: &Scene) -> R<Option<WgpuBackend>> {
        let Some(context) = GpuContext::create()? else {
            return Ok(None);
        };
        let renderer = GpuRenderer::new(&context, scene, wgpu::TextureFormat::Rgba8UnormSrgb)?;
        Ok(Some(WgpuBackend { context, renderer }))
    }
}

impl RenderBackend for WgpuBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Wgpu
    }

    fn adapter_description(&self) -> String {
        self.context.description()
    }

    fn render_offscreen(&self, scene: &Scene, width: u32, height: u32) -> R<Frame> {
        self.renderer.render_offscreen(
            &self.context.device,
            &self.context.queue,
            scene,
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )
    }
}

/// One node's placement in the per-instance stream: the model matrix by columns and `params`
/// (`x`: whether the node takes the world's light).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InstanceData {
    model: [[f32; 4]; 4],
    params: [f32; 4],
}

pub(crate) const INSTANCE_BYTES: u64 = std::mem::size_of::<InstanceData>() as u64;
const _: () = assert!(INSTANCE_BYTES == 80);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ColorUniform {
    color: [f32; 4],
    /// The material's UV tiling (`Material::uv_scale`).
    uv_scale: [f32; 2],
    /// The alpha test: a texel whose alpha is at or below this is discarded ([`ALPHA_CUT`]).
    alpha_cut: f32,
    /// What the fog fades the material towards ([`fog_mode`]).
    fog_mode: f32,
    /// The environment reflection's strength, the water body (0 none, 1 sea, 2 lake), the
    /// reflective class's roughness and its kind (0 none, 1 metal, 2 glass)
    /// ([`crate::scene::Shading`], RENDER-01-25).
    shading: [f32; 4],
    /// x: the swaying plant's height in mesh units, 0 for everything that does not sway (the
    /// shader's bend reads its own plant's length, round 39 I7; was the 0..1 flag, which no
    /// shader read); y..w the self-illumination colour.
    sway: [f32; 4],
    /// The plant's own wind motion (RENDER-03-12, ours): the mass model's species numbers
    /// (the sway period, the crown's amplitude, the leaf flutter's share). `0` amplitude for
    /// everything that does not sway. w: 1 and the mask's mip level for a cut-out whose magnified
    /// outline may be drawn smooth ([`outline_material`], RENDER-05-4).
    swing: [f32; 4],
    /// The specular term (RENDER-01-R28-matlook-1, ours): x whether a `spcl` map is bound (1) or
    /// the highlight is white (0), y the Blinn-Phong exponent, z the strength `0..1`, w unused.
    /// All zero for an SF1 material with no term.
    specular: [f32; 4],
    /// The normal map (RENDER-01-R28-matlook-2): x the strength `0..1` (`0` draws the vertex
    /// normal), yzw unused. Zero for a material with no map.
    normal: [f32; 4],
    /// xyz: [`crate::scene::Material::emission`], added after the texture modulation; w unused.
    /// Last in the block so a per-frame update writes just these 16 bytes
    /// ([`EMISSION_OFFSET`]).
    emission: [f32; 4],
}

/// Where `ColorUniform::emission` starts in the material block.
const EMISSION_OFFSET: u64 = 112;

/// A material's per-frame change ([`GpuRenderer::apply_material_updates`]): the flat emission
/// colour added after the texture modulation. Ours; SF1 never sends one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialUpdate {
    /// The scene material's index.
    pub index: usize,
    /// The new emission colour (`lit = lit + emission`).
    pub emission: [f32; 3],
    /// Whether the emission follows the texel's brightness (only the bright texels glow: a lava
    /// golem's veins) instead of lighting the whole surface evenly.
    pub hot: bool,
}

/// The frame's uniform, as the shaders' `Frame` (`crate::shaders::COMMON_WGSL`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    light_vp: [[f32; 4]; 4],
    sun_dir: [f32; 4],
    ambient: [f32; 4],
    directed: [f32; 4],
    map_sun: [f32; 4],
    map_sky: [f32; 4],
    terrain: [f32; 4],
    terrain2: [f32; 4],
    /// The ground's sampling options (round 46, `terrain::GroundOptions`): the triplanar
    /// switch (x), the scene's slope band's bounds (y = `terrain::ground_band().lo`, z = its
    /// `hi`, `terrain::GroundBand`; SF1 keeps `SLOPE_LO`/`SLOPE_HI`); w unused.
    ground: [f32; 4],
    eye: [f32; 4],
    fog_colour: [f32; 4],
    fog_a: [f32; 4],
    fog_b: [f32; 4],
    sky_sun: [f32; 4],
    sky_moon: [f32; 4],
    sun_colour: [f32; 4],
    sky_misc: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    cam_forward: [f32; 4],
    cloud_sun: [f32; 4],
    cloud_moon: [f32; 4],
    drift: [f32; 4],
    /// (the cloud texture's repeats per world unit on the ground, the cloud plane's height,
    /// the shadow strength, whether the layer exists).
    cloud_shadow: [f32; 4],
    /// The cloud deck (vis-r26): coverage (x), cloud size (y), noise threshold (z), present (w).
    cloud_deck: [f32; 4],
    /// The map's one wind (RENDER-03-12): direction (x, z), the gust strength 0..1
    /// (`Wind::sway_strength`), the speed in world units/s: the director's resolved wind
    /// (RENDER-03-18), the scenario's override over the weather machine's blend (RENDER-04).
    wind: [f32; 4],
    /// The wind's gustiness (RENDER-04): how much the gust field varies around the base
    /// strength, 0..=1 (x); the foliage's coupling switch (y: 1 Modern, 0 Original; round 39 I7);
    /// the ground's wetness (z, RENDER-03-18); the surface maps' switch (w, RENDER-09-02).
    wind_gust: [f32; 4],
    /// Up to four spell gushes (RENDER-04): the origin (x, z), the radius and the push's
    /// weight (strength x envelope, folded by the frame); a radius of 0 marks the slot unused.
    gushes: [[f32; 4]; 4],
    /// The effect lights' list (RENDER-01-18, plus the Modern pass's slots for its bounce): position xyz, reach w.
    light_pos: [[f32; 4]; 64],
    /// Their encoded colours.
    light_colour: [[f32; 4]; 64],
    /// The Modern light's bounce term (`lighting::SceneLight::bounce_light`): the ground's
    /// colour (linear) in rgb, its strength in w (0 draws none, the Classic path).
    bounce: [f32; 4],
    /// The Modern light's headroom (`lighting::SceneLight::exposure`): the landscape doubling
    /// stage's cap in x, the object light's cap in y (both 1 in the Classic path).
    exposure: [f32; 4],
    /// The godrays: the sun's screen point (uv), the strength, whether it is in front.
    shafts: [f32; 4],
    /// The water's planar reflection (ours, RENDER-01-23): the plane's height and whether the
    /// pass must clip everything below it (1 in the mirror pass, 0 otherwise).
    reflection: [f32; 4],
    /// The weather orchestrator's frame (RENDER-03, ours): the rain over the camera's view (x),
    /// the snow (y), the water's darkening (z) and the ground's snow cover (w).
    weather: [f32; 4],
    /// The Classic graphics switches (lane classic-r39, `crate::classic`): the original water
    /// (x), sky (y) and light (z), 1 or 0; w the atmosphere's angle in radians (0 sunrise, pi
    /// sunset), which the original ocean and sky place their light and their sun by.
    classic: [f32; 4],
    /// The original sky's cloud layer offset (RENDER-03-21): xy the director's integral of the
    /// layers' own `WeatherCloudLayer` velocities, wrapped to `0..1`; zw unused. Its own row:
    /// the deck and the cloud shade keep `drift`.
    sky_layer: [f32; 4],
    /// The round-28 weather looks (`crate::quality`, ours, both off by default): whether the
    /// foliage cut-outs take the backlight/transmission term (x, V-04) and whether the still
    /// objects draw the detailed snow cover (y, V-05); z the ground's detail-normal cap (`1 ± z`,
    /// `0` off, RENDER-01-83); w whether the ground reads the sun's map between its taps
    /// (RENDER-01-100).
    look: [f32; 4],
    /// The post chain's switches (lane visao31): x whether the ambient occlusion is on, y and z
    /// the frame's reciprocal size (the AO image is sampled by screen position), w the AO's
    /// strength 0..1. All zero when the setting is off, so a shipped frame is unchanged.
    post: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<FrameUniform>() == 2800);

/// Lighting Extreme's night grade of a frame (RENDER-01-R38-xgi38-1, ours): the sky's light -
/// the objects' ambient and directed light, the ground's map sun and map sky, the bounce and the
/// fog - takes `crate::xtune::night_grade` in the share `night` of the night.
/// The directed rows (objects' `directed`, the ground's `map_sun`) take the sun's or the moon's
/// row instead (`crate::xtune::directed_grade`, owner 2026-12-11), by day too.
fn grade_night(frame: &mut FrameUniform, night: f32) {
    for row in [&mut frame.directed, &mut frame.map_sun] {
        let [r, g, b] = crate::xtune::directed_grade([row[0], row[1], row[2]], night);
        row[0] = r;
        row[1] = g;
        row[2] = b;
    }
    if night <= 0.0 {
        return;
    }
    for row in [
        &mut frame.ambient,
        &mut frame.map_sky,
        &mut frame.bounce,
        &mut frame.fog_colour,
    ] {
        let [r, g, b] = crate::xtune::night_grade([row[0], row[1], row[2]], night);
        row[0] = r;
        row[1] = g;
        row[2] = b;
    }
}

/// What the last frame lit the ground with (the probe `render.ground.light`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundLightState {
    /// `Original`, `Modern` or `Classic` (the calibrated light).
    pub mode: crate::lighting::LightingMode,
    /// The atmosphere's angle in degrees (0 sunrise, 180 sunset).
    pub angle: f32,
    pub map_sun: [f32; 3],
    pub map_sky: [f32; 3],
    pub ratio: f32,
    pub brightness: f32,
    pub ambient: [f32; 3],
    pub directed: [f32; 3],
    /// The landscape stage's cap.
    pub cap: f32,
    /// The ground tone's word (`lighting::GroundTone::frame_word`).
    pub tone: f32,
}

static GROUND_LIGHT: std::sync::Mutex<Option<GroundLightState>> = std::sync::Mutex::new(None);

/// [`GroundLightState`] of the last frame, once a frame with a world light was built.
pub fn ground_light_state() -> Option<GroundLightState> {
    GROUND_LIGHT.lock().ok().and_then(|slot| *slot)
}

fn publish_ground_light(l: &crate::lighting::SceneLight, original: bool, tone: f32) {
    use crate::lighting::LightingMode;
    let Some(angle) = l.angle else {
        return;
    };
    if let Ok(mut slot) = GROUND_LIGHT.lock() {
        *slot = Some(GroundLightState {
            mode: if l.modern {
                LightingMode::Modern
            } else if original {
                LightingMode::Original
            } else {
                LightingMode::Classic
            },
            angle,
            map_sun: l.map_sun,
            map_sky: l.map_sky,
            ratio: l.ratio,
            brightness: l.brightness,
            ambient: l.ambient,
            directed: l.directed,
            cap: l.exposure()[0],
            tone,
        });
    }
}

/// The device's alpha test (RENDER-01-03, 0x005D20B0): `ALPHAFUNC` GREATER against `ALPHAREF` 0
/// on 8-bit alpha, i.e. a texel is drawn when its alpha is at least 1/255.
pub const ALPHA_CUT: f32 = 0.5 / 255.0;

/// The alpha test of a curated BC7 texture: the decode's p-bit noise (alpha 1..=4 where the
/// source holds 0) must not be drawn (`sf_image::ktx2::BC7_ALPHA_FLOOR`, ASSETS-02).
pub const ALPHA_CUT_BC7: f32 = (sf_image::ktx2::BC7_ALPHA_FLOOR as f32 + 0.5) / 255.0;

/// The material uniform must match the shader's `Material` struct: `color` (vec4), `uv_scale` +
/// `alpha_cut` + `fog_mode` (one vec4), then five more vec4 rows (`shading`, `sway`, `swing`,
/// `specular`, `normal`) — 7 rows, 112 bytes.
const _: () = assert!(std::mem::size_of::<ColorUniform>() == 128);
const _: () = assert!(std::mem::offset_of!(ColorUniform, emission) == EMISSION_OFFSET as usize);

/// The side of the sun's shadow map in texels (ours). At the standard view's widest zoom one
/// texel is about one 1080p pixel at the focus (measured in round 38), so it stays.
pub const SHADOW_MAP_SIZE: u32 = 4096;

/// The shadow map's side as built: `OPENFORCE_SHADOW_SIDE`, default [`SHADOW_MAP_SIZE`] (the
/// shipped look). 2048 halves the shadow passes' fill and the maps' memory — a small visual
/// cost the owner decides (perf2-r45's trade-off table). A build-time setting: the renderer
/// is built once.
pub fn shadow_map_size() -> u32 {
    static SIDE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *SIDE.get_or_init(|| {
        std::env::var("OPENFORCE_SHADOW_SIDE")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(SHADOW_MAP_SIZE)
            .clamp(256, 8192)
            .next_power_of_two()
    })
}
/// The sun maps' depth format (ours, perf-r38, H7): 16-bit is 1.8 cm along the 1200-unit box,
/// a third of the shader's compare bias, and halves the maps (2 x 32 MiB) and their per-frame
/// copy. The orthographic sun box spreads its depth evenly, so a float format buys nothing.
pub const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// How far ahead of the eye the shadow box and the fog's focus are when the camera's target is
/// only a direction (the standard camera's furthest zoom distance, CAM-01-02).
pub const SHADOW_FOCUS_DISTANCE: f32 = 45.0;
/// The step the sun box's centre (and its size) snaps to, in world units (ours): with a standing
/// sun the kept map of the still casters is redrawn only when the view has moved this far.
pub const SHADOW_SNAP: f32 = 8.0;
/// The world grid the shadow map's texel grid hangs on, metres (ours, RENDER-01-71): a point of
/// the map is at most `SHADOW_ANCHOR * 0.87` from its anchor.
pub const SHADOW_ANCHOR: f32 = 64.0;
/// How far over the view's focus a held anchor hangs, metres (ours, RENDER-01-100): among the
/// crowns and roofs that cast. As the sun turns, the texel grid slides under a caster by its
/// distance from the anchor along the light, and a caster that keeps its texels keeps its outline.
const CASTER_RISE: f32 = 2.0;
/// The step a held anchor is re-based in along the light, metres (ours, RENDER-01-100).
const ANCHOR_DEPTH_STEP: f32 = 0.5;
/// How far the view moves from a held anchor before the anchor follows, metres (ours).
const ANCHOR_REACH: f32 = 8.0;
/// The original's colour shadow map side (ShadowType 2, level 10 at 0x0088A0A0).
pub const ORIGINAL_SHADOW_TEXELS: f32 = 1024.0;
/// How far past the focus distance the original's shadow box reaches either side (the standard
/// camera's `distance + 7`, 0x007E6000).
pub const ORIGINAL_SHADOW_MARGIN: f32 = 7.0;
/// The strength of the original's colour shadow in the state a player sees most (RENDER-07
/// item 1: the blur's fourth sample reads nothing whenever the terrain set texture stage 3 last,
/// after a camera move or a building selection, so a shadow keeps three quarters of itself).
pub const GROUND_SHADOW_STRENGTH: f32 = 0.82;
/// The ShadowFactor under the moon (0x0088A390: 0.4 when the light comes from below the
/// horizon, i.e. the moon's flipped light; 1.0 by day).
pub const NIGHT_SHADOW_FACTOR: f32 = 0.4;
/// The Modern ground's mip bias (RENDER-07 item 11): the terrain detail textures' -0.8, which
/// the stock engine drops; as a gradient scale `2^-0.8`.
pub const MODERN_GROUND_GRADIENT_SCALE: f32 = 0.574_349_2;

/// The detail overlay's mix of its two stages by the camera's distance
/// (`Terrain:SetDetailTextureMix`, 0x007AC050; the defaults the `CDrwTerrain` constructor sets,
/// 0x007AAEC0): the `...D` share 0.9 at 10 m and nearer, 0.75 at 50 m and further, linear in
/// between (the draw 0x007ABBC0).
pub fn detail_mix(camera_distance: f32) -> f32 {
    const NEAR: (f32, f32) = (10.0, 0.9);
    const FAR: (f32, f32) = (50.0, 0.75);
    if camera_distance <= NEAR.0 {
        NEAR.1
    } else if camera_distance >= FAR.0 {
        FAR.1
    } else {
        NEAR.1 + (camera_distance - NEAR.0) / (FAR.0 - NEAR.0) * (FAR.1 - NEAR.1)
    }
}

/// How much of the sun a shadow takes away (ours, by eye against the original in normal play:
/// trees and buildings leave a clear but not black shade; the sky light still fills it).
pub const SHADOW_STRENGTH: f32 = 0.85;
/// The hour the water's colour was matched at (the Greyfell RTS start, RENDER-01-05).
const WATER_CALIBRATION_HOUR: f32 = 9.0 + 10.0 / 60.0;
/// The terrain's culling squares, in cells (ours).
pub const TERRAIN_CHUNK_CELLS: f32 = 32.0;
/// The world units of one map cell (CAM-01).
const CELL_UNITS: f32 = 1.4;
/// How far the day runs before the light is taken anew: a hair under one sim tick of the
/// 14,400-tick day (ours).
const LIGHT_DAY_STEP: f32 = 0.999 / sf_view::DAY_TICKS as f32;

/// The day the light is taken at for a frame's `day`: the one it was last taken at while `day`
/// has run less than a tick past it, else `day` itself (a jump back included).
fn held_light_day(held: Option<f32>, day: f32) -> f32 {
    match held {
        Some(held) if (day - held).rem_euclid(1.0) < LIGHT_DAY_STEP => held,
        _ => day,
    }
}

/// How far the sun turns before the shadow box follows it, degrees (ours,
/// RENDER-01-71): about 21 new boxes a second at the game's pace, each moving the
/// shadow of a point 10 m up by under 1.5 cm (under half a texel of the map), where a box in
/// every frame would draw the still casters again in every frame.
const SHADOW_SUN_STEP_DEGREES: f32 = 0.01;

/// The sun the shadow box stands at for a frame whose day gives `sun`: the one it stood at while
/// the two are less than [`SHADOW_SUN_STEP_DEGREES`] apart, else `sun`.
pub(crate) fn held_shadow_sun(held: Option<[f32; 3]>, sun: Vec3) -> [f32; 3] {
    match held {
        // The chord between two unit vectors is their angle, as small as these are.
        Some(held)
            if (sun - Vec3::from_array(held)).length() < SHADOW_SUN_STEP_DEGREES.to_radians() =>
        {
            held
        }
        _ => sun.to_array(),
    }
}

/// The sun's angle step at which the light map's sun plane is re-swept, degrees (ours; the engine
/// sweeps a few rows per frame, continuously). A full 256x256 sweep costs about 1 ms on the
/// machine's cores (measured on a quiet machine by `lighting`'s ignored `a_sweep_is_fast`;
/// `a_sweeps_step_moves_few_levels` is the gate on what one step moves), so
/// the step is small enough to follow the sun: 0.05 degrees is 8 ticks of a 22.5-degree game hour,
/// and no cell moves by more than a level or two between two sweeps (it was 0.5 degrees, a step of
/// up to 7 levels every 2 game minutes - the owner's "the shadows jump").
pub const SWEEP_STEP_DEGREES: f32 = 0.05;

/// Whether `OPENFORCE_SYNC_SWEEP` is set (read once): the light-map sweep is awaited, not polled.
fn sync_sweep() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_SYNC_SWEEP").is_some())
}

/// Whether `OPENFORCE_NO_VEIL` is set (read once, perf2-r45: the frame asked every render):
/// the fog of war veil is left out (a measuring aid like `OPENFORCE_GODRAYS`).
fn no_veil() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_NO_VEIL").is_some())
}
/// The multisample count the main pass asks for (ours: the highest quality the brief sets).
pub const MSAA_SAMPLES: u32 = 4;
/// The anisotropic filtering every texture sampler asks for: 8x, always (the owner's round-46
/// finding: the filtering setting is gone, the samplers are created anisotropic 8x; RENDER-01).
pub const ANISOTROPY: u16 = 8;

static ANISOTROPY_ROW: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// The options row for the anisotropy (`Graphic.Anisotropy`: 2, 4 or 8; [`ANISOTROPY`] is the
/// default): read when the samplers are made, so it acts from the next map or start.
pub fn set_anisotropy(level: u16) {
    ANISOTROPY_ROW.store(level, std::sync::atomic::Ordering::Relaxed);
}

/// The anisotropy the samplers ask for: the row's, else [`ANISOTROPY`].
fn anisotropy() -> u16 {
    // `OPENFORCE_ANISO` (1, 2, 4, 8, 16) is the A/B switch; it wins over the row.
    if let Some(n) = std::env::var("OPENFORCE_ANISO")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
    {
        return n.clamp(1, 16);
    }
    match ANISOTROPY_ROW.load(std::sync::atomic::Ordering::Relaxed) {
        0 => ANISOTROPY,
        n => n.clamp(1, 16),
    }
}

/// The anisotropy the samplers take, as a probe reads it (the row and `OPENFORCE_ANISO` applied).
pub fn anisotropy_in_effect() -> u16 {
    anisotropy()
}

/// The options row for half-size water reflections (`Graphic.MirrorHalf`).
pub fn set_mirror_half(on: bool) {
    crate::fluid::gpu::set_mirror_half(on);
}

/// The half-size mirror the row set, as a probe reads it.
pub fn mirror_half() -> bool {
    crate::fluid::gpu::mirror_half()
}

#[cfg(test)]
mod anisotropy_tests {
    /// The owner's round-46 finding: filtering is always anisotropic 8x.
    #[test]
    fn the_world_sampler_is_anisotropic_8x() {
        assert_eq!(super::ANISOTROPY, 8);
    }
}

/// What one frame drew (`OPENFORCE_PROFILE`, the tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Draw calls of the main pass (sky, terrain, objects, figures, water).
    pub draws: u32,
    /// Triangles the main pass submitted.
    pub triangles: u64,
    /// Nodes in view (terrain chunks aside).
    pub nodes: u32,
    /// Shadow casters around the view (still and moving).
    pub casters: u32,
    /// Draw calls of the shadow passes.
    pub shadow_draws: u32,
    /// Terrain chunks drawn.
    pub terrain_chunks: u32,
    /// 1 when the kept shadow map of the still casters was redrawn this frame.
    pub static_shadow_redrawn: u32,
    /// Draw calls of the water's planar reflection pass (ours, RENDER-01-23).
    pub reflection_draws: u32,
    /// Triangles submitted by the reflection pass.
    pub reflection_triangles: u64,
    /// 1 when the reflection pass was drawn this frame.
    pub reflection_used: u32,
    /// Draw calls of black sheets in the reflection pass (hdplants27).
    pub reflection_sheets: u32,
    /// How often the main pass switched render pipeline (a material's blend/depth-write
    /// changed; perf2-r45's count, to see whether the draw order is worth sorting).
    pub pipeline_changes: u32,
}

/// A mesh's place in the GPU's buffers. A figure's posed vertices live in a shared arena
/// ([`FigureArenas`], perf5-r41): its range of the arena's vertex and index buffers, so all the
/// figures of a pass are drawn with one vertex and one index binding and a base vertex each.
/// Any other mesh owns its buffers (`arena == 0`, both offsets zero).
struct GpuMesh {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    /// The arena the buffers belong to (1 and up), 0 for a mesh with its own buffers.
    arena: u32,
    /// The mesh's first vertex in `vertex`, and its vertex count.
    vertex_first: u32,
    vertex_count: u32,
    /// The mesh's first index in `index`.
    index_first: u32,
}

impl GpuMesh {
    /// What identifies the buffers this mesh binds: meshes with equal keys share one binding.
    /// `mesh_index` for a mesh with its own buffers.
    fn bind_key(&self, mesh_index: usize) -> usize {
        if self.arena == 0 {
            mesh_index
        } else {
            usize::MAX - self.arena as usize
        }
    }

    /// Bind the mesh's vertex and index buffers (slot 0) unless `bound` already names them.
    fn bind(&self, pass: &mut wgpu::RenderPass<'_>, mesh_index: usize, bound: &mut Option<usize>) {
        let key = self.bind_key(mesh_index);
        if *bound != Some(key) {
            pass.set_vertex_buffer(0, self.vertex.slice(..));
            pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
            *bound = Some(key);
        }
    }

    /// The draw arguments of the submesh's indices `first..last` in this mesh's buffers: the
    /// index range and the base vertex.
    fn draw_args(&self, first: u32, last: u32) -> (std::ops::Range<u32>, i32) {
        (
            first + self.index_first..last + self.index_first,
            self.vertex_first as i32,
        )
    }

    /// The range the GPU skinning writes the posed vertices into.
    fn posed_range(&self) -> crate::skinning::PosedRange {
        crate::skinning::PosedRange {
            buffer: self.vertex.clone(),
            offset: u64::from(self.vertex_first) * VERTEX_BYTES as u64,
            size: u64::from(self.vertex_count) * VERTEX_BYTES as u64,
        }
    }
}

/// Whether an instance's node is partly faded: neither whole nor gone (`params.y`).
fn is_fading(instance: &InstanceData) -> bool {
    instance.params[1] > 0.0 && instance.params[1] < 1.0
}

/// One submesh draw of a figure mesh (run `start..start + count` of the instance stream).
struct FigureDraw {
    pipeline: usize,
    material: usize,
    mesh: usize,
    start: u32,
    count: u32,
    first: u32,
    index_count: u32,
}

/// The shared vertex and index buffers of the figures (perf5-r41). Each figure's mesh takes a
/// range at the end of the newest chunk; a chunk that cannot hold the next mesh is closed and a
/// new one made. A range starts on a 256-byte boundary (the storage binding alignment of the
/// GPU skinning).
#[derive(Default)]
struct FigureArenas {
    chunks: Vec<ArenaChunk>,
}

struct ArenaChunk {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    vertex_capacity: u32,
    index_capacity: u32,
    vertex_used: u32,
    index_used: u32,
}

/// Vertices in a chunk's vertex buffer (32 MiB), indices in its index buffer (16 MiB).
const ARENA_VERTICES: u32 = 1 << 20;
const ARENA_INDICES: u32 = 1 << 22;
/// A range starts on a multiple of this many vertices (256 bytes).
const ARENA_ALIGN: u32 = (256 / VERTEX_BYTES) as u32;

impl FigureArenas {
    /// A range for `vertices` and `indices`: (arena id, vertex buffer, index buffer, first
    /// vertex, first index).
    fn allocate(
        &mut self,
        device: &wgpu::Device,
        vertices: u32,
        indices: u32,
    ) -> Option<(u32, wgpu::Buffer, wgpu::Buffer, u32, u32)> {
        let fits = |c: &ArenaChunk| {
            let first = c.vertex_used.div_ceil(ARENA_ALIGN) * ARENA_ALIGN;
            first
                .checked_add(vertices)
                .is_some_and(|e| e <= c.vertex_capacity)
                && c.index_used
                    .checked_add(indices)
                    .is_some_and(|e| e <= c.index_capacity)
        };
        if !self.chunks.last().is_some_and(fits) {
            let vertex_capacity = ARENA_VERTICES.max(vertices);
            let index_capacity = ARENA_INDICES.max(indices);
            let id = self.chunks.len() + 1;
            self.chunks.push(ArenaChunk {
                vertex: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("sf-render figure vertices {id}")),
                    size: u64::from(vertex_capacity) * VERTEX_BYTES as u64,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }),
                index: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("sf-render figure indices {id}")),
                    size: u64::from(index_capacity) * 4,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                vertex_capacity,
                index_capacity,
                vertex_used: 0,
                index_used: 0,
            });
        }
        let id = self.chunks.len();
        let chunk = self.chunks.last_mut()?;
        let vertex_first = chunk.vertex_used.div_ceil(ARENA_ALIGN) * ARENA_ALIGN;
        let index_first = chunk.index_used;
        chunk.vertex_used = vertex_first + vertices;
        chunk.index_used = index_first + indices;
        Some((
            id as u32,
            chunk.vertex.clone(),
            chunk.index.clone(),
            vertex_first,
            index_first,
        ))
    }
}

/// A node's per-instance `params` (the shader's `Instance.params`): x 1 when it takes the
/// world's light, y its effect fade, z the packed target tint, w 1 for a figure. A figure takes
/// no cast shadow (RENDER-06-J7): the original's sun shadow map is sampled by the terrain alone,
/// so a figure is never shaded by its own cape, pauldron or arm, nor by another caster.
fn instance_params(unlit: bool, fade: f32, tint_inverse: f32, kind: Option<NodeKind>) -> [f32; 4] {
    [
        if unlit { 0.0 } else { 1.0 },
        fade,
        tint_inverse,
        if kind == Some(NodeKind::Figure) {
            1.0
        } else {
            0.0
        },
    ]
}

/// The pipeline of a material: one per blend mode and depth write.
fn pipeline_index(blend: Blend, depth_write: bool) -> usize {
    usize::from(blend.mode()) * 2 + usize::from(depth_write)
}

/// The pipeline after the blend modes' pairs: a black sheet ([`crate::scene::Material::
/// coverage_sheet`]) drawn with the opaque pass, its alpha as its sample coverage.
///
/// Why (render2-r64 item 2, the owner's "trees show shinethrough pixels"): the black-sheet rule
/// (RENDER-01-07, ours) blends a cut-out whose faint rim is black, and the block's depth write
/// stands. Blended submeshes are sorted by their node's distance only, so a tree's crown that
/// reaches in front of another tree drew first, wrote depth over its faint rim (the colour there
/// mostly the sky behind it), and the foliage drawn after failed the depth test: one-pixel sky
/// outlines round every branch card and through the tree's own crown (the mountain firs and
/// cypresses, thorn bushes and swamp grass of the start's view take the rule). As coverage the rim still sits at about its
/// own opacity (a 1..19 % rim takes no sample or one of four), and the depth is right per sample
/// whatever the draw order. Without multisampling the sheet stays blended.
const SHEET_PIPELINE: usize = Blend::ALL.len() * 2;

/// The length of one pipeline set (the blend pairs and the sheet pipeline). The main pass builds
/// two sets: the first draws both sides of a triangle, the second, at `+ PIPELINE_SET`, culls back
/// faces ([`pipeline_for`]).
const PIPELINE_SET: usize = SHEET_PIPELINE + 1;

/// The two fading-figure pipelines after the two sets (both sides, then back faces culled): an
/// opaque figure material blended by the figure's own draw alpha (RENDER-06-XRAY-02).
const FADE_PIPELINE: usize = PIPELINE_SET * 2;

/// The no-depth-test pipelines after the fade pair (RENDER-01-29 4c, 0x00AFA610: a material
/// whose flags clear bit 1 draws with D3DRS_ZENABLE off): the two blend/write sets again, both
/// culling sets, depth compare always and no depth write (the D3D state pair as a whole).
/// No shipped block clears the bit (census in `scene::Material::depth_test`), so these build
/// but draw nothing on shipped data.
const NODEPTH_PIPELINE: usize = FADE_PIPELINE + 2;

/// The main pass's pipeline for a material: its blend and depth write, the sheet pipeline for a
/// black sheet, in the culling set when the material culls its back faces.
///
/// The draw priority of a building's own surfaces (round 68, the owner's
/// `Screenshots/draw_priority.png`): the engine culls by material (RENDER-01-29 4d). Drawn
/// two-sided, the back of a one-sided part (the eave board under a thatch roof, a roof panel
/// seen from inside a gap) covered the surfaces behind it wherever it was nearer to the eye.
fn pipeline_for(
    blend: Blend,
    depth_write: bool,
    sheet: bool,
    cull_back: bool,
    depth_test: bool,
) -> usize {
    let within = if sheet {
        SHEET_PIPELINE
    } else {
        pipeline_index(blend, depth_write)
    };
    let set = if cull_back { PIPELINE_SET } else { 0 };
    if depth_test {
        within + set
    } else {
        NODEPTH_PIPELINE + within + set
    }
}

/// The primitive state of the culling set: the faces a left-handed material winds clockwise on
/// screen are its front, as `D3DCULL_CCW` keeps them (RENDER-01-29 4d). The data's front faces
/// have `dot(normal, (b - a) x (c - a)) < 0` in mesh space (98.45 % of the corpus); the y/z swap
/// into renderer space, the left-handed view and projection then show them clockwise
/// (`test a_left_handed_front_face_is_clockwise_on_screen`).
fn culling_primitive(primitive: wgpu::PrimitiveState) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        front_face: wgpu::FrontFace::Cw,
        cull_mode: Some(wgpu::Face::Back),
        ..primitive
    }
}

/// The colour blend of a pass (RENDER-01-03): the D3D source/destination pair of the mode
/// (0x00AFA610).
pub(crate) fn blend_state(blend: Blend) -> wgpu::BlendState {
    use wgpu::{BlendComponent, BlendFactor as F, BlendOperation, BlendState};
    let pair = |src: F, dst: F| BlendComponent {
        src_factor: src,
        dst_factor: dst,
        operation: BlendOperation::Add,
    };
    let colour = match blend {
        Blend::Opaque => return BlendState::REPLACE,
        Blend::Additive => pair(F::SrcAlpha, F::One),
        Blend::Alpha => pair(F::SrcAlpha, F::OneMinusSrcAlpha),
        Blend::DestAdd => pair(F::Dst, F::One),
        Blend::Invert => pair(F::Zero, F::OneMinusSrc),
        Blend::DestInvAlpha => pair(F::Dst, F::OneMinusSrcAlpha),
        Blend::Premultiplied => pair(F::One, F::OneMinusSrcAlpha),
        Blend::AddOne => pair(F::One, F::One),
        Blend::Modulate2x => pair(F::Dst, F::Src),
        Blend::Multiply => pair(F::Dst, F::Zero),
    };
    BlendState {
        color: colour,
        alpha: pair(F::One, F::OneMinusSrcAlpha),
    }
}

/// What the fog fades a material towards, by its blend (ours: the colour a pixel of the mode
/// leaves the frame unchanged with): 0 the fog colour, 1 nothing (an added light), 2 white (a
/// multiply), 3 mid grey (a doubling multiply).
fn fog_mode(blend: Blend) -> f32 {
    match blend {
        Blend::Opaque | Blend::Alpha | Blend::Premultiplied | Blend::DestInvAlpha => 0.0,
        Blend::Additive | Blend::AddOne | Blend::DestAdd | Blend::Invert => 1.0,
        Blend::Multiply => 2.0,
        Blend::Modulate2x => 3.0,
    }
}

/// The six clip planes `(a, b, c, d)` of a view-projection (wgpu's depth range `0..1`); a point
/// `p` is inside a plane when `a·x + b·y + c·z + d >= 0`.
pub(crate) fn frustum_planes(m: &Mat4) -> [[f32; 4]; 6] {
    let row = |r: usize| -> [f32; 4] {
        let at = |c: usize| {
            m.0.get(c)
                .and_then(|col| col.get(r))
                .copied()
                .unwrap_or(0.0)
        };
        [at(0), at(1), at(2), at(3)]
    };
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    let normalise = |p: [f32; 4]| {
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        if len > 1e-12 && len.is_finite() {
            [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
        } else {
            // A degenerate plane culls nothing.
            [0.0, 0.0, 0.0, 1.0]
        }
    };
    [
        normalise(add(r3, r0)),
        normalise(sub(r3, r0)),
        normalise(add(r3, r1)),
        normalise(sub(r3, r1)),
        normalise(r2),
        normalise(sub(r3, r2)),
    ]
}

/// Whether a sphere touches the inside of all six planes.
pub(crate) fn sphere_inside(planes: &[[f32; 4]; 6], centre: Vec3, radius: f32) -> bool {
    planes
        .iter()
        .all(|p| p[0] * centre.x + p[1] * centre.y + p[2] * centre.z + p[3] >= -radius)
}

/// Whether an axis-aligned box touches the inside of all six planes (the corner furthest along
/// each plane's normal is tested).
fn box_inside(planes: &[[f32; 4]; 6], lo: Vec3, hi: Vec3) -> bool {
    planes.iter().all(|p| {
        let x = if p[0] >= 0.0 { hi.x } else { lo.x };
        let y = if p[1] >= 0.0 { hi.y } else { lo.y };
        let z = if p[2] >= 0.0 { hi.z } else { lo.z };
        p[0] * x + p[1] * y + p[2] * z + p[3] >= 0.0
    })
}

/// The distance from a point to an axis-aligned box (0 inside).
fn box_distance(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    let d = |v: f32, a: f32, b: f32| (a - v).max(0.0).max(v - b);
    let (dx, dy, dz) = (d(p.x, lo.x, hi.x), d(p.y, lo.y, hi.y), d(p.z, lo.z, hi.z));
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Half of a mesh's height.
fn half_height(mesh: &crate::scene::Mesh) -> f32 {
    mesh.bounds().map_or(0.0, |(lo, hi)| (hi.y - lo.y) * 0.5)
}

/// How a cloth figure with the bounds `(centre, radius)` is seen (PERF-01-106):
/// whether the sphere, grown by a quarter for a cloth that swings out and for a shadow at the
/// edge, is in the view or the water's mirror (a hidden figure has no radius and is not), and
/// the share of the picture's height the standing figure (`2 * half_height` tall) covers.
#[allow(clippy::too_many_arguments)]
fn cloth_view(
    view_projection: &Mat4,
    planes: &[[f32; 4]; 6],
    mirror: Option<&[[f32; 4]; 6]>,
    reach: f32,
    eye: Vec3,
    centre: Vec3,
    radius: f32,
    half_height: f32,
) -> crate::cloth::ClothView {
    let grown = radius * 1.25;
    let visible = radius > 0.0
        && (centre - eye).length() - grown <= reach
        && (sphere_inside(planes, centre, grown)
            || mirror.is_some_and(|m| sphere_inside(m, centre, grown)));
    // How tall it looks: head and feet projected. Seen from straight above the two meet while
    // the body still covers its width, so the width (two fifths of the height) is the least.
    let at = |c: usize, r: usize| {
        view_projection
            .0
            .get(c)
            .and_then(|col| col.get(r))
            .copied()
            .unwrap_or(0.0)
    };
    let clip = |p: Vec3, r: usize| at(0, r) * p.x + at(1, r) * p.y + at(2, r) * p.z + at(3, r);
    let up = Vec3::new(0.0, half_height, 0.0);
    let ndc_y = |p: Vec3| clip(p, 1) / clip(p, 3).max(0.1);
    let tall = (ndc_y(centre + up) - ndc_y(centre - up)).abs() * 0.5;
    // The second row's length is the projection's vertical scale.
    let scale = (0..3).map(|c| at(c, 1) * at(c, 1)).sum::<f32>().sqrt();
    let wide = 0.4 * half_height * scale / clip(centre, 3).max(0.1);
    crate::cloth::ClothView {
        visible,
        screen_share: tall.max(wide),
    }
}

/// The largest scale a transform applies along its three axes (bounds a sphere's radius).
fn max_axis_scale(m: &Mat4) -> f32 {
    let len = |c: usize| {
        m.0.get(c).map_or(1.0, |col| {
            (col[0] * col[0] + col[1] * col[1] + col[2] * col[2]).sqrt()
        })
    };
    len(0).max(len(1)).max(len(2))
}

/// The sun's view-projection: an orthographic box around `centre`, `radius` wide on each side,
/// looking along `-sun`, its origin snapped to whole shadow texels so the map does not shimmer as
/// the camera moves.
pub fn sun_view_projection(sun: Vec3, centre: Vec3, radius: f32) -> Mat4 {
    sun_view_projection_snapped(sun, centre, radius, 0.0)
}

/// [`sun_view_projection`] with the box's centre snapped to `step` world units across the light
/// (rounded down to whole shadow texels, at least one): the box stays put while the view moves
/// inside one step.
///
/// The texel grid hangs on a world point **near the view** ([`SHADOW_ANCHOR`]), not on the world's
/// origin (RENDER-01-71, ours): the sun's rotation turns the grid about that point, so a turn of
/// `a` radians moves a texel under a point `d` metres from it by `d * a` - a fraction of a texel
/// per frame. A grid hung on the origin moved by the map's own distance times the angle, several
/// texels per frame hundreds of metres out, and every shadow edge crawled.
pub fn sun_view_projection_snapped(sun: Vec3, centre: Vec3, radius: f32, step: f32) -> Mat4 {
    let (view, step) = sun_box_view(sun, radius, step);
    let anchor = view.transform_point(anchor_cell(centre));
    sun_box_about(&view, centre, radius, step, anchor)
}

/// The world point at the middle of the [`SHADOW_ANCHOR`] cell `centre` lies in.
fn anchor_cell(centre: Vec3) -> Vec3 {
    let cell = |v: f32| ((v / SHADOW_ANCHOR).floor() + 0.5) * SHADOW_ANCHOR;
    Vec3::new(cell(centre.x), cell(centre.y), cell(centre.z))
}

/// The sun's view and the box's snap step in whole texels (at least one).
fn sun_box_view(sun: Vec3, radius: f32, step: f32) -> (Mat4, f32) {
    let up = if sun.y.abs() > 0.99 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::Y
    };
    let view = Mat4::look_at(sun, Vec3::ZERO, up);
    let texel = (2.0 * radius / shadow_map_size() as f32).max(1e-6);
    // Whole texels, so a move of the box never moves the grid under the world.
    (view, (step / texel).floor().max(1.0) * texel)
}

/// [`sun_view_projection_snapped`] with the anchor **held** from frame to frame (lane xlight62,
/// ours): `held` is the anchor the last frame used (`None` the first). It stays while the box's
/// centre is within `reach` of it; a new one is the point [`CASTER_RISE`] over the centre
/// (RENDER-01-100) moved by under half a step across the light, so it lies a whole number of
/// steps from the old one there and the texel grid does not move under the world when the anchor
/// changes. The stateless version takes each
/// frame's cell afresh: every shadow edge in view jumped by a fraction of a texel whenever the
/// focus crossed a cell's border. Returns the matrix and the anchor to hold.
pub fn sun_view_projection_held(
    sun: Vec3,
    centre: Vec3,
    radius: f32,
    step: f32,
    held: Option<Vec3>,
    // How far the centre may drift from the held anchor before it is re-based (whole steps,
    // so the grid does not move): the near cascade passes a short reach (lane
    // shadowflicker82), because its texel grid turns about the anchor as the sun glides and
    // every metre of anchor distance is phase drift across the map - a long reach let a
    // farmhouse shadow sit 60 m from the turning point and crawl.
    reach: f32,
) -> (Mat4, Vec3) {
    let (view, step) = sun_box_view(sun, radius, step);
    let hub = centre + Vec3::new(0.0, CASTER_RISE, 0.0);
    let anchor = match held {
        Some(a) if (hub - a).length() < reach => a,
        Some(a) => {
            let (old, new) = (view.transform_point(a), view.transform_point(hub));
            let whole = |d: f32| (d / step).round() * step;
            // Along the light the grid has no texels, only depth: a finer step keeps the anchor
            // at the casters' height.
            let along = |d: f32| (d / ANCHOR_DEPTH_STEP).round() * ANCHOR_DEPTH_STEP;
            let kept = Vec3::new(
                old.x + whole(new.x - old.x),
                old.y + whole(new.y - old.y),
                old.z + along(new.z - old.z),
            );
            view.inverse_rigid().transform_point(kept)
        }
        None => hub,
    };
    (
        sun_box_about(&view, centre, radius, step, view.transform_point(anchor)),
        anchor,
    )
}

/// The box round `centre` in `view`, its centre snapped to `step` about `anchor` (light space).
fn sun_box_about(view: &Mat4, centre: Vec3, radius: f32, step: f32, anchor: Vec3) -> Mat4 {
    let c = view.transform_point(centre);
    let snap = |v: f32, a: f32| a + ((v - a) / step).round() * step;
    let (cx, cy) = (snap(c.x, anchor.x), snap(c.y, anchor.y));
    let depth = 600.0;
    let (r, z0) = (radius.max(1e-3), snap(c.z, anchor.z) - depth);
    let ortho = Mat4([
        [1.0 / r, 0.0, 0.0, 0.0],
        [0.0, 1.0 / r, 0.0, 0.0],
        [0.0, 0.0, 1.0 / (2.0 * depth), 0.0],
        [-cx / r, -cy / r, -z0 / (2.0 * depth), 1.0],
    ]);
    ortho * *view
}

/// One culling square of the terrain: its range in the chunked index buffer and its bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TerrainChunk {
    first: u32,
    count: u32,
    lo: Vec3,
    hi: Vec3,
}

/// The terrain mesh's triangles regrouped by [`TERRAIN_CHUNK_CELLS`]-cell square (by the
/// triangle's centre), row by row: the new index list and each square's range and bounds.
fn chunk_terrain(mesh: &crate::scene::Mesh) -> (Vec<u32>, Vec<TerrainChunk>) {
    let size = TERRAIN_CHUNK_CELLS * CELL_UNITS;
    let Some((lo, hi)) = mesh.bounds() else {
        return (Vec::new(), Vec::new());
    };
    let across = (((hi.x - lo.x) / size).floor() as usize + 1).clamp(1, 4096);
    let down = (((hi.z - lo.z) / size).floor() as usize + 1).clamp(1, 4096);
    let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); across * down];
    let position = |i: u32| {
        mesh.vertices
            .get(i as usize)
            .map(|v| Vec3::from_array(v.position))
    };
    for submesh in &mesh.submeshes {
        let end = submesh.first_index.saturating_add(submesh.index_count);
        let Some(indices) = mesh.indices.get(submesh.first_index..end) else {
            continue;
        };
        for tri in indices.as_chunks::<3>().0 {
            let [i0, i1, i2] = *tri;
            let (Some(a), Some(b), Some(c)) = (position(i0), position(i1), position(i2)) else {
                continue;
            };
            let centre = (a + b + c).scale(1.0 / 3.0);
            let cx = (((centre.x - lo.x) / size).max(0.0) as usize).min(across - 1);
            let cz = (((centre.z - lo.z) / size).max(0.0) as usize).min(down - 1);
            if let Some(bucket) = buckets.get_mut(cz * across + cx) {
                bucket.extend_from_slice(tri);
            }
        }
    }
    let mut indices = Vec::with_capacity(mesh.indices.len());
    let mut chunks = Vec::new();
    for bucket in buckets {
        if bucket.is_empty() {
            continue;
        }
        let mut b_lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut b_hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
        for &i in &bucket {
            if let Some(p) = position(i) {
                b_lo = b_lo.min(p);
                b_hi = b_hi.max(p);
            }
        }
        chunks.push(TerrainChunk {
            first: indices.len() as u32,
            count: bucket.len() as u32,
            lo: b_lo,
            hi: b_hi,
        });
        indices.extend_from_slice(&bucket);
    }
    (indices, chunks)
}

/// One write of painted cells: `len` consecutive cells of row `y` from column `x`, taken from
/// the sorted list starting at `from`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellRun {
    x: u32,
    y: u32,
    len: u32,
    from: usize,
}

/// The cells a tile stroke changed, sorted by row then column with duplicates resolved (the last
/// paint wins), and the runs of consecutive cells one write each covers.
///
/// Cells outside the `side × side` map are dropped: a stroke may name a cell the map no longer
/// has (an undo after the map was swapped for one of another size).
fn cell_runs(cells: &[CellPaint], side: u32) -> (Vec<CellPaint>, Vec<CellRun>) {
    let mut sorted: Vec<CellPaint> = cells
        .iter()
        .copied()
        .filter(|c| u32::from(c.x) < side && u32::from(c.y) < side)
        .collect();
    sorted.sort_by_key(|c| (c.y, c.x));
    let mut unique: Vec<CellPaint> = Vec::with_capacity(sorted.len());
    for (i, cell) in sorted.iter().enumerate() {
        // A cell painted twice in one frame keeps the last value.
        if sorted
            .get(i + 1)
            .is_some_and(|next| next.x == cell.x && next.y == cell.y)
        {
            continue;
        }
        unique.push(*cell);
    }
    let mut runs: Vec<CellRun> = Vec::new();
    let mut at = 0usize;
    while at < unique.len() {
        let Some(start) = unique.get(at).copied() else {
            break;
        };
        let mut end = at + 1;
        while let Some(next) = unique.get(end) {
            let adjacent =
                next.y == start.y && u32::from(next.x) == u32::from(start.x) + (end - at) as u32;
            if !adjacent {
                break;
            }
            end += 1;
        }
        runs.push(CellRun {
            x: u32::from(start.x),
            y: u32::from(start.y),
            len: (end - at) as u32,
            from: at,
        });
        at = end;
    }
    (unique, runs)
}

/// A box's bounds after a transform (its eight corners carried over).
fn transform_box(m: &Mat4, lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
    let mut out_lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut out_hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for corner in 0..8u8 {
        let p = Vec3::new(
            if corner & 1 == 0 { lo.x } else { hi.x },
            if corner & 2 == 0 { lo.y } else { hi.y },
            if corner & 4 == 0 { lo.z } else { hi.z },
        );
        let q = m.transform_point(p);
        out_lo = out_lo.min(q);
        out_hi = out_hi.max(q);
    }
    (out_lo, out_hi)
}

/// The terrain's GPU resources.
struct GpuTerrain {
    bind_group: wgpu::BindGroup,
    side: f32,
    repeat: f32,
    lit: bool,
    base_repeats: f32,
    /// The first layer that is a `...D`-variant (`TerrainSurface::d_variant_from`): its picture
    /// draws from the second stage alone, at one repeat (round 47, MAP-01-T2).
    d_from: f32,
    /// The scene mesh drawn with the terrain pipeline.
    mesh: usize,
    /// The mesh's triangles by culling square ([`chunk_terrain`]).
    index: wgpu::Buffer,
    chunks: Vec<TerrainChunk>,
    /// The light map texture (sun and sky planes interleaved), its sky plane and the heights the
    /// sun plane is re-swept from.
    lightmap: wgpu::Texture,
    lightmap_side: u32,
    sky_plane: Vec<u8>,
    heights: Arc<Vec<u16>>,
    /// The per-cell ground mix (`Rgba8Uint` layer indices and `Rgba8Unorm` weights), one texel
    /// per cell: what [`GpuRenderer::update_terrain_cells`] rewrites after a tile stroke.
    cell_layers: wgpu::Texture,
    cell_weights: wgpu::Texture,
    /// Cells along one side of those textures.
    cell_side: u32,
    /// The index buffer's capacity in indices, so a re-made index list is only reallocated when
    /// it outgrows the buffer.
    index_capacity: usize,
    /// The inputs of `bind_group` besides the two ground arrays, and the CPU copy of the cell
    /// layer indices (4 bytes per cell): [`GpuRenderer::grow_ground_layers`] renumbers the
    /// layers that move and writes the texture again from it.
    bind_parts: TerrainBindParts,
    cell_texels: Vec<u8>,
    /// The ground arrays (`_textures[0]` and `[1]`; the same texture twice when the second stage
    /// is the base), how many layers they hold, and the normal bundle `[3]` (`RENDER-01-83`,
    /// capped at 256²; its slices mirror `second`'s).
    ground: wgpu::Texture,
    second: wgpu::Texture,
    normal: wgpu::Texture,
    shared_detail: bool,
    /// Every layer is its own full-size slice: the arrays [`GpuRenderer::grow_ground_layers`] can
    /// grow (the editor's).
    plain_arrays: bool,
    layer_count: usize,
    _textures: Vec<wgpu::Texture>,
}

/// The multisampled colour and depth targets of one size.
struct Targets {
    width: u32,
    height: u32,
    colour: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    /// The opaque pass resolved, which the water samples for its refraction (RENDER-01-15).
    scene_copy: Option<wgpu::TextureView>,
    /// The opaque depth resolved to linear eye distances, for the water's soft shoreline
    /// (RENDER-01-23).
    scene_depth: Option<wgpu::TextureView>,
}

/// The ground is drawn this far back in depth, in the depth buffer's own resolution (wgpu scales
/// `constant` by the smallest step at the fragment's depth, so it is one step at any distance).
/// What lies on the ground (a decal, one centimetre up, `objects::DECAL_LIFT`) wins its contest
/// by that step on top of its lift, so the lift can stay at a centimetre (RENDER-05-B1).
///
/// The one depth rule for the ground and what touches it (O5-38, RENDER-01-29 4e): the bias is a
/// **constant** number of steps, never slope-scaled. A slope term (r38 had 1.5) pushes the ground
/// back by one and a half pixels' worth of its own depth change - decimetres at the RTS zoom on a
/// slope, metres at a grazing eye - so everything sunk under the ground (`objects::OBJECT_SINK`,
/// 2 cm: the building bodies' foundations, the fences' plates) came up through it, and under a
/// blended decal the ground and the sunk foundation took turns as the view moved: the owner's
/// building-decal flicker. A step is `z^2 / (near * 2^24)` (1.2 mm at 100 units from the eye,
/// 4.8 mm at 200, 1.1 cm at 300): one step keeps the 1 cm decal on top out to 300 units (none
/// wins without it there) and the 2 cm sink under out to 150 units at a grazing eye (two steps
/// lose it at 150; measured, `tests/decal_depth.rs`, the guard).
pub(crate) const TERRAIN_DEPTH_BIAS: wgpu::DepthBiasState = wgpu::DepthBiasState {
    constant: 1,
    slope_scale: 0.0,
    clamp: 0.0,
};

/// Whether this frame's mirror is the sea's under the veil (FOG-01-VEIL-1): the only frames whose
/// mirror is veiled and whose depth texture is sampled. A lake's mirror is drawn and read as it
/// always was.
fn sea_mirror_veiled(veil_drawn: bool, level: Option<f32>) -> bool {
    veil_drawn && level.is_some_and(crate::fluid::is_sea_plane)
}

/// The planar reflection's colour and depth target, at [`crate::fluid::gpu::REFLECTION_SCALE`]
/// of the frame (ours, RENDER-01-23).
struct ReflectionTargets {
    width: u32,
    height: u32,
    /// Whether the depth texture can be sampled (the veil's pass over the sea's mirror). It is
    /// a texture of its own kind: a lake's mirror drew no reflection with the flag on, so only
    /// a sea frame under the veil asks for it.
    sampled_depth: bool,
    /// Which target this is, counted over the renderer's life: the water's bind group over the
    /// mirror is rebuilt when it changes.
    epoch: u64,
    colour: wgpu::TextureView,
    depth: wgpu::TextureView,
    _textures: Vec<wgpu::Texture>,
}

/// What [`GpuRenderer::msaa_targets`] hands a frame: the multisampled colour and depth, the
/// resolved opaque colour and the resolved opaque depth.
type MsaaTargets = (
    Option<wgpu::TextureView>,
    wgpu::TextureView,
    Option<wgpu::TextureView>,
    Option<wgpu::TextureView>,
);

/// The sun's depth maps: the kept one of the still casters and the one a frame samples (the kept
/// one copied, plus the figures).
struct ShadowMaps {
    kept: wgpu::Texture,
    kept_view: wgpu::TextureView,
    frame: wgpu::Texture,
    frame_view: wgpu::TextureView,
    side: u32,
}

/// A re-sweep of the light map's sun plane in flight: the angle it is for and where the plane
/// will arrive.
struct Sweep {
    angle: f32,
    result: mpsc::Receiver<Vec<u8>>,
}

/// The per-instance stream, grown as needed.
struct Instances {
    buffer: wgpu::Buffer,
    capacity: u64,
}

/// The per-frame scratch of [`GpuRenderer::render_to`] (framerate-r45): the culls' lists, the
/// runs and the instance stream, kept between frames so a render allocates nothing and grows no
/// capacity while it culls. Every list is cleared and refilled each frame.
#[derive(Default)]
struct CullScratch {
    mesh_per_node: Vec<usize>,
    /// Last frame's drawn/hidden state per node: a node that became hidden or shown since is what
    /// marks the kept shadow map dirty when it is a still caster
    /// (`RENDER-01-R28-nodevis-1`).
    node_shown: Vec<bool>,
    visible: Vec<usize>,
    distance_of: Vec<f32>,
    terrain_nodes: Vec<usize>,
    still: Vec<usize>,
    moving: Vec<usize>,
    reflection_nodes: Vec<usize>,
    water_figures: Vec<(usize, Vec3)>,
    /// The scene's figure nodes in scene order, one walk per frame (cpuframe-r46): the
    /// water's wading figures and the skinner's per-figure position both read them.
    figure_nodes: Vec<usize>,
    /// First figure node per mesh, in scene order (the skinner's per-figure position
    /// lookup; was a rescan of every node for every posed figure).
    figure_mesh_node: BTreeMap<usize, usize>,
    slot_of: Vec<u32>,
    stream: Vec<InstanceData>,
    translucent: Vec<Translucent>,
    water_draws: Vec<Translucent>,
    other_draws: Vec<Translucent>,
    visible_runs: Vec<(usize, u32, u32)>,
    still_runs: Vec<(usize, u32, u32)>,
    moving_runs: Vec<(usize, u32, u32)>,
    reflection_runs: Vec<(usize, u32, u32)>,
    figure_draws: Vec<FigureDraw>,
    terrain_runs: Vec<(u32, u32)>,
}

/// A translucent submesh to draw: its distance from the eye, its node and its submesh.
type Translucent = (f32, usize, usize);

/// The water submeshes the last frame's draw list carried, by kind: lakes' first passes, the
/// sea, the lakes' second passes (RENDER-01-67; the probe's `render.water`).
static WATER_DRAW_KINDS: [std::sync::atomic::AtomicU32; 3] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 3];

/// The water submeshes the frame's translucent list held, and how many the blend/sheet filter
/// dropped (the probe's `render.water.translucent`; a second pass that draws nothing shows here).
static WATER_LIST_KINDS: [std::sync::atomic::AtomicU32; 4] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 4];

/// The last frame's water draw counts, [`WATER_DRAW_KINDS`]' order (lakes, sea, second pass), and
/// the water submeshes its translucent list held (`[lake, sea, second, other]`; the second pass
/// that the blend/sheet filter drops shows a 0 here while the scene holds the submeshes).
pub fn water_draw_stats() -> (u32, u32, u32) {
    let read = |i: usize| {
        WATER_DRAW_KINDS
            .get(i)
            .map_or(0, |c| c.load(std::sync::atomic::Ordering::Relaxed))
    };
    (read(0), read(1), read(2))
}

/// [`WATER_LIST_KINDS`]: the water submeshes the frame's translucent list held.
pub fn water_list_stats() -> (u32, u32, u32) {
    let read = |i: usize| {
        WATER_LIST_KINDS
            .get(i)
            .map_or(0, |c| c.load(std::sync::atomic::Ordering::Relaxed))
    };
    (read(0), read(1), read(2))
}

/// The water's mirror plane for one view, kept between a frame's two asks (perf-r47).
#[derive(Clone, Copy, PartialEq)]
struct MirrorLevel {
    key: ([u32; 3], [u32; 3], [u32; 3], u32, u32),
    level: Option<f32>,
}

/// A handle to one of a renderer's textures, for a same-map rebuild to share (PERF-01-SCENE-47).
/// The name and size identify the content (a texture's pixels are a function of its file); the
/// handle keeps the GPU memory alive while both renderers point at it. Cheap to clone - a
/// refcount bump, not a copy of the pixels.
#[derive(Clone)]
pub struct SharedTexture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub texture: wgpu::Texture,
}

/// The uploaded scene and its render pipelines (one per [`Blend`]).
static STREAM_SOURCE_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STREAM_FILL_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub struct GpuRenderer {
    /// The format's pipelines (the Extreme set is made from them on first use).
    pipes: Arc<Pipelines>,
    /// The Extreme levels' resources (`crate::xlight`), made on the first frame that asks.
    xlight: Mutex<Option<Arc<crate::xlight::Resources>>>,
    pipelines: Vec<wgpu::RenderPipeline>,
    terrain_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    /// The near cascade's shadow pipeline: its cut-outs take the drawn outline, so a
    /// swaying bush's shadow keeps the silhouette its colour pass draws (lane
    /// shadowflicker82).
    shadow_pipeline_outline: wgpu::RenderPipeline,
    silhouette_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    /// The nodes whose faint silhouette the shine-through setting draws (ours, UI-01): the
    /// owned and selected units' scene nodes, empty while the setting is off.
    /// Each entry is `(scene node, side)` — 1 the player's own (green), 2 neutral (yellow),
    /// 3 hostile (red); the tint the silhouette pass draws that node with (worldfx-r47).
    silhouette_nodes: Vec<(usize, u8)>,
    /// The mirror plane the last ask found, with the view it was found for (perf-r47): the
    /// window asks `drawn_figure_nodes` and then `render_to` with one view, and the water's
    /// plane raycast (35 rays per water level) was paid twice for the same answer.
    mirror_level: Mutex<Option<MirrorLevel>>,
    /// The sky's views and cube, and the water's pipeline (RENDER-01-11/13).
    sky: crate::environment::SkyGpu,
    water: crate::fluid::gpu::FluidGpu,
    /// The planar reflection pass (RENDER-01-23): single-sample pipelines (the water's mirror
    /// target is not multisampled), the mirror camera's frame uniform, and its target.
    reflection_object: wgpu::RenderPipeline,
    /// The black sheets in the mirror (`Pipelines::reflection_sheet`).
    reflection_sheet: wgpu::RenderPipeline,
    reflection_terrain: wgpu::RenderPipeline,
    reflection_sky: wgpu::RenderPipeline,
    reflection_buffer: wgpu::Buffer,
    reflection_group: wgpu::BindGroup,
    reflection_targets: Mutex<Option<ReflectionTargets>>,
    /// How many mirror targets this renderer has made (their [`ReflectionTargets::epoch`]).
    reflection_epoch: std::sync::atomic::AtomicU64,
    reflection_enabled: bool,
    /// Whether metal and glass materials reflect (RENDER-01-25; the cost rig's `OPENFORCE_METAL`
    /// A/B, like [`GpuRenderer::reflection_enabled`] for the water).
    metal_enabled: bool,
    /// Each material's blend, by material index.
    material_blends: Vec<(Blend, bool)>,
    /// Whether the water pipeline draws a material, by material index.
    material_water: Vec<bool>,
    /// Whether a material is a ground decal's, by material index ([`ground_decal_materials`]).
    material_decal: Vec<bool>,
    /// Whether a material draws through [`SHEET_PIPELINE`], by material index.
    material_sheet: Vec<bool>,
    /// Whether a material culls its back faces, by material index (RENDER-01-29 4d).
    material_cull: Vec<bool>,
    /// Whether a material depth-tests, by material index (RENDER-01-29 4c: flag bit 1).
    material_depth_test: Vec<bool>,
    /// The other four address-mode samplers (mirror, clamp, border, mirror-once), beside
    /// `sampler` (wrap, mode 0): a material binds the sampler its block asks for
    /// ([`crate::scene::TextureAddress`]). No shipped block leaves mode 0, so in play every
    /// material binds `sampler` as before.
    address_samplers: [wgpu::Sampler; 4],
    /// Each material's Extreme figure fx, by material index ([`crate::figure_fx`]).
    material_fx: Vec<crate::figure_fx::FigureFx>,
    /// Whether the last frame wrote an ember pulse (so switching Extreme off writes zeros once).
    ember_drawn: std::sync::atomic::AtomicBool,
    /// The clock the water and the clouds move by, when pinned ([`GpuRenderer::set_clock`]).
    clock: Option<f32>,
    /// The seconds the game speed has put the wall-clock motion ahead (CORE-01-15).
    pace_offset: f64,
    /// Each mesh's bounding sphere in its own space (centre, radius), for culling and ordering.
    mesh_bounds: Vec<Option<(Vec3, f32)>>,
    /// Half of each mesh's height (its bounds along the scene's up axis): a figure's size on
    /// screen. The sphere's radius is no measure of it, the bind pose standing with its arms out.
    mesh_half_heights: Vec<f32>,
    /// Whether a material casts a shadow ([`caster_materials`]), by material index.
    material_caster: Vec<bool>,
    /// Whether a mesh has a submesh that casts a shadow.
    mesh_casts: Vec<bool>,
    /// Whether a mesh's materials are overlay markers drawn unlit ([`crate::scene::Material::unlit`]):
    /// every submesh's material ignores the scene light, so the instance stream marks the node unlit.
    mesh_unlit: Vec<bool>,
    /// The maximum foliage sway of a mesh's materials (0 = no sway). A swaying mesh is a caster
    /// in the frame's own shadow map, so its shadow follows the crown (RENDER-01-30;
    /// `OPENFORCE_TREE_SHADOW=0` measures the tree's shadow by switching it off).
    mesh_sway: Vec<f32>,
    frame_bind_group: wgpu::BindGroup,
    frame_buffer: wgpu::Buffer,
    shadow_bind_group: wgpu::BindGroup,
    shadow: ShadowMaps,
    /// The world point the sun box's texel grid hangs on, held from frame to frame at the
    /// High level (RENDER-01-100, [`sun_view_projection_held`]).
    box_anchor: Mutex<Option<Vec3>>,
    /// The sun box the kept shadow map was drawn for (`None`: it holds nothing).
    kept_shadow: Mutex<Option<[[f32; 4]; 4]>>,
    /// The last frame's sun box.
    last_box: Mutex<Option<[[f32; 4]; 4]>>,
    /// Set when a still caster moved since the kept shadow map was drawn.
    still_moved: AtomicBool,
    instances: Mutex<Instances>,
    /// The culls' lists and the instance stream, reused between frames (framerate-r45).
    cull_scratch: Mutex<CullScratch>,
    /// The GPU pass timestamps (`OPENFORCE_GPU_PROFILE=1`, when the device has them).
    gpu_timer: Option<crate::perf::GpuTimer>,
    /// The CPU spans of the last [`GpuRenderer::render_to`].
    timings: Mutex<crate::perf::Spans>,
    node_count: usize,
    node_kinds: Vec<NodeKind>,
    /// Each node's mesh, so [`GpuRenderer::set_node_transforms`] can tell a change that belongs in
    /// the kept shadow map of the still casters from a mover's, which is free
    /// (`RENDER-01-R28-nodevis-1`).
    node_meshes: Vec<usize>,
    /// The scene camera and the per-node transforms, so the view-projection is recomputed for
    /// each render's aspect ratio rather than baked at upload time.
    camera: crate::camera::Camera,
    node_transforms: Vec<Mat4>,
    /// How far each node is faded out (`0` drawn whole, `1` gone): an effect's target colour
    /// (EFFECT-01-10), drawn as a screen-door dissolve.
    node_fades: Vec<f32>,
    /// Each node's own shade ([`GpuRenderer::set_node_looks`]), 0 past its end.
    node_looks: Vec<u16>,
    /// The visual effects pass (EFFECT-01-11), when an effect library is attached.
    effects: Option<crate::effects::EffectRenderer>,
    /// The sun's light shafts (ours), for a world with a clock.
    shafts: Option<crate::shafts::ShaftGpu>,
    /// The volumetric clouds (lane clouds-r46, [`crate::clouds`]): the march, its depth-aware
    /// upsample and the composite over the sky.
    clouds: Option<crate::clouds::CloudGpu>,
    /// The cloud quality setting in force ([`crate::clouds::CloudQuality`], the video options'
    /// "clouds" row; `OPENFORCE_CLOUDS` at start).
    cloud_quality: crate::clouds::CloudQuality,
    /// The rain and snow particles (RENDER-09-01, [`crate::precip`]).
    precip: crate::precip::PrecipGpu,
    /// The wind's ambient particles (RENDER-04 V-07, [`crate::ambient`]): leaves over the trees,
    /// dust in the open, embers at a fire.
    ambient: crate::ambient::AmbientGpu,
    /// The ground traces (TRACES-01, ours).
    ground_marks: crate::ground_marks::MarksGpu,
    /// The ground's wetness and snow cover maps (RENDER-09-02, [`crate::wetness`]).
    wet_maps: crate::wetness::WetMaps,
    /// The fog of war veil (G2, [`crate::fogveil`]).
    fog_veil: crate::fogveil::FogVeilGpu,
    /// The environment director (RENDER-03-18): the weather in force, blending between kinds on
    /// the sim clock, and everything the weather, the wind and the water share.
    weather: crate::orchestra::Director,
    /// Whether precipitation shows at all (the video setting's "weather effects" row,
    /// RENDER-09-05): off keeps the sky and the light state; the drops, the flakes and the
    /// surfaces' answer stay off.
    precipitation: bool,
    /// The rain's quality (RENDER-09-11): how many of the drop layers' slots draw.
    rain_quality: crate::precip::RainQuality,
    /// The sim's seconds (the game tick at its fixed 10 Hz): the weather's own clock.
    sim: f32,
    meshes: Vec<Option<GpuMesh>>,
    /// The shared buffers of the figures' meshes (perf5-r41).
    figure_arenas: FigureArenas,
    /// The figures' GPU skinning (ours, perf4-r40, [crate::skinning]): the poses waiting for
    /// the next frame's compute pass and each figure mesh's uploaded source.
    skinner: Mutex<crate::skinning::GpuSkinner>,
    /// The talking figures' overlay slots and their uniform (faceF1-r41, `face_morph.rs`).
    faces: Mutex<crate::face_morph::FaceSlots>,
    face_buffer: wgpu::Buffer,
    materials: Vec<wgpu::BindGroup>,
    /// The water's material bind groups and their mapping (RENDER-01-R28-matlook-1/2): three-entry
    /// layouts, kept apart from `materials` so a water draw binds under the 16-sampled-texture
    /// limit. `water_material_of[i]` is the entry for scene material `i`, `None` for a material
    /// that is not water.
    water_materials: Vec<(wgpu::BindGroup, wgpu::Buffer)>,
    water_material_of: Vec<Option<usize>>,
    /// The refractive materials' pass ([`crate::refract`]): `None` for a scene without one (every
    /// SF1 scene), which then builds and draws nothing of it.
    refract: Option<crate::refract::RefractGpu>,
    terrain: Option<GpuTerrain>,
    light: SceneLight,
    world_light: bool,
    /// The light map parameters of the frame's light ([`GpuRenderer::set_day_fraction`]): the
    /// sun's elevation and the weather's contrast curve, from which the veil's mist takes the
    /// ground's flat light (FOG-01-VEIL-4).
    lightmap_params: LightmapParams,
    /// The camera's distance to its focus, which shifts the fog curve (RENDER-01-10); `None`
    /// takes it from the camera's target.
    fog_shift: Option<f32>,
    /// The day the light was last taken at ([`held_light_day`]) and the sun of the frame's own
    /// day, which the shadow box follows; `None` after [`GpuRenderer::set_light`].
    lit_day: Option<f32>,
    shadow_sun_dir: Option<[f32; 3]>,
    /// The frame's own continuous sun (lane shadowflicker82, ours): the sun the near cascade
    /// is built from, because that map is redrawn every frame, so holding the sun in steps
    /// would only make its texel grid jump. The wide box keeps the held sun above.
    live_sun_dir: Option<[f32; 3]>,
    /// The original's shadow box half width for this frame's camera mode
    /// ([`GpuRenderer::set_original_shadow_half`]).
    original_shadow_half: Option<f32>,
    /// The distance along the view our sun box centres on and sizes itself by
    /// ([`GpuRenderer::set_shadow_focus`]).
    shadow_focus: Option<f32>,
    /// The sun angle the light map's sun plane was last swept for, and a sweep in flight.
    swept_angle: Mutex<Option<f32>>,
    sweep: Mutex<Option<Sweep>>,
    target_format: wgpu::TextureFormat,
    /// The main pass's sample count (1 when the adapter cannot multisample the target).
    samples: u32,
    targets: Mutex<Option<Targets>>,
    /// The post-process resolve of the scene image (ours, V-10, RENDER-01-R28-visaa31-1): built
    /// while `Graphic.PostAA` or `Graphic.Sharpness` asks for it, and the images the scene is
    /// drawn through while it does.
    post_aa: Mutex<Option<std::sync::Arc<crate::post_aa::PostChain>>>,
    /// The display's top over white (bits of an `f32`), for Lighting Extreme's tone curve.
    display_peak: std::sync::atomic::AtomicU32,
    stats: Mutex<RenderStats>,
    started: std::time::Instant,
    /// The main pass's clear alpha (1 = opaque; 0 for a preview on the screen art).
    clear_alpha: f32,
    /// What a grown scene needs to upload only its new part ([`GpuRenderer::extend`]): the
    /// material layout and sampler, the white fallback, each texture's view and identity, each
    /// mesh's identity, the terrain's.
    material_bgl: wgpu::BindGroupLayout,
    /// The water's own material layout (RENDER-01-R28-matlook-1/2): three entries, so its
    /// fragment stage stays under the downlevel 16-sampled-texture limit.
    water_material_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The lowest mip the sampler above was made with ([`crate::quality::texture_min_lod`]). A
    /// live Texture quality switch between Low and Medium changes it; a renderer whose sampler
    /// no longer matches is rebuilt rather than grown ([`GpuRenderer::extend`]), and the
    /// rebuild shares every texture, so nothing is read or uploaded again (texswap36).
    sampler_lod: f32,
    white_view: wgpu::TextureView,
    texture_views: Vec<wgpu::TextureView>,
    /// The same textures read as numbers, for a normal map (RENDER-01-R28-matlook-2).
    texture_linear: Vec<wgpu::TextureView>,
    texture_keys: Vec<(String, u32, u32)>,
    /// The scene indices of the textures taken from an earlier renderer by name and size
    /// (PERF-01-SCENE-47): the streamed upload leaves them alone, their content is already there.
    /// Indices, not names: a later growth can bring the same file again as a texture of its own
    /// (a building placed after a load), and that one still has to be filled.
    reused: std::collections::BTreeSet<usize>,
    /// The one GPU texture of each file streamed so far (PERF-01-97).
    streamed_files: StreamedFiles,
    /// The scene textures of face heads that joined by [`GpuRenderer::extend`] as placeholders
    /// (FACE-02-36): the hand-over's slices fill them, one per slice, from the levels their
    /// loader thread staged ([`stage_head_texture`]).
    deferred_heads: std::collections::BTreeSet<usize>,
    /// How many of the scene's textures [`GpuRenderer::upload_released`] has already looked at:
    /// a scene that grew (`extend`) only has the textures past it left to fill.
    streamed_seen: std::sync::atomic::AtomicUsize,
    mesh_keys: Vec<(String, usize, usize)>,
    terrain_key: Option<(usize, usize, usize)>,
    /// A fingerprint of the terrain's heights at build time (PERF-01-SCENE-47): the hand-over
    /// tells a reload of the same map from a different map by it.
    terrain_hash: u32,
    /// Kept alive for the lifetime of the bind groups that reference them.
    _textures: Vec<wgpu::Texture>,
    _color_buffers: Vec<wgpu::Buffer>,
    /// The terrain's ground arrays this build left empty for [`GpuRenderer::fill_ground`]
    /// (perf-r48). Empty once they are filled.
    pending_ground: Vec<GroundFill>,
    /// The screen-space ambient occlusion (lane visao31): its fixed result image, the depth
    /// prepass's pipeline and the resolve pass. Its image is bound in every material group; the
    /// passes encode only while [`crate::quality::ao`] is on.
    ao: crate::ao::AoPass,
    /// Whether a material's texture may hold holes (a leaf, a hair card), by material index: the
    /// AO depth prepass skips those submeshes (a leaf card's whole quad would occlude).
    material_holes: Vec<bool>,
    /// The cautious bloom (lane visao31), built only when [`crate::quality::bloom`] is on: it
    /// adds the light above white back over the frame's linear target.
    bloom: Option<crate::bloom::BloomChain>,
}

/// The sample count the adapter supports for both the colour format and depth, up to
/// [`MSAA_SAMPLES`].
/// `OPENFORCE_MSAA=off` draws single-sampled (the stock game's look; the fog veil's
/// single-sample path is checked with it).
fn supported_samples(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> u32 {
    if std::env::var("OPENFORCE_MSAA").is_ok_and(|v| v == "off") {
        return 1;
    }
    let colour = adapter.get_texture_format_features(format).flags;
    let depth = adapter
        .get_texture_format_features(wgpu::TextureFormat::Depth32Float)
        .flags;
    [MSAA_SAMPLES, 2]
        .into_iter()
        .find(|&n| colour.sample_count_supported(n) && depth.sample_count_supported(n))
        .unwrap_or(1)
}

/// The ground overlay's two data textures (`terrain_overlay::TerrainOverlay`): the block index
/// (`R32Uint`, one texel a block) and the layer records (`Rgba32Uint`, two texels a record, laid
/// row-major over a square). An empty overlay uploads one zero texel each: count 0 everywhere,
/// so the shader keeps its cell blend.
fn overlay_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    surface: &crate::terrain_blend::TerrainSurface,
) -> (wgpu::Texture, wgpu::Texture) {
    let o = &surface.overlay;
    let usable = o.blocks > 0 && o.index.len() == o.blocks * o.blocks && !o.records.is_empty();
    let (blocks, index) = if usable {
        (
            o.blocks as u32,
            bytemuck::cast_slice::<u32, u8>(&o.index).to_vec(),
        )
    } else {
        (1, vec![0u8; 4])
    };
    let index = data_texture(
        device,
        queue,
        "sf-render terrain overlay index",
        blocks,
        wgpu::TextureFormat::R32Uint,
        4,
        &index,
    );
    let texels = if usable { o.records.len() * 2 } else { 1 };
    let side = ((texels as f64).sqrt().ceil() as u32).max(1);
    let mut words: Vec<u32> = Vec::with_capacity((side * side * 4) as usize);
    if usable {
        for r in &o.records {
            words.extend_from_slice(r);
        }
    }
    words.resize((side * side * 4) as usize, 0);
    let records = data_texture(
        device,
        queue,
        "sf-render terrain overlay records",
        side,
        wgpu::TextureFormat::Rgba32Uint,
        16,
        bytemuck::cast_slice(&words),
    );
    (index, records)
}

fn data_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    side: u32,
    format: wgpu::TextureFormat,
    bytes_per_texel: u32,
    data: &[u8],
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * bytes_per_texel),
            rows_per_image: Some(side),
        },
        wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
    );
    texture
}

/// Whether the terrain is drawn after the objects and figures when no silhouettes are on
/// (`OPENFORCE_TERRAIN_LATE=0` turns it off; read once).
fn terrain_late() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_TERRAIN_LATE").map_or(true, |v| v != "0"))
}

/// Whether water boxes the terrain hides are left out of the mirror's rectangle. Off unless
/// `OPENFORCE_MIRROR_OCCLUDE=1` (read once): the heightfield sight lines cost the render thread
/// ~4.5 ms a frame at 4K and the RPG close-up's scissor stayed the whole target either way
/// (PERF-01-GPU-61, lead's merged measurement: frame p50 22.7 -> 16.2 ms with it off).
fn mirror_occlusion_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_MIRROR_OCCLUDE").is_ok_and(|v| v == "1"))
}

/// Whether the mirror pass is scissored to the water's reach (`OPENFORCE_MIRROR_SCISSOR=0`
/// draws all of it; read once).
fn mirror_scissor_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_MIRROR_SCISSOR").map_or(true, |v| v != "0"))
}

/// What the mirror pass draws this frame (PERF-01-GPU-61, PERF-01-WATER-16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MirrorScissor {
    /// All of the target: the water's rectangle cannot be bounded (the camera inside a box,
    /// water so near that the lookup's carry reaches the camera plane), or the switch is off.
    Whole,
    /// The part of the target the water's lookups can reach, in target pixels.
    Rect(u32, u32, u32, u32),
    /// No water is in the view's frustum: nothing reads the mirror, so the pass is skipped.
    NoWater,
}

/// Whether every 64th mirror pass prints what it drew (`OPENFORCE_MIRROR_LOG=1`, read once): the
/// measurement switch of PERF-01-WATER-16.
fn mirror_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_MIRROR_LOG").is_ok_and(|v| v == "1"))
}

/// One `[mirror]` line: the scissor this frame, and the share of the target it covers.
fn log_mirror(scissor: MirrorScissor, target: (u32, u32)) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FRAME: AtomicU64 = AtomicU64::new(0);
    if !FRAME.fetch_add(1, Ordering::Relaxed).is_multiple_of(64) {
        return;
    }
    let (tw, th) = (f64::from(target.0.max(1)), f64::from(target.1.max(1)));
    match scissor {
        MirrorScissor::Whole => eprintln!("[mirror] whole {tw:.0}x{th:.0}"),
        MirrorScissor::NoWater => eprintln!("[mirror] skipped (no water in view)"),
        MirrorScissor::Rect(x, y, w, h) => eprintln!(
            "[mirror] rect {x},{y} {w}x{h} of {tw:.0}x{th:.0} ({:.1}%)",
            100.0 * f64::from(w) * f64::from(h) / (tw * th)
        ),
    }
}

/// The mirror target's size for a `width x height` frame (PERF-01-GPU-61: the frame times the
/// guard band, over the reflection's scale).
fn reflection_target_size(width: u32, height: u32) -> (u32, u32) {
    let scale = crate::fluid::gpu::reflection_scale().max(1);
    let g = crate::fluid::gpu::mirror_guard();
    (
        ((width as f32 * g) as u32 / scale).max(1),
        ((height as f32 * g) as u32 / scale).max(1),
    )
}

/// A stage's ground array texture, made but not filled: [`write_ground_layer`] fills one layer
/// (PERF-01-SCENE-47, perf-r48: the fill of a map's ground is 1.0-1.5 s and runs in slices).
/// `normal` plans the ground's generated normal bundle instead (`RENDER-01-83`: BC5, linear,
/// capped at [`crate::ground_array::NORMAL_SIDE`]).
fn ground_texture(
    device: &wgpu::Device,
    stage: &'static str,
    layers: &[crate::scene::TextureData],
    normal: bool,
) -> R<(wgpu::Texture, crate::ground_array::Stage)> {
    let blocks = device
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let max_side = device.limits().max_texture_dimension_2d;
    let plan = if normal {
        crate::ground_array::Stage::plan_normal(layers, blocks, max_side)?
    } else {
        crate::ground_array::Stage::plan(layers, blocks, max_side)?
    };
    // One line a run, so a log says which form the ground went up as, and what it costs.
    eprintln!(
        "render: the ground array ({stage}): {} layers in {} slices of {side}x{side}, {} mips, {}, {:.1} MiB",
        layers.len(),
        plan.count,
        plan.levels,
        plan.label(),
        plan.bytes() as f64 / 1_048_576.0,
        side = plan.side,
    );
    if let Ok(mut arrays) = GROUND_ARRAYS.lock() {
        arrays.retain(|a| a.stage != stage);
        arrays.push(GroundArrayNote {
            stage,
            layers: layers.len(),
            slices: plan.count,
            side: plan.side,
            mips: plan.levels,
            form: plan.label(),
            bytes: plan.bytes(),
        });
    }
    let texture = ground_array(
        device,
        plan.format(),
        plan.side,
        plan.side,
        plan.count,
        plan.levels,
    );
    Ok((texture, plan))
}

/// The shape of one of the terrain's two ground arrays (the probe `render.ground.arrays`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroundArrayNote {
    pub stage: &'static str,
    pub layers: usize,
    pub slices: u32,
    pub side: u32,
    pub mips: u32,
    pub form: &'static str,
    pub bytes: u64,
}

static GROUND_ARRAYS: std::sync::Mutex<Vec<GroundArrayNote>> = std::sync::Mutex::new(Vec::new());

/// The last terrain's ground arrays.
pub fn ground_arrays() -> Vec<GroundArrayNote> {
    GROUND_ARRAYS.lock().map(|a| a.clone()).unwrap_or_default()
}

/// An empty ground array of `count` layers of `w`x`h` texels. It can be a copy's source
/// (`COPY_SRC`): [`GpuRenderer::grow_ground_layers`] makes a larger array and copies the layers
/// the smaller one held.
fn ground_array(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    w: u32,
    h: u32,
    count: u32,
    levels: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sf-render ground layers"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: count,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// A new ground array of `old`'s size plus `extra` layers: the layers before `insert_at` are
/// copied to the same place, the layers from it on move up by `extra`, and the `extra` new layers
/// are written into the gap. Copies run on the GPU, every mip level, in one submission.
fn grown_ground_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    old: &wgpu::Texture,
    insert_at: u32,
    new_layers: &[crate::scene::TextureData],
) -> R<wgpu::Texture> {
    let (w, h, count) = (old.width(), old.height(), old.depth_or_array_layers());
    let extra = new_layers.len() as u32;
    let grown = ground_array(
        device,
        old.format(),
        w,
        h,
        count + extra,
        old.mip_level_count(),
    );
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("sf-render ground growth"),
    });
    for level in 0..old.mip_level_count() {
        let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
        // (first layer in `old`, first layer in `grown`, layers)
        for (from, to, n) in [
            (0, 0, insert_at),
            (insert_at, insert_at + extra, count - insert_at),
        ] {
            if n == 0 {
                continue;
            }
            let at = |texture, z| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d { x: 0, y: 0, z },
                aspect: wgpu::TextureAspect::All,
            };
            encoder.copy_texture_to_texture(
                at(old, from),
                at(&grown, to),
                wgpu::Extent3d {
                    width: lw,
                    height: lh,
                    depth_or_array_layers: n,
                },
            );
        }
    }
    queue.submit([encoder.finish()]);
    for (i, layer) in new_layers.iter().enumerate() {
        write_ground_layer(queue, &grown, insert_at as usize + i, layer)?;
    }
    Ok(grown)
}

/// New ground layers for a built terrain ([`GpuRenderer::grow_ground_layers`]).
#[derive(Clone, Copy, Debug)]
pub struct GroundGrowth<'a> {
    /// Where the new layers go: the layers from this index on move up by `base.len()`. A new
    /// ground goes at the terrain's `d_variant_from` (before the `...D` tail, which moves up and
    /// so keeps being the tail), a new `...D` ground at the end of the array.
    pub insert_at: usize,
    /// The new layers are `...D` grounds: they join the tail and `d_variant_from` stays. (A base
    /// ground moves it up with the tail.)
    pub d_variant: bool,
    /// The new layers' base pictures, in the size of the layers already built.
    pub base: &'a [crate::scene::TextureData],
    /// Their second stages (one per new layer). A terrain whose second stage is its base (no
    /// array of its own) takes these only when they equal `base`.
    pub detail: &'a [crate::scene::TextureData],
}

/// The terrain's bind group inputs other than the two ground arrays, kept so a grown array can
/// have its bind group made again.
struct TerrainBindParts {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    lightmap_sampler: wgpu::Sampler,
    layers: wgpu::TextureView,
    weights: wgpu::TextureView,
    lightmap: wgpu::TextureView,
    contact: wgpu::TextureView,
    overlay_index: wgpu::TextureView,
    overlay_records: wgpu::TextureView,
    /// Where each layer is in the two arrays ([`crate::ground_array::table`]).
    table: wgpu::TextureView,
}

impl TerrainBindParts {
    fn bind_group(
        &self,
        device: &wgpu::Device,
        ground: &wgpu::Texture,
        second: &wgpu::Texture,
        normal: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let array = |t: &wgpu::Texture| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let (ground_view, second_view, normal_view) = (array(ground), array(second), array(normal));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        use wgpu::BindingResource::{Sampler, TextureView};
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render terrain"),
            layout: &self.layout,
            entries: &[
                entry(0, TextureView(&ground_view)),
                entry(1, Sampler(&self.sampler)),
                entry(2, TextureView(&self.layers)),
                entry(3, TextureView(&self.weights)),
                entry(4, TextureView(&self.lightmap)),
                entry(5, Sampler(&self.lightmap_sampler)),
                entry(6, TextureView(&second_view)),
                entry(7, TextureView(&self.contact)),
                entry(8, TextureView(&self.overlay_index)),
                entry(9, TextureView(&self.overlay_records)),
                entry(10, TextureView(&self.table)),
                entry(11, TextureView(&normal_view)),
            ],
        })
    }
}

/// Write `layer` into `texture`'s array slice `index` ([`crate::ground_array::write_layer`]).
fn write_ground_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    index: usize,
    layer: &crate::scene::TextureData,
) -> R<()> {
    let index = u32::try_from(index).map_err(|_| {
        err(
            ErrorKind::Schema,
            "a ground array has more than 2^32 layers",
        )
    })?;
    crate::ground_array::write_layer(queue, texture, index, layer)
}

/// The layer table's texture ([`crate::ground_array::table`]).
fn ground_table(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    table: &[[u8; 4]],
) -> wgpu::TextureView {
    data_texture(
        device,
        queue,
        "sf-render ground table",
        crate::ground_array::TABLE_SIDE,
        wgpu::TextureFormat::Rgba8Uint,
        4,
        bytemuck::cast_slice(table),
    )
    .create_view(&wgpu::TextureViewDescriptor::default())
}

/// One ground array a rebuild left for [`GpuRenderer::fill_ground`] (perf-r48).
struct GroundFill {
    /// Which of the terrain's own textures the array is (`GpuTerrain::_textures`).
    slot: usize,
    /// The detail stage's array (the second one), not the base.
    detail: bool,
    /// The generated normal bundle (`RENDER-01-83`): `surface.normal_layers`.
    normal: bool,
    /// The next layer to write.
    at: usize,
    /// How many layers the terrain has.
    layers: usize,
    /// Each layer's slice in the array ([`crate::ground_array::Stage::place`]).
    slices: Vec<u32>,
}

fn slices_of(stage: &crate::ground_array::Stage) -> Vec<u32> {
    stage.place.iter().map(|(slice, _)| *slice).collect()
}

/// The normal bundle's slices (`RENDER-01-83`): the second stage's, in layer order - the shader
/// reads the second-stage slice byte from `ground_table`, so the two arrays must agree cell for
/// cell even though their sides differ (the bundle is capped at 256²).
fn normal_slices(
    normal: &crate::ground_array::Stage,
    second: &crate::ground_array::Stage,
) -> R<Vec<u32>> {
    if normal.place.len() != second.place.len() || normal.count != second.count {
        return Err(err(
            ErrorKind::Schema,
            "the ground's normal bundle does not cover the second stage's layers",
        ));
    }
    Ok(second.place.iter().map(|(slice, _)| *slice).collect())
}

fn texture_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, kind: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(kind),
        count: None,
    }
}

/// The filtering every world texture is sampled with: linear in both directions, linear between
/// mips, and anisotropic 8x (ours, RENDER-01; the owner's round-46 finding removed the filtering
/// setting, so this is the one sampler the world draws with).
pub fn world_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    world_sampler_mode(device, crate::scene::TextureAddress::Wrap)
}

/// One world sampler in a material block's address mode (RENDER-01-29 4c, 0x00AFA610: modes
/// 0..=4 as D3D WRAP/MIRROR/CLAMP/BORDER/MIRRORONCE), with the world filtering above.
fn world_sampler_mode(
    device: &wgpu::Device,
    address: crate::scene::TextureAddress,
) -> wgpu::Sampler {
    use crate::scene::TextureAddress;
    let mode = match address {
        TextureAddress::Wrap => wgpu::AddressMode::Repeat,
        TextureAddress::Mirror => wgpu::AddressMode::MirrorRepeat,
        TextureAddress::Clamp => wgpu::AddressMode::ClampToEdge,
        // WebGPU has no mirror-clamp mode, and border needs a device feature this renderer
        // does not ask for: both fall back to the nearest mode wgpu offers. Neither occurs
        // in a shipped block (mode 0 throughout), so shipped scenes are unaffected.
        TextureAddress::Border => wgpu::AddressMode::ClampToEdge,
        TextureAddress::MirrorOnce => wgpu::AddressMode::MirrorRepeat,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("sf-render world sampler (anisotropic 8x)"),
        address_mode_u: mode,
        address_mode_v: mode,
        address_mode_w: mode,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: anisotropy(),
        // The low texture level (settings) starts at the second mip.
        lod_min_clamp: crate::quality::texture_min_lod(),
        ..Default::default()
    })
}

/// The samplers for address modes 1..=4 (beside the wrap `sampler` the renderer keeps).
fn address_samplers(device: &wgpu::Device) -> [wgpu::Sampler; 4] {
    use crate::scene::TextureAddress;
    [
        world_sampler_mode(device, TextureAddress::Mirror),
        world_sampler_mode(device, TextureAddress::Clamp),
        world_sampler_mode(device, TextureAddress::Border),
        world_sampler_mode(device, TextureAddress::MirrorOnce),
    ]
}

/// The sampler a material binds: its block's address mode (RENDER-01-29 4c).
fn sampler_for<'a>(
    wrap: &'a wgpu::Sampler,
    modes: &'a [wgpu::Sampler; 4],
    address: crate::scene::TextureAddress,
) -> &'a wgpu::Sampler {
    use crate::scene::TextureAddress;
    match address {
        TextureAddress::Wrap => wrap,
        TextureAddress::Mirror => &modes[0],
        TextureAddress::Clamp => &modes[1],
        TextureAddress::Border => &modes[2],
        TextureAddress::MirrorOnce => &modes[3],
    }
}

/// The shadow maps' comparison sampler.
fn shadow_sampler_descriptor() -> wgpu::SamplerDescriptor<'static> {
    wgpu::SamplerDescriptor {
        label: Some("sf-render shadow sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    }
}

/// Whether Lighting Extreme draws its shadow parts: only with the Shadows level High (ours,
/// owner 2026-12-08).
fn extreme_shadows() -> bool {
    crate::quality::extreme_lights() && crate::quality::shadows() == crate::quality::Shadows::High
}

/// One light face's casters: the first instance and the mesh runs ([`group_by_mesh_into`]).
type FaceDraws = (u32, Vec<(usize, u32, u32)>);

/// One frame's Extreme state ([`GpuRenderer::extreme_frame`]).
struct ExtremeFrame {
    res: Arc<crate::xlight::Resources>,
    sun_on: bool,
    near_vp: Mat4,
    /// Extreme's own wide cascade's box (lane shadowflicker82 follow-up).
    far_vp: Mat4,
    /// The casting lights by atlas row.
    slots: Vec<Option<crate::xlight::Candidate>>,
    stats: crate::xlight::Stats,
    /// What shows in the air (`crate::xvolume`).
    volume: crate::xvolume::Volume,
}

/// A depth texture for the sun's maps.
fn shadow_texture(device: &wgpu::Device, side: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SHADOW_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// The light map's two planes interleaved for the `Rg8` texture.
fn interleave(sun: &[u8], sky: &[u8]) -> Vec<u8> {
    sun.iter().zip(sky).flat_map(|(s, k)| [*s, *k]).collect()
}

/// The least vertical component of the direction the shadow map is cast along, on the unit
/// vector (RENDER-02-20, src 0x0088A390 [decomp]): the engine's shadow-area function floors the
/// light vector's vertical part at 0.2618 before it normalises it, so a sun nearer the horizon
/// than about 15 degrees still casts at 15 and a shadow is never longer than 3.7 times its caster.
pub const SHADOW_MIN_VERTICAL: f32 = 0.2618;

/// The direction the shadow map is cast along for a sun direction: the sun itself above
/// [`SHADOW_MIN_VERTICAL`], else lifted to it (the engine's rule). Only the shadow's projection
/// takes it; the light's own facing and the light map's sweep keep the true sun.
pub fn shadow_light_direction(sun: Vec3) -> Vec3 {
    let n = sun.normalize_or(Vec3::Y);
    // `OPENFORCE_SHADOW_FLOOR=0` draws the true sun's shadow (the before/after capture pair).
    static FLOOR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let floor =
        *FLOOR.get_or_init(|| std::env::var("OPENFORCE_SHADOW_FLOOR").ok().as_deref() != Some("0"));
    if !floor || n.y.abs() >= SHADOW_MIN_VERTICAL {
        return n;
    }
    let up = if n.y < 0.0 {
        -SHADOW_MIN_VERTICAL
    } else {
        SHADOW_MIN_VERTICAL
    };
    Vec3::new(n.x, up, n.z).normalize_or(Vec3::Y)
}

/// The sun's and the shadow light's elevations in degrees as the last frame's shadow box took them
/// (the bits of two `f32`s; a scenario probe's `render.shadow_light`).
static LAST_SHADOW_ELEVATIONS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// `(sun, shadow light)` elevations in degrees of the last frame's shadow box.
pub fn last_shadow_elevations() -> (f32, f32) {
    (
        f32::from_bits(LAST_SHADOW_ELEVATIONS[0].load(Ordering::Relaxed)),
        f32::from_bits(LAST_SHADOW_ELEVATIONS[1].load(Ordering::Relaxed)),
    )
}

/// The sun direction the shadow box is built from (RENDER-01-71, ours). The High
/// level follows the sun itself, in every frame under the Modern light ([`shadow_glides`]) and in
/// the steps of [`held_shadow_sun`] under the classic one: the still casters are drawn again
/// while the sun moves (0.04..0.33 ms at 4096, shadow26's `world_bench` run). The settings' Normal level keeps the
/// environment's shadows drawn once and steps the sun coarsely (1/24 per axis, about 2.4
/// degrees; r70).
///
/// Until shadow26 the High level was rounded to 1/512 per axis (about 0.11 degrees): at the
/// game's own pace the sun covers that in about half a second, so every shadow stood still and
/// then jumped (the owner's 2026-11-30 report).
fn shadow_sun(sun: Vec3, level: crate::quality::Shadows) -> Vec3 {
    if level != crate::quality::Shadows::Normal {
        return sun.normalize_or(Vec3::Y);
    }
    let q = |v: f32| (v * 24.0).round() / 24.0;
    Vec3::new(q(sun.x), q(sun.y), q(sun.z)).normalize_or(Vec3::Y)
}

/// Whether the shadow box follows the sun in every frame and the ground reads the map between its
/// taps (RENDER-01-100, ours): the High shadow level under the Modern light, whose still casters
/// are then drawn again in every frame the sun moves. The Normal shadow level and the classic
/// light keep the steps of RENDER-01-71, as `OPENFORCE_SHADOW_HELD=1` does (the before/after
/// pair).
fn shadow_glides(level: crate::quality::Shadows) -> bool {
    static HELD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    level == crate::quality::Shadows::High
        && !crate::classic::classic().light
        && !*HELD
            .get_or_init(|| std::env::var("OPENFORCE_SHADOW_HELD").ok().as_deref() == Some("1"))
}

/// The sun box's view-projection for one frame: the sun at `level`, floored at the engine's
/// least elevation, around `centre`.
pub fn sun_box_matrix(
    sun: Vec3,
    level: crate::quality::Shadows,
    centre: Vec3,
    radius: f32,
) -> Mat4 {
    let cast = shadow_light_direction(shadow_sun(sun, level));
    sun_view_projection_snapped(cast, centre, radius, SHADOW_SNAP)
}

/// The sun box's half width (ours) for a focus distance: what the view sees around its centre,
/// in snap steps.
pub fn sun_box_half_width(focus_distance: f32) -> f32 {
    ((focus_distance * 1.6).clamp(25.0, 200.0) / SHADOW_SNAP).ceil() * SHADOW_SNAP + SHADOW_SNAP
}

/// The half width of the original's shadow box under its standard camera at its zoom distance
/// (0x007E6000).
pub fn standard_shadow_half(zoom_distance: f32) -> f32 {
    zoom_distance + ORIGINAL_SHADOW_MARGIN
}

/// The half width of the original's shadow box under its third-person camera (0x007E6080).
pub const THIRD_PERSON_SHADOW_HALF: f32 = 50.0;

/// The half width of the original's shadow box under every camera mode that has no area of its
/// own (the base mode's slot, 0x007E5F90): the scripted (cutscene), dialog, fly and free
/// cameras.
pub const BASE_SHADOW_HALF: f32 = 64.0;

/// The original's shadow map's texel as a world size: 1024 texels (0x0088A0A0) across a box
/// `half_width` either side.
pub fn original_shadow_texel_world(half_width: f32) -> f32 {
    2.0 * half_width / ORIGINAL_SHADOW_TEXELS
}

/// The last frame's original texel in metres (the bits of an `f32`; `render.shadow_motion`).
static LAST_ORIGINAL_TEXEL: AtomicU32 = AtomicU32::new(0);

/// The original's shadow texel the last frame's ground taps were laid out in, metres.
pub fn last_original_shadow_texel() -> f32 {
    f32::from_bits(LAST_ORIGINAL_TEXEL.load(Ordering::Relaxed))
}

/// Which of the sun's two maps a caster is drawn into: the frame's own (redrawn every frame, for
/// what cannot wait) or the kept map of the still casters (redrawn only when the sun's box
/// changes). A figure walks and a plant's crown sways in the wind (RENDER-01-27), so both must be
/// in the frame's map or their shadow would freeze (vis-r26 removed swinging trees entirely; see
/// RENDER-01-30). Every opaque mesh casts, swaying or not.
fn caster_moves(kind: NodeKind, sways: bool) -> bool {
    kind == NodeKind::Figure || kind == NodeKind::Debris || sways
}

/// Whether a node is one the cull keeps in the map of the still casters, so a change of its
/// transform or its visibility must redraw that map (`RENDER-01-R28-nodevis-1`). It is an opaque
/// casting mesh that [`caster_moves`] does not send to the frame's own map: not terrain, not a
/// figure or a debris piece, and - under the level that keeps crowns in the kept map
/// ([`crate::quality::Shadows::Normal`]) - not a swaying plant. A swaying mesh whose shadow the
/// tree-shadow switch turned off casts nothing. A mover, a non-caster and terrain are all free:
/// their own change cannot alter the kept map.
fn kept_shadow_caster(
    kind: NodeKind,
    casts: bool,
    sways: bool,
    level: crate::quality::Shadows,
) -> bool {
    if kind == NodeKind::Terrain || !casts || (sways && !tree_shadow_enabled()) {
        return false;
    }
    let live_sway = sways && level != crate::quality::Shadows::Normal;
    !caster_moves(kind, live_sway)
}

/// [`kept_shadow_caster`] for one node, reading its mesh's caster and sway flags.
fn node_still_caster_of(
    kind: NodeKind,
    mesh: usize,
    mesh_casts: &[bool],
    mesh_sway: &[f32],
) -> bool {
    let casts = mesh_casts.get(mesh).copied().unwrap_or(false);
    let sways = mesh_sway.get(mesh).copied().unwrap_or(0.0) > 0.0;
    kept_shadow_caster(kind, casts, sways, crate::quality::shadows())
}

/// Whether the modern volumetric deck (and its shade on the ground) draws this frame: only for a
/// world with a sky, and never under the original sky (the owner's decision of 11-08,
/// RENDER-03-22) - the classic dome carries its own cloud layer and casts no cloud shadow.
fn modern_deck(sky_on: bool, look: crate::classic::ClassicLook) -> bool {
    sky_on && !look.sky
}

/// Whether only the shadows are drawn, not what casts them (`OPENFORCE_SHADOW_ONLY=1`): a measuring
/// aid like `OPENFORCE_TREE_SHADOW` (RENDER-01-100), so a swaying crown does not hide its shadow.
fn shadow_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_SHADOW_ONLY").ok().as_deref() == Some("1"))
}

/// Whether swaying meshes cast a shadow (`OPENFORCE_TREE_SHADOW=0` turns them off): the A/B that
/// shows a tree's own shadow on the ground, a measuring aid like `OPENFORCE_GODRAYS`.
fn tree_shadow_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_TREE_SHADOW").ok().as_deref() != Some("0"))
}

/// The camera's basis: right, up and forward, as `Mat4::look_at` builds them.
fn camera_basis(camera: &crate::camera::Camera) -> (Vec3, Vec3, Vec3) {
    let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    let right = camera
        .up
        .cross(forward)
        .normalize_or(Vec3::new(1.0, 0.0, 0.0));
    (right, forward.cross(right), forward)
}

/// The mesh-grouped draw list of a set of nodes: the nodes sorted by mesh (then index), and
/// each mesh's run in that order.
/// [`group_by_mesh`] writing into the caller's list (the render's scratch, framerate-r45).
fn group_by_mesh_into(
    mesh_per_node: &[usize],
    nodes: &mut [usize],
    runs: &mut Vec<(usize, u32, u32)>,
) {
    runs.clear();
    let mesh_of = |i: usize| mesh_per_node.get(i).copied().unwrap_or(usize::MAX);
    nodes.sort_by_key(|&i| (mesh_of(i), i));
    for (slot, &i) in nodes.iter().enumerate() {
        let mesh = mesh_of(i);
        match runs.last_mut() {
            Some(run) if run.0 == mesh => run.2 += 1,
            _ => runs.push((mesh, slot as u32, 1)),
        }
    }
}

/// The scene's figure nodes, in scene order, and the first figure node per mesh
/// (cpuframe-r46). The water's wading-figure list and the skinner's per-figure frame
/// both read these; the skinner's lookup used to rescan every node for every posed
/// figure every frame. `first_of_mesh` keeps the scene-order-first node, the same one
/// a linear `find` over the nodes would return.
fn collect_figure_nodes(
    nodes: &[crate::scene::Node],
    order: &mut Vec<usize>,
    first_of_mesh: &mut BTreeMap<usize, usize>,
) {
    order.clear();
    first_of_mesh.clear();
    for (i, node) in nodes.iter().enumerate() {
        if node.kind == NodeKind::Figure {
            order.push(i);
            first_of_mesh.entry(node.mesh).or_insert(i);
        }
    }
}

/// What identifies a scene's textures, meshes and terrain for [`GpuRenderer::extend`].
fn texture_keys(scene: &Scene) -> Vec<(String, u32, u32)> {
    scene
        .textures
        .iter()
        .map(|t| (t.name.clone(), t.width, t.height))
        .collect()
}

fn mesh_keys(scene: &Scene) -> Vec<(String, usize, usize)> {
    scene
        .meshes
        .iter()
        .map(|m| (m.name.clone(), m.vertices.len(), m.indices.len()))
        .collect()
}

fn terrain_key(scene: &Scene) -> Option<(usize, usize, usize)> {
    scene
        .terrain_surface
        .as_ref()
        .map(|s| (s.side, s.mesh, s.layers.len()))
}

/// A cheap fingerprint of a scene's terrain (side, layer count, per-cell heights): a reload of the
/// map the renderer drew hashes the same, a different map (almost surely) another. The hand-over
/// uses it, with [`terrain_key`], to tell a same-map reload from a map change (PERF-01-SCENE-47).
fn terrain_fingerprint(scene: &Scene) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    let mix = |hash: &mut u32, bits: u32| {
        *hash = (*hash ^ bits).wrapping_mul(16_777_619);
    };
    match scene.terrain_surface.as_ref() {
        Some(s) => {
            mix(&mut hash, s.side as u32);
            mix(&mut hash, s.layers.len() as u32);
            mix(&mut hash, s.heights.len() as u32);
            for h in &s.heights {
                mix(&mut hash, u32::from(*h));
            }
        }
        None => mix(&mut hash, 0xFFFF_FFFF),
    }
    hash
}

/// Which meshes are drawn unlit because every submesh's material is an overlay marker
/// ([`crate::scene::Material::unlit`]): a marker node then keeps its own colour whatever the
/// scene's light is (the owner-coloured and hero-highlight figure boxes, `live.rs`).
fn mesh_unlit_of(scene: &Scene) -> Vec<bool> {
    scene
        .meshes
        .iter()
        .map(|m| {
            m.submeshes
                .iter()
                .all(|s| scene.materials.get(s.material).is_some_and(|mat| mat.unlit))
        })
        .collect()
}

/// Which meshes a figure node draws (they go to the figures' shared buffers, [`FigureArenas`]).
fn figure_meshes(scene: &Scene) -> Vec<bool> {
    let mut found = vec![false; scene.meshes.len()];
    for node in &scene.nodes {
        if node.kind == NodeKind::Figure {
            if let Some(slot) = found.get_mut(node.mesh) {
                *slot = true;
            }
        }
    }
    found
}

/// A mesh's vertex and index buffers (`None` for an empty mesh).
fn upload_mesh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &crate::scene::Mesh,
    arenas: Option<&mut FigureArenas>,
) -> Option<GpuMesh> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return None;
    }
    let (vertex_count, index_count) = (mesh.vertices.len() as u32, mesh.indices.len() as u32);
    if let Some((arena, vertex, index, vertex_first, index_first)) =
        arenas.and_then(|a| a.allocate(device, vertex_count, index_count))
    {
        queue.write_buffer(
            &vertex,
            u64::from(vertex_first) * VERTEX_BYTES as u64,
            bytemuck::cast_slice(&mesh.vertices),
        );
        queue.write_buffer(
            &index,
            u64::from(index_first) * 4,
            bytemuck::cast_slice(&mesh.indices),
        );
        return Some(GpuMesh {
            vertex,
            index,
            arena,
            vertex_first,
            vertex_count,
            index_first,
        });
    }
    let vertex = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("sf-render vertices: {}", mesh.name)),
        size: (mesh.vertices.len() * VERTEX_BYTES) as u64,
        // STORAGE: the GPU skinning writes a figure's posed vertices here (perf4-r40).
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex, 0, bytemuck::cast_slice(&mesh.vertices));
    let index = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("sf-render indices: {}", mesh.name)),
        size: (mesh.indices.len() * 4) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&index, 0, bytemuck::cast_slice(&mesh.indices));
    Some(GpuMesh {
        vertex,
        index,
        arena: 0,
        vertex_first: 0,
        vertex_count,
        index_first: 0,
    })
}

/// The main pass's (blend, depth write) per material: the material's own, except that a ground
/// decal never writes depth (polish12 render12, RENDER-01-29 4f). The engine lays a building
/// decal on the terrain's own vertices (0x007B7E80 via 0x008A9440), so its depth write stores the
/// terrain's depth again and changes nothing. Ours is draped one centimetre up and cut along its
/// own edges, so two overlapping decals have different triangles at the same pixel: with the
/// block's depth-write flag the first one's stored depth decided per pixel, by rounding, whether
/// the second passed - the owner's "two overlapping building decals clip back and forth upon
/// every camera movement". Without the write each passes against the ground alone and the draw
/// order (scene order) sets which lies on top.
pub(crate) fn material_passes(scene: &Scene) -> Vec<(Blend, bool)> {
    let decal = ground_decal_materials(scene);
    scene
        .materials
        .iter()
        .enumerate()
        .map(|(i, m)| {
            // A refractive pane is drawn after the opaque pass whatever its block says; where
            // there is no copy to refract (one sample) this is how it is drawn.
            if crate::refract::of(m).is_some() {
                let pass = crate::refract::Refractive::pass(m.base_color[3]);
                return (Blend::Alpha, pass.is_some_and(|p| p.depth_write));
            }
            let ground = decal.get(i).copied().unwrap_or(false);
            (m.blend, m.depth_write && !ground)
        })
        .collect()
}

/// Which blended materials are ground decals', by material index: the submeshes of a mesh named
/// a decal (a placed building's own draped decal part, `objects.rs`), and any material whose
/// texture is named a decal (the decal parts a tree or rock carries inside its own mesh). Such a
/// sheet lies on the ground one centimetre up, so where two of them overlap no distance to the
/// eye can order them: the order is the draw list's, see [`translucent_order`]. A material
/// named a decal counts too (polish12 render12): a draped building decal is a submesh range of
/// the body's mesh, so its mesh name is the body's, and six building decals (the swarms, the
/// dark elf food store) have a texture without "decal" in its name; `objects::append_part`
/// names such a material after its decal part.
fn ground_decal_materials(scene: &Scene) -> Vec<bool> {
    let decal_name = |name: &str| crate::objects::is_decal(&name.to_ascii_lowercase());
    let mut out: Vec<bool> = scene
        .materials
        .iter()
        .map(|m| {
            m.blend != Blend::Opaque
                && (m
                    .texture
                    .and_then(|t| scene.textures.get(t))
                    .is_some_and(|t| decal_name(&t.name))
                    || m.name.as_deref().is_some_and(decal_name))
        })
        .collect();
    for mesh in scene.meshes.iter().filter(|m| decal_name(&m.name)) {
        for submesh in &mesh.submeshes {
            let blended = scene
                .materials
                .get(submesh.material)
                .is_some_and(|m| m.blend != Blend::Opaque);
            if let (true, Some(flag)) = (blended, out.get_mut(submesh.material)) {
                *flag = true;
            }
        }
    }
    // A refractive pane is never a ground decal, though SF2 names its Decal Map `*_decal`.
    for (flag, m) in out.iter_mut().zip(&scene.materials) {
        *flag &= crate::refract::of(m).is_none();
    }
    out
}

/// `OPENFORCE_DECALS=off` draws no ground decal at all. This is the A/B that measures a decal's
/// own contribution over the ground: the same frame without it (RENDER-01-29 4g, the owner's
/// "decals are too prominent").
fn ground_decals_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("OPENFORCE_DECALS").is_ok_and(|v| v == "off"))
}

/// `OPENFORCE_DECAL_ORDER=distance` sorts the ground decals by their node's distance to the eye
/// with the other blended submeshes, as before render2-r64 (the A/B for the decal flicker).
fn decal_order_by_distance() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OPENFORCE_DECAL_ORDER").is_ok_and(|v| v == "distance"))
}

/// Which materials cull their back faces, by material index (RENDER-01-29 4d): the block's
/// flag bit 2 ([`crate::scene::Material::cull_back`]). `OPENFORCE_CULL=off` draws every material
/// two-sided, as before round 68 (the A/B for the draw-priority finding).
fn cull_materials(scene: &Scene) -> Vec<bool> {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let off = *OFF.get_or_init(|| std::env::var("OPENFORCE_CULL").is_ok_and(|v| v == "off"));
    scene
        .materials
        .iter()
        .map(|m| m.cull_back && !off)
        .collect()
}

/// Whether a material depth-tests, by material index (RENDER-01-29 4c): the block's flag
/// bit 1 ([`crate::scene::Material::depth_test`]).
fn depth_test_materials(scene: &Scene) -> Vec<bool> {
    scene.materials.iter().map(|m| m.depth_test).collect()
}

/// The drawn order of the ground decals across frames (the `render.decals` probe): how many
/// decals the last frame drew, and how many times a pair drawn in two frames running swapped.
#[derive(Default)]
struct DecalOrder {
    /// The last frame's decal nodes in draw order.
    last: Vec<usize>,
    /// Each node's rank in `last` plus one, 0 for a node not drawn (indexed by node).
    rank: Vec<u32>,
    /// The buffer the next frame's order is written into (swapped with `last`).
    spare: Vec<usize>,
    drawn: u32,
    flips: u64,
}

static DECAL_ORDER: Mutex<Option<DecalOrder>> = Mutex::new(None);

/// Count the swaps of the decals both this frame and the last drew: walking this frame's order,
/// a node whose last rank is below the highest last rank seen so far was drawn before a decal it
/// now follows.
fn note_decal_order(nodes: impl Iterator<Item = usize>) {
    let mut guard = DECAL_ORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let order = guard.get_or_insert_with(DecalOrder::default);
    let mut highest = 0u32;
    let mut current = std::mem::take(&mut order.spare);
    current.clear();
    for node in nodes {
        if current.last() == Some(&node) {
            continue;
        }
        current.push(node);
        let rank = order.rank.get(node).copied().unwrap_or(0);
        if rank == 0 {
            continue;
        }
        if rank < highest {
            order.flips += 1;
        }
        highest = highest.max(rank);
    }
    for &node in &order.last {
        if let Some(r) = order.rank.get_mut(node) {
            *r = 0;
        }
    }
    for (k, &node) in current.iter().enumerate() {
        if order.rank.len() <= node {
            order.rank.resize(node + 1, 0);
        }
        if let Some(r) = order.rank.get_mut(node) {
            *r = k as u32 + 1;
        }
    }
    order.drawn = current.len() as u32;
    order.spare = std::mem::replace(&mut order.last, current);
}

/// The last main pass's black-sheet draws (the `render.sheets` probe): through
/// [`SHEET_PIPELINE`], and blended with the translucent submeshes.
static SHEETS_COVERED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SHEETS_BLENDED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The `render.sheets` probe: `(covered, blended)` black-sheet submesh draws of the last frame.
pub fn sheet_draw_stats() -> (u32, u32) {
    (
        SHEETS_COVERED.load(Ordering::Relaxed),
        SHEETS_BLENDED.load(Ordering::Relaxed),
    )
}

/// The last main pass's object and figure submesh draws (the `render.cull` probe): through the
/// culling set ([`PIPELINE_SET`]), and two-sided.
static CULL_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static TWO_SIDED_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The `render.cull` probe: `(culled, two_sided)` submesh draws of the last frame's main pass.
pub fn cull_draw_stats() -> (u32, u32) {
    (
        CULL_DRAWS.load(Ordering::Relaxed),
        TWO_SIDED_DRAWS.load(Ordering::Relaxed),
    )
}

/// The opaque submeshes the last ambient-occlusion depth prepass drew (the probe
/// `render.post.ao_draws`; lane visao31). 0 with the setting off, and 0 with the setting on means
/// the prepass found no solid geometry in view - the AO would then resolve to "no occlusion".
static AO_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The `render.post.ao_draws` probe: the AO depth prepass's submesh draws of the last frame.
pub fn ao_draw_stats() -> u32 {
    AO_DRAWS.load(Ordering::Relaxed)
}

/// The last frame's precipitation pass: the instance slots drawn and the draw calls (the
/// `render.rain` probe; `(0, 0)` on a frame without the pass).
static PRECIP_SLOTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PRECIP_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The seconds that frame's drops and rings were drawn at (`f32` bits): the rain is a pure
/// function of it, so a value that stands still is rain that hangs in the air.
static PRECIP_CLOCK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The `render.rain` probe's `clock`: the seconds the last precipitation pass drew its drops at.
pub fn precipitation_clock() -> f32 {
    f32::from_bits(PRECIP_CLOCK.load(Ordering::Relaxed))
}

/// The `render.rain` probe: `(slots, draws)` of the last frame's precipitation pass.
pub fn precipitation_draw_stats() -> (u32, u32) {
    (
        PRECIP_SLOTS.load(Ordering::Relaxed),
        PRECIP_DRAWS.load(Ordering::Relaxed),
    )
}

/// The last frame's ambient particle pass (RENDER-04 V-07): the slots the level allowed and the
/// draws that carried them (0 with the setting off).
static AMBIENT_SLOTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static AMBIENT_DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The last gather: sources, trees, fires (the probe's read of what the frame found).
static AMBIENT_GATHER: std::sync::Mutex<[u32; 3]> = std::sync::Mutex::new([0; 3]);

/// The `render.ambient` probe: `(slots, draws)` of the last frame's ambient particle pass.
pub fn ambient_draw_stats() -> (u32, u32) {
    (
        AMBIENT_SLOTS.load(Ordering::Relaxed),
        AMBIENT_DRAWS.load(Ordering::Relaxed),
    )
}

/// The `render.ambient` probe's `gather`: the last emitter gather's `(sources, trees, fires)`.
pub fn ambient_gather() -> [u32; 3] {
    *AMBIENT_GATHER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Note a gather for the probe.
pub(crate) fn note_gather(counts: [u32; 3]) {
    *AMBIENT_GATHER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = counts;
}

/// The `render.decals` probe: the ground decals the last frame drew and the pair swaps counted
/// since the start (see [`note_decal_order`]).
pub fn decal_order_stats() -> (u32, u64) {
    let guard = DECAL_ORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_ref().map_or((0, 0), |o| (o.drawn, o.flips))
}

/// Which materials draw through [`SHEET_PIPELINE`]: the black sheets, when the main pass is
/// multisampled.
fn sheet_materials(scene: &Scene, samples: u32) -> Vec<bool> {
    scene
        .materials
        .iter()
        .map(|m| samples > 1 && m.coverage_sheet && crate::refract::of(m).is_none())
        .collect()
}

/// Which materials are shadow casters: the opaque (alpha-tested) blocks, and the black sheets,
/// which are cut-outs in the data and only drawn blended by our rim rule (RENDER-01-07). A block
/// that is translucent by its own mode casts only as a covering part of a mesh that casts
/// (RENDER-06-D51, [`crate::scene::Material::cast_with_mesh`]).
fn caster_materials(scene: &Scene) -> Vec<bool> {
    scene
        .materials
        .iter()
        .map(|m| {
            (m.blend == Blend::Opaque || m.coverage_sheet || m.casts_with_mesh)
                && crate::refract::of(m).is_none()
        })
        .collect()
}

/// Whether any submesh of `mesh` casts ([`caster_materials`]); a material the list lacks counts.
fn mesh_has_caster(mesh: &crate::scene::Mesh, casters: &[bool]) -> bool {
    mesh.submeshes
        .iter()
        .any(|s| casters.get(s.material).copied().unwrap_or(true))
}

/// Which materials the water pipeline draws, by material index.
fn water_materials(scene: &Scene) -> Vec<bool> {
    scene
        .materials
        .iter()
        .map(|m| matches!(m.shading, crate::scene::Shading::Water(_)))
        .collect()
}

/// The height of the plant each swaying material belongs to, in mesh units (round 39 I7): the
/// top of the mesh that draws it above its root (`y = 0` in the renderer-space mesh; the
/// objects are anchored at the ground), so the wind's bend runs over the plant's own length and
/// not over a fixed four units. `0` for a material no swaying mesh uses.
fn plant_heights(scene: &Scene) -> Vec<f32> {
    plant_heights_of(&scene.meshes, &scene.materials)
}

/// [`plant_heights`] over the scene's two lists.
fn plant_heights_of(
    meshes: &[impl std::borrow::Borrow<crate::scene::Mesh>],
    materials: &[crate::scene::Material],
) -> Vec<f32> {
    let mut heights = vec![0.0f32; materials.len()];
    for mesh in meshes {
        let mesh: &crate::scene::Mesh = mesh.borrow();
        let swaying = mesh
            .submeshes
            .iter()
            .any(|s| materials.get(s.material).is_some_and(|m| m.sway > 0.0));
        if !swaying {
            continue;
        }
        let top = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .filter(|y| y.is_finite())
            .fold(0.0f32, f32::max);
        for s in &mesh.submeshes {
            if let Some(slot) = heights.get_mut(s.material) {
                *slot = slot.max(top);
            }
        }
    }
    heights
}

/// The two extra maps a material may carry (RENDER-01-R28-matlook-1/2): its specular colour map
/// and its tangent-space normal map, each a view the caller resolved (a 1-pixel stand-in
/// otherwise). The flags in the material's uniform say whether each is read, so one pipeline
/// serves every material.
struct ExtraMaps<'a> {
    specular: &'a wgpu::TextureView,
    normal: &'a wgpu::TextureView,
}

/// The water's material bind groups (RENDER-01-R28-matlook-1/2): each water material bound
/// against the three-entry water layout, so the water's fragment stage stays under the downlevel
/// 16-sampled-texture limit the material layout's extra specular and normal maps would pass. The
/// entries are the water material's own colour uniform (`water_color_uniform`) and its view;
/// `water_material_of[i]` is the entry for scene material `i`, or `None` for a material that is not
/// water. The buffers live with the groups (they are moved into the renderer together).
fn water_bind_groups(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    scene: &Scene,
    texture_views: &[wgpu::TextureView],
    color_buffers: &[wgpu::Buffer],
    white_view: &wgpu::TextureView,
) -> (Vec<(wgpu::BindGroup, wgpu::Buffer)>, Vec<Option<usize>>) {
    let mut groups = Vec::new();
    let mut of = vec![None; scene.materials.len()];
    for (index, material) in scene.materials.iter().enumerate() {
        if !matches!(material.shading, crate::scene::Shading::Water(_)) {
            continue;
        }
        let view = material
            .texture
            .and_then(|t| texture_views.get(t))
            .unwrap_or(white_view);
        // The water's material layout carries the same `ColorUniform` the main one does; the
        // water reads only `color` and `shading.y`, and `color_buffers` already holds the buffer
        // its own material upload wrote. Bind it as it is.
        let Some(buffer) = color_buffers.get(index) else {
            continue;
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render water material"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        if let Some(slot) = of.get_mut(index) {
            *slot = Some(groups.len());
        }
        // The buffer is owned by the renderer's `_color_buffers` already; the entry keeps a clone.
        groups.push((group, buffer.clone()));
    }
    (groups, of)
}

/// A material's slot in the lit windows' table (`crate::xwindows`; 0 none), by its texture's
/// name.
fn window_slot(material: &crate::scene::Material, textures: &[crate::scene::TextureData]) -> f32 {
    let slot = material
        .texture
        .and_then(|t| textures.get(t))
        .map_or(0.0, |t| crate::xwindows::slot_of(&t.name));
    crate::xwindows::count_material(slot > 0.0);
    slot
}

/// A material's bind group (its texture, the sampler, its uniform) and the uniform's buffer.
#[allow(
    clippy::too_many_arguments,
    reason = "the device handles, the material and its per-scene facts (plant height, metal switch, the two extra maps, the AO image)"
)]
fn upload_material(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
    texture: Option<&wgpu::Texture>,
    outline: Option<u32>,
    material: &crate::scene::Material,
    plant_height: f32,
    metal_enabled: bool,
    extra: &ExtraMaps<'_>,
    ao: (&wgpu::TextureView, &wgpu::Sampler),
    window: f32,
) -> (wgpu::BindGroup, wgpu::Buffer) {
    let curated_bc7 = texture.is_some_and(|t| t.format() == wgpu::TextureFormat::Bc7RgbaUnormSrgb);
    let body = match material.shading {
        crate::scene::Shading::Water(crate::scene::WaterBody::Sea) => 1.0,
        crate::scene::Shading::Water(crate::scene::WaterBody::Lake) => 2.0,
        // The lake's second draw pass (RENDER-01-58): still the lake pipeline, a darker pass.
        crate::scene::Shading::Water(crate::scene::WaterBody::LakeSecond) => 3.0,
        _ => 0.0,
    };
    let (reflectivity, roughness, kind) = match material.shading {
        crate::scene::Shading::Reflective(r) => (
            if metal_enabled {
                r.strength.clamp(0.0, 1.0)
            } else {
                0.0
            },
            r.roughness.clamp(0.0, 1.0),
            match r.class {
                crate::scene::MaterialClass::Metal => 1.0,
                crate::scene::MaterialClass::Glass => 2.0,
                crate::scene::MaterialClass::Other => 0.0,
            },
        ),
        // A lake part's bump window rides in the water's own shading slots (RENDER-01-58): x the
        // window's start, z the pause after it; both are 0 for every other material.
        crate::scene::Shading::Water(_) => (material.lake_anim[0], material.lake_anim[1], 0.0),
        _ => (0.0, 1.0, 0.0),
    };
    let color = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sf-render material colour"),
        size: std::mem::size_of::<ColorUniform>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(
        &color,
        0,
        bytemuck::bytes_of(&ColorUniform {
            color: material.base_color,
            uv_scale: material.uv_scale,
            alpha_cut: if material.blend.alpha_tested() {
                if curated_bc7 && crate::devtweak::bc7_alpha_floor() {
                    ALPHA_CUT_BC7
                } else {
                    ALPHA_CUT
                }
            } else {
                -1.0
            },
            fog_mode: fog_mode(material.blend),
            shading: [reflectivity, body, roughness, kind],
            sway: [
                if material.sway > 0.0 {
                    plant_height
                } else {
                    0.0
                },
                material.self_illum[0],
                material.self_illum[1],
                material.self_illum[2],
            ],
            swing: {
                // The species asks the mass model's numbers once, at upload.
                let numbers = material.swing.numbers();
                let edge = outline.map_or(0.0, |level| 1.0 + level as f32)
                    * if material.coverage_sheet { -1.0 } else { 1.0 };
                if material.sway > 0.0 {
                    [numbers.period, numbers.amplitude, numbers.flutter, edge]
                } else {
                    [0.0, 0.0, 0.0, edge]
                }
            },
            specular: match material.specular.filter(|s| s.draws()) {
                Some(s) => [
                    if s.texture.is_some() { 1.0 } else { 0.0 },
                    s.exponent,
                    s.strength,
                    0.0,
                ],
                None => [0.0; 4],
            },
            normal: [
                if material.normal_map.is_some() {
                    // The owner's levels reach 1.5 (RENDER-01-90); the shader
                    // extrapolates the map's tilt past 1.0.
                    material.normal_strength.clamp(0.0, 2.0)
                } else {
                    0.0
                },
                // The lit windows' table slot (`crate::xwindows`, RENDER-01-R38-xgi38-5): read
                // by Lighting Extreme's object shader only; 0 for a texture with no windows.
                window,
                0.0,
                0.0,
            ],
            emission: [
                material.emission[0],
                material.emission[1],
                material.emission[2],
                0.0,
            ],
        }),
    );
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sf-render material"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: color.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(extra.specular),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(extra.normal),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(ao.0),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(ao.1),
            },
        ],
    });
    (bind_group, color)
}

/// The mip level a material's magnified outline is read from (RENDER-05-4), or
/// `None` when it keeps the plain test: only an opaque-pass material with a texture that may have
/// holes, and a black sheet's HD copy ([`SHEET_PIPELINE`]; its value is negative and only
/// `cutout::set_smooth_sheets` uses it). The water has its own shading.
fn outline_material(
    material: &crate::scene::Material,
    textures: &[crate::scene::TextureData],
    gpu: Option<&wgpu::Texture>,
) -> Option<u32> {
    if (material.blend != Blend::Opaque && !material.coverage_sheet)
        || matches!(material.shading, crate::scene::Shading::Water(_))
    {
        return None;
    }
    let texture = material.texture.and_then(|t| textures.get(t))?;
    // Known without a scan of the texels: the verdicts, or the blocks' own class. A decoded
    // texture has transparent texels (RENDER-01-22) or is a small one of ours.
    let opaque = match (&texture.verdicts, &texture.pixels) {
        (Some(v), _) => v.fully_opaque,
        (None, crate::scene::TexturePixels::Blocks(b)) => b.alpha.is_fully_opaque(),
        (None, crate::scene::TexturePixels::Rgba8(_)) => false,
    };
    if opaque {
        return None;
    }
    let level = crate::cutout::outline_level(&texture.name, gpu?.width());
    (level > 0 || !material.coverage_sheet).then_some(level)
}

/// The per-device pipeline cache: `(format, samples)` to the pipelines built for it (perf-r47).
type PipelineCache = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<(String, u32), std::sync::Arc<Pipelines>>>,
>;

/// The render's pipelines and layouts, by target format and sample count (perf-r47).
struct Pipelines {
    shader: wgpu::ShaderModule,
    sky_shader: wgpu::ShaderModule,
    frame_bgl: wgpu::BindGroupLayout,
    material_bgl: wgpu::BindGroupLayout,
    water_material_bgl: wgpu::BindGroupLayout,
    shadow_bgl: wgpu::BindGroupLayout,
    terrain_bgl: wgpu::BindGroupLayout,
    material: Vec<wgpu::RenderPipeline>,
    terrain: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    /// The shadow pipeline whose cut-outs take the drawn outline (lane shadowflicker82,
    /// Extreme's near cascade only): the same descriptor with `shadow_outline` 1.
    shadow_outline: wgpu::RenderPipeline,
    silhouette: wgpu::RenderPipeline,
    reflection_object: wgpu::RenderPipeline,
    /// The black sheets in the mirror (hdplants27, ours): blended, no depth write.
    reflection_sheet: wgpu::RenderPipeline,
    reflection_terrain: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
    samples: u32,
    /// The Extreme levels' pipelines, built on first use (`crate::xlight`).
    extreme: std::sync::OnceLock<ExtremePipelines>,
}

/// The world's pipelines of the Extreme levels: the object and terrain shaders with the Extreme
/// functions ([`crate::xlight::extreme_source`]) over a wider shadow group.
struct ExtremePipelines {
    shadow_bgl: wgpu::BindGroupLayout,
    material: Vec<wgpu::RenderPipeline>,
    terrain: wgpu::RenderPipeline,
    /// The terrain into a light's face (depth only).
    terrain_depth: wgpu::RenderPipeline,
}

/// The refractive materials' state for `scene` ([`crate::refract`]), keeping `held`'s pipelines;
/// `None` when the scene has no such material.
fn refract_gpu(
    context: &GpuContext,
    scene: &Scene,
    target_format: wgpu::TextureFormat,
    held: Option<crate::refract::RefractGpu>,
) -> Option<crate::refract::RefractGpu> {
    if !scene.materials.iter().any(|m| {
        crate::refract::of(m).is_some() || m.figure_fx == crate::figure_fx::FigureFx::IceGlass
    }) {
        return None;
    }
    let mut refract = held.unwrap_or_else(|| {
        let pipes = cached_pipelines(context, target_format);
        let attributes = vertex_attributes();
        let instance_attributes = instance_attributes();
        let buffers = vertex_buffers(&attributes, &instance_attributes);
        let primitive = world_primitive();
        crate::refract::RefractGpu::new(
            &context.device,
            &crate::refract::Parts {
                frame_bgl: &pipes.frame_bgl,
                material_bgl: &pipes.material_bgl,
                shadow_bgl: &pipes.shadow_bgl,
                buffers: &buffers,
                primitive,
                culling: culling_primitive(primitive),
                samples: supported_samples(&context.adapter, target_format),
                target_format,
            },
        )
    });
    refract.set_materials(&context.device, &scene.materials);
    Some(refract)
}

/// The world vertex's attributes (position, normal, uv).
fn vertex_attributes() -> [wgpu::VertexAttribute; 3] {
    [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 2,
        },
    ]
}

/// The instance's five rows.
fn instance_attributes() -> [wgpu::VertexAttribute; 5] {
    std::array::from_fn(|i| wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 16 * i as u64,
        shader_location: 3 + i as u32,
    })
}

/// The vertex and instance buffer layouts of the world pipelines.
fn vertex_buffers<'a>(
    attributes: &'a [wgpu::VertexAttribute],
    instance_attributes: &'a [wgpu::VertexAttribute],
) -> [Option<wgpu::VertexBufferLayout<'a>>; 2] {
    [
        Some(wgpu::VertexBufferLayout {
            array_stride: VERTEX_BYTES as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: INSTANCE_BYTES,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: instance_attributes,
        }),
    ]
}

/// The world's triangles: no culling (a flagged material takes [`culling_primitive`]).
fn world_primitive() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: None,
        unclipped_depth: false,
        polygon_mode: wgpu::PolygonMode::Fill,
        conservative: false,
    }
}

/// [`build_pipelines`]' answer for a format, kept for the process (one device): the cache is what
/// a scene rebuild saves (perf-r47). `OPENFORCE_NO_PIPELINE_CACHE=1` builds them every time - the
/// A/B.
fn cached_pipelines(
    context: &GpuContext,
    target_format: wgpu::TextureFormat,
) -> std::sync::Arc<Pipelines> {
    use std::sync::Arc;
    let started = std::time::Instant::now();
    let samples = supported_samples(&context.adapter, target_format);
    let key = (format!("{target_format:?}"), samples);
    let cache = std::sync::Arc::clone(&context.pipelines);
    let keep = std::env::var_os("OPENFORCE_NO_PIPELINE_CACHE").is_none();
    if keep {
        if let Ok(map) = cache.lock() {
            if let Some(found) = map.get(&key) {
                if std::env::var_os("OPENFORCE_PROFILE").is_some() {
                    eprintln!(
                        "profile: pipelines reused for {target_format:?} x{samples} in {:.1} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                return Arc::clone(found);
            }
        }
    }
    let built = Arc::new(build_pipelines(context, target_format, samples));
    if std::env::var_os("OPENFORCE_PROFILE").is_some() {
        eprintln!(
            "profile: pipelines built for {target_format:?} x{samples} in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    if keep {
        if let Ok(mut map) = cache.lock() {
            map.insert(key, Arc::clone(&built));
        }
    }
    built
}

/// The streamed upload's queued writes are submitted after every this many MiB instead of once
/// per slice (`OPENFORCE_EARLY_SUBMIT_MB=n`; 0 submits once per slice, the A/B). The one submit
/// at the end of a slice took 2-4 s on the first slice of a map (112 MiB of 637 textures in one
/// batch) and 20 ms on the later ones; in steps of 4 MiB the whole streamed upload of Greyfell
/// went from 5.0-5.6 s to 2.8-3.1 s (testspeed28a). The data written is the same.
fn early_submit_bytes() -> Option<u64> {
    static V: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let mb = std::env::var("OPENFORCE_EARLY_SUBMIT_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(4);
        (mb > 0).then_some(mb << 20)
    })
}

/// How many threads build the material pipelines together: `OPENFORCE_PIPELINE_THREADS` (1 builds
/// them one after another, the A/B), else the machine's parallelism up to 4.
fn build_threads() -> usize {
    std::env::var("OPENFORCE_PIPELINE_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(4)))
        .max(1)
}

/// What the world's surface pipelines are built from.
struct WorldPipeline<'a> {
    device: &'a wgpu::Device,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    primitive: wgpu::PrimitiveState,
    samples: u32,
    target_format: wgpu::TextureFormat,
}

/// The material pipelines in [`pipeline_for`]'s order, of `shader` over `layout`.
fn material_pipelines(
    world: &WorldPipeline<'_>,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> Vec<wgpu::RenderPipeline> {
    let WorldPipeline {
        device,
        buffers,
        primitive,
        samples,
        target_format,
    } = *world;
    let multisample = wgpu::MultisampleState {
        count: samples,
        mask: !0,
        alpha_to_coverage_enabled: false,
    };
    // The world's surfaces test depth with the D3D default (LESSEQUAL; the engine never
    // sets ZFUNC), so two overlapping same-plane textures — a farm house's timber frame
    // over its wall, a lamp quad on a roof — keep one stable priority: the draw order, not
    // the rasteriser's per-pixel rounding of an exact tie (the owner's flicker).
    let depth_compare = wgpu::CompareFunction::LessEqual;

    let make_pipeline_with = |blend: Blend,
                              depth_write: bool,
                              a2c: f64,
                              cull_back: bool,
                              fading: bool,
                              depth_test: bool| {
        let primitive = if cull_back {
            culling_primitive(primitive)
        } else {
            primitive
        };
        // A cut-out (mode 0) material's coverage comes from its alpha (RENDER-05-B2); a black
        // sheet's ([`SHEET_PIPELINE`]) is its alpha as it is (`a2c` 2).
        let cutout = blend == Blend::Opaque && samples > 1 && !fading;
        let a2c_constants = [("a2c", a2c)];
        let fade_constants = [("blend_fade", 1.0)];
        let multisample = wgpu::MultisampleState {
            alpha_to_coverage_enabled: cutout,
            ..multisample
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers,
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: if fading {
                        &fade_constants
                    } else if cutout {
                        &a2c_constants
                    } else {
                        &[]
                    },
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(blend_state(if fading { Blend::Alpha } else { blend })),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive,
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                // Translucent passes test depth but do not write it, so what lies behind them
                // (drawn first) still shows through. A material with ZENABLE off
                // (RENDER-01-29 4c) neither tests nor writes: the D3D pair as a whole.
                depth_write_enabled: Some(depth_write && depth_test),
                depth_compare: Some(if depth_test {
                    depth_compare
                } else {
                    wgpu::CompareFunction::Always
                }),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            multiview_mask: None,
            cache: None,
        })
    };
    // Two sets ([`pipeline_for`]): both sides, then back faces culled (RENDER-01-29 4d).
    // The order is the pipelines' index ([`pipeline_for`]); the wanted ones are listed first and
    // built together: wgpu translates the shader once per pipeline (the single largest cost of
    // a start, testspeed28a), the device takes pipelines from several threads, and the answers
    // are joined in the listed order, so the set is the one built one after another before.
    let mut wanted: Vec<(Blend, bool, f64, bool, bool, bool)> =
        Vec::with_capacity(NODEPTH_PIPELINE + PIPELINE_SET * 2);
    for cull_back in [false, true] {
        for b in Blend::ALL {
            wanted.push((b, false, 1.0, cull_back, false, true));
            wanted.push((b, true, 1.0, cull_back, false, true));
        }
        // The black sheets' coverage pipeline, at [`SHEET_PIPELINE`] (render2-r64 item 2).
        wanted.push((Blend::Opaque, true, 2.0, cull_back, false, true));
    }
    for cull_back in [false, true] {
        wanted.push((Blend::Opaque, true, 0.0, cull_back, true, true));
    }
    // The no-depth-test sets at [`NODEPTH_PIPELINE`], in the same order again.
    for cull_back in [false, true] {
        for b in Blend::ALL {
            wanted.push((b, false, 1.0, cull_back, false, false));
            wanted.push((b, true, 1.0, cull_back, false, false));
        }
        wanted.push((Blend::Opaque, true, 2.0, cull_back, false, false));
    }
    let pipelines: Vec<wgpu::RenderPipeline> = if build_threads() > 1 {
        let make = &make_pipeline_with;
        std::thread::scope(|scope| {
            let handles: Vec<_> = wanted
                .chunks(wanted.len().div_ceil(build_threads()))
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|&(b, write, a2c, cull, fade, depth)| {
                                make(b, write, a2c, cull, fade, depth)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        })
    } else {
        wanted
            .iter()
            .map(|&(b, write, a2c, cull, fade, depth)| {
                make_pipeline_with(b, write, a2c, cull, fade, depth)
            })
            .collect()
    };
    pipelines
}

/// The terrain pipeline of `shader` over `layout`.
fn terrain_pipeline_of(
    world: &WorldPipeline<'_>,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let WorldPipeline {
        device,
        buffers,
        primitive,
        samples,
        target_format,
    } = *world;
    let multisample = wgpu::MultisampleState {
        count: samples,
        mask: !0,
        alpha_to_coverage_enabled: false,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render terrain pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_terrain"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_terrain"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: TERRAIN_DEPTH_BIAS,
        }),
        multisample,
        multiview_mask: None,
        cache: None,
    })
}

/// The world's shadow group, bindings 0..=6 (the Extreme layout appends its own).
fn shadow_layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
    vec![
        texture_entry(
            0,
            wgpu::TextureSampleType::Depth,
            wgpu::TextureViewDimension::D2,
        ),
        sampler_entry(1, wgpu::SamplerBindingType::Comparison),
        texture_entry(
            2,
            wgpu::TextureSampleType::Float { filterable: true },
            wgpu::TextureViewDimension::Cube,
        ),
        sampler_entry(3, wgpu::SamplerBindingType::Filtering),
        // The weather's surface maps (RENDER-09-02, `wetness.rs`). These two slots held
        // the cloud layer's texture, which no shader read any more (the cloud shade is
        // the deck's 3-D density, `cloud_visibility`); the water pipeline is at the
        // 16 sampled textures per stage limit, so the maps reuse them.
        texture_entry(
            4,
            wgpu::TextureSampleType::Float { filterable: true },
            wgpu::TextureViewDimension::D2,
        ),
        sampler_entry(5, wgpu::SamplerBindingType::Filtering),
        // faceF1-r41: the talking figures' overlay slots (`face_morph.rs`).
        wgpu::BindGroupLayoutEntry {
            binding: 6,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
    ]
}

/// The Extreme levels' pipelines ([`ExtremePipelines`]).
fn build_extreme(device: &wgpu::Device, pipes: &Pipelines) -> ExtremePipelines {
    let started = std::time::Instant::now();
    let module = |label: &str, source: String| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        })
    };
    let object = module(
        "sf-render xlight object shader",
        crate::xlight::extreme_source(&crate::shaders::object_source()),
    );
    let terrain_shader = module(
        "sf-render xlight terrain shader",
        format!(
            "{}{}",
            crate::xlight::extreme_source(&crate::shaders::terrain_source()),
            crate::xlight::TERRAIN_DEPTH_WGSL
        ),
    );
    let mut entries = shadow_layout_entries();
    entries.extend(crate::xlight::layout_entries());
    let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render xlight shadow layout"),
        entries: &entries,
    });
    let layout_of = |groups: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render xlight pipeline layout"),
            bind_group_layouts: groups,
            immediate_size: 0,
        })
    };
    let layout = layout_of(&[
        Some(&pipes.frame_bgl),
        Some(&pipes.material_bgl),
        Some(&shadow_bgl),
    ]);
    let terrain_layout = layout_of(&[
        Some(&pipes.frame_bgl),
        Some(&pipes.terrain_bgl),
        Some(&shadow_bgl),
    ]);
    let attributes = vertex_attributes();
    let instance_attributes = instance_attributes();
    let buffers = vertex_buffers(&attributes, &instance_attributes);
    let world = WorldPipeline {
        device,
        buffers: &buffers,
        primitive: world_primitive(),
        samples: pipes.samples,
        target_format: pipes.target_format,
    };
    let material = material_pipelines(&world, &layout, &object);
    let terrain = terrain_pipeline_of(&world, &terrain_layout, &terrain_shader);
    let depth_layout = layout_of(&[Some(&pipes.frame_bgl)]);
    let terrain_depth = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render xlight terrain depth pipeline"),
        layout: Some(&depth_layout),
        vertex: wgpu::VertexState {
            module: &terrain_shader,
            entry_point: Some("vs_terrain_depth"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: None,
        primitive: world_primitive(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 0,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    if std::env::var_os("OPENFORCE_PROFILE").is_some() {
        eprintln!(
            "profile: Extreme lighting pipelines built in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    ExtremePipelines {
        shadow_bgl,
        material,
        terrain,
        terrain_depth,
    }
}
/// The render pipelines and the layouts they bind, built once per target format and sample
/// count (perf-r47): they are a function of the device and the surface, not of the scene - a
/// map change used to build them again (the 1-2.4 s "renderer rebuilt" line).
fn build_pipelines(
    context: &GpuContext,
    target_format: wgpu::TextureFormat,
    samples: u32,
) -> Pipelines {
    let device = &context.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sf-render shader"),
        source: wgpu::ShaderSource::Wgsl(crate::shaders::object_source().into()),
    });
    let terrain_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sf-render terrain shader"),
        source: wgpu::ShaderSource::Wgsl(crate::shaders::terrain_source().into()),
    });
    let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sf-render sky shader"),
        source: wgpu::ShaderSource::Wgsl(crate::shaders::sky_source().into()),
    });

    let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render frame layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(std::mem::size_of::<FrameUniform>() as u64),
            },
            count: None,
        }],
    });
    let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render material layout"),
        entries: &[
            texture_entry(
                0,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            sampler_entry(1, wgpu::SamplerBindingType::Filtering),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                // The vertex stage reads `uv_scale`, the fragment stage reads `color`, so the
                // one uniform is visible to both.
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<ColorUniform>() as u64),
                },
                count: None,
            },
            // The material's own specular colour map and tangent-space normal map (RENDER-01-
            // R28-matlook-1/2), both sampled linearly by the fragment stage. A material without
            // one binds a 1-pixel stand-in the uniform's flags ignore; the water's shader reads
            // neither, and declares the same group so the pipelines share one layout.
            texture_entry(
                3,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            texture_entry(
                4,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            // The screen-space ambient occlusion's result (lane visao31): the object fragment's
            // `ambient_occlusion` samples it by screen position. Its own image, not the material's,
            // so every material group holds the same view (`ao::AoPass::result`).
            texture_entry(
                5,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            sampler_entry(6, wgpu::SamplerBindingType::Filtering),
        ],
    });
    let water_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render water material layout"),
        entries: &[
            texture_entry(
                0,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            sampler_entry(1, wgpu::SamplerBindingType::Filtering),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<ColorUniform>() as u64),
                },
                count: None,
            },
        ],
    });

    let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render shadow layout"),
        entries: &shadow_layout_entries(),
    });
    let terrain_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("sf-render terrain layout"),
        entries: &[
            texture_entry(
                0,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2Array,
            ),
            sampler_entry(1, wgpu::SamplerBindingType::Filtering),
            texture_entry(
                2,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D2,
            ),
            texture_entry(
                3,
                wgpu::TextureSampleType::Float { filterable: false },
                wgpu::TextureViewDimension::D2,
            ),
            texture_entry(
                4,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            sampler_entry(5, wgpu::SamplerBindingType::Filtering),
            texture_entry(
                6,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2Array,
            ),
            // The contact ground (RENDER-01-02x): the darkening under placed things.
            texture_entry(
                7,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            // The ground overlay (MAP-01-T2, `terrain_overlay`): the block index and the layer
            // records.
            texture_entry(
                8,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D2,
            ),
            texture_entry(
                9,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D2,
            ),
            // Where each ground layer is in the two arrays (`ground_array`).
            texture_entry(
                10,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D2,
            ),
            // The ground's generated normal bundle (RENDER-01-83): BC5, a vector (linear).
            texture_entry(
                11,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2Array,
            ),
        ],
    });

    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sf-render pipeline layout"),
        bind_group_layouts: &[Some(&frame_bgl), Some(&material_bgl), Some(&shadow_bgl)],
        immediate_size: 0,
    });
    let terrain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sf-render terrain pipeline layout"),
        bind_group_layouts: &[Some(&frame_bgl), Some(&terrain_bgl), Some(&shadow_bgl)],
        immediate_size: 0,
    });
    let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sf-render shadow pipeline layout"),
        bind_group_layouts: &[Some(&frame_bgl), Some(&material_bgl)],
        immediate_size: 0,
    });

    let attributes = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 2,
        },
    ];
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: VERTEX_BYTES as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attributes,
    };
    let instance_attributes: [wgpu::VertexAttribute; 5] =
        std::array::from_fn(|i| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16 * i as u64,
            shader_location: 3 + i as u32,
        });
    let instance_layout = wgpu::VertexBufferLayout {
        array_stride: INSTANCE_BYTES,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &instance_attributes,
    };
    let buffers = [Some(vertex_layout.clone()), Some(instance_layout.clone())];
    let primitive = wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: wgpu::FrontFace::Ccw,
        // Culling off: the terrain and the materials without the engine's cull flag draw both
        // sides; a flagged material takes the culling set (`pipeline_for`, RENDER-01-29 4d).
        cull_mode: None,
        unclipped_depth: false,
        polygon_mode: wgpu::PolygonMode::Fill,
        conservative: false,
    };

    // The world's surfaces ([`material_pipelines`]) and the ground ([`terrain_pipeline_of`]).
    let world = WorldPipeline {
        device,
        buffers: &buffers,
        primitive,
        samples,
        target_format,
    };
    let pipelines = material_pipelines(&world, &layout, &shader);
    let terrain_pipeline = terrain_pipeline_of(&world, &terrain_layout, &terrain_shader);
    let multisample = wgpu::MultisampleState {
        count: samples,
        mask: !0,
        alpha_to_coverage_enabled: false,
    };
    let depth_compare = wgpu::CompareFunction::LessEqual;
    let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render shadow pipeline"),
        layout: Some(&shadow_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                // A 16-bit format counts the constant bias in whole steps (two
                // would be 3.7 cm); the float format's was about a tenth of a millimetre. The
                // shader's compare bias and the slope term carry the offset alone.
                constant: 0,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    // The same shadow pass with the cut-out outline (lane shadowflicker82): Lighting
    // Extreme's near cascade draws its casters with this, so a swaying bush's shadow keeps
    // the silhouette its colour pass draws instead of the mip-sampled alpha cut, which
    // flipped texels as the sway crossed them.
    let shadow_outline_constants = [("shadow_outline", 1.0)];
    let shadow_outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render shadow pipeline (outline)"),
        layout: Some(&shadow_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &shadow_outline_constants,
                ..Default::default()
            },
            targets: &[],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 0,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    // The units' flat shade (UI-01-SHADES, RENDER-06-XRAY-01): the object shader's flat
    // fragment, alpha-blended, testing **greater** depth - it passes exactly where the unit
    // lies behind something already drawn (a tree, a building), and fails where the unit
    // itself or nothing is in front of it. No depth is written, and back faces are culled
    // (the engine's state block, 0x005CCDC0's cull word 3, kept by 0x0094C480).
    let silhouette_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render silhouette pipeline"),
        layout: Some(&shadow_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_silhouette"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_silhouette"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(blend_state(Blend::Alpha)),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: culling_primitive(primitive),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample,
        multiview_mask: None,
        cache: None,
    });

    // The water's planar reflection (RENDER-01-23): the same shaders and layouts, drawn
    // single-sample into the half-resolution mirror target.
    let single = wgpu::MultisampleState::default();
    let reflection_object = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render reflection object pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: single,
        multiview_mask: None,
        cache: None,
    });
    // The black sheets in the mirror (hdplants27, ours): the mirror drew the opaque blend only,
    // so a sheet (a dead tree's branch cards, an HD fir card, RENDER-01-07) was missing from the
    // water. Drawn after the opaque blocks, blended at its own alpha (the main pass's coverage
    // with a single sample: the faint black rim keeps its own opacity) and with no depth write,
    // so a sheet's rim never hides what is drawn after it. The mirror target's alpha is kept.
    let reflection_sheet = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render reflection sheet pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: single,
        multiview_mask: None,
        cache: None,
    });
    let reflection_terrain = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render reflection terrain pipeline"),
        layout: Some(&terrain_layout),
        vertex: wgpu::VertexState {
            module: &terrain_shader,
            entry_point: Some("vs_terrain"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &terrain_shader,
            entry_point: Some("fs_terrain"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: single,
        multiview_mask: None,
        cache: None,
    });
    Pipelines {
        shader,
        sky_shader,
        frame_bgl,
        material_bgl,
        water_material_bgl,
        shadow_bgl,
        terrain_bgl,
        material: pipelines,
        terrain: terrain_pipeline,
        shadow: shadow_pipeline,
        shadow_outline: shadow_outline_pipeline,
        silhouette: silhouette_pipeline,
        reflection_object,
        reflection_sheet,
        reflection_terrain,
        target_format,
        samples,
        extreme: std::sync::OnceLock::new(),
    }
}
impl GpuRenderer {
    /// Upload the scene and build the pipeline for `target_format`.
    pub fn new(
        context: &GpuContext,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
    ) -> R<GpuRenderer> {
        Self::new_with(context, scene, target_format, None, &[], false)
    }

    /// [`GpuRenderer::new`] for a scene that may hold textures whose pixels were released after
    /// an earlier upload ([`GpuRenderer::release_texture_data`]): those are taken from
    /// `previous`'s GPU textures by name and size, so a rebuild never needs the pixels again.
    pub fn new_reusing(
        context: &GpuContext,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        previous: Option<&GpuRenderer>,
    ) -> R<GpuRenderer> {
        let shared = previous
            .map(GpuRenderer::share_textures)
            .unwrap_or_default();
        Self::new_with(context, scene, target_format, previous, &shared, false)
    }

    /// [`GpuRenderer::new`] whose ground arrays are left empty for
    /// [`GpuRenderer::fill_ground`] (perf-r48): the window's map change fills them in slices, so a
    /// rebuild's 1.0-1.5 s of ground layers does not run inside one call. Nothing may draw the
    /// scene until `fill_ground` says it is whole.
    pub fn new_deferred_ground(
        context: &GpuContext,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
    ) -> R<GpuRenderer> {
        Self::new_with(context, scene, target_format, None, &[], true)
    }

    /// [`GpuRenderer::new_deferred_ground`] taking the textures an earlier renderer of the *same*
    /// scene already holds (PERF-01-SCENE-47): a same-map reload names the same files, so a
    /// texture whose name and size match is taken as it is and not uploaded again. The caller
    /// keeps the old renderer drawing until the swap - it still owns its handles - and releases it
    /// there with [`GpuRenderer::release_scene_except`], so the two renderers share one GPU copy.
    pub fn new_deferred_ground_sharing(
        context: &GpuContext,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        shared: &[SharedTexture],
    ) -> R<GpuRenderer> {
        Self::new_with(context, scene, target_format, None, shared, true)
    }

    fn new_with(
        context: &GpuContext,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        previous: Option<&GpuRenderer>,
        shared: &[SharedTexture],
        defer_ground: bool,
    ) -> R<GpuRenderer> {
        let device = &context.device;
        let queue = &context.queue;
        let samples = supported_samples(&context.adapter, target_format);
        let metal_enabled = std::env::var("OPENFORCE_METAL").map_or(true, |v| v != "0");
        let profiling = std::env::var_os("OPENFORCE_PROFILE").is_some();
        let mut stages: Vec<(&'static str, f64)> = Vec::new();
        let mut lap_at = std::time::Instant::now();
        let lap = |stages: &mut Vec<(&'static str, f64)>,
                   lap_at: &mut std::time::Instant,
                   name: &'static str| {
            if profiling {
                stages.push((name, lap_at.elapsed().as_secs_f64() * 1000.0));
                *lap_at = std::time::Instant::now();
            }
        };

        // The pipelines and their layouts are the format's, not the scene's: a map change reuses
        // them (perf-r47).
        let pipes = cached_pipelines(context, target_format);
        let frame_bgl = pipes.frame_bgl.clone();
        let material_bgl = pipes.material_bgl.clone();
        let water_material_bgl = pipes.water_material_bgl.clone();
        let shadow_bgl = pipes.shadow_bgl.clone();
        let terrain_bgl = pipes.terrain_bgl.clone();
        let sky_shader = pipes.sky_shader.clone();
        let shader = pipes.shader.clone();
        // The screen-space ambient occlusion (lane visao31): its result image is bound into every
        // material's group, so it is made before them; the pass itself draws only while the
        // setting is on (`crate::quality::ao`).
        let ao_pass = crate::ao::AoPass::new(context, &frame_bgl);
        let sky = crate::environment::SkyGpu::new(device, queue, &frame_bgl, &sky_shader, scene)?;
        let sky_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render sky pipeline layout"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&sky.layout)],
            immediate_size: 0,
        });
        lap(&mut stages, &mut lap_at, "sky");
        // The vertex layouts the skinner's pipeline takes (the scene pipelines carry their own).
        let attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 24,
                shader_location: 2,
            },
        ];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: VERTEX_BYTES as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        };
        let instance_attributes: [wgpu::VertexAttribute; 5] =
            std::array::from_fn(|i| wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16 * i as u64,
                shader_location: 3 + i as u32,
            });
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: INSTANCE_BYTES,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &instance_attributes,
        };
        let buffers = [Some(vertex_layout.clone()), Some(instance_layout.clone())];
        let primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        };
        let multisample = wgpu::MultisampleState {
            count: supported_samples(&context.adapter, target_format),
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let pipelines: Vec<wgpu::RenderPipeline> = pipes.material.clone();
        let terrain_pipeline = pipes.terrain.clone();
        let shadow_pipeline = pipes.shadow.clone();
        let shadow_pipeline_outline = pipes.shadow_outline.clone();
        let silhouette_pipeline = pipes.silhouette.clone();

        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render sky pipeline"),
            layout: Some(&sky_layout),
            vertex: wgpu::VertexState {
                module: &sky_shader,
                entry_point: Some("vs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &sky_shader,
                entry_point: Some("fs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive,
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            multiview_mask: None,
            cache: None,
        });
        // The water's planar reflection (RENDER-01-23): the same shaders and layouts, drawn
        // single-sample into the half-resolution mirror target (cached with them, perf-r47).
        let single = wgpu::MultisampleState::default();
        let reflection_object = pipes.reflection_object.clone();
        let reflection_sheet = pipes.reflection_sheet.clone();
        let reflection_terrain = pipes.reflection_terrain.clone();
        let reflection_sky = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render reflection sky pipeline"),
            layout: Some(&sky_layout),
            vertex: wgpu::VertexState {
                module: &sky_shader,
                entry_point: Some("vs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &sky_shader,
                entry_point: Some("fs_sky"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive,
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: single,
            multiview_mask: None,
            cache: None,
        });
        let material_blends: Vec<(Blend, bool)> = material_passes(scene);
        let mesh_bounds: Vec<Option<(Vec3, f32)>> = scene
            .meshes
            .iter()
            .map(|m| {
                let (lo, hi) = m.bounds()?;
                let centre = (lo + hi).scale(0.5);
                Some((centre, (hi - lo).length() * 0.5))
            })
            .collect();
        let mesh_half_heights: Vec<f32> = scene.meshes.iter().map(|m| half_height(m)).collect();
        let material_caster = caster_materials(scene);
        let mesh_casts: Vec<bool> = scene
            .meshes
            .iter()
            .map(|m| mesh_has_caster(m, &material_caster))
            .collect();
        let mesh_unlit = mesh_unlit_of(scene);
        let mesh_sway: Vec<f32> = scene
            .meshes
            .iter()
            .map(|m| {
                m.submeshes
                    .iter()
                    .map(|s| {
                        scene
                            .materials
                            .get(s.material)
                            .map(|mat| mat.sway)
                            .unwrap_or(0.0)
                    })
                    .fold(0.0f32, f32::max)
            })
            .collect();

        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render frame"),
            size: std::mem::size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render frame"),
            layout: &frame_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });
        let reflection_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render reflection frame"),
            size: std::mem::size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let reflection_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render reflection frame"),
            layout: &frame_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: reflection_buffer.as_entire_binding(),
            }],
        });
        let node_count = scene.nodes.len();
        let capacity = (node_count.max(16) as u64 * 2).next_power_of_two();
        let instances = Instances {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render instances"),
                size: capacity * INSTANCE_BYTES,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            capacity,
        };

        // The sun's shadow maps.
        let light = scene.light.unwrap_or_else(SceneLight::neutral);
        let shadow_side = if light.shadows { shadow_map_size() } else { 1 }
            .min(device.limits().max_texture_dimension_2d);
        let kept = shadow_texture(device, shadow_side, "sf-render shadow map (still casters)");
        let frame_map = shadow_texture(device, shadow_side, "sf-render shadow map");
        let shadow = ShadowMaps {
            kept_view: kept.create_view(&wgpu::TextureViewDescriptor::default()),
            frame_view: frame_map.create_view(&wgpu::TextureViewDescriptor::default()),
            kept,
            frame: frame_map,
            side: shadow_side,
        };
        let shadow_sampler = device.create_sampler(&shadow_sampler_descriptor());
        let wet_maps = crate::wetness::WetMaps::new(
            device,
            scene
                .terrain_surface
                .as_ref()
                .and_then(|s| Some((u32::try_from(s.side).ok()?, s.heights.as_slice()))),
        );
        let face_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render face slots"),
            size: crate::face_morph::FACE_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &face_buffer,
            0,
            &vec![0u8; crate::face_morph::FACE_UNIFORM_BYTES as usize],
        );
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render shadow"),
            layout: &shadow_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&shadow.frame_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&sky.cube_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sky.cube_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&wet_maps.view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&wet_maps.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: face_buffer.as_entire_binding(),
                },
            ],
        });
        let water = crate::fluid::gpu::FluidGpu::new(
            device,
            queue,
            &crate::environment::WaterPipelineParts {
                frame_bgl: &frame_bgl,
                material_bgl: &material_bgl,
                water_material_bgl: &water_material_bgl,
                shadow_bgl: &shadow_bgl,
                buffers: &buffers,
                primitive,
                multisample,
                target_format,
                refraction: samples > 1,
            },
            scene,
        );
        lap(&mut stages, &mut lap_at, "water");

        // Meshes.
        let mut figure_arenas = FigureArenas::default();
        let is_figure = figure_meshes(scene);
        let meshes: Vec<Option<GpuMesh>> = scene
            .meshes
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let arenas = is_figure.get(i).copied().unwrap_or(false);
                upload_mesh(device, queue, m, arenas.then_some(&mut figure_arenas))
            })
            .collect();
        lap(&mut stages, &mut lap_at, "meshes");

        // Textures, and a 1×1 white fallback for materials without one.
        let sampler_lod = crate::quality::texture_min_lod();
        let sampler = world_sampler(device);
        let mode_samplers = address_samplers(device);
        let mut textures = Vec::with_capacity(scene.textures.len());
        let mut texture_views: Vec<wgpu::TextureView> = Vec::with_capacity(scene.textures.len());
        // The same textures read as numbers: a normal map's texels are a vector, so its view is
        // the linear twin of the colour view (RENDER-01-R28-matlook-2).
        let mut texture_linear: Vec<wgpu::TextureView> = Vec::with_capacity(scene.textures.len());
        // The staging of the writes is recycled as the upload goes (PERF-01-VRAM).
        let mut flush = crate::vram::UploadFlush::default();
        // Whether the device samples the files' block formats (the format a reuse must match).
        let block_device = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        // The scene indices of the textures taken from `shared` (PERF-01-SCENE-47). The streamed
        // upload skips them: their content is already on the GPU.
        let mut reused = std::collections::BTreeSet::new();
        let mut streamed_files = StreamedFiles::default();
        // The decoded textures' levels are made ahead on worker threads; the uploads stay in
        // scene order (perf-r68, [`with_decoded_ahead`]).
        with_decoded_ahead(&scene.textures, 0, block_device, false, |take| {
            for (i, texture) in scene.textures.iter().enumerate() {
                let prep = take(i);
                let gpu = match shared_texture(shared, texture, block_device) {
                    Some(held) => {
                        reused.insert(i);
                        held
                    }
                    None => {
                        // A streamed texture (PERF-01-RAM) is created at its file's shape and
                        // filled in by [`GpuRenderer::upload_released`].
                        let (gpu, new) = if texture.pixels_released() {
                            streamed_files.texture(device, i, texture)
                        } else {
                            let gpu = upload_prepared_or_placeholder(device, queue, texture, prep);
                            (gpu, true)
                        };
                        if new {
                            flush.wrote(device, queue, crate::vram::texture_bytes(&gpu));
                        }
                        gpu
                    }
                };
                if std::env::var_os("OPENFORCE_MIP_DEBUG").is_some() {
                    let kind = match &texture.pixels {
                        crate::scene::TexturePixels::Blocks(b) => format!("blocks {:?}", b.format),
                        crate::scene::TexturePixels::Rgba8(_) => "decoded".to_string(),
                    };
                    eprintln!(
                        "mip: {} {:?} {}x{} levels {} ({})",
                        texture.name,
                        gpu.format(),
                        gpu.width(),
                        gpu.height(),
                        gpu.mip_level_count(),
                        if texture.pixels_released() {
                            "streamed".to_string()
                        } else {
                            kind
                        },
                    );
                }
                let (colour_view, linear_view) = colour_and_linear_views(&gpu);
                texture_views.push(colour_view);
                texture_linear.push(linear_view);
                textures.push(gpu);
            }
        });
        lap(&mut stages, &mut lap_at, "textures");
        let white = create_texture(device, queue, "white", 1, 1, &[255, 255, 255, 255])?;
        let white_view = white.create_view(&wgpu::TextureViewDescriptor::default());
        // The 1-pixel stand-ins a material without a specular or normal map binds (its uniform's
        // flags ignore them): white for the specular tint, flat (128, 128) for the normal. Both
        // stay alive with the scene's textures.
        let flat_normal = create_texture(device, queue, "flat normal", 1, 1, &[128, 128, 0, 255])?;
        let flat_normal_view = flat_normal.create_view(&wgpu::TextureViewDescriptor::default());
        let mut stand_ins = vec![white.clone(), flat_normal];

        // Materials.
        let mut materials = Vec::with_capacity(scene.materials.len());
        let mut color_buffers = Vec::with_capacity(scene.materials.len());
        // Whether a material's texture may hold holes (a leaf, a hair card): the AO depth prepass
        // leaves those meshes out, because their whole quad would occlude (see `ao`'s module note).
        let mut material_holes = Vec::with_capacity(scene.materials.len());
        let plant_heights = plant_heights(scene);
        for (index, material) in scene.materials.iter().enumerate() {
            let view = material
                .texture
                .and_then(|t| texture_views.get(t))
                .unwrap_or(&white_view);
            let gpu_texture = material.texture.and_then(|t| textures.get(t));
            // A material's own specular map and normal map (RENDER-01-R28-matlook-1/2), each with
            // its own index; a material without one binds the 1-pixel stand-in its flags ignore.
            let specular_view = material
                .specular
                .and_then(|s| s.texture)
                .and_then(|t| texture_views.get(t))
                .unwrap_or(&white_view);
            let normal_view = material
                .normal_map
                .and_then(|t| texture_linear.get(t))
                .unwrap_or(&flat_normal_view);
            let outline = outline_material(material, &scene.textures, gpu_texture);
            material_holes.push(outline.is_some());
            let (bind_group, color) = upload_material(
                device,
                queue,
                &material_bgl,
                sampler_for(&sampler, &mode_samplers, material.address),
                view,
                gpu_texture,
                outline,
                material,
                plant_heights.get(index).copied().unwrap_or(0.0),
                metal_enabled,
                &ExtraMaps {
                    specular: specular_view,
                    normal: normal_view,
                },
                ao_pass.result(),
                window_slot(material, &scene.textures),
            );
            materials.push(bind_group);
            color_buffers.push(color);
        }
        lap(&mut stages, &mut lap_at, "materials");
        // The water's own material groups (RENDER-01-R28-matlook-1/2): the material's same colour
        // uniform and view, bound against the smaller water layout (three entries) so the water's
        // fragment stage stays under the downlevel 16-sampled-texture limit. `water_material_of`
        // maps a scene material index to its entry here; `None` for a material that is not water.
        let (water_groups, water_material_of) = water_bind_groups(
            device,
            &water_material_bgl,
            &sampler,
            scene,
            &texture_views,
            &color_buffers,
            &white_view,
        );

        // The terrain surface.
        let mut pending_ground: Vec<GroundFill> = Vec::new();
        let terrain = match &scene.terrain_surface {
            Some(surface) if surface.side > 0 && !surface.layers.is_empty() => {
                let side = surface.side as u32;
                let cells = surface.side * surface.side;
                if surface.cell_layers.len() != cells || surface.cell_weights.len() != cells {
                    return Err(err(
                        ErrorKind::Schema,
                        "the terrain surface's cell tables do not cover the map",
                    ));
                }
                // The arrays are made empty here and filled by `fill_ground` (perf-r48: the fill
                // is 1.0-1.5 s of decoding and mip chains per map and runs in slices).
                let (ground, base_stage) = ground_texture(device, "base", &surface.layers, false)?;
                pending_ground.push(GroundFill {
                    slot: 0,
                    detail: false,
                    normal: false,
                    at: 0,
                    layers: surface.layers.len(),
                    slices: slices_of(&base_stage),
                });
                // A ground without a second stage mixes its base with itself: the base's array
                // serves both bindings, and no second array of the same texels is made (128 MiB
                // of Greyfell's VRAM, PERF-01-RAM).
                let same_detail = surface.detail_layers.len() != surface.layers.len()
                    || surface.detail_layers == surface.layers;
                let (second, second_stage) = if same_detail {
                    (ground.clone(), base_stage.clone())
                } else {
                    let (texture, stage) =
                        ground_texture(device, "second", &surface.detail_layers, false)?;
                    pending_ground.push(GroundFill {
                        slot: 1,
                        detail: true,
                        normal: false,
                        at: 0,
                        layers: surface.detail_layers.len(),
                        slices: slices_of(&stage),
                    });
                    (texture, stage)
                };
                // The generated normal bundle (`RENDER-01-83`): one slice per detail layer at
                // the second stage's own slice indices (the shader reads the second-stage slice
                // byte from `ground_table`), capped at 256², a neutral slice where a ground has
                // no map. A surface built without one (the editor's, a test fixture's) gets
                // neutral slices for every layer, so a layer index is always valid.
                let neutrals: Vec<crate::scene::TextureData>;
                let normal_source: &[crate::scene::TextureData] =
                    if surface.normal_layers.is_empty() {
                        neutrals = (0..second_stage.count)
                            .map(|i| crate::ground_array::neutral_normal(format!("neutral {i}")))
                            .collect();
                        &neutrals
                    } else {
                        &surface.normal_layers
                    };
                let (normal, normal_stage) = ground_texture(device, "normal", normal_source, true)?;
                pending_ground.push(GroundFill {
                    slot: 3,
                    detail: false,
                    normal: true,
                    at: 0,
                    layers: normal_source.len(),
                    slices: normal_slices(&normal_stage, &second_stage)?,
                });
                let plain_arrays = base_stage.is_plain() && second_stage.is_plain();
                let layer_table =
                    crate::ground_array::table(&base_stage, &second_stage, &surface.mirrored);
                let layer_count = surface.layers.len();
                let cell_texels: Vec<u8> =
                    bytemuck::cast_slice::<_, u8>(&surface.cell_layers).to_vec();

                let layers = data_texture(
                    device,
                    queue,
                    "sf-render terrain cell layers",
                    side,
                    wgpu::TextureFormat::Rgba8Uint,
                    4,
                    bytemuck::cast_slice(&surface.cell_layers),
                );
                let weights = data_texture(
                    device,
                    queue,
                    "sf-render terrain cell weights",
                    side,
                    wgpu::TextureFormat::Rgba8Unorm,
                    4,
                    bytemuck::cast_slice(&surface.cell_weights),
                );
                let (lm_side, sky_plane, lm_data) = match &surface.lightmap {
                    Some(map) if map.side == surface.side => {
                        (side, map.sky.clone(), interleave(&map.sun, &map.sky))
                    }
                    _ => (1, vec![255], vec![255, 255]),
                };
                let lightmap = data_texture(
                    device,
                    queue,
                    "sf-render terrain light map",
                    lm_side,
                    wgpu::TextureFormat::Rg8Unorm,
                    2,
                    &lm_data,
                );
                // The contact ground: a darkening byte per texel, `CONTACT_TEXELS_PER_CELL` per
                // cell; a map without one (or a size mismatch) draws none (all zero).
                let contact_side = side * crate::terrain::CONTACT_TEXELS_PER_CELL as u32;
                let contact_len = (contact_side * contact_side) as usize;
                let contact_data = if surface.contact.len() == contact_len {
                    surface.contact.clone()
                } else {
                    vec![0u8; contact_len]
                };
                let contact = data_texture(
                    device,
                    queue,
                    "sf-render terrain contact",
                    contact_side,
                    wgpu::TextureFormat::R8Unorm,
                    1,
                    &contact_data,
                );
                let (overlay_index, overlay_records) = overlay_textures(device, queue, surface);
                let lightmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("sf-render light map sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    ..Default::default()
                });
                let view =
                    |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
                let bind_parts = TerrainBindParts {
                    layout: terrain_bgl.clone(),
                    sampler: sampler.clone(),
                    lightmap_sampler,
                    layers: view(&layers),
                    weights: view(&weights),
                    lightmap: view(&lightmap),
                    contact: view(&contact),
                    overlay_index: view(&overlay_index),
                    overlay_records: view(&overlay_records),
                    table: ground_table(device, queue, &layer_table),
                };
                let bind_group = bind_parts.bind_group(device, &ground, &second, &normal);
                let (chunked, chunks) = scene
                    .meshes
                    .get(surface.mesh)
                    .map(|m| chunk_terrain(m))
                    .unwrap_or_default();
                let index = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sf-render terrain chunks"),
                    size: (chunked.len().max(1) * 4) as u64,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                if !chunked.is_empty() {
                    queue.write_buffer(&index, 0, bytemuck::cast_slice(&chunked));
                }
                let heights = if surface.heights.len() == cells && lm_side == side {
                    surface.heights.clone()
                } else {
                    Vec::new()
                };
                Some(GpuTerrain {
                    bind_group,
                    side: surface.side as f32,
                    repeat: surface.repeat_cells.max(1e-3),
                    lit: surface.lightmap.is_some(),
                    base_repeats: surface.base_repeats.max(1e-3),
                    d_from: surface.d_variant_from as f32,
                    mesh: surface.mesh,
                    index,
                    chunks,
                    lightmap: lightmap.clone(),
                    lightmap_side: lm_side,
                    sky_plane,
                    heights: Arc::new(heights),
                    cell_layers: layers,
                    cell_weights: weights,
                    cell_side: side,
                    index_capacity: chunked.len(),
                    bind_parts,
                    cell_texels,
                    shared_detail: same_detail,
                    plain_arrays,
                    layer_count,
                    ground: ground.clone(),
                    second: second.clone(),
                    normal: normal.clone(),
                    _textures: vec![ground, second, lightmap, normal],
                })
            }
            _ => None,
        };

        textures.append(&mut stand_ins);

        lap(&mut stages, &mut lap_at, "terrain");
        let shafts = if light.angle.is_some()
            && std::env::var("OPENFORCE_GODRAYS").ok().as_deref() != Some("0")
        {
            Some(crate::shafts::ShaftGpu::new(
                device,
                queue,
                scene.environment.as_ref().and_then(|e| e.glare.as_ref()),
                &frame_bgl,
                &material_bgl,
                &shader,
                &vertex_layout,
                &instance_layout,
                target_format,
                samples,
                1280,
                720,
            )?)
        } else {
            None
        };
        // The volumetric clouds (lane clouds-r46): a world with a clock draws a deck; a scene
        // without one (a menu's model) keeps the sky's own clear colour.
        // A rebuilt renderer keeps the run's own choice (the video options' row) over the
        // environment's default (lane clouds-r46).
        let cloud_quality =
            previous.map_or_else(crate::clouds::CloudQuality::from_env, |p| p.cloud_quality);
        let clouds = if light.angle.is_some() {
            Some(crate::clouds::CloudGpu::new(
                device,
                &frame_bgl,
                target_format,
                samples,
                1280,
                720,
                cloud_quality,
            )?)
        } else {
            None
        };

        // The precipitation pass (RENDER-09-01): the frame's layout plus the water field (the
        // ground a fall ends on), the scene's top-down cover (RENDER-09-04) and the terrain's
        // own heights (RENDER-09-07: a drop lands on the land the camera sees).
        let cover = crate::precip::CoverMap::build(
            device,
            queue,
            scene,
            &scene.nodes.iter().map(|n| n.transform).collect::<Vec<_>>(),
            scene
                .terrain_surface
                .as_ref()
                .and_then(|s| u32::try_from(s.side).ok())
                .unwrap_or(0),
            CELL_UNITS,
        );
        let ground = crate::precip::GroundMap::build(
            device,
            queue,
            scene
                .terrain_surface
                .as_ref()
                .and_then(|s| u32::try_from(s.side).ok())
                .unwrap_or(0),
            scene
                .terrain_surface
                .as_ref()
                .map(|s| s.heights.as_slice())
                .unwrap_or(&[]),
            crate::terrain::TerrainScale::ENGINE,
        );
        let precip = crate::precip::PrecipGpu::new(
            device,
            &frame_bgl,
            water.ground_field(),
            cover,
            ground,
            target_format,
            samples,
        )?;
        // The wind's ambient particles (RENDER-04 V-07, ours): their own small pass, drawn only
        // when the setting asks for them (off by default).
        let ambient = crate::ambient::AmbientGpu::new(device, &frame_bgl, target_format, samples)?;
        let ground_marks =
            crate::ground_marks::MarksGpu::new(device, &frame_bgl, target_format, samples);

        let fog_veil = crate::fogveil::FogVeilGpu::new(device, target_format, samples)?;
        lap(&mut stages, &mut lap_at, "passes");
        if profiling {
            let total: f64 = stages.iter().map(|(_, ms)| ms).sum();
            let parts = stages
                .iter()
                .map(|(name, ms)| format!("{name} {ms:.1}"))
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "profile: renderer build ({} textures, {} meshes, {} materials) {:.1} ms: {parts}",
                scene.textures.len(),
                scene.meshes.len(),
                scene.materials.len(),
                total + lap_at.elapsed().as_secs_f64() * 1000.0,
            );
        }

        let mut built = GpuRenderer {
            pipelines,
            terrain_pipeline,
            shadow_pipeline,
            shadow_pipeline_outline,
            silhouette_pipeline,
            silhouette_nodes: Vec::new(),
            pipes: Arc::clone(&pipes),
            xlight: Mutex::new(None),
            mirror_level: Mutex::new(None),
            sky_pipeline,
            sky,
            water,
            reflection_object,
            reflection_sheet,
            reflection_terrain,
            reflection_sky,
            reflection_buffer,
            reflection_group,
            reflection_targets: Mutex::new(None),
            reflection_epoch: std::sync::atomic::AtomicU64::new(0),
            reflection_enabled: std::env::var("OPENFORCE_REFLECTION").map_or(true, |v| v != "0"),
            metal_enabled,
            shafts,
            clouds,
            cloud_quality,
            precip,
            ambient,
            ground_marks,
            wet_maps,
            fog_veil,
            weather: crate::orchestra::Director::with_tiles(
                crate::weather::State::new(
                    scene.climate.with_tiles(scene.tile_climate),
                    scene.map_seed,
                    0.0,
                    scene.weather_slots.clone(),
                ),
                scene.tile_climate,
            ),
            precipitation: true,
            rain_quality: previous
                .map_or_else(crate::precip::RainQuality::from_env, |p| p.rain_quality),
            sim: 0.0,
            material_blends,
            material_water: water_materials(scene),
            material_decal: ground_decal_materials(scene),
            material_sheet: sheet_materials(scene, samples),
            material_cull: cull_materials(scene),
            material_depth_test: depth_test_materials(scene),
            address_samplers: mode_samplers,
            material_fx: scene.materials.iter().map(|m| m.figure_fx).collect(),
            ember_drawn: std::sync::atomic::AtomicBool::new(false),
            clock: None,
            pace_offset: 0.0,
            mesh_bounds,
            mesh_half_heights,
            material_caster,
            mesh_casts,
            mesh_unlit,
            mesh_sway,
            frame_bind_group,
            frame_buffer,
            shadow_bind_group,
            shadow,
            box_anchor: Mutex::new(None),
            kept_shadow: Mutex::new(None),
            last_box: Mutex::new(None),
            still_moved: AtomicBool::new(true),
            instances: Mutex::new(instances),
            cull_scratch: Mutex::new(CullScratch::default()),
            node_count,
            node_kinds: scene.nodes.iter().map(|n| n.kind).collect(),
            node_meshes: scene.nodes.iter().map(|n| n.mesh).collect(),
            camera: scene.camera.to_camera(),
            node_transforms: scene.nodes.iter().map(|n| n.transform).collect(),
            node_fades: Vec::new(),
            node_looks: Vec::new(),
            effects: None,
            meshes,
            figure_arenas,
            skinner: Mutex::new(crate::skinning::GpuSkinner::new(device)),
            faces: Mutex::new(crate::face_morph::FaceSlots::default()),
            face_buffer,
            materials,
            water_materials: water_groups,
            water_material_of,
            refract: refract_gpu(context, scene, target_format, None),
            terrain,
            light,
            world_light: scene.light.is_some(),
            lightmap_params: crate::lighting::lightmap_params(0.5),
            fog_shift: None,
            original_shadow_half: None,
            shadow_focus: None,
            lit_day: None,
            shadow_sun_dir: None,
            live_sun_dir: None,
            swept_angle: Mutex::new(light.angle),
            sweep: Mutex::new(None),
            target_format,
            samples,
            targets: Mutex::new(None),
            post_aa: Mutex::new(None),
            display_peak: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
            stats: Mutex::new(RenderStats::default()),
            gpu_timer: crate::perf::GpuTimer::new(device, &context.queue),
            timings: Mutex::new(crate::perf::Spans::default()),
            started: std::time::Instant::now(),
            clear_alpha: 1.0,
            material_bgl,
            water_material_bgl,
            sampler,
            sampler_lod,
            white_view,
            texture_views,
            texture_linear,
            texture_keys: texture_keys(scene),
            streamed_seen: std::sync::atomic::AtomicUsize::new(0),
            reused,
            streamed_files,
            deferred_heads: std::collections::BTreeSet::new(),
            mesh_keys: mesh_keys(scene),
            terrain_key: terrain_key(scene),
            terrain_hash: terrain_fingerprint(scene),
            pending_ground,
            ao: ao_pass,
            material_holes,
            bloom: crate::quality::bloom().then(|| crate::bloom::BloomChain::new(device)),
            _textures: textures,
            _color_buffers: color_buffers,
        };
        if !defer_ground && !built.pending_ground.is_empty() {
            // Every other caller draws the scene at once: the ground layers go in here, unlimited.
            built.fill_ground(device, queue, scene, crate::vram::SliceBudget::default());
        }
        Ok(built)
    }

    /// Fill a bounded slice of the ground layers a rebuild left empty (perf-r48): one layer of
    /// one array per step, under the hand-over's [`crate::vram::SliceBudget`]. `true` when every
    /// layer is in.
    pub fn fill_ground(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        budget: crate::vram::SliceBudget,
    ) -> bool {
        if self.pending_ground.is_empty() {
            return true;
        }
        let started = std::time::Instant::now();
        let mut wrote = 0usize;
        let mut flush = crate::vram::UploadFlush::default();
        for fill in self.pending_ground.iter_mut() {
            if wrote > 0
                && ((budget.bytes > 0 && flush.queued_bytes() >= budget.bytes)
                    || (budget.ms > 0.0 && started.elapsed().as_secs_f64() * 1000.0 >= budget.ms))
            {
                return false;
            }
            let Some(surface) = scene.terrain_surface.as_ref() else {
                fill.at = fill.layers;
                continue;
            };
            let layers = if fill.normal {
                &surface.normal_layers
            } else if fill.detail {
                &surface.detail_layers
            } else {
                &surface.layers
            };
            let Some(texture) = self
                .terrain
                .as_ref()
                .and_then(|t| t._textures.get(fill.slot))
            else {
                fill.at = fill.layers;
                continue;
            };
            while fill.at < fill.layers {
                if wrote > 0
                    && (budget.ms > 0.0 && started.elapsed().as_secs_f64() * 1000.0 >= budget.ms)
                {
                    return false;
                }
                // The normal bundle's content is the surface's maps, or the neutral texel for a
                // surface built without one (the editor's, a test fixture's) - and for a layer the
                // list is short of (a later-grown layer).
                let neutral = crate::ground_array::neutral_normal(format!("neutral {}", fill.at));
                let layer = if fill.normal {
                    surface.normal_layers.get(fill.at).unwrap_or(&neutral)
                } else if let Some(layer) = layers.get(fill.at) {
                    layer
                } else {
                    break;
                };
                // An alias is drawn from the slice of the layer that holds the file.
                if layer.pixels_released() {
                    fill.at += 1;
                    continue;
                }
                let slice = fill.slices.get(fill.at).map_or(fill.at, |s| *s as usize);
                if let Err(e) = write_ground_layer(queue, texture, slice, layer) {
                    eprintln!("render: {e}; that ground layer stays empty");
                }
                // What the layer occupies on the GPU: the blocks it uploads, else its RGBA8 mip
                // 0 (the chain is small beside it and the budget is a slice size, not a sum).
                let wrote_bytes = layer
                    .rgba8()
                    .map_or_else(|| layer.bytes() as u64, |rgba| rgba.len() as u64);
                flush.wrote(device, queue, wrote_bytes);
                fill.at += 1;
                wrote += 1;
                if budget.bytes > 0 && flush.queued_bytes() >= budget.bytes {
                    break;
                }
            }
        }
        self.pending_ground.retain(|f| f.at < f.layers);
        self.pending_ground.is_empty()
    }

    /// Whether the ground layers are still filling ([`GpuRenderer::fill_ground`]).
    pub fn ground_pending(&self) -> bool {
        !self.pending_ground.is_empty()
    }

    /// Take on a scene that grew from the one this renderer holds (new figures appended, nodes
    /// hidden): only the new textures, meshes and materials are uploaded; what was there stays
    /// on the GPU. `Ok(false)` when the scene did not grow from this one (another map, a changed
    /// terrain): the caller builds a new renderer.
    /// How many scene textures this renderer holds. A grown scene ([`GpuRenderer::extend`])
    /// appends its new textures behind these, so a streamed fill after an extension starts here:
    /// the ones before it were filled when they arrived (PERF-01-EXTEND-61).
    pub fn texture_count(&self) -> usize {
        self.texture_views.len()
    }

    pub fn extend(&mut self, context: &GpuContext, scene: &Scene) -> R<bool> {
        self.extend_with(context, scene, false)
    }

    /// Whether a face head's texture at scene index `from` or later waits for its fill
    /// ([`GpuRenderer::extend_deferring_heads`]).
    pub fn deferred_heads_from(&self, from: usize) -> bool {
        self.deferred_heads.range(from..).next().is_some()
    }

    /// [`GpuRenderer::extend`] for a caller that fills the grown textures in slices afterwards
    /// ([`GpuRenderer::upload_released_slice`], the live window's hand-over): a face head's
    /// textures join as placeholders and the slices write them, one per slice (FACE-02-36).
    pub fn extend_deferring_heads(&mut self, context: &GpuContext, scene: &Scene) -> R<bool> {
        self.extend_with(context, scene, true)
    }

    fn extend_with(&mut self, context: &GpuContext, scene: &Scene, defer_heads: bool) -> R<bool> {
        let (device, queue) = (&context.device, &context.queue);
        let lap_on = std::env::var_os("OPENFORCE_PROFILE").is_some();
        let mut lap_at = std::time::Instant::now();
        let mut laps: Vec<(&str, f64)> = Vec::new();
        macro_rules! lap {
            ($n:expr) => {
                if lap_on {
                    laps.push(($n, lap_at.elapsed().as_secs_f64() * 1000.0));
                    lap_at = std::time::Instant::now();
                }
            };
        }
        let textures = texture_keys(scene);
        let meshes = mesh_keys(scene);
        // A sampler made for another Texture quality level (Low starts at the second mip) cannot
        // be swapped under the bind groups: the scene is rebuilt, sharing every texture.
        let grew = self.sampler_lod == crate::quality::texture_min_lod()
            && textures.get(..self.texture_keys.len()) == Some(&self.texture_keys[..])
            && meshes.get(..self.mesh_keys.len()) == Some(&self.mesh_keys[..])
            && scene.materials.len() >= self.materials.len()
            && scene.nodes.len() >= self.node_count
            && terrain_key(scene) == self.terrain_key;
        if !grew {
            return Ok(false);
        }
        lap!("keys");
        let mut flush = crate::vram::UploadFlush::default();
        let block_device = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let first_new = self.texture_views.len();
        // The new figures' decoded textures are made ahead on worker threads, uploaded in order
        // (perf-r68, [`with_decoded_ahead`]). A face head's textures are not: they join as
        // placeholders and the hand-over's slices fill them, one per frame, from the levels the
        // head's loader thread made (FACE-02-36: made and written here they cost the frame
        // 110-160 ms).
        let deferred = &mut self.deferred_heads;
        let streamed_files = &mut self.streamed_files;
        with_decoded_ahead(
            &scene.textures,
            first_new,
            block_device,
            defer_heads,
            |take| {
                for (i, texture) in scene.textures.iter().enumerate().skip(first_new) {
                    // A streamed texture (PERF-01-RAM) uploads from its file once the caller has
                    // filled it in ([`GpuRenderer::upload_released`]).
                    let (gpu, new) = if texture.pixels_released() {
                        streamed_files.texture(device, i, texture)
                    } else if defer_heads && is_head_texture(texture) {
                        deferred.insert(i);
                        (placeholder_texture(device, texture), true)
                    } else {
                        let prep = take(i);
                        let gpu = upload_prepared_or_placeholder(device, queue, texture, prep);
                        (gpu, true)
                    };
                    if new {
                        flush.wrote(device, queue, crate::vram::texture_bytes(&gpu));
                    }
                    let (colour_view, linear_view) = colour_and_linear_views(&gpu);
                    self.texture_views.push(colour_view);
                    self.texture_linear.push(linear_view);
                    // `_textures` is the scene's textures, then the 1x1 white fallback `new` kept
                    // alive: a new texture goes in at its scene index, not behind the fallback (an
                    // index shifted by one filled the streamed uploads into the wrong textures).
                    let at = self
                        .texture_views
                        .len()
                        .saturating_sub(1)
                        .min(self._textures.len());
                    self._textures.insert(at, gpu);
                }
            },
        );
        lap!("textures");
        let is_figure = figure_meshes(scene);
        lap!("figure_meshes");
        for (i, mesh) in scene.meshes.iter().enumerate().skip(self.meshes.len()) {
            let arenas = is_figure.get(i).copied().unwrap_or(false);
            let gpu = upload_mesh(
                device,
                queue,
                mesh,
                arenas.then_some(&mut self.figure_arenas),
            );
            self.meshes.push(gpu);
        }
        lap!("meshes");
        let plant_heights = plant_heights(scene);
        lap!("plant_heights");
        for (index, material) in scene
            .materials
            .iter()
            .enumerate()
            .skip(self.materials.len())
        {
            let view = material
                .texture
                .and_then(|t| self.texture_views.get(t))
                .unwrap_or(&self.white_view);
            let gpu_texture = material.texture.and_then(|t| self._textures.get(t));
            let specular_view = material
                .specular
                .and_then(|s| s.texture)
                .and_then(|t| self.texture_views.get(t))
                .unwrap_or(&self.white_view);
            // A normal map joins its texture as a placeholder and is filled in only by this
            // method's slice; its linear view is the one its material binds.
            let normal_view = material
                .normal_map
                .and_then(|t| self.texture_linear.get(t))
                .unwrap_or(&self.white_view);
            let outline = outline_material(material, &scene.textures, gpu_texture);
            self.material_holes.push(outline.is_some());
            let (bind_group, color) = upload_material(
                device,
                queue,
                &self.material_bgl,
                sampler_for(&self.sampler, &self.address_samplers, material.address),
                view,
                gpu_texture,
                outline,
                material,
                plant_heights.get(index).copied().unwrap_or(0.0),
                self.metal_enabled,
                &ExtraMaps {
                    specular: specular_view,
                    normal: normal_view,
                },
                self.ao.result(),
                window_slot(material, &scene.textures),
            );
            self.materials.push(bind_group);
            self._color_buffers.push(color);
        }
        // The water's three-entry groups follow the grown material list.
        let (groups, of) = water_bind_groups(
            device,
            &self.water_material_bgl,
            &self.sampler,
            scene,
            &self.texture_views,
            &self._color_buffers,
            &self.white_view,
        );
        self.water_materials = groups;
        self.water_material_of = of;
        self.refract = refract_gpu(context, scene, self.target_format, self.refract.take());
        lap!("materials");
        self.material_blends = material_passes(scene);
        self.material_water = water_materials(scene);
        self.material_decal = ground_decal_materials(scene);
        self.material_sheet = sheet_materials(scene, self.samples);
        self.material_cull = cull_materials(scene);
        self.material_depth_test = depth_test_materials(scene);
        self.material_fx = scene.materials.iter().map(|m| m.figure_fx).collect();
        let held = self.mesh_half_heights.len();
        self.mesh_half_heights
            .extend(scene.meshes.iter().skip(held).map(|m| half_height(m)));
        for mesh in scene.meshes.iter().skip(self.mesh_bounds.len()) {
            self.mesh_bounds.push(
                mesh.bounds()
                    .map(|(lo, hi)| ((lo + hi).scale(0.5), (hi - lo).length() * 0.5)),
            );
        }
        self.material_caster = caster_materials(scene);
        let casters = &self.material_caster;
        self.mesh_casts = scene
            .meshes
            .iter()
            .map(|m| mesh_has_caster(m, casters))
            .collect();
        lap!("opaque");
        self.mesh_unlit = mesh_unlit_of(scene);
        lap!("unlit");
        self.mesh_sway = scene
            .meshes
            .iter()
            .map(|m| {
                m.submeshes
                    .iter()
                    .map(|s| {
                        scene
                            .materials
                            .get(s.material)
                            .map(|mat| mat.sway)
                            .unwrap_or(0.0)
                    })
                    .fold(0.0f32, f32::max)
            })
            .collect();
        // The nodes: the new ones placed as the scene says, the old ones where the last frame
        // put them unless the scene hid them (a retired figure).
        let hidden = crate::live::hidden_transform();
        for (i, node) in scene.nodes.iter().enumerate() {
            match self.node_transforms.get_mut(i) {
                Some(t) if node.transform == hidden => *t = hidden,
                Some(_) => {}
                None => self.node_transforms.push(node.transform),
            }
        }
        self.node_kinds = scene.nodes.iter().map(|n| n.kind).collect();
        self.node_meshes = scene.nodes.iter().map(|n| n.mesh).collect();
        self.node_count = scene.nodes.len();
        self.texture_keys = textures;
        lap!("nodes");
        self.terrain_hash = terrain_fingerprint(scene);
        self.mesh_keys = meshes;
        self.still_moved.store(true, Ordering::Relaxed);
        if lap_on {
            laps.push(("terrain_fp", lap_at.elapsed().as_secs_f64() * 1000.0));
            eprintln!("profile: extend laps {laps:.1?}");
        }
        Ok(true)
    }

    /// Upload the textures this renderer holds whose pixels the scene no longer carries (a
    /// streamed load, or a build that dropped them as it went: PERF-01-RAM), by reading each
    /// file again, uploading it and dropping the bytes before the next. One texture's bytes are
    /// held at a time, so the map's texture bytes are never all in RAM. `source` answers a
    /// texture's file bytes as the build read them ([`crate::art::Art::source_bytes`]).
    ///
    /// Returns the bytes uploaded. A texture the source cannot answer for gets the same grey
    /// placeholder an unusable one does.
    pub fn upload_released(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        source: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> u64 {
        let mut at = self
            .streamed_seen
            .swap(scene.textures.len(), Ordering::Relaxed);
        let mut total = 0u64;
        loop {
            let (bytes, done) = self.upload_released_slice(
                device,
                queue,
                scene,
                source,
                &mut at,
                crate::vram::SliceBudget::default(),
            );
            total = total.saturating_add(bytes);
            if done {
                return total;
            }
        }
    }

    /// Whether the streamed scene texture `index` draws an earlier entry's GPU texture
    /// (PERF-01-97): nothing of it is read or uploaded.
    pub(crate) fn draws_earlier_file(&self, index: usize) -> bool {
        self.streamed_files.aliases.contains(&index)
    }

    /// One bounded slice of [`GpuRenderer::upload_released`] (PERF-01-SCENE-47): fill streamed
    /// textures from `*at` on until the slice's budget is spent (at least one texture),
    /// advancing `*at`. `(bytes uploaded, whether every streamed texture is filled)`.
    /// Nanoseconds the streamed upload spent reading and inflating files, and writing them to the
    /// GPU, so far (the profile line splits the load's 21 s).
    pub fn stream_split_ms() -> (f64, f64) {
        (
            STREAM_SOURCE_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1.0e6,
            STREAM_FILL_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1.0e6,
        )
    }

    pub fn upload_released_slice(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        source: &dyn Fn(&str) -> Option<Vec<u8>>,
        at: &mut usize,
        budget: crate::vram::SliceBudget,
    ) -> (u64, bool) {
        let started = std::time::Instant::now();
        let mut uploaded = 0u64;
        let mut flush = crate::vram::UploadFlush::default();
        let mut since_submit = 0u64;
        let len = scene.textures.len();
        let first = *at;
        for (index, texture) in scene.textures.iter().enumerate().skip(*at) {
            // `*at` is the index of the texture this slice would do next: leaving it there is
            // where the next slice starts. At least one texture is always done.
            if index > first
                && ((budget.bytes > 0 && uploaded >= budget.bytes)
                    || (budget.ms > 0.0 && started.elapsed().as_secs_f64() * 1000.0 >= budget.ms))
            {
                let submit_clock = std::time::Instant::now();
                queue.submit(std::iter::empty());
                let submitted = submit_clock.elapsed();
                let _ = device.poll(wgpu::PollType::Poll);
                if std::env::var_os("OPENFORCE_PROFILE").is_some() {
                    eprintln!(
                        "profile: boot, upload slice (budget): loop {:.1} ms (of it reading {:.1}, filling {:.1}), submit {:.1} ms, poll {:.1} ms",
                        (submit_clock - started).as_secs_f64() * 1000.0,
                        Self::stream_split_ms().0,
                        Self::stream_split_ms().1,
                        submitted.as_secs_f64() * 1000.0,
                        (submit_clock.elapsed() - submitted).as_secs_f64() * 1000.0
                    );
                }
                return (uploaded, false);
            }
            *at = index + 1;
            let Some(key) = self.texture_keys.get(index) else {
                continue;
            };
            if *key != (texture.name.clone(), texture.width, texture.height) {
                continue;
            }
            // A face head's texture that joined as a placeholder (FACE-02-36): its levels were
            // made on its loader thread; written here, one per slice, so no frame writes more
            // than one head texture.
            if self.deferred_heads.contains(&index) && !texture.pixels_released() {
                if let Some(gpu) = self._textures.get(index) {
                    let written = fill_head_texture(queue, gpu, texture);
                    uploaded = uploaded.saturating_add(written);
                    flush.wrote(device, queue, written);
                }
                queue.submit(std::iter::empty());
                let _ = device.poll(wgpu::PollType::Poll);
                return (uploaded, *at >= len);
            }
            if !texture.pixels_released() {
                continue;
            }
            // An earlier entry of the same file fills the texture both draw.
            if self.streamed_files.aliases.contains(&index) {
                continue;
            }
            // A texture the new renderer took from the old one (a same-map reload,
            // PERF-01-SCENE-47) is already filled: nothing to upload.
            if self.reused.contains(&index) {
                continue;
            }
            let Some(gpu) = self._textures.get(index) else {
                continue;
            };
            if gpu.width() != texture.width || gpu.height() != texture.height {
                eprintln!(
                    "render: streamed texture '{}' is {}x{} in the scene but {}x{} on the GPU; skipped",
                    texture.name,
                    texture.width,
                    texture.height,
                    gpu.width(),
                    gpu.height()
                );
                continue;
            }
            let source_clock = std::time::Instant::now();
            let bytes = source(&texture.name);
            STREAM_SOURCE_NS.fetch_add(
                source_clock.elapsed().as_nanos() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            let fill_clock = std::time::Instant::now();
            let file_levels = bytes
                .as_deref()
                .and_then(sf_image::ktx2::Ktx2Image::shape_levels)
                .unwrap_or(0);
            let filled = match bytes {
                Some(bytes) => fill_uploaded(queue, gpu, texture, &bytes),
                None => Err("the file could not be read".to_string()),
            };
            STREAM_FILL_NS.fetch_add(
                fill_clock.elapsed().as_nanos() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            if std::env::var_os("OPENFORCE_MIP_DEBUG").is_some() {
                eprintln!(
                    "mip: {} {:?} {}x{} levels {} (file levels {})",
                    texture.name,
                    gpu.format(),
                    gpu.width(),
                    gpu.height(),
                    gpu.mip_level_count(),
                    file_levels,
                );
            }
            if let Err(e) = filled {
                eprintln!(
                    "render: texture '{}' not uploaded ({e}); using a placeholder",
                    texture.name
                );
            }
            uploaded = uploaded.saturating_add(crate::vram::texture_bytes(gpu));
            flush.wrote(device, queue, crate::vram::texture_bytes(gpu));
            if let Some(step) = early_submit_bytes() {
                since_submit = since_submit.saturating_add(crate::vram::texture_bytes(gpu));
                if since_submit >= step {
                    queue.submit(std::iter::empty());
                    since_submit = 0;
                }
            }
        }
        // The slice's writes are submitted now and finished ones retired, without waiting: each
        // slice has its own `UploadFlush`, so the 256 MiB flush never saw the sum of many small
        // slices and a loading burst held up to 2.4 GiB of staging (gpumem-r60).
        let submit_clock = std::time::Instant::now();
        queue.submit(std::iter::empty());
        let submitted = submit_clock.elapsed();
        let _ = device.poll(wgpu::PollType::Poll);
        if std::env::var_os("OPENFORCE_PROFILE").is_some() && uploaded > 0 {
            eprintln!(
                "profile: boot, upload slice: loop {:.1} ms, submit {:.1} ms, poll {:.1} ms",
                (submit_clock - started).as_secs_f64() * 1000.0,
                submitted.as_secs_f64() * 1000.0,
                (submit_clock.elapsed() - submitted).as_secs_f64() * 1000.0
            );
        }
        (uploaded, *at >= len)
    }

    /// Drop the CPU pixels of the textures this renderer has already uploaded. The live window
    /// keeps the scene beside the renderer, and nothing reads a texture's pixels once they are on
    /// the GPU: a 512² RGBA texture is 1 MiB, and Greyfell's 586 object textures are 618 MiB
    /// (the owner's "RAM usage is really high"; `examples/ram_report`). A later
    /// [`GpuRenderer::extend`] only uploads the textures past the ones already held, so an
    /// emptied texture is never read again. Returns the bytes freed.
    pub fn release_texture_data(&self, scene: &mut Scene) -> usize {
        let mut freed = 0usize;
        for (i, texture) in scene.textures.iter_mut().enumerate() {
            let uploaded = self.texture_keys.get(i).is_some_and(|(name, w, h)| {
                *name == texture.name && *w == texture.width && *h == texture.height
            });
            if uploaded {
                let at = std::time::Instant::now();
                let had = (texture.bytes(), texture.verdicts.is_some());
                freed = freed.saturating_add(texture.release_pixels());
                if std::env::var_os("OPENFORCE_PROFILE").is_some()
                    && at.elapsed().as_secs_f64() > 0.01
                {
                    eprintln!(
                        "profile: release {} {}x{} bytes {} had_verdicts {} took {:.1} ms",
                        texture.name,
                        texture.width,
                        texture.height,
                        had.0,
                        had.1,
                        at.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
        }
        freed
    }

    /// Whether `scene`'s terrain is the one this renderer drew: a same-map reload shares it (the
    /// ground layers are re-uploaded into the new renderer, but the terrain's identity is the
    /// same). The hand-over uses it to tell a reload from a different map.
    pub fn terrain_matches(&self, scene: &Scene) -> bool {
        terrain_key(scene) == self.terrain_key && terrain_fingerprint(scene) == self.terrain_hash
    }

    /// The textures this renderer holds, as shareable handles (PERF-01-SCENE-47). A same-map
    /// reload's new renderer takes each of them by name and size instead of uploading the file
    /// again; the handle keeps the GPU memory alive while both renderers point at it.
    pub fn share_textures(&self) -> Vec<SharedTexture> {
        self.texture_keys
            .iter()
            .enumerate()
            .filter_map(|(index, (name, width, height))| {
                let texture = self._textures.get(index)?.clone();
                Some(SharedTexture {
                    name: name.clone(),
                    width: *width,
                    height: *height,
                    texture,
                })
            })
            .collect()
    }

    /// Free this renderer's scene on the GPU now: its textures, meshes, figure arenas,
    /// materials, terrain and effects pass (PERF-01-VRAM). Called before the renderer of
    /// another map is built, so the two maps' textures are never resident together: the old
    /// renderer otherwise lives until the new one is made, and a map change peaked at both
    /// maps' textures (wgpu "Out of Memory" with the HD folder, r41). The renderer draws
    /// nothing useful afterwards; the caller replaces it ([`GpuRenderer::replace`]).
    pub fn release_scene(&mut self, device: &wgpu::Device) {
        self.release_scene_except(device, &[]);
    }

    /// [`GpuRenderer::release_scene`], but a texture whose name and size is in `keep` is only
    /// dropped, not destroyed (PERF-01-SCENE-47): a same-map reload's new renderer holds the same
    /// handle, and `destroy` frees a resource *globally*, which would gut the new renderer's copy.
    /// Every other texture, and the meshes, materials, terrain and arenas, are freed as usual.
    pub fn release_scene_except(&mut self, device: &wgpu::Device, keep: &[(String, u32, u32)]) {
        // The bind groups hold their views and buffers: they go first, then each resource is
        // destroyed explicitly (a clone still held elsewhere cannot keep its memory alive).
        self.materials.clear();
        self.texture_views.clear();
        // Keep the key list in step with `_textures` while both drain: a kept texture's handle
        // only goes; the rest are destroyed.
        let keys = std::mem::take(&mut self.texture_keys);
        self.mesh_keys.clear();
        self.terrain_key = None;
        self.effects = None;
        self.terrain = None;
        self.reused.clear();
        self.streamed_files = StreamedFiles::default();
        for (index, texture) in self._textures.drain(..).enumerate() {
            if keys.get(index).is_some_and(|key| keep.contains(key)) {
                drop(texture);
            } else {
                texture.destroy();
            }
        }
        for buffer in self._color_buffers.drain(..) {
            buffer.destroy();
        }
        for mesh in self.meshes.drain(..).flatten() {
            if mesh.arena == 0 {
                mesh.vertex.destroy();
                mesh.index.destroy();
            }
        }
        for chunk in self.figure_arenas.chunks.drain(..) {
            chunk.vertex.destroy();
            chunk.index.destroy();
        }
        if let Ok(mut skinner) = self.skinner.lock() {
            *skinner = crate::skinning::GpuSkinner::new(device);
        }
        self.node_count = 0;
        crate::vram::settle(device);
    }

    /// Become the renderer of another scene, the old scene's GPU resources released first
    /// ([`GpuRenderer::release_scene`]): the map change's peak is one map, not two.
    ///
    /// A rebuild of the same scene (a save/load: its textures' pixels were released after the
    /// first upload) instead takes the textures this renderer still holds
    /// ([`GpuRenderer::new_reusing`]); releasing them first would lose the only copy. Either
    /// way no resource of the old scene outlives the call.
    pub fn replace(
        &mut self,
        context: &GpuContext,
        scene: &Scene,
        format: wgpu::TextureFormat,
    ) -> R<()> {
        if scene.textures.iter().any(pixels_released) {
            // Everything but the textures goes first; the textures the new renderer does not
            // take are freed when the old renderer drops below.
            self.materials.clear();
            self.texture_views.clear();
            self.meshes.clear();
            self.effects = None;
            self.terrain = None;
            let renewed = GpuRenderer::new_reusing(context, scene, format, Some(self))?;
            *self = renewed;
        } else {
            self.release_scene(&context.device);
            *self = GpuRenderer::new(context, scene, format)?;
        }
        crate::vram::settle(&context.device);
        Ok(())
    }

    /// The scene textures this renderer holds, by form: `[curated KTX2 (BC7/BC5/BC4), shipped
    /// blocks (BC1-3), decoded RGBA8]` as `(count, bytes)` (`crate::vram`, PERF-01-VRAM).
    pub fn texture_memory(&self) -> [(u64, u64); 3] {
        let mut out = [(0u64, 0u64); 3];
        for texture in &self._textures {
            use wgpu::TextureFormat as F;
            let slot = match texture.format() {
                F::Bc7RgbaUnormSrgb | F::Bc5RgUnorm | F::Bc4RUnorm => 0,
                F::Bc1RgbaUnormSrgb | F::Bc2RgbaUnormSrgb | F::Bc3RgbaUnormSrgb => 1,
                _ => 2,
            };
            if let Some(entry) = out.get_mut(slot) {
                entry.0 += 1;
                entry.1 = entry.1.saturating_add(crate::vram::texture_bytes(texture));
            }
        }
        out
    }

    /// Whether a mesh is the terrain the terrain pipeline draws.
    fn draws_as_terrain(&self, mesh: usize) -> bool {
        self.terrain.as_ref().is_some_and(|t| t.mesh == mesh)
    }

    /// The main pass's sample count (4 where the adapter allows it).
    pub fn sample_count(&self) -> u32 {
        self.samples
    }

    /// A material's blend and depth write.
    fn pass_of(&self, material: usize) -> (Blend, bool) {
        // The ice golem's glass is drawn after the opaque pass, like a pane (Extreme only).
        if self.material_fx.get(material) == Some(&crate::figure_fx::FigureFx::IceGlass)
            && crate::quality::extreme_lights()
        {
            return (Blend::Alpha, true);
        }
        self.material_blends
            .get(material)
            .copied()
            .unwrap_or((Blend::Opaque, true))
    }

    fn blend_of(&self, material: usize) -> Blend {
        self.pass_of(material).0
    }

    /// Whether a material is drawn into the shadow maps and the godray silhouette.
    fn casts(&self, material: usize) -> bool {
        self.material_caster.get(material).copied().unwrap_or(true)
    }

    /// Whether the main pass draws a material through [`SHEET_PIPELINE`].
    fn is_sheet(&self, material: usize) -> bool {
        self.material_sheet.get(material).copied().unwrap_or(false)
    }

    /// The main pass's pipeline index for a material ([`pipeline_for`]).
    fn main_pipeline(&self, material: usize) -> usize {
        let (blend, depth_write) = self.pass_of(material);
        let cull_back = self.material_cull.get(material).copied().unwrap_or(false);
        let depth_test = self
            .material_depth_test
            .get(material)
            .copied()
            .unwrap_or(true);
        pipeline_for(
            blend,
            depth_write,
            self.is_sheet(material),
            cull_back,
            depth_test,
        )
    }

    /// The camera's distance to what it looks at: the fog's shift and the shadow box's reach.
    fn focus_distance(&self) -> f32 {
        let reach = (self.camera.target - self.camera.eye).length();
        if reach > 5.0 {
            reach
        } else {
            SHADOW_FOCUS_DISTANCE
        }
    }

    /// The fog curve shifted by the camera's distance to its focus, and where it turns to fog
    /// alone (`None` without fog).
    fn fog(&self) -> Option<([f32; 5], f32, f32)> {
        let curve = self.light.fog_curve?;
        let shift = self
            .fog_shift
            .filter(|s| s.is_finite() && *s >= 0.0)
            .unwrap_or_else(|| self.focus_distance());
        Some((curve, shift, crate::lighting::fog_end(curve, shift)))
    }

    /// The water's mirror plane for this view, from the kept answer when it is the same view
    /// (perf-r47): the plane depends on where the camera is and where it looks (and the field it
    /// looks at), not on the clip planes, so the frame's pose question and its draw share one
    /// raycast. The hysteresis the plane finder keeps is advanced once per view either way: with
    /// the same rays and the same held plane it answers the same.
    fn mirror_level(&self, camera: &crate::camera::Camera, aspect: f32) -> Option<f32> {
        // The Simple reflection level (settings): no planar mirror, the environment's only.
        if crate::quality::mirror_off() {
            return None;
        }
        // `OPENFORCE_NO_MIRROR_CACHE=1` asks the field every time (the A/B switch, perf-r47).
        let keep = std::env::var_os("OPENFORCE_NO_MIRROR_CACHE").is_none();
        let bits = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
        let key = (
            bits(camera.eye),
            bits(camera.target),
            bits(camera.up),
            camera.fov_y_degrees.to_bits(),
            aspect.to_bits(),
        );
        if keep {
            let kept = self
                .mirror_level
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(kept) = kept.as_ref().filter(|k| k.key == key) {
                return kept.level;
            }
        }
        let (right, up, forward) = camera_basis(camera);
        let tan_v = (camera.fov_y_radians() * 0.5).tan();
        let tan_h = tan_v * aspect;
        let level = self.water.reflection_plane_in_view(
            camera.eye,
            camera.target,
            forward,
            right,
            up,
            tan_h,
            tan_v,
        );
        let mut kept = self
            .mirror_level
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *kept = keep.then_some(MirrorLevel { key, level });
        level
    }

    /// The rectangle (x, y, w, h in mirror-target pixels) of the mirror target the water's
    /// lookups can reach, all of it, or none of it at all (PERF-01-GPU-61, PERF-01-WATER-16).
    ///
    /// The water shader looks the mirror up at the screen position of
    /// `world + (reflect(-v, n) - reflect(-v, up)) * reach'` with `reach' <= reach`
    /// (`mirror_point`), whose length is at most `bound * reach'` whatever the ripple slope
    /// ([`crate::fluid::gpu::mirror_displacement_bound`] - the shader's own normal is bounded by
    /// the surface's slope terms, and the shader clamps itself to the same number). The water's
    /// boxes (the field's cells in tiles, the open sea's tiles; grown by the swell) are cut to
    /// the view frustum, which is where the visible water pixels are; the cut's screen
    /// footprint, grown by the lookup shift as an interval bound on the projection
    /// (`ndc' - ndc <= (dx + dw) / (w - dw)` for the clip-space change `dx`, `dw` of a world
    /// shift) and by the five-tap cross and the bilinear footprint (a few pixels), bounds every
    /// lookup. The camera inside a box, or water so near that the shift reaches the camera
    /// plane, keeps the whole target; **no water in the view's frustum gives `NoWater`**, which
    /// skips the pass instead of drawing it to one pixel.
    fn mirror_scissor(
        &self,
        view_projection: &Mat4,
        eye: Vec3,
        reach: f32,
        bound: f32,
        target: (u32, u32),
    ) -> MirrorScissor {
        let Some(boxes) = self.water.mirror_boxes() else {
            return MirrorScissor::Whole;
        };
        const SWELL: f32 = 3.0;
        const EPS: f32 = 0.1;
        let shift = bound.max(0.0) * reach.max(0.0) + 0.5;
        let planes = frustum_planes(view_projection);
        let (mut u0, mut v0, mut u1, mut v1) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        // The world shift's reach in clip space (the projection is affine in the point), per unit.
        let origin = view_projection.transform_point4(Vec3::new(0.0, 0.0, 0.0));
        let (mut ux, mut uy, mut uw) = (0.0_f32, 0.0_f32, 0.0_f32);
        for axis in [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ] {
            let c = view_projection.transform_point4(axis);
            ux += (c[0] - origin[0]).abs();
            uy += (c[1] - origin[1]).abs();
            uw += (c[3] - origin[3]).abs();
        }
        // The faces of a box as cycles of corner indices (bit 0 x, bit 1 y, bit 2 z).
        const FACES: [[usize; 4]; 6] = [
            [0, 2, 6, 4],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
            [0, 1, 3, 2],
            [4, 5, 7, 6],
        ];
        // Sutherland-Hodgman against one clip-space half space `dist >= 0`.
        fn clip(poly: &[[f32; 4]], dist: impl Fn(&[f32; 4]) -> f32) -> Vec<[f32; 4]> {
            let mut out = Vec::with_capacity(poly.len() + 2);
            for (a, b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
                let (da, db) = (dist(a), dist(b));
                if da >= 0.0 {
                    out.push(*a);
                }
                if (da >= 0.0) != (db >= 0.0) {
                    let t = da / (da - db);
                    out.push([
                        a[0] + (b[0] - a[0]) * t,
                        a[1] + (b[1] - a[1]) * t,
                        a[2] + (b[2] - a[2]) * t,
                        a[3] + (b[3] - a[3]) * t,
                    ]);
                }
            }
            out
        }
        for b in boxes {
            let (mut bu0, mut bv0, mut bu1, mut bv1) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            let mut w_box = f32::INFINITY;
            let lo = Vec3::new(b[0] - SWELL, b[1] - SWELL, b[2] - SWELL);
            let hi = Vec3::new(b[3] + SWELL, b[4] + SWELL, b[5] + SWELL);
            if eye.x >= lo.x - shift
                && eye.x <= hi.x + shift
                && eye.y >= lo.y - shift
                && eye.y <= hi.y + shift
                && eye.z >= lo.z - shift
                && eye.z <= hi.z + shift
            {
                return MirrorScissor::Whole;
            }
            let grown_lo = Vec3::new(lo.x - shift, lo.y - shift, lo.z - shift);
            let grown_hi = Vec3::new(hi.x + shift, hi.y + shift, hi.z + shift);
            if !box_inside(&planes, grown_lo, grown_hi) {
                continue;
            }
            // Water past the mirror's own reach shows the sky cube alone (`mirror_weight`'s far
            // term is 0 from MIRROR_REACH out), so the pass need not draw it at all.
            if box_distance(eye, grown_lo, grown_hi) > crate::fluid::MIRROR_REACH {
                continue;
            }
            // Water the terrain hides from the eye is not on screen (PERF-01-GPU-61).
            if mirror_occlusion_on() && self.water.box_hidden_from(eye, b) {
                continue;
            }
            let corners: Vec<[f32; 4]> = (0..8usize)
                .map(|k| {
                    view_projection.transform_point4(Vec3::new(
                        if k & 1 == 0 { lo.x } else { hi.x },
                        if k & 2 == 0 { lo.y } else { hi.y },
                        if k & 4 == 0 { lo.z } else { hi.z },
                    ))
                })
                .collect();
            for face in FACES {
                let mut poly: Vec<[f32; 4]> = face
                    .iter()
                    .filter_map(|&k| corners.get(k).copied())
                    .collect();
                poly = clip(&poly, |c| c[3] - EPS);
                for side in 0..4 {
                    if poly.is_empty() {
                        break;
                    }
                    poly = match side {
                        0 => clip(&poly, |c| c[3] + c[0]),
                        1 => clip(&poly, |c| c[3] - c[0]),
                        2 => clip(&poly, |c| c[3] + c[1]),
                        _ => clip(&poly, |c| c[3] - c[1]),
                    };
                }
                for c in &poly {
                    let (u, v) = (c[0] / c[3] * 0.5 + 0.5, 0.5 - c[1] / c[3] * 0.5);
                    bu0 = bu0.min(u);
                    bu1 = bu1.max(u);
                    bv0 = bv0.min(v);
                    bv1 = bv1.max(v);
                    w_box = w_box.min(c[3]);
                }
            }
            if !bu0.is_finite() {
                continue;
            }
            // The shader's reach eases off with the distance (`mirror_point`: x1 to x0.35 over
            // 40..700 units) and the distance is at least the depth, so the box's nearest depth
            // gives the largest shift any of its water can have.
            let eased = reach.max(0.0) * (1.0 - 0.65 * crate::math::smoothstep(40.0, 700.0, w_box));
            let shift_box = bound.max(0.0) * eased + 0.5;
            let room = w_box - uw * shift_box;
            if room <= EPS {
                return MirrorScissor::Whole;
            }
            let (mu, mv) = (
                (ux + uw) * shift_box / room * 0.5,
                (uy + uw) * shift_box / room * 0.5,
            );
            u0 = u0.min(bu0 - mu);
            u1 = u1.max(bu1 + mu);
            v0 = v0.min(bv0 - mv);
            v1 = v1.max(bv1 + mv);
        }
        if !(u0.is_finite() && u1.is_finite() && v0.is_finite() && v1.is_finite()) {
            // No water in the view's frustum: nothing reads the mirror, so the pass is skipped.
            return MirrorScissor::NoWater;
        }
        // The shader's own mapping of a frame uv into the target, and its clamp.
        let g = crate::fluid::gpu::mirror_guard();
        let map = |t: f32| ((t - 0.5) / g + 0.5).clamp(0.001, 0.999);
        let (tw, th) = (target.0 as f32, target.1 as f32);
        let margin = 8.0;
        let x0 = (map(u0) * tw - margin).floor().max(0.0);
        let x1 = (map(u1) * tw + margin).ceil().min(tw);
        let y0 = (map(v0) * th - margin).floor().max(0.0);
        let y1 = (map(v1) * th + margin).ceil().min(th);
        if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
            // Water narrower than a target pixel: the one pixel it can read is still drawn.
            return MirrorScissor::Rect(0, 0, 1, 1);
        }
        if x1 - x0 >= tw && y1 - y0 >= th {
            return MirrorScissor::Whole;
        }
        MirrorScissor::Rect(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
    }

    /// The water's mirror camera for `camera` (ours, RENDER-01-23): the water plane's level when
    /// one is in view and the reflection is on, the mirrored view-projection (clipped at the
    /// plane, `oblique_near_row`) and the mirrored eye.
    fn mirror_view(
        &self,
        camera: &crate::camera::Camera,
        aspect: f32,
    ) -> (Option<f32>, Option<Mat4>, Option<Vec3>) {
        let (right, up, forward) = camera_basis(camera);
        let tan_v = (camera.fov_y_radians() * 0.5).tan();
        let tan_h = tan_v * aspect;
        let level = if self.reflection_enabled {
            self.mirror_level(camera, aspect)
        } else {
            None
        };
        let view_projection = level.map(|h| {
            let chain = camera.projection(aspect) * camera.view() * Mat4::reflect_y(h);
            // The depth row is fitted to the drawn frustum: the guard band below zooms the
            // picture out, so the frustum the rasterizer clips with is the camera's own grown
            // by `MIRROR_GUARD` — the steepest ray the fit must hold is that frustum's top
            // edge, not the camera's (round 48: the unguarded fit cut every reflection taller
            // than the cap with a straight line).
            let guard = crate::fluid::gpu::mirror_guard();
            let clipped = chain.oblique_near_row(
                camera.eye,
                forward,
                right,
                up,
                tan_h * guard,
                tan_v * guard,
                h,
            );
            // The guard band: the mirror sees `MIRROR_GUARD` times the frame's field across and
            // up (clip x, y shrunk after the depth row is set), so a distorted lookup near the
            // frame's edge still has a picture to read.
            let g = guard.recip();
            Mat4([
                [g, 0.0, 0.0, 0.0],
                [0.0, g, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]) * clipped
        });
        let eye = level.map(|h| Vec3::new(camera.eye.x, 2.0 * h - camera.eye.y, camera.eye.z));
        (level, view_projection, eye)
    }

    /// Which scene nodes the next [`GpuRenderer::render_to`] of a `width x height` target may
    /// draw, with the camera, the node transforms and the silhouettes already set (ours,
    /// perf2-r39): the nodes in the view's frustum, in the sun box's (the shadow passes), in
    /// the water mirror's, and the shine-through silhouettes. It is a superset of what the
    /// draw's own culling keeps (the fog's reach, the opaque and shadow tests are left out), so
    /// an app that poses only these figures draws exactly what posing every figure draws.
    ///
    /// Only the figures are tested (perf-r47): the answer's only reader poses figures, and the
    /// map's static nodes were three quarters of the walk's cost for answers nobody read (a
    /// Greyfell frame asks about 9 289 nodes for ~225 figures).
    pub fn drawn_figure_nodes(&self, scene: &Scene, width: u32, height: u32) -> Vec<bool> {
        let aspect = if height > 0 {
            width as f32 / height as f32
        } else {
            1.0
        };
        // The draw's own far plane is the fog's reach, never beyond the camera's (or its
        // near plane's four times): the camera's own far, or that floor, contains it.
        let mut camera = self.camera;
        camera.far = camera.far.max(camera.near * 4.0);
        let planes = frustum_planes(&camera.view_projection(aspect));
        let light_planes = frustum_planes(&self.sun_box());
        let (_, mirror_vp, _) = self.mirror_view(&camera, aspect);
        let mirror_planes = mirror_vp.map(|vp| frustum_planes(&vp));
        let mut drawn = vec![false; scene.nodes.len()];
        // `OPENFORCE_DRAWN_ALL=1` asks about every node (the pre-perf-r47 walk: the A/B switch).
        let every_node = std::env::var_os("OPENFORCE_DRAWN_ALL").is_some();
        for (i, node) in scene.nodes.iter().enumerate() {
            if !every_node && node.kind != NodeKind::Figure {
                continue;
            }
            if !scene.is_visible(i) || self.draws_as_terrain(node.mesh) {
                continue;
            }
            let Some((centre, radius)) = self.mesh_bounds.get(node.mesh).copied().flatten() else {
                continue;
            };
            let transform = self
                .node_transforms
                .get(i)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            if max_axis_scale(&transform) <= 0.0 {
                continue;
            }
            let world = transform.transform_point(centre);
            let r = radius * max_axis_scale(&transform);
            let seen = sphere_inside(&planes, world, r)
                || sphere_inside(&light_planes, world, r)
                || mirror_planes
                    .as_ref()
                    .is_some_and(|m| sphere_inside(m, world, r));
            if let (true, Some(slot)) = (seen, drawn.get_mut(i)) {
                *slot = true;
            }
        }
        for &(i, _) in &self.silhouette_nodes {
            if let Some(slot) = drawn.get_mut(i) {
                *slot = true;
            }
        }
        drawn
    }

    /// The sun box of this frame: the camera's focus, snapped to [`SHADOW_SNAP`], lit by the
    /// sun of the settings' shadow level ([`sun_box_matrix`]).
    ///
    /// At the High level (RENDER-01-100, ours) the box follows the sun in every frame and keeps
    /// its anchor, so an edge glides instead of standing for two or three frames and stepping.
    fn sun_box(&self) -> Mat4 {
        let level = crate::quality::shadows();
        let glides = shadow_glides(level);
        let toward = if glides {
            self.frame_live_sun()
        } else {
            self.frame_shadow_sun()
        };
        let sun = shadow_sun(toward, level);
        let cast = shadow_light_direction(sun);
        for (slot, v) in LAST_SHADOW_ELEVATIONS.iter().zip([sun, cast]) {
            slot.store(
                v.y.clamp(-1.0, 1.0).asin().to_degrees().to_bits(),
                Ordering::Relaxed,
            );
        }
        let ahead = self.camera.target - self.camera.eye;
        let centre = self.camera.eye + ahead.normalize_or(Vec3::Y).scale(self.shadow_distance());
        let radius = self.sun_box_radius();
        if !glides {
            return sun_box_matrix(toward, level, centre, radius);
        }
        let mut held = self
            .box_anchor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (matrix, anchor) =
            sun_view_projection_held(cast, centre, radius, SHADOW_SNAP, *held, ANCHOR_REACH);
        *held = Some(anchor);
        matrix
    }

    /// Put the drawn frame's shadow light and box on the record (`crate::shadow_motion`).
    fn record_sun_box(&self, matrix: &Mat4) {
        let level = crate::quality::shadows();
        let toward = if shadow_glides(level) {
            self.frame_live_sun()
        } else {
            self.frame_shadow_sun()
        };
        let cast = shadow_light_direction(shadow_sun(toward, level));
        let ahead = self.camera.target - self.camera.eye;
        let centre = self.camera.eye + ahead.normalize_or(Vec3::Y).scale(self.shadow_distance());
        crate::shadow_motion::record(cast, matrix, centre, self.sun_box_radius());
    }

    /// The sun box's half width ([`sun_box_half_width`]).
    fn sun_box_radius(&self) -> f32 {
        sun_box_half_width(self.shadow_distance())
    }

    /// What our sun box is built around: the standard camera's zoom distance when the app gives
    /// it, else the camera's target distance.
    fn shadow_distance(&self) -> f32 {
        // `OPENFORCE_SHADOW_ZOOM=0` keeps the fallback box (the before/after capture pair).
        static ZOOM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let zoom = *ZOOM
            .get_or_init(|| std::env::var("OPENFORCE_SHADOW_ZOOM").ok().as_deref() != Some("0"));
        self.shadow_focus
            .filter(|d| zoom && d.is_finite() && *d > 0.0)
            .unwrap_or_else(|| self.focus_distance())
    }

    /// The ground shadow's soft receiver (RENDER-02-11, H2): one texel of the original's shadow
    /// map in our map's uv. The engine's 16 taps are offsets in those texels
    /// (`shaders::GROUND_TAPS_ALL`).
    fn ground_shadow_texel_uv(&self) -> f32 {
        // The original's box is its camera mode's own, not ours: the game camera is built from a
        // direction, so `focus_distance` is its fallback there and the app says which box.
        let half = self
            .original_shadow_half
            .filter(|h| h.is_finite() && *h > 0.0)
            .unwrap_or_else(|| standard_shadow_half(self.focus_distance()));
        let texel = original_shadow_texel_world(half);
        LAST_ORIGINAL_TEXEL.store(texel.to_bits(), Ordering::Relaxed);
        texel / (2.0 * self.sun_box_radius())
    }

    /// How bright the unlit water is against its calibration hour (ours): the objects' light
    /// with the sun's height, over the same at [`WATER_CALIBRATION_HOUR`], clamped. The lake
    /// colour was matched to the Greyfell start; it dims at dusk and at night.
    fn water_light(&self) -> f32 {
        if !self.world_light {
            return 1.0;
        }
        let strength = |l: &SceneLight| {
            let up = l.sun_dir[1].max(0.0);
            (0..3)
                .map(|i| {
                    l.ambient.get(i).copied().unwrap_or(0.0)
                        + l.directed.get(i).copied().unwrap_or(0.0) * up
                })
                .sum::<f32>()
                / 3.0
        };
        let (reference, _) = SceneLight::at_day_fraction(WATER_CALIBRATION_HOUR / 24.0);
        (strength(&self.light) / strength(&reference).max(1e-3)).clamp(0.2, 1.0)
    }

    /// The objects' tone exponent and light gain for this frame's light.
    fn object_tone(&self) -> (f32, f32) {
        if !self.world_light {
            return (1.0, 1.0);
        }
        if self.light.modern {
            (sf_config::f32(sf_config::light::EXPONENT), 1.0)
        } else if crate::classic::classic().light {
            // The original's object pass doubles texture x saturated vertex light
            // (`MODULATE2X`, 0x009461C0; RENDER-08-C10).
            (2.2, crate::lighting::ORIGINAL_OBJECT_STAGE)
        } else {
            (2.2, crate::lighting::OBJECT_GAIN)
        }
    }

    /// The light solid effect meshes (gate leaves, walls, the monuments' braziers) take this
    /// frame: the objects' own (RENDER-02-11). The effect batch is lit with it when this frame
    /// uploads it (RENDER-01-R45-det45-1); `None` without a world light.
    fn solid_light(&self) -> Option<crate::effects::draw::SolidLight> {
        let l = &self.light;
        let (exponent, gain) = self.object_tone();
        self.world_light.then(|| crate::effects::draw::SolidLight {
            ambient: l.ambient,
            directed: l.directed,
            sun_dir: Vec3::from_array(l.sun_dir).normalize_or(Vec3::Y).to_array(),
            cap: l.exposure()[1],
            gain,
            exponent,
        })
    }

    /// The frame's uniform.
    fn frame_uniform(
        &self,
        view_proj: &Mat4,
        light_vp: &Mat4,
        casts_shadows: bool,
        aspect: f32,
        width: u32,
        height: u32,
    ) -> FrameUniform {
        let l = &self.light;
        // One clock for everything this frame moves: the eye's own time and the gushes' ages.
        let eye_w = self.seconds() % 3600.0;
        let sun = Vec3::from_array(l.sun_dir).normalize_or(Vec3::Y);
        let look = crate::classic::classic();
        let (exponent, doubling) = self.object_tone();
        let (side, repeat, lit, reps, d_from) =
            self.terrain
                .as_ref()
                .map_or((1.0, 1.0, 0.0, 1.0, 1.0e6), |t| {
                    (
                        t.side,
                        t.repeat,
                        f32::from(u8::from(t.lit)),
                        t.base_repeats,
                        t.d_from,
                    )
                });
        // `fog_b.y` is the ground overlay's fade scale (graphics tweaks, r70), fog or not; `z` the
        // cut-outs' smooth magnified outline (RENDER-05-4); `w` the ground's detail-normal
        // strength (`0` off, RENDER-01-83 - the shader's switch).
        let outline = crate::cutout::frame_word();
        let fade_scale = crate::quality::detail_fade_scale();
        let (fog_on, fog_a, fog_b) = match self.fog() {
            Some(([a, b, c, d, e], shift, _)) => (
                1.0 + crate::lighting::weather_closing(l.oceanfog),
                // The lighting lab's fog density: the curve's distances shrink by it.
                {
                    let k = crate::devtweak::lab(crate::devtweak::Lab::FogDensity).max(0.01);
                    [(a + shift) / k, (b + shift) / k, c, (d + shift) / k]
                },
                [
                    e,
                    fade_scale,
                    outline,
                    crate::devtweak::ground_normal_strength(),
                ],
            ),
            None => (
                0.0,
                [0.0; 4],
                [
                    0.0,
                    fade_scale,
                    outline,
                    crate::devtweak::ground_normal_strength(),
                ],
            ),
        };
        let (right, up, forward) = camera_basis(&self.camera);
        let tan_v = (self.camera.fov_y_radians() * 0.5).tan();
        let tan_h = tan_v * aspect;
        let rgb = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        // The sky cube and the cloud layer exist for a world with a clock.
        let sky_on = self.world_light && l.angle.is_some();
        // The environment director's frame (RENDER-03-18): the weather mix with the dev
        // menu's densities, the resolved wind, the drift, the cloud layers, the wet ground;
        // without a world light the clear tables' default is the frame. With the "weather
        // effects" row off the precipitation and the surfaces' answer are withheld and the sky
        // stays.
        let env = *self.weather.frame();
        let weather_mix = if sky_on {
            env.mix
        } else {
            crate::weather::Profile::of(crate::weather::WeatherKind::Clear).mix()
        };
        let mix = if self.precipitation {
            weather_mix
        } else {
            weather_mix.drought()
        };
        let wetness = if sky_on && self.precipitation {
            env.wetness
        } else {
            0.0
        };
        // The deck's drift is the director's accumulated phase (RENDER-03-15/18): the offset is
        // the resolved wind's integral, never speed x clock — a kind change cannot jump the
        // clouds; `zw` carry the kinds' cloud layers (RENDER-03-20).
        let drift = if sky_on {
            [env.drift[0], env.drift[1], env.layers[0], env.layers[1]]
        } else {
            [0.0; 4]
        };
        // The deck's shade on the ground goes with the deck: the original sky casts none
        // (RENDER-02-LIGHTING, "no cloud shadow reaches the original's ground"; RENDER-03-22).
        let cloud_shadow = if modern_deck(sky_on, look) {
            [
                1.0 / crate::environment::CLOUD_FEATURE,
                crate::environment::CLOUD_PLANE_HEIGHT,
                crate::environment::CLOUD_SHADOW_STRENGTH * env.cloud_shadow,
                1.0,
            ]
        } else {
            [0.0; 4]
        };
        let deck = mix.deck;
        let cloud_deck = if sky_on {
            [deck.coverage_fraction(), deck.size, deck.threshold(), 1.0]
        } else {
            [0.0; 4]
        };
        let mut light_pos = [[0.0f32; 4]; 64];
        let mut light_colour = [[0.0f32; 4]; 64];
        if let Some(effects) = &self.effects {
            // The night emission (RENDER-02, round 33): the shipped lamps and fires carry the
            // night view, so their light burns `NIGHT_EMISSION`-fold while the moon holds — the
            // day's sun washes over them unchanged, and the Classic path stays calibrated.
            let emission = if l.night && l.modern {
                crate::lighting::night_emission()
            } else {
                1.0
            };
            for (slot, light) in effects.lights().iter().take(light_pos.len()).enumerate() {
                if let (Some(pos), Some(colour)) =
                    (light_pos.get_mut(slot), light_colour.get_mut(slot))
                {
                    *pos = [light.pos[0], light.pos[1], light.pos[2], light.range];
                    // Every draw of the slot's light adds its colour (EFFECT-01-05).
                    let sum = emission * light.draws as f32 * light.boost;
                    *colour = [
                        light.colour[0] * sum,
                        light.colour[1] * sum,
                        light.colour[2] * sum,
                        light.colour[3],
                    ];
                }
            }
        }
        let bounce = if sky_on { l.bounce_light() } else { [0.0; 4] };
        let mut shafts = [0.0f32; 4];
        if sky_on && crate::shafts::shafts_enabled() {
            // The glare belongs to the sun's visible place (RENDER-02-12): the pass runs only
            // for a sun on the screen (RENDER-01-24, `shafts::screen_point`) within the engine's
            // 60 degrees of the view axis (0x007AD030); `shafts::glare_uniform` places the halo
            // and the flares.
            let sun = Vec3::from_array(l.sun_dir).normalize_or(Vec3::Y);
            if let Some(uv) = crate::shafts::screen_point(view_proj, self.camera.eye, sun) {
                let forward = camera_basis(&self.camera).2;
                if forward.dot(sun) >= crate::shafts::GLARE_FACING {
                    shafts = [uv[0], uv[1], crate::shafts::HALO_STRENGTH, 1.0];
                }
            }
        }
        // The one wind, resolved as a row (RENDER-04 section 1): the director's wind where the
        // sky is on (the map's drift and its short gusts included), the shipped cloud layer with
        // the scenario's override where it is off. The cloth takes the same row and the same
        // carried distance the crowns read their gust field at, so a cape moves with the gust a
        // tree shows - same direction, same moment (RENDER-10-B step 2).
        let (wind_row, wind_gustiness) = if sky_on {
            let w = env.wind;
            (
                [w.direction[0], w.direction[1], w.sway_strength(), w.speed],
                env.gustiness,
            )
        } else {
            crate::wind::frame_wind(crate::environment::wind())
        };
        let carried = cloud_deck[1].max(1.0) * if sky_on && env.modern { 1.0 } else { 0.0 };
        crate::cloth::set_frame_wind(
            wind_row,
            wind_gustiness,
            [drift[0] * carried, drift[1] * carried],
        );
        FrameUniform {
            view_proj: view_proj.to_arrays(),
            light_vp: light_vp.to_arrays(),
            sun_dir: [sun.x, sun.y, sun.z, f32::from(u8::from(casts_shadows))],
            ambient: [l.ambient[0], l.ambient[1], l.ambient[2], exponent],
            directed: [l.directed[0], l.directed[1], l.directed[2], doubling],
            map_sun: [l.map_sun[0], l.map_sun[1], l.map_sun[2], l.ratio],
            map_sky: [l.map_sky[0], l.map_sky[1], l.map_sky[2], l.brightness],
            terrain: [side, repeat, lit, 1.0 / self.shadow.side.max(1) as f32],
            terrain2: [
                reps,
                crate::terrain_blend::BASE_SHARE,
                // The cast shadow's depth: the Modern light takes a deeper bite (RENDER-02-09)
                // so a ground shadow is a defined shape; Classic keeps the calibrated value.
                // The dev menu's "Shadow strength" scales it (1.0 keeps the light's own).
                ((if l.modern {
                    sf_config::f32(sf_config::light::SHADOW_STRENGTH)
                } else {
                    SHADOW_STRENGTH
                }) * crate::devtweak::shadow_scale())
                .min(1.0),
                self.water_light(),
            ],
            ground: {
                let o = crate::terrain::ground_options();
                // The scene's slope band (round 28, lane slopeband30): SF1's default is
                // `SLOPE_LO`/`SLOPE_HI`, so SF1's uniform is unchanged; SF2 may set its own
                // (`terrain::set_ground_band`).
                let band = crate::terrain::ground_band();
                [
                    f32::from(u8::from(o.triplanar)),
                    band.lo(),
                    band.hi(),
                    // The first `...D`-variant layer (round 47): layers at or past it draw the
                    // second stage's picture alone (no d_from terrain: every layer blends).
                    d_from,
                ]
            },
            eye: [
                self.camera.eye.x,
                self.camera.eye.y,
                self.camera.eye.z,
                eye_w,
            ],
            fog_colour: rgb(l.fog_colour, fog_on),
            fog_a,
            fog_b,
            sky_sun: rgb(l.sky_sun, l.sky_fog[0]),
            sky_moon: rgb(l.sky_moon, l.sky_fog[1]),
            sun_colour: l.sun_colour,
            sky_misc: [l.star, f32::from(u8::from(l.night)), tan_h, tan_v],
            // The terrain's overlay (RENDER-02-11, C2/C3): the detail mix by the camera's
            // distance in `cam_right.w`, the ground's gradient scale (the Modern mip bias) in
            // `cam_up.w`, the focus distance in `cam_forward.w` (the overlay fades from there).
            cam_right: rgb(right.to_array(), detail_mix(self.focus_distance())),
            cam_up: rgb(
                up.to_array(),
                // The ground's mip bias (round 46's choice): `sharp` keeps the Modern light's
                // -0.8; `engine` (the default since GND-2) draws the stock engine's 0. The
                // Original light keeps 1 either way, as the stock engine does.
                // The settings' extra sharpness (graphics tweaks, r70) multiplies it; 1 at the
                // default level.
                crate::quality::ground_sharpness_scale()
                    * if l.modern && crate::terrain::ground_options().sharp_bias {
                        MODERN_GROUND_GRADIENT_SCALE
                    } else {
                        1.0
                    },
            ),
            cam_forward: rgb(forward.to_array(), self.focus_distance()),
            cloud_sun: rgb(l.cloud_sun, f32::from(u8::from(sky_on))),
            cloud_moon: rgb(l.cloud_moon, f32::from(u8::from(sky_on))),
            drift,
            cloud_shadow,
            cloud_deck,
            wind: {
                // The director resolved the wind (RENDER-03-18: the override over the front-
                // raised blend, smoothed); the shipped cloud layer where the sky is off, with the
                // scenario's override (RENDER-04) over it.
                wind_row
            },
            wind_gust: {
                // RENDER-04: the gustiness beside the wind row (the shader's field mixes it in);
                // `z` the ground's wetness (RENDER-03-18).
                let gustiness = wind_gustiness;
                // `y` the coupling's foliage switch (round 39 I7): 1 Modern, the director's
                // frame only; 0 where the sky is off and for the Original rules.
                let modern = if sky_on && env.modern { 1.0 } else { 0.0 };
                // `w` the surface maps' switch (RENDER-09-02): 1 when the terrain and the
                // objects read the wetness and snow maps, 0 with the setting off, the
                // original's rules or no sky.
                let maps = sky_on && env.modern && self.precipitation && self.wet_maps.present();
                [gustiness, modern, wetness, if maps { 1.0 } else { 0.0 }]
            },
            gushes: {
                // RENDER-04: at most four gushes alive at the frame's own clock, each row
                // (origin x, origin z, radius, the push's weight: strength x envelope). A zero
                // radius marks the slot unused.
                let mut rows = [[0.0f32; 4]; 4];
                for (slot, g) in crate::wind::gushes_active(eye_w)
                    .iter()
                    .enumerate()
                    .take(rows.len())
                {
                    let weight = g.strength * g.envelope(eye_w);
                    if weight > 0.0 {
                        if let Some(row) = rows.get_mut(slot) {
                            *row = [g.origin[0], g.origin[1], g.radius, weight];
                        }
                    }
                }
                crate::wind::note_frame_gushes(&rows);
                rows
            },
            light_pos,
            light_colour,
            bounce,
            exposure: l.exposure(),
            shafts,
            // z, w: the ground shadow's factor and one texel of the original's map in our map's
            // uv (RENDER-02-11).
            reflection: [
                0.0,
                0.0,
                (GROUND_SHADOW_STRENGTH
                    * if !l.night {
                        1.0
                    } else if extreme_shadows() {
                        // The moon casts at full strength (ours, RENDER-01-R34-xlight34-5).
                        crate::xlight::MOON_SHADOW_FACTOR
                    } else {
                        NIGHT_SHADOW_FACTOR
                    }
                    * crate::devtweak::shadow_scale())
                .min(1.0),
                self.ground_shadow_texel_uv(),
            ],
            weather: [mix.rain, mix.snow, mix.water_dark, mix.ground_cover],
            classic: [
                f32::from(u8::from(look.water)),
                f32::from(u8::from(look.sky && sky_on)),
                f32::from(u8::from(look.light && self.world_light)),
                l.angle.unwrap_or(90.0).to_radians(),
            ],
            // z: the Modern point-light falloff (a spell's or a fire's light, `effect_light_on`):
            // on with the Modern light's bounce unless the settings' Moderate lighting level asks
            // for the sun alone (`quality::modern_point_lights`).
            sky_layer: {
                let mut layer = if sky_on {
                    [env.layer_offset[0], env.layer_offset[1], 0.0, 0.0]
                } else {
                    [0.0; 4]
                };
                layer[2] = f32::from(u8::from(
                    bounce[3] > 0.0 && crate::quality::modern_point_lights(),
                ));
                // The correction of the Modern ground (RENDER-01-76): the
                // Modern light's alone.
                if l.modern && self.world_light {
                    layer[3] = crate::lighting::ground_tone().frame_word(l.angle.unwrap_or(90.0));
                }
                publish_ground_light(l, look.light && self.world_light, layer[3]);
                layer
            },
            // The round-28 weather looks: the leaves' backlight (V-04) and the still objects'
            // detailed snow (V-05), each off unless the settings' row asks for it; `z` the
            // ground's detail-normal cap (`1 ± z`, `0` off, RENDER-01-83).
            look: [
                f32::from(u8::from(crate::quality::foliage_backlight())),
                f32::from(u8::from(crate::quality::object_snow_detail())),
                crate::devtweak::ground_normal_cap(),
                f32::from(u8::from(shadow_glides(crate::quality::shadows()))),
            ],
            // The post chain (lane visao31): the AO's switch, the frame's reciprocal size and its
            // strength. All zero with the setting off, so the objects' shader skips the lookup.
            post: if crate::quality::ao() {
                [
                    1.0,
                    1.0 / width.max(1) as f32,
                    1.0 / height.max(1) as f32,
                    crate::ao::STRENGTH,
                ]
            } else {
                [0.0; 4]
            },
        }
    }

    /// The near cascade's side: half the sun box's (the near box is a third as wide, so its
    /// texels are still finer).
    fn near_shadow_side(&self) -> u32 {
        (self.shadow.side / 2).max(1)
    }

    /// Whether this frame draws Lighting Extreme: the level, the world light, the Modern light.
    fn extreme_on(&self, frame: &FrameUniform) -> bool {
        crate::quality::extreme_lights() && self.world_light && frame.sky_layer[2] > 0.5
    }

    /// The drawn ground's height at a renderer-space `(x, z)`, when the scene has a terrain.
    fn ground_height(&self, x: f32, z: f32) -> Option<f32> {
        let t = self.terrain.as_ref()?;
        let side = t.side as usize;
        if side < 2 || t.heights.len() < side * side {
            return None;
        }
        let heights = &t.heights;
        let corner = |cx: u16, cy: u16| {
            heights
                .get(usize::from(cy) * side + usize::from(cx))
                .map_or(0.0, |&h| crate::terrain::vertex_drawn_height(h))
        };
        Some(crate::objects::plane_height_at(
            u16::try_from(side).unwrap_or(u16::MAX),
            &corner,
            x,
            z,
        ))
    }

    /// What Lighting Extreme needs of this frame (ours, `crate::xlight`,
    /// RENDER-01-R34-xlight34-1..5): the world light grid brought up to date, the moving lights,
    /// the casting fires' slots, the near cascade's box, and their uploads. `None` at every
    /// other level.
    fn extreme_frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &FrameUniform,
        light_vp: &Mat4,
        casts_shadows: bool,
        size: (u32, u32),
    ) -> Option<ExtremeFrame> {
        use crate::xlight;
        // The Modern light and its point lights; the frame's own word says so.
        if !self.extreme_on(frame) {
            xlight::record(xlight::Stats::default());
            return None;
        }
        // The shadow parts keep to the Shadows level: only High takes them.
        let shadows = extreme_shadows();
        let sun_on = shadows && casts_shadows;
        let pipes = self
            .pipes
            .extreme
            .get_or_init(|| build_extreme(device, &self.pipes));
        let res = {
            let mut held = self
                .xlight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(held.get_or_insert_with(|| {
                let sampler = device.create_sampler(&shadow_sampler_descriptor());
                let base = [
                    wgpu::BindingResource::TextureView(&self.shadow.frame_view),
                    wgpu::BindingResource::Sampler(&sampler),
                    wgpu::BindingResource::TextureView(&self.sky.cube_view),
                    wgpu::BindingResource::Sampler(&self.sky.cube_sampler),
                    wgpu::BindingResource::TextureView(&self.wet_maps.view),
                    wgpu::BindingResource::Sampler(&self.wet_maps.sampler),
                    self.face_buffer.as_entire_binding(),
                ];
                let base: Vec<wgpu::BindGroupEntry<'_>> = base
                    .into_iter()
                    .enumerate()
                    .map(|(binding, resource)| wgpu::BindGroupEntry {
                        binding: binding as u32,
                        resource,
                    })
                    .collect();
                let extent = self.terrain.as_ref().map_or(1024.0, |t| t.side) * CELL_UNITS;
                Arc::new(xlight::Resources::new(
                    device,
                    queue,
                    &pipes.shadow_bgl,
                    &self.pipes.frame_bgl,
                    std::mem::size_of::<FrameUniform>() as u64,
                    self.near_shadow_side(),
                    self.shadow.side,
                    extent,
                    &base,
                ))
            }))
        };
        // The near cascade: the shadow light's own direction round the camera's focus. Its
        // sun is the frame's continuous one (lane shadowflicker82): this map is redrawn
        // every frame, so the held sun's steps only moved its texel grid in jumps of a
        // fraction of a texel about 21 times a second - the crawl on a still camera's
        // large shadows. The wide box keeps the held sun (its kept map is the saving).
        let level = crate::quality::shadows();
        let cast = shadow_light_direction(shadow_sun(self.frame_live_sun(), level));
        let ahead = self.camera.target - self.camera.eye;
        let focus = self.camera.eye + ahead.normalize_or(Vec3::Y).scale(self.shadow_distance());
        let near_half = xlight::near_half_width(self.shadow_distance());
        // The snap in whole texels of the near map (a multiple of the far map's, which the
        // matrix counts in), so a moving camera never shifts its edges by half a texel.
        let texel = 2.0 * near_half / self.near_shadow_side() as f32;
        let snap = (xlight::NEAR_SNAP / texel).floor().max(1.0) * texel * 1.000_1;
        // The near box's anchor is held from frame to frame (lane xlight62): a fresh one at each
        // cell border moved its texel grid, and every near shadow edge jumped once as the camera
        // crossed it.
        let near_vp = {
            let mut held = res
                .near_anchor
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (matrix, anchor) =
                sun_view_projection_held(cast, focus, near_half, snap, *held, ANCHOR_REACH);
            *held = Some(anchor);
            matrix
        };
        // Extreme's own wide cascade (lane shadowflicker82 follow-up): at play distance most
        // of the screen lies beyond the near box, in the wide one - and the wide box took
        // the held sun with a fresh anchor each frame, so every far shadow edge jumped
        // together about 21 times a second and the temporal accumulation smeared each jump
        // over the next frames: the gradual ripple over the whole screen. This box takes
        // the same continuous sun as the near one, with its anchor held to the same short
        // reach and re-based only in whole steps (High's box does the same, RENDER-01-100).
        let far_radius = self.sun_box_radius();
        let far_vp = {
            let mut held = res
                .far_anchor
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (matrix, anchor) =
                sun_view_projection_held(cast, focus, far_radius, SHADOW_SNAP, *held, ANCHOR_REACH);
            *held = Some(anchor);
            matrix
        };
        // The lights, coloured as the frame uniform colours its 64.
        let emission = if self.light.night && self.light.modern {
            crate::lighting::night_emission()
        } else {
            1.0
        };
        // The lighting lab's fire and lantern luminance, the fires' height and the reach
        // (`devtweak::Lab`; all neutral by default).
        use crate::devtweak::{lab, Lab};
        let reach = frame.exposure[2] * lab(Lab::LightReach);
        // The global illumination's lit-ground bounce needs the ground under each light
        // (RENDER-01-R38-xgi38-2); the lanterns cast too when the registry says so
        // (RENDER-01-R38-xgi38-6).
        let gi = crate::xtune::on(crate::xtune::K::Gi);
        let lanterns_cast = crate::xtune::on(crate::xtune::K::LanternShadows);
        let colour = |c: &crate::effects::draw::ClassedLight, standing: bool| {
            let l = &c.light;
            let (factor, rise) = if c.fire {
                (lab(Lab::FireLight), lab(Lab::FireHeight))
            } else {
                (lab(Lab::LanternLight), 0.0)
            };
            let sum = emission * l.draws as f32 * l.boost * factor;
            let [r, g, b, a] = l.colour;
            let ground = gi
                .then(|| self.ground_height(l.pos[0], l.pos[2]))
                .flatten()
                .filter(|h| *h <= l.pos[1] + 0.25);
            let light = xlight::GpuLight {
                pos: [l.pos[0], l.pos[1] + rise, l.pos[2], l.range],
                colour: [r * sum, g * sum, b * sum, a],
                shadow: [
                    -1.0,
                    0.0,
                    ground.unwrap_or(0.0),
                    f32::from(u8::from(ground.is_some())),
                ],
            };
            (light, c.fire || (standing && lanterns_cast))
        };
        let lists = self
            .effects
            .as_ref()
            .and_then(|e| e.extreme_lights())
            .unwrap_or_default();
        let fixed: Vec<_> = lists.fixed.iter().map(|c| colour(c, true)).collect();
        let moving: Vec<_> = lists.moving.iter().map(|c| colour(c, false)).collect();
        let taken = res.lights(queue, &fixed, &moving, reach, focus, shadows);
        res.write_xframe(
            queue,
            &xlight::XFrame {
                near_from_far: (near_vp * xlight::affine_inverse(light_vp)).to_arrays(),
                far_from_far: (far_vp * xlight::affine_inverse(light_vp)).to_arrays(),
                flags: [
                    1.0,
                    f32::from(u8::from(sun_on)),
                    near_half,
                    self.sun_box_radius(),
                ],
                grid: [
                    1.0 / xlight::CELL,
                    taken.dim as f32,
                    taken.moving as f32,
                    0.0,
                ],
                point: [
                    xlight::POINT_NEAR,
                    xlight::FACE_TAN,
                    xlight::point_shadow_count() as f32,
                    res.face_side() as f32,
                ],
                screen: [
                    1.0 / size.0.max(1) as f32,
                    1.0 / size.1.max(1) as f32,
                    lab(Lab::ShadowSoft),
                    // The wide cascade's word (lane shadowflicker82 follow-up): its map drew.
                    f32::from(u8::from(sun_on)),
                ],
                hdr: {
                    use crate::xtune::{get, on, K};
                    [
                        f32::from(u8::from(on(K::Hdr))),
                        get(K::LightGain),
                        get(K::GroundCap),
                        if on(K::Hdr) { get(K::Specular) } else { 0.0 },
                    ]
                },
                gi: [
                    f32::from(u8::from(gi)),
                    crate::xtune::get(crate::xtune::K::GroundBounce),
                    crate::xtune::night(),
                    f32::from(u8::from(
                        crate::xtune::on(crate::xtune::K::Contact) && sun_on,
                    )),
                ],
                win: [
                    crate::xtune::get(crate::xtune::K::WindowGlow) * crate::xtune::night(),
                    crate::xtune::get(crate::xtune::K::WindowShare),
                    crate::xtune::get(crate::xtune::K::WallGain),
                    crate::xtune::get(crate::xtune::K::LightWarmth),
                ],
            },
        );
        let mut caster = *frame;
        if sun_on {
            caster.light_vp = near_vp.to_arrays();
            res.write_frame(queue, 0, bytemuck::bytes_of(&caster));
            caster.light_vp = far_vp.to_arrays();
            let far_index = res.far_frame_index();
            res.write_frame(queue, far_index, bytemuck::bytes_of(&caster));
        }
        for (slot, light) in taken.slots.iter().enumerate() {
            let Some(light) = light else {
                continue;
            };
            for face in 0..6 {
                caster.light_vp = xlight::face_matrix(light.pos, face, light.far).to_arrays();
                res.write_frame(queue, 1 + slot * 6 + face, bytemuck::bytes_of(&caster));
            }
        }
        let stats = xlight::Stats {
            lights_on: true,
            sun_on,
            fixed: taken.fixed,
            moving: taken.moving,
            shadowed: taken.slots.iter().flatten().count() as u32,
            cells_rebuilt: taken.cells_rebuilt,
            cells_total: taken.cells_total,
            update_us: taken.update_us,
            longest_us: taken.longest_us,
            near_draws: 0,
            point_draws: 0,
            far_draws: 0,
        };
        // The night air's glow round every lantern and fire (RENDER-01-R38-xgi38-7): a light
        // with no volume of its own takes the registry's share at night; the strong effects keep
        // theirs.
        let glow = if crate::xtune::on(crate::xtune::K::Hdr) {
            crate::xtune::get(crate::xtune::K::AirGlow) * crate::xtune::night()
        } else {
            0.0
        };
        let air: Vec<crate::xvolume::AirLight> = lists
            .fixed
            .iter()
            .chain(&lists.moving)
            .filter_map(|c| {
                let volume = if c.volume > 0.0 {
                    c.volume
                } else if glow > 0.0 && !(2.0..=2.6).contains(&c.light.colour[3]) {
                    glow
                } else {
                    return None;
                };
                let l = &c.light;
                let gain = l.draws as f32 * l.boost;
                let [r, g, b, _] = l.colour;
                Some(crate::xvolume::AirLight {
                    pos: l.pos,
                    radius: l.range * reach * crate::xvolume::RADIUS_SHARE,
                    colour: [r, g, b].map(|v| {
                        (v * gain).max(0.0).powf(crate::math::DISPLAY_GAMMA)
                            * volume
                            * lab(Lab::BeamGain)
                    }),
                    stretch: c.stretch,
                })
            })
            .collect();
        let mut volume = crate::xvolume::Volume {
            light_vp: light_vp.to_arrays(),
            eye: frame.eye,
            fog_a: frame.fog_a,
            fog_b: frame.fog_b,
            sun_dir: frame.sun_dir,
            ..Default::default()
        };
        // Shafts show in fog only, and need the sun's shadow map. "Fog" is the weather's fog
        // (lane xlight62): the map's distance fog is on in clear weather too, and taking it for
        // fog lit the air by every clear day - a sunlit haze over the whole picture, strongest
        // where the depth image sees the sky through a crown (the owner's cut-off band).
        let foggy = frame.fog_colour[3] >= 0.5;
        let fog_weather = {
            let (from, to, t) = self.weather.state().blend(self.sim);
            crate::xvolume::fog_weather_share(from, to, t)
        };
        let [r, g, b, _] = frame.sun_colour;
        let night = if frame.sky_misc[1] > 0.5 { 0.4 } else { 1.0 };
        volume.sun = [
            r,
            g,
            b,
            if sun_on && foggy && fog_weather > 0.0 {
                crate::xvolume::SHAFT_GAIN * night * lab(Lab::ShaftGain) * fog_weather
            } else {
                0.0
            },
        ];
        volume.take_lights(&air, focus);
        Some(ExtremeFrame {
            volume,
            res,
            sun_on,
            near_vp,
            far_vp,
            slots: taken.slots,
            stats,
        })
    }

    /// The seconds the water and the clouds have moved for: the pinned clock, else the time
    /// since the renderer was built.
    fn seconds(&self) -> f32 {
        self.clock
            .filter(|c| c.is_finite())
            .unwrap_or_else(|| (self.started.elapsed().as_secs_f64() + self.pace_offset) as f32)
    }

    /// The game speed's offset into the wall-clock motion (CORE-01-15; 0 in a game at 1x).
    pub fn set_pace_offset(&mut self, seconds: f64) {
        self.pace_offset = seconds;
    }

    /// Something hits the water at `at` (renderer space): a spell's impact, a fall. The water
    /// rings out from there (RENDER-01-15); `strength` 1 is a spell's impact. Nothing happens
    /// where there is no water.
    pub fn splash(&self, at: Vec3, strength: f32) {
        self.water.splash(at, strength, self.seconds());
    }

    /// Pin the clock the water and the clouds move by (captures and frame sequences); `None`
    /// follows real time.
    pub fn set_clock(&mut self, seconds: Option<f32>) {
        self.clock = seconds;
    }

    /// Turn the water's planar reflection pass on or off (ours, RENDER-01-23: the A/B of the
    /// frame-time measurement; a normal game has it on).
    pub fn set_reflection_enabled(&mut self, enabled: bool) {
        self.reflection_enabled = enabled;
    }

    /// The nodes whose faint silhouette the shine-through setting draws (ours, UI-01): the
    /// owned and selected units' scene nodes; empty turns the pass off (today's look). Each
    /// entry carries its side's tint code (worldfx-r47).
    pub fn set_silhouette_nodes(&mut self, nodes: &[(usize, u8)]) {
        if self.silhouette_nodes != nodes {
            self.silhouette_nodes = nodes.to_vec();
        }
    }

    /// The sea's look (ours, RENDER-01-26: the wild-sea study; `flash` is the lightning's
    /// strength 0..1, ignored by the calm water).
    pub fn set_sea_look(&mut self, look: crate::fluid::SeaLook, flash: f32) {
        self.water.set_sea_look(look, flash);
    }

    /// Whether the planar reflection pass is drawn.
    pub fn reflection_enabled(&self) -> bool {
        self.reflection_enabled
    }

    /// Whether metal and glass reflect (`OPENFORCE_METAL`; the cost rig's A/B).
    pub fn metal_enabled(&self) -> bool {
        self.metal_enabled
    }

    /// The post-process chain for a frame of `format` at `width x height`, when `Graphic.PostAA`
    /// or `Graphic.Sharpness` asks for one (ours, V-10, RENDER-01-R28-visaa31-1).
    ///
    /// With `Some` the caller draws the scene into [`crate::post_aa::PostChain::source`] and then
    /// resolves that image into the frame's own target, before the HUD is drawn; `None` leaves
    /// the frame exactly as the original draws it (no pass runs, and nothing of it is created).
    /// The chain is built on first use and rebuilt on a resize, and it is kept while the window
    /// lives so switching the settings off and on costs no compile.
    pub fn post_aa(
        &self,
        context: &GpuContext,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Option<std::sync::Arc<crate::post_aa::PostChain>> {
        if !crate::quality::post_aa().is_on() && !crate::quality::sharpness().is_on() {
            return None;
        }
        let (w, h) = (width.max(1), height.max(1));
        let mut guard = self.post_aa.lock().ok()?;
        let stale = guard
            .as_ref()
            .is_none_or(|chain| !chain.matches(format, w, h));
        if stale {
            *guard = Some(std::sync::Arc::new(crate::post_aa::PostChain::new(
                context, format, w, h,
            )));
        }
        guard.clone()
    }

    /// The display's top over paper white (1 on an SDR surface): where Lighting Extreme's
    /// tone curve ends.
    pub fn set_display_peak(&self, peak: f32) {
        self.display_peak
            .store(peak.max(1.0).to_bits(), Ordering::Relaxed);
    }

    /// The multisampled targets for this size, created on first use and on a resize.
    fn msaa_targets(&self, device: &wgpu::Device, width: u32, height: u32) -> Option<MsaaTargets> {
        if self.samples <= 1 {
            return None;
        }
        let mut guard = self.targets.lock().ok()?;
        // The water and the refractive materials both read the opaque pass resolved apart.
        let wants_copy = self.water.refracts() || self.refract.as_ref().is_some_and(|r| r.active());
        let fresh = guard.as_ref().is_none_or(|t| {
            t.width != width || t.height != height || (wants_copy && t.scene_copy.is_none())
        });
        if fresh {
            let make = |format: wgpu::TextureFormat, label: &str| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: self.samples,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };
            *guard = Some(Targets {
                width,
                height,
                colour: Some(make(self.target_format, "sf-render msaa colour")),
                depth: make(wgpu::TextureFormat::Depth32Float, "sf-render msaa depth"),
                scene_copy: wants_copy.then(|| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("sf-render scene copy"),
                            size: wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: self.target_format,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        })
                        .create_view(&wgpu::TextureViewDescriptor::default())
                }),
                // The soft shoreline and the clouds' march both read it (lane clouds-r46: the
                // deck stops at the ground, so the resolve exists whenever the deck draws).
                scene_depth: (self.water.refracts() || self.clouds.is_some()).then(|| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("sf-render scene depth"),
                            size: wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::R32Float,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        })
                        .create_view(&wgpu::TextureViewDescriptor::default())
                }),
            });
        }
        guard.as_ref().map(|t| {
            (
                t.colour.clone(),
                t.depth.clone(),
                t.scene_copy.clone(),
                t.scene_depth.clone(),
            )
        })
    }

    /// The mirror camera's colour and depth target at
    /// [`crate::fluid::gpu::REFLECTION_SCALE`] of the frame, created on first use and on a resize.
    fn reflection_targets(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        sampled_depth: bool,
    ) -> Option<(wgpu::TextureView, wgpu::TextureView)> {
        let (w, h) = reflection_target_size(width, height);
        let mut guard = self.reflection_targets.lock().ok()?;
        let fresh = guard
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h || t.sampled_depth != sampled_depth);
        if fresh {
            let make = |format: wgpu::TextureFormat, label: &str, usage: wgpu::TextureUsages| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let colour = make(
                self.target_format,
                "sf-render reflection colour",
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            // Sampled by the veil's pass over the sea's mirror (FOG-01-VEIL-1), and only then.
            let depth = make(
                wgpu::TextureFormat::Depth32Float,
                "sf-render reflection depth",
                if sampled_depth {
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                } else {
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                },
            );
            let colour_view = colour.create_view(&wgpu::TextureViewDescriptor::default());
            let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
            *guard = Some(ReflectionTargets {
                width: w,
                height: h,
                sampled_depth,
                epoch: self
                    .reflection_epoch
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1,
                colour: colour_view,
                depth: depth_view,
                _textures: vec![colour, depth],
            });
        }
        guard.as_ref().map(|t| (t.colour.clone(), t.depth.clone()))
    }

    /// Upload a finished re-sweep of the light map's sun plane.
    fn take_sweep(&self, queue: &wgpu::Queue) {
        let Some(terrain) = self.terrain.as_ref() else {
            return;
        };
        let Ok(mut sweep) = self.sweep.lock() else {
            return;
        };
        let Some(pending) = sweep.as_ref() else {
            return;
        };
        // A scenario run waits for the sweep (`OPENFORCE_SYNC_SWEEP`): the plane then lands on
        // the frame after it started whatever the machine's load, so two runs of one script
        // draw the same terrain light (an unpinned sun otherwise showed the finished plane a
        // frame or two apart from run to run).
        let received = if sync_sweep() {
            pending
                .result
                .recv()
                .map_err(|_| mpsc::TryRecvError::Disconnected)
        } else {
            pending.result.try_recv()
        };
        let sun = match received {
            Ok(sun) => sun,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                *sweep = None;
                return;
            }
        };
        let angle = pending.angle;
        *sweep = None;
        if sun.len() == terrain.sky_plane.len() {
            let side = terrain.lightmap_side;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &terrain.lightmap,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &interleave(&sun, &terrain.sky_plane),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * 2),
                    rows_per_image: Some(side),
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
        }
        if let Ok(mut swept) = self.swept_angle.lock() {
            *swept = Some(angle);
        }
    }

    /// Start a re-sweep of the sun plane for `params` when the sun moved a step since the last
    /// one and none is in flight.
    fn maybe_sweep(&self, angle: f32, params: LightmapParams) {
        let Some(terrain) = self.terrain.as_ref() else {
            return;
        };
        if terrain.heights.is_empty() || !terrain.lit {
            return;
        }
        let swept = self.swept_angle.lock().ok().and_then(|s| *s);
        let moved = swept.is_none_or(|s| {
            let d = (angle - s).rem_euclid(360.0);
            d.min(360.0 - d) >= SWEEP_STEP_DEGREES
        });
        let Ok(mut sweep) = self.sweep.lock() else {
            return;
        };
        if !moved || sweep.is_some() {
            return;
        }
        let (send, result) = mpsc::channel();
        let heights = Arc::clone(&terrain.heights);
        let side = terrain.lightmap_side as usize;
        let spawned = std::thread::Builder::new()
            .name("sf-render light map".to_string())
            .spawn(move || {
                let _ = send.send(Lightmap::sun_plane(&heights, side, &params));
            });
        if spawned.is_ok() {
            *sweep = Some(Sweep { angle, result });
        }
    }

    /// Render the scene into `target` (which must match the pipeline's format). `depth` is the
    /// caller's single-sample depth target; a multisampled renderer keeps its own.
    #[allow(clippy::too_many_arguments)]
    pub fn render_to(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        let mut clock = crate::perf::SpanClock::new();
        // The frame's scratch (the culls' lists, the instance stream), held to the frame's end
        // (framerate-r45): render_to is the only user, so the lock never contends. The fields
        // come out as separate bindings: a guard's deref does not split borrows.
        let mut scratch = self
            .cull_scratch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let CullScratch {
            mesh_per_node,
            node_shown,
            visible,
            distance_of,
            terrain_nodes,
            still,
            moving,
            reflection_nodes,
            water_figures,
            figure_nodes,
            figure_mesh_node,
            slot_of,
            stream,
            translucent,
            water_draws,
            other_draws,
            visible_runs,
            still_runs,
            moving_runs,
            reflection_runs,
            figure_draws,
            terrain_runs,
        } = &mut *scratch;
        self.take_sweep(queue);
        self.drive_embers(queue);
        self.wet_maps.upload(queue);
        // The rain's minimum streak width is a pixel share of this target (RENDER-09-11).
        self.precip.set_viewport(queue, width, height);
        // The wind's ambient particles (RENDER-04 V-07): the emitters around the eye, gathered
        // once every half second of the run's own clock, and the level's slot count.
        let ambient_slots = {
            let eye = self.camera.eye;
            let fires = || {
                self.effects
                    .as_ref()
                    .map(|e| e.lights().iter().map(|l| l.pos).collect::<Vec<_>>())
                    .unwrap_or_default()
            };
            self.ambient.update(
                queue,
                scene,
                fires,
                [eye.x, eye.y, eye.z],
                f64::from(self.seconds()),
                crate::quality::ambient(),
            )
        };
        AMBIENT_SLOTS.store(ambient_slots, Ordering::Relaxed);
        AMBIENT_DRAWS.store(0, Ordering::Relaxed);
        // The view-projection depends on the aspect ratio, so it is written per render.
        let aspect = if height > 0 {
            width as f32 / height as f32
        } else {
            1.0
        };
        // The view ends where the fog leaves nothing to see.
        let fog = self.fog();
        let reach = fog.map_or(f32::INFINITY, |f| f.2);
        let mut camera = self.camera;
        if reach.is_finite() {
            camera.far = camera.far.min(reach * 1.02).max(camera.near * 4.0);
        }
        let view_projection = camera.view_projection(aspect);
        // The scene's figure nodes, one walk per frame (cpuframe-r46): the water's wading
        // figures and the skinner's per-figure positions both read them; the skinner's
        // per-mesh lookup used to rescan every node for every posed figure.
        let skinner_pending = self
            .skinner
            .lock()
            .map(|s| s.has_pending())
            .unwrap_or(false);
        let want_figures = self.water.present() || skinner_pending;
        if want_figures {
            collect_figure_nodes(scene.nodes.as_slice(), figure_nodes, figure_mesh_node);
        } else {
            figure_nodes.clear();
            figure_mesh_node.clear();
        }
        // The water's mirror camera (ours, RENDER-01-23): the view reflected about the water
        // plane it draws, so the scene above the plane lands on the water's own pixels; its
        // rasterizer clips at the water plane itself (`oblique_near_row` — the mirrored eye's
        // own near plane cut the shore's reflections and a shader discard alone flickers at
        // grazing angles).
        let (right, up, forward) = camera_basis(&camera);
        let tan_v = (camera.fov_y_radians() * 0.5).tan();
        let tan_h = tan_v * aspect;
        let (reflection_level, reflection_view_projection, reflection_eye) =
            self.mirror_view(&camera, aspect);
        let light_vp = self.sun_box();
        self.record_sun_box(&light_vp);
        let sun = Vec3::from_array(self.light.sun_dir).normalize_or(Vec3::Y);
        let casts_shadows = self.light.shadows
            && sun.y > 0.02
            && self.shadow.side > 1
            && crate::quality::shadows() != crate::quality::Shadows::Simple;
        let mut frame = self.frame_uniform(
            &view_projection,
            &light_vp,
            casts_shadows,
            aspect,
            width,
            height,
        );
        // Lighting Extreme's night grade (RENDER-01-R38-xgi38-1): the sky's light at night is the
        // registry's share of the tables', leaning to the moon's blue. Nothing changes below
        // Extreme or with the HDR chain off.
        if self.extreme_on(&frame) {
            let night = self.light.angle.map_or(0.0, crate::xtune::night_share);
            crate::xtune::set_night(night);
            if crate::xtune::on(crate::xtune::K::Hdr) {
                grade_night(&mut frame, night);
            }
        }
        // The fog veil's own mist follows the frame's ground light (FOG-01-VEIL-4): the flat,
        // open, unshadowed ground's light factor from the frame's sun and sky columns and the
        // light map's sun plane, over the clear golden-day reference (1 there, so the day look
        // is unchanged). The original's fog is a multiplier only; ours must not glow at night.
        let veil_light = if self.light.angle.is_some() {
            let (exponent, _) = self.object_tone();
            let now = crate::lighting::flat_ground_linear(
                [frame.map_sun[0], frame.map_sun[1], frame.map_sun[2]],
                [frame.map_sky[0], frame.map_sky[1], frame.map_sky[2]],
                frame.map_sun[3],
                frame.map_sky[3],
                frame.exposure[0],
                exponent,
                &self.lightmap_params,
            );
            let day = crate::lighting::veil_day_linear();
            let mut veil = [1.0f32; 3];
            for (v, (&n, &d)) in veil.iter_mut().zip(now.iter().zip(day.iter())) {
                *v = if d > 1e-6 { (n / d).max(0.0) } else { 1.0 };
            }
            veil
        } else {
            [1.0; 3]
        };
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&frame));
        if let (Some(shafts), true) = (&self.shafts, frame.shafts[3] > 0.5) {
            shafts.update(
                queue,
                &crate::shafts::glare_uniform(
                    &view_projection,
                    camera.eye,
                    (right, up, forward),
                    sun,
                    self.light.sun_colour,
                ),
            );
        }
        // The deck's target follows the window (lane clouds-r46): a resized window re-sizes
        // the march to its quality's divisor (the pass keeps it behind a lock, so a frame
        // takes `&self`).
        // The deck's pass reads the window's size from the frame (the renderer is shared by the
        // window's `&self`), so a resized window re-sizes the march here.
        if let Some(clouds) = &self.clouds {
            let quality = self.cloud_quality;
            if clouds.size() != crate::clouds::size_for(width, height, quality) {
                clouds.set_quality(quality, width, height);
            }
        }
        let sky_on = self.world_light && self.light.angle.is_some();
        if sky_on {
            self.sky
                .set_camera_view(queue, right, up, forward, tan_h, tan_v);
            // The mirror camera's sky: the same basis and angles reflected about the plane.
            if reflection_level.is_some() {
                let flip = |v: Vec3| Vec3::new(v.x, -v.y, v.z);
                self.sky.set_reflection_view(
                    queue,
                    flip(right),
                    flip(up),
                    flip(forward),
                    tan_h * crate::fluid::gpu::mirror_guard(),
                    tan_v * crate::fluid::gpu::mirror_guard(),
                );
            }
        }
        if let (Some(vp), Some(eye)) = (reflection_view_projection, reflection_eye) {
            let mut mirror = frame;
            mirror.view_proj = vp.to_arrays();
            mirror.eye = [eye.x, eye.y, eye.z, frame.eye[3]];
            // The water adds its own sun glint; the mirror pass draws no godrays.
            mirror.shafts = [0.0; 4];
            // Clip everything below the water plane: the mirror eye is under it, and the lake bed
            // must not hide the reflection (ours, RENDER-01-23).
            mirror.reflection = [
                reflection_level.unwrap_or(0.0),
                1.0,
                mirror.reflection[2],
                mirror.reflection[3],
            ];
            queue.write_buffer(&self.reflection_buffer, 0, bytemuck::bytes_of(&mirror));
        }
        // The water's frame (RENDER-01-15): its clock, the camera and the figures that wade.
        if self.water.present() {
            let figures = &mut *water_figures;
            figures.clear();
            figures.extend(figure_nodes.iter().filter_map(|&i| {
                if !scene.is_visible(i) {
                    return None;
                }
                let m = self.node_transforms.get(i)?;
                (max_axis_scale(m) > 0.0).then(|| (i, m.transform_point(Vec3::ZERO)))
            }));
            self.water.prepare(
                queue,
                &crate::fluid::gpu::FluidView {
                    seconds: self.seconds(),
                    light: &self.light,
                    eye: camera.eye,
                    target: camera.target,
                    width,
                    height,
                    near: camera.near,
                    far: camera.far,
                    reflection_level,
                    figures: water_figures,
                    drive: if self.world_light && self.light.angle.is_some() {
                        self.weather.frame().water
                    } else {
                        crate::fluid::WaterDrive::shipped()
                    },
                },
            );
        }
        clock.lap("prepare");
        let mut effect_casters = false;
        if let Some(effects) = &self.effects {
            effects.set_fog([frame.eye, frame.fog_colour, frame.fog_a, frame.fog_b]);
            effects.prepare(device, queue, &view_projection, self.solid_light().as_ref());
            if casts_shadows {
                effect_casters = effects.prepare_shadow(device, queue, &light_vp);
            }
        }
        clock.lap("effects_prepare");

        // Lighting and Shadows Extreme (ours, `crate::xlight`); `None` at every other level.
        let extreme = self.extreme_frame(
            device,
            queue,
            &frame,
            &light_vp,
            casts_shadows,
            (width, height),
        );
        let near_planes = extreme
            .as_ref()
            .filter(|x| x.sun_on)
            .map(|x| frustum_planes(&x.near_vp));
        if let (Some(x), Some(effects), true) = (&extreme, &self.effects, effect_casters) {
            effects.prepare_near_shadow(queue, &x.near_vp);
            effects.prepare_far_shadow(queue, &x.far_vp);
        }
        let mut near_casters: Vec<usize> = Vec::new();
        let mut face_casters: Vec<Vec<usize>> =
            vec![Vec::new(); extreme.as_ref().map_or(0, |x| x.slots.len() * 6)];

        let planes = frustum_planes(&view_projection);
        let light_planes = frustum_planes(&light_vp);
        let eye = self.camera.eye;
        // Which nodes the camera can see, and how far each is (for the translucent order); which
        // nodes the sun's box holds (for the shadow passes); which the mirror camera sees (the
        // reflection's own cull, RENDER-01-23, in the same walk). The lists live in the
        // renderer's scratch, so the frame allocates nothing here (framerate-r45).
        let hd_radius = crate::hd_models::lod_radius();
        let mirror_test = reflection_view_projection.zip(reflection_eye);
        let mirror_planes = mirror_test.as_ref().map(|(vp, _)| frustum_planes(vp));
        mesh_per_node.clear();
        mesh_per_node.extend(scene.nodes.iter().map(|n| n.mesh));
        distance_of.clear();
        distance_of.resize(scene.nodes.len(), 0.0);
        visible.clear();
        terrain_nodes.clear();
        still.clear();
        moving.clear();
        reflection_nodes.clear();
        // Keep the drawn/hidden state in step with the scene once per node: a node the scene hid
        // ([`Scene::set_visible`]) or one put on the scale-zero `hidden_transform` is skipped by
        // every pass below, and a still caster that just appeared or disappeared redraws the kept
        // shadow map because the shadow it lays changed (`RENDER-01-R28-nodevis-1`).
        for i in 0..scene.nodes.len() {
            let transform = self
                .node_transforms
                .get(i)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            let shown = scene.is_visible(i) && max_axis_scale(&transform) > 0.0;
            match node_shown.get_mut(i) {
                // A node with no remembered state is simply remembered: the first frame is not a
                // change (the kept map starts empty and `extend` marks it dirty anyway).
                None => node_shown.push(shown),
                Some(slot) if *slot == shown => {}
                Some(slot) => {
                    *slot = shown;
                    if self.node_moved_dirties_still(i) {
                        self.still_moved.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        for (i, node) in scene.nodes.iter().enumerate() {
            let transform = self
                .node_transforms
                .get(i)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            if !node_shown.get(i).copied().unwrap_or(true) {
                continue;
            }
            if self.draws_as_terrain(node.mesh) {
                terrain_nodes.push(i);
                continue;
            }
            let Some((centre, radius)) = self.mesh_bounds.get(node.mesh).copied().flatten() else {
                continue;
            };
            let world = transform.transform_point(centre);
            let r = radius * max_axis_scale(&transform);
            let d = (world - eye).length();
            // A refined mesh beyond the HD radius is drawn as its shipped twin (ASSETS-03-11).
            if d > hd_radius {
                if let (Some(far), Some(slot)) =
                    (scene.far_meshes.get(&node.mesh), mesh_per_node.get_mut(i))
                {
                    *slot = *far;
                }
            }
            // A building whose top is off the top of the screen still reflects into the water
            // (RENDER-01-23): the mirror's own cull, folded into this walk. It has no adorn
            // distance of its own - the mirror keeps what the old separate walk kept.
            if let (Some((_, eye_r)), Some(mirror)) = (mirror_test.as_ref(), mirror_planes.as_ref())
            {
                if (world - *eye_r).length() - r <= reach && sphere_inside(mirror, world, r) {
                    reflection_nodes.push(i);
                }
            }
            // Scattered ground foliage is drawn only within the engine's adorn distance of the
            // camera (RENDER-05-I6, 0x00875330). Placed objects and figures have no distance
            // gate and no distance fade (owner 2026-11-29, `docs/PARITY.md`).
            if let Some(block) = scene.adorn_block(i) {
                if adorn_distance(eye, block, &transform) >= crate::objects::adorn_distances_now().1
                {
                    continue;
                }
            }
            if !shadow_only() && d - r <= reach && sphere_inside(&planes, world, r) {
                if let Some(slot) = distance_of.get_mut(i) {
                    *slot = d;
                }
                visible.push(i);
            }
            let sways = self.mesh_sway.get(node.mesh).copied().unwrap_or(0.0) > 0.0;
            if let Some(x) = &extreme {
                let caster = r > 0.0
                    && node.kind != NodeKind::Terrain
                    && self.mesh_casts.get(node.mesh).copied().unwrap_or(false)
                    && (!sways || tree_shadow_enabled());
                if caster {
                    if near_planes
                        .as_ref()
                        .is_some_and(|p| sphere_inside(p, world, r))
                    {
                        near_casters.push(i);
                    }
                    for (slot, c) in x.slots.iter().enumerate() {
                        let Some(c) = c else {
                            continue;
                        };
                        let mask = crate::xlight::faces_touched(c.pos, c.far, world, r);
                        for face in 0..6 {
                            if mask & (1 << face) != 0 {
                                if let Some(list) = face_casters.get_mut(slot * 6 + face) {
                                    list.push(i);
                                }
                            }
                        }
                    }
                }
            }
            let casts = casts_shadows
                && r > 0.0
                && node.kind != NodeKind::Terrain
                && self.mesh_casts.get(node.mesh).copied().unwrap_or(false)
                && (!sways || tree_shadow_enabled());
            if casts && sphere_inside(&light_planes, world, r) {
                // A caster that moves goes into the frame's own map: a figure that walks or a
                // plant whose crown sways in the wind (RENDER-01-27). The kept map of the still
                // casters is only redrawn when the sun's box changes, so a swaying tree left in
                // it would drag its shadow behind the crown (vis-r26 excluded such meshes and
                // lost every tree's shadow; RENDER-01-30 draws them where they move).
                // Normal shadows keep only figures (and debris) live: a swaying crown's shadow
                // stays in the kept map with the rest of the environment.
                let live_sway =
                    sways && crate::quality::shadows() != crate::quality::Shadows::Normal;
                if caster_moves(node.kind, live_sway) {
                    moving.push(i);
                } else {
                    still.push(i);
                }
            }
        }
        group_by_mesh_into(mesh_per_node, reflection_nodes, reflection_runs);
        clock.lap("cull");
        // The kept map of the still casters is redrawn when the sun's box changed or one moved.
        let key = light_vp.to_arrays();
        // While the box moves the still casters go straight into the frame's map: nothing would
        // read a kept one, and its copy is saved (RENDER-01-100).
        let mut still_direct = false;
        let redraw_still = casts_shadows && {
            let moved = self.still_moved.swap(false, Ordering::Relaxed);
            let box_moved = self
                .last_box
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .replace(key)
                != Some(key);
            let mut kept = self
                .kept_shadow
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let changed =
                moved || crate::quality::shadow_level_changed() || kept.as_ref() != Some(&key);
            if changed {
                still_direct = (moved || box_moved) && shadow_glides(crate::quality::shadows());
                *kept = (!still_direct).then_some(key);
            }
            changed
        };
        // Extreme's own wide cascade (lane shadowflicker82 follow-up) draws every caster
        // under the continuous sun's box, still ones included, so its list is taken before
        // the kept map's still list is cleared below.
        let mut xfar_nodes: Vec<usize> = Vec::new();
        if extreme.as_ref().is_some_and(|x| x.sun_on) {
            xfar_nodes.extend(still.iter().copied());
            xfar_nodes.extend(moving.iter().copied());
        }
        if !redraw_still {
            still.clear();
        }

        // The instance stream: the visible nodes by mesh, the terrain nodes, the still casters by
        // mesh, the moving casters by mesh.
        group_by_mesh_into(mesh_per_node, visible, visible_runs);
        group_by_mesh_into(mesh_per_node, still, still_runs);
        group_by_mesh_into(mesh_per_node, moving, moving_runs);
        let face_slots = {
            let mut faces = self
                .faces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(bytes) = faces.take_dirty() {
                queue.write_buffer(&self.face_buffer, 0, &bytes);
            }
            faces.meshes()
        };
        let instance_of = |i: usize| {
            let transform = self
                .node_transforms
                .get(i)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            // Terrain-kind nodes the terrain pipeline does not draw (the water) are unlit: the
            // engine draws its water with its own colour, not the objects' illumination. A
            // marker node (an owner box or the hero highlight) is unlit too: it is scene
            // furniture, and lit it lost its own colour against the light (markers-r48).
            let unlit = (self.world_light
                && scene.nodes.get(i).is_some_and(|n| {
                    n.kind == NodeKind::Terrain && !self.draws_as_terrain(n.mesh)
                }))
                || scene
                    .nodes
                    .get(i)
                    .and_then(|n| self.mesh_unlit.get(n.mesh))
                    .copied()
                    .unwrap_or(false);
            let (mut fade, tint_inverse) =
                crate::effects::unpack_fade_tint(self.node_fades.get(i).copied().unwrap_or(0.0));
            if let Some(block) = scene.adorn_block(i) {
                fade = fade.max(crate::objects::adorn_fade(adorn_distance(
                    eye, block, &transform,
                )));
            }
            let kind = scene.nodes.get(i).map(|n| n.kind);
            let mut params = instance_params(unlit, fade, tint_inverse, kind);
            if let Some(look) = self
                .node_looks
                .get(i)
                .filter(|_| kind == Some(NodeKind::Figure))
            {
                params[2] += 4096.0 * f32::from(*look);
            }
            // faceF1-r41: a talking figure carries its overlay slot in `params.w` (1 + slot).
            if let Some(slot) = scene.nodes.get(i).and_then(|n| face_slots.get(&n.mesh)) {
                params[3] += *slot as f32;
            }
            InstanceData {
                model: transform.to_arrays(),
                params,
            }
        };
        stream.clear();
        slot_of.clear();
        slot_of.resize(scene.nodes.len(), u32::MAX);
        for &i in visible.iter() {
            if let Some(slot) = slot_of.get_mut(i) {
                *slot = stream.len() as u32;
            }
            stream.push(instance_of(i));
        }
        let terrain_base = stream.len() as u32;
        stream.extend(terrain_nodes.iter().map(|&i| instance_of(i)));
        let still_base = stream.len() as u32;
        stream.extend(still.iter().map(|&i| instance_of(i)));
        let moving_base = stream.len() as u32;
        stream.extend(moving.iter().map(|&i| instance_of(i)));
        let reflection_base = stream.len() as u32;
        stream.extend(reflection_nodes.iter().map(|&i| instance_of(i)));
        let silhouette_base = stream.len() as u32;
        for &(i, side) in self
            .silhouette_nodes
            .iter()
            .filter(|(i, _)| scene.is_visible(*i))
        {
            // The silhouette draw's own copy of the instance: its overlay-slot lane carries the
            // side code instead (the silhouette shader has no face overlay to slot).
            let mut instance = instance_of(i);
            instance.params[3] = f32::from(side);
            stream.push(instance);
        }
        // Lighting Extreme's screen-space depth: the solid things in view (no swaying plant).
        let mut solid: Vec<usize> = if extreme.is_some() {
            visible
                .iter()
                .copied()
                .filter(|&i| {
                    scene
                        .nodes
                        .get(i)
                        .is_some_and(|n| self.mesh_sway.get(n.mesh).copied().unwrap_or(0.0) <= 0.0)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut solid_runs = Vec::new();
        group_by_mesh_into(mesh_per_node, &mut solid, &mut solid_runs);
        let solid_base = stream.len() as u32;
        stream.extend(solid.iter().map(|&i| instance_of(i)));
        // The Extreme maps' casters: the near cascade's, then each light face's.
        let mut near_runs = Vec::new();
        group_by_mesh_into(mesh_per_node, &mut near_casters, &mut near_runs);
        let near_base = stream.len() as u32;
        stream.extend(near_casters.iter().map(|&i| instance_of(i)));
        let face_draws: Vec<FaceDraws> = face_casters
            .iter_mut()
            .map(|list| {
                let mut runs = Vec::new();
                group_by_mesh_into(mesh_per_node, list, &mut runs);
                let base = stream.len() as u32;
                stream.extend(list.iter().map(|&i| instance_of(i)));
                (base, runs)
            })
            .collect();
        let mut xfar_runs = Vec::new();
        group_by_mesh_into(mesh_per_node, &mut xfar_nodes, &mut xfar_runs);
        let xfar_base = stream.len() as u32;
        stream.extend(xfar_nodes.iter().map(|&i| instance_of(i)));
        let instance_buffer = {
            let mut instances = self
                .instances
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let needed = stream.len().max(1) as u64;
            if needed > instances.capacity {
                let capacity = needed.next_power_of_two();
                instances.buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sf-render instances"),
                    size: capacity * INSTANCE_BYTES,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                instances.capacity = capacity;
            }
            if !stream.is_empty() {
                queue.write_buffer(&instances.buffer, 0, bytemuck::cast_slice(stream));
            }
            instances.buffer.clone()
        };
        clock.lap("instances");

        // The translucent submeshes, back to front.
        translucent.clear();
        for kind in WATER_LIST_KINDS.iter() {
            kind.store(0, Ordering::Relaxed);
        }
        for &i in visible.iter() {
            let Some(mesh) = scene.nodes.get(i).and_then(|n| scene.meshes.get(n.mesh)) else {
                continue;
            };
            let distance = distance_of.get(i).copied().unwrap_or(0.0);
            for (s, submesh) in mesh.submeshes.iter().enumerate() {
                if self
                    .material_water
                    .get(submesh.material)
                    .copied()
                    .unwrap_or(false)
                {
                    let body = match scene.materials.get(submesh.material).map(|m| m.shading) {
                        Some(crate::scene::Shading::Water(crate::scene::WaterBody::Sea)) => 1,
                        Some(crate::scene::Shading::Water(crate::scene::WaterBody::LakeSecond)) => {
                            2
                        }
                        _ => 0,
                    };
                    if let Some(slot) = WATER_LIST_KINDS.get(body) {
                        slot.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if self.blend_of(submesh.material) != Blend::Opaque
                    && !self.is_sheet(submesh.material)
                {
                    // The ground decals sort as the farthest of all, so they come first and, at
                    // their equal key, in the scene's own order (node, then submesh) whatever the
                    // camera does. A decal lies on the ground one centimetre up: everything else
                    // blended is above it on any ray that meets it, and where two decals overlap
                    // no distance to the eye orders them - their nodes' distances swapped with
                    // every camera move, and so did which one covered the other (render2-r64
                    // item 6, `Screenshots/decal_priority.png`). The engine draws a decal from
                    // its element's own draw call (`CDrwObjectElementDecal` slot 12, 0x008B2D00,
                    // into 0x007B5F50, or 0x007B7E80 for a building decal) with no sort on that
                    // path; the order of the element calls is unread, so this order is ours.
                    let ground_decal = self
                        .material_decal
                        .get(submesh.material)
                        .copied()
                        .unwrap_or(false);
                    if ground_decal && ground_decals_off() {
                        continue;
                    }
                    let decal = !decal_order_by_distance() && ground_decal;
                    let key = if decal { f32::INFINITY } else { distance };
                    translucent.push((key, i, s));
                }
            }
        }
        translucent.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let blended_sheets = translucent
            .iter()
            .filter(|&&(_, i, s)| {
                scene
                    .nodes
                    .get(i)
                    .and_then(|n| scene.meshes.get(n.mesh))
                    .and_then(|m| m.submeshes.get(s))
                    .and_then(|sm| scene.materials.get(sm.material))
                    .is_some_and(|m| m.coverage_sheet)
            })
            .count();
        SHEETS_BLENDED.store(blended_sheets as u32, Ordering::Relaxed);
        note_decal_order(translucent.iter().filter_map(|&(_, i, s)| {
            let material = scene
                .nodes
                .get(i)
                .and_then(|n| scene.meshes.get(n.mesh))
                .and_then(|m| m.submeshes.get(s))
                .map(|sm| sm.material)?;
            self.material_decal
                .get(material)
                .copied()
                .unwrap_or(false)
                .then_some(i)
        }));
        // The water's translucent submeshes (RENDER-01-15); their own pipelines draw them.
        water_draws.clear();
        other_draws.clear();
        for &(distance, i, s) in translucent.iter() {
            let water = scene
                .nodes
                .get(i)
                .and_then(|n| scene.meshes.get(n.mesh))
                .and_then(|m| m.submeshes.get(s))
                .is_some_and(|sm| {
                    self.material_water
                        .get(sm.material)
                        .copied()
                        .unwrap_or(false)
                });
            if water {
                water_draws.push((distance, i, s));
            } else {
                other_draws.push((distance, i, s));
            }
        }

        let mut stats = RenderStats {
            nodes: visible.len() as u32,
            casters: (still.len() + moving.len()) as u32,
            static_shadow_redrawn: u32::from(redraw_still),
            ..RenderStats::default()
        };
        clock.lap("sort");
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sf-render encoder"),
        });
        let timer = self.gpu_timer.as_ref();
        let mark = |encoder: &mut wgpu::CommandEncoder, name: &'static str| {
            if let Some(t) = timer {
                t.mark(encoder, name);
            }
        };
        if let Some(t) = timer {
            t.begin(&mut encoder);
        }
        // The figures' poses skinned into their vertex buffers before any pass reads them.
        {
            let mut skinner = self
                .skinner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if skinner.has_pending() {
                // Which cloth figures are seen, and how tall (PERF-01-106).
                let seen: Vec<usize> = skinner.cloth_meshes().collect();
                let views = seen
                    .into_iter()
                    .filter_map(|mesh| {
                        let i = *figure_mesh_node.get(&mesh)?;
                        let transform = self.node_transforms.get(i)?;
                        let (centre, radius) = self.mesh_bounds.get(mesh).copied().flatten()?;
                        let scale = max_axis_scale(transform);
                        let half = self.mesh_half_heights.get(mesh).copied().unwrap_or(radius);
                        let view = cloth_view(
                            &view_projection,
                            &planes,
                            mirror_planes.as_ref(),
                            reach,
                            eye,
                            transform.transform_point(centre),
                            radius * scale,
                            half * scale,
                        );
                        Some((mesh, view))
                    })
                    .collect();
                skinner.set_cloth_views(views);
                skinner.encode(
                    device,
                    queue,
                    &mut encoder,
                    |mesh| {
                        self.meshes
                            .get(mesh)
                            .and_then(Option::as_ref)
                            .map(GpuMesh::posed_range)
                    },
                    // Where a figure's node stands (the cloth is simulated in its frame).
                    |mesh| {
                        let i = *figure_mesh_node.get(&mesh)?;
                        let m = self.node_transforms.get(i)?;
                        Some(m.transform_point(Vec3::ZERO).to_array())
                    },
                );
            }
        }
        mark(&mut encoder, "skinning");
        clock.lap("skinning");
        // The sky cube the water and the reflective materials sample (RENDER-01-11).
        if sky_on {
            self.sky.update_cube(
                &mut encoder,
                &self.frame_bind_group,
                &self.light,
                self.seconds(),
            );
        }
        mark(&mut encoder, "sky_cube");
        // The godrays: the scene's silhouette, then the sun's in-scattering through it (ours).
        let shafts_on = frame.shafts[3] > 0.5;
        if let (Some(shafts), true) = (&self.shafts, shafts_on) {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render godray mask"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &shafts.mask_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&shafts.mask_pipeline);
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_vertex_buffer(1, instance_buffer.slice(..));
                let mut bound = None;
                for &(mesh_index, start, count) in visible_runs.iter() {
                    let (Some(Some(gpu_mesh)), Some(mesh)) =
                        (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
                    else {
                        continue;
                    };
                    for submesh in &mesh.submeshes {
                        if !self.casts(submesh.material) {
                            continue;
                        }
                        let Some(bind_group) = self.materials.get(submesh.material) else {
                            continue;
                        };
                        gpu_mesh.bind(&mut pass, mesh_index, &mut bound);
                        pass.set_bind_group(1, bind_group, &[]);
                        let first = submesh.first_index as u32;
                        let last = first.saturating_add(submesh.index_count as u32);
                        let (indices, base) = gpu_mesh.draw_args(first, last);
                        pass.draw_indexed(indices, base, start..start + count);
                        stats.draws += 1;
                    }
                }
                // The terrain is a silhouette too: shafts over the ground need it.
                if let Some(terrain) = &self.terrain {
                    let material = scene
                        .meshes
                        .get(terrain.mesh)
                        .and_then(|m| m.submeshes.first())
                        .map(|s| s.material);
                    let total: u32 = terrain.chunks.iter().map(|c| c.count).sum();
                    for (k, &node) in terrain_nodes.iter().enumerate() {
                        let Some(Some(gpu_mesh)) =
                            scene.nodes.get(node).and_then(|n| self.meshes.get(n.mesh))
                        else {
                            continue;
                        };
                        let Some(bind_group) = material.and_then(|m| self.materials.get(m)) else {
                            continue;
                        };
                        pass.set_vertex_buffer(0, gpu_mesh.vertex.slice(..));
                        pass.set_index_buffer(terrain.index.slice(..), wgpu::IndexFormat::Uint32);
                        pass.set_bind_group(1, bind_group, &[]);
                        let instance = terrain_base + k as u32;
                        pass.draw_indexed(0..total, 0, instance..instance + 1);
                        stats.draws += 1;
                    }
                }
            }
            shafts.encode(&mut encoder, &self.frame_bind_group);
        }
        mark(&mut encoder, "godrays");

        // The shadow passes: the kept map of the still casters when it must be redrawn, its copy
        // into the frame's map, then the moving casters on top.
        if casts_shadows {
            if redraw_still {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render shadow pass (still casters)"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: if still_direct {
                            &self.shadow.frame_view
                        } else {
                            &self.shadow.kept_view
                        },
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                stats.shadow_draws += self.draw_casters(
                    &mut pass,
                    scene,
                    &instance_buffer,
                    still_runs,
                    still_base,
                    figure_draws,
                    &self.frame_bind_group,
                    false,
                );
            }
            mark(&mut encoder, "shadow_still");
            let whole = wgpu::Extent3d {
                width: self.shadow.side,
                height: self.shadow.side,
                depth_or_array_layers: 1,
            };
            if !still_direct {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.shadow.kept,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.shadow.frame,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    whole,
                );
            }
            mark(&mut encoder, "shadow_copy");
            if !moving.is_empty() || effect_casters {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render shadow pass (figures)"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.shadow.frame_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                stats.shadow_draws += self.draw_casters(
                    &mut pass,
                    scene,
                    &instance_buffer,
                    moving_runs,
                    moving_base,
                    figure_draws,
                    &self.frame_bind_group,
                    false,
                );
                // The effect meshes that cast (gate doors, thrown rocks, arrows;
                // RENDER-01-79), last: their pipeline has its own bindings.
                if let (true, Some(effects)) = (effect_casters, &self.effects) {
                    stats.shadow_draws += effects.draw_shadow(&mut pass);
                }
            }
            mark(&mut encoder, "shadow_moving");
        }
        if let Some(x) = &extreme {
            let mut done = x.stats;
            let depth_only = |view| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            };
            if let (true, Some(group)) = (x.sun_on, x.res.frame_group(0)) {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render xlight near cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(depth_only(x.res.near_view())),
                    ..Default::default()
                });
                done.near_draws = self.draw_casters(
                    &mut pass,
                    scene,
                    &instance_buffer,
                    &near_runs,
                    near_base,
                    figure_draws,
                    group,
                    true,
                );
                if let (true, Some(effects)) = (effect_casters, &self.effects) {
                    done.near_draws += effects.draw_near_shadow(&mut pass);
                }
            }
            mark(&mut encoder, "xlight_near");
            // Extreme's own wide cascade (lane shadowflicker82 follow-up): every caster
            // under the continuous sun's box, redrawn when the box moved (a pinned sun
            // redraws nothing) or a caster in it may have (RENDER-01-100: a figure or a crown
            // left its shadow standing under a standing sun). The outline pipeline as in the
            // near cascade: at play distance most foliage shadows are sampled from this map.
            if x.sun_on && (x.res.far_needs_draw(&x.far_vp) || redraw_still || !moving.is_empty()) {
                if let Some(group) = x.res.far_frame_group() {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("sf-render xlight wide cascade"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(depth_only(x.res.far_view())),
                        ..Default::default()
                    });
                    done.far_draws = self.draw_casters(
                        &mut pass,
                        scene,
                        &instance_buffer,
                        &xfar_runs,
                        xfar_base,
                        figure_draws,
                        group,
                        true,
                    );
                    if let (true, Some(effects)) = (effect_casters, &self.effects) {
                        done.far_draws += effects.draw_far_shadow(&mut pass);
                    }
                    x.res.far_drawn(x.far_vp);
                }
            }
            mark(&mut encoder, "xlight_far");
            if x.slots.iter().any(Option::is_some) {
                let side = x.res.face_side();
                let terrain_depth = self.pipes.extreme.get().map(|p| &p.terrain_depth);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render xlight point maps"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(depth_only(x.res.atlas_view())),
                    ..Default::default()
                });
                for (k, (base, runs)) in face_draws.iter().enumerate() {
                    let (slot, face) = (k / 6, k % 6);
                    let (Some(Some(light)), Some(group)) =
                        (x.slots.get(slot), x.res.frame_group(1 + k))
                    else {
                        continue;
                    };
                    let (left, top) = (face as u32 * side, slot as u32 * side);
                    pass.set_viewport(left as f32, top as f32, side as f32, side as f32, 0.0, 1.0);
                    pass.set_scissor_rect(left, top, side, side);
                    done.point_draws += self.draw_casters(
                        &mut pass,
                        scene,
                        &instance_buffer,
                        runs,
                        *base,
                        figure_draws,
                        group,
                        false,
                    );
                    // The ground casts too (a bank, a step in the cobbles).
                    let (Some(terrain), Some(pipeline)) = (&self.terrain, terrain_depth) else {
                        continue;
                    };
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, &[]);
                    for (n, &node) in terrain_nodes.iter().enumerate() {
                        let Some(Some(gpu_mesh)) =
                            scene.nodes.get(node).and_then(|n| self.meshes.get(n.mesh))
                        else {
                            continue;
                        };
                        let transform = self
                            .node_transforms
                            .get(node)
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        pass.set_vertex_buffer(0, gpu_mesh.vertex.slice(..));
                        pass.set_index_buffer(terrain.index.slice(..), wgpu::IndexFormat::Uint32);
                        let instance = terrain_base + n as u32;
                        for chunk in &terrain.chunks {
                            let (lo, hi) = transform_box(&transform, chunk.lo, chunk.hi);
                            if box_distance(Vec3::from_array(light.pos), lo, hi) > light.far {
                                continue;
                            }
                            let centre = (lo + hi).scale(0.5);
                            let radius = (hi - lo).length() * 0.5;
                            let mask =
                                crate::xlight::faces_touched(light.pos, light.far, centre, radius);
                            if mask & (1 << face) == 0 {
                                continue;
                            }
                            pass.draw_indexed(
                                chunk.first..chunk.first + chunk.count,
                                0,
                                instance..instance + 1,
                            );
                            done.point_draws += 1;
                        }
                    }
                }
            }
            mark(&mut encoder, "xlight_points");
            crate::xlight::record(done);
        }

        // Lighting Extreme's occlusion and bounce (`crate::xscreen`,
        // RENDER-01-R35-xlight35-4/-5): the solid scene's depth, ground included, then the
        // compute passes the world shaders read from.
        if let Some(x) = &extreme {
            let screen = x.res.screen();
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render xscreen depth prepass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: screen.depth_view(),
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(self.ao.depth_pipeline());
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_vertex_buffer(1, instance_buffer.slice(..));
                self.draw_solid_depth(&mut pass, scene, &solid_runs, solid_base, true);
                if let Some(terrain) = &self.terrain {
                    for (n, &node) in terrain_nodes.iter().enumerate() {
                        let Some(Some(gpu_mesh)) =
                            scene.nodes.get(node).and_then(|n| self.meshes.get(n.mesh))
                        else {
                            continue;
                        };
                        let transform = self
                            .node_transforms
                            .get(node)
                            .copied()
                            .unwrap_or(Mat4::IDENTITY);
                        pass.set_vertex_buffer(0, gpu_mesh.vertex.slice(..));
                        pass.set_index_buffer(terrain.index.slice(..), wgpu::IndexFormat::Uint32);
                        let instance = terrain_base + n as u32;
                        for chunk in &terrain.chunks {
                            let (lo, hi) = transform_box(&transform, chunk.lo, chunk.hi);
                            if !sphere_inside(
                                &planes,
                                (lo + hi).scale(0.5),
                                (hi - lo).length() * 0.5,
                            ) {
                                continue;
                            }
                            pass.draw_indexed(
                                chunk.first..chunk.first + chunk.count,
                                0,
                                instance..instance + 1,
                            );
                        }
                    }
                }
            }
            mark(&mut encoder, "xlight_depth");
            screen.encode(
                queue,
                &mut encoder,
                &camera,
                [camera.near, camera.far, 1.0 / tan_v, aspect],
                &view_projection,
                &x.volume,
                // A pinned clock is a fixed-clock run (the scenario harness): the eye takes its
                // target at once (a step past `xscreen::SNAP_SECONDS`). Following it by a time
                // constant makes the exposure remember how many frames were drawn while the
                // scene loaded, which a wall-time upload budget changes between two runs
                // (monfx_r70: one level on the flames); a live run measures its frame time.
                self.clock
                    .filter(|c| c.is_finite())
                    .map(|_| crate::xscreen::SNAP_SECONDS),
                &x.far_vp,
                &x.near_vp,
                [
                    crate::xlight::near_half_width(self.shadow_distance()),
                    self.sun_box_radius(),
                ],
            );
            mark(&mut encoder, "xlight_screen");
        }

        // The screen-space ambient occlusion (lane visao31): a depth-only prepass of the solid
        // scene at half size, then the resolve the objects' shaders read while they draw. It must
        // come before the main pass, and it only runs while the setting is on.
        if crate::quality::ao() {
            if let Some(ao_depth) = self.ao.depth_target(device, width, height) {
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("sf-render ao depth prepass"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &ao_depth,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(self.ao.depth_pipeline());
                    pass.set_bind_group(0, &self.frame_bind_group, &[]);
                    pass.set_vertex_buffer(1, instance_buffer.slice(..));
                    let ao_draws = self.draw_solid_depth(&mut pass, scene, visible_runs, 0, false);
                    AO_DRAWS.store(ao_draws, Ordering::Relaxed);
                }
                self.ao.encode(
                    device,
                    queue,
                    &mut encoder,
                    &ao_depth,
                    (camera.near, camera.far, 1.0 / tan_v, aspect),
                    &camera,
                    ((width / 2).max(1), (height / 2).max(1)),
                );
            }
            mark(&mut encoder, "ao");
        }

        // The fog of war veil (FOG-01): while it draws, the scene resolves into the veil's own
        // target and the veil's screen pass writes the frame (`crate::fogveil`).
        // `OPENFORCE_NO_VEIL` leaves it out (a measuring aid like `OPENFORCE_GODRAYS`).
        let veil = if no_veil() {
            None
        } else {
            self.fog_veil.prepare(
                device,
                queue,
                &mut encoder,
                view_projection,
                camera.eye,
                (width, height),
                self.sim,
                (frame.fog_colour[3] >= 0.5).then_some(crate::fogveil::DistanceFog {
                    curve: frame.fog_a,
                    end: frame.fog_b[0],
                    colour: [
                        frame.fog_colour[0],
                        frame.fog_colour[1],
                        frame.fog_colour[2],
                    ],
                }),
                veil_light,
            )
        };
        let msaa = self.msaa_targets(device, width, height);
        let (colour_view, resolve, depth_view, scene_copy, scene_depth) = match &msaa {
            Some((Some(colour), msaa_depth, copy, depth_copy)) => (
                colour,
                Some(veil.as_ref().map_or(target, |v| v.scene_target())),
                msaa_depth,
                copy.as_ref(),
                depth_copy.as_ref(),
            ),
            // A single-sample frame draws into the veil's own colour and depth targets, which
            // the veil's pass then reads.
            _ => match &veil {
                Some(v) => (
                    v.scene_target(),
                    None,
                    v.depth_target().unwrap_or(depth),
                    None,
                    None,
                ),
                None => (target, None, depth, None, None),
            },
        };
        // The volumetric deck (lane clouds-r46, CLOUD-1): the march runs before the main pass
        // from this frame's camera and reads no scene depth, and the composite blends it over
        // the sky in the main pass. The deck's own coverage and drift are the weather's.
        // The original sky has no deck at all (the owner's decision of 11-08, RENDER-03-22): the
        // classic dome draws its own cloud layer and nothing marches over it.
        let clouds_drawn = self
            .clouds
            .as_ref()
            .filter(|_| modern_deck(sky_on, crate::classic::classic()));
        // The depth view the deck's passes bind: the water's resolve (a linear distance). Only
        // the composite's debug view reads it (OPENFORCE_CLOUDS_DEBUG); the look reads none.
        let cloud_depth: Option<&wgpu::TextureView> = scene_depth;
        if let Some(clouds) = clouds_drawn {
            clouds.write_uniform(queue, frame.cloud_deck[3] > 0.5, camera.far);
        }
        let mut clear = if self.light.angle.is_some() {
            // The f64 form of `math::DISPLAY_GAMMA`, written out: widening the f32 constant
            // gives 2.2000000477 and moves the clear colour.
            let c = self.light.fog_colour.map(|v| f64::from(v).powf(2.2));
            wgpu::Color {
                r: c[0],
                g: c[1],
                b: c[2],
                a: 1.0,
            }
        } else {
            wgpu::Color {
                r: 0.05,
                g: 0.06,
                b: 0.09,
                a: 1.0,
            }
        };
        // A preview draws the figure on nothing, so the screen art shows behind it.
        clear.a = f64::from(self.clear_alpha);
        // The water moves (its compute passes) before anything samples it.
        if !water_draws.is_empty() {
            self.water.encode(&mut encoder);
        }
        mark(&mut encoder, "water_sim");
        // The planar reflection (ours, RENDER-01-23): the scene mirrored about the water plane
        // into a half-resolution colour target, drawn before the water samples it. Water2 skips
        // the pass when the camera is far above the sea (the near gate zeroes the mirror's mix
        // there; the sea holds the shipped distant look); a lake's plane keeps the pass.
        let mirror_pass_on = self
            .water
            .mirror_pass_wanted(camera.eye.y, reflection_level)
            // The reflection's handover by camera pitch (RENDER-01-33): tilted past the
            // handover's end the mirror's weight is zero everywhere, so the pass draws
            // nothing and is skipped; a lake's plane keeps the pass at every tilt.
            && self.water.reflection_handover_open(&camera);
        // The part of the mirror target the water can read (PERF-01-GPU-61): the water's own
        // screen rectangle grown by the shader's greatest lookup shift, in target pixels. With
        // no water in the view's frustum nothing reads the mirror, so the pass is skipped
        // instead of scissored to one pixel: its clear and its draws then cost nothing
        // (PERF-01-WATER-16).
        let mirror_rect = if !water_draws.is_empty()
            && reflection_view_projection.is_some()
            && mirror_pass_on
            && mirror_scissor_on()
        {
            let drive = if self.world_light && self.light.angle.is_some() {
                self.weather.frame().water
            } else {
                crate::fluid::WaterDrive::shipped()
            };
            let reach = crate::fluid::gpu::REFLECTION_DISTORTION * drive.mirror.max(0.0);
            // The shader's own bound on how far the ripple can carry the lookup, as a share of
            // the reach; the shader clamps itself to the same number (`mirror_point`).
            let bound = crate::fluid::gpu::mirror_displacement_bound(&drive);
            self.mirror_scissor(
                &view_projection,
                camera.eye,
                reach,
                bound,
                reflection_target_size(width, height),
            )
        } else {
            MirrorScissor::Whole
        };
        if mirror_log() {
            log_mirror(mirror_rect, reflection_target_size(width, height));
        }
        let mirror_pass_on = mirror_pass_on && mirror_rect != MirrorScissor::NoWater;
        let reflection_targets =
            if !water_draws.is_empty() && reflection_view_projection.is_some() && mirror_pass_on {
                self.reflection_targets(
                    device,
                    width,
                    height,
                    sea_mirror_veiled(veil.is_some(), reflection_level),
                )
            } else {
                None
            };
        if let (Some((mirror_colour, mirror_depth)), Some(vp), Some(eye_r)) = (
            reflection_targets.as_ref(),
            reflection_view_projection,
            reflection_eye,
        ) {
            let mirror_planes = frustum_planes(&vp);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render reflection pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: mirror_colour,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: mirror_depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if let MirrorScissor::Rect(x, y, w, h) = mirror_rect {
                pass.set_scissor_rect(x, y, w, h);
            }
            pass.set_bind_group(0, &self.reflection_group, &[]);
            pass.set_bind_group(2, &self.shadow_bind_group, &[]);
            pass.set_vertex_buffer(1, instance_buffer.slice(..));
            if sky_on {
                pass.set_pipeline(&self.reflection_sky);
                pass.set_bind_group(1, &self.sky.bind_group, &[self.sky.reflection_offset()]);
                pass.draw(0..3, 0..1);
                stats.reflection_draws += 1;
            }
            if let Some(terrain) = &self.terrain {
                for (k, &node) in terrain_nodes.iter().enumerate() {
                    let Some(Some(gpu_mesh)) =
                        scene.nodes.get(node).and_then(|n| self.meshes.get(n.mesh))
                    else {
                        continue;
                    };
                    let transform = self
                        .node_transforms
                        .get(node)
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    let runs = &mut *terrain_runs;
                    runs.clear();
                    for chunk in &terrain.chunks {
                        let (lo, hi) = transform_box(&transform, chunk.lo, chunk.hi);
                        if box_distance(eye_r, lo, hi) > reach
                            || !box_inside(&mirror_planes, lo, hi)
                        {
                            continue;
                        }
                        let (first, last) = (chunk.first, chunk.first + chunk.count);
                        match runs.last_mut() {
                            Some(run) if run.1 == first => run.1 = last,
                            _ => runs.push((first, last)),
                        }
                    }
                    if runs.is_empty() {
                        continue;
                    }
                    pass.set_pipeline(&self.reflection_terrain);
                    pass.set_vertex_buffer(0, gpu_mesh.vertex.slice(..));
                    pass.set_index_buffer(terrain.index.slice(..), wgpu::IndexFormat::Uint32);
                    pass.set_bind_group(1, &terrain.bind_group, &[]);
                    let instance = terrain_base + k as u32;
                    for (first, last) in runs.iter().copied() {
                        pass.draw_indexed(first..last, 0, instance..instance + 1);
                        stats.reflection_draws += 1;
                        stats.reflection_triangles += u64::from(last - first) / 3;
                    }
                }
            }
            let mut bound_buffers: Option<usize> = None;
            let mut piped = false;
            for &(mesh_index, start, count) in reflection_runs.iter() {
                let (Some(Some(gpu_mesh)), Some(mesh)) =
                    (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
                else {
                    continue;
                };
                for submesh in &mesh.submeshes {
                    if self.blend_of(submesh.material) != Blend::Opaque {
                        continue;
                    }
                    let Some(bind_group) = self.materials.get(submesh.material) else {
                        continue;
                    };
                    if !piped {
                        pass.set_pipeline(&self.reflection_object);
                        piped = true;
                    }
                    gpu_mesh.bind(&mut pass, mesh_index, &mut bound_buffers);
                    pass.set_bind_group(1, bind_group, &[]);
                    let first = submesh.first_index as u32;
                    let last = first.saturating_add(submesh.index_count as u32);
                    let from = reflection_base + start;
                    let (indices, base) = gpu_mesh.draw_args(first, last);
                    pass.draw_indexed(indices, base, from..from + count);
                    stats.reflection_draws += 1;
                    stats.reflection_triangles += u64::from(last - first) / 3 * u64::from(count);
                }
            }
            // The black sheets after the opaque blocks (hdplants27, ours).
            let mut piped = false;
            for &(mesh_index, start, count) in reflection_runs.iter() {
                let (Some(Some(gpu_mesh)), Some(mesh)) =
                    (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
                else {
                    continue;
                };
                for submesh in &mesh.submeshes {
                    let sheet = scene
                        .materials
                        .get(submesh.material)
                        .is_some_and(|m| m.coverage_sheet);
                    if self.blend_of(submesh.material) == Blend::Opaque
                        || !sheet
                        || !self.casts(submesh.material)
                    {
                        continue;
                    }
                    let Some(bind_group) = self.materials.get(submesh.material) else {
                        continue;
                    };
                    if !piped {
                        pass.set_pipeline(&self.reflection_sheet);
                        piped = true;
                    }
                    gpu_mesh.bind(&mut pass, mesh_index, &mut bound_buffers);
                    pass.set_bind_group(1, bind_group, &[]);
                    let first = submesh.first_index as u32;
                    let last = first.saturating_add(submesh.index_count as u32);
                    let from = reflection_base + start;
                    let (indices, base) = gpu_mesh.draw_args(first, last);
                    pass.draw_indexed(indices, base, from..from + count);
                    stats.reflection_draws += 1;
                    stats.reflection_triangles += u64::from(last - first) / 3 * u64::from(count);
                    stats.reflection_sheets += 1;
                }
            }
            stats.reflection_used = 1;
        }
        mark(&mut encoder, "reflection");
        // The volumetric deck's march and upsample (RENDER-11-01, CLOUD-1): before the main pass,
        // from this frame's camera, so the composite inside that pass blends the deck of the
        // frame it draws. It used to run after the main pass, which left the composite one
        // frame behind the camera and the march cut by the previous frame's silhouettes: every
        // turn of the view dragged a cloud-free ghost of the trees and hills across the sky.
        // The march reads no scene depth (the draw order hides the deck behind everything).
        if let (Some(clouds), Some(depth)) = (&clouds_drawn, cloud_depth) {
            clouds.encode(device, &mut encoder, &self.frame_bind_group, depth);
        }
        mark(&mut encoder, "clouds");
        // The sea's mirror under the fog of war's veil (FOG-01-VEIL-1): the sea's own
        // pixels pass the veil untouched, so what they mirror takes it here, or a cliff the
        // veil darkens would show its lit texture in the water. A lake's water is fogged as a
        // whole by the frame's own pass, so its mirror stays as it was drawn.
        let veiled_mirror = match (
            &veil,
            reflection_targets.as_ref(),
            reflection_view_projection.zip(reflection_eye),
            reflection_level,
        ) {
            (Some(veil), Some((colour, depth)), Some((vp, eye_r)), Some(level))
                if sea_mirror_veiled(true, Some(level)) =>
            {
                self.fog_veil.veil_mirror(
                    veil,
                    device,
                    queue,
                    &mut encoder,
                    vp,
                    eye_r,
                    colour,
                    depth,
                    reflection_target_size(width, height),
                    match mirror_rect {
                        MirrorScissor::Rect(x, y, w, h) => Some((x, y, w, h)),
                        _ => None,
                    },
                )
            }
            _ => None,
        };
        // Which texture the water reads: the target of this epoch, or its veiled copy.
        let reflection_id = self
            .reflection_targets
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|t| t.epoch))
            .unwrap_or(0)
            * 2
            + u64::from(veiled_mirror.is_some());
        let reflection_view = veiled_mirror.or_else(|| {
            reflection_targets
                .as_ref()
                .map(|(colour, _)| colour.clone())
        });
        // With the refraction the opaque pass is resolved apart (the water samples it) and the
        // water and the rest drawn in a second pass over the kept multisampled targets.
        let water_split = !water_draws.is_empty() && self.water.refracts() && scene_copy.is_some();
        // A refractive material in view needs the same split.
        let refracting = self.refract.as_ref().filter(|r| {
            other_draws.iter().any(|&(_, i, s)| {
                scene
                    .nodes
                    .get(i)
                    .and_then(|n| scene.meshes.get(n.mesh))
                    .and_then(|m| m.submeshes.get(s))
                    .is_some_and(|sm| r.holds(sm.material))
            })
        });
        let refracting = refracting.zip(scene_copy);
        let split = water_split || refracting.is_some();
        // The effects' gamma-space add (EFFECT-02-06) runs after the scene's last pass and reads
        // its multisampled colour and depth, so that pass keeps them.
        let adds = resolve.is_some()
            && self
                .effects
                .as_ref()
                .is_some_and(crate::effects::EffectRenderer::adds_after_pass);
        let water_group = (!water_draws.is_empty()).then(|| {
            self.water.render_group(
                device,
                scene_copy
                    .filter(|_| water_split)
                    .map(|v| (v, (width, height))),
                reflection_view.as_ref(),
                reflection_view
                    .as_ref()
                    .map(|_| reflection_target_size(width, height)),
                reflection_id,
                scene_depth.filter(|_| water_split),
            )
        });
        // The world's pipelines and shadow group of the frame's level.
        let wide = extreme
            .as_ref()
            .and_then(|x| Some((self.pipes.extreme.get()?, x.res.bind_group())));
        let object_pipelines: &[wgpu::RenderPipeline] =
            wide.map_or(&self.pipelines, |(p, _)| &p.material);
        let world_terrain = wide.map_or(&self.terrain_pipeline, |(p, _)| &p.terrain);
        let world_group = wide.map_or(&self.shadow_bind_group, |(_, g)| g);
        let wide_objects = wide.map(|(p, g)| (p.material.as_slice(), g));
        // Lighting Extreme grades the linear picture and bounces its opaque surfaces
        // (`crate::xscreen`): the pass breaks after them, before anything blended.
        let graded = extreme
            .as_ref()
            .filter(|_| self.target_format == wgpu::TextureFormat::Rgba16Float);
        let opaque_source = graded
            .filter(|_| resolve.is_some())
            .map(|x| x.res.screen().source(device, width, height));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: colour_view,
                    resolve_target: match &opaque_source {
                        Some(source) => Some(source),
                        None if split => scene_copy,
                        None => resolve,
                    },
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: if resolve.is_some() && !split && !adds && graded.is_none() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(2, world_group, &[]);
            pass.set_vertex_buffer(1, instance_buffer.slice(..));
            // The sky behind everything, for a world with a clock.
            if sky_on {
                pass.set_pipeline(&self.sky_pipeline);
                pass.set_bind_group(1, &self.sky.bind_group, &[0]);
                pass.draw(0..3, 0..1);
                stats.draws += 1;
            }
            // The volumetric deck over the sky, under the sun and the moon (lane clouds-r46):
            // the march ran before this pass, the composite blends its light here.
            if sky_on {
                if let (Some(clouds), Some(depth)) = (&clouds_drawn, cloud_depth) {
                    clouds.draw(device, &mut pass, depth);
                    stats.draws += 1;
                }
            }
            // The terrain, square by square; neighbouring squares in view go in one draw. With
            // the shine-through silhouettes on (shine-r60) the terrain is drawn after the
            // objects and the silhouettes, so the stored depth the silhouettes test against holds
            // the non-living objects only: a hill never lets a figure shine through it.
            let shine = !self.silhouette_nodes.is_empty();
            macro_rules! draw_terrain {
                () => {{
                    if let Some(terrain) = &self.terrain {
                        pass.set_pipeline(world_terrain);
                        pass.set_bind_group(1, &terrain.bind_group, &[]);
                        for (k, &i) in terrain_nodes.iter().enumerate() {
                            let Some(Some(gpu_mesh)) =
                                scene.nodes.get(i).and_then(|n| self.meshes.get(n.mesh))
                            else {
                                continue;
                            };
                            let transform = self
                                .node_transforms
                                .get(i)
                                .copied()
                                .unwrap_or(Mat4::IDENTITY);
                            pass.set_vertex_buffer(0, gpu_mesh.vertex.slice(..));
                            pass.set_index_buffer(
                                terrain.index.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            let instance = terrain_base + k as u32;
                            let runs = &mut *terrain_runs;
                            runs.clear();
                            for chunk in &terrain.chunks {
                                let (lo, hi) = transform_box(&transform, chunk.lo, chunk.hi);
                                if box_distance(eye, lo, hi) > reach || !box_inside(&planes, lo, hi)
                                {
                                    continue;
                                }
                                stats.terrain_chunks += 1;
                                let (first, last) = (chunk.first, chunk.first + chunk.count);
                                match runs.last_mut() {
                                    Some(run) if run.1 == first => run.1 = last,
                                    _ => runs.push((first, last)),
                                }
                            }
                            for (first, last) in runs.iter().copied() {
                                pass.draw_indexed(first..last, 0, instance..instance + 1);
                                stats.draws += 1;
                                stats.triangles += u64::from(last - first) / 3;
                            }
                        }
                    }
                    if let Some(t) = timer {
                        t.mark_in_pass(&mut pass, "main_terrain");
                    }
                }};
            }
            // Without the silhouettes the terrain goes last of the opaque things (PERF-01-GPU-61):
            // the ground behind a building, a tree or a figure fails the depth test before its
            // costly shader runs. `OPENFORCE_TERRAIN_LATE=0` draws it first, as before.
            let terrain_last = !shine && terrain_late();
            if !shine && !terrain_last {
                draw_terrain!();
            }
            // The opaque submeshes, one draw per submesh of each mesh in view.
            let mut current: Option<usize> = None;
            let mut bound_buffers: Option<usize> = None;
            // The figures' submeshes, drawn after the others and grouped by material below.
            figure_draws.clear();
            // The partly faded figures' submeshes with their squared distance to the eye
            // (RENDER-06-XRAY-02): drawn last of the figures, blended, farthest first.
            let mut fading_draws: Vec<(f32, FigureDraw)> = Vec::new();
            let mut covered_sheets = 0u32;
            let (mut culled_draws, mut two_sided_draws) = (0u32, 0u32);
            for &(mesh_index, start, count) in visible_runs.iter() {
                let (Some(Some(gpu_mesh)), Some(mesh)) =
                    (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
                else {
                    continue;
                };
                for submesh in &mesh.submeshes {
                    let blend = self.blend_of(submesh.material);
                    let sheet = self.is_sheet(submesh.material);
                    if blend != Blend::Opaque && !sheet {
                        continue;
                    }
                    let Some(bind_group) = self.materials.get(submesh.material) else {
                        continue;
                    };
                    let wanted = self.main_pipeline(submesh.material);
                    if wanted >= PIPELINE_SET {
                        culled_draws += 1;
                    } else {
                        two_sided_draws += 1;
                    }
                    if current != Some(wanted) {
                        stats.pipeline_changes += 1;
                    }
                    if gpu_mesh.arena != 0 {
                        let draw = |pipeline, start, count| FigureDraw {
                            pipeline,
                            material: submesh.material,
                            mesh: mesh_index,
                            start,
                            count,
                            first: submesh.first_index as u32,
                            index_count: submesh.index_count as u32,
                        };
                        let instances = stream
                            .get(start as usize..(start + count) as usize)
                            .unwrap_or_default();
                        if !instances.iter().any(is_fading) {
                            figure_draws.push(draw(wanted, start, count));
                            continue;
                        }
                        for (k, instance) in instances.iter().enumerate() {
                            let at = start + k as u32;
                            if is_fading(instance) && !sheet {
                                let culled = usize::from(wanted >= PIPELINE_SET);
                                let [x, y, z, _] = instance.model[3];
                                let away = Vec3::new(x, y, z) - eye;
                                fading_draws
                                    .push((away.dot(away), draw(FADE_PIPELINE + culled, at, 1)));
                            } else {
                                figure_draws.push(draw(wanted, at, 1));
                            }
                        }
                        continue;
                    }
                    if current != Some(wanted) {
                        if let Some(p) = object_pipelines.get(wanted) {
                            pass.set_pipeline(p);
                        }
                        current = Some(wanted);
                    }
                    gpu_mesh.bind(&mut pass, mesh_index, &mut bound_buffers);
                    pass.set_bind_group(1, bind_group, &[]);
                    let first = submesh.first_index as u32;
                    let last = first.saturating_add(submesh.index_count as u32);
                    let (indices, base) = gpu_mesh.draw_args(first, last);
                    pass.draw_indexed(indices, base, start..start + count);
                    stats.draws += 1;
                    stats.triangles += u64::from(last - first) / 3 * u64::from(count);
                    covered_sheets += u32::from(sheet);
                }
            }
            SHEETS_COVERED.store(covered_sheets, Ordering::Relaxed);
            CULL_DRAWS.store(culled_draws, Ordering::Relaxed);
            TWO_SIDED_DRAWS.store(two_sided_draws, Ordering::Relaxed);
            if let Some(t) = timer {
                t.mark_in_pass(&mut pass, "main_objects");
            }
            // The units' faint silhouettes (ours, UI-01; shine-r60): drawn after the non-living
            // objects and BEFORE the terrain and the figures, testing greater depth. The depth
            // then holds only buildings, plants and other objects, so exactly the parts such an
            // object hides take the tint; another figure or the landscape in front never does.
            // The figures and the terrain drawn after cover the tint wherever they are nearer.
            if shine {
                pass.set_pipeline(&self.silhouette_pipeline);
                let mut sil_buffers: Option<usize> = None;
                for (k, &(node, _)) in self
                    .silhouette_nodes
                    .iter()
                    .filter(|(i, _)| scene.is_visible(*i))
                    .enumerate()
                {
                    let Some(n) = scene.nodes.get(node) else {
                        continue;
                    };
                    let Some(Some(gpu_mesh)) = self.meshes.get(n.mesh) else {
                        continue;
                    };
                    let Some(mesh) = scene.meshes.get(n.mesh) else {
                        continue;
                    };
                    let instance = silhouette_base + k as u32;
                    gpu_mesh.bind(&mut pass, n.mesh, &mut sil_buffers);
                    for submesh in &mesh.submeshes {
                        let Some(bind_group) = self.materials.get(submesh.material) else {
                            continue;
                        };
                        pass.set_bind_group(1, bind_group, &[]);
                        let first = submesh.first_index as u32;
                        let last = first.saturating_add(submesh.index_count as u32);
                        let (indices, base) = gpu_mesh.draw_args(first, last);
                        pass.draw_indexed(indices, base, instance..instance + 1);
                        stats.draws += 1;
                    }
                }
                draw_terrain!();
                // The pipeline and the buffers changed under the figures' bookkeeping.
                current = None;
                bound_buffers = None;
            }
            // The figures: one binding of the shared buffers, one material bind group for all
            // the figures that wear it, and a draw each (opaque and depth-tested: the order
            // among them does not change a picture).
            figure_draws.sort_by_key(|d| (d.pipeline, d.material));
            let mut group: Option<usize> = None;
            for d in figure_draws.iter() {
                let (Some(Some(gpu_mesh)), Some(bind_group)) =
                    (self.meshes.get(d.mesh), self.materials.get(d.material))
                else {
                    continue;
                };
                if current != Some(d.pipeline) {
                    if let Some(p) = object_pipelines.get(d.pipeline) {
                        pass.set_pipeline(p);
                    }
                    current = Some(d.pipeline);
                }
                gpu_mesh.bind(&mut pass, d.mesh, &mut bound_buffers);
                if group != Some(d.material) {
                    pass.set_bind_group(1, bind_group, &[]);
                    group = Some(d.material);
                }
                let last = d.first.saturating_add(d.index_count);
                let (indices, base) = gpu_mesh.draw_args(d.first, last);
                pass.draw_indexed(indices, base, d.start..d.start + d.count);
                stats.draws += 1;
                stats.triangles += u64::from(last - d.first) / 3 * u64::from(d.count);
            }
            if terrain_last {
                draw_terrain!();
                bound_buffers = None;
            }
            // The traces multiply the finished ground (TRACES-01-5): over the terrain, under
            // every blended thing - the buildings' decals, the rings, the water, the fog veil.
            let (draws, triangles) = self.ground_marks.draw(&mut pass, &self.frame_bind_group);
            if draws > 0 {
                stats.draws += draws;
                stats.triangles += triangles;
                bound_buffers = None;
            }
            // The fading figures over the finished opaque picture, back to front; they write
            // depth, so a body never blends with its own far side.
            fading_draws.sort_by(|a, b| b.0.total_cmp(&a.0));
            if !fading_draws.is_empty() {
                // The terrain bound its own vertex buffer and material group.
                pass.set_vertex_buffer(1, instance_buffer.slice(..));
                bound_buffers = None;
            }
            for (_, d) in &fading_draws {
                let (Some(Some(gpu_mesh)), Some(bind_group), Some(pipeline)) = (
                    self.meshes.get(d.mesh),
                    self.materials.get(d.material),
                    object_pipelines.get(d.pipeline),
                ) else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                gpu_mesh.bind(&mut pass, d.mesh, &mut bound_buffers);
                pass.set_bind_group(1, bind_group, &[]);
                let last = d.first.saturating_add(d.index_count);
                let (indices, base) = gpu_mesh.draw_args(d.first, last);
                pass.draw_indexed(indices, base, d.start..d.start + d.count);
                stats.draws += 1;
                stats.triangles += u64::from(last - d.first) / 3 * u64::from(d.count);
            }
            if let Some(t) = timer {
                t.mark_in_pass(&mut pass, "main_figures");
            }
            // The opaque surfaces are drawn: keep them for the bounce, then go on in a second
            // pass over the same targets.
            if let Some(x) = graded {
                drop(pass);
                x.res.screen().keep(
                    device,
                    &mut encoder,
                    opaque_source.as_ref().unwrap_or(colour_view),
                    &self.frame_bind_group,
                    |mask| {
                        mask.set_vertex_buffer(1, instance_buffer.slice(..));
                        let mut buffers: Option<usize> = None;
                        for (k, &(node, _)) in self
                            .silhouette_nodes
                            .iter()
                            .filter(|(i, _)| scene.is_visible(*i))
                            .enumerate()
                        {
                            let Some(n) = scene.nodes.get(node) else {
                                continue;
                            };
                            let (Some(Some(gpu_mesh)), Some(mesh)) =
                                (self.meshes.get(n.mesh), scene.meshes.get(n.mesh))
                            else {
                                continue;
                            };
                            let instance = silhouette_base + k as u32;
                            gpu_mesh.bind(mask, n.mesh, &mut buffers);
                            for submesh in &mesh.submeshes {
                                let first = submesh.first_index as u32;
                                let last = first.saturating_add(submesh.index_count as u32);
                                let (indices, base) = gpu_mesh.draw_args(first, last);
                                mask.draw_indexed(indices, base, instance..instance + 1);
                            }
                        }
                    },
                );
                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sf-render pass (over the opaque)"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: colour_view,
                        resolve_target: if split { scene_copy } else { resolve },
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: if resolve.is_some() && !split && !adds {
                                wgpu::StoreOp::Discard
                            } else {
                                wgpu::StoreOp::Store
                            },
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                pass.set_bind_group(2, world_group, &[]);
                pass.set_vertex_buffer(1, instance_buffer.slice(..));
            }
            if let (Some(shafts), true) = (&self.shafts, shafts_on) {
                shafts.draw(&mut pass);
                stats.draws += 1;
            }
            if !split {
                self.draw_translucent(
                    &mut pass,
                    scene,
                    (water_draws, other_draws),
                    slot_of,
                    water_group.as_ref(),
                    None,
                    &mut stats,
                    "main",
                    wide_objects,
                );
            }
            self.draw_weather(&mut pass, &mut stats);
            self.draw_ambient(&mut pass, &mut stats);
        }
        mark(&mut encoder, "main");
        // The opaque depth resolved apart, so the water can fade into the shore instead of
        // ending in a hard seam (ours, RENDER-01-23). A frame with the deck keeps the resolve
        // too: the deck's debug view reads it.
        if water_split || clouds_drawn.is_some() {
            if let Some(scene_depth) = scene_depth {
                self.water.resolve_depth(
                    device,
                    queue,
                    &mut encoder,
                    depth_view,
                    scene_depth,
                    camera.near,
                    camera.far,
                );
            }
        }
        let refract_frame = refracting.map(|(r, copy)| {
            r.encode(
                device,
                &mut encoder,
                copy,
                (width, height),
                &self.texture_views,
                &self.white_view,
            )
        });
        if split {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render pass (water and translucent)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: colour_view,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: if adds {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        // The veil and the effects' add read the depth after this pass, and
                        // Lighting Extreme's light in the air (lane xlight62).
                        store: if veil.is_some() || adds || graded.is_some() {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(2, &self.shadow_bind_group, &[]);
            pass.set_vertex_buffer(1, instance_buffer.slice(..));
            self.draw_translucent(
                &mut pass,
                scene,
                (water_draws, other_draws),
                slot_of,
                water_group.as_ref(),
                refract_frame.as_ref(),
                &mut stats,
                "translucent",
                wide_objects,
            );
            self.draw_weather(&mut pass, &mut stats);
            self.draw_ambient(&mut pass, &mut stats);
        }
        mark(&mut encoder, "translucent");
        // The effects' adding parts, added in gamma space onto the resolved picture (EFFECT-02-06),
        // before the veil reads it.
        if let (true, Some(effects), Some(resolved)) = (adds, &self.effects, resolve) {
            stats.draws += effects.encode_add(
                device,
                &mut encoder,
                (colour_view, depth_view),
                resolved,
                (width, height),
            );
            mark(&mut encoder, "effects_add");
        }
        if let Some(veil) = &veil {
            self.fog_veil
                .composite(veil, device, &mut encoder, depth_view, target);
            stats.draws += 1;
        }
        mark(&mut encoder, "fog_veil");
        // The cautious bloom (lane visao31): only the light above white, added back over the
        // frame's linear target before the present pass maps it. The UI draws after this (onto the
        // surface on the SDR path), so the HUD never blooms.
        // Lighting Extreme's HDR chain draws its own wide bloom instead (`crate::xbloom`).
        let wide_bloom = graded.is_some() && crate::xtune::on(crate::xtune::K::Hdr);
        if let (Some(bloom), false) = (&self.bloom, wide_bloom) {
            if crate::quality::bloom() && self.target_format == wgpu::TextureFormat::Rgba16Float {
                bloom.encode(device, queue, &mut encoder, target, width, height);
                mark(&mut encoder, "bloom");
            }
        }
        // Lighting Extreme's eye and tone curve (`crate::xscreen`, RENDER-01-R35-xlight35-3):
        // on the linear picture only, before the UI.
        if let Some(x) = graded {
            let peak = f32::from_bits(self.display_peak.load(Ordering::Relaxed));
            // The light in the air is taken along the view ray up to the drawn scene's own depth
            // (lane xlight62): the screen image's depth leaves out crowns and swaying plants, and
            // a crown against the sky took the whole ray's air - a lit band over the trees cut off
            // where the ground behind them began. The multisampled depth, or the veil's own; a
            // frame with neither keeps the screen image's.
            let air_depth = if matches!(&msaa, Some((Some(_), ..))) {
                Some((depth_view, true))
            } else if veil.as_ref().and_then(|v| v.depth_target()).is_some() {
                Some((depth_view, false))
            } else {
                None
            };
            x.res.screen().finish(
                device,
                queue,
                &mut encoder,
                target,
                (width, height),
                peak,
                air_depth,
            );
            mark(&mut encoder, "xlight_grade");
        }
        if let Some(t) = timer {
            t.resolve(&mut encoder);
        }
        clock.lap("encode");
        queue.submit(Some(encoder.finish()));
        clock.lap("submit");
        if let Some(x) = graded {
            x.res.screen().report();
        }
        if let Ok(mut last) = self.stats.lock() {
            *last = stats;
        }
        if let Ok(mut last) = self.timings.lock() {
            *last = clock.finish();
        }
    }

    /// The CPU spans of the last [`GpuRenderer::render_to`] (`crate::perf`).
    pub fn last_timings(&self) -> crate::perf::Spans {
        self.timings.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Wait for the last frame and read its GPU pass timings (`OPENFORCE_GPU_PROFILE=1`; empty
    /// when the device has no timestamps). A benchmark's call: it stalls the pipeline.
    pub fn read_gpu_timings(&self, device: &wgpu::Device) -> Vec<(&'static str, f64)> {
        self.gpu_timer
            .as_ref()
            .map(|t| t.read(device))
            .unwrap_or_default()
    }

    /// Draw the translucent submeshes: the water's first (the sea's grid and the lakes' cells,
    /// RENDER-01-15), then the rest back to front, then the visual effects (EFFECT-01-11).
    #[allow(clippy::too_many_arguments)]
    fn draw_translucent(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        (water, others): (&[Translucent], &[Translucent]),
        slot_of: &[u32],
        water_group: Option<&wgpu::BindGroup>,
        refract: Option<&crate::refract::RefractFrame<'_>>,
        stats: &mut RenderStats,
        before_effects: &'static str,
        // The Extreme levels' object pipelines and shadow group; the water and the refraction
        // keep the base ones.
        wide: Option<(&[wgpu::RenderPipeline], &wgpu::BindGroup)>,
    ) {
        pass.set_bind_group(2, &self.shadow_bind_group, &[]);
        let objects: &[wgpu::RenderPipeline] = wide.map_or(&self.pipelines, |(p, _)| p);
        let mut widened = false;
        let lookup = |i: usize, s: usize| {
            let node = scene.nodes.get(i)?;
            let gpu_mesh = self.meshes.get(node.mesh)?.as_ref()?;
            let submesh = scene.meshes.get(node.mesh)?.submeshes.get(s)?;
            let bind_group = self.materials.get(submesh.material)?;
            let slot = *slot_of.get(i).filter(|s| **s != u32::MAX)?;
            Some((gpu_mesh, submesh, bind_group, slot, node.mesh))
        };
        // The effects under the water (the fish deposits) before the surface covers them
        // (render-r66, RENDER-01); the effect pass binds its own group 0, so the frame's is
        // put back for the water and the rest.
        if let Some(n) = self.effects.as_ref().map(|e| e.draw_under_water(pass)) {
            if n > 0 {
                stats.draws += n;
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
            }
        }
        if let Some(group) = water_group {
            for kind in WATER_DRAW_KINDS.iter() {
                kind.store(0, std::sync::atomic::Ordering::Relaxed);
            }
            for &(_, i, s) in water {
                let Some((gpu_mesh, submesh, bind_group, slot, mesh_index)) = lookup(i, s) else {
                    continue;
                };
                let material = scene.materials.get(submesh.material);
                let sea = material.is_some_and(|m| {
                    m.shading == crate::scene::Shading::Water(crate::scene::WaterBody::Sea)
                });
                // A sea that carries its own surface (`Material::water_level`, SF2-RENDER-WATER)
                // draws its submesh's vertices like a lake, in the sea's look; SF1's sea keeps
                // the camera-following grid. Without a level the submesh's own heights are not
                // drawn at all, so it must not fall through to the lake path.
                let sea_body = sea && material.is_some_and(|m| m.water_level.is_some());
                // The lake's second pass draws the same index range again, over the first
                // pass's own depth (RENDER-01-67); the Modern water draws one pass.
                let second = material.is_some_and(|m| {
                    m.shading == crate::scene::Shading::Water(crate::scene::WaterBody::LakeSecond)
                });
                if second && !crate::classic::classic().water {
                    continue;
                }
                // The water binds its own three-entry material group (RENDER-01-R28-matlook-1/2),
                // not the scene material's, so its fragment stage stays under the 16-sampled-
                // texture limit. `lookup` found the main group only for its mesh/submesh/slot;
                // the water group is keyed by the material index here.
                let water_group_of = self
                    .water_material_of
                    .get(submesh.material)
                    .copied()
                    .flatten()
                    .and_then(|k| self.water_materials.get(k))
                    .map(|(g, _)| g);
                if let Some(g) = water_group_of {
                    pass.set_bind_group(1, g, &[]);
                } else {
                    pass.set_bind_group(1, bind_group, &[]);
                }
                let bump = |i: usize| {
                    WATER_DRAW_KINDS
                        .get(i)
                        .map(|c| c.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
                };
                if sea && !sea_body {
                    bump(1);
                    stats.triangles += self.water.draw_sea(pass, group, slot);
                } else {
                    if second {
                        bump(2);
                    } else if sea_body {
                        // The sea body's own surface counts as the sea, not a lake.
                        bump(1);
                    } else {
                        bump(0);
                    }
                    pass.set_pipeline(if second {
                        self.water.lake_second_pipeline()
                    } else if sea_body {
                        self.water.sea_body_pipeline()
                    } else {
                        self.water.lake_pipeline()
                    });
                    pass.set_bind_group(3, group, &[]);
                    gpu_mesh.bind(pass, mesh_index, &mut None);
                    let first = submesh.first_index as u32;
                    let last = first.saturating_add(submesh.index_count as u32);
                    let (indices, base) = gpu_mesh.draw_args(first, last);
                    pass.draw_indexed(indices, base, slot..slot + 1);
                    stats.triangles += u64::from(last - first) / 3;
                }
                stats.draws += 1;
            }
        }
        let mut current: Option<usize> = None;
        let mut bound_buffers: Option<usize> = None;
        for &(_, i, s) in others {
            let Some((gpu_mesh, submesh, bind_group, slot, mesh_index)) = lookup(i, s) else {
                continue;
            };
            let (blend, depth_write) = self.pass_of(submesh.material);
            let cull_back = self
                .material_cull
                .get(submesh.material)
                .copied()
                .unwrap_or(false);
            match refract.map(|r| r.draw_of(submesh.material, cull_back)) {
                // A pane of alpha 0 is not drawn (`SF2-RENDER-REFRACT`).
                Some(Err(())) => continue,
                Some(Ok(Some((pipeline, group)))) => {
                    if widened {
                        pass.set_bind_group(2, &self.shadow_bind_group, &[]);
                        widened = false;
                    }
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(3, group, &[]);
                    current = None;
                }
                _ => {
                    if let (Some((_, group)), false) = (wide, widened) {
                        pass.set_bind_group(2, group, &[]);
                        widened = true;
                    }
                    let depth_test = self
                        .material_depth_test
                        .get(submesh.material)
                        .copied()
                        .unwrap_or(true);
                    let wanted = pipeline_for(blend, depth_write, false, cull_back, depth_test);
                    if current != Some(wanted) {
                        if let Some(p) = objects.get(wanted) {
                            pass.set_pipeline(p);
                        }
                        current = Some(wanted);
                    }
                }
            }
            gpu_mesh.bind(pass, mesh_index, &mut bound_buffers);
            pass.set_bind_group(1, bind_group, &[]);
            let first = submesh.first_index as u32;
            let last = first.saturating_add(submesh.index_count as u32);
            let (indices, base) = gpu_mesh.draw_args(first, last);
            pass.draw_indexed(indices, base, slot..slot + 1);
            stats.draws += 1;
            stats.triangles += u64::from(last - first) / 3;
        }
        if widened {
            pass.set_bind_group(2, &self.shadow_bind_group, &[]);
        }
        // The visual effects over everything else (EFFECT-01-11).
        if let Some(effects) = &self.effects {
            if let Some(t) = &self.gpu_timer {
                t.mark_in_pass(pass, before_effects);
            }
            stats.draws += effects.draw(pass);
            if let Some(t) = &self.gpu_timer {
                t.mark_in_pass(pass, "effects");
            }
        }
    }

    /// Draw shadow casters grouped by mesh (`runs` from [`group_by_mesh`], their instances from
    /// `base` on): every caster submesh
    /// ([`caster_materials`]), alpha-tested. The figure draws collect into the
    /// caller's scratch (`figure_draws`, framerate-r45). Returns the draw count.
    /// The solid occluders of `runs` (instances from `base` on) into a bound depth-only pass:
    /// opaque, no hole in the texture (a leaf card's quad would darken the ground around a
    /// tree), no swaying plant, no decal or water. Returns the draw count.
    /// `figure_holes`: a figure's cut-out parts draw too (Lighting Extreme's screen image only).
    fn draw_solid_depth(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        runs: &[(usize, u32, u32)],
        base: u32,
        figure_holes: bool,
    ) -> u32 {
        let mut bound_buffers: Option<usize> = None;
        let mut draws = 0u32;
        for &(mesh_index, start, count) in runs {
            let (Some(Some(gpu_mesh)), Some(mesh)) =
                (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
            else {
                continue;
            };
            if self.mesh_sway.get(mesh_index).copied().unwrap_or(0.0) > 0.0 {
                continue;
            }
            // A figure's cut-out parts (a beard, hair, a face painted on a holed texture) stand
            // in the depth all the same (lane xlight62): they are small and lie on the figure's
            // own surface, and without them the screen image saw the helmet's inside or the body
            // behind a face, which then took that place's occlusion and bounce in blocks.
            let figure = figure_holes && gpu_mesh.arena != 0;
            for submesh in &mesh.submeshes {
                let material = submesh.material;
                if self.blend_of(material) != Blend::Opaque
                    || self.is_sheet(material)
                    || self.material_water.get(material).copied().unwrap_or(false)
                    || self.material_decal.get(material).copied().unwrap_or(false)
                    || (!figure && self.material_holes.get(material).copied().unwrap_or(false))
                {
                    continue;
                }
                gpu_mesh.bind(pass, mesh_index, &mut bound_buffers);
                let first = submesh.first_index as u32;
                let last = first.saturating_add(submesh.index_count as u32);
                let (indices, vertex_base) = gpu_mesh.draw_args(first, last);
                pass.draw_indexed(indices, vertex_base, base + start..base + start + count);
                draws += 1;
            }
        }
        draws
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_casters(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        instances: &wgpu::Buffer,
        runs: &[(usize, u32, u32)],
        base: u32,
        figure_draws: &mut Vec<FigureDraw>,
        // The frame whose `light_vp` is the map drawn into.
        frame_group: &wgpu::BindGroup,
        // The outline shadow pipeline (lane shadowflicker82): Extreme's near cascade only.
        outline: bool,
    ) -> u32 {
        pass.set_pipeline(if outline {
            &self.shadow_pipeline_outline
        } else {
            &self.shadow_pipeline
        });
        pass.set_bind_group(0, frame_group, &[]);
        pass.set_vertex_buffer(1, instances.slice(..));
        let mut draws = 0;
        let mut bound_buffers: Option<usize> = None;
        figure_draws.clear();
        for &(mesh_index, start, count) in runs.iter() {
            let (Some(Some(gpu_mesh)), Some(mesh)) =
                (self.meshes.get(mesh_index), scene.meshes.get(mesh_index))
            else {
                continue;
            };
            for submesh in &mesh.submeshes {
                if !self.casts(submesh.material) {
                    continue;
                }
                let Some(bind_group) = self.materials.get(submesh.material) else {
                    continue;
                };
                let from = base + start;
                if gpu_mesh.arena != 0 {
                    figure_draws.push(FigureDraw {
                        pipeline: 0,
                        material: submesh.material,
                        mesh: mesh_index,
                        start: from,
                        count,
                        first: submesh.first_index as u32,
                        index_count: submesh.index_count as u32,
                    });
                    continue;
                }
                gpu_mesh.bind(pass, mesh_index, &mut bound_buffers);
                pass.set_bind_group(1, bind_group, &[]);
                let first = submesh.first_index as u32;
                let last = first.saturating_add(submesh.index_count as u32);
                let (indices, vertex_base) = gpu_mesh.draw_args(first, last);
                pass.draw_indexed(indices, vertex_base, from..from + count);
                draws += 1;
            }
        }
        // The figures (see the main pass): the shared buffers bound once, a material's bind
        // group once for all the figures that wear it.
        figure_draws.sort_by_key(|d| d.material);
        let mut group: Option<usize> = None;
        for d in figure_draws.iter() {
            let (Some(Some(gpu_mesh)), Some(bind_group)) =
                (self.meshes.get(d.mesh), self.materials.get(d.material))
            else {
                continue;
            };
            gpu_mesh.bind(pass, d.mesh, &mut bound_buffers);
            if group != Some(d.material) {
                pass.set_bind_group(1, bind_group, &[]);
                group = Some(d.material);
            }
            let last = d.first.saturating_add(d.index_count);
            let (indices, vertex_base) = gpu_mesh.draw_args(d.first, last);
            pass.draw_indexed(indices, vertex_base, d.start..d.start + d.count);
            draws += 1;
        }
        draws
    }

    /// Render offscreen and read the frame back into host memory.
    #[allow(clippy::too_many_arguments)]
    pub fn render_offscreen(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> R<Frame> {
        if width == 0 || height == 0 {
            return Err(err(ErrorKind::Limit, "capture size must be non-zero"));
        }
        if scene.nodes.len() != self.node_count {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the backend was built for {} nodes but the scene has {}; render the scene the \
                     backend was created from",
                    self.node_count,
                    scene.nodes.len()
                ),
            ));
        }
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

        self.render_to(
            device,
            queue,
            scene,
            &target_view,
            &depth_view,
            width,
            height,
        );

        let rgba8 = read_texture_rgba8(device, queue, &target, width, height)?;

        Ok(Frame {
            width,
            height,
            rgba8,
        })
    }

    /// The fog of war veil of the frames drawn from here on (FOG-01): a frame input, set with
    /// the frame it belongs to.
    pub fn set_fog_veil(&mut self, state: &crate::fogveil::VeilState) {
        self.fog_veil.set(state.clone());
    }

    /// Forget every state this renderer built up frame by frame, so its next frame is a fresh
    /// start's: the sky cube's light and cloud time, the fog veil's fade, and the weather's held
    /// light. A warm runner's reset calls it on the scene hand-over
    /// (`docs/TESTING.md`, "Warm runner"): the game it built is a cold start's, and the frame it
    /// draws first must be the one a fresh process' first frame draws.
    pub fn forget_temporal_state(&mut self) {
        self.sky.forget_drawn();
        self.fog_veil.forget();
        // The weather director's own frame-by-frame state: its `last` sim second (which decides
        // the step `dt`), the cloud drift it accumulates along the wind, the layer offset, the
        // wetness and snow cover. A renderer built for a warm reset would otherwise integrate
        // the previous scenario's last second into its first frame - a one-frame jump of the
        // cloud deck, which is exactly the sky difference that kept 14 scenarios cold
        // (docs/TESTING.md, "Warm runner").
        self.weather.forget_frame_state();
        // The light map's sun plane: a renderer built afresh sweeps for its first light and keeps
        // the result its own frame draws. A reset forgets the angle it was swept for (and any
        // sweep in flight), so its first frame sweeps and uses the plane for its own sun instead
        // of the previous scenario's.
        if let Ok(mut swept) = self.swept_angle.lock() {
            *swept = None;
        }
        if let Ok(mut sweep) = self.sweep.lock() {
            *sweep = None;
        }
    }

    /// Show the next frame as settled where a pass eases over frames (the fog veil), for a
    /// capture (PERF-01-104).
    pub fn settle_for_capture(&self) {
        self.fog_veil.settle();
    }

    /// Whether `other` draws the terrain this renderer drew.
    pub(crate) fn same_terrain(&self, other: &GpuRenderer) -> bool {
        self.terrain_key == other.terrain_key && self.terrain_hash == other.terrain_hash
    }

    /// Take over what `old`, the renderer drawing this same map, has built up frame by frame:
    /// the weather's followed wind and drift, the fog veil's fade, the held light and shadow
    /// sun, and the weather clock (PERF-01-105). A same-map reload swaps renderers
    /// while the old one draws the loaded game; started afresh, the new one's picture depended
    /// on which frame the swap came at (and the wind and clouds jumped).
    pub(crate) fn take_over_temporal_state(&mut self, old: &mut GpuRenderer) {
        std::mem::swap(&mut self.weather, &mut old.weather);
        std::mem::swap(&mut self.fog_veil, &mut old.fog_veil);
        self.light = old.light;
        self.lit_day = old.lit_day;
        self.shadow_sun_dir = old.shadow_sun_dir;
        self.live_sun_dir = old.live_sun_dir;
        self.sim = old.sim;
        self.clock = old.clock;
        self.pace_offset = old.pace_offset;
        self.ground_marks.take_over(&mut old.ground_marks);
    }

    /// Take in the frame's ground traces (TRACES-01, ours); `None` leaves them as they stand.
    /// Call it before the frame is drawn.
    pub fn set_ground_marks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Option<&crate::ground_marks::MarkFrame>,
    ) {
        let fields = self.wet_maps.fields();
        // Half covered: thinner snow shows the ground, and a print in it would hang in the grass.
        let snowy = |[x, z]: [f32; 2]| fields.as_ref().is_some_and(|f| f.snow_at(x, z) >= 0.5);
        self.ground_marks.update(device, queue, frame, snowy);
    }

    /// Replace the camera the next render uses (a live view moves it every frame).
    pub fn set_camera(&mut self, camera: crate::camera::Camera) {
        self.camera = camera;
    }

    /// The main pass's clear alpha: 1 (opaque) leaves the screen as it is; 0 renders the scene
    /// on nothing, so a caller can lay it over other art (the character-creation preview).
    pub fn set_clear_alpha(&mut self, alpha: f32) {
        self.clear_alpha = alpha.clamp(0.0, 1.0);
    }

    /// Replace the light the next render uses (the time of day moves the sun).
    pub fn set_light(&mut self, light: SceneLight) {
        self.light = light;
        self.lightmap_params = crate::lighting::lightmap_params(0.5);
        self.lit_day = None;
        self.shadow_sun_dir = None;
        self.live_sun_dir = None;
    }

    /// Where the shadow box's sun stands: the sun of the frame's own day, else the light's.
    fn frame_shadow_sun(&self) -> Vec3 {
        Vec3::from_array(self.shadow_sun_dir.unwrap_or(self.light.sun_dir))
    }

    /// The frame's own sun, unheld (lane shadowflicker82): the near cascade's sun, which is
    /// redrawn into its map every frame and so follows the sun continuously instead of
    /// stepping by [`SHADOW_SUN_STEP_DEGREES`] (the wide box's kept map is what the hold
    /// saves, and it keeps it).
    fn frame_live_sun(&self) -> Vec3 {
        Vec3::from_array(self.live_sun_dir.unwrap_or(self.light.sun_dir))
    }

    /// The light the next render uses.
    pub fn light(&self) -> SceneLight {
        self.light
    }

    /// Follow the game clock (`day`: the fraction of the day since midnight): the sun, the
    /// objects' and the landscape's light, the fog and the sky of the weather in force at
    /// that hour (RENDER-01-05, -10, -11), and a re-sweep of the light map's sun plane once
    /// the sun moved [`SWEEP_STEP_DEGREES`]. The blend lerps the two sides' own key tables —
    /// the shipped `WeatherN` tables where they exist (RENDER-03-14) — and the residual
    /// profiles ride inside each side, so nothing compounds. A scene drawn with the neutral
    /// light (no world clock) is left as it is.
    pub fn set_day_fraction(&mut self, day: f32) {
        if !self.world_light || !day.is_finite() {
            return;
        }
        // The shadow's sun runs with the frame's day; the light, the sky and its cube move a
        // tick of the day at a time, as often as they did when the day came in whole ticks
        // (RENDER-01-71).
        let sun = Vec3::from_array(SceneLight::at_day_fraction(day).0.sun_dir);
        self.live_sun_dir = Some(sun.to_array());
        self.shadow_sun_dir = Some(held_shadow_sun(self.shadow_sun_dir, sun));
        let day = held_light_day(self.lit_day, day);
        self.lit_day = Some(day);
        self.weather.set_day(day);
        let (from, to, t) = self.weather.state().blend(self.sim);
        let climate = self.weather.state().climate();
        let (a, params_a) = crate::weather::light_of(from, climate, day);
        let (b, params_b) = crate::weather::light_of(to, climate, day);
        self.light = crate::lighting::lerp_light(&a, &b, t);
        // The deck's coupling (RENDER-03-18): a thick deck turns the light diffuse; the dev
        // menu's scales stand over everything.
        self.weather.apply_light(&mut self.light);
        crate::devtweak::tweak_light(&mut self.light);
        let params = crate::lighting::lerp_params(&params_a, &params_b, t);
        self.lightmap_params = params;
        if let Some(angle) = self.light.angle {
            self.maybe_sweep(angle, params);
        }
    }

    /// The tick the game's own clock began at, handed before the first [`Self::set_weather_clock`]:
    /// the weather machine starts there, as it did for a game drawn from its first tick, and the
    /// ticks the game ran before its first drawn frame (a fast-forwarded intro) are integrated by
    /// the next call (nondet28). Only the first step of a renderer reads it.
    pub fn set_weather_origin(&mut self, origin: u64) {
        if self.weather.last_step().is_none() {
            self.step_weather_to(origin as f32 * 0.1);
        }
    }

    /// The sim's seconds (the game tick at its fixed 10 Hz): the weather machine's clock —
    /// its picks, the snow cover and the overrides' expiry run on it, so a replay replays
    /// (RENDER-03, ours).
    pub fn set_weather_clock(&mut self, tick: u64) {
        self.set_weather_clock_from(tick, false);
    }

    /// [`Self::set_weather_clock`] for a game that says its clock ran on without a gap since its
    /// last drawn frame (`continuous`): any number of ticks in between are integrated, not
    /// taken as a load's jump.
    pub fn set_weather_clock_from(&mut self, tick: u64, continuous: bool) {
        // A frame that stands several ticks past the last one (a fixed clock at `speed N`, a
        // fast-forward, a hitch) integrates the ticks in between one by one, so the weather,
        // the wind's followers, the cloud drift and the surface wetness are the same however
        // the ticks were split into frames (nondet28). The sim's scheduler is handed only for
        // the frame's own tick, so the ticks in between follow the machine's own state.
        if let Some(last) = self.weather.last_step() {
            let from = (last / 0.1).round() as i64;
            let to = tick as i64;
            if last.is_finite()
                && (last - from as f32 * 0.1).abs() < 1e-3
                && to > from + 1
                && to - from <= if continuous { 20_000 } else { 1200 }
            {
                let held = self.weather.sim_weather();
                self.weather.set_sim_weather(None);
                for t in from + 1..to {
                    let now = t as f32 * 0.1;
                    self.step_weather_to(now);
                }
                self.weather.set_sim_weather(held);
            }
        }
        self.step_weather_to(tick as f32 * 0.1);
    }

    /// One weather step at the sim second `now`, and the surface maps' step with its frame.
    fn step_weather_to(&mut self, now: f32) {
        self.sim = now;
        self.weather
            .step(self.sim, &crate::orchestra::Overrides::current());
        // The surface maps (RENDER-09-02) integrate the director's frame: its rain and snow
        // (the dev menu's densities included), its temperature and its resolved wind. With the
        // setting off or on the original's rules nothing falls on them and they dry.
        let env = self.weather.frame();
        let falls = self.precipitation && env.modern;
        self.wet_maps.advance(
            self.sim,
            if falls { env.mix.rain } else { 0.0 },
            if falls { env.mix.snow } else { 0.0 },
            env.temperature,
            env.wind.speed,
        );
    }

    /// Force the weather kind (RENDER-03, a script's `SetWeather`, the harness's `weather`)
    /// for `hold` sim seconds: the change blends over
    /// [`crate::weather`]' `weather.transition_seconds`, the kind the climate forbids settles to what
    /// it allows, the machine takes back when the hold runs out. A scene without a world
    /// clock cannot weather.
    pub fn set_weather_for(&mut self, kind: crate::weather::WeatherKind, hold: f32) {
        self.set_weather_for_transition(kind, None, hold);
    }

    /// [`Self::set_weather_for`] with the atmosphere setter `0x00879330`'s third argument: a
    /// transition below 1 snaps to the kind instead of blending.
    pub fn set_weather_for_transition(
        &mut self,
        kind: crate::weather::WeatherKind,
        transition: Option<f32>,
        hold: f32,
    ) {
        if !self.world_light {
            return;
        }
        match transition {
            Some(transition) => self
                .weather
                .force_script_transition(kind, self.sim, transition, hold),
            None => self.weather.force_script(kind, self.sim, hold),
        }
    }

    /// Hand the sim's weather scheduler over (RENDER-03-19, chunk `0x2B`): the app passes the
    /// scheduler's slot and the share of its 300-tick ramp each frame, and the base machine
    /// follows it instead of its own picks. `None` (a capture without a world) leaves the
    /// machine's own rule. Read on [`Self::set_weather_clock`]'s step.
    pub fn set_sim_weather(&mut self, weather: Option<(u8, f32)>) {
        if !self.world_light {
            return;
        }
        self.weather.set_sim_weather(weather);
    }

    /// Whether precipitation draws at all (the video setting's "weather effects" row,
    /// RENDER-03-11, ours): off keeps the sky and the light state, the drops stay off.
    pub fn set_precipitation(&mut self, on: bool) {
        self.precipitation = on;
    }

    /// The rain's quality (RENDER-09-11, ours): how many of the drop layers' slots draw.
    pub fn set_rain_quality(&mut self, quality: crate::precip::RainQuality) {
        self.rain_quality = quality;
    }

    /// The rain quality in force.
    pub fn rain_quality(&self) -> crate::precip::RainQuality {
        self.rain_quality
    }

    /// The cloud quality (lane clouds-r46, the video options' "clouds" row): off, low or high.
    /// The march's target follows the divisor; the change applies from the next frame.
    pub fn set_cloud_quality(&mut self, quality: crate::clouds::CloudQuality) {
        self.cloud_quality = quality;
        // The march's size follows the window's, which the first frame sets (a call before any
        // frame keeps the pass's own size).
        if let Some(clouds) = &self.clouds {
            let (width, height) = clouds.size();
            if width > 16 || height > 16 {
                let divisor = clouds.quality().divisor().max(1);
                clouds.set_quality(quality, width * divisor, height * divisor);
            }
        }
    }

    /// The cloud march's target size (the debug line and the budget rig).
    pub fn cloud_march_size(&self) -> Option<(u32, u32)> {
        self.clouds.as_ref().map(crate::clouds::CloudGpu::size)
    }

    /// The cloud quality in force.
    pub fn cloud_quality(&self) -> crate::clouds::CloudQuality {
        self.cloud_quality
    }

    /// The surface maps' wetness, snow cover and standing water at a world point (`x`, `z`
    /// renderer space), for the probes and the scenario log; `None` without a terrain.
    pub fn surface_weather_at(&self, x: f32, z: f32) -> Option<[f32; 3]> {
        let f = self.wet_maps.fields()?;
        Some([f.wetness_at(x, z), f.snow_at(x, z), f.pool_at(x, z)])
    }

    /// The weather kind in force once any transition has settled.
    pub fn weather(&self) -> crate::weather::WeatherKind {
        self.weather.state().kind()
    }

    /// The map's wind schedule (RENDER-04 §12, ours; the probes read it).
    pub fn wind_schedule(&self) -> &crate::wind_schedule::WindSchedule {
        self.weather.schedule()
    }

    /// The weather for the scenario log and the probes (`print weather`): the kind in force,
    /// the frame's rain and snow, the resolved wind, the ground's wetness and snow cover, the
    /// map's climate and its tile shares, and how much snow lies on the map.
    pub fn weather_probe(&self) -> String {
        let env = self.weather.frame();
        let climate = self.weather.state().climate();
        let fields = self.wet_maps.fields();
        let [rain, snow, _] = self.surface_weather_at(0.0, 0.0).unwrap_or([0.0; 3]);
        format!(
            "kind {}, closing {:.2}, rain {:.3}, snow {:.3}, deck {:.0}% at {:.0} u, wind {:.2} u/s at ({:.2},{:.2}), \
             gustiness {:.2}, wetness {:.3}, cover {:.3}, temperature {:.1} C, climate {:?} \
             (snow palette {:.3}), tiles {:?} (lava {:.3}, snow {:.3}), the map's snow {:.3}, \
             its wetness {:.3}, at the origin wet {:.3} snow {:.3}, pools max {:.3} on {:.2}% of \
             the cells, modern {}, precipitation {}",
            self.weather().name(),
            crate::lighting::weather_closing(self.light.oceanfog),
            env.mix.rain,
            env.mix.snow,
            env.mix.deck.coverage,
            env.mix.deck.size,
            env.wind.speed,
            env.wind.direction[0],
            env.wind.direction[1],
            env.gustiness,
            env.wetness,
            env.mix.ground_cover,
            env.temperature,
            climate.class,
            climate.snow_cover,
            self.weather.tiles().class(),
            self.weather.tiles().lava,
            self.weather.tiles().snow,
            fields.map_or(0.0, crate::wetness::Fields::snow_mean),
            fields.map_or(0.0, crate::wetness::Fields::wet_mean),
            rain,
            snow,
            fields.map_or(0.0, |f| f.pool_stats().0),
            fields.map_or(0.0, |f| f.pool_stats().1 * 100.0),
            env.modern,
            self.precipitation,
        )
    }

    /// The weather's rain and snow (RENDER-09-01, [`crate::precip`]): one instanced draw of
    /// every slot into the main pass, depth-tested against the scene, when the frame shows any
    /// and the setting allows it. Nothing without a world clock.
    fn draw_weather(&self, pass: &mut wgpu::RenderPass<'_>, stats: &mut RenderStats) {
        PRECIP_SLOTS.store(0, Ordering::Relaxed);
        PRECIP_DRAWS.store(0, Ordering::Relaxed);
        if !self.world_light || self.light.angle.is_none() || !self.precipitation {
            return;
        }
        let ranges = crate::precip::draw_ranges(&self.weather.frame().mix, self.rain_quality);
        if ranges.is_empty() {
            return;
        }
        // The effects pass leaves its own group 0 on the pass; the pass wants the frame's, and
        // its own group 1 (the water field, the cover, the pass's row).
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, &self.precip.bind_group, &[]);
        pass.set_pipeline(&self.precip.pipeline);
        PRECIP_CLOCK.store((self.seconds() % 3600.0).to_bits(), Ordering::Relaxed);
        for range in ranges {
            let slots = range.end - range.start;
            stats.triangles += u64::from(slots) * 2;
            stats.draws += 1;
            PRECIP_SLOTS.fetch_add(slots, Ordering::Relaxed);
            PRECIP_DRAWS.fetch_add(1, Ordering::Relaxed);
            pass.draw(0..6, range);
        }
    }

    /// The wind's ambient particles (RENDER-04 V-07, [`crate::ambient`]): one instanced draw of
    /// the level's slots into the main pass, depth-tested against the scene. Nothing with the
    /// setting off, and nothing when the frame's gather found no finite eye.
    fn draw_ambient(&self, pass: &mut wgpu::RenderPass<'_>, stats: &mut RenderStats) {
        let slots = AMBIENT_SLOTS.load(Ordering::Relaxed);
        if slots == 0 {
            return;
        }
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, &self.ambient.bind_group, &[]);
        pass.set_pipeline(&self.ambient.pipeline);
        stats.triangles += u64::from(slots) * 2;
        stats.draws += 1;
        AMBIENT_DRAWS.fetch_add(1, Ordering::Relaxed);
        pass.draw(0..6, 0..slots);
    }

    /// The camera's distance to what it looks at (the standard camera's zoom distance, the third
    /// person's distance to the hero): the fog curve begins that far beyond it (RENDER-01-10).
    /// `None` takes the distance to the camera's target.
    pub fn set_fog_shift(&mut self, shift: Option<f32>) {
        self.fog_shift = shift;
    }

    /// The half width of the original's shadow box for the camera mode drawn next
    /// ([`standard_shadow_half`], [`THIRD_PERSON_SHADOW_HALF`]); `None` takes the camera's
    /// target distance plus the standard margin.
    pub fn set_original_shadow_half(&mut self, half_width: Option<f32>) {
        self.original_shadow_half = half_width;
    }

    /// The standard camera's zoom distance this frame (RENDER-01-81): our sun box then
    /// centres that far along the view and its half width follows it, so a close zoom draws the
    /// same 4096 map over less ground (finer texels). `None`: the camera's target distance.
    pub fn set_shadow_focus(&mut self, distance: Option<f32>) {
        self.shadow_focus = distance;
    }

    /// What the last render drew.
    pub fn last_stats(&self) -> RenderStats {
        self.stats.lock().map(|s| *s).unwrap_or_default()
    }

    /// Wait for a light-map re-sweep in flight and upload it (captures that must show the
    /// swept light).
    pub fn finish_sweep(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        for _ in 0..2000 {
            let pending = self.sweep.lock().map(|s| s.is_some()).unwrap_or(false);
            if !pending {
                return;
            }
            self.take_sweep(queue);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    /// Whether a node's change (a moved transform or a toggled visibility) belongs in the kept
    /// shadow map of the still casters, so the map must be redrawn (`RENDER-01-R28-nodevis-1`).
    fn node_moved_dirties_still(&self, i: usize) -> bool {
        let Some(mesh) = self.node_meshes.get(i).copied() else {
            return false;
        };
        let kind = self.node_kinds.get(i).copied().unwrap_or(NodeKind::Object);
        node_still_caster_of(kind, mesh, &self.mesh_casts, &self.mesh_sway)
    }

    /// Replace the per-node transforms the next render uses. Extra entries are ignored and a short
    /// slice leaves the remaining nodes where they were. A moved **object** redraws the kept shadow
    /// map, main's rule unchanged: a live scene's posed parts (a monumental banner, a flag) are
    /// objects whose shadow the kept map holds, and an object that moves is the refresh that keeps
    /// it current (the incidental refresh a posed mesh alone does not give; a posed still caster is
    /// an open finding, not changed here). A figure, a debris piece and a terrain node are not
    /// objects, so their frames never redraw the kept map, exactly as before. The **visibility**
    /// switch is the precise one instead (`RENDER-01-R28-nodevis-1`): a mover's toggle is free.
    pub fn set_node_transforms(&mut self, transforms: &[Mat4]) {
        let mut moved = false;
        for i in 0..self.node_transforms.len().min(transforms.len()) {
            let Some(transform) = transforms.get(i).copied() else {
                break;
            };
            if self.node_transforms.get(i).copied() == Some(transform) {
                continue;
            }
            if self.node_kinds.get(i).copied() == Some(NodeKind::Object) {
                moved = true;
            }
            if let Some(slot) = self.node_transforms.get_mut(i) {
                *slot = transform;
            }
        }
        if moved {
            self.still_moved.store(true, Ordering::Relaxed);
        }
    }

    /// Overwrite a mesh's vertices (same count as at upload; extra or missing vertices are
    /// ignored). A live view uses this to re-pose a skinned figure.
    pub fn update_mesh_vertices(&self, queue: &wgpu::Queue, mesh: usize, vertices: &[Vertex]) {
        self.update_mesh_vertices_at(queue, mesh, 0, vertices);
    }

    /// [`GpuRenderer::update_mesh_vertices`] starting at vertex `first` (a patch of the terrain
    /// after a building flattened its footprint).
    pub fn update_mesh_vertices_at(
        &self,
        queue: &wgpu::Queue,
        mesh: usize,
        first: usize,
        vertices: &[Vertex],
    ) {
        let Some(Some(gpu)) = self.meshes.get(mesh) else {
            return;
        };
        // Whole vertices written now win over a pose still waiting for the frame's skinning.
        if first == 0 {
            self.skinner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .cancel(mesh);
        }
        let capacity = gpu.vertex_count as usize;
        if first >= capacity {
            return;
        }
        let fit = (capacity - first).min(vertices.len());
        let offset = ((first + gpu.vertex_first as usize) * VERTEX_BYTES) as u64;
        if let Some(slice) = vertices.get(..fit) {
            queue.write_buffer(&gpu.vertex, offset, bytemuck::cast_slice(slice));
        }
    }

    /// Replace one mesh's GPU buffers with `scene.meshes[index]` as it now stands (r70: the map
    /// editor's water surface changes shape with every water edit, and a scene rebuild for it
    /// takes seconds). The caller has already written the new mesh into the scene; its node,
    /// materials and textures are unchanged, and the submeshes keep their materials (the
    /// blend flags are re-derived for this mesh). A mesh that lives in a figure arena is not
    /// replaceable. Returns whether the mesh was replaced.
    pub fn replace_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        index: usize,
    ) -> bool {
        let Some(mesh) = scene.meshes.get(index) else {
            return false;
        };
        if index >= self.meshes.len()
            || index >= self.mesh_keys.len()
            || index >= self.mesh_bounds.len()
            || index >= self.mesh_casts.len()
            || self
                .meshes
                .get(index)
                .is_some_and(|m| m.as_ref().is_some_and(|g| g.arena != 0))
        {
            return false;
        }
        let casts = mesh_has_caster(mesh, &self.material_caster);
        let bounds = mesh
            .bounds()
            .map(|(lo, hi)| ((lo + hi).scale(0.5), (hi - lo).length() * 0.5));
        let key = (mesh.name.clone(), mesh.vertices.len(), mesh.indices.len());
        let uploaded = upload_mesh(device, queue, mesh, None);
        if let (Some(m), Some(k), Some(b), Some(o)) = (
            self.meshes.get_mut(index),
            self.mesh_keys.get_mut(index),
            self.mesh_bounds.get_mut(index),
            self.mesh_casts.get_mut(index),
        ) {
            *m = uploaded;
            *k = key;
            *b = bounds;
            *o = casts;
        }
        if let Some(h) = self.mesh_half_heights.get_mut(index) {
            *h = half_height(mesh);
        }
        self.still_moved.store(true, Ordering::Relaxed);
        true
    }

    /// Rewrite the ground's per-cell mix where a tile stroke changed it: the layer indices and
    /// weights of exactly the cells named (a run of consecutive cells of a row in one write per
    /// texture), so a painted tile shows in the next frame instead of after a scene rebuild
    /// (6-9 s on Greyfell). Returns how many cells were written.
    ///
    /// Cells outside the map are dropped and a cell named twice takes the last value. A cell that
    /// leaves or enters the void also needs its quad: [`GpuRenderer::update_terrain_indices`].
    pub fn update_terrain_cells(&mut self, queue: &wgpu::Queue, cells: &[CellPaint]) -> usize {
        let Some(terrain) = self.terrain.as_mut() else {
            return 0;
        };
        let (sorted, runs) = cell_runs(cells, terrain.cell_side);
        for run in &runs {
            let Some(from) = sorted.get(run.from..run.from + run.len as usize) else {
                continue;
            };
            let mut layers = Vec::with_capacity(from.len() * 4);
            let mut weights = Vec::with_capacity(from.len() * 4);
            for cell in from {
                layers.extend_from_slice(&cell.layers);
                weights.extend_from_slice(&cell.weights);
            }
            // The CPU copy of the indices follows the texture (a later growth renumbers it).
            let first = (run.y as usize * terrain.cell_side as usize + run.x as usize) * 4;
            if let Some(dst) = terrain.cell_texels.get_mut(first..first + layers.len()) {
                dst.copy_from_slice(&layers);
            }
            for (texture, data) in [
                (&terrain.cell_layers, layers),
                (&terrain.cell_weights, weights),
            ] {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: run.x,
                            y: run.y,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(run.len * 4),
                        rows_per_image: Some(1),
                    },
                    wgpu::Extent3d {
                        width: run.len,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        runs.iter().map(|r| r.len as usize).sum()
    }

    /// Put new ground layers into the built terrain without building it again (the editor
    /// registers a ground on its first use): a larger array of each stage is made, the layers
    /// already there are copied on the GPU (every mip), the new ones are written into the gap at
    /// `growth.insert_at`, the terrain's bind group is made again, the cells that name a layer
    /// that moved are renumbered and `d_variant_from` follows the `...D` tail. The game's own
    /// path never calls it; a terrain built the usual way draws as before.
    ///
    /// `Err` (nothing changed) when there is no terrain, its layers are still filling
    /// ([`GpuRenderer::ground_pending`]), a new layer is not the size of the built ones, the
    /// array would pass 255 layers (a cell's layer index is a byte) or the second stage is the
    /// base and the new second stages are not.
    pub fn grow_ground_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        growth: &GroundGrowth<'_>,
    ) -> R<usize> {
        if !self.pending_ground.is_empty() {
            return Err(err(
                ErrorKind::Schema,
                "the ground layers are still filling",
            ));
        }
        let Some(terrain) = self.terrain.as_mut() else {
            return Err(err(ErrorKind::Schema, "the scene has no terrain"));
        };
        let extra = growth.base.len();
        let before = terrain.layer_count;
        if extra == 0 {
            return Ok(before);
        }
        if growth.insert_at > before || before + extra > 255 {
            return Err(err(
                ErrorKind::Schema,
                "the ground array cannot take the layers",
            ));
        }
        let (w, h) = (terrain.ground.width(), terrain.ground.height());
        let sized = |layers: &[crate::scene::TextureData]| {
            layers.iter().all(|l| l.width == w && l.height == h)
        };
        if !sized(growth.base)
            || (!terrain.shared_detail && (!sized(growth.detail) || growth.detail.len() != extra))
        {
            return Err(err(ErrorKind::Schema, "a new ground layer differs in size"));
        }
        if terrain.shared_detail && growth.detail != growth.base {
            return Err(err(ErrorKind::Schema, "the second stage is the base here"));
        }
        if !terrain.plain_arrays {
            return Err(err(
                ErrorKind::Schema,
                "the ground arrays share slices or hold several sizes",
            ));
        }
        // The grown arrays are plain too: layer `i` is slice `i` of both.
        let table: Vec<[u8; 4]> = (0..=u8::MAX).map(|i| [i, i, 0, 0]).collect();
        terrain.bind_parts.table = ground_table(device, queue, &table);
        let at = growth.insert_at as u32;
        let ground = grown_ground_array(device, queue, &terrain.ground, at, growth.base)?;
        let second = if terrain.shared_detail {
            ground.clone()
        } else {
            grown_ground_array(device, queue, &terrain.second, at, growth.detail)?
        };
        // The normal bundle (`RENDER-01-83`) grows with the layers: a new ground has no generated
        // map here (the editor's grounds are decoded), so it takes the neutral texel.
        let neutral: Vec<crate::scene::TextureData> = (0..extra)
            .map(|i| crate::ground_array::neutral_normal(format!("ground {at}+{i} neutral")))
            .collect();
        let normal = grown_ground_array(device, queue, &terrain.normal, at, &neutral)?;
        // The cells' layer indices at or past the gap moved up; the fourth channel is the under
        // ground's layer, the same index space.
        let moved = growth.insert_at;
        for byte in terrain.cell_texels.iter_mut() {
            if usize::from(*byte) >= moved {
                *byte = byte.saturating_add(extra as u8);
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &terrain.cell_layers,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &terrain.cell_texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(terrain.cell_side * 4),
                rows_per_image: Some(terrain.cell_side),
            },
            wgpu::Extent3d {
                width: terrain.cell_side,
                height: terrain.cell_side,
                depth_or_array_layers: 1,
            },
        );
        if !growth.d_variant {
            terrain.d_from += extra as f32;
        }
        terrain.bind_group = terrain
            .bind_parts
            .bind_group(device, &ground, &second, &normal);
        if let Some(slot) = terrain._textures.get_mut(0) {
            *slot = ground.clone();
        }
        if let Some(slot) = terrain._textures.get_mut(1) {
            *slot = second.clone();
        }
        if let Some(slot) = terrain._textures.get_mut(3) {
            *slot = normal.clone();
        }
        terrain.ground = ground;
        terrain.second = second;
        terrain.normal = normal;
        terrain.layer_count = before + extra;
        Ok(terrain.layer_count)
    }

    /// Re-make the ground's triangle list from `mesh`'s indices (a tile stroke put a quad into or
    /// took one out of the void, which no cell texture can show): the terrain chunks are rebuilt
    /// and the index buffer rewritten, a reallocation only when the list outgrows it. Returns
    /// whether there is a terrain to update.
    ///
    /// The caller passes the mesh with the index list it wants drawn — [`crate::terrain::
    /// grid_quad_indices`] makes one for a map's tile layer in one rule with the mesh builder.
    pub fn update_terrain_indices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &crate::scene::Mesh,
    ) -> bool {
        let Some(terrain) = self.terrain.as_mut() else {
            return false;
        };
        let (chunked, chunks) = chunk_terrain(mesh);
        if chunked.len() > terrain.index_capacity {
            terrain.index = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render terrain chunks"),
                size: (chunked.len().max(1) * 4) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            terrain.index_capacity = chunked.len();
        }
        if !chunked.is_empty() {
            queue.write_buffer(&terrain.index, 0, bytemuck::cast_slice(&chunked));
        }
        terrain.chunks = chunks;
        true
    }

    /// Where the posed vertices of a mesh live (a figure's **posed vertex range**): the range
    /// the frame's skinning pass writes, and a later pass over the posed vertices (the cloth,
    /// FIG-r41) targets after it. `None` for an empty or unknown mesh.
    pub fn posed_range(&self, mesh: usize) -> Option<crate::skinning::PosedRange> {
        self.meshes
            .get(mesh)
            .and_then(Option::as_ref)
            .map(GpuMesh::posed_range)
    }

    /// The fire bodies' ember pulse (ours, owner 2026-12-09, [`crate::figure_fx`]): at Lighting
    /// Extreme every ember material's flat emission follows the pulse of the run's clock; the
    /// frame after Extreme goes off writes zeros once. Below Extreme nothing is written.
    fn drive_embers(&self, queue: &wgpu::Queue) {
        use crate::figure_fx::{ember_emission, ember_level, FigureFx};
        let on = crate::quality::extreme_lights();
        let was = self.ember_drawn.load(Ordering::Relaxed);
        if !on && !was {
            return;
        }
        let seconds = self.seconds();
        let updates: Vec<MaterialUpdate> = self
            .material_fx
            .iter()
            .enumerate()
            .filter_map(|(index, fx)| match fx {
                FigureFx::Ember { hot } => Some(MaterialUpdate {
                    index,
                    emission: if on {
                        // Each material breathes at its own phase.
                        ember_emission(ember_level(seconds, index as f32 * 0.37), *hot)
                    } else {
                        [0.0; 3]
                    },
                    hot: *hot && on,
                }),
                _ => None,
            })
            .collect();
        self.apply_material_updates(queue, &updates);
        self.ember_drawn.store(on, Ordering::Relaxed);
    }

    /// Apply per-frame material changes: writes only the touched material's emission row (16
    /// bytes). An index past the scene's materials is ignored; never panics.
    pub fn apply_material_updates(&self, queue: &wgpu::Queue, updates: &[MaterialUpdate]) {
        for update in updates {
            if let Some(buffer) = self._color_buffers.get(update.index) {
                let row = [
                    update.emission[0],
                    update.emission[1],
                    update.emission[2],
                    f32::from(u8::from(update.hot)),
                ];
                queue.write_buffer(buffer, EMISSION_OFFSET, bytemuck::bytes_of(&row));
            }
        }
    }

    /// Apply a live view's mesh update: new vertices now, or a pose the next frame's compute
    /// pass skins into the mesh ([`crate::skinning`]).
    pub fn apply_mesh_update(&self, queue: &wgpu::Queue, update: &crate::live::MeshUpdate) {
        // faceF1-r41: a face command morphs the head in the next compute pass and takes (or
        // frees) the figure's overlay slot.
        if let Some(face) = &update.face {
            if matches!(self.meshes.get(update.mesh), Some(Some(_))) {
                let mut skinner = self
                    .skinner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut slots = self
                    .faces
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match face {
                    crate::face_morph::FaceUpdate::Set(draw) => {
                        skinner.set_face(update.mesh, &draw.morph, &draw.weights);
                        slots.set(update.mesh, draw);
                    }
                    crate::face_morph::FaceUpdate::Clear => {
                        skinner.clear_face(update.mesh);
                        slots.clear(update.mesh);
                    }
                }
            }
            if update.skin.is_none() && update.vertices.is_empty() {
                return;
            }
        }
        match &update.skin {
            Some(pose) => {
                if matches!(self.meshes.get(update.mesh), Some(Some(_))) {
                    self.skinner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .queue(update.mesh, pose.clone());
                }
            }
            None => {
                self.update_mesh_vertices_at(queue, update.mesh, update.first, &update.vertices)
            }
        }
    }

    /// The number of nodes the renderer was built for.
    pub fn node_count(&self) -> usize {
        self.node_count
    }

    /// Attach the visual effects pass for `art`'s meshes and layers (EFFECT-01-11).
    pub fn attach_effects(
        &mut self,
        context: &GpuContext,
        art: &crate::effects::EffectArt,
    ) -> R<()> {
        self.effects = Some(crate::effects::EffectRenderer::new(
            &context.device,
            &context.queue,
            art,
            self.target_format,
            self.samples,
        )?);
        Ok(())
    }

    /// Whether an effects pass is attached.
    pub fn has_effects(&self) -> bool {
        self.effects.is_some()
    }

    /// What the effects pass draws from the next render on.
    pub fn set_effect_batch(&self, batch: crate::effects::EffectBatch) {
        if let Some(effects) = &self.effects {
            effects.set_batch(batch);
        }
    }

    /// Each figure node's own shade and wear `(node, word)` ([`crate::figure_look::FigureLook`]);
    /// every other node is drawn as its material is.
    pub fn set_node_looks(&mut self, looks: &[(usize, u16)]) {
        self.node_looks.clear();
        for &(node, look) in looks {
            if node >= self.node_looks.len() {
                self.node_looks.resize(node + 1, 0);
            }
            if let Some(slot) = self.node_looks.get_mut(node) {
                *slot = look;
            }
        }
    }

    /// The fade and tint of each node `(node, value)`, the value made by
    /// [`crate::effects::pack_fade_tint`]; every other node is drawn whole and untinted.
    pub fn set_node_fades(&mut self, fades: &[(usize, f32)]) {
        self.node_fades.clear();
        for &(node, fade) in fades {
            if node >= self.node_fades.len() {
                self.node_fades.resize(node + 1, 0.0);
            }
            if let Some(slot) = self.node_fades.get_mut(node) {
                *slot = fade.max(0.0);
            }
        }
    }
}

/// Copy a texture's pixels into host memory as tightly packed RGBA8, top row first.
///
/// The one readback in the crate: the offscreen capture and the video presenter both use it, so
/// the two cannot disagree about what a rendered frame looks like in memory. The texture must
/// carry `COPY_SRC`.
pub fn read_texture_rgba8(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> R<Vec<u8>> {
    read_texture_packed(device, queue, texture, width, height, 4)
}

/// Copy a texture's pixels into host memory with `texel_bytes` bytes per pixel and no row
/// padding, top row first. The row pitch `copy_texture_to_buffer` wants is 256-byte aligned; the
/// padding is cut here, so a caller reads a dense image.
pub fn read_texture_packed(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    texel_bytes: u32,
) -> R<Vec<u8>> {
    if width == 0 || height == 0 || texel_bytes == 0 {
        return Err(err(
            ErrorKind::Limit,
            "readback size and texel size must be non-zero",
        ));
    }
    let unpadded = width.saturating_mul(texel_bytes);
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sf-render readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("sf-render readback encoder"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_result| {});
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    let mapped = slice
        .get_mapped_range()
        .map_err(|e| err(ErrorKind::Internal, format!("map readback: {e}")))?;
    let mut packed = Vec::with_capacity((unpadded as usize) * (height as usize));
    for row in mapped.chunks_exact(padded as usize) {
        packed.extend_from_slice(row.get(..unpadded as usize).unwrap_or(&[]));
    }
    drop(mapped);
    readback.unmap();
    Ok(packed)
}

// ---------------------------------------------------------------------------------------------
// HDR output (RENDER-02, hdr-r51)
// ---------------------------------------------------------------------------------------------

/// 1.0 on an scRGB (extended linear sRGB) surface is this many nits: the encoding's reference
/// white, and the unit the paper-white and peak levels are divided by.
pub const SCRGB_WHITE_NITS: f32 = 80.0;

/// The `Graphic.Hdr` setting (RENDER-02's HDR section): whether the game presents an HDR
/// surface. The SDR path is today's, byte for byte; HDR renders the scene linear and writes it
/// with a paper-white level and a shoulder up to the display's peak.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HdrOutput {
    /// The 8-bit sRGB swap chain and the direct draw, exactly as before HDR existed.
    Off,
    /// HDR when the surface offers an HDR colour space, else SDR. The default.
    #[default]
    Auto,
    /// HDR; SDR (with the reason logged) only when the surface offers no HDR colour space.
    On,
}

impl HdrOutput {
    /// The setting's stored value (`Graphic.Hdr`): 0 off, 1 auto, 2 on.
    pub const fn from_setting(value: i32) -> HdrOutput {
        match value {
            0 => HdrOutput::Off,
            2 => HdrOutput::On,
            _ => HdrOutput::Auto,
        }
    }

    /// The value stored in `Graphic.Hdr`.
    pub const fn setting(self) -> i32 {
        match self {
            HdrOutput::Off => 0,
            HdrOutput::Auto => 1,
            HdrOutput::On => 2,
        }
    }

    /// The spelling this setting takes in the environment (`OPENFORCE_HDR`) and the log.
    pub const fn name(self) -> &'static str {
        match self {
            HdrOutput::Off => "off",
            HdrOutput::Auto => "auto",
            HdrOutput::On => "on",
        }
    }

    /// The setting from its spelling (case-insensitive).
    pub fn parse(text: &str) -> Option<HdrOutput> {
        let text = text.trim();
        [HdrOutput::Off, HdrOutput::Auto, HdrOutput::On]
            .into_iter()
            .find(|o| o.name().eq_ignore_ascii_case(text))
    }
}

/// What a surface is configured with: the swap-chain format, the colour space the presentation
/// engine reads its values in, and whether that is an HDR space (the render path then runs
/// through the linear float target and the paper-white present pass).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceSetup {
    pub format: wgpu::TextureFormat,
    pub color_space: wgpu::SurfaceColorSpace,
    pub hdr: bool,
}

/// The HDR pairings this build can present, best first: 16-bit float extended linear sRGB
/// (scRGB, where 1.0 is 80 nits and the OS reports the paper white), then 10-bit HDR10
/// (`Rgb10a2Unorm` in BT.2100 PQ). A surface that offers neither stays SDR.
pub const HDR_SURFACES: [(wgpu::TextureFormat, wgpu::SurfaceColorSpace); 2] = [
    (
        wgpu::TextureFormat::Rgba16Float,
        wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
    ),
    (
        wgpu::TextureFormat::Rgb10a2Unorm,
        wgpu::SurfaceColorSpace::Bt2100Pq,
    ),
];

/// The surface a setting asks for: the SDR swap chain (`Off`, and the fallback of `Auto` and
/// `On` when nothing HDR is offered) or the first HDR pairing the surface reports.
///
/// The SDR choice is exactly what the build did before HDR existed - the surface's first
/// preferred format with the sRGB colour space - so an SDR run and its golden captures are
/// unchanged. A surface's HDR colour spaces are queried per format
/// (`SurfaceCapabilities::color_spaces`), because a format offered only in an explicit
/// colour space does not appear in `formats`.
pub fn choose_surface(
    capabilities: &wgpu::SurfaceCapabilities,
    setting: HdrOutput,
) -> SurfaceSetup {
    let sdr = SurfaceSetup {
        format: capabilities
            .formats
            .first()
            .copied()
            .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb),
        color_space: wgpu::SurfaceColorSpace::Srgb,
        hdr: false,
    };
    if setting == HdrOutput::Off {
        return sdr;
    }
    for (format, color_space) in HDR_SURFACES {
        let Some(flag) = color_space.to_color_spaces() else {
            continue;
        };
        if capabilities.color_spaces(format).contains(flag) {
            return SurfaceSetup {
                format,
                color_space,
                hdr: true,
            };
        }
    }
    sdr
}

/// How the present pass encodes what it writes into an HDR surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrEncoding {
    /// Extended linear sRGB (scRGB): linear values where 1.0 is 80 nits.
    Scrgb,
    /// BT.2100 PQ (HDR10): SMPTE ST 2084 over absolute nits.
    Pq,
}

impl HdrEncoding {
    /// The encoding a surface colour space needs (an HDR space only).
    pub fn of(color_space: wgpu::SurfaceColorSpace) -> HdrEncoding {
        match color_space {
            wgpu::SurfaceColorSpace::Bt2100Pq => HdrEncoding::Pq,
            _ => HdrEncoding::Scrgb,
        }
    }

    /// The encoding's name in the run log.
    pub const fn label(self) -> &'static str {
        match self {
            HdrEncoding::Scrgb => "scRGB extended linear",
            HdrEncoding::Pq => "BT.2100 PQ",
        }
    }
}

/// The luminance levels an HDR presentation maps to, in nits: SDR white (the paper white, the
/// setting's 200 nits by default) and the display's peak, which the shoulder rolls into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrLevels {
    pub paper_white_nits: f32,
    pub peak_nits: f32,
}

impl HdrLevels {
    /// The levels without a reported peak: no highlight headroom above the paper white.
    pub fn at_paper_white(paper_white_nits: f32) -> HdrLevels {
        let white = sane_nits(paper_white_nits, 200.0);
        HdrLevels {
            paper_white_nits: white,
            peak_nits: white,
        }
    }

    /// The levels from the display's own report, with the paper white the setting asks for.
    /// Windows reports absolute nits; where nothing usable is reported the peak is the paper
    /// white, so the picture is exactly the SDR one at paper-white brightness.
    pub fn of_display(info: &wgpu::DisplayHdrInfo, paper_white_nits: f32) -> HdrLevels {
        let mut levels = HdrLevels::at_paper_white(paper_white_nits);
        let peak = info
            .luminance
            .and_then(|l| l.max_full_frame_nits.or(l.max_nits))
            .filter(|nits| nits.is_finite() && *nits > 0.0)
            .or_else(|| {
                info.headroom
                    .and_then(|h| h.current)
                    .filter(|h| h.is_finite() && *h > 1.0)
                    .map(|h| levels.paper_white_nits * h)
            });
        if let Some(peak) = peak {
            levels.peak_nits = peak.max(levels.paper_white_nits);
        }
        levels
    }

    /// The paper white in scRGB units (1.0 is 80 nits).
    pub fn white_scale(&self) -> f32 {
        (self.paper_white_nits / SCRGB_WHITE_NITS).max(0.01)
    }

    /// The peak in scRGB units, never below the paper white.
    pub fn peak_scale(&self) -> f32 {
        (self.peak_nits / SCRGB_WHITE_NITS).max(self.white_scale())
    }
}

/// A luminance in nits, refusing a value that cannot be one (the fallback is used instead).
fn sane_nits(nits: f32, fallback: f32) -> f32 {
    if nits.is_finite() && nits > 0.0 {
        nits
    } else {
        fallback
    }
}

/// The present pass's transfer, in scRGB units: `rgb` is the scene's linear colour (1.0 is SDR
/// white), `paper_white` and `peak` are [`HdrLevels::white_scale`] and [`HdrLevels::peak_scale`].
///
/// Everything up to the paper white is unchanged; above it a soft shoulder rolls the highlights
/// towards the peak without clipping them to flat white (Reinhard's exponential shoulder). At
/// `paper_white == peak == 1.0` - the SDR limits - this is the clamp an 8-bit sRGB target
/// performs, which is what the shader mirrors.
pub fn present_linear(rgb: [f32; 3], paper_white: f32, peak: f32) -> [f32; 3] {
    let white = paper_white.max(0.01);
    let room = (peak.max(white) - white).max(0.0);
    rgb.map(|c| {
        let v = c * white;
        if v <= white || room <= 0.0 {
            v.clamp(0.0, white)
        } else {
            let over = v - white;
            white + room * (1.0 - (-over / room).exp())
        }
    })
}

/// The HDR present pass: a full-screen triangle that reads the linear scene target and writes
/// the swap-chain image at the paper-white level, with the shoulder up to the display's peak.
///
/// The SDR path never uses it: the scene there draws straight into the sRGB swap-chain image,
/// so nothing about an SDR frame - or a golden capture - changes.
pub struct HdrPresent {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    encoding: HdrEncoding,
}

/// The present pass's WGSL (`HdrPresent`).
pub const HDR_PRESENT_WGSL: &str = r#"
struct Params {
    // x paper white in scRGB units (1.0 = 80 nits), y the display's peak in the same units,
    // z 1 for a BT.2100 PQ (HDR10) output, 0 for extended linear sRGB (scRGB).
    levels: vec4<f32>,
};

@group(0) @binding(0) var t_scene: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    return vec4<f32>(corners[index], 0.0, 1.0);
}

// SMPTE ST 2084 on absolute nits: the HDR10 surface reads these, the scRGB one reads linear.
fn pq(nits: f32) -> f32 {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let y = pow(clamp(nits / 10000.0, 0.0, 1.0), m1);
    return pow((c1 + c2 * y) / (1.0 + c3 * y), m2);
}

@fragment
fn fs_main(@builtin(position) clip: vec4<f32>) -> @location(0) vec4<f32> {
    // One output pixel is one scene texel: the target is the scene at the same size.
    let scene = textureLoad(t_scene, vec2<i32>(clip.xy), 0).rgb;
    let white = params.levels.x;
    let peak = max(params.levels.y, white);
    let room = peak - white;
    let v = scene * white;
    let over = max(v - vec3<f32>(white), vec3<f32>(0.0));
    let shoulder = vec3<f32>(white) + room * (1.0 - exp(-over / max(room, 1e-6)));
    let mapped = select(min(v, vec3<f32>(white)), shoulder, v > vec3<f32>(white));
    if (params.levels.z > 0.5) {
        let nits = mapped * 80.0;
        return vec4<f32>(pq(nits.r), pq(nits.g), pq(nits.b), 1.0);
    }
    return vec4<f32>(mapped, 1.0);
}
"#;

impl HdrPresent {
    /// Build the pass for a swap-chain image of `target_format`.
    pub fn new(
        context: &GpuContext,
        target_format: wgpu::TextureFormat,
        encoding: HdrEncoding,
    ) -> HdrPresent {
        let device = &context.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render HDR present"),
            source: wgpu::ShaderSource::Wgsl(HDR_PRESENT_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render HDR present layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render HDR present pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render HDR present pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render HDR present levels"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let present = HdrPresent {
            pipeline,
            layout,
            params,
            encoding,
        };
        present.write(&context.queue, &HdrLevels::at_paper_white(SCRGB_WHITE_NITS));
        present
    }

    /// What the pass encodes its output as.
    pub fn encoding(&self) -> HdrEncoding {
        self.encoding
    }

    /// The bind group for one source (the linear scene target).
    pub fn bind(&self, device: &wgpu::Device, source: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render HDR present bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.params.as_entire_binding(),
                },
            ],
        })
    }

    /// Set the levels the next draw uses.
    pub fn write(&self, queue: &wgpu::Queue, levels: &HdrLevels) {
        let pq = match self.encoding {
            HdrEncoding::Scrgb => 0.0,
            HdrEncoding::Pq => 1.0,
        };
        let params = [levels.white_scale(), levels.peak_scale(), pq, 0.0];
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(params.as_slice()));
    }

    /// Draw the source into the swap-chain view.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        bind: &wgpu::BindGroup,
        levels: &HdrLevels,
    ) {
        self.write(queue, levels);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sf-render HDR present encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render HDR present pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit(Some(encoder.finish()));
    }
}

/// Convert an `Rgba16Float` texture (the HDR scene target) into the SDR picture a capture
/// shows: the paper white becomes white, the channels are sRGB-encoded and clipped, the alpha
/// is opaque. `white_scale` is [`HdrLevels::white_scale`], so the picture is the one an SDR
/// window would have drawn (highlights above the paper white clip, as they do at 8 bits).
pub fn read_texture_rgba16f_sdr(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    white_scale: f32,
) -> R<Vec<u8>> {
    let packed = read_texture_packed(device, queue, texture, width, height, 8)?;
    let white = white_scale.max(0.01);
    let mut rgba8 = Vec::with_capacity((width as usize).saturating_mul(height as usize) * 4);
    for texel in packed.as_chunks::<8>().0 {
        for channel in 0..3 {
            let linear = half_at(texel, channel) / white;
            rgba8.push(encode_srgb8(linear));
        }
        rgba8.push(255);
    }
    Ok(rgba8)
}

/// The `channel`th half float of an `Rgba16Float` texel, little endian.
fn half_at(texel: &[u8], channel: usize) -> f32 {
    let at = channel.saturating_mul(2);
    let bytes = texel.get(at..at.saturating_add(2));
    match bytes.and_then(|b| <[u8; 2]>::try_from(b).ok()) {
        Some(b) => half_to_f32(u16::from_le_bytes(b)),
        None => 0.0,
    }
}

/// An IEEE 754 binary16 bit pattern as a `f32` (the readback of a 16-bit float target).
pub fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = (bits >> 10) & 0x1F;
    let mantissa = f32::from(bits & 0x03FF);
    let magnitude = match exponent {
        // Zero and the subnormals: the mantissa over 1024, times 2^-14.
        0 => mantissa * 2f32.powi(-24),
        // Infinity and NaN keep their meaning; the shoulder never draws them, but the
        // conversion must not invent a number.
        0x1F => {
            if bits & 0x03FF == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(i32::from(e) - 15),
    };
    sign * magnitude
}

/// The sRGB transfer function on a linear value, rounded to 8 bits (what the hardware's sRGB
/// encode writes, so an HDR capture and an SDR capture of the same scene agree).
pub fn encode_srgb8(linear: f32) -> u8 {
    let v = if linear.is_finite() {
        linear.clamp(0.0, 1.0)
    } else if linear > 0.0 {
        1.0
    } else {
        0.0
    };
    let encoded = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0 + 0.5) as u8
}

/// Whether the scene's CPU copy of a texture was dropped after its upload.
fn pixels_released(texture: &crate::scene::TextureData) -> bool {
    match &texture.pixels {
        crate::scene::TexturePixels::Rgba8(rgba8) => rgba8.is_empty(),
        crate::scene::TexturePixels::Blocks(blocks) => blocks.levels.is_empty(),
    }
}

/// The GPU texture a rebuild can take over from `shared` for `texture` (PERF-01-SCENE-47): a
/// streamed texture whose pixels are gone and whose name, size, **format and mip count** match a
/// held one is the same file in the same GPU form, so its content is already there. A held texture
/// that would have been created differently (a decoded RGBA8 copy beside a fresh block build) is
/// **not** taken: the fresh build uploads it, so the reuse cannot change the picture.
/// `None` for a texture whose pixels are still in the scene (it uploads them itself) or that no
/// held texture answers for.
fn shared_texture(
    shared: &[SharedTexture],
    texture: &crate::scene::TextureData,
    block_device: bool,
) -> Option<wgpu::Texture> {
    if !pixels_released(texture) {
        return None;
    }
    let want = scene_texture_format(texture, block_device);
    let want_levels = scene_texture_levels(want, texture.width.max(1), texture.height.max(1));
    shared
        .iter()
        .find(|s| {
            s.name == texture.name
                && s.width == texture.width
                && s.height == texture.height
                && s.texture.format() == want
                && s.texture.mip_level_count() == want_levels
        })
        .map(|s| s.texture.clone())
}

/// [`upload_texture`], but a texture that cannot be uploaded (its pixels are gone, or the data
/// is unusable) becomes a 1×1 grey placeholder and one log line: a bad texture never aborts the
/// game.
fn upload_or_placeholder(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &crate::scene::TextureData,
) -> wgpu::Texture {
    match upload_texture(device, queue, texture) {
        Ok(gpu) => gpu,
        Err(e) => placeholder_after(device, queue, texture, &e),
    }
}

/// The 1x1 grey placeholder and its log line for a texture that could not be uploaded.
fn placeholder_after(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &crate::scene::TextureData,
    e: &dyn std::fmt::Display,
) -> wgpu::Texture {
    eprintln!(
        "render: texture '{}' not uploaded ({e}); using a placeholder",
        texture.name
    );
    let grey = [128, 128, 128, 255];
    create_texture(device, queue, &texture.name, 1, 1, &grey).unwrap_or_else(|_| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    })
}

/// The GPU format [`placeholder_texture`] (and [`upload_texture`]) creates a scene texture in:
/// the file's block format when the device samples it and the size is block-aligned, RGBA8
/// otherwise.
fn scene_texture_format(
    texture: &crate::scene::TextureData,
    block_device: bool,
) -> wgpu::TextureFormat {
    let block_aligned = texture.width.is_multiple_of(4) && texture.height.is_multiple_of(4);
    match texture.pixel_format() {
        Some(sf_image::PixelFormat::Bc1) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc1RgbaUnormSrgb
        }
        Some(sf_image::PixelFormat::Bc2) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc2RgbaUnormSrgb
        }
        Some(sf_image::PixelFormat::Bc3) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc3RgbaUnormSrgb
        }
        Some(sf_image::PixelFormat::Bc7) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc7RgbaUnormSrgb
        }
        Some(sf_image::PixelFormat::Bc4) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc4RUnorm
        }
        Some(sf_image::PixelFormat::Bc5) if block_device && block_aligned => {
            wgpu::TextureFormat::Bc5RgUnorm
        }
        _ => wgpu::TextureFormat::Rgba8UnormSrgb,
    }
}

/// The mip level count [`placeholder_texture`] creates for a `width × height` texture in
/// `gpu_format`.
fn scene_texture_levels(gpu_format: wgpu::TextureFormat, width: u32, height: u32) -> u32 {
    let (mut w, mut h) = (width, height);
    let mut n = 1u32;
    if gpu_format == wgpu::TextureFormat::Rgba8UnormSrgb {
        // The decoded path's chain: RGBA8 plus the CPU mips.
        while w > 1 && h > 1 && w % 2 == 0 && h % 2 == 0 {
            w /= 2;
            h /= 2;
            n += 1;
        }
    } else {
        // The block chain stops at the last level that still has a block (as `create_block_texture`).
        while w >= 8 && h >= 8 {
            w /= 2;
            h /= 2;
            n += 1;
        }
    }
    n
}

/// A streamed file's name, size and GPU format.
type StreamedKey = (String, u32, u32, wgpu::TextureFormat);
/// One GPU texture of a streamed file, with the verdicts its mips were made for.
type StreamedTexture = (Option<crate::scene::TexelVerdicts>, wgpu::Texture);

/// The streamed textures by file (PERF-01-97): every scene entry without pixels is filled
/// from the file of its name, so two entries of one name, size, format and verdicts draw the
/// same texels. They share one GPU texture, which the first entry's slot fills: the file is read
/// and uploaded once. A map's models and buildings name the same files many times over.
#[derive(Default)]
struct StreamedFiles {
    first: std::collections::HashMap<StreamedKey, Vec<StreamedTexture>>,
    /// The scene texture indices that draw an earlier index's texture.
    aliases: std::collections::BTreeSet<usize>,
}

impl StreamedFiles {
    /// The texture the released scene texture `index` draws, and whether it is a new one.
    fn texture(
        &mut self,
        device: &wgpu::Device,
        index: usize,
        texture: &crate::scene::TextureData,
    ) -> (wgpu::Texture, bool) {
        let block_device = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let key = (
            texture.name.clone(),
            texture.width,
            texture.height,
            scene_texture_format(texture, block_device),
        );
        let held = self.first.entry(key).or_default();
        if let Some((_, gpu)) = held.iter().find(|(v, _)| *v == texture.verdicts) {
            self.aliases.insert(index);
            return (gpu.clone(), false);
        }
        let gpu = placeholder_texture(device, texture);
        held.push((texture.verdicts, gpu.clone()));
        (gpu, true)
    }
}

/// The linear (non-sRGB) twin of a colour format, or `None` when the format has no srgb pair.
/// A texture created with this as a `view_format` can be sampled as a **vector** (a normal map's
/// texels are directions, not colours) as well as a colour (RENDER-01-R28-matlook-2).
fn linear_format(format: wgpu::TextureFormat) -> Option<wgpu::TextureFormat> {
    Some(match format {
        wgpu::TextureFormat::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb => wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bc1RgbaUnormSrgb => wgpu::TextureFormat::Bc1RgbaUnorm,
        wgpu::TextureFormat::Bc2RgbaUnormSrgb => wgpu::TextureFormat::Bc2RgbaUnorm,
        wgpu::TextureFormat::Bc3RgbaUnormSrgb => wgpu::TextureFormat::Bc3RgbaUnorm,
        wgpu::TextureFormat::Bc7RgbaUnormSrgb => wgpu::TextureFormat::Bc7RgbaUnorm,
        _ => return None,
    })
}

/// A texture's colour view (its own declared format; the default) and its **linear** view (the
/// same texels read as numbers, for a normal map). Uses `view_formats` the texture was created
/// with; a format with no srgb pair keeps its own view for both.
fn colour_and_linear_views(texture: &wgpu::Texture) -> (wgpu::TextureView, wgpu::TextureView) {
    let colour = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let linear = match linear_format(texture.format()) {
        Some(format) => texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        }),
        None => colour.clone(),
    };
    (colour, linear)
}

/// The `view_formats` a freshly created scene texture carries: its linear twin when it has one
/// ([`linear_format`]), so [`colour_and_linear_views`] can make both views.
fn linear_view_formats(format: wgpu::TextureFormat) -> Vec<wgpu::TextureFormat> {
    linear_format(format).into_iter().collect()
}

/// The texture with no pixels yet, at its file's shape and format (PERF-01-RAM): the streaming
/// load's placeholder, filled in by [`GpuRenderer::upload_released`]. Its format is the one
/// [`upload_texture`] would have chosen (the block format when the device samples it, RGBA8
/// otherwise).
fn placeholder_texture(
    device: &wgpu::Device,
    texture: &crate::scene::TextureData,
) -> wgpu::Texture {
    let block_device = device
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let gpu_format = scene_texture_format(texture, block_device);
    let (width, height) = (texture.width.max(1), texture.height.max(1));
    let levels = scene_texture_levels(gpu_format, width, height);
    let view_formats = linear_view_formats(gpu_format);
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&texture.name),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu_format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &view_formats,
    })
}

/// The GPU texture of one scene texture: the shipped blocks straight into a block-compressed
/// format when the device samples them, the decoded mip otherwise. This is the split
/// RENDER-01-22 draws: no texel is decoded and no mip is re-made on a device that takes the
/// file's own data.
fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &crate::scene::TextureData,
) -> R<wgpu::Texture> {
    match &texture.pixels {
        crate::scene::TexturePixels::Rgba8(rgba8) => create_texture(
            device,
            queue,
            &texture.name,
            texture.width,
            texture.height,
            rgba8,
        ),
        crate::scene::TexturePixels::Blocks(blocks) => {
            // The copy extents must be multiples of the 4×4 block; a mip 0 that is not
            // block-aligned cannot be written whole, and a chain whose mip 0 is below the
            // block size has no block-aligned extent at all. Those textures take the decoded
            // path, as a device without the block feature does.
            let block_aligned = blocks.width.is_multiple_of(4) && blocks.height.is_multiple_of(4);
            if !block_aligned
                || !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            {
                let image = blocks.decode_mip0().map_err(|e| {
                    err(ErrorKind::Parse, format!("texture '{}': {e}", texture.name))
                })?;
                return create_texture(
                    device,
                    queue,
                    &texture.name,
                    image.width,
                    image.height,
                    &image.pixels,
                );
            }
            create_block_texture(device, queue, &texture.name, blocks)
        }
    }
}

/// The shipped block surfaces, one subresource per mip level, in the format the file
/// declares. The copy extent of a level is the level's own size: its last block row and
/// column may be partial, and the upload covers them whole.
fn create_block_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    blocks: &sf_image::BlockImage,
) -> R<wgpu::Texture> {
    let format = match blocks.format {
        sf_image::PixelFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        sf_image::PixelFormat::Bc2 => wgpu::TextureFormat::Bc2RgbaUnormSrgb,
        sf_image::PixelFormat::Bc3 => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        // The curated KTX2 forms (docs/spec/ASSETS-02-CURATED.md).
        sf_image::PixelFormat::Bc7 => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        sf_image::PixelFormat::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
        sf_image::PixelFormat::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
        other => {
            return Err(err(
                ErrorKind::Schema,
                format!("texture '{label}': {} has no GPU block form", other.label()),
            ))
        }
    };
    if blocks.levels.is_empty() {
        return Err(err(
            ErrorKind::Schema,
            format!("texture '{label}' carries no mip surface"),
        ));
    }
    // The whole block chain the size allows, the same count the streamed placeholder takes
    // (`scene_texture_levels`: it stops at the last level that still has a 4×4 block; the
    // sampler clamps there). MIPS-NOSTREAM (ours): a file that ships fewer levels - a one-level
    // mod DDS - had a one-level texture here, so from afar it sampled level 0 unfiltered while
    // the streamed load drew its completed chain; [`fill_blocks`] writes the file's own levels
    // byte for byte and makes the missing ones from its level 0, as the streamed fill does.
    let levels = scene_texture_levels(format, blocks.width, blocks.height);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: blocks.width,
            height: blocks.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &linear_view_formats(format),
    });
    fill_blocks(queue, &texture, blocks)
        .map_err(|e| err(ErrorKind::Schema, format!("texture '{label}': {e}")))?;
    Ok(texture)
}

fn create_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba8: &[u8],
) -> R<wgpu::Texture> {
    let levels = texture_levels(label, width, height, rgba8)?;
    Ok(upload_levels(device, queue, label, &levels))
}

/// A decoded texture's mip levels, largest first: `(width, height, RGBA8 texels)`.
type Levels = Vec<(u32, u32, Vec<u8>)>;

/// The CPU half of [`create_texture`]: the RGBA8 picture checked, its cut-out colour bled, and
/// its mip chain (`crate::texprep`). A pure function of the texels, so it may run on any thread.
fn texture_levels(label: &str, width: u32, height: u32, rgba8: &[u8]) -> R<Levels> {
    let want = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if rgba8.len() != want {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "texture '{label}' is {width}x{height} needing {want} bytes, got {}",
                rgba8.len()
            ),
        ));
    }
    if width == 0 || height == 0 {
        return Err(err(
            ErrorKind::Schema,
            format!("texture '{label}' has a zero dimension"),
        ));
    }
    // The cut-out texels' colour bleeds from their drawn neighbours, then the mip chain
    // (`crate::texprep`).
    let mut base = rgba8.to_vec();
    crate::texprep::bleed_cut_out_colour(&mut base, width as usize, height as usize);
    let mut levels = vec![(width, height, base)];
    levels.extend(crate::texprep::mip_chain(
        levels.first().map_or(&[][..], |l| &l.2),
        width,
        height,
    ));
    Ok(levels)
}

/// The GPU half of [`create_texture`]: an RGBA8 texture with `levels` written, level by level.
fn upload_levels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    levels: &Levels,
) -> wgpu::Texture {
    let (width, height) = levels.first().map_or((1, 1), |l| (l.0, l.1));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &linear_view_formats(wgpu::TextureFormat::Rgba8UnormSrgb),
    });
    for (level, (w, h, data)) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
    }
    texture
}

/// The decoded path's levels of a scene texture, made ahead of its upload (perf-r68): what
/// [`upload_texture`] makes on its way for a picture held as RGBA8, or for a block file the
/// device cannot take as blocks (not block-aligned, or no block feature). `None` when the
/// texture uploads its file's blocks as they are, or when its pixels were released (streamed).
fn decoded_levels(texture: &crate::scene::TextureData, block_device: bool) -> Option<R<Levels>> {
    if texture.pixels_released() {
        return None;
    }
    match &texture.pixels {
        crate::scene::TexturePixels::Rgba8(rgba8) => Some(texture_levels(
            &texture.name,
            texture.width,
            texture.height,
            rgba8,
        )),
        crate::scene::TexturePixels::Blocks(blocks) => {
            let block_aligned = blocks.width.is_multiple_of(4) && blocks.height.is_multiple_of(4);
            if block_aligned && block_device {
                return None;
            }
            Some(
                blocks
                    .decode_mip0()
                    .map_err(|e| err(ErrorKind::Parse, format!("texture '{}': {e}", texture.name)))
                    .and_then(|image| {
                        texture_levels(&texture.name, image.width, image.height, &image.pixels)
                    }),
            )
        }
    }
}

/// How many decoded textures [`with_decoded_ahead`] makes ahead of the upload loop: their levels
/// wait in memory until uploaded, so the window bounds that (24 x a 1024^2 picture's chain is
/// ~135 MB at the very worst; a map's face heads are mostly 512^2 and smaller).
const PREP_AHEAD: usize = 24;

/// Whether [`decoded_levels`] has work for `texture` (it is not streamed and takes the decoded
/// path).
/// A face head's own texture (FACE-02-36): RGBA8 in memory, named with
/// [`crate::face_head::TEXTURE_PREFIX`].
fn is_head_texture(texture: &crate::scene::TextureData) -> bool {
    texture.name.starts_with(crate::face_head::TEXTURE_PREFIX)
        && !texture.pixels_released()
        && matches!(texture.pixels, crate::scene::TexturePixels::Rgba8(_))
}

/// The levels of face-head textures made on their loader thread, by texture name, waiting for
/// the hand-over to write them ([`GpuRenderer::upload_released_slice`]). At most
/// [`STAGED_PER_NAME`] per name (two figures can load one head at once).
static STAGED_HEADS: std::sync::Mutex<std::collections::BTreeMap<String, Vec<Levels>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
const STAGED_PER_NAME: usize = 2;

/// Make a face head texture's levels (the cut-out bleed and the mip chain) now, on the calling
/// thread, for the hand-over that will write it (FACE-02-36). `false` for a texture that is not
/// a head's, or whose levels cannot be made (the hand-over then makes them itself).
pub(crate) fn stage_head_texture(texture: &crate::scene::TextureData) -> bool {
    if !is_head_texture(texture) {
        return false;
    }
    let Some(Ok(levels)) = decoded_levels(texture, false) else {
        return false;
    };
    let Ok(mut staged) = STAGED_HEADS.lock() else {
        return false;
    };
    let list = staged.entry(texture.name.clone()).or_default();
    if list.len() >= STAGED_PER_NAME {
        list.remove(0);
    }
    list.push(levels);
    true
}

/// Write a face head texture into the placeholder it joined as: its staged levels, else levels
/// made now. Returns the bytes written.
fn fill_head_texture(
    queue: &wgpu::Queue,
    gpu: &wgpu::Texture,
    texture: &crate::scene::TextureData,
) -> u64 {
    let staged = STAGED_HEADS.lock().ok().and_then(|mut s| {
        let list = s.get_mut(&texture.name)?;
        let levels = (!list.is_empty()).then(|| list.remove(0));
        if list.is_empty() {
            s.remove(&texture.name);
        }
        levels
    });
    let levels = match staged.filter(|l| {
        l.first()
            .is_some_and(|f| (f.0, f.1) == (gpu.width(), gpu.height()))
    }) {
        Some(levels) => levels,
        None => match decoded_levels(texture, false) {
            Some(Ok(levels)) => levels,
            _ => return 0,
        },
    };
    let mut bytes = 0u64;
    for (level, (w, h, data)) in levels
        .iter()
        .enumerate()
        .take(gpu.mip_level_count() as usize)
    {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: gpu,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
        bytes = bytes.saturating_add(data.len() as u64);
    }
    bytes
}

fn takes_decoded_path(texture: &crate::scene::TextureData, block_device: bool) -> bool {
    !texture.pixels_released()
        && match &texture.pixels {
            crate::scene::TexturePixels::Rgba8(_) => true,
            crate::scene::TexturePixels::Blocks(b) => {
                !(block_device && b.width.is_multiple_of(4) && b.height.is_multiple_of(4))
            }
        }
}

/// The hand-over between the workers of [`with_decoded_ahead`] and its upload loop.
struct DecodedAhead {
    /// The made levels by texture index, waiting to be taken.
    ready: std::collections::BTreeMap<usize, R<Levels>>,
    /// The next entry of the work list a worker claims.
    claim: usize,
    /// How many entries of the work list the loop has taken (the window's start).
    taken: usize,
    /// The loop is done: workers stop.
    closed: bool,
}

/// Run `body` with a `take(i)` that hands it the [`decoded_levels`] of scene texture `i` (`None`
/// when that texture uploads its blocks or is streamed), made on up to eight worker threads at
/// most [`PREP_AHEAD`] textures ahead of the loop (perf-r68: a map's 440 decoded face-head
/// textures made their bleed and mip chain one after another on the renderer build's thread,
/// 5.4 s of the load). Each result is a pure function of its texture and the loop takes them in
/// its own order, so the uploads and their bytes are those of the inline path. `body` must
/// take the indices it asks for in rising order, from `from` on.
fn with_decoded_ahead<T>(
    textures: &[crate::scene::TextureData],
    from: usize,
    block_device: bool,
    defer_heads: bool,
    body: impl FnOnce(&mut dyn FnMut(usize) -> Option<R<Levels>>) -> T,
) -> T {
    // `defer_heads`: the face heads' textures are filled later ([`GpuRenderer::extend`]), so
    // no worker makes their levels here.
    let todo: Vec<usize> = (from..textures.len())
        .filter(|&i| {
            textures.get(i).is_some_and(|t| {
                takes_decoded_path(t, block_device) && !(defer_heads && is_head_texture(t))
            })
        })
        .collect();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(todo.len());
    if workers < 2 {
        let mut inline = |i: usize| {
            textures
                .get(i)
                .and_then(|t| decoded_levels(t, block_device))
        };
        return body(&mut inline);
    }
    let state = std::sync::Mutex::new(DecodedAhead {
        ready: std::collections::BTreeMap::new(),
        claim: 0,
        taken: 0,
        closed: false,
    });
    let changed = std::sync::Condvar::new();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                // Claim the next texture once the window has room for it.
                let at = {
                    let Ok(mut s) = state.lock() else { return };
                    loop {
                        if s.closed || s.claim >= todo.len() {
                            return;
                        }
                        if s.claim < s.taken + PREP_AHEAD {
                            break;
                        }
                        s = match changed.wait(s) {
                            Ok(s) => s,
                            Err(_) => return,
                        };
                    }
                    s.claim += 1;
                    s.claim - 1
                };
                let Some(&i) = todo.get(at) else { return };
                // A claimed texture always delivers a result, so the loop never waits on one
                // that cannot come (a panic becomes an error: the texture gets the placeholder).
                let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    textures
                        .get(i)
                        .and_then(|t| decoded_levels(t, block_device))
                }))
                .unwrap_or_else(|_| {
                    Some(Err(err(
                        ErrorKind::Schema,
                        format!("texture {i}: its levels could not be made"),
                    )))
                });
                let Ok(mut s) = state.lock() else { return };
                if let Some(made) = made {
                    s.ready.insert(i, made);
                }
                drop(s);
                changed.notify_all();
            });
        }
        /// Closes the hand-over when the loop ends, by return or by unwinding, so the waiting
        /// workers stop and the scope can join them.
        struct Close<'a>(&'a std::sync::Mutex<DecodedAhead>, &'a std::sync::Condvar);
        impl Drop for Close<'_> {
            fn drop(&mut self) {
                if let Ok(mut s) = self.0.lock() {
                    s.closed = true;
                }
                self.1.notify_all();
            }
        }
        let _close = Close(&state, &changed);
        let mut take = |i: usize| -> Option<R<Levels>> {
            let k = todo.binary_search(&i).ok()?;
            let mut s = state.lock().ok()?;
            s.taken = s.taken.max(k + 1);
            if s.claim <= k {
                // No worker has it yet: the loop makes it itself (and no worker will).
                s.claim = k + 1;
                drop(s);
                changed.notify_all();
                return textures
                    .get(i)
                    .and_then(|t| decoded_levels(t, block_device));
            }
            changed.notify_all();
            loop {
                if let Some(made) = s.ready.remove(&i) {
                    return Some(made);
                }
                s = changed.wait(s).ok()?;
            }
        };
        body(&mut take)
    })
}

/// [`upload_or_placeholder`] with the decoded path's levels already made (`prepared`, from
/// [`prepare_decoded`]); `None` uploads as [`upload_or_placeholder`] does.
fn upload_prepared_or_placeholder(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &crate::scene::TextureData,
    prepared: Option<R<Levels>>,
) -> wgpu::Texture {
    match prepared {
        None => upload_or_placeholder(device, queue, texture),
        Some(Ok(levels)) => upload_levels(device, queue, &texture.name, &levels),
        Some(Err(e)) => placeholder_after(device, queue, texture, &e),
    }
}
/// Write a streamed texture's file into the GPU texture its placeholder was created as
/// ([`GpuRenderer::upload_released`]): the same surfaces and texels the build's own upload
/// writes ([`upload_texture`]), into the texture that already exists.
fn fill_uploaded(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    expected: &crate::scene::TextureData,
    bytes: &[u8],
) -> Result<(), String> {
    let target = texture.format();
    if sf_image::ktx2::Ktx2Image::is_ktx2(bytes) {
        // A curated file (or a block image written back as KTX2): the GPU's blocks, as the
        // curated path reads them.
        let blocks = crate::curated::blocks_of(bytes)?;
        if blocks.width != expected.width || blocks.height != expected.height {
            // The placeholder's shape came from another copy of the name: the picture is still
            // drawn, never a zeroed (black) texture (blackrect152).
            let image = blocks.decode_mip0().map_err(|e| e.to_string())?;
            return fill_decoded(queue, texture, image.width, image.height, &image.pixels);
        }
        if target != wgpu::TextureFormat::Rgba8UnormSrgb {
            return fill_blocks(queue, texture, &blocks);
        }
        let image = blocks.decode_mip0().map_err(|e| e.to_string())?;
        write_rgba(queue, texture, image.width, image.height, &image.pixels);
        return Ok(());
    }
    let (format, width, height) = sf_image::probe_shape(bytes).map_err(|e| e.to_string())?;
    let block = matches!(
        format,
        sf_image::PixelFormat::Bc1
            | sf_image::PixelFormat::Bc2
            | sf_image::PixelFormat::Bc3
            | sf_image::PixelFormat::Bc4
            | sf_image::PixelFormat::Bc5
            | sf_image::PixelFormat::Bc7
    );
    if width == expected.width
        && height == expected.height
        && block
        && target != wgpu::TextureFormat::Rgba8UnormSrgb
    {
        let blocks = sf_image::BlockImage::parse(bytes).map_err(|e| e.to_string())?;
        return fill_blocks(queue, texture, &blocks);
    }
    // The decoded path: RGBA8 plus the CPU mip chain, as `create_texture` builds it (and, for a
    // file whose size is not the placeholder's, the picture resampled to it).
    let image = sf_image::decode(bytes).map_err(|e| e.to_string())?;
    if width == expected.width
        && height == expected.height
        && target == wgpu::TextureFormat::Rgba8UnormSrgb
    {
        write_rgba(queue, texture, width, height, &image.pixels);
        return Ok(());
    }
    fill_decoded(queue, texture, image.width, image.height, &image.pixels)
}

/// The GPU block format a file's own blocks are written into as they are.
fn file_block_format(format: sf_image::PixelFormat) -> Option<wgpu::TextureFormat> {
    Some(match format {
        sf_image::PixelFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        sf_image::PixelFormat::Bc2 => wgpu::TextureFormat::Bc2RgbaUnormSrgb,
        sf_image::PixelFormat::Bc3 => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        sf_image::PixelFormat::Bc7 => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        sf_image::PixelFormat::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
        sf_image::PixelFormat::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
        _ => return None,
    })
}

/// A file's blocks into the streamed placeholder `texture`, every level of it written
/// (blackrect152). The file's own levels go in as they are when its format is the texture's;
/// the levels it does not carry (a one-level mod DDS under a ten-level placeholder) are made
/// from its level 0 ([`fill_levels_from`]). A level left unwritten is zeroed GPU memory, which a
/// BC1 texture samples as opaque black: the Greyfell monument of Resurrection 3.0.
fn fill_blocks(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    blocks: &sf_image::BlockImage,
) -> Result<(), String> {
    let same_format = file_block_format(blocks.format) == Some(texture.format());
    let written = if same_format {
        write_blocks(queue, texture, blocks)?
    } else {
        0
    };
    if written >= texture.mip_level_count() {
        return Ok(());
    }
    let image = blocks.decode_mip0().map_err(|e| e.to_string())?;
    fill_levels_from(
        queue,
        texture,
        image.width,
        image.height,
        &image.pixels,
        written,
    )
}

/// Decoded texels into the streamed placeholder `texture`, whatever its format and size: the
/// fallback when the file is not the shape the placeholder was made for.
fn fill_decoded(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    if texture.format() == wgpu::TextureFormat::Rgba8UnormSrgb {
        let (w, h) = (texture.width(), texture.height());
        let base = if (width, height) == (w, h) {
            rgba.to_vec()
        } else {
            crate::mip_fill::resample_nearest(rgba, width, height, w, h)
        };
        write_rgba(queue, texture, w, h, &base);
        return Ok(());
    }
    fill_levels_from(queue, texture, width, height, rgba, 0)
}

/// Levels `from..` of the block texture `texture`, made from the RGBA8 picture `rgba`
/// (resampled to the texture's size when it is not) by the box-filtered chain and encoded in
/// the texture's own block format ([`crate::mip_fill::encode_level`]).
fn fill_levels_from(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba: &[u8],
    from: u32,
) -> Result<(), String> {
    let (w, h) = (texture.width(), texture.height());
    let base = if (width, height) == (w, h) {
        rgba.to_vec()
    } else {
        crate::mip_fill::resample_nearest(rgba, width, height, w, h)
    };
    let chain = sf_image::mip_chain(&base, w, h).map_err(|e| e.to_string())?;
    let format = texture.format();
    let block_bytes = if matches!(
        format,
        wgpu::TextureFormat::Bc1RgbaUnormSrgb | wgpu::TextureFormat::Bc4RUnorm
    ) {
        8
    } else {
        16
    };
    for level in from..texture.mip_level_count() {
        let Some((lw, lh, pixels)) = chain.get(level as usize) else {
            return Err(format!("no level {level} in the made chain"));
        };
        let data = crate::mip_fill::encode_level(pixels, *lw, *lh, format)
            .ok_or_else(|| format!("no encoder for {format:?}"))?;
        let blocks_x = lw.div_ceil(4);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(blocks_x * block_bytes),
                rows_per_image: Some(lh.div_ceil(4)),
            },
            wgpu::Extent3d {
                width: *lw,
                height: *lh,
                depth_or_array_layers: 1,
            },
        );
    }
    Ok(())
}

/// Write RGBA8 texels and their mip chain into a texture made for the decoded path.
fn write_rgba(queue: &wgpu::Queue, texture: &wgpu::Texture, width: u32, height: u32, rgba8: &[u8]) {
    let mut base = rgba8.to_vec();
    crate::texprep::bleed_cut_out_colour(&mut base, width as usize, height as usize);
    let mut levels = vec![(width, height, base)];
    levels.extend(crate::texprep::mip_chain(
        levels.first().map_or(&[][..], |l| &l.2),
        width,
        height,
    ));
    for (level, (w, h, data)) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// [`create_block_texture`]'s writes, into a texture that already exists. Returns how many of
/// the texture's levels were written (the file's own, at most the texture's count).
fn write_blocks(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    blocks: &sf_image::BlockImage,
) -> Result<u32, String> {
    let format = texture.format();
    let block_bytes = if matches!(
        format,
        wgpu::TextureFormat::Bc1RgbaUnormSrgb | wgpu::TextureFormat::Bc4RUnorm
    ) {
        8
    } else {
        16
    };
    let usable = blocks
        .levels
        .iter()
        .take_while(|s| s.width >= 4 && s.height >= 4)
        .count()
        .max(1)
        .min(texture.mip_level_count() as usize);
    for (level, surface) in blocks.levels.iter().take(usable).enumerate() {
        let bytes_per_row = surface
            .blocks_x()
            .checked_mul(block_bytes)
            .ok_or_else(|| "block row size overflows".to_string())?;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &surface.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(surface.blocks_y()),
            },
            wgpu::Extent3d {
                width: surface.width,
                height: surface.height,
                depth_or_array_layers: 1,
            },
        );
    }
    Ok(usable.min(blocks.levels.len()) as u32)
}

/// The distance the engine measures a ground-foliage block at (0x00874C50): from the camera to
/// the block's centre, at the height the instance stands.
fn adorn_distance(eye: Vec3, block: [f32; 2], transform: &Mat4) -> f32 {
    let dx = eye.x - block[0];
    let dz = eye.z - block[1];
    let dy = eye.y - transform.0[3][1];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A refractive pane keeps its own pass whatever its block, its Decal Map's name or the
    /// black-sheet mark say (RENDER-01-R32-refract32-1): after the opaque pass, no ground decal,
    /// no coverage sheet, no shadow.
    #[test]
    fn a_refractive_pane_is_no_decal_sheet_or_caster() {
        let mut pane = crate::scene::Material::flat(Some("ice_decal".to_string()), [1.0; 4]);
        pane.shading =
            crate::scene::Shading::Refractive(crate::refract::Refractive::new(None, 1.2, None));
        pane.blend = Blend::Alpha;
        pane.coverage_sheet = true;
        let mut scene = Scene::empty();
        scene.materials.push(pane);
        assert_eq!(material_passes(&scene), vec![(Blend::Alpha, true)]);
        assert_eq!(ground_decal_materials(&scene), vec![false]);
        assert_eq!(sheet_materials(&scene, 4), vec![false]);
        assert_eq!(caster_materials(&scene), vec![false]);
    }

    /// RENDER-06-D51: the shadow mask is asked of the mesh, so a covering part casts with it; a
    /// glow keeps casting none (ours), and a mesh whose blocks are all see-through casts nothing.
    #[test]
    fn a_covering_part_casts_with_its_mesh_and_a_glow_does_not() {
        let block = |user: u8, mode: u8, opacity: u8, bias: u8| {
            let mut raw = vec![0u8; sf_assets::msb::MATERIAL_BLOCK_SIZE];
            raw[0x06] = user;
            raw[0x0A] = mode;
            raw[0x0B] = opacity;
            raw[0x0D] = bias;
            raw
        };
        let casts = |blocks: &[Vec<u8>]| {
            let mesh = blocks.iter().any(|b| Blend::block_in_shadow_mask(b));
            let mut scene = Scene::empty();
            for raw in blocks {
                let mut m = crate::scene::Material::from_block(None, None, raw);
                m.cast_with_mesh(mesh);
                scene.materials.push(m);
            }
            caster_materials(&scene)
        };
        let trunk = block(1, 0, 255, 0);
        // Trunk, leaf card, ice sheet, halo.
        assert_eq!(
            casts(&[
                trunk,
                block(1, 2, 255, 0),
                block(1, 6, 149, 0),
                block(1, 7, 255, 0)
            ]),
            [true, true, true, false]
        );
        assert_eq!(casts(&[block(1, 2, 255, 0)]), [false]);
        // The flag bits and the depth bias put a see-through mesh in the mask by themselves.
        for raw in [
            block(3, 2, 128, 0),
            block(5, 2, 255, 0),
            block(1, 2, 255, 1),
        ] {
            assert_eq!(casts(&[raw]), [true]);
        }
    }

    /// The decoded textures' levels made on worker threads (perf-r68) are the levels the inline
    /// path makes, in batch order, with the bad texture's error kept and the others untouched.
    #[test]
    fn prepared_levels_equal_the_inline_levels_in_order() {
        let picture = |name: &str, w: u32, h: u32, seed: u32| {
            let rgba: Vec<u8> = (0..w * h * 4)
                .map(|i| {
                    let v = i.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 24;
                    // Every fourth byte is alpha: a few cut-out holes for the bleed.
                    if i % 4 == 3 && v < 40 {
                        0
                    } else {
                        v as u8
                    }
                })
                .collect();
            crate::scene::TextureData {
                name: name.to_string(),
                width: w,
                height: h,
                pixels: crate::scene::TexturePixels::rgba(rgba),
                verdicts: None,
            }
        };
        let mut batch: Vec<crate::scene::TextureData> = (0..13)
            .map(|i| picture(&format!("t{i}"), 8 << (i % 4), 8 << (i % 3), i))
            .collect();
        // A picture whose texels do not fill its size: an error, as inline.
        batch.push(crate::scene::TextureData {
            name: "short".to_string(),
            width: 4,
            height: 4,
            pixels: crate::scene::TexturePixels::rgba(vec![0; 12]),
            verdicts: None,
        });
        // More textures than the window, so the workers wait for the loop.
        let more: Vec<crate::scene::TextureData> = (0..(PREP_AHEAD as u32 * 2))
            .map(|i| picture(&format!("m{i}"), 16, 8, 100 + i))
            .collect();
        batch.extend(more);
        let check = |from: usize, step: usize| {
            let threaded: Vec<(usize, Option<R<Levels>>)> =
                with_decoded_ahead(&batch, from, true, false, |take| {
                    (from..batch.len())
                        .step_by(step)
                        .map(|i| (i, take(i)))
                        .collect()
                });
            for (i, made) in threaded {
                let t = &batch[i];
                match (made, decoded_levels(t, true)) {
                    (Some(Ok(a)), Some(Ok(b))) => assert!(a == b, "{}: levels differ", t.name),
                    (Some(Err(_)), Some(Err(_))) => assert_eq!(t.name, "short"),
                    (made, inline) => assert!(
                        made.is_none() && inline.is_none(),
                        "{}: threaded and inline disagree",
                        t.name
                    ),
                }
            }
        };
        check(0, 1);
        // A growth starts part way; a loop that skips indices still gets every one it asks for
        // and ends (the workers are closed, not left waiting).
        check(5, 1);
        check(0, 3);
    }

    /// gpumem-r60: a device made in a test keeps wgpu's panic (the exit-on-error handler is the
    /// apps' opt-in), so a validation error fails the one test that caused it and the rest of the
    /// binary runs on. A buffer with no usage is a validation error.
    #[test]
    fn a_validation_error_panics_in_a_test_instead_of_exiting() {
        assert!(!EXIT_ON_DEVICE_ERROR.load(std::sync::atomic::Ordering::Relaxed));
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _bad = context.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("invalid on purpose"),
                size: 16,
                usage: wgpu::BufferUsages::empty(),
                mapped_at_creation: false,
            });
            context.queue.submit(std::iter::empty());
            let _ = context.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
        }));
        assert!(caught.is_err(), "the validation error must panic this test");
    }

    /// gpumem-r60: an out-of-memory error ends the run with the environment's exit code and words,
    /// any other error stays a failure of the run.
    #[test]
    fn device_errors_map_to_exit_codes() {
        let oom = wgpu::Error::OutOfMemory {
            source: Box::new(std::io::Error::other("no memory")),
        };
        let (line, code) = describe_device_error(&oom);
        assert_eq!(code, EXIT_GPU_OUT_OF_MEMORY);
        assert!(line.starts_with("environment: GPU out of memory"));
        let bad = wgpu::Error::Validation {
            source: Box::new(std::io::Error::other("bad")),
            description: "bad bind group".into(),
        };
        let (line, code) = describe_device_error(&bad);
        assert_eq!(code, 101);
        assert!(line.contains("bad bind group"));
    }

    /// RENDER-03-22: the original sky draws no modern deck; the modern sky keeps it, and a world
    /// without a sky has neither.
    #[test]
    fn the_original_sky_has_no_modern_deck() {
        let original = crate::classic::ClassicLook {
            sky: true,
            ..Default::default()
        };
        assert!(!modern_deck(true, original));
        assert!(!modern_deck(true, crate::classic::ClassicLook::ORIGINAL));
        assert!(modern_deck(true, crate::classic::ClassicLook::default()));
        assert!(!modern_deck(false, crate::classic::ClassicLook::default()));
        // The classic water or light alone keep the modern sky and its deck.
        let water_light = crate::classic::ClassicLook {
            water: true,
            light: true,
            sky: false,
        };
        assert!(modern_deck(true, water_light));
    }

    /// RENDER-06-J7: only figures are flagged out of the sun's shadow map; objects, buildings and
    /// the ground keep receiving it, and the shader reads the flag.
    #[test]
    fn figure_nodes_collect_scene_order_and_the_first_node_per_mesh() {
        // cpuframe-r46: the skinner's per-figure frame lookup used to rescan every node
        // for every posed figure; the map keeps the same node a linear find returned -
        // the first Figure node in scene order for that mesh.
        let node = |mesh: usize, kind: NodeKind| crate::scene::Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind,
            label: String::new(),
            skinned: false,
        };
        let nodes = vec![
            node(0, NodeKind::Object),
            node(1, NodeKind::Figure),
            node(1, NodeKind::Figure),
            node(0, NodeKind::Figure),
            node(2, NodeKind::Terrain),
            node(2, NodeKind::Figure),
        ];
        let mut order = Vec::new();
        let mut first_of_mesh = BTreeMap::new();
        collect_figure_nodes(&nodes, &mut order, &mut first_of_mesh);
        assert_eq!(order, vec![1, 2, 3, 5]);
        // The first figure node in scene order per mesh - what the linear find found.
        let linear_first = |mesh: usize| {
            nodes
                .iter()
                .enumerate()
                .find(|(_, n)| n.mesh == mesh && n.kind == NodeKind::Figure)
                .map(|(i, _)| i)
        };
        for mesh in 0..4 {
            assert_eq!(first_of_mesh.get(&mesh).copied(), linear_first(mesh));
        }
    }

    #[test]
    fn a_figure_takes_no_cast_shadow_and_everything_else_does() {
        assert_eq!(
            instance_params(false, 0.25, 3.0, Some(NodeKind::Figure)),
            [1.0, 0.25, 3.0, 1.0]
        );
        for kind in [Some(NodeKind::Object), Some(NodeKind::Terrain), None] {
            assert_eq!(instance_params(false, 0.0, 0.0, kind)[3], 0.0, "{kind:?}");
        }
        assert_eq!(instance_params(true, 0.0, 0.0, None)[0], 0.0);
        let source = crate::shaders::object_source();
        assert!(source.contains("out.figure = inst.params.w;"));
        assert!(source.contains("select(sun_visibility(in.light_pos), 1.0, in.figure > 0.5)"));
    }

    #[test]
    fn the_sun_box_holds_its_centre_and_orders_depth_along_the_light() {
        let sun = Vec3::new(0.91, 0.41, 0.0).normalize_or(Vec3::Y);
        let centre = Vec3::new(96.6, 20.0, 366.8);
        let m = sun_view_projection(sun, centre, 72.0);
        let c = m.transform_point4(centre);
        assert!(c[0].abs() < 0.01 && c[1].abs() < 0.01, "{c:?}");
        assert!(c[2] > 0.0 && c[2] < 1.0);
        // A point towards the sun is nearer the light (smaller depth).
        let up_sun = m.transform_point4(centre + sun.scale(10.0));
        assert!(up_sun[2] < c[2]);
        // The box is 72 units to each side, across the light.
        let side = m.transform_point4(centre + Vec3::new(0.0, 0.0, 72.0));
        assert!((side[0].abs() - 1.0).abs() < 0.02, "{side:?}");
    }

    /// RENDER-02-20 (src 0x0088A390): the shadow light's vertical part is floored at 0.2618, so
    /// a sun lower than about 15 degrees casts at 15; a higher one casts along itself.
    #[test]
    fn the_shadow_light_never_sits_lower_than_the_engines_floor() {
        let deg = |d: f32| {
            let r = d.to_radians();
            Vec3::new(r.cos(), r.sin(), 0.0)
        };
        let elevation = |v: Vec3| v.y.asin().to_degrees();
        let floor = SHADOW_MIN_VERTICAL.asin().to_degrees();
        for low in [0.5_f32, 5.0, 10.0, 14.0] {
            let cast = shadow_light_direction(deg(low));
            assert!((cast.length() - 1.0).abs() < 1e-5);
            // The floor is on the pre-normalised vector, so it lands a hair under its own arcsine.
            assert!(
                elevation(cast) >= 14.5 && elevation(cast) <= floor + 1e-3,
                "{low}: {cast:?}"
            );
        }
        for high in [16.0_f32, 45.0, 74.0, 90.0] {
            let cast = shadow_light_direction(deg(high));
            assert!((elevation(cast) - high).abs() < 1e-3, "{high}: {cast:?}");
        }
        // The horizontal direction survives: the shadow still falls away from the sun.
        let cast = shadow_light_direction(Vec3::new(-1.0, 0.0, 0.0));
        assert!(cast.x < 0.0 && cast.y > 0.0);
    }

    /// RENDER-01-71: with the day running between the ticks the light is still
    /// taken anew only a tick at a time (the sky cube redraws when it changes); a held day, a
    /// jump and midnight behave.
    #[test]
    fn the_light_moves_a_tick_at_a_time() {
        let tick = 1.0 / sf_view::DAY_TICKS as f32;
        let start = 0.5;
        let mut held = None;
        let mut taken = 0;
        // Ten ticks drawn at nine frames each.
        for frame in 0..90 {
            let day = held_light_day(held, start + frame as f32 / 9.0 * tick);
            taken += u32::from(held != Some(day));
            held = Some(day);
        }
        assert!((9..=11).contains(&taken), "{taken}");
        // The same day again is the same light; a jump back and past midnight are taken.
        assert_eq!(held_light_day(Some(0.5), 0.5), 0.5);
        assert_eq!(held_light_day(Some(0.5), 0.25), 0.25);
        assert_eq!(held_light_day(Some(0.999_99), 0.000_2), 0.000_2);
    }

    /// Round 39 I7: a swaying material's plant height is the top of the mesh that draws it, in
    /// the renderer-space mesh's `y`; a material no swaying mesh uses reads 0.
    #[test]
    fn a_swaying_material_knows_its_plants_height() {
        use crate::scene::{Material, Mesh, SubMeshRange, Vertex};
        let vertex = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        let mesh = |tops: &[f32], material: usize| Mesh {
            name: "m".into(),
            vertices: tops.iter().map(|y| vertex(1.0, *y, 30.0)).collect(),
            indices: vec![0, 0, 0],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 3,
                material,
            }],
            skin: None,
        };
        let mut tree = Material::flat(Some("tree".to_string()), [1.0; 4]);
        tree.classify(0, Some("nature_tree_pine_large"), None);
        let rock = Material::flat(Some("rock".to_string()), [1.0; 4]);
        // A tree 9.5 units tall (its north-south offset of 30 is not its height), a rock.
        let heights = plant_heights_of(
            &[mesh(&[0.0, 9.5, 3.0], 0), mesh(&[40.0], 1)],
            &[tree, rock],
        );
        assert_eq!(heights, vec![9.5, 0.0]);
    }

    #[test]
    fn noon_light_keeps_a_valid_view() {
        let m = sun_view_projection(Vec3::Y, Vec3::ZERO, 50.0);
        assert!(m.is_finite());
        let p = m.transform_point4(Vec3::new(10.0, 0.0, 0.0));
        assert!((p[0].abs() - 0.2).abs() < 0.01 || (p[1].abs() - 0.2).abs() < 0.01);
    }

    #[test]
    fn a_swaying_tree_casts_into_the_frame_map_and_a_still_object_into_the_kept_one() {
        // RENDER-01-30: the vis-r26 exclusion of swaying meshes lost every tree's shadow. A tree
        // is an object whose crown sways, so it is a moving caster; a building (no sway) stays in
        // the kept map, and a figure walks.
        assert!(caster_moves(NodeKind::Object, true));
        assert!(!caster_moves(NodeKind::Object, false));
        assert!(caster_moves(NodeKind::Figure, false));
        // The pieces of a collapsing building change pose every frame: no kept shadow.
        assert!(caster_moves(NodeKind::Debris, false));
        assert!(caster_moves(NodeKind::Figure, true));
    }

    #[test]
    fn a_snapped_sun_box_stays_put_within_one_step() {
        let sun = Vec3::new(0.6, 0.8, 0.0).normalize_or(Vec3::Y);
        let a = sun_view_projection_snapped(sun, Vec3::new(100.0, 20.0, 300.0), 80.0, 8.0);
        let b = sun_view_projection_snapped(sun, Vec3::new(101.0, 20.0, 300.5), 80.0, 8.0);
        assert_eq!(a.to_arrays(), b.to_arrays());
        let c = sun_view_projection_snapped(sun, Vec3::new(130.0, 20.0, 300.0), 80.0, 8.0);
        assert_ne!(a.to_arrays(), c.to_arrays());
    }

    #[test]
    fn the_terrain_is_cut_into_squares_that_keep_every_triangle() {
        let side = 100u16;
        let heights = vec![0u16; usize::from(side) * usize::from(side)];
        let mesh = crate::terrain::terrain_mesh_from_height_field(
            side,
            &heights,
            crate::terrain::TerrainScale::ENGINE,
        )
        .unwrap();
        let (indices, chunks) = chunk_terrain(&mesh);
        assert_eq!(indices.len(), mesh.indices.len());
        // 99 quads of 1.4 units = 138.6 units: four squares of 44.8 per side.
        assert_eq!(chunks.len(), 16);
        let total: u32 = chunks.iter().map(|c| c.count).sum();
        assert_eq!(total as usize, indices.len());
        let first = chunks[0];
        assert!(first.hi.x <= 44.8 + 1.5 && first.lo.x >= -1.5, "{first:?}");
    }

    /// The culling set's front face (RENDER-01-29 4d): a mesh-space triangle wound the data's
    /// way (`dot(normal, (b - a) x (c - a)) < 0`, the `box.msb` golden's face with normal
    /// `(0, -1, 0)`) and facing the eye comes out clockwise on screen through the y/z swap, a
    /// placed object's node transform and the camera, so `FrontFace::Cw` keeps it and
    /// `Face::Back` culls the same face seen from behind.
    #[test]
    fn a_left_handed_front_face_is_clockwise_on_screen() {
        use crate::std_camera::to_render;
        const CELL: sf_view::Cell = sf_view::Cell::new(10, 10);
        let normal = Vec3::new(0.0, -1.0, 0.0);
        let tri = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
        ];
        assert!(normal.dot((tri[1] - tri[0]).cross(tri[2] - tri[0])) < 0.0);
        // `side` 1 looks from the face's normal side, -1 from behind; the eye stands a little up.
        let screen_area = |side: f32, angle: u16| {
            let node = crate::objects::object_transform(CELL, 0.0, angle);
            let world: Vec<Vec3> = tri
                .iter()
                .map(|p| node.transform_point(to_render(*p)))
                .collect();
            let centre = (world[0] + world[1] + world[2]).scale(1.0 / 3.0);
            let facing = node.transform_vector(to_render(normal));
            let eye = centre + facing.scale(8.0 * side) + Vec3::new(0.0, 3.0, 0.0);
            let vp = crate::camera::Camera::look_at(eye, centre, Vec3::Y).view_projection(1.0);
            let ndc: Vec<[f32; 2]> = world
                .iter()
                .map(|p| {
                    let [x, y, _, w] = vp.transform_point4(*p);
                    [x / w, y / w]
                })
                .collect();
            (ndc[1][0] - ndc[0][0]) * (ndc[2][1] - ndc[0][1])
                - (ndc[1][1] - ndc[0][1]) * (ndc[2][0] - ndc[0][0])
        };
        for angle in [0u16, 90, 200] {
            assert!(screen_area(1.0, angle) < 0.0, "front, angle {angle}");
            assert!(screen_area(-1.0, angle) > 0.0, "back, angle {angle}");
        }
        let p = culling_primitive(wgpu::PrimitiveState::default());
        assert_eq!(p.front_face, wgpu::FrontFace::Cw);
        assert_eq!(p.cull_mode, Some(wgpu::Face::Back));
        assert_eq!(
            pipeline_for(Blend::Alpha, false, false, true, true),
            PIPELINE_SET + 4
        );
        assert_eq!(
            pipeline_for(Blend::Opaque, true, true, false, true),
            SHEET_PIPELINE
        );
        // A material with ZENABLE off (RENDER-01-29 4c) takes the no-depth-test set, its own
        // blend/write/cull cell.
        assert_eq!(
            pipeline_for(Blend::Alpha, false, false, true, false),
            NODEPTH_PIPELINE + PIPELINE_SET + 4
        );
        assert_eq!(
            pipeline_for(Blend::Opaque, true, true, false, false),
            NODEPTH_PIPELINE + SHEET_PIPELINE
        );
    }

    #[test]
    fn boxes_and_spheres_are_culled_against_the_view() {
        let camera = crate::camera::Camera::look_at(
            Vec3::new(0.0, 10.0, 0.0),
            Vec3::new(0.0, 10.0, 10.0),
            Vec3::Y,
        )
        .with_clip(0.5, 100.0);
        let planes = frustum_planes(&camera.view_projection(16.0 / 9.0));
        assert!(sphere_inside(&planes, Vec3::new(0.0, 10.0, 50.0), 1.0));
        assert!(!sphere_inside(&planes, Vec3::new(0.0, 10.0, -20.0), 1.0));
        assert!(!sphere_inside(&planes, Vec3::new(0.0, 10.0, 150.0), 1.0));
        assert!(box_inside(
            &planes,
            Vec3::new(-5.0, 0.0, 20.0),
            Vec3::new(5.0, 20.0, 30.0)
        ));
        assert!(!box_inside(
            &planes,
            Vec3::new(-5.0, 0.0, -30.0),
            Vec3::new(5.0, 20.0, -20.0)
        ));
        assert_eq!(
            box_distance(
                Vec3::ZERO,
                Vec3::new(3.0, -1.0, -1.0),
                Vec3::new(4.0, 1.0, 1.0)
            ),
            3.0
        );
    }

    #[test]
    fn nodes_group_by_mesh_in_index_order() {
        let mut scene = Scene::empty();
        for mesh in [2usize, 0, 2, 1, 0] {
            scene.nodes.push(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: String::new(),
                skinned: false,
            });
        }
        let mut nodes = vec![0, 1, 2, 3, 4];
        let mesh_per_node: Vec<usize> = scene.nodes.iter().map(|n| n.mesh).collect();
        let mut runs = Vec::new();
        group_by_mesh_into(&mesh_per_node, &mut nodes, &mut runs);
        assert_eq!(nodes, vec![1, 4, 3, 0, 2]);
        assert_eq!(runs, vec![(0, 0, 2), (1, 2, 1), (2, 3, 2)]);
    }

    /// A one-triangle model with a one-texel texture.
    fn add_triangle(scene: &mut Scene, name: &str, x: f32) {
        add_textured_triangle(
            scene,
            name,
            x,
            1,
            1,
            crate::scene::TexturePixels::rgba(vec![200, 100, 50, 255]),
        );
    }

    /// A one-triangle model textured with `pixels` (a `width × height` texture).
    fn add_textured_triangle(
        scene: &mut Scene,
        name: &str,
        x: f32,
        width: u32,
        height: u32,
        pixels: crate::scene::TexturePixels,
    ) {
        let vertex = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        let mesh = crate::scene::Mesh {
            name: name.to_string(),
            vertices: vec![
                vertex([x, 0.0, 0.0]),
                vertex([x + 1.0, 0.0, 0.0]),
                vertex([x, 1.0, 0.0]),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::scene::SubMeshRange {
                first_index: 0,
                index_count: 3,
                material: 0,
            }],
            skin: None,
        };
        let mut material = crate::scene::Material::flat(Some(name.to_string()), [1.0; 4]);
        material.texture = Some(0);
        let texture = crate::scene::TextureData {
            name: name.to_string(),
            width,
            height,
            pixels,
            verdicts: None,
        };
        let mesh = scene.add_model(mesh, vec![material], vec![texture]);
        scene.push_node(crate::scene::Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Figure,
            label: name.to_string(),
            skinned: false,
        });
    }

    /// polish12 render12 (owner 11-25: "two overlapping building decals are still clipping back
    /// and forth"): a ground decal never writes depth, whatever its block's flag says, and a
    /// decal part is found by its material's name when its texture is not named a decal; any
    /// other blended or opaque material keeps its own depth write.
    #[test]
    fn a_ground_decal_never_writes_depth() {
        let mut scene = Scene::empty();
        add_triangle(&mut scene, "building_human_house_decal", 0.0);
        add_triangle(&mut scene, "building_orc_swarm_id3", 2.0);
        add_triangle(&mut scene, "tree_leaves", 4.0);
        add_triangle(&mut scene, "house_wall", 6.0);
        for m in scene.materials.iter_mut() {
            m.depth_write = true;
            m.blend = Blend::Alpha;
        }
        // The swarm's decal part: its texture has no "decal", its material carries the part's
        // name (`objects::append_part`).
        if let Some(m) = scene.materials.get_mut(1) {
            m.name = Some("building_orc_swarm_decal".to_string());
        }
        if let Some(m) = scene.materials.get_mut(3) {
            m.blend = Blend::Opaque;
        }
        let passes = material_passes(&scene);
        assert_eq!(
            passes,
            vec![
                (Blend::Alpha, false),
                (Blend::Alpha, false),
                (Blend::Alpha, true),
                (Blend::Opaque, true),
            ]
        );
    }

    /// A 4×4 BC1 block whose four-colour form is solid red (`c0 = c1 = 0xF800`, index 0).
    fn red_bc1_block() -> Vec<u8> {
        let mut block = Vec::with_capacity(8);
        block.extend_from_slice(&0xF800u16.to_le_bytes());
        block.extend_from_slice(&0xF800u16.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block
    }

    /// An 8×8 BC1 image with the file's own two-level chain: 4 blocks, then 1.
    fn red_bc1_8x8() -> sf_image::BlockImage {
        let mut payload = Vec::new();
        for _ in 0..4 {
            payload.extend_from_slice(&red_bc1_block());
        }
        payload.extend_from_slice(&red_bc1_block());
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DDS ");
        bytes.extend_from_slice(&124u32.to_le_bytes());
        bytes.extend_from_slice(&0x0008_1007u32.to_le_bytes());
        bytes.extend_from_slice(&8u32.to_le_bytes()); // height
        bytes.extend_from_slice(&8u32.to_le_bytes()); // width
        bytes.extend_from_slice(&0u32.to_le_bytes()); // pitch
        bytes.extend_from_slice(&0u32.to_le_bytes()); // depth
        bytes.extend_from_slice(&2u32.to_le_bytes()); // mip count
        bytes.extend_from_slice(&[0u8; 44]); // reserved1
        bytes.extend_from_slice(&32u32.to_le_bytes()); // pixel format size
        bytes.extend_from_slice(&4u32.to_le_bytes()); // DDPF_FOURCC
        bytes.extend_from_slice(b"DXT1");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // rgb bit count
        bytes.extend_from_slice(&[0u8; 16]); // masks
        bytes.extend_from_slice(&0x1000u32.to_le_bytes()); // caps
        bytes.extend_from_slice(&[0u8; 16]); // caps2..reserved2
        bytes.extend_from_slice(&payload);
        sf_image::BlockImage::parse(&bytes).unwrap()
    }

    /// The centre pixel of a 64×32 offscreen frame.
    fn centre_pixel(frame: &Frame) -> [u8; 4] {
        let at =
            ((frame.height / 2) as usize * frame.width as usize + (frame.width / 2) as usize) * 4;
        [
            frame.rgba8[at],
            frame.rgba8[at + 1],
            frame.rgba8[at + 2],
            frame.rgba8[at + 3],
        ]
    }

    /// [`placeholder_texture`]'s texture (same format and level count), readable back.
    fn readable_placeholder(
        device: &wgpu::Device,
        texture: &crate::scene::TextureData,
    ) -> wgpu::Texture {
        let format = scene_texture_format(texture, true);
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(&texture.name),
            size: wgpu::Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: scene_texture_levels(format, texture.width, texture.height),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// The block bytes of `level` of a BC1 `texture`, read back from the GPU.
    fn read_bc1_level(context: &GpuContext, texture: &wgpu::Texture, level: u32) -> Vec<u8> {
        let (w, h) = (
            (texture.width() >> level).max(1),
            (texture.height() >> level).max(1),
        );
        let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
        let row = (bx * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = context.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bc1 level readback"),
            size: u64::from(row * by),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(by),
                },
            },
            wgpu::Extent3d {
                width: bx * 4,
                height: by * 4,
                depth_or_array_layers: 1,
            },
        );
        context.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = context.device.poll(wgpu::PollType::wait_indefinitely());
        let mapped = slice.get_mapped_range().unwrap();
        let mut out = Vec::new();
        for y in 0..by as usize {
            let start = y * row as usize;
            out.extend_from_slice(&mapped[start..start + bx as usize * 8]);
        }
        out
    }

    /// The Greyfell black rectangle (blackrect152): a streamed placeholder has the whole chain
    /// its size allows (256x256 BC1: 7 levels), a mod's DDS ships one level. Every level must be
    /// written after the fill; a zeroed BC1 level samples as opaque black from the game camera.
    #[test]
    fn a_one_level_file_fills_every_level_of_its_streamed_placeholder() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        if !context
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            return;
        }
        let pixels: Vec<u8> = (0..256 * 256).flat_map(|_| [200u8, 120, 40, 255]).collect();
        let one_level =
            sf_image::encode_dds(&[(256, 256, pixels)], sf_image::DdsWriteFormat::Bc1).unwrap();
        let shape = crate::scene::TextureData::streamed(
            "mod_one_level",
            256,
            256,
            sf_image::PixelFormat::Bc1,
        )
        .unwrap();
        // Both ways in: the file as shipped (the fill's own completion) and as the window's
        // reader threads hand it over (`mip_fill::complete_chain`).
        let completed = crate::mip_fill::complete_chain(&one_level).unwrap();
        for bytes in [&one_level, &completed] {
            let texture = readable_placeholder(&context.device, &shape);
            assert_eq!(texture.mip_level_count(), 7);
            fill_uploaded(&context.queue, &texture, &shape, bytes).unwrap();
            for level in 0..texture.mip_level_count() {
                let blocks = read_bc1_level(&context, &texture, level);
                assert!(
                    blocks.iter().any(|b| *b != 0),
                    "level {level} was left zeroed (opaque black)"
                );
            }
        }
        // A file that is not the placeholder's size or format still draws its picture.
        let other = sf_image::encode_dds(
            &[(64, 64, vec![50u8; 64 * 64 * 4])],
            sf_image::DdsWriteFormat::Bc3,
        )
        .unwrap();
        let texture = readable_placeholder(&context.device, &shape);
        fill_uploaded(&context.queue, &texture, &shape, &other).unwrap();
        for level in 0..texture.mip_level_count() {
            assert!(read_bc1_level(&context, &texture, level)
                .iter()
                .any(|b| *b != 0));
        }
    }

    /// MIPS-NOSTREAM: the non-streamed load gives a one-level mod DDS the same whole chain the
    /// streamed placeholder has (256x256 BC1: 7 levels), filled by the same `fill_blocks`, so a
    /// distant mod texture samples the same in both loads. A full shipped chain keeps its count.
    #[test]
    fn a_one_level_file_gets_the_streamed_chain_in_the_non_streamed_load() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        if !context
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            return;
        }
        let pixels: Vec<u8> = (0..256 * 256).flat_map(|_| [200u8, 120, 40, 255]).collect();
        let one_level =
            sf_image::encode_dds(&[(256, 256, pixels.clone())], sf_image::DdsWriteFormat::Bc1)
                .unwrap();
        let blocks = sf_image::BlockImage::parse(&one_level).unwrap();
        assert_eq!(blocks.levels.len(), 1);
        let texture =
            create_block_texture(&context.device, &context.queue, "mod_one_level", &blocks)
                .unwrap();
        assert_eq!(texture.mip_level_count(), 7);
        let full =
            sf_image::write_dds(&pixels, 256, 256, sf_image::DdsWriteFormat::Bc1, true).unwrap();
        let blocks = sf_image::BlockImage::parse(&full).unwrap();
        let texture =
            create_block_texture(&context.device, &context.queue, "full_chain", &blocks).unwrap();
        assert_eq!(texture.mip_level_count(), 7);
    }

    #[test]
    fn a_bc_texture_uploads_natively_and_samples_like_the_decoded_form() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let render = |width: u32, height: u32, pixels: crate::scene::TexturePixels| {
            let mut scene = Scene::empty();
            add_textured_triangle(&mut scene, "bc", 0.0, width, height, pixels);
            let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
            // Straight at the triangle's centre, near enough that it fills the frame's middle.
            renderer.set_camera(
                crate::camera::Camera::look_at(
                    Vec3::new(0.33, 0.33, -3.0),
                    Vec3::new(0.33, 0.33, 0.0),
                    Vec3::Y,
                )
                .with_clip(0.1, 100.0),
            );
            renderer
                .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
                .unwrap()
        };

        let blocks = red_bc1_8x8();
        assert_eq!(blocks.levels.len(), 2, "the file's own chain is kept");
        let native = render(8, 8, crate::scene::TexturePixels::blocks(blocks.clone()));
        // The same blocks through the decoded path: the two pictures must agree (the GPU's
        // BC decode is the decode the CPU path performs, modulo a 1-ULP rounding difference).
        let decoded = blocks.decode_mip0().unwrap();
        let fallback = render(8, 8, crate::scene::TexturePixels::rgba(decoded.pixels));
        let (a, b) = (centre_pixel(&native), centre_pixel(&fallback));
        assert!(
            a[0] > 200 && a[1] < 40 && a[2] < 40,
            "the sampled block is red: {a:?}"
        );
        for (x, y) in a.iter().zip(&b) {
            assert!(
                x.abs_diff(*y) <= 1,
                "native {a:?} vs decoded {b:?} differ by more than a rounding step"
            );
        }
    }

    /// The failing shape (`building_human_woodcutterhut_id1`): block textures uploaded, their
    /// pixels released, then the renderer rebuilt from the same scene (a save/load). The rebuild
    /// reuses the held GPU textures; without a renderer to reuse it falls back to a placeholder
    /// instead of aborting with "carries no mip surface".
    #[test]
    fn a_rebuild_after_the_pixels_were_released_neither_aborts_nor_loses_the_texture() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        add_textured_triangle(
            &mut scene,
            "hut",
            0.0,
            8,
            8,
            crate::scene::TexturePixels::blocks(red_bc1_8x8()),
        );
        let first = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(first.release_texture_data(&mut scene) > 0);
        assert!(scene.textures.iter().all(pixels_released));
        // Reusing the held texture: no abort, and the texture is drawn red as before.
        let mut again = GpuRenderer::new_reusing(&context, &scene, format, Some(&first)).unwrap();
        again.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(0.33, 0.33, -3.0),
                Vec3::new(0.33, 0.33, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let frame = again
            .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
            .unwrap();
        let p = centre_pixel(&frame);
        assert!(p[0] > 200 && p[1] < 40, "still the red texture: {p:?}");
        // Nothing to reuse: a placeholder, not an error.
        assert!(GpuRenderer::new(&context, &scene, format).is_ok());
    }

    /// PERF-01-SCENE-47: a same-map reload takes the old renderer's textures by name and size, so
    /// the streamed upload has nothing to do, and releasing the old renderer with them *kept*
    /// leaves the shared copy whole (`destroy` on it would gut the new renderer).
    #[test]
    fn a_same_map_reload_shares_the_textures_and_the_old_renderer_keeps_them_alive() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        add_textured_triangle(
            &mut scene,
            "hut",
            0.0,
            8,
            8,
            crate::scene::TexturePixels::blocks(red_bc1_8x8()),
        );
        let first = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(first.release_texture_data(&mut scene) > 0);
        let key = (
            scene.textures[0].name.clone(),
            scene.textures[0].width,
            scene.textures[0].height,
        );
        // The reload shares the old renderer's handle: nothing is uploaded.
        let shared = first.share_textures();
        assert!(
            shared
                .iter()
                .any(|s| (s.name.clone(), s.width, s.height) == key),
            "the held texture is offered to share"
        );
        let mut reloaded =
            GpuRenderer::new_deferred_ground_sharing(&context, &scene, format, &shared).unwrap();
        let mut at = 0;
        let (bytes, done) = reloaded.upload_released_slice(
            &context.device,
            &context.queue,
            &scene,
            &|_| None,
            &mut at,
            crate::vram::SliceBudget::default(),
        );
        assert!(done, "one slice covers a fully shared scene");
        assert_eq!(bytes, 0, "a shared texture is not uploaded again");
        // Releasing the old renderer with the key kept keeps the shared texture: the reloaded
        // renderer still draws it red.
        let mut first = first;
        first.release_scene_except(&context.device, std::slice::from_ref(&key));
        reloaded.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(0.33, 0.33, -3.0),
                Vec3::new(0.33, 0.33, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let frame = reloaded
            .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
            .unwrap();
        let p = centre_pixel(&frame);
        assert!(
            p[0] > 200 && p[1] < 40,
            "the shared texture survived the old renderer's release: {p:?}"
        );
    }

    /// PERF-01-SCENE-47: a building placed after a same-map reload brings a file the reload took
    /// from the old renderer once more, as a texture of its own. It is filled from its file; it
    /// was skipped as "already there" and the building stood black.
    #[test]
    fn a_file_the_reload_shared_is_filled_again_for_a_later_growth() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        let hut = |scene: &mut Scene, x: f32| {
            let texture =
                crate::scene::TextureData::streamed("hut", 16, 16, sf_image::PixelFormat::Bc1)
                    .unwrap();
            add_textured_triangle(scene, "hut", x, 16, 16, texture.pixels);
        };
        hut(&mut scene, 0.0);
        let file = red_bc1_16x16_dds();
        let source = |name: &str| (name == "hut").then(|| file.clone());
        let first = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(first.upload_released(&context.device, &context.queue, &scene, &source) > 0);
        let shared = first.share_textures();
        let mut reloaded =
            GpuRenderer::new_deferred_ground_sharing(&context, &scene, format, &shared).unwrap();
        assert_eq!(
            reloaded.upload_released(&context.device, &context.queue, &scene, &source),
            0,
            "the reload shares the file"
        );
        hut(&mut scene, 2.0);
        assert!(reloaded.extend(&context, &scene).unwrap(), "it grows");
        assert!(
            reloaded.upload_released(&context.device, &context.queue, &scene, &source) > 0,
            "the new building's texture is filled"
        );
        reloaded.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(2.33, 0.33, -3.0),
                Vec3::new(2.33, 0.33, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let frame = reloaded
            .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
            .unwrap();
        let p = centre_pixel(&frame);
        assert!(p[0] > 200 && p[1] < 40, "the new building is red: {p:?}");
    }

    /// A 16×16 BC1 image with the file's three-level chain (16, 8, 4): 16 blocks, 4, then 1.
    fn red_bc1_16x16_dds() -> Vec<u8> {
        let mut payload = Vec::new();
        for _ in 0..(16 + 4 + 1) {
            payload.extend_from_slice(&red_bc1_block());
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DDS ");
        bytes.extend_from_slice(&124u32.to_le_bytes());
        bytes.extend_from_slice(&0x0008_1007u32.to_le_bytes());
        bytes.extend_from_slice(&16u32.to_le_bytes()); // height
        bytes.extend_from_slice(&16u32.to_le_bytes()); // width
        bytes.extend_from_slice(&0u32.to_le_bytes()); // pitch
        bytes.extend_from_slice(&0u32.to_le_bytes()); // depth
        bytes.extend_from_slice(&3u32.to_le_bytes()); // mip count
        bytes.extend_from_slice(&[0u8; 44]); // reserved1
        bytes.extend_from_slice(&32u32.to_le_bytes()); // pixel format size
        bytes.extend_from_slice(&4u32.to_le_bytes()); // DDPF_FOURCC
        bytes.extend_from_slice(b"DXT1");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // rgb bit count
        bytes.extend_from_slice(&[0u8; 16]); // masks
        bytes.extend_from_slice(&0x1000u32.to_le_bytes()); // caps
        bytes.extend_from_slice(&[0u8; 16]); // caps2..reserved2
        bytes.extend_from_slice(&payload);
        bytes
    }

    /// texswap36: a live Texture quality switch hands the renderer a scene whose streamed
    /// textures changed size. The renderer is rebuilt, not grown; the rebuild keeps every
    /// material (same count, each bound to its texture), shares the texture that did not change
    /// and streams the one that did at its new size, filled from its file and drawn.
    #[test]
    fn a_tier_switch_rebinds_every_material_and_streams_only_the_changed_textures() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        for (name, x) in [("hut", 0.0), ("tree", 2.0)] {
            add_textured_triangle(
                &mut scene,
                name,
                x,
                8,
                8,
                crate::scene::TexturePixels::blocks(red_bc1_8x8()),
            );
        }
        let first = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(first.release_texture_data(&mut scene) > 0);
        let materials_before = first.materials.len();
        assert_eq!(materials_before, scene.materials.len());
        assert_eq!(first._textures[0].width(), 8);

        // The tier switch: "hut" is a 16x16 file now, "tree" is the same file.
        let hut =
            crate::scene::TextureData::streamed("hut", 16, 16, sf_image::PixelFormat::Bc1).unwrap();
        scene.textures[0].width = hut.width;
        scene.textures[0].height = hut.height;
        scene.textures[0].pixels = hut.pixels;
        // The renderer cannot grow into it: the hand-over rebuilds.
        let mut held = first;
        assert!(
            !held.extend(&context, &scene).unwrap(),
            "a changed texture size is a rebuild, not a growth"
        );
        let shared = held.share_textures();
        let mut rebuilt =
            GpuRenderer::new_deferred_ground_sharing(&context, &scene, format, &shared).unwrap();
        assert_eq!(
            rebuilt.materials.len(),
            materials_before,
            "every material is bound again"
        );
        assert_eq!(rebuilt._textures[0].width(), 16, "hut at its new size");
        assert_eq!(rebuilt._textures[1].width(), 8, "tree kept");
        assert_eq!(
            rebuilt.reused,
            std::collections::BTreeSet::from([1]),
            "only the unchanged texture is shared"
        );
        // The changed one streams from its file; the shared one uploads nothing.
        let ktx2 = red_bc1_16x16_dds();
        let mut at = 0;
        let (bytes, done) = rebuilt.upload_released_slice(
            &context.device,
            &context.queue,
            &scene,
            &|name| (name == "hut").then(|| ktx2.clone()),
            &mut at,
            crate::vram::SliceBudget::default(),
        );
        assert!(done);
        assert!(bytes > 0, "the new-size texture was filled");
        held.release_scene_except(&context.device, &[("tree".to_string(), 8, 8)]);
        rebuilt.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(0.33, 0.33, -3.0),
                Vec3::new(0.33, 0.33, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let frame = rebuilt
            .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
            .unwrap();
        let p = centre_pixel(&frame);
        assert!(
            p[0] > 200 && p[1] < 40,
            "the re-streamed texture draws red: {p:?}"
        );
    }

    /// texswap36: Low and Medium differ in the sampler's lowest mip. A renderer whose sampler was
    /// made for the other level is rebuilt (the sampler sits under every bind group); the
    /// rebuild takes every texture from the old renderer, nothing is read again.
    #[test]
    fn a_low_medium_switch_rebuilds_the_renderer_and_shares_every_texture() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        add_textured_triangle(
            &mut scene,
            "hut",
            0.0,
            8,
            8,
            crate::scene::TexturePixels::blocks(red_bc1_8x8()),
        );
        let mut first = GpuRenderer::new(&context, &scene, format).unwrap();
        assert!(first.release_texture_data(&mut scene) > 0);
        assert_eq!(first.sampler_lod, 0.0);
        assert!(
            first.extend(&context, &scene).unwrap(),
            "same level, same scene: grown in place"
        );
        crate::quality::set_texture_low(true);
        let extended = first.extend(&context, &scene);
        let shared = first.share_textures();
        let built = GpuRenderer::new_deferred_ground_sharing(&context, &scene, format, &shared);
        crate::quality::set_texture_low(false);
        assert!(
            !extended.unwrap(),
            "the sampler was made for Medium: Low rebuilds"
        );
        let built = built.unwrap();
        assert_eq!(
            built.sampler_lod, 1.0,
            "the rebuild's sampler starts at mip 1"
        );
        assert_eq!(built.materials.len(), first.materials.len());
        assert_eq!(built.reused.len(), 1, "the texture is shared, not re-read");
    }

    #[test]
    fn a_grown_scene_extends_the_renderer_and_another_scene_does_not() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let mut scene = Scene::empty();
        add_triangle(&mut scene, "first", 0.0);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        add_triangle(&mut scene, "second", 2.0);
        assert!(renderer.extend(&context, &scene).unwrap());
        assert_eq!(renderer.node_count(), 2);
        renderer.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(1.5, 0.5, -5.0),
                Vec3::new(1.5, 0.5, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let frame = renderer
            .render_offscreen(&context.device, &context.queue, &scene, 64, 32, format)
            .unwrap();
        assert_eq!(frame.rgba8.len(), 64 * 32 * 4);
        assert_eq!(renderer.last_stats().nodes, 2);
        let mut other = Scene::empty();
        add_triangle(&mut other, "else", 0.0);
        assert!(!renderer.extend(&context, &other).unwrap());
    }

    /// RENDER-01-R28-nodevis-1: only a still caster's own change belongs in the kept map. A
    /// casting object with no sway is a still caster under either level; a figure and a debris
    /// piece move; a swaying crown moves under `High` and stays in the kept map under `Normal`
    /// (RENDER-01-30); terrain and a non-caster never lay a shadow (the predicate, no adapter).
    #[test]
    fn nodevis_the_kept_map_only_touches_still_casters() {
        use crate::quality::Shadows;
        assert!(!kept_shadow_caster(
            NodeKind::Terrain,
            true,
            false,
            Shadows::High
        ));
        assert!(!kept_shadow_caster(
            NodeKind::Object,
            false,
            false,
            Shadows::High
        ));
        assert!(kept_shadow_caster(
            NodeKind::Object,
            true,
            false,
            Shadows::High
        ));
        assert!(kept_shadow_caster(
            NodeKind::Object,
            true,
            false,
            Shadows::Normal
        ));
        assert!(!kept_shadow_caster(
            NodeKind::Figure,
            true,
            false,
            Shadows::High
        ));
        assert!(!kept_shadow_caster(
            NodeKind::Debris,
            true,
            false,
            Shadows::High
        ));
        // A swaying crown is a mover under High, a still caster under Normal.
        assert!(!kept_shadow_caster(
            NodeKind::Object,
            true,
            true,
            Shadows::High
        ));
        assert!(kept_shadow_caster(
            NodeKind::Object,
            true,
            true,
            Shadows::Normal
        ));
    }

    /// A flat one-triangle model of `kind`, its material swaying by `sway`, at `x`.
    fn push_flat_triangle(scene: &mut Scene, name: &str, x: f32, kind: NodeKind, sway: f32) {
        let vertex = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        let mesh = crate::scene::Mesh {
            name: name.to_string(),
            vertices: vec![
                vertex([x, 0.0, 0.0]),
                vertex([x + 1.0, 0.0, 0.0]),
                vertex([x, 1.0, 0.0]),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::scene::SubMeshRange {
                first_index: 0,
                index_count: 3,
                material: 0,
            }],
            skin: None,
        };
        let mut material = crate::scene::Material::flat(Some(name.to_string()), [1.0; 4]);
        material.sway = sway;
        let mesh = scene.add_model(mesh, vec![material], Vec::new());
        scene.push_node(crate::scene::Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind,
            label: name.to_string(),
            skinned: false,
        });
    }

    /// A scene with a shadow: a flat casting object (node 0, a still caster) and a figure (node 1,
    /// a mover), both near the origin, with the sun up and shadows on.
    fn shadowed_toggle_scene() -> Scene {
        let mut scene = Scene::empty();
        push_flat_triangle(&mut scene, "still", -1.5, NodeKind::Object, 0.0);
        push_flat_triangle(&mut scene, "mover", 0.5, NodeKind::Figure, 0.0);
        let mut light = crate::lighting::SceneLight::neutral();
        light.sun_dir = Vec3::new(-1.0, 1.4, 0.0).normalize_or(Vec3::Y).to_array();
        light.shadows = true;
        scene.light = Some(light);
        scene.camera = crate::CameraSpec::named(
            "nodevis",
            crate::camera::Camera::look_at(
                Vec3::new(0.0, 3.0, -7.0),
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::Y,
            )
            .with_clip(0.2, 200.0),
        );
        scene
    }

    fn draw(context: &GpuContext, renderer: &GpuRenderer, scene: &Scene) -> Frame {
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                scene,
                160,
                120,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            )
            .unwrap()
    }

    /// RENDER-01-R34-xlight34-3: at Lighting Extreme a fire's light is held back by what stands
    /// between it and the ground, a lantern's is not. A floor, a wall east of the light and the
    /// two mirrored spots behind and opposite it.
    #[test]
    fn a_fire_casts_a_shadow_at_extreme_and_a_lantern_as_its_row_says() {
        use crate::effects::draw::{ClassedLight, EffectBatch, EffectLight, ExtremeLights};
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let mut scene = Scene::empty();
        let mut quad = |name: &str, corners: [[f32; 3]; 4], normal: [f32; 3]| {
            let mesh = crate::scene::Mesh {
                name: name.to_string(),
                vertices: corners
                    .iter()
                    .map(|&position| Vertex {
                        position,
                        normal,
                        uv: [0.0, 0.0],
                    })
                    .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![crate::scene::SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                }],
                skin: None,
            };
            let material = crate::scene::Material::flat(Some(name.to_string()), [0.7; 4]);
            let mesh = scene.add_model(mesh, vec![material], Vec::new());
            scene.push_node(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: name.to_string(),
                skinned: false,
            });
        };
        quad(
            "floor",
            [
                [-12.0, 0.0, -12.0],
                [12.0, 0.0, -12.0],
                [12.0, 0.0, 12.0],
                [-12.0, 0.0, 12.0],
            ],
            [0.0, 1.0, 0.0],
        );
        quad(
            "wall",
            [
                [1.5, 0.0, -2.0],
                [1.5, 0.0, 2.0],
                [1.5, 1.2, 2.0],
                [1.5, 1.2, -2.0],
            ],
            [-1.0, 0.0, 0.0],
        );
        let (mut night, _) = crate::lighting::SceneLight::at_day_fraction_mode(
            23.0 / 24.0,
            crate::lighting::LightingMode::Modern,
        );
        night.directed = [0.0; 3];
        night.ambient = [0.05; 3];
        night.fog_curve = None;
        scene.light = Some(night);
        let camera =
            crate::camera::Camera::look_at(Vec3::new(0.0, 14.0, -0.01), Vec3::ZERO, Vec3::Y)
                .with_clip(0.2, 200.0);
        scene.camera = crate::CameraSpec::named("fire shadow", camera);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer
            .attach_effects(&context, &crate::effects::EffectArt::default())
            .unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        let spot = |f: &Frame, world: Vec3| {
            let m = scene.camera.to_camera().view_projection(160.0 / 120.0).0;
            let clip: Vec<f32> = (0..4)
                .map(|r| m[0][r] * world.x + m[1][r] * world.y + m[2][r] * world.z + m[3][r])
                .collect();
            let x = ((clip[0] / clip[3] * 0.5 + 0.5) * 160.0) as usize;
            let y = ((0.5 - clip[1] / clip[3] * 0.5) * 120.0) as usize;
            f32::from(f.rgba8[(y * 160 + x) * 4]) / 255.0
        };
        crate::quality::set_extreme_lights(true);
        crate::quality::set_light_override(Some(true));
        let shine = |renderer: &GpuRenderer, fire: bool| {
            let light = EffectLight {
                pos: [0.0, 1.0, 0.0],
                range: 6.0,
                colour: [0.5, 0.3, 0.1, 1.0],
                draws: 1,
                boost: 1.0,
            };
            renderer.set_effect_batch(EffectBatch {
                extreme: Some(ExtremeLights {
                    fixed: vec![ClassedLight {
                        light,
                        fire,
                        volume: 0.0,
                        stretch: 1.0,
                    }],
                    moving: Vec::new(),
                }),
                ..Default::default()
            });
            let frame = draw(&context, renderer, &scene);
            (
                spot(&frame, Vec3::new(3.0, 0.0, 0.0)),
                spot(&frame, Vec3::new(-3.0, 0.0, 0.0)),
                crate::xlight::last_stats(),
            )
        };
        // The owner's 2026-12-09 decision (RENDER-01-R38-xgi38-6): lanterns cast at Extreme by
        // default; the xlight34 rule ("lanterns cast none") is the `xgi.lantern_shadows` row off.
        crate::xtune::set_key(crate::xtune::K::LanternShadows, 0.0);
        let (lamp_behind, lamp_open, lamp) = shine(&renderer, false);
        crate::xtune::set_key(crate::xtune::K::LanternShadows, 1.0);
        let (cast_behind, cast_open, cast) = shine(&renderer, false);
        let (fire_behind, fire_open, fire) = shine(&renderer, true);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        eprintln!("xlight34 lantern {lamp_behind} / {lamp_open}, fire {fire_behind} / {fire_open}");
        assert_eq!((lamp.shadowed, fire.shadowed), (0, 1), "{lamp:?} {fire:?}");
        assert_eq!(cast.shadowed, 1, "a lantern casts by default: {cast:?}");
        assert!(
            cast_behind < cast_open - 0.08,
            "the wall shades the lantern's light: {cast_behind} {cast_open}"
        );
        assert!(
            (lamp_behind - lamp_open).abs() < 0.04,
            "a lantern casts nothing: {lamp_behind} {lamp_open}"
        );
        assert!(
            fire_behind < fire_open - 0.08,
            "the wall shades the fire's light: {fire_behind} {fire_open}"
        );
        assert!(
            (fire_open - lamp_open).abs() < 0.04,
            "the open side is lit as before"
        );
    }

    /// RENDER-01-R35-xlight35-4: at Lighting Extreme the foot of a wall is darker than the open
    /// floor, and the floor a few units off keeps its light (no halo).
    #[test]
    fn extreme_occlusion_darkens_a_walls_foot_and_leaves_the_open_floor() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let mut scene = Scene::empty();
        let mut quad = |name: &str, corners: [[f32; 3]; 4], normal: [f32; 3]| {
            let mesh = crate::scene::Mesh {
                name: name.to_string(),
                vertices: corners
                    .iter()
                    .map(|&position| Vertex {
                        position,
                        normal,
                        uv: [0.0, 0.0],
                    })
                    .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![crate::scene::SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                }],
                skin: None,
            };
            let material = crate::scene::Material::flat(Some(name.to_string()), [0.7; 4]);
            let mesh = scene.add_model(mesh, vec![material], Vec::new());
            scene.push_node(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: name.to_string(),
                skinned: false,
            });
        };
        quad(
            "floor",
            [
                [-12.0, 0.0, -12.0],
                [12.0, 0.0, -12.0],
                [12.0, 0.0, 12.0],
                [-12.0, 0.0, 12.0],
            ],
            [0.0, 1.0, 0.0],
        );
        quad(
            "wall",
            [
                [1.5, 0.0, -4.0],
                [1.5, 0.0, 4.0],
                [1.5, 3.0, 4.0],
                [1.5, 3.0, -4.0],
            ],
            [-1.0, 0.0, 0.0],
        );
        let (mut day, _) = crate::lighting::SceneLight::at_day_fraction_mode(
            0.5,
            crate::lighting::LightingMode::Modern,
        );
        day.directed = [0.0; 3];
        day.ambient = [0.6; 3];
        day.fog_curve = None;
        scene.light = Some(day);
        let camera =
            crate::camera::Camera::look_at(Vec3::new(-9.0, 11.0, -0.01), Vec3::ZERO, Vec3::Y)
                .with_clip(0.5, 200.0);
        scene.camera = crate::CameraSpec::named("occlusion", camera);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        let spot = |f: &Frame, world: Vec3| {
            let m = scene.camera.to_camera().view_projection(160.0 / 120.0).0;
            let clip: Vec<f32> = (0..4)
                .map(|r| m[0][r] * world.x + m[1][r] * world.y + m[2][r] * world.z + m[3][r])
                .collect();
            let x = ((clip[0] / clip[3] * 0.5 + 0.5) * 160.0) as usize;
            let y = ((0.5 - clip[1] / clip[3] * 0.5) * 120.0) as usize;
            f32::from(f.rgba8[(y * 160 + x) * 4]) / 255.0
        };
        let read = |renderer: &GpuRenderer| {
            let f = draw(&context, renderer, &scene);
            [1.25, 0.7, -1.0, -4.0].map(|x| spot(&f, Vec3::new(x, 0.0, 0.0)))
        };
        crate::quality::set_light_override(Some(true));
        let high = read(&renderer);
        crate::quality::set_extreme_lights(true);
        let extreme = read(&renderer);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        eprintln!("xlight35 occlusion high {high:?} extreme {extreme:?}");
        assert!(
            extreme[0] < high[0] - 0.08,
            "the foot: {high:?} {extreme:?}"
        );
        assert!(
            (extreme[3] - high[3]).abs() < 0.03,
            "open floor: {high:?} {extreme:?}"
        );
    }

    /// RENDER-01-R35-xlight35-2: a figure under a roof takes the roof's shadow at Lighting
    /// Extreme (High: figures receive none), and a figure in the open does not shade itself.
    #[test]
    fn a_figure_receives_the_suns_shadow_at_extreme() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let mut scene = Scene::empty();
        let mut quad = |name: &str, kind: NodeKind, y: f32, z: (f32, f32), half: f32| {
            let mesh = crate::scene::Mesh {
                name: name.to_string(),
                vertices: [
                    [-half, y, z.0],
                    [half, y, z.0],
                    [half, y, z.1],
                    [-half, y, z.1],
                ]
                .iter()
                .map(|&position| Vertex {
                    position,
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                })
                .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![crate::scene::SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                }],
                skin: None,
            };
            let material = crate::scene::Material::flat(Some(name.to_string()), [0.7; 4]);
            let mesh = scene.add_model(mesh, vec![material], Vec::new());
            scene.push_node(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind,
                label: name.to_string(),
                skinned: false,
            });
        };
        quad("shaded", NodeKind::Figure, 0.6, (-1.0, 1.0), 1.0);
        quad("open", NodeKind::Figure, 0.6, (5.0, 7.0), 1.0);
        quad("roof", NodeKind::Object, 5.0, (-2.5, 2.5), 2.5);
        let (mut day, _) = crate::lighting::SceneLight::at_day_fraction_mode(
            0.5,
            crate::lighting::LightingMode::Modern,
        );
        day.sun_dir = [0.05, 0.998, 0.02];
        day.directed = [0.8; 3];
        day.ambient = [0.2; 3];
        day.shadows = true;
        day.fog_curve = None;
        scene.light = Some(day);
        let camera = crate::camera::Camera::look_at(
            Vec3::new(-11.0, 3.8, 3.0),
            Vec3::new(0.0, 0.6, 3.0),
            Vec3::Y,
        )
        .with_clip(0.5, 200.0);
        scene.camera = crate::CameraSpec::named("figure shadow", camera);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        let spot = |f: &Frame, world: Vec3| {
            let m = scene.camera.to_camera().view_projection(160.0 / 120.0).0;
            let clip: Vec<f32> = (0..4)
                .map(|r| m[0][r] * world.x + m[1][r] * world.y + m[2][r] * world.z + m[3][r])
                .collect();
            let x = ((clip[0] / clip[3] * 0.5 + 0.5) * 160.0) as usize;
            let y = ((0.5 - clip[1] / clip[3] * 0.5) * 120.0) as usize;
            f32::from(f.rgba8[(y * 160 + x) * 4]) / 255.0
        };
        let read = |renderer: &GpuRenderer| {
            let f = draw(&context, renderer, &scene);
            [0.0, 6.0].map(|z| spot(&f, Vec3::new(0.0, 0.6, z)))
        };
        crate::quality::set_light_override(Some(true));
        let high = read(&renderer);
        crate::quality::set_extreme_lights(true);
        // The test compares shadows, not the sun's strength: Extreme's sunlight row
        // (RENDER-01-93, 1.20) is held at the tables' 1 so the open spot compares.
        let sun = crate::xtune::value("xgi.sun_light");
        crate::xtune::set("xgi.sun_light", 1.0);
        let extreme = read(&renderer);
        if let Some(v) = sun {
            crate::xtune::set("xgi.sun_light", v);
        }
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        eprintln!("xlight35 figure shadow high {high:?} extreme {extreme:?}");
        assert!(
            extreme[0] < high[0] - 0.1,
            "under the roof: {high:?} {extreme:?}"
        );
        assert!(
            (extreme[1] - high[1]).abs() < 0.04,
            "in the open: {high:?} {extreme:?}"
        );
    }

    /// RENDER-01-R35-xlight35-5: the bounce gathers lit opaque surfaces only. A magenta floor
    /// sheet tints the wall beside it when it is opaque and not at all when it is a blended
    /// (added) effect, and the see-through tint of a hidden figure sends nothing.
    #[test]
    fn the_bounce_gathers_opaque_surfaces_only() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        const GREY: [f32; 4] = [0.7; 4];
        const MAGENTA: [f32; 4] = [1.0, 0.0, 1.0, 1.0];
        // The wall's red over green, and the floor's blue over green at the wall's foot, after
        // the history has filled. `shine`: a figure stands hidden behind the wall, listed for
        // the see-through tint or not.
        let spots = |sheet: Option<Blend>, shine: Option<bool>| -> (f32, f32) {
            let mut scene = Scene::empty();
            let mut quad = |name: &str,
                            corners: [[f32; 3]; 4],
                            normal: [f32; 3],
                            blend: Blend,
                            colour: [f32; 4]| {
                let mesh = crate::scene::Mesh {
                    name: name.to_string(),
                    vertices: corners
                        .iter()
                        .map(|&position| Vertex {
                            position,
                            normal,
                            uv: [0.0, 0.0],
                        })
                        .collect(),
                    indices: vec![0, 1, 2, 0, 2, 3],
                    submeshes: vec![crate::scene::SubMeshRange {
                        first_index: 0,
                        index_count: 6,
                        material: 0,
                    }],
                    skin: None,
                };
                let mut material = crate::scene::Material::flat(Some(name.to_string()), colour);
                material.blend = blend;
                material.depth_write = blend == Blend::Opaque;
                let mesh = scene.add_model(mesh, vec![material], Vec::new());
                scene.push_node(crate::scene::Node {
                    mesh,
                    transform: Mat4::IDENTITY,
                    kind: NodeKind::Object,
                    label: name.to_string(),
                    skinned: false,
                });
            };
            let flat = |x: (f32, f32), y: f32, z: f32| {
                [[x.0, y, -z], [x.1, y, -z], [x.1, y, z], [x.0, y, z]]
            };
            quad(
                "floor",
                flat((-12.0, 12.0), 0.0, 12.0),
                [0.0, 1.0, 0.0],
                Blend::Opaque,
                GREY,
            );
            quad(
                "wall",
                [
                    [1.5, 0.0, -4.0],
                    [1.5, 0.0, 4.0],
                    [1.5, 3.0, 4.0],
                    [1.5, 3.0, -4.0],
                ],
                [-1.0, 0.0, 0.0],
                Blend::Opaque,
                GREY,
            );
            if let Some(blend) = sheet {
                quad(
                    "sheet",
                    flat((-2.0, 1.2), 0.03, 3.0),
                    [0.0, 1.0, 0.0],
                    blend,
                    MAGENTA,
                );
            }
            if shine.is_some() {
                quad(
                    "hidden",
                    [
                        [3.6, 0.0, -2.0],
                        [3.6, 0.0, 2.0],
                        [3.6, 1.6, 2.0],
                        [3.6, 1.6, -2.0],
                    ],
                    [-1.0, 0.0, 0.0],
                    Blend::Opaque,
                    GREY,
                );
                scene.nodes[2].kind = NodeKind::Figure;
            }
            let (mut day, _) = crate::lighting::SceneLight::at_day_fraction_mode(
                0.5,
                crate::lighting::LightingMode::Modern,
            );
            day.directed = [0.0; 3];
            day.ambient = [0.6; 3];
            day.fog_curve = None;
            scene.light = Some(day);
            let camera =
                crate::camera::Camera::look_at(Vec3::new(-9.0, 11.0, -0.01), Vec3::ZERO, Vec3::Y)
                    .with_clip(0.5, 200.0);
            scene.camera = crate::CameraSpec::named("bounce", camera);
            let format = wgpu::TextureFormat::Rgba16Float;
            let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
            renderer.set_clock(Some(0.0));
            renderer.set_weather_clock(0);
            renderer.set_camera(scene.camera.to_camera());
            if shine == Some(true) {
                renderer.set_silhouette_nodes(&[(2, 1)]);
            }
            let make = |format, usage| {
                context.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("bounce test"),
                    size: wgpu::Extent3d {
                        width: 160,
                        height: 120,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let target = make(
                format,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
            let depth = make(
                wgpu::TextureFormat::Depth32Float,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let depth = depth.create_view(&wgpu::TextureViewDescriptor::default());
            for _ in 0..4 {
                renderer.render_to(
                    &context.device,
                    &context.queue,
                    &scene,
                    &view,
                    &depth,
                    160,
                    120,
                );
            }
            let raw =
                read_texture_packed(&context.device, &context.queue, &target, 160, 120, 8).unwrap();
            let m = scene.camera.to_camera().view_projection(160.0 / 120.0).0;
            let over_green = |world: Vec3, channel: usize| {
                let clip: Vec<f32> = (0..4)
                    .map(|r| m[0][r] * world.x + m[1][r] * world.y + m[2][r] * world.z + m[3][r])
                    .collect();
                let x = ((clip[0] / clip[3] * 0.5 + 0.5) * 160.0) as usize;
                let y = ((0.5 - clip[1] / clip[3] * 0.5) * 120.0) as usize;
                let texel = &raw[(y * 160 + x) * 8..][..8];
                half_at(texel, channel) / half_at(texel, 1)
            };
            (
                over_green(Vec3::new(1.5, 0.8, 0.0), 0),
                over_green(Vec3::new(0.9, 0.0, 0.0), 2),
            )
        };
        crate::quality::set_light_override(Some(true));
        crate::quality::set_extreme_lights(true);
        let (bare, opaque, added) = (
            spots(None, None).0,
            spots(Some(Blend::Opaque), None).0,
            spots(Some(Blend::AddOne), None).0,
        );
        let (unlisted, tinted) = (spots(None, Some(false)).1, spots(None, Some(true)).1);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        eprintln!("xlight35 bounce red/green: bare {bare} opaque {opaque} added {added}");
        assert!(
            opaque > bare + 0.05,
            "an opaque sheet bounces: {bare} {opaque}"
        );
        assert!(
            (added - bare).abs() < 0.01,
            "an added one does not: {bare} {added}"
        );
        eprintln!("xlight35 bounce blue/green at the foot: unlisted {unlisted} tinted {tinted}");
        assert!(
            (tinted - unlisted).abs() < 0.01,
            "the see-through tint sends nothing"
        );
    }

    /// lights31: an effect light beside the floor lights it - the guard for "the lamp is drawn,
    /// the light it casts is missing". A dark floor and one lantern light two units up and three
    /// to the side: the centre pixel takes its colour through the effect-light pass (the Classic
    /// falloff here; the Modern per-pixel path is photographed by `lights31_night`).
    #[test]
    fn the_effect_light_lights_the_floor() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        scene.materials.push(crate::scene::Material::flat(
            Some("stone".to_string()),
            [0.8, 0.8, 0.8, 1.0],
        ));
        scene.meshes.push(
            flat_quad(
                "floor",
                [(-30.0, -30.0), (30.0, -30.0), (30.0, 30.0), (-30.0, 30.0)],
                0.0,
            )
            .into(),
        );
        scene.push_node(crate::scene::Node {
            mesh: 0,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: "floor".to_string(),
            skinned: false,
        });
        let mut light = crate::lighting::SceneLight::neutral();
        light.ambient = [0.05, 0.05, 0.05];
        light.directed = [0.0, 0.0, 0.0];
        scene.light = Some(light);
        scene.camera = crate::CameraSpec::named(
            "effect light",
            crate::camera::Camera::look_at(Vec3::new(0.0, 4.0, -0.01), Vec3::ZERO, Vec3::Y)
                .with_clip(0.2, 500.0),
        );
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        // The batch reaches the frame uniform only through the attached effects renderer
        // (`set_effect_batch` is a no-op without it): an empty art is enough for a light.
        let art = crate::effects::EffectArt::default();
        renderer.attach_effects(&context, &art).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        let centre = |f: &Frame| {
            let at = (60 * 160 + 80) * 4;
            [0, 1, 2].map(|k| f32::from(f.rgba8[at + k]) / 255.0)
        };
        let dark = centre(&draw(&context, &renderer, &scene));
        renderer.set_effect_batch(crate::effects::draw::EffectBatch {
            lights: vec![crate::effects::draw::EffectLight {
                boost: 1.0,
                pos: [3.0, 2.0, 0.0],
                range: 8.0,
                colour: [0.8, 0.4, 0.0, 3.3],
                draws: 1,
            }],
            ..Default::default()
        });
        let lit = centre(&draw(&context, &renderer, &scene));
        eprintln!("lights31 floor: dark {dark:?}, lit {lit:?}");
        assert!(
            lit[0] > dark[0] + 0.05,
            "the lantern light reaches the floor: dark {dark:?}, lit {lit:?}"
        );
        assert!(
            lit[0] > lit[2] + 0.1,
            "the pool keeps the lantern's warm hue: {lit:?}"
        );
        // A slot's second draw adds its light again (EFFECT-01-05): dim enough not to clamp.
        let shine = |draws: u32| {
            renderer.set_effect_batch(crate::effects::draw::EffectBatch {
                lights: vec![crate::effects::draw::EffectLight {
                    boost: 1.0,
                    pos: [3.0, 2.0, 0.0],
                    range: 8.0,
                    colour: [0.3, 0.3, 0.4, 3.3],
                    draws,
                }],
                ..Default::default()
            });
            centre(&draw(&context, &renderer, &scene))
        };
        let (once, twice) = (shine(1), shine(2));
        assert!(
            twice[0] > once[0] + 0.02,
            "two draws light more than one: {once:?} then {twice:?}"
        );
    }

    /// Pixels that differ from the frame's top-left corner (the clear colour) by more than 24.
    fn lit_pixels(frame: &Frame) -> usize {
        let c = [frame.rgba8[0], frame.rgba8[1], frame.rgba8[2]];
        frame
            .rgba8
            .chunks(4)
            .filter(|p| (0..3).map(|i| u32::from(p[i].abs_diff(c[i]))).sum::<u32>() > 24)
            .count()
    }

    /// RENDER-01-R28-nodevis-1: a hidden node draws nothing at all (not a scale-zero copy). A
    /// scene of one triangle lit the frame; hiding the only node leaves the clear colour.
    #[test]
    fn nodevis_a_hidden_node_leaves_no_pixel() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let mut scene = Scene::empty();
        add_triangle(&mut scene, "only", 0.0);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_camera(
            crate::camera::Camera::look_at(
                Vec3::new(0.5, 0.5, -3.0),
                Vec3::new(0.5, 0.5, 0.0),
                Vec3::Y,
            )
            .with_clip(0.1, 100.0),
        );
        let lit = lit_pixels(&draw(&context, &renderer, &scene));
        assert!(lit > 100, "the node lit {lit} pixels");
        scene.set_visible(0, false);
        assert!(!scene.is_visible(0));
        let hidden = lit_pixels(&draw(&context, &renderer, &scene));
        assert_eq!(hidden, 0, "a hidden node left {hidden} pixels");
    }

    /// RENDER-01-R28-nodevis-1: toggling a **mover** (here a figure) does not redraw the kept map
    /// of the still casters - it is drawn into the frame's own map every frame - while toggling a
    /// **still caster** (a static object) does, because the shadow it lays changed. The same scene
    /// and the kept map in place, so the two toggles differ only in what the node is. The measured
    /// frame times are printed for the report.
    #[test]
    fn nodevis_a_mover_toggle_keeps_the_kept_map() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = shadowed_toggle_scene();
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        // Warm up until the kept map is in place and a frame reuses it (a shadow-level change
        // another test may make is settled by the retry).
        for _ in 0..6 {
            let _ = draw(&context, &renderer, &scene);
            if renderer.last_stats().static_shadow_redrawn == 0 {
                break;
            }
        }
        let timed = |renderer: &GpuRenderer, scene: &Scene, label: &str| {
            let start = std::time::Instant::now();
            let frame = draw(&context, renderer, scene);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "nodevis toggle {label}: {ms:.3} ms, kept map redrawn {}",
                renderer.last_stats().static_shadow_redrawn
            );
            frame
        };
        // The mover's toggle: no kept redraw. Its first frame may carry a redraw the sun's box or
        // a shadow-level change other work made (the kept map is settled by the second frame), so
        // a mover that wrongly dirtied the map every frame is caught by the steady frame.
        scene.set_visible(1, false);
        let _ = timed(&renderer, &scene, "mover hidden");
        let _ = timed(&renderer, &scene, "mover hidden steady");
        let mover_hidden = renderer.last_stats().static_shadow_redrawn;
        scene.set_visible(1, true);
        let _ = timed(&renderer, &scene, "mover shown");
        let _ = timed(&renderer, &scene, "mover shown steady");
        let mover_shown = renderer.last_stats().static_shadow_redrawn;
        // The still caster's toggle: the kept map is redrawn in that very frame.
        scene.set_visible(0, false);
        let _ = timed(&renderer, &scene, "caster hidden");
        let caster_hidden = renderer.last_stats().static_shadow_redrawn;
        scene.set_visible(0, true);
        let _ = timed(&renderer, &scene, "caster shown");
        let caster_shown = renderer.last_stats().static_shadow_redrawn;
        assert_eq!(
            caster_hidden, 1,
            "hiding a still caster must redraw the kept map"
        );
        assert_eq!(
            caster_shown, 1,
            "showing a still caster must redraw the kept map"
        );
        assert_eq!(
            mover_hidden, 0,
            "a hidden mover must leave the kept map alone"
        );
        assert_eq!(
            mover_shown, 0,
            "a shown mover must leave the kept map alone"
        );
    }

    /// A level quad with the corners given as `(x, z)` at height `y` (the shadow test's own).
    fn flat_quad(name: &str, corners: [(f32, f32); 4], y: f32) -> crate::scene::Mesh {
        crate::scene::Mesh {
            name: name.into(),
            vertices: corners
                .iter()
                .map(|&(x, z)| Vertex {
                    position: [x, y, z],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                })
                .collect(),
            // Both windings, so the caster is seen from the sun whatever the culling.
            indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
            submeshes: vec![crate::scene::SubMeshRange {
                first_index: 0,
                index_count: 12,
                material: 0,
            }],
            skin: None,
        }
    }

    /// RENDER-01-R28-nodevis-1: the kept shadow follows a hidden still caster - the shadow it laid
    /// on the floor is gone (this is why hiding one redraws the map). A floor (node 0) and a plate
    /// ten units up (node 1) whose shadow crosses the floor; hiding the plate brightens the
    /// darkest floor pixel.
    #[test]
    fn nodevis_hiding_a_still_caster_removes_its_shadow() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut scene = Scene::empty();
        scene.materials.push(crate::scene::Material::flat(
            Some("stone".to_string()),
            [0.8, 0.8, 0.8, 1.0],
        ));
        scene.meshes.push(
            flat_quad(
                "floor",
                [(-30.0, -30.0), (30.0, -30.0), (30.0, 30.0), (-30.0, 30.0)],
                0.0,
            )
            .into(),
        );
        scene.meshes.push(
            flat_quad(
                "plate",
                [(-22.0, -8.0), (-10.9, -8.0), (-9.1, 8.0), (-22.0, 8.0)],
                10.0,
            )
            .into(),
        );
        for (mesh, label) in ["floor", "plate"].into_iter().enumerate() {
            scene.push_node(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: label.to_string(),
                skinned: false,
            });
        }
        let mut light = crate::lighting::SceneLight::neutral();
        // The sun from -x at 45 degrees: the plate's left edge at x = -10 falls on x = 0, the
        // view's middle (the shadow-edge test's own framing).
        light.sun_dir = Vec3::new(-1.0, 1.0, 0.0).normalize_or(Vec3::Y).to_array();
        light.shadows = true;
        scene.light = Some(light);
        scene.camera = crate::CameraSpec::named(
            "shadow caster",
            crate::camera::Camera::look_at(Vec3::new(0.0, 2.0, -0.7), Vec3::ZERO, Vec3::Y)
                .with_clip(0.2, 500.0),
        );
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        let _ = draw(&context, &renderer, &scene);
        let before = draw(&context, &renderer, &scene);
        scene.set_visible(1, false);
        let after = draw(&context, &renderer, &scene);
        assert_eq!(
            renderer.last_stats().static_shadow_redrawn,
            1,
            "hiding the caster must redraw the kept map"
        );
        // Hiding the caster can only light pixels (a shadow is lifted, a dark plate goes): the
        // pixel that brightens the most is the floor it shadowed, and it must reach the lit floor.
        let lit_floor = before.rgba8.len() / 4;
        let lum = |p: &[u8]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
        let mut best = (0usize, 0i32);
        let mut lit = 0u32;
        for i in 0..lit_floor {
            let at = i * 4;
            let a = lum(&before.rgba8[at..at + 3]);
            let b = lum(&after.rgba8[at..at + 3]);
            let d = b as i32 - a as i32;
            if d > best.1 {
                best = (at, d);
            }
            lit = lit.max(a);
        }
        let before_lit = lum(&before.rgba8[best.0..best.0 + 3]);
        assert!(
            best.1 > 20,
            "hiding the caster lifted no shadow: best brighten {} (lit floor {lit})",
            best.1
        );
        assert!(
            before_lit < lit - 20,
            "the brightest pixel was already lit, not a shadow: {before_lit} of {lit}"
        );
    }

    /// RENDER-01-07: a black sheet is a cut-out drawn blended only for its rim, so it keeps
    /// casting its shadow; a block translucent by its own mode casts none.
    #[test]
    fn a_black_sheet_casts_and_a_translucent_block_does_not() {
        let mut scene = Scene::empty();
        for (blend, sheet) in [
            (Blend::Opaque, false),
            (Blend::Alpha, true),
            (Blend::Alpha, false),
        ] {
            let mut m = crate::scene::Material::flat(None, [1.0; 4]);
            m.blend = blend;
            m.coverage_sheet = sheet;
            scene.materials.push(m);
        }
        assert_eq!(caster_materials(&scene), [true, true, false]);
    }

    #[test]
    fn only_the_sea_mirror_under_the_veil_is_veiled_and_sampled() {
        let sea = crate::fluid::sea_level();
        assert!(sea_mirror_veiled(true, Some(sea)));
        // A lake's plane (Greyfell's lakes stand at 26 and above) is never replaced.
        assert!(!sea_mirror_veiled(true, Some(26.0)));
        // Nor is anything when the veil is not drawn, or there is no mirror.
        assert!(!sea_mirror_veiled(false, Some(sea)));
        assert!(!sea_mirror_veiled(true, None));
    }

    #[test]
    fn added_light_fades_out_in_the_fog_and_a_multiply_fades_to_white() {
        assert_eq!(fog_mode(Blend::Opaque), 0.0);
        assert_eq!(fog_mode(Blend::Additive), 1.0);
        assert_eq!(fog_mode(Blend::Multiply), 2.0);
        assert_eq!(fog_mode(Blend::Modulate2x), 3.0);
    }

    /// A tile stroke is written as one `write_texture` per run of consecutive cells of a row:
    /// the cells of a brush (a row-major square) become one run per row, a cell painted twice in
    /// the frame keeps its last value, and a cell off the map is dropped.
    #[test]
    fn a_tile_stroke_becomes_one_write_per_row() {
        let paint =
            |x: u16, y: u16, layer: u8| CellPaint::new(x, y, [layer, 0, 0, 0], [255, 0, 0, 0]);
        let cells = [
            paint(3, 1, 1),
            paint(2, 1, 2),
            paint(4, 1, 3),
            paint(2, 1, 7),
            paint(2, 2, 4),
            paint(9, 9, 5),
        ];
        let (sorted, runs) = cell_runs(&cells, 8);
        assert_eq!(sorted.len(), 4, "the off-map cell is dropped");
        assert_eq!(
            runs,
            vec![
                CellRun {
                    x: 2,
                    y: 1,
                    len: 3,
                    from: 0
                },
                CellRun {
                    x: 2,
                    y: 2,
                    len: 1,
                    from: 3
                },
            ],
            "the three painted cells of row 1 are one write"
        );
        assert_eq!(sorted[0].layers[0], 7, "the last paint of a cell wins");
        assert_eq!(sorted[3].layers[0], 4, "row 2's cell follows");
    }

    /// Nothing to write is no write at all (a stroke that changed no cell).
    #[test]
    fn an_empty_stroke_writes_nothing() {
        let (sorted, runs) = cell_runs(&[], 8);
        assert!(sorted.is_empty() && runs.is_empty());
    }

    // ----- HDR output (RENDER-02, hdr-r51) -----------------------------------------------------

    /// A surface offering `formats` in sRGB, plus `hdr` formats in their own colour space.
    fn capabilities(
        formats: &[wgpu::TextureFormat],
        hdr: &[(wgpu::TextureFormat, wgpu::SurfaceColorSpace)],
    ) -> wgpu::SurfaceCapabilities {
        let mut format_capabilities: Vec<wgpu::SurfaceFormatCapabilities> = formats
            .iter()
            .map(|format| wgpu::SurfaceFormatCapabilities {
                format: *format,
                color_spaces: wgpu::SurfaceColorSpaces::SRGB,
            })
            .collect();
        for (format, space) in hdr {
            format_capabilities.push(wgpu::SurfaceFormatCapabilities {
                format: *format,
                color_spaces: space
                    .to_color_spaces()
                    .unwrap_or(wgpu::SurfaceColorSpaces::SRGB),
            });
        }
        wgpu::SurfaceCapabilities {
            formats: formats.to_vec(),
            format_capabilities,
            present_modes: vec![wgpu::PresentMode::Fifo],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
        }
    }

    /// The three answers the setting has to give: an SDR-only surface stays SDR in every mode,
    /// an HDR surface is taken in auto and on and refused when off, and an HDR10-only surface
    /// takes PQ.
    #[test]
    fn the_surface_choice_follows_the_setting_and_what_the_surface_offers() {
        let sdr_only = capabilities(&[wgpu::TextureFormat::Bgra8UnormSrgb], &[]);
        for setting in [HdrOutput::Off, HdrOutput::Auto, HdrOutput::On] {
            let setup = choose_surface(&sdr_only, setting);
            assert!(!setup.hdr, "{setting:?} on an SDR surface stays SDR");
            assert_eq!(setup.format, wgpu::TextureFormat::Bgra8UnormSrgb);
            assert_eq!(setup.color_space, wgpu::SurfaceColorSpace::Srgb);
        }
        let scrgb = capabilities(
            &[wgpu::TextureFormat::Bgra8UnormSrgb],
            &[(
                wgpu::TextureFormat::Rgba16Float,
                wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
            )],
        );
        assert!(
            !choose_surface(&scrgb, HdrOutput::Off).hdr,
            "off refuses HDR even where it is offered"
        );
        for setting in [HdrOutput::Auto, HdrOutput::On] {
            let setup = choose_surface(&scrgb, setting);
            assert!(setup.hdr, "{setting:?} takes the offered HDR surface");
            assert_eq!(setup.format, wgpu::TextureFormat::Rgba16Float);
            assert_eq!(
                setup.color_space,
                wgpu::SurfaceColorSpace::ExtendedSrgbLinear
            );
        }
        // Only HDR10 is offered: 10-bit PQ is the HDR path, not a fall back to SDR.
        let hdr10 = capabilities(
            &[wgpu::TextureFormat::Bgra8UnormSrgb],
            &[(
                wgpu::TextureFormat::Rgb10a2Unorm,
                wgpu::SurfaceColorSpace::Bt2100Pq,
            )],
        );
        let setup = choose_surface(&hdr10, HdrOutput::Auto);
        assert!(setup.hdr);
        assert_eq!(setup.format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(setup.color_space, wgpu::SurfaceColorSpace::Bt2100Pq);
        assert_eq!(
            HdrEncoding::of(setup.color_space),
            HdrEncoding::Pq,
            "PQ is encoded by the present pass"
        );
        // The SDR format is the surface's first preference, as before HDR existed.
        let two = capabilities(
            &[
                wgpu::TextureFormat::Bgra8UnormSrgb,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            ],
            &[],
        );
        assert_eq!(
            choose_surface(&two, HdrOutput::Auto).format,
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
    }

    /// The setting's stored values and spellings round-trip.
    #[test]
    fn the_hdr_setting_reads_off_auto_and_on() {
        assert_eq!(HdrOutput::from_setting(0), HdrOutput::Off);
        assert_eq!(HdrOutput::from_setting(1), HdrOutput::Auto);
        assert_eq!(HdrOutput::from_setting(2), HdrOutput::On);
        assert_eq!(HdrOutput::from_setting(7), HdrOutput::Auto);
        for setting in [HdrOutput::Off, HdrOutput::Auto, HdrOutput::On] {
            assert_eq!(HdrOutput::from_setting(setting.setting()), setting);
            assert_eq!(HdrOutput::parse(setting.name()), Some(setting));
        }
        assert_eq!(HdrOutput::parse(" AUTO "), Some(HdrOutput::Auto));
        assert_eq!(HdrOutput::parse("yes"), None);
        assert_eq!(HdrOutput::default(), HdrOutput::Auto);
    }

    /// At the SDR limits (`paper_white == peak == 1.0`) the transfer is the clamp an 8-bit sRGB
    /// target performs on today's output: the SDR picture cannot change because the pass exists.
    #[test]
    fn the_present_transfer_is_todays_sdr_clamp_at_sdr_levels() {
        for value in [-0.5, 0.0, 0.25, 0.5, 0.999, 1.0, 1.5, 9.0] {
            let got = present_linear([value, value, value], 1.0, 1.0);
            let want = value.clamp(0.0, 1.0);
            assert!(
                got.iter().all(|c| (*c - want).abs() < 1e-6),
                "{value}: {got:?} vs {want}"
            );
        }
        // A colour keeps its hue: the shoulder scales every channel the same way (it is applied
        // per channel, so a saturated highlight desaturates only when a channel clips).
        let plain = present_linear([0.25, 0.5, 0.75], 1.0, 1.0);
        assert_eq!(plain, [0.25, 0.5, 0.75]);
    }

    /// Above the paper white the shoulder rises towards the peak without reaching it, and at a
    /// paper white of 200 nits the paper white sits at 2.5 scRGB units.
    #[test]
    fn the_shoulder_rolls_the_highlights_towards_the_peak() {
        let white = 2.5;
        let peak = 10.0;
        let at_paper = present_linear([1.0, 1.0, 1.0], white, peak);
        assert!((at_paper[0] - white).abs() < 1e-5, "{at_paper:?}");
        let above = present_linear([2.0, 2.0, 2.0], white, peak);
        assert!(above[0] > white && above[0] < peak, "{above:?}");
        let far = present_linear([100.0, 100.0, 100.0], white, peak);
        assert!(
            far[0] <= peak + 1e-4 && far[0] > above[0] + 1.0,
            "the shoulder approaches the peak and never passes it: {far:?}"
        );
        // Monotone across the shoulder.
        let mut last = 0.0;
        for step in 0..50 {
            let v = step as f32 * 0.1;
            let mapped = present_linear([v, v, v], white, peak)[0];
            assert!(mapped >= last - 1e-6, "{v}: {mapped} < {last}");
            last = mapped;
        }
    }

    /// The levels: the paper white is the setting, and the peak comes from the display where
    /// the OS reports it, else it is the paper white (no headroom).
    #[test]
    fn the_levels_come_from_the_setting_and_the_display() {
        let unknown = wgpu::DisplayHdrInfo::default();
        let levels = HdrLevels::of_display(&unknown, 200.0);
        assert_eq!(levels.paper_white_nits, 200.0);
        assert_eq!(
            levels.peak_nits, 200.0,
            "nothing reported means no headroom"
        );
        assert!((levels.white_scale() - 2.5).abs() < 1e-6);

        let reported = wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: Some(1000.0),
                max_full_frame_nits: Some(600.0),
                min_nits: Some(0.1),
                sdr_white_nits: Some(200.0),
            }),
            ..Default::default()
        };
        let levels = HdrLevels::of_display(&reported, 200.0);
        assert_eq!(
            levels.peak_nits, 600.0,
            "the full-frame ceiling, not the patch"
        );
        assert!(levels.peak_scale() > levels.white_scale());
        // A peak below the paper white cannot make the white dimmer.
        let dim = wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: Some(100.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let levels = HdrLevels::of_display(&dim, 200.0);
        assert_eq!(levels.peak_scale(), levels.white_scale());
        assert_eq!(HdrLevels::at_paper_white(-1.0).paper_white_nits, 200.0);
    }

    /// The half-float readback and the sRGB encode: the capture of an HDR frame is the SDR
    /// picture of the same scene.
    #[test]
    fn half_floats_decode_and_the_sdr_picture_is_the_srgb_encode() {
        for (bits, want) in [
            (0x0000u16, 0.0f32),
            (0x3C00, 1.0),
            (0x4000, 2.0),
            (0xC000, -2.0),
            (0x3800, 0.5),
            (0x0001, 5.960_464_5e-8),
        ] {
            let got = half_to_f32(bits);
            assert!((got - want).abs() <= 1e-6, "{bits:#06x}: {got} vs {want}");
        }
        assert!(half_to_f32(0x7C00).is_infinite());
        assert!(half_to_f32(0x7E00).is_nan());
        assert_eq!(encode_srgb8(0.0), 0);
        assert_eq!(encode_srgb8(1.0), 255);
        assert_eq!(encode_srgb8(5.0), 255);
        assert_eq!(encode_srgb8(-1.0), 0);
        // 0.5 linear is 188 in sRGB (the transfer, not a square root).
        assert_eq!(encode_srgb8(0.5), 188);
        // A texel slot that is not there reads as black rather than panicking.
        assert_eq!(half_at(&[0x00, 0x3C], 0), 1.0);
        assert_eq!(half_at(&[0x00, 0x3C], 3), 0.0);
    }

    /// A device run of the present pass: a 1.0 linear texel lands at the paper white (2.5 scRGB
    /// units for 200 nits), a texel at the paper white reads back as white in the capture, and a
    /// brighter one stays above white rather than clipping in the HDR target.
    #[test]
    fn the_present_pass_scales_the_scene_to_the_paper_white() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let device = &context.device;
        let queue = &context.queue;
        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr test source"),
            size: wgpu::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let texel = |v: f32| {
            let half = |value: f32| {
                // f16 of 1.0 and 2.0 are exact; the test uses those two and 0.0.
                match value {
                    0.0 => 0u16,
                    1.0 => 0x3C00,
                    2.0 => 0x4000,
                    _ => 0x3C00,
                }
            };
            let bits = [half(v), half(v), half(v), half(v)];
            let mut bytes = Vec::new();
            for b in bits {
                bytes.extend_from_slice(&b.to_le_bytes());
            }
            bytes
        };
        let mut pixels = Vec::new();
        pixels.extend_from_slice(&texel(1.0));
        pixels.extend_from_slice(&texel(2.0));
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &source,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr test target"),
            size: wgpu::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let levels = HdrLevels {
            paper_white_nits: 200.0,
            peak_nits: 1000.0,
        };
        let present = HdrPresent::new(
            &context,
            wgpu::TextureFormat::Rgba16Float,
            HdrEncoding::Scrgb,
        );
        let bind = present.bind(device, &source_view);
        present.draw(device, queue, &target_view, &bind, &levels);

        let raw = read_texture_packed(device, queue, &target, 2, 1, 8).unwrap();
        let first = raw.get(0..8).map(|t| half_at(t, 0)).unwrap_or(0.0);
        let second = raw.get(8..16).map(|t| half_at(t, 0)).unwrap_or(0.0);
        assert!(
            (first - levels.white_scale()).abs() < 0.01,
            "1.0 linear lands at the paper white: {first}"
        );
        assert!(
            second > first && second < levels.peak_scale(),
            "2.0 linear sits above the paper white and under the peak: {second}"
        );
        // The SDR capture of the same frame: the paper white is white, 2.0 linear clips white.
        let sdr =
            read_texture_rgba16f_sdr(device, queue, &target, 2, 1, levels.white_scale()).unwrap();
        assert_eq!(sdr.get(0..4), Some([255u8, 255, 255, 255].as_slice()));
        assert_eq!(sdr.get(4..8), Some([255u8, 255, 255, 255].as_slice()));
    }

    /// The lighting lab (RENDER-01-R37-xlab36-1): every row group changes the Extreme picture, and
    /// the defaults leave it as it was. One floor, one wall and a fire and a lantern at night
    /// (fog on), and a bright grey-orange day for the post rows, rendered to the linear
    /// `Rgba16Float` target the grade needs; the frame's mean colour is compared per row.
    #[test]
    fn the_lab_rows_change_the_extreme_picture() {
        use crate::devtweak::{reset_lab_all, set_lab, Lab};
        use crate::effects::draw::{ClassedLight, EffectBatch, EffectLight, ExtremeLights};
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let build = |kind: u8| {
            // Kinds: 0 day, 1 night (fires with a beam of their own), 2 low sun in fog, 3 the
            // same night with lights that have no volume of their own (the air glow's case).
            let (night, sun) = (kind == 1 || kind == 3, kind == 2);
            let mut scene = Scene::empty();
            let mut quad = |name: &str, corners: [[f32; 3]; 4], normal: [f32; 3], rgb: [f32; 3]| {
                let mesh = crate::scene::Mesh {
                    name: name.to_string(),
                    vertices: corners
                        .iter()
                        .map(|&position| Vertex {
                            position,
                            normal,
                            uv: [0.0, 0.0],
                        })
                        .collect(),
                    indices: vec![0, 1, 2, 0, 2, 3],
                    submeshes: vec![crate::scene::SubMeshRange {
                        first_index: 0,
                        index_count: 6,
                        material: 0,
                    }],
                    skin: None,
                };
                let material = crate::scene::Material::flat(
                    Some(name.to_string()),
                    [rgb[0], rgb[1], rgb[2], 1.0],
                );
                let mesh = scene.add_model(mesh, vec![material], Vec::new());
                scene.push_node(crate::scene::Node {
                    mesh,
                    transform: Mat4::IDENTITY,
                    kind: NodeKind::Object,
                    label: name.to_string(),
                    skinned: false,
                });
            };
            quad(
                "floor",
                [
                    [-12.0, 0.0, -12.0],
                    [12.0, 0.0, -12.0],
                    [12.0, 0.0, 12.0],
                    [-12.0, 0.0, 12.0],
                ],
                [0.0, 1.0, 0.0],
                [0.9, 0.55, 0.25],
            );
            quad(
                "wall",
                [
                    [1.5, 0.0, -4.0],
                    [1.5, 0.0, 4.0],
                    [1.5, 3.0, 4.0],
                    [1.5, 3.0, -4.0],
                ],
                [-1.0, 0.0, 0.0],
                [0.7, 0.7, 0.7],
            );
            let (mut light, _) = crate::lighting::SceneLight::at_day_fraction_mode(
                if night { 23.0 / 24.0 } else { 0.5 },
                crate::lighting::LightingMode::Modern,
            );
            light.directed = [0.0; 3];
            light.ambient = if night { [0.05; 3] } else { [1.6; 3] };
            // Night has fog (its density row needs some); the day is clear.
            light.fog_curve = night.then_some([4.0, 9.0, 0.7, 40.0, 0.2]);
            if sun {
                // A low sun with shadows in fog: the penumbra and the shafts.
                light.directed = [1.0; 3];
                light.ambient = [0.3; 3];
                light.sun_dir = Vec3::new(-0.6, 0.7, 0.2).normalize_or(Vec3::Y).to_array();
                light.shadows = true;
                light.fog_curve = Some([6.0, 12.0, 0.8, 60.0, 0.3]);
            }
            scene.light = Some(light);
            let camera =
                crate::camera::Camera::look_at(Vec3::new(0.0, 14.0, -0.01), Vec3::ZERO, Vec3::Y)
                    .with_clip(0.2, 200.0);
            scene.camera = crate::CameraSpec::named("lab", camera);
            scene
        };
        let format = wgpu::TextureFormat::Rgba16Float;
        let view_of = |format, usage| {
            context.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("lab test"),
                size: wgpu::Extent3d {
                    width: 160,
                    height: 120,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let target = view_of(
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = view_of(
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = depth.create_view(&wgpu::TextureViewDescriptor::default());
        crate::quality::set_extreme_lights(true);
        crate::quality::set_light_override(Some(true));
        let light = |fire: bool, at: [f32; 3], volume: f32| ClassedLight {
            light: EffectLight {
                pos: at,
                range: 6.0,
                colour: [0.9, 0.5, 0.2, 1.0],
                draws: 1,
                boost: 1.0,
            },
            fire,
            volume,
            stretch: 2.0,
        };
        // Each scene's mean linear colour with the lab rows `rows` and the tuning rows `tune` set
        // (all others default).
        // Tuning rows held for every render while a block of the test needs them (the lantern
        // shadows off for the reach row); `mean_t` resets the registry, then sets these.
        let standing: std::cell::RefCell<Vec<(&'static str, f32)>> = Default::default();
        // Kind 4 is the sunny scene (2) in the weather's fog: the sun shafts show in fog only
        // (lane xlight62; the map's distance fog stands in clear weather too).
        let mean_t = |kind: u8, rows: &[(Lab, f32)], tune: &[(&str, f32)]| -> Vec<[f32; 3]> {
            let foggy = kind == 4;
            let kind = if foggy { 2 } else { kind };
            let night = kind == 1 || kind == 3;
            let volume = if kind == 3 { 0.0 } else { 0.9 };
            reset_lab_all();
            crate::xtune::reset_all();
            for (name, value) in standing.borrow().iter() {
                crate::xtune::set(name, *value);
            }
            for (key, value) in rows {
                set_lab(*key, *value);
            }
            for (name, value) in tune {
                assert!(crate::xtune::set(name, *value).is_some(), "{name}");
            }
            let scene = build(kind);
            let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
            renderer
                .attach_effects(&context, &crate::effects::EffectArt::default())
                .unwrap();
            renderer.set_clock(Some(0.0));
            renderer.set_weather_clock(0);
            if foggy {
                renderer.set_weather_for(crate::weather::WeatherKind::Fog, 1.0e9);
                // Two sim minutes: the blend into the fog is over.
                renderer.set_weather_clock(1200);
            }
            renderer.set_camera(scene.camera.to_camera());
            if night {
                renderer.set_effect_batch(EffectBatch {
                    extreme: Some(ExtremeLights {
                        fixed: vec![
                            light(true, [-3.0, 1.0, 0.0], volume),
                            light(false, [3.0, 1.0, 3.0], volume),
                        ],
                        moving: Vec::new(),
                    }),
                    ..Default::default()
                });
            }
            for _ in 0..4 {
                renderer.render_to(
                    &context.device,
                    &context.queue,
                    &scene,
                    &view,
                    &depth,
                    160,
                    120,
                );
            }
            let raw =
                read_texture_packed(&context.device, &context.queue, &target, 160, 120, 8).unwrap();
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|t| [0, 1, 2].map(|c| half_at(t, c).clamp(0.0, 64.0)))
                .collect()
        };
        let mean = |kind: u8, rows: &[(Lab, f32)]| mean_t(kind, rows, &[]);
        let avg = |v: &[[f32; 3]]| -> [f32; 3] {
            let n = v.len().max(1) as f32;
            [0, 1, 2].map(|c| v.iter().map(|p| p[c]).sum::<f32>() / n)
        };
        let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        // The mean absolute difference per pixel and channel, so a changed edge counts.
        let moved = |a: &[[f32; 3]], b: &[[f32; 3]]| {
            a.iter()
                .zip(b)
                .map(|(p, q)| (0..3).map(|i| (p[i] - q[i]).abs()).sum::<f32>())
                .sum::<f32>()
                / a.len().max(1) as f32
        };
        crate::quality::set_bloom(true);
        let day = mean(0, &[]);
        let night = mean(1, &[]);
        let sunny = mean(2, &[]);
        // The defaults are the frame as shipped: nothing set twice gives the same picture.
        assert!(moved(&day, &mean(0, &[])) < 1e-4, "day is steady");
        assert!(moved(&night, &mean(1, &[])) < 1e-4, "night is steady");
        assert!(moved(&sunny, &mean(2, &[])) < 1e-4, "sun is steady");
        let mut report = String::new();
        let mut check = |name: &str, base: &[[f32; 3]], rows: &[(Lab, f32)], kind: u8| {
            let now = mean(kind, rows);
            let d = moved(base, &now);
            let (a, b) = (avg(base), avg(&now));
            report.push_str(&format!(
                "{name}: moved {d:.4} (lum {:.4} -> {:.4})\n",
                lum(a),
                lum(b)
            ));
            assert!(
                d > 0.0005,
                "{name} does not change the picture: {d}\n{report}"
            );
            b
        };
        let (day_m, night_m, sunny_m) = (avg(&day), avg(&night), avg(&sunny));
        // Post rows (the day).
        let off = check(
            "eye adaptation off + exposure 2",
            &day,
            &[(Lab::EyeAdapt, 0.0), (Lab::Exposure, 2.0)],
            0,
        );
        assert!(lum(off) > lum(day_m), "a bigger exposure is brighter");
        let flat = check("tone curve off", &day, &[(Lab::ToneCurve, 0.0)], 0);
        assert!(
            lum(flat) > lum(day_m),
            "without the shoulder the highlights stay high"
        );
        let grey = check("saturation 0", &day, &[(Lab::Saturation, 0.0)], 0);
        assert!(
            (grey[0] - grey[2]).abs() < (day_m[0] - day_m[2]).abs(),
            "saturation 0 greys the colour"
        );
        check("contrast 2", &day, &[(Lab::Contrast, 2.0)], 0);
        check(
            "exposure bounds",
            &day,
            &[(Lab::ExposureMin, 3.0), (Lab::ExposureMax, 4.0)],
            0,
        );
        check("GTAO strength 4", &day, &[(Lab::AoStrength, 4.0)], 0);
        check(
            "GTAO radius 8",
            &day,
            &[(Lab::AoRadius, 8.0), (Lab::AoStrength, 4.0)],
            0,
        );
        check("bloom strength 1", &day, &[(Lab::BloomStrength, 1.0)], 0);
        check("bloom threshold 0", &day, &[(Lab::BloomThreshold, 0.0)], 0);
        check("bounce 8", &day, &[(Lab::Bounce, 8.0)], 0);
        // Light rows (the night, fog on).
        let dark = check("fire light 0", &night, &[(Lab::FireLight, 0.0)], 1);
        assert!(lum(dark) < lum(night_m), "no fire light is darker");
        let bright = check("lantern light 4", &night, &[(Lab::LanternLight, 4.0)], 1);
        assert!(
            lum(bright) > lum(night_m),
            "four times the lantern is brighter"
        );
        check("fire height 3", &night, &[(Lab::FireHeight, 3.0)], 1);
        // With the eye held (RENDER-01-R37-det41-1: at a pinned clock the eye takes its target
        // at once, so a darker picture is exposed up again and the mean says nothing of the
        // light itself), and the lanterns not casting: the test's wall hides half the floor from
        // the lantern (RENDER-01-R38-xgi38-6), which a short reach never lights anyway.
        standing.borrow_mut().push(("xgi.lantern_shadows", 0.0));
        let held = mean(1, &[(Lab::EyeAdapt, 0.0)]);
        let short = check(
            "light reach 0.25",
            &held,
            &[(Lab::LightReach, 0.25), (Lab::EyeAdapt, 0.0)],
            1,
        );
        assert!(lum(short) < lum(avg(&held)), "a shorter reach lights less");
        standing.borrow_mut().clear();
        check("beam gain 8", &night, &[(Lab::BeamGain, 8.0)], 1);
        check("fog density 3", &night, &[(Lab::FogDensity, 3.0)], 1);
        check("shadow softness 4", &sunny, &[(Lab::ShadowSoft, 4.0)], 2);
        // The shafts light fog-filled air only (lane xlight62): in clear weather the row moves
        // nothing, in the weather's fog it does.
        let clear_shafts = moved(&sunny, &mean(2, &[(Lab::ShaftGain, 8.0)]));
        assert!(
            clear_shafts < 1e-4,
            "no sun shafts in clear weather: {clear_shafts}"
        );
        let foggy = mean(4, &[]);
        check("shaft gain 8 (fog)", &foggy, &[(Lab::ShaftGain, 8.0)], 4);
        let _ = sunny_m;
        // The tuning registry's rows (`xtune`, RENDER-01-R38-xgi38-1..8; audited by lane xpanel44):
        // each row moves the picture of the scene its condition names (`xtune::condition`). A row
        // is judged against the same scene with `base` set, so a row that only acts on top of
        // another (the ground ceiling over a strong light) is shown to.
        let mut audit = |name: &str, kind: u8, base: &[(&str, f32)], rows: &[(&str, f32)]| {
            let first = mean_t(kind, &[], base);
            let mut both: Vec<(&str, f32)> = base.to_vec();
            both.extend_from_slice(rows);
            let now = mean_t(kind, &[], &both);
            let d = moved(&first, &now);
            report.push_str(&format!("{name}: moved {d:.4} ({rows:?} over {base:?})\n"));
            // The contact shadow fills the gaps of the shadow map (a short march at a wall's foot),
            // so on this floor it moves the mean by a millionth: still more than a repeat (< 1e-4
            // asserted above is the rows' tolerance; this row is judged against zero).
            let least = if name == "xgi.contact" { 1e-7 } else { 0.0005 };
            assert!(
                d > least,
                "tuning row {name} does not change scene {kind}: {d}\n{report}"
            );
            for (row, _) in rows {
                assert!(crate::xtune::find(row).is_some(), "{row}");
            }
        };
        audit("xgi.hdr off", 0, &[], &[("xgi.hdr", 0.0)]);
        audit("xgi.gi off", 0, &[], &[("xgi.gi", 0.0)]);
        audit("xgi.wall_gain", 1, &[], &[("xgi.wall_gain", 4.0)]);
        audit("xgi.light_warmth", 1, &[], &[("xgi.light_warmth", 0.0)]);
        // The row's default is 1.5 (RENDER-01-92): judge it at the darker end.
        audit("xgi.night_ambient", 1, &[], &[("xgi.night_ambient", 0.55)]);
        audit("xgi.moon_tint", 1, &[], &[("xgi.moon_tint", 0.0)]);
        // The sunlight row acts on the directed light: the sunny scene (2) has one.
        audit("xgi.sun_light", 2, &[], &[("xgi.sun_light", 2.0)]);
        // The key is the exposure's target: a picture the bounds already clamp (this test's bright
        // day is clamped at the lower one) ignores it, so the day's key is judged with the lower
        // bound out of the way.
        audit(
            "xgi.key_day",
            0,
            &[("xgi.adapt", 1.0), ("xgi.exposure_min", 0.1)],
            &[("xgi.key_day", 0.5)],
        );
        audit(
            "xgi.key_night",
            1,
            &[("xgi.adapt", 1.0)],
            &[("xgi.key_night", 0.3)],
        );
        audit(
            "xgi.adapt",
            0,
            &[("xgi.exposure_min", 0.1)],
            &[("xgi.adapt", 1.0)],
        );
        audit(
            "xgi.exposure_min",
            0,
            &[],
            &[("xgi.exposure_min", 1.8), ("xgi.exposure_max", 4.0)],
        );
        // The upper bound acts where the picture is darker than the key: a night with a high key.
        audit(
            "xgi.exposure_max",
            1,
            &[("xgi.adapt", 1.0), ("xgi.key_night", 0.3)],
            &[("xgi.exposure_max", 4.0)],
        );
        audit("xgi.contrast", 0, &[], &[("xgi.contrast", 1.6)]);
        audit("xgi.hue_keep", 0, &[], &[("xgi.hue_keep", 1.0)]);
        audit("xgi.saturation", 0, &[], &[("xgi.saturation", 0.5)]);
        audit("xgi.night_desat", 1, &[], &[("xgi.night_desat", 1.0)]);
        audit("xgi.bloom", 0, &[], &[("xgi.bloom", 0.4)]);
        audit(
            "xgi.bloom_threshold",
            0,
            &[("xgi.bloom", 0.4)],
            &[("xgi.bloom_threshold", 0.0)],
        );
        audit(
            "xgi.bloom_radius",
            0,
            &[("xgi.bloom", 0.4), ("xgi.bloom_threshold", 0.0)],
            &[("xgi.bloom_radius", 0.3)],
        );
        audit("xgi.ssgi_gain", 0, &[], &[("xgi.ssgi_gain", 6.0)]);
        audit(
            "xgi.ssgi_radius",
            0,
            &[("xgi.ssgi_gain", 6.0)],
            &[("xgi.ssgi_radius", 12.0)],
        );
        audit("xgi.air_glow", 3, &[], &[("xgi.air_glow", 1.0)]);
        // On by default now (owner 2026-12-09): the row is judged switched off.
        audit(
            "xgi.lantern_shadows",
            1,
            &[],
            &[("xgi.lantern_shadows", 0.0)],
        );
        audit("xgi.contact", 2, &[], &[("xgi.contact", 0.0)]);
        audit("xgi.specular", 1, &[], &[("xgi.specular", 2.0)]);
        // Three rows the scene cannot show: the two window rows light the windows of a town's
        // houses (a texture of the original's buildings, none here), and the light gain and the
        // ground ceiling act on the terrain's ground only (`x_one`'s `ground` case; this scene's
        // floor is an object), and the lit-ground bounce needs the terrain under the light
        // (`ground_height`); the bounce's history keeps frames, and a pinned clock (every scenario
        // and this test) takes the converged picture every frame (RENDER-01-R37-det41-1), so it
        // acts on a live clock only. `xtune::condition` says so, and the review scenario shows them.
        let shown: std::collections::BTreeSet<String> = report
            .lines()
            .filter_map(|l| l.split(" moved").next())
            .map(|n| {
                n.trim_end_matches(':')
                    .split(' ')
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        for knob in crate::xtune::knobs() {
            let by_audit = shown.contains(knob.name)
                || matches!(
                    knob.key,
                    crate::xtune::K::WindowGlow
                        | crate::xtune::K::WindowShare
                        | crate::xtune::K::LightGain
                        | crate::xtune::K::GroundCap
                        | crate::xtune::K::GroundBounce
                        | crate::xtune::K::SsgiHistory
                        // The spell rows act on a spell effect's moving light; this scene casts
                        // no spell (test `a_spell_light_is_raised_at_extreme_only` covers them).
                        | crate::xtune::K::SpellLightReach
                        | crate::xtune::K::SpellLightGain
                        // The moon's row acts on the night's directed light; the night scenes
                        // here have none (`directed` 0), the review scenario shows it.
                        | crate::xtune::K::MoonLight
                );
            assert!(by_audit, "{} is in no audit line:\n{report}", knob.name);
        }
        crate::xtune::reset_all();
        reset_lab_all();
        crate::quality::set_bloom(false);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        eprintln!("xlab36 lab rows:\n{report}");
    }

    /// RENDER-01-91: at Extreme the Bloom setting is the wide bloom's only way in.
    /// With it off the bloom's row changes nothing at all; with it on the picture changes, so a
    /// regression that ignores the setting again fails here. A bright lamp face over a dark
    /// floor, rendered to the linear `Rgba16Float` target the grade needs.
    #[test]
    fn bloom_off_is_no_bloom_at_extreme() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        crate::devtweak::reset_lab_all();
        crate::xtune::reset_all();
        let mut scene = Scene::empty();
        let mut quad = |name: &str, corners: [[f32; 3]; 4], normal: [f32; 3], rgb: [f32; 3]| {
            let mesh = crate::scene::Mesh {
                name: name.to_string(),
                vertices: corners
                    .iter()
                    .map(|&position| Vertex {
                        position,
                        normal,
                        uv: [0.0, 0.0],
                    })
                    .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![crate::scene::SubMeshRange {
                    first_index: 0,
                    index_count: 6,
                    material: 0,
                }],
                skin: None,
            };
            let material =
                crate::scene::Material::flat(Some(name.to_string()), [rgb[0], rgb[1], rgb[2], 1.0]);
            let mesh = scene.add_model(mesh, vec![material], Vec::new());
            scene.push_node(crate::scene::Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: name.to_string(),
                skinned: false,
            });
        };
        quad(
            "lamp",
            [
                [-1.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 3.0, 0.0],
                [-1.0, 3.0, 0.0],
            ],
            [0.0, 0.0, -1.0],
            [6.0, 6.0, 6.0],
        );
        quad(
            "floor",
            [
                [-12.0, 0.0, -12.0],
                [12.0, 0.0, -12.0],
                [12.0, 0.0, 12.0],
                [-12.0, 0.0, 12.0],
            ],
            [0.0, 1.0, 0.0],
            [0.02, 0.02, 0.02],
        );
        let (mut light, _) = crate::lighting::SceneLight::at_day_fraction_mode(
            0.5,
            crate::lighting::LightingMode::Modern,
        );
        light.directed = [0.0; 3];
        light.ambient = [0.2; 3];
        scene.light = Some(light);
        let camera = crate::camera::Camera::look_at(
            Vec3::new(0.0, 2.0, -6.0),
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::Y,
        )
        .with_clip(0.2, 200.0);
        scene.camera = crate::CameraSpec::named("bloom", camera);

        let format = wgpu::TextureFormat::Rgba16Float;
        let texture = |format, usage| {
            context.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bloom test"),
                size: wgpu::Extent3d {
                    width: 160,
                    height: 120,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let target = texture(
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = depth.create_view(&wgpu::TextureViewDescriptor::default());
        crate::quality::set_extreme_lights(true);
        crate::quality::set_light_override(Some(true));
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_weather_clock(0);
        renderer.set_camera(scene.camera.to_camera());
        // The mean linear colour with the Bloom setting `bloom` and the wide bloom's row at
        // `strength` (every other row default).
        let shot = |bloom: bool, strength: f32| -> Vec<[f32; 3]> {
            crate::quality::set_bloom(bloom);
            assert!(crate::xtune::set("xgi.bloom", strength).is_some());
            for _ in 0..4 {
                renderer.render_to(
                    &context.device,
                    &context.queue,
                    &scene,
                    &view,
                    &depth,
                    160,
                    120,
                );
            }
            let raw =
                read_texture_packed(&context.device, &context.queue, &target, 160, 120, 8).unwrap();
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|t| [0, 1, 2].map(|c| half_at(t, c).clamp(0.0, 64.0)))
                .collect()
        };
        // The mean absolute difference per pixel and channel.
        let moved = |a: &[[f32; 3]], b: &[[f32; 3]]| -> f32 {
            a.iter()
                .zip(b)
                .map(|(p, q)| (0..3).map(|i| (p[i] - q[i]).abs()).sum::<f32>())
                .sum::<f32>()
                / a.len().max(1) as f32
        };
        let off_with = shot(false, 0.1);
        let off_without = shot(false, 0.0);
        let on = shot(true, 0.1);
        let off = moved(&off_with, &off_without);
        assert!(
            off < 1e-5,
            "with the Bloom setting off the wide bloom's row changed the picture: {off}"
        );
        let on = moved(&on, &off_with);
        assert!(
            on > 1e-3,
            "with the Bloom setting on the wide bloom changed nothing: {on}"
        );
        crate::xtune::reset_all();
        crate::quality::set_bloom(false);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
    }

    /// RENDER-01-R39-icefire39-1..3: three figure quads side by side (a fire body, the ice golem's
    /// glass, a plain one). Below Extreme the classified scene is byte-identical to the unclassified
    /// one; at Extreme the fire body glows and pulses, the glass changes what it draws, the plain
    /// one stays.
    #[test]
    fn figure_fx_acts_only_at_extreme_and_the_ember_pulses() {
        use crate::figure_fx::FigureFx;
        let _gpu = crate::capture::switches_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let build = |fx: [FigureFx; 3]| {
            let mut scene = Scene::empty();
            for (i, fx) in fx.into_iter().enumerate() {
                let x = (i as f32 - 1.0) * 3.0;
                let mesh = crate::scene::Mesh {
                    name: format!("fx{i}"),
                    vertices: [
                        [-1.0, 0.0, -1.0],
                        [1.0, 0.0, -1.0],
                        [1.0, 0.0, 1.0],
                        [-1.0, 0.0, 1.0],
                    ]
                    .iter()
                    .map(|&p| Vertex {
                        position: [p[0] + x, p[1], p[2]],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0, 0.0],
                    })
                    .collect(),
                    indices: vec![0, 1, 2, 0, 2, 3],
                    submeshes: vec![crate::scene::SubMeshRange {
                        first_index: 0,
                        index_count: 6,
                        material: 0,
                    }],
                    skin: None,
                };
                let mut material = crate::scene::Material::flat(Some(format!("fx{i}")), [0.5; 4]);
                material.figure_fx = fx;
                let mesh = scene.add_model(mesh, vec![material], Vec::new());
                scene.push_node(crate::scene::Node {
                    mesh,
                    transform: Mat4::IDENTITY,
                    kind: NodeKind::Figure,
                    label: format!("fx{i}"),
                    skinned: false,
                });
            }
            let (mut day, _) = crate::lighting::SceneLight::at_day_fraction_mode(
                0.5,
                crate::lighting::LightingMode::Modern,
            );
            day.shadows = false;
            day.fog_curve = None;
            day.directed = [0.15; 3];
            day.ambient = [0.1; 3];
            scene.light = Some(day);
            let camera =
                crate::camera::Camera::look_at(Vec3::new(0.0, 12.0, -0.01), Vec3::ZERO, Vec3::Y)
                    .with_clip(0.5, 200.0);
            scene.camera = crate::CameraSpec::named("figure fx", camera);
            scene
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let frame = |scene: &Scene, seconds: f32| {
            let mut renderer = GpuRenderer::new(&context, scene, format).unwrap();
            renderer.set_clock(Some(seconds));
            renderer.set_weather_clock(0);
            renderer.set_camera(scene.camera.to_camera());
            // Two frames: the first writes the ember pulse, the second shows it.
            let _ = draw(&context, &renderer, scene);
            draw(&context, &renderer, scene)
        };
        // The mean of a box around the quad `i`'s centre.
        let mean = |f: &Frame, scene: &Scene, i: usize| {
            let m = scene.camera.to_camera().view_projection(160.0 / 120.0).0;
            let world = Vec3::new((i as f32 - 1.0) * 3.0, 0.0, 0.0);
            let clip: Vec<f32> = (0..4)
                .map(|r| m[0][r] * world.x + m[1][r] * world.y + m[2][r] * world.z + m[3][r])
                .collect();
            let cx = ((clip[0] / clip[3] * 0.5 + 0.5) * 160.0) as usize;
            let cy = ((0.5 - clip[1] / clip[3] * 0.5) * 120.0) as usize;
            let mut sum = [0.0f32; 3];
            for y in cy - 3..cy + 3 {
                for x in cx - 3..cx + 3 {
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += f32::from(f.rgba8[(y * 160 + x) * 4 + c]) / 36.0;
                    }
                }
            }
            sum
        };
        let plain = build([FigureFx::None; 3]);
        let fx = build([
            FigureFx::Ember { hot: false },
            FigureFx::IceGlass,
            FigureFx::None,
        ]);
        crate::quality::set_light_override(Some(true));
        // Below Extreme: nothing changes, not one byte.
        let (a, b) = (frame(&plain, 0.0), frame(&fx, 0.0));
        assert_eq!(
            a.rgba8, b.rgba8,
            "High draws the classified figures as before"
        );
        // At Extreme.
        crate::quality::set_extreme_lights(true);
        let times = [0.0f32, 0.6, 1.2, 1.8];
        let pulses: Vec<[f32; 3]> = times
            .iter()
            .map(|&t| mean(&frame(&fx, t), &fx, 0))
            .collect();
        let base = frame(&plain, 0.0);
        let glow = frame(&fx, 0.0);
        let glass_x = mean(&glow, &fx, 1);
        let glass_plain = mean(&base, &plain, 1);
        let control_x = mean(&glow, &fx, 2);
        let control_plain = mean(&base, &plain, 2);
        crate::quality::set_extreme_lights(false);
        crate::quality::set_light_override(None);
        let (lo, hi) = pulses.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[0]), hi.max(p[0]))
        });
        eprintln!("icefire39 ember red over time {pulses:?}; glass {glass_x:?} vs {glass_plain:?}");
        assert!(hi - lo > 6.0, "the ember pulses: {lo}..{hi}");
        assert!(
            lo > mean(&base, &plain, 0)[0] + 5.0,
            "the ember glows: {lo}"
        );
        let moved: f32 = glass_x
            .iter()
            .zip(glass_plain)
            .map(|(a, b)| (a - b).abs())
            .sum();
        assert!(
            moved > 4.0,
            "the glass draws differently at Extreme: {moved}"
        );
        for (a, b) in control_x.iter().zip(control_plain) {
            assert!(
                (a - b).abs() < 1.5,
                "the plain figure stays: {control_x:?} {control_plain:?}"
            );
        }
    }
}
