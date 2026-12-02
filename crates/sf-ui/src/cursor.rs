// SPDX-License-Identifier: GPL-3.0-or-later
//! The mouse cursor: the shipped `cursor/` art at the engine's own hotspots (`UI-01-35`).
//!
//! The engine's cursor manager loads `cursor/ui_cursor_hotspots.des` — fifteen cursors, each a
//! name and the hotspot (the click point inside the picture). The select tool draws
//! `ui_cursor_pointer_default` idle and `ui_cursor_pointer_click` while the button is down
//! (0x00A3C350); a HUD control shows `ui_cursor_pointer_{enabled,disabled}` by its state
//! (0x00912C70); the cast tool `ui_cursor_pointer_castspell[_valid]` (0x00A377D0), the build
//! tool `ui_cursor_buildhouse_{enabled,disabled}` (0x00A370B0), the rally tool
//! `ui_cursor_setrallypoint_*` (0x00A37920) and the camera `ui_cursor_{scroll,rotate}_enabled`
//! (0x00A35970). The rest of the shipped files (target, axe, pickaxe, hammer, castcreo,
//! areaspell, dropon/dropoff, the table's grab pair and `norecastspell`) are named nowhere in
//! the v1.66 code, so the game draws none of them (UI-01-67, the owner's round-37 D5; INPUT-01-24).
//!
//! The window shows a cursor as the operating system's own pointer ([`CursorArt::image`]): the
//! system moves it, so it never trails the hand (the owner's I8). [`CursorArt::draw`] composes the
//! same picture into a frame for the runs whose captures are read back from the swap chain.

use crate::assets::AssetLoader;
use sf_render::hud::Surface;
use sf_render::CursorImage;
use std::sync::Arc;

/// One cursor of the engine's table.
struct Entry {
    name: String,
    hotspot: (i32, i32),
    /// The decoded picture (straight-alpha RGBA rows from the top); `None` when no file decoded.
    image: Option<Arc<CursorImage>>,
}

/// The cursor set: the table's entries and the picture each names.
pub struct CursorArt {
    entries: Vec<Entry>,
}

/// Which cursor the game shows. The names follow the shipped art; the engine's own references
/// decide the tool cursors (see the module docs), the world targets are ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameCursor {
    /// The select tool over ground or a friend.
    Pointer,
    /// The select tool while the primary button is down.
    Click,
    /// Over an enabled HUD control.
    Enabled,
    /// Over a disabled control.
    Disabled,
    /// The cast tool armed, no valid target under the pointer.
    CastSpell,
    /// The cast tool over a castable figure.
    CastSpellValid,
    /// The build tool over a valid / blocked site.
    BuildHouse { valid: bool },
    /// The rally tool (0x00A37920) over a cell that takes a rally point / one that does not.
    SetRallyPoint { valid: bool },
    /// The camera's border scroll.
    Scroll,
    /// The camera's rotate drag.
    Rotate,
}

impl GameCursor {
    /// The art name (`cursor/<name>.tga`).
    pub fn name(self) -> &'static str {
        match self {
            GameCursor::Pointer => "ui_cursor_pointer_default",
            GameCursor::Click => "ui_cursor_pointer_click",
            GameCursor::Enabled => "ui_cursor_pointer_enabled",
            GameCursor::Disabled => "ui_cursor_pointer_disabled",
            GameCursor::CastSpell => "ui_cursor_pointer_castspell",
            GameCursor::CastSpellValid => "ui_cursor_pointer_castspell_valid",
            GameCursor::BuildHouse { valid: true } => "ui_cursor_buildhouse_enabled",
            GameCursor::BuildHouse { valid: false } => "ui_cursor_buildhouse_disabled",
            GameCursor::SetRallyPoint { valid: true } => "ui_cursor_setrallypoint_enabled",
            GameCursor::SetRallyPoint { valid: false } => "ui_cursor_setrallypoint_disabled",
            GameCursor::Scroll => "ui_cursor_scroll_enabled",
            GameCursor::Rotate => "ui_cursor_rotate_enabled",
        }
    }
}

impl CursorArt {
    /// Load the table and the pictures it names (`cursor/<name>.tga`). The table names the grab
    /// cursors `ui_cursor_pointer_grab_*` while the files are `ui_cursor_grab_*`: the probe
    /// tries the name without the `pointer_` part as well. A picture that does not load is
    /// `None` and its cursor never draws.
    pub fn load(loader: &mut AssetLoader) -> CursorArt {
        let bytes = loader
            .read("cursor/ui_cursor_hotspots.des")
            .unwrap_or_default();
        let entries: Vec<Entry> = parse_hotspots(&bytes)
            .into_iter()
            .enumerate()
            .map(|(index, (name, x, y))| {
                let image = load_cursor(loader, &name).and_then(|(w, h, rgba)| {
                    Some(Arc::new(CursorImage {
                        key: index as u64,
                        width: u16::try_from(w).ok()?,
                        height: u16::try_from(h).ok()?,
                        hotspot: (
                            x.min(u16::try_from(w).ok()?.saturating_sub(1)),
                            y.min(u16::try_from(h).ok()?.saturating_sub(1)),
                        ),
                        rgba: Arc::new(rgba),
                    }))
                });
                Entry {
                    name,
                    hotspot: (i32::from(x), i32::from(y)),
                    image,
                }
            })
            .collect();
        CursorArt { entries }
    }

    /// Blit the cursor `kind` names with its hotspot at `(x, y)`; true when a picture drew.
    pub fn draw(&self, surface: &mut Surface, x: i32, y: i32, kind: GameCursor) -> bool {
        let name = kind.name();
        let Some(entry) = self.entries.iter().find(|e| e.name == name) else {
            return false;
        };
        let Some(image) = &entry.image else {
            return false;
        };
        let (w, h, texels) = (
            u32::from(image.width),
            u32::from(image.height),
            image.rgba.as_slice(),
        );
        let (ox, oy) = (x - entry.hotspot.0, y - entry.hotspot.1);
        let mut drawn = false;
        for row in 0..h {
            for col in 0..w {
                let at = ((row * w + col) * 4) as usize;
                let Some(t) = texels
                    .get(at..at + 4)
                    .and_then(|s| <[u8; 4]>::try_from(s).ok())
                else {
                    continue;
                };
                let [r, g, b, a] = t;
                if a == 0 {
                    continue;
                }
                let bx = i64::from(ox) + i64::from(col);
                let by = i64::from(oy) + i64::from(row);
                if bx < 0 || by < 0 {
                    continue;
                }
                let Ok(bx) = u32::try_from(bx) else {
                    continue;
                };
                let Ok(by) = u32::try_from(by) else {
                    continue;
                };
                drawn |= surface.blend(bx, by, [r, g, b, a]);
            }
        }
        drawn
    }

    /// Whether the cursor `kind`'s picture loaded.
    pub fn loaded(&self, kind: GameCursor) -> bool {
        let name = kind.name();
        self.entries
            .iter()
            .find(|e| e.name == name)
            .is_some_and(|e| e.image.is_some())
    }

    /// The picture of `kind` for the window's own pointer, hotspot included.
    pub fn image(&self, kind: GameCursor) -> Option<Arc<CursorImage>> {
        let name = kind.name();
        self.entries.iter().find(|e| e.name == name)?.image.clone()
    }

    /// The rectangle `kind` covers when drawn with its hotspot at `(x, y)`:
    /// `(left, top, width, height)` in surface pixels.
    pub fn rect(&self, x: i32, y: i32, kind: GameCursor) -> Option<(i32, i32, u32, u32)> {
        let name = kind.name();
        let entry = self.entries.iter().find(|e| e.name == name)?;
        let image = entry.image.as_ref()?;
        Some((
            x - entry.hotspot.0,
            y - entry.hotspot.1,
            u32::from(image.width),
            u32::from(image.height),
        ))
    }
}

/// The picture of cursor `name`: `cursor/<name>.tga`, else the name without the `pointer_`
/// part (the table's `ui_cursor_pointer_grab_*` against the shipped `ui_cursor_grab_*` files).
/// An override at a whole multiple of the size under it (the HD packs' cursors are four times
/// the shipped ones, `docs/HRT.md` section 6) is scaled down to that size, so the pointer keeps
/// its size and the table's click point, which is in shipped pixels, stays right (ours).
fn load_cursor(loader: &mut AssetLoader, name: &str) -> Option<(u32, u32, Vec<u8>)> {
    let probe = |stem: &str| -> Option<(u32, u32, Vec<u8>)> {
        let mut copies = loader
            .copies(&format!("cursor/{stem}.tga"))
            .into_iter()
            .filter_map(|bytes| sf_image::decode(&bytes).ok());
        let top = copies.next()?;
        let under = copies.map(|c| (c.width, c.height)).min();
        let picture = (top.width, top.height, top.pixels);
        Some(match under {
            Some(size) => at_shipped_size(picture, size),
            None => picture,
        })
    };
    probe(name).or_else(|| shipped_stem(name).and_then(|stem| probe(&stem)))
}

/// `picture` (straight-alpha RGBA) box-filtered down to `size` when it is exactly a whole
/// multiple (2 or more) of it on both axes, else as it is. The colour is weighted by alpha, so
/// the clear texels' colour does not bleed into the edge.
fn at_shipped_size(picture: (u32, u32, Vec<u8>), size: (u32, u32)) -> (u32, u32, Vec<u8>) {
    let (width, height, rgba) = picture;
    let (w, h) = size;
    let k = width.checked_div(w).unwrap_or(0);
    if k < 2 || w.checked_mul(k) != Some(width) || h.checked_mul(k) != Some(height) {
        return (width, height, rgba);
    }
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let (mut colour, mut alpha) = ([0u64; 3], 0u64);
            for dy in 0..k {
                for dx in 0..k {
                    let at = ((y * k + dy) as usize * width as usize + (x * k + dx) as usize) * 4;
                    if let Some(&[r, g, b, a]) = rgba.get(at..at + 4) {
                        for (sum, c) in colour.iter_mut().zip([r, g, b]) {
                            *sum += u64::from(c) * u64::from(a);
                        }
                        alpha += u64::from(a);
                    }
                }
            }
            let texels = u64::from(k) * u64::from(k);
            out.extend(colour.map(|c| c.checked_div(alpha).unwrap_or(0) as u8));
            out.push((alpha / texels) as u8);
        }
    }
    (w, h, out)
}

/// The shipped file stem of a table name that carries `pointer_` the files lack:
/// `ui_cursor_pointer_grab_enabled` is `ui_cursor_grab_enabled`.
fn shipped_stem(name: &str) -> Option<String> {
    name.strip_prefix("ui_cursor_pointer_")
        .map(|rest| format!("ui_cursor_{rest}"))
}

/// Parse the engine's cursor table: `[CursorN] { Name = "..." X = n Y = n }` blocks. A block
/// without a name is skipped; the order is the file's.
fn parse_hotspots(bytes: &[u8]) -> Vec<(String, u16, u16)> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    let mut x = 0u16;
    let mut y = 0u16;
    for line in text.lines() {
        let line = line.trim();
        let kv = line.split_once('=').map(|(k, v)| (k.trim(), v.trim()));
        match (line.starts_with('['), kv) {
            (true, _) => {
                // A new block: the last one, if named, is complete.
                if let Some(name) = name.take() {
                    out.push((name, x, y));
                }
            }
            (false, Some(("Name", v))) => {
                name = Some(v.trim_matches('"').to_string());
                x = 0;
                y = 0;
            }
            (false, Some(("X", v))) => {
                if let Ok(n) = v.parse() {
                    x = n;
                }
            }
            (false, Some(("Y", v))) => {
                if let Ok(n) = v.parse() {
                    y = n;
                }
            }
            _ => {}
        }
    }
    if let Some(name) = name.take() {
        out.push((name, x, y));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_table_name_maps_to_the_shipped_file_stem() {
        assert_eq!(
            shipped_stem("ui_cursor_pointer_grab_enabled").as_deref(),
            Some("ui_cursor_grab_enabled")
        );
        assert_eq!(shipped_stem("ui_cursor_scroll_enabled"), None);
    }

    /// A cursor override four times the size under it comes down to that size (the HD packs'
    /// cursors, `docs/HRT.md` section 6); any other size is shown as it is.
    #[test]
    fn a_four_fold_cursor_comes_down_to_the_shipped_size() {
        // 4 x 4 over 1 x 1: half the texels opaque red, half clear green.
        let big: Vec<u8> = (0..16)
            .flat_map(|i| {
                if i < 8 {
                    [200, 0, 0, 255]
                } else {
                    [0, 255, 0, 0]
                }
            })
            .collect();
        assert_eq!(
            at_shipped_size((4, 4, big.clone()), (1, 1)),
            (1, 1, vec![200, 0, 0, 127])
        );
        assert_eq!(at_shipped_size((4, 4, big.clone()), (3, 3)).0, 4);
        assert_eq!(at_shipped_size((4, 4, big.clone()), (4, 4)).0, 4);
        assert_eq!(at_shipped_size((4, 4, big), (2, 1)).0, 4);
    }

    #[test]
    fn the_table_parses_names_and_hotspots() {
        let text = b"[Cursors]\r\n{\r\n\tNumOfCursor = 15\r\n\t[Cursor0]\r\n\t{\r\n\t\tName = \
             \"ui_cursor_pointer_default\"\r\n\t\tX = 3\r\n\t\tY = 3\r\n\t}\r\n\r\n\t[Cursor1]\
             \r\n\t{\r\n\t\tName = \"ui_cursor_pointer_grab_disabled\"\r\n\t\tX = 7\r\n\t\tY = \
             3\r\n\t}\r\n}\r\n";
        assert_eq!(
            parse_hotspots(text),
            vec![
                ("ui_cursor_pointer_default".to_string(), 3, 3),
                ("ui_cursor_pointer_grab_disabled".to_string(), 7, 3),
            ]
        );
    }

    #[test]
    fn an_empty_or_nameless_table_yields_nothing() {
        assert!(parse_hotspots(b"").is_empty());
        assert!(parse_hotspots(b"[Cursors]\n{\n\t[Cursor0]\n\t{\n\t\tX = 1\n\t}\n}\n").is_empty());
    }

    #[test]
    fn cursor_names_follow_the_shipped_art() {
        assert_eq!(GameCursor::Pointer.name(), "ui_cursor_pointer_default");
        assert_eq!(GameCursor::Click.name(), "ui_cursor_pointer_click");
        assert_eq!(GameCursor::CastSpell.name(), "ui_cursor_pointer_castspell");
        assert_eq!(
            GameCursor::CastSpellValid.name(),
            "ui_cursor_pointer_castspell_valid"
        );
        assert_eq!(
            GameCursor::BuildHouse { valid: false }.name(),
            "ui_cursor_buildhouse_disabled"
        );
        assert_eq!(GameCursor::Scroll.name(), "ui_cursor_scroll_enabled");
    }

    /// The shipped `cursor/ui_cursor_hotspots.des` (sf6.pak), row for row: the fifteen tool and HUD
    /// pointers. The world-target art ships beside it without a table row.
    const SHIPPED_TABLE: &str = "[Cursors]
{
	NumOfCursor = 15
\n        	[Cursor0]
	{
		Name = \"ui_cursor_pointer_default\"
		X = 3
		Y = 3
	}
\n        	[Cursor1]
	{
		Name = \"ui_cursor_pointer_click\"
		X = 3
		Y = 3
	}
\n        	[Cursor2]
	{
		Name = \"ui_cursor_pointer_castspell\"
		X = 3
		Y = 3
	}
\n        	[Cursor3]
	{
		Name = \"ui_cursor_pointer_castspell_valid\"
		X = 3
		Y = 3
	}
\n        	[Cursor4]
	{
		Name = \"ui_cursor_pointer_grab_disabled\"
		X = 7
		Y = 3
	}
\n        	[Cursor5]
	{
		Name = \"ui_cursor_pointer_grab_enabled\"
		X = 7
		Y = 3
	}
\n        	[Cursor6]
	{
		Name = \"ui_cursor_rotate_enabled\"
		X = 15
		Y = 15
	}
\n        	[Cursor7]
	{
		Name = \"ui_cursor_scroll_enabled\"
		X = 15
		Y = 15
	}
\n        	[Cursor8]
	{
		Name = \"ui_cursor_pointer_disabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor9]
	{
		Name = \"ui_cursor_pointer_enabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor10]
	{
		Name = \"ui_cursor_buildhouse_enabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor11]
	{
		Name = \"ui_cursor_buildhouse_disabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor12]
	{
		Name = \"ui_cursor_setrallypoint_enabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor13]
	{
		Name = \"ui_cursor_setrallypoint_disabled\"
		X = 3
		Y = 3
	}
\n        	[Cursor14]
	{
		Name = \"ui_cursor_pointer_norecastspell\"
		X = 3
		Y = 3
	}
}
";

    /// Every `GameCursor` the game can pick must name a picture `CursorArt::load` builds an entry
    /// for: the table's fifteen, or a world-target cursor added by name. The attack cursor
    /// (`ui_cursor_target_enabled`) is one of the latter — the round-35 finding that it never drew.
    #[test]
    fn every_game_cursor_has_a_picture_entry() {
        let table: Vec<String> = parse_hotspots(SHIPPED_TABLE.as_bytes())
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        let covered = |name: &str| table.iter().any(|n| n == name);
        let kinds = [
            GameCursor::Pointer,
            GameCursor::Click,
            GameCursor::Enabled,
            GameCursor::Disabled,
            GameCursor::CastSpell,
            GameCursor::CastSpellValid,
            GameCursor::BuildHouse { valid: true },
            GameCursor::BuildHouse { valid: false },
            GameCursor::Scroll,
            GameCursor::Rotate,
        ];
        for kind in kinds {
            let name = kind.name();
            assert!(
                covered(name),
                "{kind:?} names {name}, which is in neither the hotspot table nor the world-target list"
            );
        }
    }
}
