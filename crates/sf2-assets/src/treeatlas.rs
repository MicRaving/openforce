// SPDX-License-Identifier: GPL-3.0-or-later
//! The tree's art sheets: the per-folder `data.txt` atlas cells and the model -> file resolution.
//!
//! A `.spt` holds no geometry (`SF2-ASSETS-SPT`); what a generator needs beside its dimensions is
//! the tree's **pictures**, and the install ships them per folder (`SF2-ASSETS-TREEART`):
//!
//! * `<tree>_compositemap.dds` — a 512x512 DXT5 atlas that bakes the tree's leaves, fronds and
//!   billboard into one sheet (364 of the 430 resolvable models);
//! * `data.txt` — the **export sheet** that says which cell of that atlas belongs to which model.
//!   It is a run of blocks: a model's `.spt` name, then the sections `Leaves`, `Fronds` and
//!   `Billboards`, each a list of rows of **eight floats**: the four corners `(u, v)` of a cell in
//!   the folder's composite map, `u0 v0 u1 v1 u2 v2 u3 v3`. A section may be empty. The exporter
//!   writes the floats both bare (`0.5`) and with an `f` suffix (`1f`), and pads a row with a tab;
//! * the bark and the separate leaf/frond pictures the `.spt` names (`2000`, `4003`, `14002`).
//!
//! [`Atlas::parse`] reads the sheet and keeps every cell; a line it cannot read is
//! [`AtlasError`], never a panic or a silent drop. [`TreeFiles`] resolves one database model path
//! to the files that sit beside it.
//!
//! # The coverage the resolution measures (`SF2-ASSETS-TREEART`)
//!
//! Over the 453 models the databases name (`9014` and `9015`), 430 name a shipped `.spt`; of
//! those 357 resolve a trunk picture, 108 a leaf/frond picture, 364 a composite map, 356 both a
//! trunk **and** foliage art, and 14 nothing at all (ten `primevalbush` models whose only picture
//! names are placeholders, and four `pricklypearcactus` models whose only name that resolves is
//! `blank.tga`). The research lane's table (`sf2treesR` §1) reports 340 / 321 / 11 for the same
//! corpus: it counted only a `2000` name that **contains** `bark` (the mammoth and the six saguaro
//! cacti name real pictures, `Mammut.tga` and `cactus_skin.tga`, without the word) and read the
//! names with a byte regex over the whole file.
//!
//! The exporter's placeholder — a picture whose file name is `blank.tga` or `blankBark.tga` — is
//! not art and is never accepted, wherever it resolves.
//!
//! **Ours, not the engine's:** the order in which a bare or authoring-pathed texture name is looked
//! up: beside the model, as written, with another picture extension in the folder, and last the one
//! shipped file that carries that name (a name two files share stays unresolved rather than picking
//! one at random). The install's own resolver was not located; the order is the one that finds
//! these pictures, and it is stated here so a later lane can replace it with a sourced rule.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::spt::Spt;

/// Four `(u, v)` corners of an atlas cell, in the sheet's order.
pub type Cell = [f32; 8];

/// One model's block of a `data.txt` sheet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AtlasModel {
    /// The model name the sheet spells, e.g. `LiveOakMoss.spt`.
    pub name: String,
    /// The `Leaves` cells: the leaf cards' UV rectangles.
    pub leaves: Vec<Cell>,
    /// The `Fronds` cells.
    pub fronds: Vec<Cell>,
    /// The `Billboards` cells: the far-LOD quad (`35` models carry one).
    pub billboards: Vec<Cell>,
}

impl AtlasModel {
    /// Every cell of the block, leaves first.
    #[must_use]
    pub fn cells(&self) -> usize {
        self.leaves.len() + self.fronds.len() + self.billboards.len()
    }
}

/// A whole `data.txt` sheet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Atlas {
    /// The model blocks, in file order.
    pub models: Vec<AtlasModel>,
}

impl Atlas {
    /// Read a sheet.
    ///
    /// * a line ending `.spt` opens a model block;
    /// * a line that is `Leaves`, `Fronds` or `Billboards` (any case) opens a section;
    /// * a line of eight comma-separated numbers, each optionally suffixed `f`, is one cell;
    /// * blank lines are skipped;
    /// * anything else — a cell with the wrong number of values, a non-number, a row before the
    ///   first model, a section name the exporter does not write — is [`AtlasError`].
    pub fn parse(text: &str) -> Result<Self, AtlasError> {
        let mut atlas = Self::default();
        let mut section: Option<Section> = None;
        for (number, line) in text.lines().enumerate() {
            let at = number + 1;
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = model_name(line) {
                atlas.models.push(AtlasModel {
                    name,
                    ..AtlasModel::default()
                });
                section = None;
                continue;
            }
            if let Some(section_name) = Section::of(line) {
                section = Some(section_name);
                continue;
            }
            let Some(model) = atlas.models.last_mut() else {
                return Err(AtlasError::new(at, "a cell before the first model", line));
            };
            let Some(section) = section else {
                return Err(AtlasError::new(at, "a cell before a section", line));
            };
            let cell =
                cell_of(line).ok_or_else(|| AtlasError::new(at, "not eight numbers", line))?;
            match section {
                Section::Leaves => model.leaves.push(cell),
                Section::Fronds => model.fronds.push(cell),
                Section::Billboards => model.billboards.push(cell),
            }
        }
        Ok(atlas)
    }

    /// The block the sheet writes for a model path or file name, matched case-insensitively and
    /// with or without the `.spt` suffix.
    #[must_use]
    pub fn model(&self, name: &str) -> Option<&AtlasModel> {
        let wanted = without_suffix(name);
        self.models
            .iter()
            .find(|model| without_suffix(&model.name).eq_ignore_ascii_case(wanted))
    }

    /// The cell totals `(leaves, fronds, billboards)` over every block.
    #[must_use]
    pub fn cells(&self) -> (usize, usize, usize) {
        self.models.iter().fold((0, 0, 0), |sum, model| {
            (
                sum.0 + model.leaves.len(),
                sum.1 + model.fronds.len(),
                sum.2 + model.billboards.len(),
            )
        })
    }
}

/// A sheet line the reader refuses, with its line number (1-based) and the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtlasError {
    /// The line, counted from 1.
    pub line: usize,
    /// What the reader expected there.
    pub what: &'static str,
    /// The line's text, trimmed.
    pub text: String,
}

impl AtlasError {
    fn new(line: usize, what: &'static str, text: &str) -> Self {
        Self {
            line,
            what,
            text: text.to_string(),
        }
    }
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "data.txt line {}: {} ({:?})",
            self.line, self.what, self.text
        )
    }
}

impl std::error::Error for AtlasError {}

/// A sheet's section names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Leaves,
    Fronds,
    Billboards,
}

impl Section {
    fn of(line: &str) -> Option<Self> {
        if line.eq_ignore_ascii_case("leaves") {
            Some(Self::Leaves)
        } else if line.eq_ignore_ascii_case("fronds") {
            Some(Self::Fronds)
        } else if line.eq_ignore_ascii_case("billboards") {
            Some(Self::Billboards)
        } else {
            None
        }
    }
}

/// The model name a line opens, when it is a `.spt` name.
fn model_name(line: &str) -> Option<String> {
    line.to_ascii_lowercase()
        .ends_with(".spt")
        .then(|| line.to_string())
}

/// A name without its `.spt` suffix.
fn without_suffix(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".spt") {
        name.get(..name.len().saturating_sub(4)).unwrap_or(name)
    } else {
        name
    }
}

/// One row of eight numbers, each optionally suffixed `f`.
fn cell_of(line: &str) -> Option<Cell> {
    let mut cell = [0.0f32; 8];
    let mut seen = 0usize;
    for part in line.split(',') {
        let part = part.trim();
        let part = part
            .strip_suffix('f')
            .or_else(|| part.strip_suffix('F'))
            .unwrap_or(part)
            .trim();
        let value: f32 = part.parse().ok()?;
        if !value.is_finite() {
            return None;
        }
        *cell.get_mut(seen)? = value;
        seen += 1;
    }
    (seen == 8).then_some(cell)
}

/// An asset set a model is resolved against: every shipped path, lower case with `/` separators.
///
/// The corpus test builds one from the mount's keys; a unit test builds one from a few names.
#[derive(Debug, Clone, Default)]
pub struct Names {
    paths: BTreeSet<String>,
    /// File name -> the shipped path, with how many paths carry that name.
    by_tail: BTreeMap<String, (String, usize)>,
}

impl Names {
    /// Build the set from shipped paths (`\` or `/`, any case).
    #[must_use]
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = Self::default();
        for path in paths {
            set.insert(path);
        }
        set
    }

    /// Add one path.
    pub fn insert(&mut self, path: &str) {
        let path = normalize(path);
        if path.is_empty() {
            return;
        }
        if let Some(tail) = path.rsplit('/').next() {
            match self.by_tail.get_mut(tail) {
                Some((first, count)) => {
                    if path < *first {
                        *first = path.clone();
                    }
                    *count += 1;
                }
                None => {
                    self.by_tail.insert(tail.to_string(), (path.clone(), 1));
                }
            }
        }
        self.paths.insert(path);
    }

    /// Whether the set holds this path (`\` or `/`, any case).
    #[must_use]
    pub fn has(&self, path: &str) -> bool {
        self.paths.contains(&normalize(path))
    }

    /// The files directly inside `folder`, ordered.
    #[must_use]
    pub fn in_folder(&self, folder: &str) -> Vec<&str> {
        let prefix = format!("{}/", normalize(folder));
        self.paths
            .range(prefix.clone()..)
            .take_while(|path| path.starts_with(&prefix))
            .filter(|path| !path.get(prefix.len()..).unwrap_or_default().contains('/'))
            .map(String::as_str)
            .collect()
    }

    /// The shipped path whose file name is `tail` (the first in sort order), for an authoring
    /// path such as `C:\project\...\LiveOakBark.tga`. A name more than one shipped file carries is
    /// **not** resolved: the pick would be a guess.
    #[must_use]
    pub fn by_name(&self, tail: &str) -> Option<&str> {
        self.by_tail
            .get(&normalize(tail))
            .filter(|(_, count)| *count == 1)
            .map(|(path, _)| path.as_str())
    }

    /// How many paths the set holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

/// A path as the mount spells it: lower case, `/` separators, no leading `./`.
fn normalize(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches("./")
        .to_ascii_lowercase()
}

/// Whether a resolved path is the exporter's placeholder rather than a picture (`blank.tga`,
/// `blankBark.tga`; `SF2-ASSETS-TREEART`).
fn is_placeholder(path: &str) -> bool {
    let tail = path.rsplit('/').next().unwrap_or(path);
    tail.eq_ignore_ascii_case("blank.tga") || tail.eq_ignore_ascii_case("blankbark.tga")
}

/// The files one database tree model resolves to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeFiles {
    /// The model path as the database spells it, normalized (`base/gfx/plants/...`).
    pub model: String,
    /// The model's folder.
    pub folder: String,
    /// `{model}.spt` — the parameter file.
    pub spt: Option<String>,
    /// The folder's `*compositemap.dds`.
    pub composite: Option<String>,
    /// The folder's `data.txt` export sheet.
    pub data_txt: Option<String>,
    /// The trunk picture, resolved from the `.spt`'s `2000` name ([`TreeFiles::attach`]).
    pub bark: Option<String>,
    /// A separate leaf/frond picture, resolved from the `.spt`'s `4003`/`14002` names.
    pub leaf: Option<String>,
}

impl TreeFiles {
    /// Resolve a database model path to the files that sit beside it.
    ///
    /// The model path is normalized first (`C:\...` and `\` both work). `spt`, `composite` and
    /// `data_txt` come from the asset set; `bark` and `leaf` need the file itself, so they are
    /// filled by [`TreeFiles::attach`].
    #[must_use]
    pub fn resolve(model: &str, names: &Names) -> Self {
        let model = normalize(model);
        let folder = model
            .rsplit_once('/')
            .map(|(folder, _)| folder.to_string())
            .unwrap_or_default();
        let spt = format!("{model}.spt");
        let data_txt = format!("{folder}/data.txt");
        Self {
            spt: names.has(&spt).then_some(spt),
            composite: names
                .in_folder(&folder)
                .into_iter()
                .find(|path| path.ends_with("compositemap.dds"))
                .map(str::to_string),
            data_txt: names.has(&data_txt).then_some(data_txt),
            folder,
            model,
            bark: None,
            leaf: None,
        }
    }

    /// Fill [`TreeFiles::bark`] and [`TreeFiles::leaf`] from the model's own picture names.
    ///
    /// The bark is the `2000` entry — the trunk/body picture (`SF2-ASSETS-SPT`) — and the leaf the
    /// first `4003` (leaf) or `14002` (frond) entry, each resolved by `beside` and never the
    /// exporter's `blank.tga` placeholder. A name is tried beside the model first (its
    /// file name in the model's folder), then as written, then with `.dds`/`.tga`/`.jpg` in the
    /// folder, and last under the one shipped file that carries that name — the order that finds
    /// the corpus' 357 trunk and 108 leaf/frond pictures (`SF2-ASSETS-TREEART`).
    pub fn attach(&mut self, spt: &Spt, names: &Names) {
        let textures = spt.textures_by_id();
        self.bark = textures
            .bark
            .iter()
            .find_map(|name| self.beside(name, names));
        self.leaf = textures
            .leaves
            .iter()
            .chain(textures.fronds.iter())
            .find_map(|name| self.beside(name, names));
    }

    /// Whether the model has a bark picture.
    #[must_use]
    pub fn has_bark(&self) -> bool {
        self.bark.is_some()
    }

    /// Whether the model has foliage art: a separate leaf/frond picture or a composite map.
    #[must_use]
    pub fn has_foliage(&self) -> bool {
        self.leaf.is_some() || self.composite.is_some()
    }

    /// Whether the model resolves to no picture at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.has_bark() && !self.has_foliage()
    }

    /// The shipped path for a picture name the `.spt` carries, or `None` when the install does not
    /// ship it under any name. The exporter's `blank.tga` placeholder never resolves.
    fn beside(&self, name: &str, names: &Names) -> Option<String> {
        let name = normalize(name);
        if is_placeholder(&name) {
            return None;
        }
        let tail = name.rsplit('/').next().unwrap_or(name.as_str());
        let beside = if self.folder.is_empty() {
            tail.to_string()
        } else {
            format!("{}/{tail}", self.folder)
        };
        if names.has(&beside) {
            return Some(beside);
        }
        if names.has(&name) {
            return Some(name);
        }
        if let Some((stem, _)) = tail.rsplit_once('.') {
            for extension in ["dds", "tga", "jpg"] {
                let candidate = if self.folder.is_empty() {
                    format!("{stem}.{extension}")
                } else {
                    format!("{}/{stem}.{extension}", self.folder)
                };
                if names.has(&candidate) {
                    return Some(candidate);
                }
            }
        }
        names.by_name(tail).map(str::to_string)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// The printed sheet of `base\gfx\plants\broadleaves\agarwood`, verbatim in its shape.
    const SHEET: &str = "Agarwood_05.spt\n\nLeaves\n\n0.5, 0.5, 0, 0.5, 0, 0, 0.5, 0\n\n0.5, 1, 0, 1, 0, 0.5, 0.5, 0.5\n\nFronds\n\n0.669922, 0.5, 0.5, 0.5, 0.5, 0, 0.669922, 0\n\nBillboards\n\n\n\nAgarwood_01.spt\n\nLeaves\n\n0.5, 0.5, 0, 0.5, 0, 0, 0.5, 0\n\nFronds\n\n\n\nBillboards\n\n\n";

    #[test]
    fn a_sheet_parses_into_model_blocks_and_cells() {
        let atlas = Atlas::parse(SHEET).expect("a sheet");
        assert_eq!(atlas.models.len(), 2);
        assert_eq!(atlas.cells(), (3, 1, 0));
        let first = atlas.model("Agarwood_05.spt").expect("the first block");
        assert_eq!(first.leaves.len(), 2);
        assert_eq!(first.leaves[1], [0.5, 1.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.5]);
        assert_eq!(first.fronds.len(), 1);
        assert!(first.billboards.is_empty());
        assert!(atlas.model("AGARWOOD_01").is_some());
        assert!(atlas.model("nope").is_none());
    }

    #[test]
    fn the_f_suffix_and_a_trailing_tab_are_read() {
        let text = "LiveOakMoss.spt\n\nBillboards\n\n1f, 0.982422f, 0.5f, 0.982422f, 0.5f, 0.732422f, 1f, 0.732422f\t\n";
        let atlas = Atlas::parse(text).expect("a sheet");
        let model = atlas.model("liveoakmoss").expect("the block");
        assert_eq!(model.billboards.len(), 1);
        assert_eq!(model.billboards[0][1], 0.982422);
        assert_eq!(model.billboards[0][0], 1.0);
    }

    #[test]
    fn a_garbage_sheet_is_refused_not_panicked() {
        assert_eq!(Atlas::parse("this is not a sheet\n").unwrap_err().line, 1);
        assert_eq!(Atlas::parse("A.spt\nLeaves\nhello\n").unwrap_err().line, 3);
        assert_eq!(
            Atlas::parse("A.spt\nLeaves\n0.5, 0.5, 0\n")
                .unwrap_err()
                .line,
            3
        );
        assert_eq!(
            Atlas::parse("0.5, 0.5, 0, 0, 0, 0, 0, 0\n")
                .unwrap_err()
                .line,
            1
        );
        assert!(Atlas::parse("A.spt\nLeaves\n0.5, 0.5, 0, 0, 0, 0, 0, 0\n").is_ok());
    }

    fn names() -> Names {
        Names::new([
            "base/gfx/plants/broadleaves/agarwood/agarwood_01.spt",
            "base/gfx/plants/broadleaves/agarwood/AgarwoodBark.tga",
            "base/gfx/plants/broadleaves/agarwood/agarwood_compositemap.dds",
            "base/gfx/plants/broadleaves/agarwood/data.txt",
            "base/other/leaf/agarwoodleaves.tga",
        ])
    }

    #[test]
    fn a_model_resolves_to_the_files_beside_it() {
        let names = names();
        let files = TreeFiles::resolve(
            "base\\gfx\\plants\\broadleaves\\agarwood\\Agarwood_01",
            &names,
        );
        assert_eq!(
            files.model,
            "base/gfx/plants/broadleaves/agarwood/agarwood_01"
        );
        assert!(files.spt.is_some());
        assert_eq!(
            files.composite.as_deref(),
            Some("base/gfx/plants/broadleaves/agarwood/agarwood_compositemap.dds")
        );
        assert_eq!(
            files.data_txt.as_deref(),
            Some("base/gfx/plants/broadleaves/agarwood/data.txt")
        );
    }

    /// A `.spt` with the signature, the bark name, a two-entry header, the leaf name and one spline.
    fn tiny_spt() -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, id: u32, text: &str) {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        let mut bytes = Vec::new();
        chunk(&mut bytes, 1000, "__IdvSpt_02_");
        chunk(&mut bytes, 2000, "AgarwoodBark.tga");
        bytes.extend_from_slice(&2001u32.to_le_bytes());
        bytes.extend_from_slice(&93.8f32.to_le_bytes());
        bytes.extend_from_slice(&2005u32.to_le_bytes());
        bytes.extend_from_slice(&914_954u32.to_le_bytes());
        chunk(&mut bytes, 4003, "AgarwoodLeaves.tga");
        chunk(&mut bytes, 4003, "blank.tga");
        chunk(
            &mut bytes,
            6000,
            "BezierSpline 0\t1\t1\n{\n\t0 0 0.5 0.5 0.1\n}\n",
        );
        bytes
    }

    #[test]
    fn a_model_attaches_its_own_pictures() {
        let bytes = tiny_spt();
        let spt = Spt::read(&bytes).expect("a .spt");
        let header = spt.header.as_ref().expect("a header");
        assert_eq!(header.height(), Some(93.8));
        assert_eq!(header.width(), None);
        assert_eq!(spt.seed(), Some(914_954));
        let names = Names::new([
            "base/gfx/plants/broadleaves/agarwood/AgarwoodBark.tga",
            "base/gfx/plants/broadleaves/agarwood/agarwoodleaves.tga",
        ]);
        let mut files =
            TreeFiles::resolve("base/gfx/plants/broadleaves/agarwood/agarwood_01", &names);
        files.attach(&spt, &names);
        assert_eq!(
            files.bark.as_deref(),
            Some("base/gfx/plants/broadleaves/agarwood/agarwoodbark.tga")
        );
        assert_eq!(
            files.leaf.as_deref(),
            Some("base/gfx/plants/broadleaves/agarwood/agarwoodleaves.tga")
        );
        assert!(files.has_bark() && files.has_foliage() && !files.is_empty());
    }

    #[test]
    fn the_blank_placeholder_is_never_art() {
        let mut set = Names::default();
        set.insert("base/gfx/plants/x/blank.tga");
        assert!(set.has("base\\gfx\\plants\\x\\Blank.TGA"));
        assert_eq!(set.in_folder("base/gfx/plants/x").len(), 1);
        assert_eq!(
            set.by_name("blank.tga"),
            Some("base/gfx/plants/x/blank.tga")
        );
        assert!(is_placeholder("base/gfx/plants/x/blank.tga"));
        assert!(is_placeholder("BlankBark.TGA"));
        assert!(!is_placeholder("base/gfx/plants/x/cactus_skin.tga"));
    }
}
