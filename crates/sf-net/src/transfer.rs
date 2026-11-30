// SPDX-License-Identifier: GPL-3.0-or-later
//! The checkpoint transfer (brief phase P8, MP-01-21): a blob - the host's save of the world at one
//! tick - travels to a peer as `SaveOffer`, `SaveChunk` and `SaveAck` datagrams over the same
//! lossy link as the commands. The sender keeps a sliding window of unacked chunks and resends
//! each after a pause; the receiver acks every valid chunk (duplicates too, so a lost ack
//! costs one resend), checks each chunk's CRC32 and the whole blob's, and bounds everything an
//! offer claims before it allocates (`AGENTS.md`, "No panics on input").
//!
//! Only the *transfer* lives here. Whether the blob is then loaded is the host's decision
//! (`Message::Resume`), taken once every target holds the whole blob: a transfer that fails
//! changes nothing for anyone.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::hero::crc32;
use crate::proto::{Message, MAX_SAVE_CHUNK};

/// The largest blob a transfer accepts (a free game's compressed save is a few MiB; the
/// bound keeps a hostile offer from asking for more than a peer can hold).
pub const MAX_BLOB: usize = 128 * 1024 * 1024;

/// The chunks in flight at once (unacked, sent): the sliding window.
pub const WINDOW_CHUNKS: usize = 96;

/// The new chunks one pump sends at most (a burst a default socket receive buffer survives:
/// 48 chunks are about 52 KB).
pub const BURST_CHUNKS: usize = 48;

/// Pump steps after which an unacked chunk (or the offer) is sent again.
pub const RESEND_STEPS: u64 = 12;

/// Why an offer or a blob was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// The blob is empty or over [`MAX_BLOB`].
    Size,
    /// The chunk count does not match the size.
    Chunks,
    /// The whole blob's CRC32 differs from the offer's.
    Crc,
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransferError::Size => f.write_str("the checkpoint is empty or too large"),
            TransferError::Chunks => {
                f.write_str("the checkpoint's chunk count does not fit its size")
            }
            TransferError::Crc => f.write_str("the checkpoint arrived damaged (CRC32)"),
        }
    }
}

/// The chunk count a blob of `size` bytes has.
pub fn chunk_count(size: usize) -> Option<u32> {
    if size == 0 || size > MAX_BLOB {
        return None;
    }
    u32::try_from(size.div_ceil(MAX_SAVE_CHUNK)).ok()
}

/// The sender's half toward one receiver.
pub struct Outgoing {
    epoch: u8,
    tick: u64,
    blob: Arc<Vec<u8>>,
    crc: u32,
    chunks: u32,
    acked: Vec<bool>,
    sent_at: Vec<Option<u64>>,
    acked_count: usize,
    /// The lowest index not yet acked (the window's base).
    base: usize,
    /// The step of the last offer sent, and whether any chunk was acked (the receiver has the
    /// offer once it acked a chunk).
    offered_at: Option<u64>,
    heard: bool,
}

impl Outgoing {
    /// A transfer of `blob` for `epoch` (the checkpoint's tick `tick`).
    pub fn new(epoch: u8, tick: u64, blob: Arc<Vec<u8>>, crc: u32) -> Result<Self, TransferError> {
        let chunks = chunk_count(blob.len()).ok_or(TransferError::Size)?;
        let n = usize::try_from(chunks).map_err(|_| TransferError::Size)?;
        Ok(Outgoing {
            epoch,
            tick,
            blob,
            crc,
            chunks,
            acked: vec![false; n],
            sent_at: vec![None; n],
            acked_count: 0,
            base: 0,
            offered_at: None,
            heard: false,
        })
    }

    /// The offer's datagram.
    pub fn offer(&self) -> Message {
        Message::SaveOffer {
            epoch: self.epoch,
            tick: self.tick,
            chunks: self.chunks,
            size: u32::try_from(self.blob.len()).unwrap_or(u32::MAX),
            crc: self.crc,
        }
    }

    /// The datagrams due at `step`: the offer until the receiver answers, then the chunks of
    /// the window that were never sent or were sent [`RESEND_STEPS`] ago and are still unacked.
    pub fn pump(&mut self, step: u64) -> Vec<Message> {
        let mut out = Vec::new();
        if !self.heard
            && self
                .offered_at
                .is_none_or(|at| step >= at.saturating_add(RESEND_STEPS))
        {
            self.offered_at = Some(step);
            out.push(self.offer());
        }
        let mut fresh = 0usize;
        let end = self.acked.len();
        let mut i = self.base;
        while i < end && i < self.base + WINDOW_CHUNKS {
            let (done, sent) = (
                self.acked.get(i).copied().unwrap_or(true),
                self.sent_at.get(i).copied().flatten(),
            );
            if !done {
                let due = match sent {
                    None => {
                        fresh += 1;
                        fresh <= BURST_CHUNKS
                    }
                    Some(at) => step >= at.saturating_add(RESEND_STEPS),
                };
                if due {
                    if let Some(message) = self.chunk(i) {
                        out.push(message);
                        if let Some(slot) = self.sent_at.get_mut(i) {
                            *slot = Some(step);
                        }
                    }
                }
            }
            i += 1;
        }
        out
    }

    fn chunk(&self, index: usize) -> Option<Message> {
        let start = index.checked_mul(MAX_SAVE_CHUNK)?;
        let end = (start + MAX_SAVE_CHUNK).min(self.blob.len());
        let data = self.blob.get(start..end)?.to_vec();
        Some(Message::SaveChunk {
            epoch: self.epoch,
            index: u32::try_from(index).ok()?,
            crc: crc32(&data),
            data,
        })
    }

    /// The receiver's ack of chunk `index` (of this epoch only).
    pub fn ack(&mut self, epoch: u8, index: u32) {
        if epoch != self.epoch {
            return;
        }
        self.heard = true;
        let Ok(i) = usize::try_from(index) else {
            return;
        };
        if let Some(done) = self.acked.get_mut(i) {
            if !*done {
                *done = true;
                self.acked_count += 1;
            }
        }
        while self.acked.get(self.base).copied().unwrap_or(false) {
            self.base += 1;
        }
    }

    /// Whether the receiver has every chunk.
    pub fn done(&self) -> bool {
        self.acked_count == self.acked.len()
    }

    /// `(acked, total)` chunks.
    pub fn progress(&self) -> (usize, usize) {
        (self.acked_count, self.acked.len())
    }

    /// The epoch this transfer starts.
    pub fn epoch(&self) -> u8 {
        self.epoch
    }
}

/// The receiver's half: one blob being assembled.
pub struct Incoming {
    epoch: u8,
    tick: u64,
    size: usize,
    crc: u32,
    parts: Vec<Option<Box<[u8]>>>,
    have: usize,
}

impl Incoming {
    /// The receiver for an offer, after bounding what it claims.
    pub fn from_offer(
        epoch: u8,
        tick: u64,
        chunks: u32,
        size: u32,
        crc: u32,
    ) -> Result<Self, TransferError> {
        let size = usize::try_from(size).map_err(|_| TransferError::Size)?;
        let expected = chunk_count(size).ok_or(TransferError::Size)?;
        if expected != chunks {
            return Err(TransferError::Chunks);
        }
        let n = usize::try_from(chunks).map_err(|_| TransferError::Chunks)?;
        Ok(Incoming {
            epoch,
            tick,
            size,
            crc,
            parts: vec![None; n],
            have: 0,
        })
    }

    /// One chunk: `Some(index)` to ack (a duplicate included), `None` for a chunk of another
    /// epoch or one that does not fit the offer.
    pub fn accept(&mut self, epoch: u8, index: u32, crc: u32, data: &[u8]) -> Option<u32> {
        if epoch != self.epoch {
            return None;
        }
        let i = usize::try_from(index).ok()?;
        let last = self.parts.len().checked_sub(1)?;
        let want = if i == last {
            self.size.checked_sub(last.checked_mul(MAX_SAVE_CHUNK)?)?
        } else {
            MAX_SAVE_CHUNK
        };
        if i > last || data.len() != want || crc32(data) != crc {
            return None;
        }
        let slot = self.parts.get_mut(i)?;
        if slot.is_none() {
            *slot = Some(data.into());
            self.have += 1;
        }
        Some(index)
    }

    /// Whether every chunk is in.
    pub fn complete(&self) -> bool {
        self.have == self.parts.len()
    }

    /// The epoch the blob starts and the tick of the world it holds.
    pub fn epoch(&self) -> u8 {
        self.epoch
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// `(received, total)` chunks.
    pub fn progress(&self) -> (usize, usize) {
        (self.have, self.parts.len())
    }

    /// The whole blob, checked against the offer's CRC32.
    pub fn finish(&self) -> Result<Vec<u8>, TransferError> {
        let mut blob = Vec::with_capacity(self.size);
        for part in &self.parts {
            blob.extend_from_slice(part.as_deref().ok_or(TransferError::Chunks)?);
        }
        if blob.len() != self.size {
            return Err(TransferError::Chunks);
        }
        if crc32(&blob) != self.crc {
            return Err(TransferError::Crc);
        }
        Ok(blob)
    }
}

/// What a peer does with the transfer messages it receives: it holds the newest offer's
/// assembly and answers each chunk with its ack. The commit (`Message::Resume`) is the
/// caller's.
#[derive(Default)]
pub struct Receiver {
    current: Option<Incoming>,
    /// The epochs that were committed (a late duplicate offer of one is ignored).
    last_committed: Option<u8>,
}

impl Receiver {
    /// A transfer message from the host; the acks to send back.
    pub fn handle(&mut self, message: &Message) -> Vec<Message> {
        match message {
            Message::SaveOffer {
                epoch,
                tick,
                chunks,
                size,
                crc,
            } => {
                if self.last_committed == Some(*epoch) {
                    return Vec::new();
                }
                let same = self
                    .current
                    .as_ref()
                    .is_some_and(|c| c.epoch == *epoch && c.tick == *tick);
                if !same {
                    self.current = Incoming::from_offer(*epoch, *tick, *chunks, *size, *crc).ok();
                }
                Vec::new()
            }
            Message::SaveChunk {
                epoch,
                index,
                crc,
                data,
            } => {
                let Some(current) = self.current.as_mut() else {
                    return Vec::new();
                };
                match current.accept(*epoch, *index, *crc, data) {
                    Some(index) => vec![Message::SaveAck {
                        epoch: *epoch,
                        index,
                    }],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The assembly in progress.
    pub fn incoming(&self) -> Option<&Incoming> {
        self.current.as_ref()
    }

    /// The verified blob of `epoch`, once whole; the receiver forgets it (and ignores a late
    /// duplicate offer of that epoch).
    pub fn commit(&mut self, epoch: u8) -> Result<(u64, Vec<u8>), TransferError> {
        let current = self.current.as_ref().ok_or(TransferError::Chunks)?;
        if current.epoch != epoch || !current.complete() {
            return Err(TransferError::Chunks);
        }
        let blob = current.finish()?;
        let tick = current.tick;
        self.current = None;
        self.last_committed = Some(epoch);
        Ok((tick, blob))
    }

    /// Drop the assembly (the host aborted the transfer).
    pub fn abort(&mut self, epoch: u8) {
        if self.current.as_ref().is_some_and(|c| c.epoch == epoch) {
            self.current = None;
        }
    }
}

/// The host's side of one checkpoint: the blob offered to several peers, each with its own
/// window, committed only when every target holds the whole blob.
pub struct Checkpoint {
    epoch: u8,
    tick: u64,
    targets: BTreeMap<u16, Outgoing>,
    started: Option<u64>,
}

impl Checkpoint {
    /// A checkpoint of `blob` (the world at `tick`) for `targets`, starting `epoch`.
    pub fn new(
        epoch: u8,
        tick: u64,
        blob: Vec<u8>,
        targets: &[u16],
    ) -> Result<Self, TransferError> {
        let crc = crc32(&blob);
        let blob = Arc::new(blob);
        let mut map = BTreeMap::new();
        for target in targets {
            map.insert(*target, Outgoing::new(epoch, tick, Arc::clone(&blob), crc)?);
        }
        Ok(Checkpoint {
            epoch,
            tick,
            targets: map,
            started: None,
        })
    }

    pub fn epoch(&self) -> u8 {
        self.epoch
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// The datagrams due at `step`, by target.
    pub fn pump(&mut self, step: u64) -> Vec<(u16, Message)> {
        self.started.get_or_insert(step);
        let mut out = Vec::new();
        for (target, transfer) in &mut self.targets {
            for message in transfer.pump(step) {
                out.push((*target, message));
            }
        }
        out
    }

    /// A target's ack.
    pub fn ack(&mut self, from: u16, epoch: u8, index: u32) {
        if let Some(transfer) = self.targets.get_mut(&from) {
            transfer.ack(epoch, index);
        }
    }

    /// Whether every target holds the whole blob (the host may commit).
    pub fn all_done(&self) -> bool {
        self.targets.values().all(Outgoing::done)
    }

    /// The targets, and the fraction of chunks acked over all of them, 0..=100.
    pub fn percent(&self) -> u32 {
        let (mut acked, mut total) = (0usize, 0usize);
        for t in self.targets.values() {
            let (a, n) = t.progress();
            acked += a;
            total += n;
        }
        if total == 0 {
            return 100;
        }
        u32::try_from(acked * 100 / total).unwrap_or(100)
    }

    /// The targets' player numbers.
    pub fn targets(&self) -> Vec<u16> {
        self.targets.keys().copied().collect()
    }

    /// The step the first pump ran at.
    pub fn started(&self) -> Option<u64> {
        self.started
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn blob(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    /// A transfer over a link that drops every third datagram completes, byte-exact.
    #[test]
    fn a_blob_survives_a_lossy_link() {
        let data = blob(MAX_SAVE_CHUNK * 700 + 123);
        let crc = crc32(&data);
        let mut out = Outgoing::new(3, 77, Arc::new(data.clone()), crc).expect("offer");
        let mut rx = Receiver::default();
        let mut counter = 0u32;
        for step in 0..4000 {
            let mut acks = Vec::new();
            for message in out.pump(step) {
                counter += 1;
                if counter.is_multiple_of(3) {
                    continue;
                }
                acks.extend(rx.handle(&message));
            }
            for ack in acks {
                counter += 1;
                if counter.is_multiple_of(3) {
                    continue;
                }
                if let Message::SaveAck { epoch, index } = ack {
                    out.ack(epoch, index);
                }
            }
            if out.done() {
                break;
            }
        }
        assert!(out.done(), "progress {:?}", out.progress());
        let (tick, got) = rx.commit(3).expect("whole");
        assert_eq!((tick, got), (77, data));
    }

    #[test]
    fn a_hostile_offer_is_refused_before_it_allocates() {
        assert_eq!(
            Incoming::from_offer(1, 0, 1, 0, 0).err(),
            Some(TransferError::Size)
        );
        assert_eq!(
            Incoming::from_offer(1, 0, 1, u32::MAX, 0).err(),
            Some(TransferError::Size)
        );
        // A count that does not fit the size.
        assert_eq!(
            Incoming::from_offer(1, 0, 5, 1024, 0).err(),
            Some(TransferError::Chunks)
        );
        // A chunk of the wrong length, the wrong epoch or the wrong CRC is not acked.
        let data = blob(2000);
        let mut inc = Incoming::from_offer(1, 9, 2, 2000, crc32(&data)).expect("offer");
        let first = data.get(..MAX_SAVE_CHUNK).expect("first");
        assert_eq!(inc.accept(2, 0, crc32(first), first), None, "epoch");
        assert_eq!(inc.accept(1, 0, 1, first), None, "crc");
        let short = first.get(1..).expect("short");
        assert_eq!(inc.accept(1, 0, crc32(short), short), None, "length");
        assert_eq!(inc.accept(1, 9, 0, &[]), None, "index");
        assert_eq!(inc.accept(1, 0, crc32(first), first), Some(0));
    }

    #[test]
    fn a_damaged_blob_is_refused_at_the_end() {
        let data = blob(3000);
        let mut inc = Incoming::from_offer(1, 9, 3, 3000, crc32(&data) ^ 1).expect("offer");
        for (i, part) in data.chunks(MAX_SAVE_CHUNK).enumerate() {
            assert!(inc.accept(1, i as u32, crc32(part), part).is_some());
        }
        assert!(inc.complete());
        assert_eq!(inc.finish().err(), Some(TransferError::Crc));
    }
}
