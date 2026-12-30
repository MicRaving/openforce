// SPDX-License-Identifier: GPL-3.0-or-later
//! A skin: the flat quads of a UI `.msb` mesh, drawn at a control's top-left corner.
//!
//! # The mesh convention (`UI-01-03`, exact)
//!
//! A UI mesh vertex is `(x, 0, z)`: **screen x = x, screen y = -z**, in pixels, with the mesh
//! origin at the control's top-left corner. The half-pixel offsets in the files (`-0.5`,
//! `226.499`) are authoring artefacts: a quad's pixel columns are
//! `round(x_min + 0.5) .. round(x_max + 0.5)`. UV `v` is measured from the **bottom** of the
//! picture, `u` from the left. A skin is one or more such quads, drawn in submesh order.

use std::sync::Arc;

use sf_assets::MsbDocument;
use sf_render::hud::Surface;
use sf_render::R;

use crate::assets::{AssetLoader, Texture};

/// The colour a **picture** is drawn in while its button is blocked (`UI-01-121`).
///
/// A picture button carries its own art (a spell, a unit, a hero's face); the engine tells a
/// blocked button from a usable one by drawing that art a darker version of itself, never by a
/// veil over it: the button's *disabled brightness* is a signed percent (`+0x3B2`, written
/// through the button's vtable slot `+0x2D0` = `0x00932600`) and state 5 of the per-frame update
/// (`0x0091D5F0`) colors the picture by `1 + percent / 100`. The command row's
/// `<Ctrl>btnAction%u` slots (`0x009CC110`) and every `<Ctrl>btnMonument%u` of the monument
/// window (`0x00A4AEE0`) set **-50**, so a blocked spell, unit or hero shows at half its colour.
/// White leaves the picture at its own brightness.
pub const BLOCKED_PICTURE: [u8; 3] = blocked_picture(COMMAND_ROW_BRIGHTNESS);

/// The disabled brightness of the command row's slots and the monument buttons (`0x009CC110`,
/// `0x00A4AEE0`), the top bar's quick-select group and quick-spell cells (`0x009DF550`) and the
/// detail view's cells (`0x00A43510`): -50 percent.
///
/// The inventory's own character and toggle buttons (`<Ctrl>pbtChar%u`, `<Ctrl>btToggle%u`,
/// `0x009B4870`) carry -40 instead - the same rule with another percent; their look is not
/// changed here.
pub const COMMAND_ROW_BRIGHTNESS: i8 = -50;

/// The colour a picture is drawn in at disabled brightness `percent` (`UI-01-121`):
/// `1 + percent / 100` of each channel, the alpha untouched. 0 leaves it at its own colour.
pub const fn blocked_picture(percent: i8) -> [u8; 3] {
    if percent == 0 {
        return [255; 3];
    }
    // 1 + percent/100 in 255ths, rounded to the nearest byte as the engine's own colour
    // conversion does (0x007B1890 rounds `v x 255`); a percent of at most -100 stays positive.
    let scale = 100 + percent as i32;
    let v = (255 * scale + 50) / 100;
    let v = if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    };
    [v; 3]
}

/// The colour a picture is drawn in: [`BLOCKED_PICTURE`] while its button cannot be pressed.
pub fn picture_colour(enabled: bool) -> [u8; 3] {
    if enabled {
        [255; 3]
    } else {
        BLOCKED_PICTURE
    }
}

/// One axis-aligned textured quad, in pixels relative to the control's top-left corner.
#[derive(Clone, Debug)]
pub struct SkinQuad {
    /// Left edge (`x_min`, as authored).
    pub x0: f32,
    /// Top edge (`-z_max`).
    pub y0: f32,
    /// Right edge (`x_max`).
    pub x1: f32,
    /// Bottom edge (`-z_min`).
    pub y1: f32,
    /// `u` at the left edge.
    pub u0: f32,
    /// `v` at the top edge.
    pub v0: f32,
    /// `u` at the right edge.
    pub u1: f32,
    /// `v` at the bottom edge.
    pub v1: f32,
    /// The texture stem the material names.
    pub texture_stem: String,
    /// The decoded texture, or `None` when no file was found for the stem.
    pub texture: Option<Arc<Texture>>,
}

impl SkinQuad {
    /// The pixel columns and rows the quad covers, as `(x_start, x_end, y_start, y_end)`
    /// relative to the control origin (end exclusive).
    pub fn pixel_span(&self) -> (i32, i32, i32, i32) {
        let edge = |v: f32| (v + 0.5).round() as i32;
        (edge(self.x0), edge(self.x1), edge(self.y0), edge(self.y1))
    }
}

/// A resource icon's ground: every colour channel under this ([`Skin::cropped_ground_keyed`]).
const GROUND_BLACK: u8 = 28;

/// Make the opaque near-black texels of a `w`-wide picture that are reachable from its border
/// through such texels transparent.
fn key_black_ground(px: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for x in 0..w {
        stack.extend([(x, 0), (x, h - 1)]);
    }
    for y in 0..h {
        stack.extend([(0, y), (w - 1, y)]);
    }
    while let Some((x, y)) = stack.pop() {
        let at = (y * w + x) * 4;
        let Some([r, g, b, a]) = px.get_mut(at..at + 4) else {
            continue;
        };
        if *a != 255 || (*r).max(*g).max(*b) >= GROUND_BLACK {
            continue;
        }
        *a = 0;
        if x > 0 {
            stack.push((x - 1, y));
        }
        if x + 1 < w {
            stack.push((x + 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if y + 1 < h {
            stack.push((x, y + 1));
        }
    }
}

/// [`key_black_ground`] on a picture of `k` texels per shipped texel (ours,
/// ASSETS-02-1): the ground is found on its `k x k` means, the shipped picture's
/// size, and cut from the HD texels under the keyed ones. Keyed texel by texel, an upscale's
/// own black outlines carry the flood from the edge into the icon.
fn key_black_ground_at(px: &mut [u8], w: usize, h: usize, k: usize) {
    if k <= 1 || !w.is_multiple_of(k) || !h.is_multiple_of(k) {
        return key_black_ground(px, w, h);
    }
    let (sw, sh) = (w / k, h / k);
    let mut sums = vec![[0u32; 4]; sw * sh];
    for (i, texel) in px.as_chunks::<4>().0.iter().enumerate().take(w * h) {
        if let Some(sum) = sums.get_mut((i / w / k) * sw + (i % w) / k) {
            for (s, c) in sum.iter_mut().zip(texel) {
                *s += u32::from(*c);
            }
        }
    }
    let mut small: Vec<u8> = sums
        .iter()
        .flat_map(|sum| sum.map(|s| u8::try_from(s / (k * k) as u32).unwrap_or(255)))
        .collect();
    let before = small.clone();
    key_black_ground(&mut small, sw, sh);
    for (i, texel) in px.as_chunks_mut::<4>().0.iter_mut().enumerate().take(w * h) {
        let at = ((i / w / k) * sw + (i % w) / k) * 4 + 3;
        if small.get(at) == Some(&0) && before.get(at) != Some(&0) {
            texel[3] = 0;
        }
    }
}

/// The alpha channel of one of the shipped mask textures (`ui_btn_qs_action_alpha`,
/// `ui_btn_alpha_actionspell`, `ui_btn_qs_grouprace_alpha`, ...: 64 x 64, a rounded square), the
/// shape the original cuts a button's picture to (UI-01-76).
#[derive(Clone, Debug)]
pub struct AlphaMask {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
    /// The coverage plane for the last size the mask was stretched to, kept between paints
    /// (the per-pixel bilinear lookup was most of a masked button's repaint).
    plane: Arc<std::sync::Mutex<Option<MaskPlane>>>,
}

/// A coverage plane and the size it was made for.
type MaskPlane = (u32, u32, Arc<Vec<u8>>);

impl AlphaMask {
    /// The mask texture named `name` (`ui_btn_qs_action_alpha`: the shipped masks carry the name of
    /// the mesh that uses them; some meshes exist only as `.msh`, so the texture is read directly).
    pub fn load(loader: &mut AssetLoader, name: &str) -> Option<AlphaMask> {
        let tex = loader.texture(name)?;
        let (width, height) = (tex.width(), tex.height());
        let mut alpha = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                alpha.push(tex.texel(x, y)[3]);
            }
        }
        Some(AlphaMask {
            width,
            height,
            alpha,
            plane: Arc::default(),
        })
    }

    /// A mask from the red channel of the `w` x `h` region at `(x, y)` of the texture `name`: the
    /// atlas masks (`ui_item_spellicon_alpha` is a 28 x 28 region of `ui_item4`) keep their shape
    /// in the colour, their alpha being opaque throughout (UI-01-90).
    pub fn load_region(
        loader: &mut AssetLoader,
        name: &str,
        region: (u32, u32, u32, u32),
    ) -> Option<AlphaMask> {
        let tex = loader.texture(name)?;
        let (x0, y0, w, h) = region;
        if x0.checked_add(w)? > tex.width() || y0.checked_add(h)? > tex.height() {
            return None;
        }
        let mut alpha = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h {
            for x in 0..w {
                alpha.push(tex.texel(x0 + x, y0 + y)[0]);
            }
        }
        AlphaMask::from_alpha(w, h, alpha)
    }

    /// The mask with its edges feathered: one 3 x 3 box blur of the plane. The shipped shape
    /// masks are hard 0/255 (the shape is the colour); a picture cut with them shows a hard
    /// edge where it meets the art beneath (the owner's round-47 addition, item 9: the spell
    /// picture on a scroll blends softly into the parchment).
    pub fn feathered(&self) -> AlphaMask {
        let (w, h) = (self.width as usize, self.height as usize);
        if w < 3 || h < 3 {
            return self.clone();
        }
        let at =
            |x: usize, y: usize| -> u32 { self.alpha.get(y * w + x).map_or(0, |a| u32::from(*a)) };
        let mut alpha = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(1), (x + 1).min(w - 1));
                let (y0, y1) = (y.saturating_sub(1), (y + 1).min(h - 1));
                let sum = at(x0, y0)
                    + at(x, y0)
                    + at(x1, y0)
                    + at(x0, y)
                    + at(x, y)
                    + at(x1, y)
                    + at(x0, y1)
                    + at(x, y1)
                    + at(x1, y1);
                alpha.push((sum / 9) as u8);
            }
        }
        AlphaMask {
            width: self.width,
            height: self.height,
            alpha,
            plane: Arc::default(),
        }
    }

    /// A mask from a coverage plane (`width * height` bytes, row 0 on top); `None` when the size
    /// does not match the data or is empty.
    pub fn from_alpha(width: u32, height: u32, alpha: Vec<u8>) -> Option<AlphaMask> {
        let len = (width as usize).checked_mul(height as usize)?;
        if len == 0 || alpha.len() != len {
            return None;
        }
        Some(AlphaMask {
            width,
            height,
            alpha,
            plane: Arc::default(),
        })
    }

    /// The coverage of every pixel of a `w` x `h` rectangle the mask is stretched over.
    fn plane_for(&self, w: u32, h: u32) -> Arc<Vec<u8>> {
        if let Ok(mut kept) = self.plane.lock() {
            if let Some((kw, kh, plane)) = kept.as_ref() {
                if (*kw, *kh) == (w, h) {
                    return Arc::clone(plane);
                }
            }
            let mut plane = Vec::with_capacity(w as usize * h as usize);
            for row in 0..h {
                for col in 0..w {
                    plane.push(self.coverage(col, row, w, h));
                }
            }
            let plane = Arc::new(plane);
            *kept = Some((w, h, Arc::clone(&plane)));
            return plane;
        }
        Arc::new(Vec::new())
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        self.alpha
            .get(y * self.width as usize + x)
            .map_or(0.0, |a| f32::from(*a))
    }

    /// The coverage (0..=255) of pixel `(x, y)` of a `w` x `h` rectangle the mask is stretched
    /// over (bilinear).
    pub fn coverage(&self, x: u32, y: u32, w: u32, h: u32) -> u8 {
        if w == 0 || h == 0 || self.alpha.is_empty() {
            return 0;
        }
        let fx = (x as f32 + 0.5) * self.width as f32 / w as f32 - 0.5;
        let fy = (y as f32 + 0.5) * self.height as f32 / h as f32 - 0.5;
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let top = self.at(x0, y0) * (1.0 - tx) + self.at(x0 + 1, y0) * tx;
        let bottom = self.at(x0, y0 + 1) * (1.0 - tx) + self.at(x0 + 1, y0 + 1) * tx;
        (top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0) as u8
    }

    /// Paint into the rectangle `(x, y, w, h)` of `surface` through the mask: `paint` draws onto
    /// a transparent scratch surface (origin 0, 0) and only the covered part is laid over.
    pub fn paint(
        &self,
        surface: &mut Surface,
        rect: (i32, i32, i32, i32),
        paint: &dyn Fn(&mut Surface),
    ) {
        let (x, y, w, h) = rect;
        let (Ok(uw), Ok(uh)) = (u32::try_from(w), u32::try_from(h)) else {
            return;
        };
        let Ok(mut scratch) = Surface::new(uw.max(1), uh.max(1)) else {
            return;
        };
        // Only the part of the rectangle inside the surface's clip is painted and laid over:
        // the scratch carries that part as its own clip (in its coordinates).
        let (bx0, by0, bx1, by1) = surface.draw_bounds();
        let (lx0, ly0) = ((bx0 - x).max(0), (by0 - y).max(0));
        let (lx1, ly1) = (
            (bx1 - x).min(i32::try_from(uw).unwrap_or(i32::MAX)),
            (by1 - y).min(i32::try_from(uh).unwrap_or(i32::MAX)),
        );
        if lx0 >= lx1 || ly0 >= ly1 {
            return;
        }
        scratch.set_clip(Some(sf_render::hud::Rect::new(
            lx0,
            ly0,
            (lx1 - lx0) as u32,
            (ly1 - ly0) as u32,
        )));
        paint(&mut scratch);
        let plane = self.plane_for(uw, uh);
        // The covered part is laid over a row at a time (perf23): a row's mask and colour are
        // worked out into a buffer and blended by `Surface::blend_premultiplied_span`, whose
        // pixels are the per-texel `Surface::blend_premultiplied`'s (the bounds and clip checks
        // hoisted out of the loop).
        let Ok(dx0) = u32::try_from(x + lx0) else {
            return;
        };
        let row_len = usize::try_from(lx1 - lx0).unwrap_or(0);
        let mut row_texels: Vec<[u8; 4]> = Vec::with_capacity(row_len);
        for row in ly0 as u32..ly1 as u32 {
            row_texels.clear();
            for col in lx0 as u32..lx1 as u32 {
                let texel = match scratch.pixel(col, row) {
                    Some(p) if p[3] != 0 => {
                        let m = u32::from(
                            plane
                                .get(row as usize * uw as usize + col as usize)
                                .copied()
                                .unwrap_or_else(|| self.coverage(col, row, uw, uh)),
                        );
                        if m == 0 {
                            [0, 0, 0, 0]
                        } else {
                            p.map(|c| u8::try_from(u32::from(c) * m / 255).unwrap_or(255))
                        }
                    }
                    _ => [0, 0, 0, 0],
                };
                row_texels.push(texel);
            }
            let Ok(py) = u32::try_from(y + row as i32) else {
                continue;
            };
            surface.blend_premultiplied_span(py, dx0, &row_texels);
        }
    }
}

/// The quads of one mesh.
#[derive(Clone, Debug, Default)]
pub struct Skin {
    name: String,
    quads: Vec<SkinQuad>,
}

impl Skin {
    /// A skin with no art at all (nothing is drawn): the dialog's art in the tests that only
    /// check its layout and its texts.
    pub fn empty() -> Skin {
        Skin {
            name: String::new(),
            quads: Vec::new(),
        }
    }

    /// The pixels the skin's quads cover relative to the control origin, as
    /// `(x_start, x_end, y_start, y_end)` (end exclusive); `None` for a skin with no quads. A
    /// skin may draw outside its widget's rectangle, so a repaint of a changed widget covers this.
    pub fn span(&self) -> Option<(i32, i32, i32, i32)> {
        self.quads
            .iter()
            .map(SkinQuad::pixel_span)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.3.max(b.3)))
    }

    /// Feed what the skin draws into `state`: its name, every quad's corners and texture
    /// coordinates, and the identity of the decoded texture it samples. Two skins that hash alike
    /// paint alike (the widget marks of [`crate::widget::Screen::marks`]).
    pub fn hash_look<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        self.name.hash(state);
        self.quads.len().hash(state);
        for q in &self.quads {
            for v in [q.x0, q.y0, q.x1, q.y1, q.u0, q.v0, q.u1, q.v1] {
                v.to_bits().hash(state);
            }
            q.texture_stem.hash(state);
            q.texture.as_ref().map(Arc::as_ptr).hash(state);
        }
    }

    /// A skin from a mesh in the loader's source (`ui_mainmenu_button_default`), or the one the
    /// loader's [`SkinTheme`](crate::assets::SkinTheme) gives for that name.
    pub fn load(loader: &mut AssetLoader, mesh: &str) -> R<Skin> {
        if let Some(skin) = loader.theme().and_then(|theme| theme.skin(loader, mesh)) {
            return Ok(skin);
        }
        let doc = loader.mesh(mesh)?;
        Ok(Self::from_document(loader, mesh, &doc))
    }

    /// A skin from a parsed mesh; textures are resolved through the loader.
    pub fn from_document(loader: &mut AssetLoader, name: &str, doc: &MsbDocument) -> Skin {
        let mut quads = Vec::new();
        for (index, sub) in doc.submeshes.iter().enumerate() {
            let verts: Vec<_> = sub.vertices.iter().filter(|v| v.is_finite()).collect();
            // Axis-aligned quad: the extreme vertices carry the edges' UVs.
            let by_x = |a: &&&sf_assets::MeshVertex, b: &&&sf_assets::MeshVertex| {
                a.position[0].total_cmp(&b.position[0])
            };
            let by_z = |a: &&&sf_assets::MeshVertex, b: &&&sf_assets::MeshVertex| {
                a.position[2].total_cmp(&b.position[2])
            };
            let left = verts.iter().min_by(by_x);
            let right = verts.iter().max_by(by_x);
            let top = verts.iter().max_by(by_z);
            let bottom = verts.iter().min_by(by_z);
            let (Some(left), Some(right), Some(top), Some(bottom)) = (left, right, top, bottom)
            else {
                continue;
            };
            let stem = doc.material_texture_name(index).unwrap_or_default();
            let texture = if stem.is_empty() {
                None
            } else {
                loader.skin_texture(&stem)
            };
            quads.push(SkinQuad {
                x0: left.position[0],
                y0: -top.position[2],
                x1: right.position[0],
                y1: -bottom.position[2],
                u0: left.uv[0],
                v0: top.uv[1],
                u1: right.uv[0],
                v1: bottom.uv[1],
                texture_stem: stem,
                texture,
            });
        }
        Skin {
            name: name.to_string(),
            quads,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// A skin that shows a whole decoded picture stretched over `width` x `height` pixels (the
    /// free-game panel's map preview). Row 0 of the texture is the top.
    ///
    /// The quad is authored in the mesh convention (`UI-01-03`): `-0.5 .. width - 0.5`, so its
    /// columns are `0 .. width` ([`SkinQuad::pixel_span`]), the same span a shipped `.msb` skin of
    /// that size has. Authored from `0` it sat one pixel right and down, and a stretched draw
    /// (`Skin::draw_into`) lost its left column.
    pub fn from_texture(name: &str, texture: Arc<Texture>, width: u32, height: u32) -> Skin {
        Skin {
            name: name.to_string(),
            quads: vec![SkinQuad {
                x0: -0.5,
                y0: -0.5,
                x1: width as f32 - 0.5,
                y1: height as f32 - 0.5,
                u0: 0.0,
                v0: 1.0,
                u1: 1.0,
                v1: 0.0,
                texture_stem: name.to_string(),
                texture: Some(texture),
            }],
        }
    }

    /// A copy whose quads own a crop of their atlas texture, texels untouched: the shipped alpha
    /// is the cut-out. There is no colour key: the engine draws a picture's own texels
    /// (`0x009075E0` keys no path, UI-01-107), and an edge key also eats a picture's own black
    /// rim ([`Skin::cropped_ground_keyed`] is the resource icons' one exception). The crop keeps
    /// a filtered tap from reading the neighbouring cell of the atlas.
    ///
    /// A crop's quad takes a stem of its own (the atlas's, then the cut rectangle): the grid
    /// cache is named by the stem and size ([`texture_id`]) and by the quad, which a crop
    /// resets to the whole of its own texture, so two crops of one atlas drawn at one place
    /// would otherwise share a grid.
    pub fn cropped(&self) -> Skin {
        let quads = self
            .quads
            .iter()
            .map(|q| {
                let Some(tex) = q.texture.as_deref() else {
                    return q.clone();
                };
                let (tw, th) = (tex.width() as f32, tex.height() as f32);
                let x0 = (q.u0.min(q.u1) * tw).round() as u32;
                let x1 = (q.u0.max(q.u1) * tw).round() as u32;
                let y0 = ((1.0 - q.v0.max(q.v1)) * th).round() as u32;
                let y1 = ((1.0 - q.v0.min(q.v1)) * th).round() as u32;
                let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
                if w == 0 || h == 0 {
                    return q.clone();
                }
                let mut px = Vec::with_capacity(w as usize * h as usize * 4);
                for y in 0..h {
                    for x in 0..w {
                        px.extend_from_slice(&tex.texel(x0 + x, y0 + y));
                    }
                }
                let Some(cropped) = Texture::from_rgba(w, h, px) else {
                    return q.clone();
                };
                SkinQuad {
                    // The crop is the quad's rectangle: v runs from the bottom, so the top edge is 1.
                    u0: 0.0,
                    u1: 1.0,
                    v0: 1.0,
                    v1: 0.0,
                    texture: Some(Arc::new(cropped.upscaled(tex.upscale_factor()).packed())),
                    texture_stem: if q.texture_stem.is_empty() {
                        String::new()
                    } else {
                        format!("{}#crop{x0},{y0},{x1},{y1}", q.texture_stem)
                    },
                    ..q.clone()
                }
            })
            .collect();
        Skin {
            name: self.name.clone(),
            quads,
        }
    }

    /// [`Skin::cropped`] with the picture's black ground cut out: every opaque near-black texel
    /// connected to the crop's edge through such texels becomes transparent, black art inside the
    /// picture stays. **Ours, for the top bar's seven resource icons only** (UI-01-R25-icons25-1,
    /// the owner's decision): `ui_btn11` / `ui_btn10` ship them on opaque black, and the original
    /// draws that box (`start_original.png`). No other picture is keyed (UI-01-107).
    ///
    /// The quads take a name of their own: a kept grid is named by the texture's name and size
    /// ([`texture_id`]), which the plain crop of the same rectangle would share.
    pub fn cropped_ground_keyed(&self) -> Skin {
        let mut out = self.cropped();
        for q in &mut out.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let (w, h) = (tex.width(), tex.height());
            let mut px = tex.rgba().to_vec();
            key_black_ground_at(
                &mut px,
                w as usize,
                h as usize,
                tex.upscale_factor() as usize,
            );
            let Some(keyed) = Texture::from_rgba(w, h, px) else {
                continue;
            };
            q.texture = Some(Arc::new(keyed.upscaled(tex.upscale_factor())));
            q.texture_stem = format!("{}#keyed", q.texture_stem);
        }
        out
    }

    pub fn quads(&self) -> &[SkinQuad] {
        &self.quads
    }

    /// Texture stems the mesh names whose files were not found.
    pub fn missing_textures(&self) -> Vec<&str> {
        self.quads
            .iter()
            .filter(|q| q.texture.is_none())
            .map(|q| q.texture_stem.as_str())
            .collect()
    }

    /// The skin's extent in pixels: the union of its quads' pixel spans, measured from the
    /// control origin (`(0, 0)` for an empty skin).
    pub fn size(&self) -> (u32, u32) {
        let mut w = 0;
        let mut h = 0;
        for q in &self.quads {
            let (_, x1, _, y1) = q.pixel_span();
            w = w.max(x1);
            h = h.max(y1);
        }
        (u32::try_from(w).unwrap_or(0), u32::try_from(h).unwrap_or(0))
    }

    /// Draw every quad with the control origin at `(x, y)`. Returns the number of texels that
    /// were written to the surface.
    pub fn draw(&self, surface: &mut Surface, x: i32, y: i32) -> u64 {
        self.draw_with_opacity(surface, x, y, 255)
    }

    /// [`Skin::draw`] with every texel's alpha scaled by `opacity / 255`.
    pub fn draw_with_opacity(&self, surface: &mut Surface, x: i32, y: i32, opacity: u8) -> u64 {
        self.draw_scaled(surface, x, y, opacity, UiScale::IDENTITY)
    }

    /// Draw with the control origin at canvas position `(x, y)` and every canvas pixel
    /// stretched by `scale` (the widescreen layout: the 1024x768 canvas fills the window,
    /// each axis on its own, `UI-01-02`). A quad's edges are scaled and rounded, so
    /// neighbouring quads still meet without gaps; a magnified quad is sampled bilinearly.
    /// At the identity scale this is the 1:1 draw.
    pub fn draw_scaled(
        &self,
        surface: &mut Surface,
        x: i32,
        y: i32,
        opacity: u8,
        scale: UiScale,
    ) -> u64 {
        self.draw_scaled_tinted(surface, x, y, opacity, scale, [255; 3])
    }

    /// The texels [`Skin::draw_scaled_tinted`] writes with the origin at `(x, y)`, cut to
    /// `bounds`, in the order it writes them. Blending them with [`Surface::blend`] paints the
    /// same pixels. The sampled texels depend on the origin's rounding (the quad's columns are
    /// scaled from the absolute position), so a list is only reusable at the same `(x, y)`.
    pub fn texels_scaled_tinted(
        &self,
        x: i32,
        y: i32,
        opacity: u8,
        scale: UiScale,
        tint: [u8; 3],
        bounds: (i32, i32, i32, i32),
    ) -> Vec<(u32, u32, [u8; 4])> {
        let mut out = Vec::new();
        let smooth = !scale.is_identity();
        for q in &self.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let smooth = smooth || tex.is_upscale();
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            let cx0 = scale.x(x + sx0);
            let cx1 = scale.x(x + sx1);
            let cy0 = scale.y(y + sy0);
            let cy1 = scale.y(y + sy1);
            let cols = (cx1 - cx0).max(0);
            let rows = (cy1 - cy0).max(0);
            if cols == 0 || rows == 0 {
                continue;
            }
            let (row_range, col_range) = clipped_ranges(bounds, (cx0, cy0), (cols, rows));
            for row in row_range {
                let t_v = (row as f32 + 0.5) / rows as f32;
                let v = q.v0 + (q.v1 - q.v0) * t_v;
                let Ok(py) = u32::try_from(cy0 + row) else {
                    continue;
                };
                for col in col_range.clone() {
                    let t_u = (col as f32 + 0.5) / cols as f32;
                    let u = q.u0 + (q.u1 - q.u0) * t_u;
                    let Ok(px) = u32::try_from(cx0 + col) else {
                        continue;
                    };
                    let mut texel = if smooth {
                        // An area tap, not a single bilinear tap: the original's filter
                        // homogenises the art's one-texel alpha dithers (the top bar's slot
                        // fill; round-47 owner finding), a bilinear tap keeps them as a dot
                        // grid (see [`crate::assets::Texture::sample_area`]).
                        tex.sample_area(u, v)
                    } else {
                        tex.sample(u, v)
                    };
                    if opacity != 255 {
                        texel[3] = (u16::from(texel[3]) * u16::from(opacity) / 255) as u8;
                    }
                    if tint != [255; 3] {
                        for (c, t) in texel.iter_mut().zip(tint) {
                            *c = (u16::from(*c) * u16::from(t) / 255) as u8;
                        }
                    }
                    out.push((px, py, texel));
                }
            }
        }
        out
    }

    /// The texels of one quad's `cols` x `rows` pixel box, row-major, with no position: the
    /// colours [`Skin::texels_scaled_tinted`] samples for a box of that size at any origin. The
    /// UV step is the box's, not the origin's, so the same box size gives the same texels
    /// wherever the sprite moves - the minimap's dots are cut once per size and reused
    /// (`Hud::draw_minimap_dynamic`, PERF-01). `smooth` is the scaled draw's area tap.
    pub fn quad_texels(
        &self,
        quad: usize,
        cols: i32,
        rows: i32,
        smooth: bool,
        tint: [u8; 3],
    ) -> Option<Vec<[u8; 4]>> {
        self.quad_texels_filtered(quad, cols, rows, smooth, tint, true)
    }

    /// [`Skin::quad_texels`] for a small sprite (the minimap's dots): a scaled box is one
    /// bilinear tap, not the area tap. The area tap spreads each texel over two, which is right for
    /// the container fills' alpha dithers but eats a dot whose coloured core is two texels wide:
    /// the core shrank to one pixel and its edge pixels, blended over the black outline, read as
    /// a dark seam (minimap40). Premultiplied, so the transparent texels' black does not bleed
    /// into the colour.
    pub fn sprite_texels(
        &self,
        quad: usize,
        cols: i32,
        rows: i32,
        smooth: bool,
        tint: [u8; 3],
    ) -> Option<Vec<[u8; 4]>> {
        self.quad_texels_filtered(quad, cols, rows, smooth, tint, false)
    }

    fn quad_texels_filtered(
        &self,
        quad: usize,
        cols: i32,
        rows: i32,
        smooth: bool,
        tint: [u8; 3],
        area: bool,
    ) -> Option<Vec<[u8; 4]>> {
        let q = self.quads.get(quad)?;
        let tex = q.texture.as_deref()?;
        let smooth = smooth || tex.is_upscale();
        if cols <= 0 || rows <= 0 {
            return None;
        }
        let (cols, rows) = (usize::try_from(cols).ok()?, usize::try_from(rows).ok()?);
        let mut out = Vec::with_capacity(cols.checked_mul(rows)?);
        for row in 0..rows {
            let t_v = (row as f32 + 0.5) / rows as f32;
            let v = q.v0 + (q.v1 - q.v0) * t_v;
            for col in 0..cols {
                let t_u = (col as f32 + 0.5) / cols as f32;
                let u = q.u0 + (q.u1 - q.u0) * t_u;
                let mut texel = if smooth && area {
                    // The same area tap as the scaled draw: a bilinear tap keeps the art's
                    // one-texel alpha dithers as a dot grid (`crate::assets::Texture::sample_area`).
                    tex.sample_area(u, v)
                } else if smooth {
                    tex.sample_linear(u, v)
                } else {
                    tex.sample(u, v)
                };
                if tint != [255; 3] {
                    for (c, t) in texel.iter_mut().zip(tint) {
                        *c = (u16::from(*c) * u16::from(t) / 255) as u8;
                    }
                }
                out.push(texel);
            }
        }
        Some(out)
    }

    /// [`Skin::draw_scaled`] with every texel's colour multiplied by `tint` (the minimap's dots
    /// are drawn in the colour of their side).
    ///
    /// Each row is sampled into a reused buffer and blitted as one span: the row's bilinear
    /// state is prepared once (every column of the row shares it) and the span blend does the
    /// per-pixel arithmetic without the per-pixel bounds and clip checks. The pixels are the
    /// ones the per-texel [`Surface::blend`] path paints.
    pub fn draw_scaled_tinted(
        &self,
        surface: &mut Surface,
        x: i32,
        y: i32,
        opacity: u8,
        scale: UiScale,
        tint: [u8; 3],
    ) -> u64 {
        // The plain draw of fixed art: the sampled texels are kept and shared (same pixels).
        if tint == [255; 3] && !self.quads.is_empty() {
            return self.draw_scaled_cached(surface, x, y, opacity, scale, SkinCache::shared());
        }
        let mut written = 0u64;
        let smooth = !scale.is_identity();
        let bounds = surface.draw_bounds();
        let mut row_texels: Vec<(u32, u32, [u8; 4])> = Vec::new();
        for q in &self.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let smooth = smooth || tex.is_upscale();
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            let cx0 = scale.x(x + sx0);
            let cx1 = scale.x(x + sx1);
            let cy0 = scale.y(y + sy0);
            let cy1 = scale.y(y + sy1);
            let cols = (cx1 - cx0).max(0);
            let rows = (cy1 - cy0).max(0);
            if cols == 0 || rows == 0 {
                continue;
            }
            // Only the rows and columns the surface's clip lets through are sampled.
            let (row_range, col_range) = clipped_ranges(bounds, (cx0, cy0), (cols, rows));
            for row in row_range {
                let t_v = (row as f32 + 0.5) / rows as f32;
                let v = q.v0 + (q.v1 - q.v0) * t_v;
                let Ok(py) = u32::try_from(cy0 + row) else {
                    continue;
                };
                let nearest_y = ((1.0 - v) * tex.height() as f32).floor().max(0.0) as u32;
                row_texels.clear();
                row_texels.reserve(col_range.len());
                for col in col_range.clone() {
                    let t_u = (col as f32 + 0.5) / cols as f32;
                    let u = q.u0 + (q.u1 - q.u0) * t_u;
                    let Ok(px) = u32::try_from(cx0 + col) else {
                        continue;
                    };
                    let mut texel = if smooth {
                        // An area tap, not a single bilinear tap: the original's filter
                        // homogenises the art's one-texel alpha dithers (the top bar's slot
                        // fill; round-47 owner finding), a bilinear tap keeps them as a dot
                        // grid (see [`crate::assets::Texture::sample_area`]).
                        tex.sample_area(u, v)
                    } else {
                        tex.texel((u * tex.width() as f32).floor().max(0.0) as u32, nearest_y)
                    };
                    if opacity != 255 {
                        texel[3] = (u16::from(texel[3]) * u16::from(opacity) / 255) as u8;
                    }
                    if tint != [255; 3] {
                        for (c, t) in texel.iter_mut().zip(tint) {
                            *c = (u16::from(*c) * u16::from(t) / 255) as u8;
                        }
                    }
                    row_texels.push((px, py, texel));
                }
                // The row's columns are contiguous: one span blend.
                written += u64::try_from(surface.blend_texels(&row_texels)).unwrap_or(0);
            }
        }
        written
    }
}

/// The rows and columns (relative to a quad's origin) of a `size = (cols, rows)` quad placed at
/// `origin` that fall inside `bounds` `(x0, y0, x1, y1)`, half-open: a clipped draw skips the
/// rest instead of sampling it for nothing.
pub(crate) fn clipped_ranges(
    bounds: (i32, i32, i32, i32),
    origin: (i32, i32),
    size: (i32, i32),
) -> (std::ops::Range<i32>, std::ops::Range<i32>) {
    let (bx0, by0, bx1, by1) = bounds;
    let rows = (by0 - origin.1).max(0)..(by1 - origin.1).min(size.1);
    let cols = (bx0 - origin.0).max(0)..(bx1 - origin.0).min(size.0);
    (rows, cols)
}

impl Skin {
    /// Draw the whole skin stretched over the surface rectangle `(x, y, w, h)` (the skin's
    /// extent from its origin maps onto the rectangle; bilinear). The item icons use it: an
    /// icon mesh is drawn at its own size in a slot, or smaller as the picture on a scroll.
    pub fn draw_into(&self, surface: &mut Surface, x: i32, y: i32, w: i32, h: i32) -> u64 {
        self.draw_into_tinted(surface, (x, y, w, h), 255, [255; 3])
    }

    /// [`Skin::draw_into`] with every texel's alpha scaled by `opacity / 255` and its colour
    /// multiplied by `tint`; `rect` is `(x, y, w, h)`.
    ///
    /// Rows are sampled into a reused buffer and blitted as one span (see
    /// [`Skin::draw_scaled_tinted`]); the pixels are the per-texel [`Surface::blend`] path's.
    pub fn draw_into_tinted(
        &self,
        surface: &mut Surface,
        rect: (i32, i32, i32, i32),
        opacity: u8,
        tint: [u8; 3],
    ) -> u64 {
        // The plain stretched draw of fixed art: big quads are sampled once and shared.
        if opacity == 255 && tint == [255; 3] {
            return self.draw_into_cached(surface, rect, SkinCache::shared());
        }
        let (x, y, w, h) = rect;
        let (bw, bh) = self.size();
        if bw == 0 || bh == 0 || w <= 0 || h <= 0 {
            return 0;
        }
        let (bw, bh) = (bw as f32, bh as f32);
        let map_x = |v: i32| x + ((v as f32) * w as f32 / bw).round() as i32;
        let map_y = |v: i32| y + ((v as f32) * h as f32 / bh).round() as i32;
        let mut written = 0u64;
        let bounds = surface.draw_bounds();
        let mut row_texels: Vec<(u32, u32, [u8; 4])> = Vec::new();
        for q in &self.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            let (cx0, cx1, cy0, cy1) = (map_x(sx0), map_x(sx1), map_y(sy0), map_y(sy1));
            let (cols, rows) = ((cx1 - cx0).max(0), (cy1 - cy0).max(0));
            let (row_range, col_range) = clipped_ranges(bounds, (cx0, cy0), (cols, rows));
            for row in row_range {
                let v = q.v0 + (q.v1 - q.v0) * ((row as f32 + 0.5) / rows as f32);
                let Ok(py) = u32::try_from(cy0 + row) else {
                    continue;
                };
                row_texels.clear();
                row_texels.reserve(col_range.len());
                for col in col_range.clone() {
                    let u = q.u0 + (q.u1 - q.u0) * ((col as f32 + 0.5) / cols as f32);
                    let Ok(px) = u32::try_from(cx0 + col) else {
                        continue;
                    };
                    // The same area tap as the scaled draws: the original filters its UI
                    // meshes one step beyond a bilinear tap (the block-compressed alpha
                    // dithers of the fills must stay homogeneous).
                    let mut texel = tex.sample_area(u, v);
                    if opacity != 255 {
                        texel[3] = (u16::from(texel[3]) * u16::from(opacity) / 255) as u8;
                    }
                    if tint != [255; 3] {
                        for (c, t) in texel.iter_mut().zip(tint) {
                            *c = (u16::from(*c) * u16::from(t) / 255) as u8;
                        }
                    }
                    row_texels.push((px, py, texel));
                }
                // The row's columns are contiguous: one span blend.
                written += u64::try_from(surface.blend_texels(&row_texels)).unwrap_or(0);
            }
        }
        written
    }
}

/// The stretch from the 1024x768 canvas to a surface: one factor per axis (the widescreen
/// rule of `UI-01-02`: the layout fills the window, it is not letterboxed).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiScale {
    pub sx: f32,
    pub sy: f32,
}

impl UiScale {
    pub const IDENTITY: UiScale = UiScale { sx: 1.0, sy: 1.0 };

    /// The stretch that fills a `width` x `height` surface.
    pub fn filling(width: u32, height: u32) -> UiScale {
        UiScale {
            sx: width as f32 / crate::viewport::CANVAS_WIDTH as f32,
            sy: height as f32 / crate::viewport::CANVAS_HEIGHT as f32,
        }
    }

    pub fn is_identity(&self) -> bool {
        self.sx == 1.0 && self.sy == 1.0
    }

    /// A canvas x as a surface column (rounded, so shared edges stay shared).
    pub fn x(&self, canvas: i32) -> i32 {
        (canvas as f32 * self.sx).round() as i32
    }

    /// A canvas y as a surface row.
    pub fn y(&self, canvas: i32) -> i32 {
        (canvas as f32 * self.sy).round() as i32
    }
}

#[cfg(test)]
pub(crate) mod theme_tests {
    use super::*;
    use crate::assets::{AssetSource, SkinTheme};
    use std::collections::HashMap;
    use std::rc::Rc;

    /// Files held in memory.
    #[derive(Default)]
    pub(crate) struct Files(HashMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    /// A source with one `side` x `side` quad mesh per `(name, bgr)`, each over a 2 x 2 texture of
    /// that colour and its own name.
    pub(crate) fn meshes(side: f32, names: &[(&str, [u8; 3])]) -> Files {
        use sf_assets::{MeshTriangle, MeshVertex, MsbDocument, SubMesh};
        let mut files = Files::default();
        for (name, bgr) in names {
            let vertex = |x: f32, z: f32, u: f32, v: f32| MeshVertex {
                position: [x, 0.0, z],
                normal: [0.0, 0.0, -1.0],
                weights: [0xff; 4],
                uv: [u, v],
                bone_indices: [0; 4],
            };
            let mut material = vec![0u8; sf_assets::MATERIAL_BLOCK_SIZE];
            let at = sf_assets::msb::MATERIAL_TEXTURE_NAME_OFFSET;
            material[at..at + name.len()].copy_from_slice(name.as_bytes());
            let triangle = |indices| MeshTriangle {
                indices,
                control: 0,
            };
            // The shipped meshes' half-pixel offsets, so the quad covers `0..side`.
            let (low, high) = (-0.5, side - 0.5);
            let doc = MsbDocument {
                submeshes: vec![SubMesh {
                    vertices: vec![
                        vertex(low, -low, 0.0, 1.0),
                        vertex(high, -low, 1.0, 1.0),
                        vertex(high, -high, 1.0, 0.0),
                        vertex(low, -high, 0.0, 0.0),
                    ],
                    triangles: vec![triangle([0, 1, 2]), triangle([0, 2, 3])],
                    material_raw: material,
                }],
                bounding_box: ([low, 0.0, -high], [high, 0.0, -low]),
            };
            // A 2 x 2, 24-bit, uncompressed TGA.
            let mut tga = vec![0u8; 18];
            tga[2] = 2;
            tga[12] = 2;
            tga[14] = 2;
            tga[16] = 24;
            for _ in 0..4 {
                tga.extend_from_slice(bgr);
            }
            files.0.insert(format!("mesh/{name}.msb"), doc.write());
            files.0.insert(format!("texture/{name}.tga"), tga);
        }
        files
    }

    /// Gives a flat 8 x 8 picture of its own for the names it holds (every name for `None`).
    pub(crate) struct Flat(pub(crate) Option<Vec<&'static str>>, pub(crate) [u8; 4]);

    impl SkinTheme for Flat {
        fn skin(&self, _loader: &mut AssetLoader, name: &str) -> Option<Skin> {
            if self.0.as_ref().is_some_and(|names| !names.contains(&name)) {
                return None;
            }
            let texture = Texture::from_rgba(2, 2, self.1.repeat(4))?;
            Some(Skin::from_texture(
                &format!("theme:{name}"),
                Arc::new(texture),
                8,
                8,
            ))
        }
    }

    fn picture(skin: &Skin) -> Vec<u8> {
        let mut surface = Surface::new(16, 16).unwrap();
        skin.draw(&mut surface, 2, 2);
        surface.into_frame().rgba8
    }

    /// What a skin is made of, without the identity of its decoded textures.
    fn look(skin: &Skin) -> (String, String, Vec<u8>) {
        let quads: Vec<_> = skin
            .quads()
            .iter()
            .map(|q| {
                (
                    [q.x0, q.y0, q.x1, q.y1, q.u0, q.v0, q.u1, q.v1],
                    &q.texture_stem,
                    q.texture.as_ref().map(|t| t.rgba().to_vec()),
                )
            })
            .collect();
        (skin.name().to_string(), format!("{quads:?}"), picture(skin))
    }

    const NAMES: [(&str, [u8; 3]); 4] = [
        ("ui_one", [0, 0, 255]),
        ("ui_two", [0, 255, 0]),
        ("ui_three", [255, 0, 0]),
        ("ui_four", [9, 9, 9]),
    ];

    /// Without a theme [`Skin::load`] is the mesh of the name, as before; a theme replaces the
    /// names it maps, with or without a mesh behind them, and no other.
    #[test]
    fn a_theme_replaces_only_the_names_it_maps() {
        let mut plain = AssetLoader::new(meshes(8.0, &NAMES));
        assert!(plain.theme().is_none(), "the default is no theme");
        let mapped = vec!["ui_one", "ui_two", "ui_three", "ui_only_in_the_theme"];
        let mut themed = AssetLoader::new(meshes(8.0, &NAMES))
            .with_theme(Rc::new(Flat(Some(mapped.clone()), [1, 2, 3, 255])));
        assert!(themed.theme().is_some());
        for (name, _) in NAMES {
            let before = Skin::load(&mut plain, name).unwrap();
            let doc = plain.mesh(name).unwrap();
            assert_eq!(
                look(&before),
                look(&Skin::from_document(&mut plain, name, &doc))
            );
            let after = Skin::load(&mut themed, name).unwrap();
            if mapped.contains(&name) {
                assert_eq!(after.name(), format!("theme:{name}"));
                assert_eq!(
                    after.quads()[0].texture.as_ref().unwrap().rgba()[..3],
                    [1, 2, 3]
                );
                assert_ne!(picture(&after), picture(&before));
            } else {
                assert_eq!(look(&after), look(&before));
            }
        }
        assert!(Skin::load(&mut themed, "ui_only_in_the_theme").is_ok());
        assert!(Skin::load(&mut plain, "ui_only_in_the_theme").is_err());
        assert!(Skin::load(&mut themed, "ui_nowhere").is_err());
    }

    /// The same over SpellForce 1's own art: three mapped names give the theme's skin, a fourth
    /// stays the shipped one.
    #[test]
    fn a_theme_over_the_shipped_art_replaces_three_names_and_leaves_the_rest() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skip: no corpus");
            return;
        };
        let mapped = vec![
            "ui_bgr_inv_border",
            "ui_bgr_inv_border_leather",
            "ui_btn_inv_quit_default",
        ];
        let kept = "ui_btn_qs_herorace_border";
        let mut plain = AssetLoader::new(crate::DirSource::new(&corpus));
        let mut themed = AssetLoader::new(crate::DirSource::new(&corpus))
            .with_theme(Rc::new(Flat(Some(mapped.clone()), [1, 2, 3, 255])));
        for name in &mapped {
            let shipped = Skin::load(&mut plain, name).unwrap();
            let doc = plain.mesh(name).unwrap();
            assert_eq!(
                look(&shipped),
                look(&Skin::from_document(&mut plain, name, &doc))
            );
            let skin = Skin::load(&mut themed, name).unwrap();
            assert_eq!(skin.name(), format!("theme:{name}"));
            assert_ne!(look(&skin), look(&shipped));
        }
        assert_eq!(
            look(&Skin::load(&mut themed, kept).unwrap()),
            look(&Skin::load(&mut plain, kept).unwrap())
        );
    }
}

#[cfg(test)]
mod hd_key_tests {
    /// An HD icon on its black ground with a one-texel black line running from the ground into
    /// the picture, as an upscale's outlines do: the flood must not follow it.
    #[test]
    fn an_hd_icons_black_outline_does_not_carry_the_ground_into_the_picture() {
        let (side, k) = (16usize, 2usize);
        let mut px: Vec<u8> = (0..side * side)
            .flat_map(|i| {
                let (x, y) = (i % side, i / side);
                let ground = !(4..12).contains(&x) || !(4..12).contains(&y);
                let outline = x == 7 && y < 9;
                if ground || outline {
                    [0, 0, 0, 255]
                } else {
                    [200, 200, 200, 255]
                }
            })
            .collect();
        super::key_black_ground_at(&mut px, side, side, k);
        let alpha = |x: usize, y: usize| px[(y * side + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0, "the ground is cut");
        assert_eq!(alpha(5, 5), 255);
        assert_eq!(alpha(7, 6), 255, "the outline inside the icon stays");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> SkinQuad {
        SkinQuad {
            x0,
            y0,
            x1,
            y1,
            u0: 0.0,
            v0: 1.0,
            u1: 1.0,
            v1: 0.0,
            texture_stem: String::new(),
            texture: None,
        }
    }

    /// minimap40: a dot sheet (shipped or an HD upscale) whose transparent texels are black and
    /// whose coloured core has a soft alpha edge. The sprite cut keeps the tint on every covered
    /// texel (premultiplied, no dark bleed) and the core reaches full coverage, at 1:1 and scaled;
    /// the area tap shrinks the same core.
    #[test]
    fn a_dot_sheet_with_black_transparent_texels_has_no_dark_ring() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for y in 0..8usize {
            for x in 0..8usize {
                let at = (y * 8 + x) * 4;
                let inner = (2..6).contains(&x) && (2..6).contains(&y);
                let ring = (1..7).contains(&x) && (1..7).contains(&y) && !inner;
                if inner {
                    rgba[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
                } else if ring {
                    rgba[at..at + 4].copy_from_slice(&[255, 255, 255, 128]);
                }
            }
        }
        let tex = Texture::from_rgba(8, 8, rgba).unwrap().upscaled(2);
        let mut q = quad(0.0, 0.0, 4.0, 4.0);
        q.texture = Some(Arc::new(tex));
        let skin = Skin {
            name: "hd_dot".into(),
            quads: vec![q],
        };
        let tint = [75, 149, 192];
        for (cols, rows) in [(4, 4), (5, 5), (8, 8), (11, 11)] {
            let texels = skin.sprite_texels(0, cols, rows, true, tint).unwrap();
            let mut full = 0;
            for t in &texels {
                if t[3] > 0 {
                    for (c, want) in t.iter().zip(tint) {
                        assert!(
                            (i32::from(*c) - i32::from(want)).abs() <= 1,
                            "{cols}x{rows}: {t:?} is not the tint (dark bleed)"
                        );
                    }
                }
                full += usize::from(t[3] == 255);
            }
            assert!(
                full >= 1,
                "{cols}x{rows}: the core never reaches full coverage"
            );
        }
    }

    /// The blocked picture's colour is the engine's disabled brightness of the command row and
    /// the monument's buttons (`1 + (-50) / 100`); the rule is a percent, so -40 is 60 %.
    #[test]
    fn a_blocked_picture_is_drawn_at_half_its_colour() {
        assert_eq!(picture_colour(true), [255; 3]);
        assert_eq!(picture_colour(false), [128; 3]);
        assert_eq!(BLOCKED_PICTURE, [128; 3]);
        assert_eq!(blocked_picture(COMMAND_ROW_BRIGHTNESS), [128; 3]);
        assert_eq!(blocked_picture(-40), [153; 3]);
        assert_eq!(blocked_picture(0), [255; 3]);
    }

    #[test]
    fn the_kept_grid_and_the_plain_draw_of_a_real_border_agree_texel_for_texel() {
        // The quick bar's cell border (ui_btn_qs_herorace_border) at 4K: drawn whole, the shared
        // cache blends its kept grid; drawn under a clip that lets less than half through, the
        // same quad is sampled plainly. The two paths must write the same pixels.
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skip: no corpus");
            return;
        };
        let mut loader = crate::AssetLoader::new(crate::DirSource::new(corpus));
        let Ok(skin) = Skin::load(&mut loader, "ui_btn_qs_herorace_border") else {
            eprintln!("skip: no ui_btn_qs_herorace_border");
            return;
        };
        let scale = UiScale::filling(3840, 2160);
        let clip = sf_render::hud::Rect::new(98, 270, 122, 91);
        let mut whole = Surface::new(3840, 2160).unwrap();
        let mut part = Surface::new(3840, 2160).unwrap();
        part.set_clip(Some(clip));
        // The first draw fills the shared cache's grid; the plain one must agree with it.
        skin.draw_scaled(&mut whole, 23, 93, 255, scale);
        skin.draw_scaled(&mut part, 23, 93, 255, scale);
        let mut differing = Vec::new();
        for y in 270..361u32 {
            for x in 98..220u32 {
                let a = whole.pixel(x, y);
                let b = part.pixel(x, y);
                if a != b {
                    differing.push((x, y, a, b));
                }
            }
        }
        assert!(
            differing.is_empty(),
            "{} texels differ; first {:?}",
            differing.len(),
            differing.first()
        );
    }

    #[test]
    fn cached_texels_paint_the_same_pixels_as_the_direct_draw() {
        // A 4x4 texture with varied colours and alphas, drawn at identity and at a fractional
        // scale, tinted and not, with and without a clip: the texel list blended in order is the
        // direct draw, byte for byte.
        let bytes: Vec<u8> = (0..64u32).map(|i| (i * 37 % 256) as u8).collect();
        let tex = Texture::from_rgba(4, 4, bytes).unwrap();
        let mut q = quad(-0.5, -0.5, 3.5, 3.5);
        q.texture = Some(Arc::new(tex));
        let skin = Skin {
            name: "t".into(),
            quads: vec![q],
        };
        for scale in [UiScale::IDENTITY, UiScale::filling(1000, 700)] {
            for (x, y) in [(3, 1), (17, 9), (30, 22), (-2, 5), (60, 60)] {
                for tint in [[255; 3], [200, 120, 40]] {
                    for clip in [None, Some(sf_render::hud::Rect::new(10, 10, 20, 20))] {
                        let mut direct = Surface::new(64, 64).unwrap();
                        let mut cached = Surface::new(64, 64).unwrap();
                        direct.set_clip(clip);
                        cached.set_clip(clip);
                        skin.draw_scaled_tinted(&mut direct, x, y, 200, scale, tint);
                        let bounds = cached.draw_bounds();
                        for (px, py, texel) in
                            skin.texels_scaled_tinted(x, y, 200, scale, tint, bounds)
                        {
                            cached.blend(px, py, texel);
                        }
                        assert_eq!(
                            direct.into_frame().rgba8,
                            cached.into_frame().rgba8,
                            "origin ({x}, {y}), tint {tint:?}, clip {clip:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_kept_quad_tile_paints_the_same_pixels_at_every_origin() {
        // The minimap's dots keep their texels by pixel-box size, not by origin: the tile cut
        // for the box a dot scales to must blend the pixels its direct draw writes, at every
        // origin (a moved dot) and at every scale.
        let bytes: Vec<u8> = (0..8 * 8 * 4u32).map(|i| (i * 53 % 256) as u8).collect();
        let tex = Texture::from_rgba(8, 8, bytes).unwrap();
        let mut q = quad(-0.5, -0.5, 5.5, 3.5);
        q.texture = Some(Arc::new(tex));
        let skin = Skin {
            name: "t".into(),
            quads: vec![q],
        };
        for scale in [
            UiScale::IDENTITY,
            UiScale::filling(1920, 1080),
            UiScale::filling(1000, 700),
        ] {
            let smooth = !scale.is_identity();
            for (x, y) in [(3, 1), (17, 9), (30, 22), (-2, 5), (60, 60)] {
                for tint in [[255; 3], [200, 120, 40]] {
                    let (sx0, sx1, sy0, sy1) = skin.quads()[0].pixel_span();
                    let cx0 = scale.x(x + sx0);
                    let cy0 = scale.y(y + sy0);
                    let cols = scale.x(x + sx1) - cx0;
                    let rows = scale.y(y + sy1) - cy0;
                    assert!(cols > 0 && rows > 0, "{scale:?} at ({x}, {y})");
                    let tile = skin
                        .quad_texels(0, cols, rows, smooth, tint)
                        .expect("the tile is cut");
                    let mut direct = Surface::new(72, 72).unwrap();
                    let mut kept = Surface::new(72, 72).unwrap();
                    skin.draw_scaled_tinted(&mut direct, x, y, 255, scale, tint);
                    kept.blend_tile(
                        cx0,
                        cy0,
                        u32::try_from(cols).unwrap(),
                        u32::try_from(rows).unwrap(),
                        &tile,
                    );
                    assert_eq!(
                        direct.into_frame().rgba8,
                        kept.into_frame().rgba8,
                        "origin ({x}, {y}), scale {scale:?}, tint {tint:?}"
                    );
                }
            }
        }
    }

    /// An 8 x 4 atlas of two 4 x 4 cells, red and blue, as one picture of one mesh quad per cell
    /// names it: the same texture stem, each quad its own UV rectangle.
    fn cell_of_an_atlas(cell: u32) -> Skin {
        let mut px = Vec::new();
        for _ in 0..4 {
            for x in 0..8 {
                px.extend_from_slice(if x < 4 {
                    &[200, 0, 0, 255]
                } else {
                    &[0, 0, 200, 255]
                });
            }
        }
        let texture = Arc::new(Texture::from_rgba(8, 4, px).unwrap());
        let left = cell as f32 * 0.5;
        Skin {
            name: "atlas".into(),
            quads: vec![SkinQuad {
                x0: 0.0,
                y0: 0.0,
                x1: 4.0,
                y1: 4.0,
                u0: left,
                v0: 1.0,
                u1: left + 0.5,
                v1: 0.0,
                texture_stem: "ui_atlas".into(),
                texture: Some(texture),
            }],
        }
    }

    /// Two crops of one atlas, the same size, at the same place, through one cache (a HUD slot
    /// that shows one picture and then another): a crop's quad keeps the atlas's stem and gets
    /// the UV rectangle (0, 0, 1, 1), so a cache key of (stem, size, quad, place) gave the
    /// second picture the first one's grid.
    #[test]
    fn two_crops_of_one_atlas_at_one_place_draw_their_own_texels() {
        let cache = SkinCache::new();
        let (red, blue) = (cell_of_an_atlas(0).cropped(), cell_of_an_atlas(1).cropped());
        let draw = |skin: &Skin| {
            let mut surface = Surface::new(16, 16).unwrap();
            skin.draw_into_cached(&mut surface, (2, 2, 12, 12), &cache);
            surface.into_frame().rgba8
        };
        let first = draw(&red);
        let second = draw(&blue);
        let at = |frame: &[u8]| frame[(8 * 16 + 8) * 4..(8 * 16 + 8) * 4 + 4].to_vec();
        assert_eq!(at(&first), vec![200, 0, 0, 255]);
        assert_eq!(
            at(&second),
            vec![0, 0, 200, 255],
            "the second crop was served the first one's grid"
        );
        // The same crop still shares its grid: another copy of it draws the same pixels.
        assert_eq!(draw(&cell_of_an_atlas(0).cropped()), first);
        // The ground-keyed variant of a crop is a third picture.
        assert_ne!(
            red.quads()[0].texture_stem,
            cell_of_an_atlas(0).cropped_ground_keyed().quads()[0].texture_stem
        );
    }

    /// A HUD's kept small pictures are the plain draw's pixels at every place and under every clip,
    /// also over what is there already; one grid serves every place; another texture of the same
    /// name and size (another mod set's, an HD pack's, a language's) is never drawn from it; and
    /// the cache makes room instead of growing.
    #[test]
    fn a_huds_small_pictures_are_the_plain_draws_pixels() {
        let picture = |seed: u32| {
            let bytes: Vec<u8> = (0..16 * 16 * 4u32)
                .map(|i| (i.wrapping_mul(53).wrapping_add(seed * 91) % 256) as u8)
                .collect();
            // Two quads, one reaching past the other: the order of the blends counts.
            let quads = [(0.0, 0.0, 20.0, 24.0), (10.0, 4.0, 32.0, 32.0)]
                .map(|(x0, y0, x1, y1)| {
                    let mut q = quad(x0, y0, x1, y1);
                    q.texture_stem = "ui_same_name".into();
                    q.texture = Some(Arc::new(Texture::from_rgba(16, 16, bytes.clone()).unwrap()));
                    q
                })
                .to_vec();
            Skin {
                name: "t".into(),
                quads,
            }
        };
        let cache = SkinCache::small_pictures();
        let (first, second) = (picture(1), picture(2));
        let clips = [
            Some(sf_render::hud::Rect::new(33, 30, 5, 60)),
            Some(sf_render::hud::Rect::new(20, 41, 80, 7)),
            None,
        ];
        for skin in [&first, &second, &first] {
            for at in [(30, 28), (61, 3), (-9, 90)] {
                for clip in clips {
                    let mut plain = Surface::new(120, 120).unwrap();
                    let mut kept = Surface::new(120, 120).unwrap();
                    plain.set_clip(clip);
                    kept.set_clip(clip);
                    for _ in 0..2 {
                        let a = skin.draw_into(&mut plain, at.0, at.1, 57, 49);
                        let b = skin.draw_into_small(&mut kept, (at.0, at.1, 57, 49), &cache);
                        assert_eq!(a, b, "texels written at {at:?} under {clip:?}");
                    }
                    assert_eq!(
                        plain.into_frame().rgba8,
                        kept.into_frame().rgba8,
                        "at {at:?} under {clip:?}"
                    );
                }
            }
        }
        // Two quads of two pictures; a quad's rounded size can differ by a pixel, never by place.
        assert_eq!(cache.held().0, 4, "one grid a quad");
        cache.clear();
        assert_eq!(cache.held(), (0, 0));
        let tight = SkinCache {
            max_texels: 2_000,
            ..SkinCache::small_pictures()
        };
        let mut surface = Surface::new(120, 120).unwrap();
        for side in 20..60 {
            first.draw_into_small(&mut surface, (0, 0, side, side), &tight);
        }
        // A picture larger than the whole budget is kept alone.
        assert!(tight.held().1 <= 60 * 60, "{:?}", tight.held());
    }

    #[test]
    fn the_small_static_cache_paints_the_plain_draws_pixels_under_every_clip() {
        // A 26 x 26 canvas icon (1700 window texels at this scale: under the shared cache's 4096,
        // so `draw_scaled` is the plain draw). The first draw is under a clip that leaves a
        // fifth of it - the grid is kept all the same - and every later clip, a moved one, the
        // whole icon, and none, blends from that grid: each equals the plain draw's pixels.
        let bytes: Vec<u8> = (0..8 * 8 * 4u32).map(|i| (i * 53 % 256) as u8).collect();
        let tex = Texture::from_rgba(8, 8, bytes).unwrap();
        let mut q = quad(-0.5, -0.5, 25.5, 25.5);
        q.texture = Some(Arc::new(tex));
        let skin = Skin {
            name: "t".into(),
            quads: vec![q],
        };
        let scale = UiScale::filling(1000, 700);
        let cache = SkinCache {
            min_texels: SMALL_STATIC_MIN_TEXELS,
            keep_partial: true,
            evict: true,
            ..SkinCache::default()
        };
        let clips = [
            Some(sf_render::hud::Rect::new(40, 40, 12, 12)),
            Some(sf_render::hud::Rect::new(30, 35, 25, 30)),
            Some(sf_render::hud::Rect::new(47, 52, 50, 3)),
            None,
            Some(sf_render::hud::Rect::new(0, 0, 200, 200)),
        ];
        for opacity in [255u8, 180] {
            for clip in clips {
                let mut plain = Surface::new(200, 200).unwrap();
                let mut kept = Surface::new(200, 200).unwrap();
                plain.set_clip(clip);
                kept.set_clip(clip);
                // Twice each: the second blend lands on the first's pixels.
                for _ in 0..2 {
                    let a = skin.draw_scaled(&mut plain, 30, 28, opacity, scale);
                    let b = skin.draw_scaled_cached(&mut kept, 30, 28, opacity, scale, &cache);
                    assert_eq!(a, b, "texels written, opacity {opacity}, clip {clip:?}");
                }
                assert_eq!(
                    plain.into_frame().rgba8,
                    kept.into_frame().rgba8,
                    "opacity {opacity}, clip {clip:?}"
                );
            }
        }
        assert_eq!(
            cache.grids.lock().unwrap().len(),
            1,
            "one grid, kept on the first draw"
        );
    }

    #[test]
    fn a_grid_sampled_on_several_cores_is_the_texel_by_texel_one() {
        // A quad big enough to be split into bands, drawn magnified.
        let bytes: Vec<u8> = (0..16 * 16 * 4u32).map(|i| (i * 37 % 256) as u8).collect();
        let tex = Texture::from_rgba(16, 16, bytes).unwrap();
        let mut q = quad(0.0, 0.0, 16.0, 16.0);
        q.texture = Some(Arc::new(tex));
        let tex = q.texture.clone().unwrap();
        let (cols, rows) = (700, 411);
        let grid = sample_grid(&tex, &q, cols, rows, true);
        assert_eq!(grid.len(), (cols * rows) as usize);
        for row in (0..rows).step_by(17) {
            let v = q.v0 + (q.v1 - q.v0) * ((row as f32 + 0.5) / rows as f32);
            for col in (0..cols).step_by(13) {
                let u = q.u0 + (q.u1 - q.u0) * ((col as f32 + 0.5) / cols as f32);
                assert_eq!(
                    grid[(row * cols + col) as usize],
                    tex.sample_area(u, v),
                    "({col}, {row})"
                );
            }
        }
    }

    #[test]
    fn half_pixel_authoring_offsets_give_whole_pixel_spans() {
        // The main-menu button quad as authored: x -0.5..226.499, z 0.499..-35.5.
        let q = quad(-0.5, -0.499, 226.499, 35.5);
        assert_eq!(q.pixel_span(), (0, 227, 0, 36));
        // A 247-px background slice.
        let s = quad(-0.5, 493.5, 246.499, 740.5);
        assert_eq!(s.pixel_span(), (0, 247, 494, 741));
    }

    #[test]
    fn a_skin_draws_with_v_from_the_bottom_and_only_inside_its_span() {
        // 1x2 texture: top red, bottom blue; a 2x2 quad at (3, 1).
        let tex = Texture::from_rgba(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let mut q = quad(-0.5, -0.5, 1.5, 1.5);
        q.texture = Some(Arc::new(tex));
        let skin = Skin {
            name: "t".into(),
            quads: vec![q],
        };
        assert_eq!(skin.size(), (2, 2));
        let mut s = Surface::new(8, 8).unwrap();
        let written = skin.draw(&mut s, 3, 1);
        assert_eq!(written, 4);
        assert_eq!(s.pixel(3, 1), Some([255, 0, 0, 255]));
        assert_eq!(s.pixel(4, 1), Some([255, 0, 0, 255]));
        assert_eq!(s.pixel(3, 2), Some([0, 0, 255, 255]));
        assert_eq!(s.pixel(5, 1), Some([0, 0, 0, 0]));
        assert_eq!(s.pixel(3, 3), Some([0, 0, 0, 0]));
    }

    /// A skin authored the way the shipped `.msb` meshes are (`-0.5 .. side - 0.5`, UI-01-03),
    /// showing a whole `width` x `height` picture: the convention [`Skin::from_texture`] has to
    /// match.
    fn mesh_convention_skin(name: &str, texture: Arc<Texture>, width: u32, height: u32) -> Skin {
        Skin {
            name: name.into(),
            quads: vec![SkinQuad {
                x0: -0.5,
                y0: -0.5,
                x1: width as f32 - 0.5,
                y1: height as f32 - 0.5,
                u0: 0.0,
                v0: 1.0,
                u1: 1.0,
                v1: 0.0,
                texture_stem: name.into(),
                texture: Some(texture),
            }],
        }
    }

    /// A `from_texture` picture must cover the same pixels as a shipped `.msb` skin of the same
    /// size: the columns and rows of the rect it is drawn at, its first and last column/row
    /// included, 1:1 and stretched. Authored from `0` (before the fix) the picture sat one pixel
    /// right and down (so its first column/row fell outside the rect), and a stretched draw
    /// dropped its left column.
    #[test]
    fn a_from_texture_picture_covers_its_rect_like_a_mesh_skin_of_the_same_size() {
        let (w, h) = (5u32, 3u32);
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.extend_from_slice(&[20 + (x * 30) as u8, 40 + (y * 50) as u8, 128, 255]);
            }
        }
        let picture = || Arc::new(Texture::from_rgba(w, h, px.clone()).unwrap());
        let from_texture = Skin::from_texture("pic", picture(), w, h);
        let mesh = mesh_convention_skin("pic", picture(), w, h);
        assert_eq!(from_texture.span(), mesh.span(), "the same pixel span");
        assert_eq!(from_texture.size(), mesh.size(), "the same size");

        // A 32 x 32 surface, black, the picture drawn over it.
        let on_black = |draw: &dyn Fn(&mut Surface)| {
            let mut s = Surface::new(32, 32).unwrap();
            s.fill_rect(sf_render::hud::Rect::new(0, 0, 32, 32), [0, 0, 0, 255]);
            draw(&mut s);
            s
        };
        let at = |s: &Surface, x: i32, y: i32| s.pixel(x as u32, y as u32).unwrap();
        let black = [0u8, 0, 0, 255];

        // 1:1 at a known origin: exactly that origin's columns and rows.
        let (ox, oy) = (2i32, 3i32);
        let mine = on_black(&|s| {
            from_texture.draw(s, ox, oy);
        });
        let theirs = on_black(&|s| {
            mesh.draw(s, ox, oy);
        });
        assert_ne!(at(&mine, ox, oy), black, "the first column and row");
        assert_ne!(
            at(&mine, ox + w as i32 - 1, oy + h as i32 - 1),
            black,
            "the last column and row"
        );
        for (x, y) in [
            (ox - 1, oy),
            (ox, oy - 1),
            (ox + w as i32, oy),
            (ox, oy + h as i32),
        ] {
            assert_eq!(at(&mine, x, y), black, "nothing at ({x}, {y})");
        }
        assert_eq!(
            mine.into_frame().rgba8,
            theirs.into_frame().rgba8,
            "1:1 at ({ox}, {oy})"
        );

        // Stretched over a rect: the rect's own first and last column/row (the left columns are
        // the ones a quad authored from 0 drops), and the same pixels as the mesh skin.
        let rect = (3i32, 4i32, 20i32, 12i32);
        let (rx, ry, rw, rh) = rect;
        let mine = on_black(&|s| {
            from_texture.draw_into(s, rx, ry, rw, rh);
        });
        let theirs = on_black(&|s| {
            mesh.draw_into(s, rx, ry, rw, rh);
        });
        for i in 0..rw {
            assert_ne!(at(&mine, rx + i, ry), black, "the rect's top row");
            assert_ne!(
                at(&mine, rx + i, ry + rh - 1),
                black,
                "the rect's bottom row"
            );
        }
        for i in 0..rh {
            assert_ne!(at(&mine, rx, ry + i), black, "the rect's left column");
            assert_ne!(
                at(&mine, rx + rw - 1, ry + i),
                black,
                "the rect's right column"
            );
        }
        assert_eq!(at(&mine, rx - 1, ry), black, "nothing left of the rect");
        assert_eq!(at(&mine, rx, ry - 1), black, "nothing above the rect");
        assert_eq!(
            mine.into_frame().rgba8,
            theirs.into_frame().rgba8,
            "stretched into {rect:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Sampled skins kept between draws (menuperf-r59)
// ---------------------------------------------------------------------------------------------

/// The texels a skin's quads sample at one scale, origin, opacity and tint, kept so the next
/// draw of the same skin only blends them (the in-game menu's dialog is 1-6 M window pixels at
/// 4K and the filtered magnification, [`Texture::sample_area`], is the whole cost). The blended
/// pixels are the ones [`Skin::draw_scaled_tinted`] writes: the texels are the same, taken once.
pub struct SkinCache {
    grids: std::sync::Mutex<std::collections::HashMap<SkinKey, Arc<SkinGrid>>>,
    /// The texels all grids hold together (kept apart from the map so a draw need not sum it).
    total: std::sync::atomic::AtomicUsize,
    /// The smallest quad (in texels) worth keeping.
    min_texels: i64,
    /// The same for a stretched draw ([`Skin::draw_into_cached`]).
    min_into_texels: i64,
    /// Drop the grids drawn longest ago when the budget is spent (the shared cache): a cache
    /// that only refuses would fill with art nobody draws any more.
    evict: bool,
    /// A counter that orders the uses of the grids (`SkinGrid::used`).
    clock: std::sync::atomic::AtomicU64,
    /// Keep a quad's grid on its first draw even when a clip lets less than half of it through
    /// (the small static icons of [`SkinCache::small_static`]: a repaint of the box a bust
    /// animation changed reaches the rune icon only in part, and sampling it again each time
    /// was most of that repaint at 1080p).
    keep_partial: bool,
    /// The most texels kept before room is made ([`SkinCache::keep`]).
    max_texels: usize,
    /// A HUD's own small pictures ([`SkinCache::small_pictures`]): a grid is named by the texture
    /// it was sampled from, not by the texture's name, and by its size, not by its place.
    own_art: bool,
}

impl Default for SkinCache {
    fn default() -> Self {
        SkinCache {
            grids: std::sync::Mutex::new(std::collections::HashMap::new()),
            total: std::sync::atomic::AtomicUsize::new(0),
            min_texels: CACHE_MIN_TEXELS,
            min_into_texels: 0,
            evict: false,
            clock: std::sync::atomic::AtomicU64::new(0),
            keep_partial: false,
            max_texels: SHARED_MAX_TEXELS,
            own_art: false,
        }
    }
}

/// The stretched quads the shared cache keeps: from this many texels up.
const SHARED_MIN_INTO_TEXELS: i64 = 100_000;
/// The most texels a HUD's small pictures keep: 16 MB. The build menu's 30 plans and the command
/// row are about 1.2 million at 4K (a quarter of it at 1080p), every page and race of the menu
/// together stay under three.
const SMALL_PICTURES_MAX_TEXELS: usize = 4_000_000;

/// The smallest quad [`SkinCache::small_static`] keeps (an 8 x 8 window pixel icon).
const SMALL_STATIC_MIN_TEXELS: i64 = 64;
/// The most texels [`SkinCache::small_static`] keeps: about 4 MB. A caller draws a handful of
/// fixed icons, so it is spent only when a window is dragged across many sizes; then the cache
/// starts over rather than growing.
const SMALL_STATIC_MAX_TEXELS: usize = 1_000_000;

/// What decides a quad's sampled texels.
#[derive(Clone, PartialEq, Eq, Hash)]
struct SkinKey {
    texture: usize,
    quad: [u32; 4],
    at: (i32, i32),
    cols: i32,
    rows: i32,
    opacity: u8,
    tint: [u8; 3],
}

struct SkinGrid {
    /// Per row of the quad: the first column, one past the last column and the offset in `texels`
    /// of the texels that are not fully transparent. A frame's interior and a mesh's empty rows
    /// are not kept (blending skips them anyway): the grid of an ornamented frame is a tenth of
    /// its quad, so the same budget holds many more screens.
    spans: Vec<(u32, u32, usize)>,
    texels: Vec<[u8; 4]>,
    /// The sampled texture, held so its address (part of the key) cannot be reused by another
    /// texture while the grid lives.
    _texture: Option<Arc<Texture>>,
    /// When the grid was last drawn (the cache's clock).
    used: std::sync::atomic::AtomicU64,
}

impl SkinGrid {
    /// Keep the visible span of every row of `full` (`cols` texels a row).
    fn new(cols: i32, full: &[[u8; 4]], texture: Option<Arc<Texture>>) -> SkinGrid {
        let width = usize::try_from(cols).unwrap_or(0).max(1);
        let mut spans = Vec::with_capacity(full.len() / width);
        let mut texels: Vec<[u8; 4]> = Vec::new();
        for line in full.chunks(width) {
            let first = line.iter().position(|t| t[3] != 0);
            let last = line.iter().rposition(|t| t[3] != 0);
            match (first, last) {
                (Some(a), Some(b)) => {
                    spans.push((a as u32, (b + 1) as u32, texels.len()));
                    texels.extend_from_slice(line.get(a..=b).unwrap_or(&[]));
                }
                _ => spans.push((0, 0, texels.len())),
            }
        }
        texels.shrink_to_fit();
        SkinGrid {
            spans,
            texels,
            _texture: texture,
            used: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// The kept texels of `row` inside the columns `cols` and the column the first one is at.
    fn run(&self, row: i32, cols: &std::ops::Range<i32>) -> Option<(i32, &[[u8; 4]])> {
        let (start, end, offset) = *self.spans.get(usize::try_from(row).ok()?)?;
        let (start, end) = (i32::try_from(start).ok()?, i32::try_from(end).ok()?);
        let (a, b) = (cols.start.max(start), cols.end.min(end));
        if a >= b {
            return None;
        }
        let from = offset + usize::try_from(a - start).ok()?;
        let to = offset + usize::try_from(b - start).ok()?;
        Some((a, self.texels.get(from..to)?))
    }
}

/// The shared cache's smallest quad (64 x 64 window pixels) and its budget (about 240 MB).
const SHARED_MIN_TEXELS: i64 = 4_096;
const SHARED_MAX_TEXELS: usize = 60_000_000;
/// A quad this small is drawn without the cache (sampling it costs less than keeping it).
const CACHE_MIN_TEXELS: i64 = 40_000;
/// The most texels the cache keeps (16 bytes of key and four of colour each would be more; the
/// grids are four bytes per texel): about 320 MB.
const CACHE_MAX_TEXELS: usize = 80_000_000;

/// What names a quad's texture in the cache: its asset name and size (so a grid sampled on
/// another thread, from another loader's copy of the same art, is the one this thread finds), the
/// texture's address for a texture that has no name.
fn texture_id(q: &SkinQuad, tex: &Texture) -> usize {
    use std::hash::{Hash, Hasher};
    if q.texture_stem.is_empty() {
        return std::ptr::from_ref(tex) as usize;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&q.texture_stem, tex.width(), tex.height()).hash(&mut h);
    h.finish() as usize
}

/// The smallest grid sampled on several threads: a menu strip of 70-90 thousand texels took 9-11 ms
/// on one (perf-r68), a band's thread costs tens of microseconds.
const GRID_BAND_TEXELS: usize = 16_384;

/// A quad's texels at `cols` x `rows` window pixels, the filtered magnification of each pixel (or
/// the nearest texel when the draw is 1:1). Big quads are sampled on every core, a band of rows
/// each: the result is the single-threaded one, texel for texel.
fn sample_grid(tex: &Texture, q: &SkinQuad, cols: i32, rows: i32, smooth: bool) -> Vec<[u8; 4]> {
    let smooth = smooth || tex.is_upscale();
    let (cols_u, rows_u) = (cols.max(0) as usize, rows.max(0) as usize);
    let mut texels: Vec<[u8; 4]> = vec![[0; 4]; cols_u * rows_u];
    let u_of = |col: usize| q.u0 + (q.u1 - q.u0) * ((col as f32 + 0.5) / cols as f32);
    // The area filter's column half is the same on every row: prepared once (perf-r68; the
    // main menu's first 4K picture sampled it four times a pixel).
    let columns: Vec<crate::assets::AreaAxis> = if smooth {
        (0..cols_u).map(|col| tex.area_column(u_of(col))).collect()
    } else {
        Vec::new()
    };
    let band = |first_row: usize, out: &mut [[u8; 4]]| {
        for (k, line) in out.chunks_mut(cols_u.max(1)).enumerate() {
            let row = (first_row + k) as f32;
            let v = q.v0 + (q.v1 - q.v0) * ((row + 0.5) / rows as f32);
            if smooth {
                let taps = tex.area_row(v);
                for (slot, column) in line.iter_mut().zip(&columns) {
                    *slot = tex.sample_area_taps(column, &taps);
                }
                continue;
            }
            let nearest_y = ((1.0 - v) * tex.height() as f32).floor().max(0.0) as u32;
            for (col, slot) in line.iter_mut().enumerate() {
                let u = u_of(col);
                *slot = tex.texel((u * tex.width() as f32).floor().max(0.0) as u32, nearest_y);
            }
        }
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8);
    if texels.len() < GRID_BAND_TEXELS || workers < 2 || cols_u == 0 {
        band(0, &mut texels);
        return texels;
    }
    let rows_per = rows_u.div_ceil(workers);
    std::thread::scope(|scope| {
        for (i, chunk) in texels.chunks_mut(rows_per * cols_u).enumerate() {
            let band = &band;
            scope.spawn(move || band(i * rows_per, chunk));
        }
    });
    texels
}

/// The area-filtered texels of the visible part (`col_range` x `row_range`, relative to the
/// quad's origin) of a quad drawn at `cols` x `rows`, row by row: each texel is
/// `tex.sample_area(u, v)` at the same `u` and `v` the per-pixel draw computes, from the
/// prepared column and row taps, on the calling thread (it may run beside a scene build, where
/// more threads only take its cores). perf-r68: the in-game dialog's stretched buttons, too small for the shared cache, were sampled tap by tap on
/// every paint at 4K).
fn sample_area_rect(
    tex: &Texture,
    q: &SkinQuad,
    (cols, rows): (i32, i32),
    col_range: &std::ops::Range<i32>,
    row_range: &std::ops::Range<i32>,
) -> Vec<[u8; 4]> {
    let width = col_range.len();
    let mut texels: Vec<[u8; 4]> = vec![[0; 4]; width * row_range.len()];
    if width == 0 {
        return texels;
    }
    let columns: Vec<crate::assets::AreaAxis> = col_range
        .clone()
        .map(|col| tex.area_column(q.u0 + (q.u1 - q.u0) * ((col as f32 + 0.5) / cols as f32)))
        .collect();
    let band = |first_row: i32, out: &mut [[u8; 4]]| {
        for (k, line) in out.chunks_mut(width).enumerate() {
            let row = first_row + k as i32;
            let v = q.v0 + (q.v1 - q.v0) * ((row as f32 + 0.5) / rows as f32);
            let taps = tex.area_row(v);
            for (slot, column) in line.iter_mut().zip(&columns) {
                *slot = tex.sample_area_taps(column, &taps);
            }
        }
    };
    band(row_range.start, &mut texels);
    texels
}

/// How the draws went (hit, built, plain) since [`take_cache_stats`] (the profile lines).
static STATS: [std::sync::atomic::AtomicU64; 4] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

fn note_stat(slot: usize) {
    if let Some(s) = STATS.get(slot) {
        s.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The quads drawn from a kept grid, the quads sampled into a new one, and the quads drawn
/// plainly since the last call.
pub fn take_cache_stats() -> (u64, u64, u64, u64) {
    let take = |i: usize| {
        STATS
            .get(i)
            .map_or(0, |s| s.swap(0, std::sync::atomic::Ordering::Relaxed))
    };
    (take(0), take(1), take(2), take(3))
}

impl SkinCache {
    pub fn new() -> SkinCache {
        SkinCache::default()
    }

    /// Forget everything (the window changed size or the art was replaced).
    pub fn clear(&self) {
        if let Ok(mut g) = self.grids.lock() {
            g.clear();
            self.total.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The cache every plain skin draw shares (perf-hud-r61): quads of 4096 texels and up are
    /// sampled once per place and scale and blended from then on. A full HUD repaint at 4K
    /// spent 80 of its 110 ms in the filtered magnification of art that never changes.
    pub fn shared() -> &'static SkinCache {
        static SHARED: std::sync::OnceLock<SkinCache> = std::sync::OnceLock::new();
        SHARED.get_or_init(|| SkinCache {
            min_texels: SHARED_MIN_TEXELS,
            // Only the big stretched frames: a small icon dragged over the screen would
            // otherwise key a new grid on every frame.
            min_into_texels: SHARED_MIN_INTO_TEXELS,
            evict: true,
            ..SkinCache::default()
        })
    }

    /// The cache for small icons drawn at one fixed place (perf15): the HUD's rune power icon.
    /// A grid is kept on the first draw whatever the clip, from 64 texels up; the shared cache
    /// takes quads of 4096 texels and up that a clip leaves half of. The blended pixels are the
    /// plain draw's ([`Skin::draw_scaled_cached`]). Only callers that draw an icon at a fixed
    /// origin may use it: a sprite that follows the pointer would key a grid per position.
    pub fn small_static() -> &'static SkinCache {
        static SMALL: std::sync::OnceLock<SkinCache> = std::sync::OnceLock::new();
        SMALL.get_or_init(|| SkinCache {
            min_texels: SMALL_STATIC_MIN_TEXELS,
            keep_partial: true,
            evict: true,
            max_texels: SMALL_STATIC_MAX_TEXELS,
            ..SkinCache::default()
        })
    }

    /// A cache for one HUD's small stretched pictures, the ones [`SkinCache::shared`] is too
    /// coarse for ([`Skin::draw_into_small`], PERF-01-R27-perf207-7). It lives and dies with its
    /// HUD. A grid is named by the very texture it was sampled from (and holds it, so the name
    /// cannot be given again): another mod set's, language's or HD pack's picture is another
    /// texture and never drawn from an old grid. The texels of a stretched quad depend on its
    /// size alone, so one ground serves every button that wears it.
    pub fn small_pictures() -> SkinCache {
        SkinCache {
            min_into_texels: 0,
            evict: true,
            max_texels: SMALL_PICTURES_MAX_TEXELS,
            own_art: true,
            ..SkinCache::default()
        }
    }

    fn texels(&self) -> usize {
        self.total.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many pictures are kept and how many texels they hold (tests, the profile line).
    pub fn held(&self) -> (usize, usize) {
        (self.grids.lock().map_or(0, |g| g.len()), self.texels())
    }

    /// Keep `grid` under `key`; the shared cache starts over when the budget is spent.
    fn keep(&self, key: SkinKey, grid: &Arc<SkinGrid>) {
        if let Ok(mut g) = self.grids.lock() {
            if self.evict && self.texels() + grid.texels.len() > self.max_texels {
                // Just enough room for the new grid, the grids drawn longest ago first (the
                // art of the screen being drawn is the youngest: a clear-out to half the budget
                // took it too and every paint sampled it again).
                let mut order: Vec<(u64, SkinKey)> = g
                    .iter()
                    .map(|(k, v)| (v.used.load(std::sync::atomic::Ordering::Relaxed), k.clone()))
                    .collect();
                order.sort_unstable_by_key(|(used, _)| *used);
                for (_, key) in order {
                    if self.texels() + grid.texels.len() <= self.max_texels {
                        break;
                    }
                    if let Some(old) = g.remove(&key) {
                        self.total
                            .fetch_sub(old.texels.len(), std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            grid.used.store(
                self.clock
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                std::sync::atomic::Ordering::Relaxed,
            );
            if let Some(old) = g.insert(key, Arc::clone(grid)) {
                self.total
                    .fetch_sub(old.texels.len(), std::sync::atomic::Ordering::Relaxed);
            }
            self.total
                .fetch_add(grid.texels.len(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl Skin {
    /// [`Skin::draw_scaled_tinted`] with the sampled texels of the big quads kept in `cache`.
    /// A quad whose visible part is under half of it, or that is small, is drawn the plain
    /// way (a button's repaint under a narrow clip must not sample the whole panel).
    pub fn draw_scaled_cached(
        &self,
        surface: &mut Surface,
        x: i32,
        y: i32,
        opacity: u8,
        scale: UiScale,
        cache: &SkinCache,
    ) -> u64 {
        let tint = [255u8; 3];
        let smooth = !scale.is_identity();
        let bounds = surface.draw_bounds();
        let mut written = 0u64;
        let mut row_texels: Vec<(u32, u32, [u8; 4])> = Vec::new();
        let mut veiled: Vec<[u8; 4]> = Vec::new();
        for q in &self.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let smooth = smooth || tex.is_upscale();
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            let cx0 = scale.x(x + sx0);
            let cx1 = scale.x(x + sx1);
            let cy0 = scale.y(y + sy0);
            let cy1 = scale.y(y + sy1);
            let cols = (cx1 - cx0).max(0);
            let rows = (cy1 - cy0).max(0);
            if cols == 0 || rows == 0 {
                continue;
            }
            let (row_range, col_range) = clipped_ranges(bounds, (cx0, cy0), (cols, rows));
            let whole = i64::from(cols) * i64::from(rows);
            let visible = i64::try_from(row_range.len()).unwrap_or(0)
                * i64::try_from(col_range.len()).unwrap_or(0);
            let key = SkinKey {
                texture: texture_id(q, tex),
                quad: [
                    q.u0.to_bits(),
                    q.u1.to_bits(),
                    q.v0.to_bits(),
                    q.v1.to_bits(),
                ],
                at: (cx0, cy0),
                cols,
                rows,
                // The grid holds the quad at full opacity: a veil is applied as it is blended.
                opacity: 255,
                tint,
            };
            let kept = cache.grids.lock().ok().and_then(|g| g.get(&key).cloned());
            if let Some(grid) = &kept {
                grid.used.store(
                    cache
                        .clock
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            let grid = match kept {
                Some(grid) => {
                    note_stat(0);
                    if let Some(s) = STATS.get(3) {
                        s.fetch_add(visible as u64, std::sync::atomic::Ordering::Relaxed);
                    }
                    Some(grid)
                }
                None if whole >= cache.min_texels
                    && (visible * 2 >= whole || (cache.keep_partial && visible > 0))
                    && (cache.evict || cache.texels() + (whole as usize) <= CACHE_MAX_TEXELS) =>
                {
                    // Sample the whole quad once, the way the plain draw samples each row.
                    let texels = sample_grid(tex, q, cols, rows, smooth);
                    let grid = Arc::new(SkinGrid::new(cols, &texels, q.texture.clone()));
                    cache.keep(key, &grid);
                    note_stat(1);
                    Some(grid)
                }
                None => {
                    note_stat(2);
                    None
                }
            };
            match grid {
                Some(grid) => {
                    for row in row_range.clone() {
                        let Ok(py) = u32::try_from(cy0 + row) else {
                            continue;
                        };
                        let Some((first, run)) = grid.run(row, &col_range) else {
                            continue;
                        };
                        let Ok(px0) = u32::try_from(cx0 + first) else {
                            continue;
                        };
                        {
                            if opacity == 255 {
                                written += u64::try_from(surface.blend_straight_span(py, px0, run))
                                    .unwrap_or(0);
                            } else {
                                veiled.clear();
                                veiled.extend(run.iter().map(|t| {
                                    let a = (u16::from(t[3]) * u16::from(opacity) / 255) as u8;
                                    [t[0], t[1], t[2], a]
                                }));
                                written +=
                                    u64::try_from(surface.blend_straight_span(py, px0, &veiled))
                                        .unwrap_or(0);
                            }
                        }
                    }
                }
                None if smooth => {
                    // The plain draw of this quad, its visible texels sampled at once.
                    let sampled = sample_area_rect(tex, q, (cols, rows), &col_range, &row_range);
                    for (row, line) in row_range.zip(sampled.chunks(col_range.len().max(1))) {
                        let Ok(py) = u32::try_from(cy0 + row) else {
                            continue;
                        };
                        row_texels.clear();
                        for (col, texel) in col_range.clone().zip(line) {
                            let Ok(px) = u32::try_from(cx0 + col) else {
                                continue;
                            };
                            let mut texel = *texel;
                            if opacity != 255 {
                                texel[3] = (u16::from(texel[3]) * u16::from(opacity) / 255) as u8;
                            }
                            row_texels.push((px, py, texel));
                        }
                        written += u64::try_from(surface.blend_texels(&row_texels)).unwrap_or(0);
                    }
                }
                None => {
                    // The plain draw of this quad.
                    for row in row_range {
                        let t_v = (row as f32 + 0.5) / rows as f32;
                        let v = q.v0 + (q.v1 - q.v0) * t_v;
                        let Ok(py) = u32::try_from(cy0 + row) else {
                            continue;
                        };
                        let nearest_y = ((1.0 - v) * tex.height() as f32).floor().max(0.0) as u32;
                        row_texels.clear();
                        for col in col_range.clone() {
                            let t_u = (col as f32 + 0.5) / cols as f32;
                            let u = q.u0 + (q.u1 - q.u0) * t_u;
                            let Ok(px) = u32::try_from(cx0 + col) else {
                                continue;
                            };
                            let mut texel = if smooth {
                                tex.sample_area(u, v)
                            } else {
                                tex.texel(
                                    (u * tex.width() as f32).floor().max(0.0) as u32,
                                    nearest_y,
                                )
                            };
                            if opacity != 255 {
                                texel[3] = (u16::from(texel[3]) * u16::from(opacity) / 255) as u8;
                            }
                            row_texels.push((px, py, texel));
                        }
                        written += u64::try_from(surface.blend_texels(&row_texels)).unwrap_or(0);
                    }
                }
            }
        }
        written
    }

    /// [`Skin::draw_into`] with every quad's sampled texels kept in `cache` (menuperf3-r59): a
    /// button's skin is sampled once per size and state, and a repaint only blends it. The
    /// pixels written are the ones of [`Skin::draw_into`].
    pub fn draw_into_cached(
        &self,
        surface: &mut Surface,
        rect: (i32, i32, i32, i32),
        cache: &SkinCache,
    ) -> u64 {
        self.draw_into_kept(surface, rect, cache, None)
    }

    /// [`Skin::draw_into`] of a picture that keeps its size: the quads too small for the shared
    /// cache are kept in `small` ([`SkinCache::small_pictures`]). The pixels written are the ones
    /// of [`Skin::draw_into`]. Not for a picture whose size follows a value (a filling bar): every
    /// width would be a picture of its own.
    pub fn draw_into_small(
        &self,
        surface: &mut Surface,
        rect: (i32, i32, i32, i32),
        small: &SkinCache,
    ) -> u64 {
        self.draw_into_kept(surface, rect, SkinCache::shared(), Some(small))
    }

    fn draw_into_kept(
        &self,
        surface: &mut Surface,
        rect: (i32, i32, i32, i32),
        cache: &SkinCache,
        small: Option<&SkinCache>,
    ) -> u64 {
        let (x, y, w, h) = rect;
        let (bw, bh) = self.size();
        if bw == 0 || bh == 0 || w <= 0 || h <= 0 {
            return 0;
        }
        let (bw, bh) = (bw as f32, bh as f32);
        let map_x = |v: i32| x + ((v as f32) * w as f32 / bw).round() as i32;
        let map_y = |v: i32| y + ((v as f32) * h as f32 / bh).round() as i32;
        let bounds = surface.draw_bounds();
        let mut written = 0u64;
        let mut row_texels: Vec<(u32, u32, [u8; 4])> = Vec::new();
        for q in &self.quads {
            let Some(tex) = q.texture.as_deref() else {
                continue;
            };
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            let (cx0, cx1, cy0, cy1) = (map_x(sx0), map_x(sx1), map_y(sy0), map_y(sy1));
            let (cols, rows) = ((cx1 - cx0).max(0), (cy1 - cy0).max(0));
            if cols == 0 || rows == 0 {
                continue;
            }
            let (row_range, col_range) = clipped_ranges(bounds, (cx0, cy0), (cols, rows));
            if row_range.is_empty() || col_range.is_empty() {
                continue;
            }
            let cache = small
                .filter(|_| i64::from(cols) * i64::from(rows) < cache.min_into_texels)
                .unwrap_or(cache);
            let key = SkinKey {
                texture: if cache.own_art {
                    std::ptr::from_ref(tex) as usize
                } else {
                    texture_id(q, tex)
                },
                quad: [
                    q.u0.to_bits(),
                    q.u1.to_bits(),
                    q.v0.to_bits(),
                    q.v1.to_bits(),
                ],
                at: if cache.own_art { (0, 0) } else { (cx0, cy0) },
                cols,
                rows,
                opacity: 255,
                tint: [255; 3],
            };
            let kept = cache.grids.lock().ok().and_then(|g| g.get(&key).cloned());
            if let Some(grid) = &kept {
                grid.used.store(
                    cache
                        .clock
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            let whole = (cols as usize) * (rows as usize);
            let grid = match kept {
                Some(grid) => Some(grid),
                None if whole as i64 >= cache.min_into_texels
                    && (cache.evict || cache.texels() + whole <= CACHE_MAX_TEXELS) =>
                {
                    let texels = sample_grid(tex, q, cols, rows, true);
                    let grid = Arc::new(SkinGrid::new(cols, &texels, q.texture.clone()));
                    cache.keep(key, &grid);
                    Some(grid)
                }
                None => None,
            };
            let Some(grid) = grid else {
                // Not kept: the plain draw of this quad, its visible texels sampled at once.
                let sampled = sample_area_rect(tex, q, (cols, rows), &col_range, &row_range);
                for (row, line) in row_range.zip(sampled.chunks(col_range.len().max(1))) {
                    let Ok(py) = u32::try_from(cy0 + row) else {
                        continue;
                    };
                    row_texels.clear();
                    for (col, texel) in col_range.clone().zip(line) {
                        let Ok(px) = u32::try_from(cx0 + col) else {
                            continue;
                        };
                        row_texels.push((px, py, *texel));
                    }
                    written += u64::try_from(surface.blend_texels(&row_texels)).unwrap_or(0);
                }
                continue;
            };
            for row in row_range {
                let Ok(py) = u32::try_from(cy0 + row) else {
                    continue;
                };
                let Some((first, run)) = grid.run(row, &col_range) else {
                    continue;
                };
                let Ok(px0) = u32::try_from(cx0 + first) else {
                    continue;
                };
                written += u64::try_from(surface.blend_straight_span(py, px0, run)).unwrap_or(0);
            }
        }
        written
    }
}
