# Editor icon font

`openforce-icons.ttf` is embedded in the editor binary. It is a 66-glyph subset, not the full
Lucide font: 51 Lucide icons from the official **1.77.0** font release and 15 original SpellForce
glyphs drawn in `spellforce/*.svg` on the mockup's 24 px grid.

- Lucide release: <https://github.com/lucide-icons/lucide/releases/download/1.77.0/lucide-font-1.77.0.zip>
- Release SHA-256: `f7bb13abd330802d45938dd3d54cb001bcedeb126528c981b7df395a8ca4ccef`
- Generated subset SHA-256: `b4833b2038e05325f499d5ce04a589dabcf3d5e962edd585e8f53cf4e6aebe26`
- Licence: ISC, with MIT notices for Feather-derived icons; the complete official text is
  `LICENSE-Lucide.txt` and is also recorded in the repository's `NOTICE`.
- Original glyphs: OpenForce, GPL-3.0-or-later.

The own glyphs sit at U+F110..U+F11E: egui's default fonts hold private-use glyphs of their own
(Ubuntu-Light draws U+F000..U+F002), and the icon family is the **last** fallback, so a codepoint
that a default font draws shows that font's glyph instead (`ui::icons` tests this).

`icons.json` is the source-of-truth subset and private-use codepoint map. `ui/icons.rs` exposes one
`Icon` enum; `ui/icon_codes.rs` is generated and must not be edited by hand.

Rebuild (requires Python 3 and `fonttools`):

```
python tools/editor_icons.py --font C:\path\to\lucide-font\lucide.ttf
cargo fmt -p editor
```

Without `--font`, the script downloads the pinned official release, verifies its SHA-256, subsets
it, adds the original paths, and writes both the TTF and `ui/icon_codes.rs` deterministically.
