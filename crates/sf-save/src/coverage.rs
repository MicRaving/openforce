// SPDX-License-Identifier: GPL-3.0-or-later
//! Coverage: which bytes of a chunk a typed field covers, and which stay preserved-unknown.
//!
//! The writer rule (`docs/FORMATS.md` §5.3) is only testable if the reader records *what it
//! decoded*. Every projected chunk therefore gets a **complete partition** of its decoded
//! payload: [`SpanKind::Typed`] for a decoded field, [`SpanKind::Unknown`] for everything
//! else. [`gaps`] is the complement function that closes a partial map, and
//! [`SaveFile::coverage_report`](crate::SaveFile::coverage_report) re-checks the tiling so
//! a hole is a named failure rather than a silent omission.

use sf_core::error::{Error, ErrorKind, R};

/// What a byte range of a chunk payload is, as far as the reader is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    /// A typed field: decoded here, and written back from its typed value.
    Typed,
    /// Not decoded. Copied verbatim by the writer, with the reason kept in `label`.
    Unknown,
}

/// One byte range of one chunk's **decoded** payload.
///
/// `chunk_id` is the full v3 id word (slot in the high half), which is what makes a span
/// unambiguous in a save that carries `0x24` and `0x{slot}0024` side by side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub chunk_id: u32,
    pub start: usize,
    pub end: usize,
    /// The typed field's name, or the reason the range stays unknown.
    pub label: &'static str,
    pub kind: SpanKind,
}

impl Span {
    /// Length in bytes; a span that ends before it starts has length 0 rather than a panic.
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Whether the range is empty (used to drop degenerate spans when tiling).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The per-chunk tally the acceptance's preservation diff report is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverageRow {
    pub chunk_id: u32,
    /// Decoded payload length of the chunk this row describes.
    pub payload_len: usize,
    pub typed_bytes: usize,
    pub unknown_bytes: usize,
    /// The typed field names, in byte order.
    pub fields: Vec<&'static str>,
    /// `true` when the spans tile `[0, payload_len)` with no hole and no overlap.
    pub exact: bool,
}

impl CoverageRow {
    /// Typed bytes as a percentage of the payload, rounded to one decimal. A `payload_len`
    /// of 0 reports 0.0 rather than dividing by zero.
    pub fn typed_percent(&self) -> f64 {
        if self.payload_len == 0 {
            return 0.0;
        }
        let pct = self.typed_bytes as f64 * 100.0 / self.payload_len as f64;
        (pct * 10.0).round() / 10.0
    }
}

/// Mark every covered byte of `[0, payload_len)` in a bitmap of that length.
///
/// A span is clipped to the range rather than trusted, so a caller that hands in an
/// out-of-range span cannot index out of bounds and cannot hide a hole either.
fn covered_bitmap(spans: &[Span], chunk_id: u32, payload_len: usize) -> Vec<bool> {
    let mut covered = vec![false; payload_len];
    for span in spans.iter().filter(|s| s.chunk_id == chunk_id) {
        let from = span.start.min(payload_len);
        let to = span.end.min(payload_len);
        for slot in covered.iter_mut().take(to).skip(from) {
            *slot = true;
        }
    }
    covered
}

/// The uncovered ranges of one chunk's `[0, payload_len)`, given its spans.
pub fn gaps(spans: &[Span], chunk_id: u32, payload_len: usize) -> Vec<Span> {
    let covered = covered_bitmap(spans, chunk_id, payload_len);
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < payload_len {
        if covered.get(at).copied().unwrap_or(false) {
            at = at.saturating_add(1);
            continue;
        }
        let start = at;
        while at < payload_len && !covered.get(at).copied().unwrap_or(false) {
            at = at.saturating_add(1);
        }
        out.push(Span {
            chunk_id,
            start,
            end: at,
            label: "not decoded",
            kind: SpanKind::Unknown,
        });
    }
    out
}

/// Close a chunk's coverage map: its spans plus every uncovered byte as `Unknown`.
///
/// This is what makes the partition total, and therefore what makes "no unexplained gap"
/// an assertion instead of a hope. `chunk_id` selects and stamps the spans, so a caller can
/// filter the result by chunk the same way it filters the typed spans.
pub fn seal(spans: &[Span], chunk_id: u32, payload_len: usize) -> Vec<Span> {
    let mut out: Vec<Span> = spans
        .iter()
        .filter(|s| s.chunk_id == chunk_id && !s.is_empty())
        .copied()
        .collect();
    out.extend(gaps(spans, chunk_id, payload_len));
    out.sort_by_key(|s| (s.start, s.end));
    out
}

/// Tally one chunk's coverage from its sealed span list.
pub fn tally(spans: &[Span], chunk_id: u32, payload_len: usize) -> CoverageRow {
    let mine: Vec<Span> = spans
        .iter()
        .filter(|s| s.chunk_id == chunk_id)
        .copied()
        .collect();
    let mut typed_bytes = 0usize;
    let mut unknown_bytes = 0usize;
    let mut fields: Vec<&'static str> = Vec::new();
    for span in &mine {
        match span.kind {
            SpanKind::Typed => {
                typed_bytes = typed_bytes.saturating_add(span.len());
                if !fields.contains(&span.label) {
                    fields.push(span.label);
                }
            }
            SpanKind::Unknown => unknown_bytes = unknown_bytes.saturating_add(span.len()),
        }
    }
    // `exact` means: no hole, and no byte counted twice.
    let covered = covered_bitmap(spans, chunk_id, payload_len);
    let no_holes = covered.iter().all(|c| *c);
    let no_overlap = mine
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.len())
        .sum::<usize>()
        == covered.iter().filter(|c| **c).count();
    CoverageRow {
        chunk_id,
        payload_len,
        typed_bytes,
        unknown_bytes,
        fields,
        exact: no_holes && no_overlap && payload_len > 0,
    }
}

/// A builder for the typed half of a chunk's coverage map.
///
/// The parse path hands the builder every field it decodes, then
/// [`CoverageBuilder::seal`] returns the closed partition.
#[derive(Clone, Debug, Default)]
pub struct CoverageBuilder {
    spans: Vec<Span>,
}

impl CoverageBuilder {
    pub fn new() -> Self {
        Self { spans: Vec::new() }
    }

    /// Record a decoded field. A range outside the payload is an error, not a clamp.
    pub fn typed(
        &mut self,
        chunk_id: u32,
        start: usize,
        end: usize,
        label: &'static str,
        payload_len: usize,
    ) -> R<()> {
        self.push(chunk_id, start, end, label, SpanKind::Typed, payload_len)
    }

    /// Record a range that is deliberately left opaque, with the reason.
    pub fn unknown(
        &mut self,
        chunk_id: u32,
        start: usize,
        end: usize,
        label: &'static str,
        payload_len: usize,
    ) -> R<()> {
        self.push(chunk_id, start, end, label, SpanKind::Unknown, payload_len)
    }

    fn push(
        &mut self,
        chunk_id: u32,
        start: usize,
        end: usize,
        label: &'static str,
        kind: SpanKind,
        payload_len: usize,
    ) -> R<()> {
        if start > end || end > payload_len {
            return Err(Error::new(ErrorKind::Internal).context(format!(
                "coverage span [{start}..{end}) for {label} is outside the {payload_len}-byte \
                 payload of chunk 0x{chunk_id:08x}"
            )));
        }
        self.spans.push(Span {
            chunk_id,
            start,
            end,
            label,
            kind,
        });
        Ok(())
    }

    /// The spans recorded so far (unsealed).
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Close the map for `chunk_id`, filling every uncovered byte with `Unknown`.
    pub fn seal(&self, chunk_id: u32, payload_len: usize) -> Vec<Span> {
        seal(&self.spans, chunk_id, payload_len)
    }
}
