// SPDX-License-Identifier: GPL-3.0-or-later
//! The window: a `winit` window with a `wgpu` surface, the setup's panels drawn with `egui`.
//!
//! The shell mirrors the editor's (`apps/editor/src/shell.rs`): the same `GpuContext`, the same
//! surface configuration, the same `egui-wgpu` renderer, and the same bounded capture
//! (`--capture FILE --frames N`) which reads the presented surface back to a PNG - so a capture
//! is the real window and not a second drawing path (`docs/TESTING.md`).

use std::path::Path;
use std::sync::Arc;

use egui_wgpu::{Renderer as EguiRenderer, ScreenDescriptor};
use egui_winit::State as EguiWinit;
use sf_core::error::{Error, ErrorKind, R};
use sf_render::GpuContext;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::Setup;
use crate::cli::Options;

/// The window's default size in logical pixels.
pub const DEFAULT_WIDTH: u32 = 1100;
pub const DEFAULT_HEIGHT: u32 = 940;

/// The window's icon: the same art the exe carries (`assets/icon`, embedded by `build.rs`).
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon/openforce-64.png");

/// The icon as winit takes it (`None` if the PNG does not decode, which only a broken build
/// could make happen).
fn window_icon() -> Option<winit::window::Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buffer.truncate(info.buffer_size());
    winit::window::Icon::from_rgba(buffer, info.width, info.height).ok()
}

/// The text the font check lays out.
const FONT_PROBE: &str = "OpenForce setup - conversion";

/// Run the window until it closes, or the bounded capture.
pub fn run(options: Options) -> R<()> {
    let event_loop =
        EventLoop::new().map_err(|e| err(ErrorKind::Io, format!("event loop: {e}")))?;
    let mut app = App::new(options);
    event_loop
        .run_app(&mut app)
        .map_err(|e| err(ErrorKind::Io, format!("winit run: {e}")))?;
    match app.failure.take() {
        Some(message) => Err(err(ErrorKind::Io, message)),
        None => Ok(()),
    }
}

fn err(kind: ErrorKind, text: String) -> Error {
    Error::new(kind).context(text)
}

/// The egui context the setup draws with: the dark theme, and fonts that really draw text.
pub fn setup_context() -> R<egui::Context> {
    let ctx = egui::Context::default();
    ctx.set_visuals(egui::Visuals::dark());
    check_fonts(&ctx)?;
    Ok(ctx)
}

/// Refuse a context whose fonts cannot draw [`FONT_PROBE`] (egui without `default_fonts` draws a
/// synthetic box per character).
fn check_fonts(ctx: &egui::Context) -> R<()> {
    let mut missing = 0usize;
    let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
        ctx.fonts_mut(|fonts| {
            let galley = fonts.layout_no_wrap(
                FONT_PROBE.to_owned(),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            );
            for row in &galley.rows {
                let mut first: Option<([u16; 2], [u16; 2], f32)> = None;
                for glyph in &row.row.glyphs {
                    if glyph.chr.is_whitespace() {
                        continue;
                    }
                    let uv = (glyph.uv_rect.min, glyph.uv_rect.max);
                    match first {
                        None => first = Some((uv.0, uv.1, glyph.advance_width)),
                        Some((min, max, advance)) => {
                            if uv == (min, max) && glyph.advance_width == advance {
                                missing += 1;
                            }
                        }
                    }
                }
            }
        });
    });
    output.textures_delta.clear();
    if missing == 0 {
        Ok(())
    } else {
        Err(err(
            ErrorKind::Unsupported,
            format!(
                "the setup's fonts cannot draw its own text ({missing} boxed character(s)); \
                 build with egui's `default_fonts` feature"
            ),
        ))
    }
}

struct State {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    config: wgpu::SurfaceConfiguration,
    egui: egui::Context,
    egui_winit: EguiWinit,
    renderer: EguiRenderer,
    can_capture: bool,
}

impl State {
    fn resize(&mut self, width: u32, height: u32) {
        let max = self.context.device.limits().max_texture_dimension_2d.max(1);
        self.config.width = width.clamp(1, max);
        self.config.height = height.clamp(1, max);
        self.surface.configure(&self.context.device, &self.config);
    }
}

struct App {
    options: Options,
    setup: Setup,
    state: Option<State>,
    frames: u64,
    /// Frames whose surface could not be presented in a row (a lost surface must not spin).
    unshown: u32,
    failure: Option<String>,
    /// The next scripted step, and the frames a `wait` still holds.
    script_at: usize,
    waiting: u64,
}

impl App {
    fn new(options: Options) -> Self {
        let setup = Setup::new(&options);
        Self {
            options,
            setup,
            state: None,
            frames: 0,
            unshown: 0,
            failure: None,
            script_at: 0,
            waiting: 0,
        }
    }

    /// The scripted step for this frame, if the run has one (`wait:N` holds N frames).
    fn run_steps(&mut self) {
        if self.waiting > 0 {
            self.waiting -= 1;
            return;
        }
        // A `repo:wait:plan` step holds the script until its state arrives.
        if self.setup.holds_script() {
            return;
        }
        let Some(step) = self.options.script.get(self.script_at).cloned() else {
            return;
        };
        self.script_at += 1;
        if let crate::cli::Step::Wait(frames) = step {
            self.waiting = frames;
        }
        self.setup.step(&step);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match build_state(event_loop, &self.options) {
            Ok(state) => {
                state.window.request_redraw();
                self.state = Some(state);
            }
            Err(e) => {
                self.failure = Some(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.state.is_none() {
            return;
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            self.run_steps();
            self.setup.poll();
        }
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let response = state.egui_winit.on_window_event(&state.window, &event);
        let mut close = self.setup.close;
        match event {
            WindowEvent::CloseRequested => close = true,
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    state.resize(size.width, size.height);
                    state.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = state.window.inner_size();
                if size.width > 0 && size.height > 0 {
                    state.resize(size.width, size.height);
                    state.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                match draw_frame(state, &mut self.setup, &self.options, self.frames) {
                    Err(e) => {
                        self.failure = Some(format!("draw: {e}"));
                        close = true;
                    }
                    Ok(false) => {
                        // The surface could not be presented: this frame does not count, and the
                        // same one is drawn again (a capture frame must not be lost). A surface
                        // that stays lost is a failure, not a spin.
                        self.unshown = self.unshown.saturating_add(1);
                        if self.unshown > 600 {
                            self.failure =
                                Some("the window's surface stayed unavailable".to_string());
                            close = true;
                        } else {
                            state.window.request_redraw();
                        }
                    }
                    Ok(true) => {
                        self.unshown = 0;
                        self.frames = self.frames.saturating_add(1);
                        if let Some(frames) = self.options.frames {
                            if self.frames >= frames {
                                close = true;
                            }
                        }
                        // A shot run ends with its script: the last capture is written and
                        // nothing waits or holds any more (the frame count is only its cap).
                        if self.options.capture_dir.is_some()
                            && self.script_at >= self.options.script.len()
                            && self.waiting == 0
                            && !self.setup.holds_script()
                        {
                            close = true;
                        }
                        // A running conversion has no wake-up of its own: keep drawing while it runs.
                        let owes_frames = self
                            .options
                            .frames
                            .is_some_and(|frames| self.frames < frames);
                        if owes_frames || self.setup.busy() || state.egui.has_requested_repaint() {
                            state.window.request_redraw();
                        }
                    }
                }
            }
            _ => {
                if response.repaint {
                    state.window.request_redraw();
                }
            }
        }
        if close || self.setup.close {
            event_loop.exit();
        }
    }
}

fn draw_frame(
    state: &mut State,
    setup: &mut Setup,
    options: &Options,
    frame_index: u64,
) -> R<bool> {
    let capture = match (&options.capture, options.frames) {
        (Some(path), Some(frames)) if frames.saturating_sub(1) == frame_index => Some(path.clone()),
        _ => None,
    };
    draw_frame_to(state, setup, options, capture.as_deref())
}

/// Draw one frame; `false` when the surface could not be presented (the frame is not counted and
/// is tried again, so a capture frame is never lost - a busy machine times a surface out).
fn draw_frame_to(
    state: &mut State,
    setup: &mut Setup,
    options: &Options,
    capture: Option<&Path>,
) -> R<bool> {
    let mut raw_input = state.egui_winit.take_egui_input(&state.window);
    // A capture run takes no real pointer: the OS cursor's place would light a button under
    // it and make the picture depend on where the mouse happened to be. A scripted click
    // pushes its own events below.
    if options.capture.is_some() || options.capture_dir.is_some() {
        raw_input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }
            )
        });
    }
    if let Some((x, y)) = setup.take_click() {
        // A scripted click (a capture run): where a person's click would land.
        let ppp = state.egui.pixels_per_point().max(0.1);
        let pos = egui::pos2(x / ppp, y / ppp);
        raw_input.events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
    }
    let full_output = state.egui.run_pass(raw_input, |ctx| setup.ui(ctx));
    state
        .egui_winit
        .handle_platform_output(&state.window, full_output.platform_output.clone());
    let pixels_per_point = state.egui.pixels_per_point();
    let screen = ScreenDescriptor {
        size_in_pixels: [state.config.width, state.config.height],
        pixels_per_point,
    };
    let primitives = state.egui.tessellate(full_output.shapes, pixels_per_point);
    for (id, deltas) in &full_output.textures_delta.set {
        for delta in deltas {
            state
                .renderer
                .update_texture(&state.context.device, &state.context.queue, *id, delta);
        }
    }
    let texture = match state.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        _ => {
            // No frame is drawn this time (an outdated, lost or timed-out surface): configure it
            // again and let the caller retry this frame. The deltas were applied above, so they
            // must be cleared - epaint panics on a value dropped unapplied, and a capture run of a
            // job changes the log's text (and with it the font atlas) on almost every frame.
            state
                .surface
                .configure(&state.context.device, &state.config);
            let mut delta = full_output.textures_delta;
            delta.set.clear();
            delta.clear();
            return Ok(false);
        }
    };
    let view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder =
        state
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("setup frame"),
            });
    let user_cmd = state.renderer.update_buffers(
        &state.context.device,
        &state.context.queue,
        &mut encoder,
        &primitives,
        &screen,
    );
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("setup egui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.09,
                        g: 0.095,
                        b: 0.105,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        state
            .renderer
            .render(&mut pass.forget_lifetime(), &primitives, &screen);
    }
    state
        .context
        .queue
        .submit(user_cmd.into_iter().chain([encoder.finish()]));
    for id in &full_output.textures_delta.free {
        state.renderer.free_texture(id);
    }
    let mut textures_delta = full_output.textures_delta;
    textures_delta.set.clear();
    textures_delta.clear();
    if let Some(path) = capture {
        write_capture(state, &texture.texture, path)?;
    }
    // A `capture:NAME` script step: the shots runner's several captures per run.
    if let Some((name, order)) = setup.take_capture() {
        if let Some(dir) = setup.capture_dir.clone() {
            std::fs::create_dir_all(&dir)
                .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", dir.display())))?;
            write_capture(
                state,
                &texture.texture,
                &dir.join(format!("{order:02}_{name}.png")),
            )?;
        }
    }
    state.context.queue.present(texture);
    if full_output
        .viewport_output
        .values()
        .any(|v| v.repaint_delay.is_zero())
    {
        state.window.request_redraw();
    }
    Ok(true)
}

/// Read the presented surface back to a PNG (the same writer the game's captures use).
fn write_capture(state: &State, texture: &wgpu::Texture, path: &Path) -> R<()> {
    if !state.can_capture {
        return Err(err(
            ErrorKind::Unsupported,
            "the surface cannot be read back (no COPY_SRC)".to_string(),
        ));
    }
    let (width, height) = (state.config.width, state.config.height);
    let mut rgba8 = sf_render::gpu::read_texture_rgba8(
        &state.context.device,
        &state.context.queue,
        texture,
        width,
        height,
    )?;
    if matches!(
        state.config.format,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    ) {
        for px in rgba8.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }
    for px in rgba8.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    sf_render::write_png(
        path,
        &sf_render::GpuFrame {
            width,
            height,
            rgba8,
        },
    )?;
    eprintln!(
        "openforce-setup: wrote {} ({width}x{height})",
        path.display()
    );
    Ok(())
}

fn build_state(event_loop: &ActiveEventLoop, options: &Options) -> R<State> {
    let width = options.width.unwrap_or(DEFAULT_WIDTH);
    let height = options.height.unwrap_or(DEFAULT_HEIGHT);
    let capturing = options.capture.is_some() || options.capture_dir.is_some();
    // A fixture run says so in its title: a capture can never be mistaken for a real one.
    let title = match &options.modrepo_fixture {
        Some(dir) => format!("OpenForce - FIXTURE ({})", dir.display()),
        None => "OpenForce".to_string(),
    };
    let attributes = Window::default_attributes()
        .with_title(title)
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(f64::from(width), f64::from(height)))
        .with_min_inner_size(LogicalSize::new(800.0, 560.0));
    let attributes = if capturing {
        attributes
            .with_inner_size(winit::dpi::PhysicalSize::new(width, height))
            .with_decorations(false)
    } else {
        attributes
    };
    let window = Arc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| err(ErrorKind::Io, format!("create window: {e}")))?,
    );
    if capturing {
        window.set_maximized(false);
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
    }
    let size = window.inner_size();
    let Some(context) = GpuContext::create()? else {
        return Err(err(
            ErrorKind::Unsupported,
            "no wgpu adapter is available on this machine".to_string(),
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
    let max = context.device.limits().max_texture_dimension_2d.max(1);
    // A capture is exactly the size the shot asked for: the monitor's DPI scaling must not
    // decide the picture's size (a 150 % monitor drew 1650x1410 for a 1100x940 window), and
    // the UI is laid out at 1:1 in it.
    let (width, height) = if capturing {
        (width.clamp(1, max), height.clamp(1, max))
    } else {
        (size.width.clamp(1, max), size.height.clamp(1, max))
    };
    let can_capture = capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC);
    let config = wgpu::SurfaceConfiguration {
        usage: if can_capture {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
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
    let egui = setup_context()?;
    // A capture lays the UI out at 1:1 (the window is the shot's size), a normal window
    // follows the monitor's scale.
    let scale = if capturing {
        1.0
    } else {
        window.scale_factor() as f32
    };
    let egui_winit = EguiWinit::new(
        egui.clone(),
        egui::ViewportId::ROOT,
        &window,
        Some(scale),
        None,
        Some(max as usize),
    );
    let renderer = EguiRenderer::new(
        &context.device,
        format,
        egui_wgpu::RendererOptions::default(),
    );
    Ok(State {
        window,
        surface,
        context,
        config,
        egui,
        egui_winit,
        renderer,
        can_capture,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_context_has_fonts_that_draw_text() {
        let ctx = setup_context().expect("the setup's fonts draw its own text");
        drop(ctx);
    }
}
