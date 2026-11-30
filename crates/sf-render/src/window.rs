// SPDX-License-Identifier: GPL-3.0-or-later
//! The windowed front: a `winit` window with a `wgpu` surface — and the **bounded** run that
//! makes it verifiable on a machine no one is looking at.
//!
//! # Two paths, one renderer and one capture writer
//!
//! * [`run_bounded`] needs **no window**: it creates one device, draws `frames` frames through
//!   the same [`GpuRenderer`] the capture uses, and writes the last one through the same
//!   [`crate::capture::write_capture`] the offscreen capture uses. This is the path a test can
//!   assert on, and the fallback when no window can be created.
//! * [`run_windowed`] opens a window and presents frames to it; it then produces its artefact
//!   through [`run_bounded`] as well, so a presented run and a headless run cannot produce
//!   different metadata for the same tick and camera. The renderer is the only difference
//!   (`docs/ARCHITECTURE.md` section 5, `docs/AGENT_SURFACE.md` §3 rule 4).
//!
//! # What a window proves, and what it does not
//!
//! A window that opens on a machine nobody is watching is **not** proof that it looks right.
//! What is proven here is that the windowed front runs the same sim-driven scene through the
//! same render pipeline and writes a frame with the same metadata; the appearance of the
//! presented surface is not measured (`evidence/wave-s-11-window.md` states this).

use crate::capture::{write_capture, CaptureResult, CaptureWrite};
use crate::error::{err, ErrorKind, R};
use crate::gpu::{GpuContext, GpuRenderer, RenderBackend, WgpuBackend};
use crate::scene::Scene;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

/// How to open the window.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Cover the monitor in borderless fullscreen (`set windowmode borderless` in a scenario).
    /// A review/demo run draws at the monitor's own resolution; golden captures stay windowed so
    /// their surface is the size every machine compares at.
    pub fullscreen: bool,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            title: "OpenForce — sf-render".to_string(),
            width: 1024,
            height: 768,
            fullscreen: false,
        }
    }
}

/// Where a bounded run writes its last frame: the same capture contract the offscreen capture
/// uses (image, metadata sidecar, tick, camera, sim hash, build).
#[derive(Clone, Debug)]
pub struct BoundedCapture {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub tick: u64,
    pub sim_hash: String,
    pub build: String,
}

/// A bounded windowed run: render exactly `frames` frames, and (optionally) write the last one
/// through the capture path.
#[derive(Clone, Debug)]
pub struct WindowRunRequest {
    pub scene: Scene,
    pub window: WindowOptions,
    pub frames: u64,
    pub capture: Option<BoundedCapture>,
}

impl WindowRunRequest {
    /// A run of `frames` frames at the default window size, with no artefact.
    pub fn new(scene: Scene, frames: u64) -> Self {
        Self {
            scene,
            window: WindowOptions::default(),
            frames,
            capture: None,
        }
    }
}

/// What a bounded run did. Every field names what it counts; a skip carries its reason.
#[derive(Clone, Debug)]
pub struct RunReport {
    /// Frames drawn to a real window surface (`0` when no window was presented).
    pub frames_presented: u64,
    /// Frames drawn through the offscreen render path (`0` when the run was skipped).
    pub frames_rendered: u64,
    /// Whether a window/surface presented frames on this machine.
    pub presented: bool,
    /// Why the window was not presented, when it was not.
    pub fallback_reason: Option<String>,
    /// The written capture, when one was asked for and a device exists.
    pub capture: Option<CaptureResult>,
    /// Why the run was skipped (no adapter, or a scene with no geometry).
    pub skip_reason: Option<String>,
    /// The device the frames were drawn on, when there was one.
    pub adapter: Option<String>,
}

impl RunReport {
    fn skipped(reason: String) -> RunReport {
        RunReport {
            frames_presented: 0,
            frames_rendered: 0,
            presented: false,
            fallback_reason: None,
            capture: None,
            skip_reason: Some(reason),
            adapter: None,
        }
    }
}

/// The bounded run the windowed front is built on: draw `frames` frames through the render path
/// and write the last one through the capture path. Needs a device but **no window**, so the
/// windowed front's artefact is verifiable where no display exists.
///
/// A scene with no geometry is refused rather than captured (`crate::capture`'s rule), and a
/// machine with no adapter is a loud skip — never a fabricated frame, never a panic.
pub fn run_bounded(scene: Scene, frames: u64, capture: Option<BoundedCapture>) -> R<RunReport> {
    if frames == 0 {
        return Err(err(
            ErrorKind::Limit,
            "a bounded run needs at least one frame",
        ));
    }
    if !scene.stats.has_geometry() {
        return Ok(RunReport::skipped(format!(
            "the scene has no geometry ({} nodes, {} drawn triangles, {} entities); refusing to \
             run a capture that would claim geometry",
            scene.nodes.len(),
            scene.stats.drawn_triangles,
            scene.stats.entities
        )));
    }
    let (width, height) = match &capture {
        Some(c) => (c.width, c.height),
        None => (640, 480),
    };
    if width == 0 || height == 0 {
        return Err(err(
            ErrorKind::Schema,
            "a bounded run's capture width and height must both be non-zero",
        ));
    }
    let Some(backend) = WgpuBackend::create(&scene)? else {
        return Ok(RunReport::skipped(
            "no wgpu adapter is available on this machine; the bounded run was skipped, not faked"
                .to_string(),
        ));
    };
    let adapter = backend.adapter_description();
    let mut last = None;
    for _ in 0..frames {
        last = Some(backend.render_offscreen(&scene, width, height)?);
    }
    let mut report = RunReport {
        frames_presented: 0,
        frames_rendered: frames,
        presented: false,
        fallback_reason: None,
        capture: None,
        skip_reason: None,
        adapter: Some(adapter.clone()),
    };
    if let (Some(c), Some(frame)) = (&capture, last) {
        let result = write_capture(
            &frame,
            &CaptureWrite {
                image_path: &c.image_path,
                metadata_path: &c.metadata_path,
                scene: &scene,
                tick: c.tick,
                sim_hash: &c.sim_hash,
                build: &c.build,
                backend: "wgpu",
                adapter: &adapter,
            },
        )?;
        report.capture = Some(result);
    }
    Ok(report)
}

/// Open a window and present `frames` frames of `request.scene`, then write the artefact through
/// the same bounded path. When the window cannot be created the run **falls back** to the
/// bounded offscreen path and reports why, rather than failing or pretending.
pub fn run_windowed(request: WindowRunRequest) -> R<RunReport> {
    if request.frames == 0 {
        return Err(err(
            ErrorKind::Limit,
            "a bounded run needs at least one frame",
        ));
    }
    if !request.scene.stats.has_geometry() {
        return Ok(RunReport::skipped(format!(
            "the scene has no geometry ({} nodes, {} drawn triangles, {} entities); refusing to \
             run a capture that would claim geometry",
            request.scene.nodes.len(),
            request.scene.stats.drawn_triangles,
            request.scene.stats.entities
        )));
    }
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            let mut report = run_bounded(
                request.scene.clone(),
                request.frames,
                request.capture.clone(),
            )?;
            report.fallback_reason = Some(format!("winit event loop: {e}"));
            return Ok(report);
        }
    };
    let mut app = App::new(request.clone());
    let outcome = match event_loop.run_app(&mut app) {
        Ok(()) => app.outcome.clone(),
        Err(e) => AppOutcome::FellBack(format!("winit run: {e}")),
    };
    // Release the window and its device before the artefact is written, so the two do not hold
    // two devices at once.
    drop(app);
    match outcome {
        AppOutcome::Presented {
            frames_presented,
            adapter,
        } => {
            // The artefact comes from the same bounded path a headless run uses, so the
            // presented run and the headless run cannot disagree on the metadata.
            let mut report = run_bounded(request.scene.clone(), 1, request.capture.clone())?;
            report.presented = true;
            report.frames_presented = frames_presented;
            report.fallback_reason = None;
            if report.adapter.is_none() {
                report.adapter = Some(adapter);
            }
            Ok(report)
        }
        AppOutcome::FellBack(reason) => {
            let mut report = run_bounded(
                request.scene.clone(),
                request.frames,
                request.capture.clone(),
            )?;
            report.fallback_reason = Some(reason);
            Ok(report)
        }
    }
}

enum AppOutcome {
    Presented {
        frames_presented: u64,
        adapter: String,
    },
    FellBack(String),
}

impl Clone for AppOutcome {
    fn clone(&self) -> Self {
        match self {
            AppOutcome::Presented {
                frames_presented,
                adapter,
            } => AppOutcome::Presented {
                frames_presented: *frames_presented,
                adapter: adapter.clone(),
            },
            AppOutcome::FellBack(reason) => AppOutcome::FellBack(reason.clone()),
        }
    }
}

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    renderer: GpuRenderer,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
}

impl State {
    fn resize(&mut self, width: u32, height: u32) {
        let max_dimension = self.context.device.limits().max_texture_dimension_2d.max(1);
        self.config.width = width.clamp(1, max_dimension);
        self.config.height = height.clamp(1, max_dimension);
        self.surface.configure(&self.context.device, &self.config);
        self.depth = create_depth(&self.context.device, self.config.width, self.config.height);
    }

    fn draw(&self, scene: &Scene) -> R<()> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            // A suboptimal frame is still drawn; every other state means "skip this frame" and
            // the next resize or redraw reconfigures. Never a panic.
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => return Ok(()),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.renderer.render_to(
            &self.context.device,
            &self.context.queue,
            scene,
            &view,
            &self.depth,
            self.config.width,
            self.config.height,
        );
        self.context.queue.present(frame);
        Ok(())
    }
}

struct App {
    request: WindowRunRequest,
    state: Option<State>,
    frames_presented: u64,
    outcome: AppOutcome,
}

impl App {
    fn new(request: WindowRunRequest) -> Self {
        Self {
            request,
            state: None,
            frames_presented: 0,
            outcome: AppOutcome::FellBack("the window never opened".to_string()),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match build_state(event_loop, &self.request.scene, &self.request.window) {
            Ok(state) => {
                state.window.request_redraw();
                self.state = Some(state);
            }
            Err(e) => {
                self.outcome = AppOutcome::FellBack(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => {
                self.outcome = AppOutcome::Presented {
                    frames_presented: self.frames_presented,
                    adapter: state.context.description(),
                };
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    state.resize(size.width, size.height);
                    state.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = state.draw(&self.request.scene) {
                    eprintln!("sf-render draw: {e}");
                }
                self.frames_presented = self.frames_presented.saturating_add(1);
                if self.frames_presented >= self.request.frames {
                    self.outcome = AppOutcome::Presented {
                        frames_presented: self.frames_presented,
                        adapter: state.context.description(),
                    };
                    event_loop.exit();
                } else {
                    state.window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn build_state(event_loop: &ActiveEventLoop, scene: &Scene, options: &WindowOptions) -> R<State> {
    let attributes = Window::default_attributes()
        .with_title(options.title.clone())
        .with_inner_size(LogicalSize::new(
            options.width as f64,
            options.height as f64,
        ));
    let window = Arc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| err(ErrorKind::Io, format!("create window: {e}")))?,
    );
    let size = window.inner_size();
    let Some(context) = GpuContext::create()? else {
        return Err(err(
            ErrorKind::Unsupported,
            "no wgpu adapter is available on this machine",
        ));
    };
    let surface = context
        .instance
        .create_surface(window.clone())
        .map_err(|e| err(ErrorKind::Io, format!("create surface: {e}")))?;
    let capabilities = surface.get_capabilities(&context.adapter);
    let format = capabilities
        .formats
        .first()
        .copied()
        .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb);
    // A surface must not exceed the device's maximum texture size; a window larger than that
    // (a 4K window on a downlevel-limits device) would otherwise fail validation inside wgpu.
    let max_dimension = context.device.limits().max_texture_dimension_2d.max(1);
    let width = size.width.clamp(1, max_dimension);
    let height = size.height.clamp(1, max_dimension);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Srgb,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&context.device, &config);
    let renderer = GpuRenderer::new(&context, scene, format)?;
    let depth = create_depth(&context.device, width, height);
    Ok(State {
        window,
        surface,
        context,
        renderer,
        config,
        depth,
    })
}

fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render window depth"),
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
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}
