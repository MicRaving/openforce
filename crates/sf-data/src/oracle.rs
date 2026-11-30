// SPDX-License-Identifier: GPL-3.0-or-later
//! The official `SFCFF.exe` XML oracle over `GameData.cff` (open item **E-19**).
//!
//! `SFCFF.exe` (v0.32, 2021-Dec-08) is the community-era CFF tool shipped inside the retail
//! installation at `modding/SFCFF/`, beside `SFCFF.cdt` (the id/name table) and `SFCFF.dtd`
//! (the schema). It reads `GameData.cff` with **its own** record layouts and writes one XML file
//! per chunk carrying the **official field names** — the attribute names of the DTD. That makes
//! it an independent oracle for this crate's field map: `docs/FORMATS.md` §2.5 says the DTD names
//! the attributes while the C# map names the bytes, so where the two disagree about a *name* the
//! tool's own name wins, and where they disagree about a *span* the bytes decide.
//!
//! **Dev-time only.** Nothing in the shipped game calls this module; it is exercised by
//! `examples/sfcff_oracle.rs` (the instrument) and `tests/oracle.rs` (the census that pins the
//! comparison). It never writes into the installation: the run copies the tool and the database
//! into a scratch directory and works there, because the tool resolves `.cdt`/`.dtd` from its
//! working directory and writes its XML **next to the archive**.
//!
//! ## How the comparison works
//!
//! The oracle emits *values*, not offsets, and the DTD's attribute order is **not** the byte
//! order (chunk 2024 declares `Flags` before `Description` but stores `Description` first). So
//! the instrument infers each oracle attribute's byte span from the record bytes themselves:
//! for a numeric attribute it keeps every `(offset, width)` whose little-endian decode equals
//! the oracle's value in **every** record; for a text attribute it keeps every offset where the
//! CP1252 bytes match and the span is NUL-closed. Alignment is then set membership: the oracle
//! attribute is aligned to the unique field of ours whose **offset** is one of the offsets that
//! explain the oracle's values (an exact span *and* width match wins first). Only then are the
//! values compared, so a disagreement is reported with both values *and* the offset our map
//! assigns.
//!
//! A span that does not resolve (a field that is constant across the chunk, or one several
//! offsets could explain) is reported `ambiguous` — never guessed.

use crate::database::{Database, Record, Table};
use crate::fields::{self, Kind};
use sf_core::error::{Error, ErrorKind, R};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Bound on records read from one XML file (a malformed file must not allocate without limit).
const MAX_RECORDS: usize = 4_000_000;
/// Bound on attributes read from one element.
const MAX_ATTRS: usize = 64;
/// Bound on the element nesting the parser will follow.
const MAX_DEPTH: usize = 8;

/// Where the tool, the database and the scratch directory live.
#[derive(Clone, Debug)]
pub struct OracleConfig {
    /// The directory holding `SFCFF.exe`, `SFCFF.cdt`, `SFCFF.dtd`.
    pub tool_dir: PathBuf,
    /// The `GameData.cff` to read (copied into `run_dir`, never written in place).
    pub cff: PathBuf,
    /// The scratch directory the tool runs in and writes its XML under.
    pub run_dir: PathBuf,
}

impl OracleConfig {
    /// The conventional layout of a development machine's installation.
    pub fn from_install(install: &Path, run_dir: PathBuf) -> OracleConfig {
        OracleConfig {
            tool_dir: install.join("modding").join("SFCFF"),
            cff: install.join("shard0").join("data").join("GameData.cff"),
            run_dir,
        }
    }

    /// The tool and the database are both present.
    pub fn is_available(&self) -> bool {
        self.tool_dir.join("SFCFF.exe").is_file()
            && self.tool_dir.join("SFCFF.cdt").is_file()
            && self.tool_dir.join("SFCFF.dtd").is_file()
            && self.cff.is_file()
    }
}

/// The scratch directory used when the caller names none (a temp directory, never the repo).
pub fn default_run_dir() -> PathBuf {
    std::env::temp_dir().join("openforce-sfcff-oracle")
}

/// The oracle's output for one run: where the XML landed and which files it wrote.
#[derive(Clone, Debug)]
pub struct OracleOutput {
    pub xml_dir: PathBuf,
    pub files: Vec<PathBuf>,
}

/// Prepare the scratch directory and run `SFCFF.exe u <cff> a`, extracting every chunk.
///
/// The database is copied (101 MB) rather than linked because the scratch directory and the
/// installation may sit on different volumes; a re-run reuses an existing extraction.
pub fn extract(cfg: &OracleConfig) -> R<OracleOutput> {
    let cff_name = cfg
        .cff
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::new(ErrorKind::Io).context("the database path has no file name"))?
        .to_string();
    std::fs::create_dir_all(&cfg.run_dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("create run dir {}", cfg.run_dir.display()))
            .context(e.to_string())
    })?;

    let local_cff = cfg.run_dir.join(&cff_name);
    if !local_cff.is_file() {
        copy(&cfg.cff, &local_cff)?;
    }
    for name in ["SFCFF.exe", "SFCFF.cdt", "SFCFF.dtd"] {
        let dst = cfg.run_dir.join(name);
        if !dst.is_file() {
            copy(&cfg.tool_dir.join(name), &dst)?;
        }
    }

    let xml_dir = cfg.run_dir.join(format!("{cff_name}.data"));
    let mut files: Vec<PathBuf> = if xml_dir.is_dir() {
        list_xml(&xml_dir)?
    } else {
        Vec::new()
    };
    if files.is_empty() {
        let exe = cfg.run_dir.join("SFCFF.exe");
        let output = Command::new(&exe)
            .arg("u")
            .arg(&cff_name)
            .arg("a")
            .current_dir(&cfg.run_dir)
            .output()
            .map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("run {}", exe.display()))
                    .context(e.to_string())
            })?;
        if !output.status.success() {
            return Err(Error::new(ErrorKind::Io)
                .context("SFCFF.exe returned a failure status")
                .context(String::from_utf8_lossy(&output.stderr).into_owned()));
        }
        files = list_xml(&xml_dir)?;
    }
    Ok(OracleOutput { xml_dir, files })
}

fn copy(from: &Path, to: &Path) -> R<()> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("copy {} -> {}", from.display(), to.display()))
            .context(e.to_string())
    })
}

fn list_xml(dir: &Path) -> R<Vec<PathBuf>> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read dir {}", dir.display()))
            .context(e.to_string())
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("xml") {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// The attributes of one element, in document order.
pub type Attrs = Vec<(String, String)>;

/// One element of the tool's XML, with its children.
#[derive(Clone, Debug, serde::Serialize)]
pub struct OracleNode {
    pub tag: String,
    pub attrs: Attrs,
    pub children: Vec<OracleNode>,
}

impl OracleNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// One chunk file the tool wrote: its header plus one node per record.
#[derive(Clone, Debug, serde::Serialize)]
pub struct OracleChunk {
    pub id: u16,
    pub subtype: u16,
    pub flags: u16,
    pub version: u16,
    pub container: String,
    pub records: Vec<OracleNode>,
}

impl OracleChunk {
    /// The distinct attribute names across the chunk's records, first-seen order.
    pub fn attribute_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for record in &self.records {
            for (name, _) in &record.attrs {
                if !out.iter().any(|n| n == name) {
                    out.push(name.clone());
                }
            }
        }
        out
    }
}

/// Parse one XML file the tool wrote. The format is machine-generated and regular: tabs carry
/// the depth, one element per record, no attribute value spans a line.
pub fn parse_file(path: &Path) -> R<OracleChunk> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read {}", path.display()))
            .context(e.to_string())
    })?;
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let header = lines
        .iter()
        .find(|l| l.starts_with("<XMLChunk"))
        .ok_or_else(|| Error::new(ErrorKind::Parse).context("no <XMLChunk> header"))?;
    let tag = parse_tag(header)
        .ok_or_else(|| Error::new(ErrorKind::Parse).context("malformed <XMLChunk> header"))?;
    let id = number(&tag.attrs, "Type").unwrap_or(0);
    let subtype = number(&tag.attrs, "SubType").unwrap_or(0);
    let flags = number(&tag.attrs, "Flags").unwrap_or(0);
    let version = number(&tag.attrs, "Version").unwrap_or(0);

    let mut stack: Vec<(usize, OracleNode)> = Vec::new();
    let mut roots: Vec<OracleNode> = Vec::new();
    for line in &lines {
        let trimmed = line.trim_start_matches('\t');
        if trimmed.starts_with("<?") || trimmed.starts_with("<!") || !trimmed.starts_with('<') {
            continue;
        }
        let depth = line.len() - trimmed.len();
        let Some(tag) = parse_tag(line) else { continue };
        close_to(&mut stack, &mut roots, depth);
        if tag.closing {
            continue;
        }
        if depth > MAX_DEPTH {
            continue;
        }
        let node = OracleNode {
            tag: tag.name.clone(),
            attrs: tag.attrs.iter().take(MAX_ATTRS).cloned().collect(),
            children: Vec::new(),
        };
        if tag.self_closing {
            attach(&mut stack, &mut roots, node);
        } else {
            stack.push((depth, node));
        }
    }
    close_to(&mut stack, &mut roots, 0);

    let container_node = roots.first().and_then(|r| r.children.first());
    let container = container_node.map(|n| n.tag.clone()).unwrap_or_default();
    let mut records = container_node
        .map(|n| n.children.clone())
        .unwrap_or_default();
    records.truncate(MAX_RECORDS);
    Ok(OracleChunk {
        id,
        subtype,
        flags,
        version,
        container,
        records,
    })
}

fn close_to(stack: &mut Vec<(usize, OracleNode)>, roots: &mut Vec<OracleNode>, depth: usize) {
    while let Some((d, _)) = stack.last() {
        if *d < depth {
            break;
        }
        if let Some((_, node)) = stack.pop() {
            attach(stack, roots, node);
        }
    }
}

fn attach(stack: &mut [(usize, OracleNode)], roots: &mut Vec<OracleNode>, node: OracleNode) {
    match stack.last_mut() {
        Some((_, parent)) => parent.children.push(node),
        None => roots.push(node),
    }
}

struct Tag {
    name: String,
    attrs: Attrs,
    closing: bool,
    self_closing: bool,
}

fn parse_tag(text: &str) -> Option<Tag> {
    let s = text.trim_start_matches('\t').trim();
    let s = s.strip_prefix('<')?;
    let closing = s.starts_with('/');
    let s = s.strip_prefix('/').unwrap_or(s);
    let self_closing = s.ends_with("/>");
    let name_end = s
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(s.len());
    let name = s.get(..name_end)?.to_string();
    if name.is_empty() {
        return None;
    }
    let mut attrs = Attrs::new();
    let mut rest = s.get(name_end..)?;
    while let Some(eq) = rest.find("=\"") {
        let key = rest.get(..eq)?.trim();
        let after = rest.get(eq + 2..)?;
        let end = after.find('"')?;
        let value = unescape(after.get(..end)?);
        if !key.is_empty() {
            attrs.push((key.to_string(), value));
        }
        rest = after.get(end + 1..)?;
    }
    Some(Tag {
        name,
        attrs,
        closing,
        self_closing,
    })
}

fn number(attrs: &[(String, String)], key: &str) -> Option<u16> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.parse().ok())
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(rest.get(..i).unwrap_or(""));
        let tail = rest.get(i..).unwrap_or("");
        let replaced = tail.find(';').filter(|j| *j <= 10).and_then(|j| {
            let ent = tail.get(1..j)?;
            let c = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "amp" => Some('&'),
                _ => ent.strip_prefix('#').and_then(|n| {
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse::<u32>().ok(),
                    };
                    code.and_then(char::from_u32)
                }),
            };
            c.map(|c| (c, j))
        });
        match replaced {
            Some((c, j)) => {
                out.push(c);
                rest = tail.get(j + 1..).unwrap_or("");
            }
            None => {
                out.push('&');
                rest = tail.get(1..).unwrap_or("");
            }
        }
    }
    out.push_str(rest);
    out
}

/// How an oracle attribute relates to our reader's field map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum FieldStatus {
    /// Same span, same values, same name.
    Agreement,
    /// Same span, same values, a different name — the oracle's name is the official one.
    Renamed,
    /// Same values and a unique owning field, but the span could not be pinned from values.
    ValueAligned,
    /// Aligned to one of our fields, and the values differ.
    Mismatch,
    /// The oracle's span overlaps one of our fields but does not coincide with it.
    SpanDiffers,
    /// The oracle names an attribute no field of ours covers.
    OracleOnly,
    /// The span could not be inferred and no field's values match.
    Ambiguous,
}

/// One oracle attribute, resolved against our field map.
#[derive(Clone, Debug, serde::Serialize)]
pub struct FieldOutcome {
    pub oracle_name: String,
    pub our_name: Option<String>,
    pub our_offset: Option<usize>,
    pub our_size: Option<usize>,
    pub oracle_offset: Option<usize>,
    pub oracle_size: Option<usize>,
    pub status: FieldStatus,
    pub compared: usize,
    pub agreed: usize,
    /// Rows not compared because the tool re-encoded the value from the row's ANSI code page.
    pub skipped: usize,
    /// How many byte spans were consistent with every oracle value (1 = settled).
    pub candidate_spans: usize,
    pub example: Option<String>,
}

impl FieldOutcome {
    fn new(status: FieldStatus) -> FieldOutcome {
        FieldOutcome {
            oracle_name: String::new(),
            our_name: None,
            our_offset: None,
            our_size: None,
            oracle_offset: None,
            oracle_size: None,
            status,
            compared: 0,
            agreed: 0,
            skipped: 0,
            candidate_spans: 0,
            example: None,
        }
    }

    /// The span our map assigns, as `name@offset/size`.
    pub fn our_span(&self) -> String {
        match (self.our_name.as_deref(), self.our_offset, self.our_size) {
            (Some(n), Some(o), Some(s)) => format!("{n}@{o}/{s}"),
            _ => "none".to_string(),
        }
    }
}

/// A structured element the oracle emits that our flat field map does not model.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChildInfo {
    pub path: String,
    pub attrs: Vec<String>,
    pub max_per_record: usize,
}

/// The comparison of one chunk.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChunkComparison {
    pub id: u16,
    pub name: String,
    pub oracle_container: String,
    pub oracle_records: usize,
    pub our_records: usize,
    pub fields: Vec<FieldOutcome>,
    /// Our fields no oracle attribute aligned to.
    pub our_only: Vec<String>,
    pub children: Vec<ChildInfo>,
    pub notes: Vec<String>,
}

impl ChunkComparison {
    /// The record split itself disagrees, so a per-record value comparison is meaningless.
    pub fn record_count_differs(&self) -> bool {
        self.oracle_records != self.our_records
    }

    fn count(&self, want: &[FieldStatus]) -> usize {
        self.fields
            .iter()
            .filter(|f| want.contains(&f.status))
            .count()
    }

    pub fn agreements(&self) -> usize {
        self.count(&[
            FieldStatus::Agreement,
            FieldStatus::Renamed,
            FieldStatus::ValueAligned,
        ])
    }

    pub fn mismatches(&self) -> usize {
        self.count(&[FieldStatus::Mismatch, FieldStatus::SpanDiffers])
    }

    /// The attributes where the oracle's name differs from ours (a rename finding).
    pub fn name_diffs(&self) -> Vec<(&str, &str)> {
        self.fields
            .iter()
            .filter(|f| {
                matches!(
                    f.status,
                    FieldStatus::Renamed | FieldStatus::ValueAligned | FieldStatus::SpanDiffers
                )
            })
            .filter_map(|f| Some((f.oracle_name.as_str(), f.our_name.as_deref()?)))
            .filter(|(a, b)| !a.eq_ignore_ascii_case(b))
            .collect()
    }
}

/// The whole-database comparison.
#[derive(Clone, Debug, serde::Serialize)]
pub struct OracleReport {
    pub chunks: Vec<ChunkComparison>,
    /// Chunk ids the oracle emitted.
    pub oracle_chunk_ids: Vec<u16>,
    /// Chunk ids our reader has a field map for.
    pub our_chunk_ids: Vec<u16>,
}

impl OracleReport {
    pub fn chunks_compared(&self) -> usize {
        self.chunks.len()
    }

    /// Records compared: the aligned prefix of each chunk (a chunk whose split differs counts
    /// the smaller of the two).
    pub fn records_compared(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.oracle_records.min(c.our_records))
            .sum()
    }

    pub fn fields_compared(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| {
                c.fields
                    .iter()
                    .filter(|f| {
                        !matches!(f.status, FieldStatus::OracleOnly | FieldStatus::Ambiguous)
                    })
                    .count()
            })
            .sum()
    }

    pub fn agreements(&self) -> usize {
        self.chunks.iter().map(ChunkComparison::agreements).sum()
    }

    pub fn mismatches(&self) -> usize {
        self.chunks.iter().map(ChunkComparison::mismatches).sum()
    }

    pub fn oracle_only_fields(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.count(&[FieldStatus::OracleOnly]))
            .sum()
    }

    pub fn ambiguous_fields(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.count(&[FieldStatus::Ambiguous]))
            .sum()
    }

    pub fn name_diffs(&self) -> usize {
        self.chunks.iter().map(|c| c.name_diffs().len()).sum()
    }

    /// Chunks the oracle emitted that our reader has no field map for.
    pub fn oracle_not_in_our_map(&self) -> Vec<u16> {
        self.oracle_chunk_ids
            .iter()
            .copied()
            .filter(|id| !self.our_chunk_ids.contains(id))
            .collect()
    }

    /// Chunks our reader decodes that the oracle did not emit.
    pub fn our_not_in_oracle(&self) -> Vec<u16> {
        self.our_chunk_ids
            .iter()
            .copied()
            .filter(|id| !self.oracle_chunk_ids.contains(id))
            .collect()
    }

    /// Chunks whose record split disagrees with ours.
    pub fn split_mismatches(&self) -> Vec<u16> {
        self.chunks
            .iter()
            .filter(|c| c.record_count_differs())
            .map(|c| c.id)
            .collect()
    }

    /// A one-line headline, with its read semantics stated.
    pub fn headline(&self) -> String {
        format!(
            "oracle: {} chunks / {} records / {} fields compared / {} agreements / {} mismatches / \
             {} oracle-only / {} ambiguous / {} name diffs / split differs in {:?} \
             (read semantics: SFCFF.exe XML vs our reader, per-record value equality at the \
             oracle's inferred byte span)",
            self.chunks_compared(),
            self.records_compared(),
            self.fields_compared(),
            self.agreements(),
            self.mismatches(),
            self.oracle_only_fields(),
            self.ambiguous_fields(),
            self.name_diffs(),
            self.split_mismatches(),
        )
    }
}

/// Run the oracle over the whole database and compare it with our reader.
pub fn run(cfg: &OracleConfig, db: &Database) -> R<OracleReport> {
    let output = extract(cfg)?;
    let mut chunks = Vec::with_capacity(output.files.len());
    for path in &output.files {
        chunks.push(parse_file(path)?);
    }
    Ok(compare_all(db, &chunks))
}

/// Compare a set of parsed oracle chunks against our reader.
pub fn compare_all(db: &Database, chunks: &[OracleChunk]) -> OracleReport {
    let mut oracle_chunk_ids: Vec<u16> = chunks.iter().map(|c| c.id).collect();
    oracle_chunk_ids.sort_unstable();
    oracle_chunk_ids.dedup();
    let mut our_chunk_ids: Vec<u16> = db.tables.iter().map(|t| t.id).collect();
    our_chunk_ids.sort_unstable();
    our_chunk_ids.dedup();
    OracleReport {
        chunks: chunks.iter().map(|c| compare(db, c)).collect(),
        oracle_chunk_ids,
        our_chunk_ids,
    }
}

/// Compare one oracle chunk against our reader's table for the same id.
pub fn compare(db: &Database, chunk: &OracleChunk) -> ChunkComparison {
    let our = db.table(chunk.id);
    let mut out = ChunkComparison {
        id: chunk.id,
        name: our.map(|t| t.name.clone()).unwrap_or_default(),
        oracle_container: chunk.container.clone(),
        oracle_records: chunk.records.len(),
        our_records: our.map(Table::len).unwrap_or(0),
        fields: Vec::new(),
        our_only: Vec::new(),
        children: collect_children(&chunk.records),
        notes: Vec::new(),
    };
    let Some(our) = our else {
        out.notes
            .push("our reader has no field map for this chunk".to_string());
        for name in chunk.attribute_names() {
            let mut outcome = FieldOutcome::new(FieldStatus::OracleOnly);
            outcome.oracle_name = name;
            out.fields.push(outcome);
        }
        return out;
    };
    if !out.children.is_empty() {
        out.notes.push(format!(
            "oracle emits {} structured child element(s) our flat field map does not model",
            out.children.len()
        ));
    }
    if out.record_count_differs() {
        out.notes.push(format!(
            "record split differs (oracle {}, ours {}): the value comparison is skipped and the \
             oracle's own names are listed",
            out.oracle_records, out.our_records
        ));
    }
    let decl: Vec<(&'static str, usize, Kind)> = our
        .records
        .first()
        .map(|r| r.fields.iter().map(|b| (b.name, b.off, b.kind)).collect())
        .unwrap_or_default();
    let record_size = our.record_size;
    let mut matched: Vec<bool> = vec![false; decl.len()];

    for name in chunk.attribute_names() {
        let samples = samples_of(&chunk.records, &name);
        if samples.is_empty() {
            let mut outcome = FieldOutcome::new(FieldStatus::Ambiguous);
            outcome.oracle_name = name;
            out.fields.push(outcome);
            continue;
        }
        let numeric: Option<Vec<i64>> =
            samples.iter().map(|(_, v)| v.parse::<i64>().ok()).collect();
        let outcome = if out.record_count_differs() {
            let mut outcome = FieldOutcome::new(FieldStatus::Ambiguous);
            outcome.oracle_name = name.clone();
            outcome
        } else {
            resolve(
                &name,
                &decl,
                record_size,
                &our.records,
                &samples,
                numeric.as_deref(),
            )
        };
        if let Some(our_index) = decl
            .iter()
            .position(|(n, _, _)| n.eq_ignore_ascii_case(&name))
        {
            if let Some(flag) = matched.get_mut(our_index) {
                *flag = true;
            }
        }
        if let Some(our_index) = outcome.our_name.as_deref().and_then(|n| {
            decl.iter()
                .position(|(dn, _, _)| dn.eq_ignore_ascii_case(n))
        }) {
            if let Some(flag) = matched.get_mut(our_index) {
                *flag = true;
            }
        }
        out.fields.push(outcome);
    }
    for (i, (name, _, _)) in decl.iter().enumerate() {
        if !matched.get(i).copied().unwrap_or(false) {
            out.our_only.push((*name).to_string());
        }
    }
    out
}

/// Records carrying `name`, with the record index and the raw attribute text.
fn samples_of(records: &[OracleNode], name: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, record) in records.iter().enumerate() {
        if let Some(v) = record.attr(name) {
            out.push((i, v.to_string()));
        }
    }
    out
}

/// Resolve one oracle attribute against our declared fields.
fn resolve(
    attr: &str,
    decl: &[(&'static str, usize, Kind)],
    record_size: usize,
    records: &[Record],
    samples: &[(usize, String)],
    numeric: Option<&[i64]>,
) -> FieldOutcome {
    let mut outcome = resolve_span(attr, decl, record_size, records, samples, numeric);
    outcome.oracle_name = attr.to_string();
    // `compare_numeric`/`compare_string` decide Agreement vs Renamed, so the name must be set.
    let name = attr.to_string();
    if outcome.compared > 0 || outcome.status == FieldStatus::Mismatch {
        // The comparison already ran inside `resolve_span` with an empty name; re-decide the
        // Agreement/Renamed split now that the oracle's own name is known.
        if matches!(
            outcome.status,
            FieldStatus::Agreement | FieldStatus::Renamed
        ) && outcome.agreed == outcome.compared
        {
            outcome.status = if outcome
                .our_name
                .as_deref()
                .map(|n| n.eq_ignore_ascii_case(&name))
                .unwrap_or(false)
            {
                FieldStatus::Agreement
            } else {
                FieldStatus::Renamed
            };
        }
    }
    outcome
}

fn resolve_span(
    attr: &str,
    decl: &[(&'static str, usize, Kind)],
    record_size: usize,
    records: &[Record],
    samples: &[(usize, String)],
    numeric: Option<&[i64]>,
) -> FieldOutcome {
    match numeric {
        Some(values) => {
            let pairs: Vec<(usize, i64)> = samples
                .iter()
                .map(|(i, _)| *i)
                .zip(values.iter().copied())
                .collect();
            let candidates = numeric_candidates(record_size, records, &pairs);
            if candidates.is_empty() {
                let mut outcome = FieldOutcome::new(FieldStatus::Ambiguous);
                outcome.example = Some("no byte span explains every value".to_string());
                return outcome;
            }
            let (oracle_offset, oracle_size) = narrowest(&candidates);
            let chosen = choose_field(decl, &candidates, attr);
            let mut outcome = match chosen {
                Some((name, off, kind)) => {
                    let mut outcome = FieldOutcome::new(FieldStatus::Agreement);
                    outcome.our_name = Some(name.to_string());
                    outcome.our_offset = Some(off);
                    outcome.our_size = Some(kind.size());
                    outcome
                }
                None => {
                    let mut outcome = overlap_outcome(decl, oracle_offset, oracle_size);
                    if outcome.status == FieldStatus::Ambiguous {
                        // The values are explained by offsets no field covers: still report the
                        // span, because the oracle does name it.
                        outcome.status = FieldStatus::OracleOnly;
                    }
                    outcome
                }
            };
            if outcome.status == FieldStatus::Ambiguous {
                outcome.example = Some(format!(
                    "{} candidate spans explain the values, none of them one of our fields",
                    candidates.len()
                ));
            }
            outcome.oracle_offset = Some(oracle_offset);
            outcome.oracle_size = Some(oracle_size);
            outcome.candidate_spans = candidates.len();
            compare_numeric(decl, records, &pairs, &mut outcome);
            outcome
        }
        None => {
            let boundaries: Vec<usize> = decl.iter().map(|(_, o, _)| *o).collect();
            let (offsets, note) = string_candidates(record_size, records, samples, &boundaries);
            if offsets.is_empty() {
                let mut outcome = FieldOutcome::new(FieldStatus::Ambiguous);
                outcome.example = Some(note);
                return outcome;
            }
            let chosen = choose_string_field(decl, &offsets);
            let mut outcome = match chosen {
                Some((name, off, kind)) => {
                    let mut outcome = FieldOutcome::new(FieldStatus::Agreement);
                    outcome.our_name = Some(name.to_string());
                    outcome.our_offset = Some(off);
                    outcome.our_size = Some(kind.size());
                    outcome
                }
                None => {
                    let first = offsets.first().copied().unwrap_or(0);
                    let mut outcome = overlap_outcome(decl, first, 1);
                    if outcome.status == FieldStatus::Ambiguous {
                        outcome.status = FieldStatus::OracleOnly;
                    }
                    outcome
                }
            };
            if outcome.status == FieldStatus::Ambiguous {
                outcome.example = Some(format!(
                    "{} candidate offsets hold the text, none of them one of our string fields",
                    offsets.len()
                ));
            }
            outcome.oracle_offset = Some(offsets.first().copied().unwrap_or(0));
            outcome.candidate_spans = offsets.len();
            compare_string(decl, records, samples, &mut outcome);
            outcome
        }
    }
}

/// The narrowest span that explains every value (deterministic: width, then offset).
fn narrowest(candidates: &[(usize, u8)]) -> (usize, usize) {
    let mut best: Option<(usize, u8)> = None;
    for (off, width) in candidates {
        match best {
            None => best = Some((*off, *width)),
            Some((bo, bw)) => {
                if *width < bw || (*width == bw && *off < bo) {
                    best = Some((*off, *width));
                }
            }
        }
    }
    best.map(|(o, w)| (o, w as usize)).unwrap_or((0, 0))
}

/// Every `(offset, width)` whose little-endian decode equals the oracle's value in every
/// sampled record. Signedness is resolved per width (unsigned first, signed only when needed).
fn numeric_candidates(
    record_size: usize,
    records: &[Record],
    samples: &[(usize, i64)],
) -> Vec<(usize, u8)> {
    let mut out: Vec<(usize, u8)> = Vec::new();
    for width in [1u8, 2, 4] {
        let w = width as usize;
        for off in 0..=record_size.saturating_sub(w) {
            let mut unsigned = true;
            let mut signed = true;
            for (index, value) in samples {
                let raw = records.get(*index).map(Record::bytes).unwrap_or(&[]);
                if decode(raw, off, width, false) != Some(*value) {
                    unsigned = false;
                }
                if decode(raw, off, width, true) != Some(*value) {
                    signed = false;
                }
                if !unsigned && !signed {
                    break;
                }
            }
            if unsigned || signed {
                out.push((off, width));
            }
        }
    }
    out
}

fn decode(raw: &[u8], off: usize, width: u8, signed: bool) -> Option<i64> {
    let end = off.checked_add(width as usize)?;
    let s = raw.get(off..end)?;
    match (width, signed) {
        (1, false) => Some(i64::from(*s.first()?)),
        (1, true) => Some(i64::from(*s.first()? as i8)),
        (2, false) => Some(i64::from(u16::from_le_bytes([*s.first()?, *s.get(1)?]))),
        (2, true) => Some(i64::from(i16::from_le_bytes([*s.first()?, *s.get(1)?]))),
        (4, false) => Some(i64::from(u32::from_le_bytes([
            *s.first()?,
            *s.get(1)?,
            *s.get(2)?,
            *s.get(3)?,
        ]))),
        (4, true) => Some(i64::from(i32::from_le_bytes([
            *s.first()?,
            *s.get(1)?,
            *s.get(2)?,
            *s.get(3)?,
        ]))),
        _ => None,
    }
}

/// Every offset where the oracle's text sits in every **comparable** record.
///
/// Two classes of row cannot pin a span and are excluded from the inference (they are still
/// counted, never silently dropped):
/// * an empty value pins nothing at all;
/// * a value with a non-ASCII character is re-encoded by the tool from the row's own ANSI code
///   page (chunk 2016 carries Cyrillic and Polish rows), so the bytes on disk are not CP1252 and
///   a byte comparison against our CP1252 decode would be an encoding difference, not a
///   field-map one.
fn string_candidates(
    record_size: usize,
    records: &[Record],
    samples: &[(usize, String)],
    boundaries: &[usize],
) -> (Vec<usize>, String) {
    let usable: Vec<&(usize, String)> = samples
        .iter()
        .filter(|(_, v)| !v.is_empty() && v.is_ascii())
        .collect();
    let skipped = samples.len() - usable.len();
    if usable.is_empty() {
        return (
            Vec::new(),
            format!(
                "no comparable row: all {} values are empty or re-encoded from the row's own \
                 ANSI code page",
                samples.len()
            ),
        );
    }
    let mut candidates: Vec<usize> = Vec::new();
    if let Some((index, first)) = usable.first() {
        let raw = records.get(*index).map(Record::bytes).unwrap_or(&[]);
        let bytes = cp1252(first);
        for off in 0..record_size {
            if text_at(raw, off, &bytes, boundaries) {
                candidates.push(off);
            }
        }
    }
    for (index, value) in &usable {
        let raw = records.get(*index).map(Record::bytes).unwrap_or(&[]);
        let bytes = cp1252(value);
        candidates.retain(|off| text_at(raw, *off, &bytes, boundaries));
        if candidates.is_empty() {
            return (
                Vec::new(),
                format!("record {index} reads {value:?}, which no offset holds"),
            );
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    (
        candidates,
        format!(
            "{skipped} of {} values are empty or re-encoded from the row's own ANSI code page \
             and could not pin the offset",
            samples.len()
        ),
    )
}

fn cp1252(s: &str) -> Vec<u8> {
    let (cow, _, _) = encoding_rs::WINDOWS_1252.encode(s);
    cow.into_owned()
}

/// Does the oracle's text sit at `off`, NUL-closed or filling the record up to the next field?
///
/// The trailing-byte rule accepts a value that exactly fills its field: the byte after it is
/// then the *next* field's first byte (chunk 2024's `Description` is 40 bytes and its neighbour
/// is the `Flags` byte), which is one of the declared field boundaries.
fn text_at(raw: &[u8], off: usize, bytes: &[u8], boundaries: &[usize]) -> bool {
    let Some(end) = off.checked_add(bytes.len()) else {
        return false;
    };
    if raw.get(off..end) != Some(bytes) {
        return false;
    }
    match raw.get(end) {
        None | Some(&0) => true,
        Some(_) => boundaries.contains(&end),
    }
}

/// The field the oracle attribute aligns to.
///
/// A unique exact `(offset, width)` match wins; then a unique field whose offset is one of the
/// offsets that explain the values; then, when several fields are consistent, the one whose
/// declared name equals the oracle's. Anything else is reported ambiguous — the instrument does
/// not pick a field because it would be convenient.
fn choose_field(
    decl: &[(&'static str, usize, Kind)],
    candidates: &[(usize, u8)],
    oracle_name: &str,
) -> Option<(&'static str, usize, Kind)> {
    let exact: Vec<(&'static str, usize, Kind)> = decl
        .iter()
        .filter(|(_, o, k)| {
            candidates
                .iter()
                .any(|(co, cw)| *co == *o && *cw as usize == k.size())
        })
        .copied()
        .collect();
    if let [one] = exact.as_slice() {
        return Some(*one);
    }
    let by_offset: Vec<(&'static str, usize, Kind)> = decl
        .iter()
        .filter(|(_, o, _)| candidates.iter().any(|(co, _)| co == o))
        .copied()
        .collect();
    if let [one] = by_offset.as_slice() {
        return Some(*one);
    }
    let pool: &[(&'static str, usize, Kind)] = if exact.is_empty() { &by_offset } else { &exact };
    let named: Vec<(&'static str, usize, Kind)> = pool
        .iter()
        .filter(|(n, _, _)| n.eq_ignore_ascii_case(oracle_name))
        .copied()
        .collect();
    match named.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

fn choose_string_field(
    decl: &[(&'static str, usize, Kind)],
    offsets: &[usize],
) -> Option<(&'static str, usize, Kind)> {
    let at: Vec<(&'static str, usize, Kind)> = decl
        .iter()
        .filter(|(_, o, k)| offsets.contains(o) && matches!(k, Kind::Str(_)))
        .copied()
        .collect();
    match at.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The field that contains the oracle's span without coinciding with it.
fn overlap_outcome(
    decl: &[(&'static str, usize, Kind)],
    offset: usize,
    size: usize,
) -> FieldOutcome {
    let containing = decl
        .iter()
        .find(|(_, o, k)| *o <= offset && offset + size <= o + k.size())
        .copied();
    match containing {
        Some((name, o, kind)) => {
            let mut outcome = FieldOutcome::new(FieldStatus::SpanDiffers);
            outcome.our_name = Some(name.to_string());
            outcome.our_offset = Some(o);
            outcome.our_size = Some(kind.size());
            outcome
        }
        None => FieldOutcome::new(FieldStatus::Ambiguous),
    }
}

fn compare_numeric(
    decl: &[(&'static str, usize, Kind)],
    records: &[Record],
    samples: &[(usize, i64)],
    outcome: &mut FieldOutcome,
) {
    let Some(name) = outcome.our_name.clone() else {
        outcome.compared = samples.len();
        outcome.status = FieldStatus::OracleOnly;
        return;
    };
    let Some(kind) = decl
        .iter()
        .find(|(dn, _, _)| *dn == name.as_str())
        .map(|(_, _, k)| *k)
    else {
        outcome.status = FieldStatus::OracleOnly;
        return;
    };
    for (index, value) in samples {
        outcome.compared += 1;
        let ours = records
            .get(*index)
            .and_then(|r| our_value(r, &name, kind))
            .map(describe);
        if ours.as_deref() == Some(value.to_string().as_str()) {
            outcome.agreed += 1;
        } else if outcome.example.is_none() {
            outcome.example = Some(format!(
                "record {index}: oracle {value}, ours {:?} at {}",
                ours,
                outcome.our_span()
            ));
        }
    }
    outcome.status = if outcome.agreed == outcome.compared {
        if outcome.oracle_name.eq_ignore_ascii_case(&name) {
            FieldStatus::Agreement
        } else {
            FieldStatus::Renamed
        }
    } else {
        FieldStatus::Mismatch
    };
}

fn compare_string(
    decl: &[(&'static str, usize, Kind)],
    records: &[Record],
    samples: &[(usize, String)],
    outcome: &mut FieldOutcome,
) {
    let Some(name) = outcome.our_name.clone() else {
        outcome.compared = samples.len();
        outcome.status = FieldStatus::OracleOnly;
        return;
    };
    let Some(kind) = decl
        .iter()
        .find(|(dn, _, _)| *dn == name.as_str())
        .map(|(_, _, k)| *k)
    else {
        outcome.status = FieldStatus::OracleOnly;
        return;
    };
    if !matches!(kind, Kind::Str(_)) {
        outcome.status = FieldStatus::SpanDiffers;
        return;
    }
    for (index, value) in samples {
        if !value.is_ascii() {
            // The tool re-encoded the row from its own ANSI code page (chunk 2016 carries
            // Cyrillic and Polish text), so a byte comparison would measure the encoding, not
            // the field map. Counted, never silently dropped.
            outcome.skipped += 1;
            continue;
        }
        outcome.compared += 1;
        let ours = records
            .get(*index)
            .and_then(|r| our_value(r, &name, kind))
            .map(describe);
        if ours.as_deref() == Some(quote(value).as_str()) {
            outcome.agreed += 1;
        } else if outcome.example.is_none() {
            outcome.example = Some(format!(
                "record {index}: oracle {value:?}, ours {:?} at {}",
                ours,
                outcome.our_span()
            ));
        }
    }
    outcome.status = if outcome.agreed == outcome.compared {
        if outcome.oracle_name.eq_ignore_ascii_case(&name) {
            FieldStatus::Agreement
        } else {
            FieldStatus::Renamed
        }
    } else {
        FieldStatus::Mismatch
    };
}

fn quote(s: &str) -> String {
    format!("{s:?}")
}

#[derive(Clone, Debug)]
enum Val {
    Int(i64),
    Str(String),
}

fn describe(v: Val) -> String {
    match v {
        Val::Int(i) => i.to_string(),
        Val::Str(s) => format!("{s:?}"),
    }
}

fn our_value(record: &Record, name: &str, kind: Kind) -> Option<Val> {
    match kind {
        Kind::U8 => record.u8(name).map(|v| Val::Int(i64::from(v))),
        Kind::I8 => record.i8(name).map(|v| Val::Int(i64::from(v))),
        Kind::U16 => record.u16(name).map(|v| Val::Int(i64::from(v))),
        Kind::I16 => record.i16(name).map(|v| Val::Int(i64::from(v))),
        Kind::U32 => record.u32(name).map(|v| Val::Int(i64::from(v))),
        Kind::I32 => record.i32(name).map(|v| Val::Int(i64::from(v))),
        Kind::F32 => record.f32(name).map(|v| Val::Int(v as i64)),
        Kind::Str(_) => record.string_display(name).map(Val::Str),
        Kind::Raw(_) => None,
    }
}

/// The distinct structured child paths the oracle emits, with their attribute names.
fn collect_children(records: &[OracleNode]) -> Vec<ChildInfo> {
    let mut paths: Vec<(String, Vec<String>, usize)> = Vec::new();
    for record in records {
        let mut per_path: Vec<(String, Vec<String>)> = Vec::new();
        walk(record, "", &mut per_path, 0);
        for (path, attrs) in per_path {
            match paths.iter_mut().find(|(p, _, _)| *p == path) {
                Some((_, known, max)) => {
                    for a in attrs {
                        if !known.contains(&a) {
                            known.push(a);
                        }
                    }
                    *max += 1;
                }
                None => paths.push((path, attrs, 1)),
            }
        }
    }
    paths
        .into_iter()
        .map(|(path, attrs, max)| ChildInfo {
            path,
            attrs,
            max_per_record: max,
        })
        .collect()
}

fn walk(node: &OracleNode, prefix: &str, out: &mut Vec<(String, Vec<String>)>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for child in &node.children {
        let path = if prefix.is_empty() {
            child.tag.clone()
        } else {
            format!("{prefix}/{}", child.tag)
        };
        let attrs: Vec<String> = child.attrs.iter().map(|(k, _)| k.clone()).collect();
        out.push((path.clone(), attrs));
        walk(child, &path, out, depth + 1);
    }
}

/// The chunk ids our reader has a field map for.
pub fn our_chunk_ids() -> Vec<u16> {
    fields::TABLE_SPECS.iter().map(|t| t.id).collect()
}

/// A short, human-readable digest of one chunk's comparison.
pub fn describe_chunk(c: &ChunkComparison) -> String {
    let mut s = format!(
        "chunk {} ({}) oracle={} ours={} fields={} agree={} mismatch={} oracle-only={} our-only={} children={}\n",
        c.id,
        c.name,
        c.oracle_records,
        c.our_records,
        c.fields.len(),
        c.agreements(),
        c.mismatches(),
        c.fields
            .iter()
            .filter(|f| f.status == FieldStatus::OracleOnly)
            .count(),
        c.our_only.len(),
        c.children.len(),
    );
    for f in &c.fields {
        if matches!(
            f.status,
            FieldStatus::Mismatch | FieldStatus::SpanDiffers | FieldStatus::Ambiguous
        ) {
            s.push_str(&format!(
                "    {:?} {} -> oracle@{} ours {}\n",
                f.status,
                f.oracle_name,
                f.oracle_offset
                    .map(|o| o.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                f.our_span()
            ));
            if let Some(example) = &f.example {
                s.push_str(&format!("        {example}\n"));
            }
        }
        if f.skipped > 0 {
            s.push_str(&format!(
                "    {} skipped {} re-encoded/empty row(s) of {}\n",
                f.oracle_name,
                f.skipped,
                f.compared + f.skipped
            ));
        }
    }
    for (oracle, ours) in c.name_diffs() {
        s.push_str(&format!("    rename {oracle} <- {ours}\n"));
    }
    for note in &c.notes {
        s.push_str(&format!("    note: {note}\n"));
    }
    s
}

/// A positive control for the comparison: build a synthetic table and a synthetic oracle chunk
/// whose second record carries a value our reader cannot produce, and return the mismatches the
/// instrument reports. A check that cannot fail is not a check.
pub fn self_check() -> (usize, usize) {
    let spec = match fields::spec(2024) {
        Some(s) => s,
        None => return (0, 0),
    };
    let size = spec.record_size as usize;
    let mut payload = vec![0u8; size * 2];
    // Both records: UnitID 7, XPThreshold bytes 10..12 = 09 01 -> our u16 reads 265 while the
    // oracle's own value is the low byte, 9: a planted disagreement at a known offset.
    for (off, value) in [
        (0usize, 7u8),
        (10, 9),
        (11, 1),
        (size, 7),
        (size + 10, 9),
        (size + 11, 1),
    ] {
        if let Some(byte) = payload.get_mut(off) {
            *byte = value;
        }
    }
    let table = match Table::from_chunk_payload(2024, 0, &payload, 8, 0) {
        Ok(t) => t,
        Err(_) => return (0, 0),
    };
    let db = Database {
        path: String::new(),
        header_x: 0,
        header_y: 0,
        tables: vec![table],
        undecoded: Vec::new(),
        chunk_order: vec![2024],
        text_index: Default::default(),
    };
    let record = |xp: &str| OracleNode {
        tag: "Unit".to_string(),
        attrs: vec![
            ("UnitID".to_string(), "7".to_string()),
            ("XPThreshold".to_string(), xp.to_string()),
        ],
        children: Vec::new(),
    };
    let chunk = OracleChunk {
        id: 2024,
        subtype: 0,
        flags: 0,
        version: 8,
        container: "Units".to_string(),
        records: vec![record("9"), record("9")],
    };
    let comparison = compare(&db, &chunk);
    (
        comparison.mismatches(),
        comparison
            .fields
            .iter()
            .filter(|f| f.status == FieldStatus::OracleOnly)
            .count(),
    )
}
