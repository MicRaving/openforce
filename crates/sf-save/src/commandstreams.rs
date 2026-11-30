// SPDX-License-Identifier: GPL-3.0-or-later
//! The platform dump's `0x816` chunk: the local database client's three **command streams**.
//!
//! The chunk is written by `0x00661370` and read by `0x00661250` (SAVE-01-10's "world tables"
//! row; Q2). Both walk one object: a database client (`CNetDBClientLocal`, `CNetDbClientLANHost`,
//! `CNetDbClientINTHost` - the three constructors at `0x00602D90`, `0x00603FC0`, `0x00605CB0`
//! call `0x00661110`) that owns three [`CUtlMemoryStream`]s at `+0x3C`, `+0x4003C` and
//! `+0x5003C`. The client's constructor `0x00661110` sizes them **65,536 / 262,144 / 262,144**
//! bytes; a dump's capacities are whatever the writing client's were (`0x007A2020` reads the
//! capacity from the file and stores it in the stream), which is how the addon dumps carry
//! 10,240 / 65,536 / 65,536 - the capacities are framing, not a rule the map decides.
//!
//! ```text
//! three times:
//!   u32   capacity        the stream's buffer size
//!   u8[capacity]          the buffer as it stood when the dump was taken
//!   u32   end             bytes written into the buffer (`end - begin`)
//!   u32   position        the read cursor (`position - begin`)
//!   u32   counter         a wrap/drop counter the stream keeps
//! ```
//!
//! The *content* is the database client's command queue - `dI`-tagged packets (tag `0x4964`,
//! DATA-01-13) that the client had recorded: on Greyfell's start save the first stream begins
//! with the hero block's upload (`dI e9 00`), stream 1 carries the map path and the item pages,
//! and stream 2 is a nearly full ring (its `end` sits at the capacity while `position` trails
//! it). A load hands the three buffers back to the client; a save writes whatever the buffers
//! hold. Nothing in OpenForce's in-process database produces those packets, so the streams are
//! carried as data: read, typed and written back byte for byte, never regenerated.

use sf_core::error::{Error, ErrorKind, R};

/// The chunk id of the database client's command streams.
pub const COMMAND_STREAMS_CHUNK_ID: u16 = 0x816;

/// The chunk's version (`0x00661370` creates it as v1).
pub const COMMAND_STREAMS_VERSION: u16 = 1;

/// How many streams the chunk holds (`0x00661370` writes three).
pub const STREAM_COUNT: usize = 3;

/// The capacities the database client's constructor `0x00661110` gives the three streams.
pub const CLIENT_CAPACITIES: [u32; STREAM_COUNT] = [0x1_0000, 0x4_0000, 0x4_0000];

/// A ceiling on a stream's capacity: the loader's own bound for a chunk stream is 1 MiB
/// (`0x00661370`'s `CreateChunkStream(..., 0x100000)`), and every retail capacity is far below.
pub const MAX_CAPACITY: u32 = 0x10_0000;

/// One `CUtlMemoryStream` as the dump holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandStream {
    /// The buffer's size in bytes.
    pub capacity: u32,
    /// The buffer itself, exactly `capacity` bytes (the unused tail included).
    pub buffer: Vec<u8>,
    /// Bytes written: the writer's `end - begin` (`0x007A2190`).
    pub end: u32,
    /// The read cursor: the writer's `position - begin`.
    pub position: u32,
    /// The stream's wrap/drop counter.
    pub counter: u32,
}

impl CommandStream {
    /// An empty stream of `capacity` bytes, as the client's constructor `0x007A1DA0` leaves it:
    /// begin = end = position, counter 0.
    pub fn empty(capacity: u32) -> Self {
        Self {
            capacity,
            buffer: vec![0; usize::try_from(capacity).unwrap_or(0)],
            end: 0,
            position: 0,
            counter: 0,
        }
    }

    /// The bytes that were written (`buffer[..end]`).
    pub fn written(&self) -> &[u8] {
        self.buffer
            .get(..usize::try_from(self.end).unwrap_or(0))
            .unwrap_or_default()
    }

    /// Whether the stream would be written back exactly as it stands.
    pub fn same_as(&self, other: &Self) -> bool {
        self.capacity == other.capacity
            && self.end == other.end
            && self.position == other.position
            && self.counter == other.counter
            && self.buffer == other.buffer
    }
}

/// The three streams of the chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandStreams {
    pub streams: [CommandStream; STREAM_COUNT],
}

impl CommandStreams {
    /// The three empty streams a new game's database client holds (`0x00661110`'s capacities).
    pub fn start() -> Self {
        Self {
            streams: CLIENT_CAPACITIES.map(CommandStream::empty),
        }
    }

    /// Decode a `0x816` payload. The three records must consume the payload exactly; a stream
    /// whose `end` or `position` lies past its capacity is refused, not clamped.
    pub fn decode(payload: &[u8]) -> R<Self> {
        let mut at = 0usize;
        let mut out: Vec<CommandStream> = Vec::with_capacity(STREAM_COUNT);
        for index in 0..STREAM_COUNT {
            let capacity = read_u32(payload, &mut at)
                .ok_or_else(|| bad(format!("stream {index}: the capacity is cut short")))?;
            if capacity > MAX_CAPACITY {
                return Err(bad(format!(
                    "stream {index}: capacity {capacity} is past the engine's 1 MiB chunk bound"
                )));
            }
            let cap = usize::try_from(capacity).map_err(|_| bad("capacity"))?;
            let buffer = payload
                .get(at..at.checked_add(cap).ok_or_else(|| bad("capacity"))?)
                .ok_or_else(|| {
                    bad(format!(
                        "stream {index}: the {capacity}-byte buffer is cut short"
                    ))
                })?
                .to_vec();
            at += cap;
            let end = read_u32(payload, &mut at)
                .ok_or_else(|| bad(format!("stream {index}: the end word is cut short")))?;
            let position = read_u32(payload, &mut at)
                .ok_or_else(|| bad(format!("stream {index}: the position word is cut short")))?;
            let counter = read_u32(payload, &mut at)
                .ok_or_else(|| bad(format!("stream {index}: the counter word is cut short")))?;
            if end > capacity || position > capacity {
                return Err(bad(format!(
                    "stream {index}: end {end} / position {position} past capacity {capacity}"
                )));
            }
            out.push(CommandStream {
                capacity,
                buffer,
                end,
                position,
                counter,
            });
        }
        if at != payload.len() {
            return Err(bad(format!(
                "{} bytes follow the third stream",
                payload.len() - at
            )));
        }
        let streams: [CommandStream; STREAM_COUNT] =
            out.try_into().map_err(|_| bad("three streams"))?;
        Ok(Self { streams })
    }

    /// The chunk payload: the three records in order.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for s in &self.streams {
            out.extend_from_slice(&s.capacity.to_le_bytes());
            out.extend_from_slice(&s.buffer);
            out.extend_from_slice(&s.end.to_le_bytes());
            out.extend_from_slice(&s.position.to_le_bytes());
            out.extend_from_slice(&s.counter.to_le_bytes());
        }
        out
    }

    /// Whether `payload` already is this model written out: an unchanged resave writes nothing.
    pub fn is_written_as(&self, payload: &[u8]) -> bool {
        self.encode() == payload
    }
}

/// Read a little-endian `u32`, advancing `at`; `None` at the end of the slice.
fn read_u32(payload: &[u8], at: &mut usize) -> Option<u32> {
    let bytes: [u8; 4] = payload.get(*at..at.checked_add(4)?)?.try_into().ok()?;
    *at += 4;
    Some(u32::from_le_bytes(bytes))
}

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Parse).context(message.into())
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

    #[test]
    fn an_empty_client_writes_the_constructors_framing() {
        let payload = CommandStreams::start().encode();
        assert_eq!(payload.len(), 65_536 + 262_144 * 2 + 3 * 16);
        let caps: Vec<u32> = (0..3)
            .zip([0usize, 4 + 65_536 + 12, 4 + 65_536 + 12 + 4 + 262_144 + 12])
            .map(|(_, at)| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap()))
            .collect();
        assert_eq!(caps, vec![65_536, 262_144, 262_144]);
        // Every stream is empty: begin = end = position, counter 0.
        let at = 4 + 65_536;
        let words: Vec<u32> = (0..3)
            .map(|i| u32::from_le_bytes(payload[at + 4 * i..at + 4 * i + 4].try_into().unwrap()))
            .collect();
        assert_eq!(words, vec![0, 0, 0]);
        let back = CommandStreams::decode(&payload).unwrap();
        assert_eq!(back, CommandStreams::start());
        assert!(back.is_written_as(&payload));
    }

    #[test]
    fn a_recorded_stream_round_trips_and_keeps_its_ring_words() {
        let mut s = CommandStreams::start();
        s.streams[0].buffer[..3].copy_from_slice(b"dI\x01");
        s.streams[0].end = 3;
        s.streams[0].position = 3;
        s.streams[2].end = 262_144;
        s.streams[2].position = 262_000;
        s.streams[2].counter = 709;
        let payload = s.encode();
        assert_eq!(payload.len(), 65_536 + 262_144 * 2 + 3 * 16);
        let back = CommandStreams::decode(&payload).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.streams[0].written(), b"dI\x01");
        assert_eq!(back.streams[2].counter, 709);
    }

    #[test]
    fn a_short_or_overlong_payload_is_refused() {
        let payload = CommandStreams::start().encode();
        assert!(CommandStreams::decode(&payload[..payload.len() - 1]).is_err());
        let mut longer = payload.clone();
        longer.push(0);
        assert!(CommandStreams::decode(&longer).is_err());
        let mut past = payload;
        // The first stream's end word sits right after its buffer.
        let at = 4 + 65_536;
        past[at..at + 4].copy_from_slice(&65_537u32.to_le_bytes());
        assert!(CommandStreams::decode(&past).is_err());
    }
}
