// SPDX-License-Identifier: GPL-3.0-or-later
//! A small ZIP reader: the central directory (with the ZIP64 records a large pack needs), stored,
//! deflated and zstd members, read from the file without loading it whole. It serves the setup's
//! mod packs, the packaging tool's pinned tool download, and this crate's own packs, whose ZIP
//! side (`crate::polyglot`) a ZIP reader finds behind the OFPACK prefix.
//!
//! Only what those archives use is read: a member compressed another way (bzip2, LZMA, an
//! encrypted member) is refused by name, never guessed at.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use sf_core::error::{Error, ErrorKind, R};

/// The end-of-central-directory record's signature.
const EOCD: u32 = 0x0605_4b50;
/// The ZIP64 end-of-central-directory locator's signature.
const EOCD64_LOCATOR: u32 = 0x0706_4b50;
/// The ZIP64 end-of-central-directory record's signature.
const EOCD64: u32 = 0x0606_4b50;
/// A central directory entry's signature.
const CENTRAL: u32 = 0x0201_4b50;
/// A local file header's signature.
const LOCAL: u32 = 0x0403_4b50;
/// The most members a pack may list (a bound before allocating; real packs hold thousands).
const MAX_MEMBERS: usize = 1_000_000;
/// The largest member this reader inflates into memory (a texture or a music track is far below).
const MAX_MEMBER: u64 = 1 << 31;

/// One member of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// The stored name, `/`-separated.
    pub name: String,
    /// 0 stored, 8 deflated, 93 zstd; anything else is refused when read.
    pub method: u16,
    pub compressed: u64,
    pub size: u64,
    /// Where the member's local header starts.
    pub offset: u64,
    /// The general-purpose flags (bit 0: encrypted).
    pub flags: u16,
}

impl Member {
    /// Whether the member is a folder entry.
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

/// An opened archive: its members, in central-directory order.
pub struct Zip {
    file: File,
    pub members: Vec<Member>,
}

fn bad(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Parse).context(text.into())
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

impl Zip {
    /// Open `path` and read its central directory.
    pub fn open(path: &Path) -> R<Zip> {
        let mut file = File::open(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("open {}", path.display()))
                .context(e.to_string())
        })?;
        let len = file
            .metadata()
            .map_err(|e| Error::new(ErrorKind::Io).context(e.to_string()))?
            .len();
        // The end record sits in the last 22 + 65,535 bytes (the comment's largest size).
        let tail_len = len.min(22 + 65_535);
        let tail_start = len - tail_len;
        let tail = read_at(&mut file, tail_start, tail_len)?;
        let eocd = (0..tail.len().saturating_sub(21))
            .rev()
            .find(|&at| u32_at(&tail, at) == Some(EOCD))
            .ok_or_else(|| bad("not a ZIP archive (no end-of-central-directory record)"))?;
        let mut count = u64::from(u16_at(&tail, eocd + 10).unwrap_or(0));
        let mut cd_size = u64::from(u32_at(&tail, eocd + 12).unwrap_or(0));
        let mut cd_offset = u64::from(u32_at(&tail, eocd + 16).unwrap_or(0));
        // ZIP64: the locator sits right before the end record and points at the 64-bit record.
        if eocd >= 20 && u32_at(&tail, eocd - 20) == Some(EOCD64_LOCATOR) {
            let record_at = u64_at(&tail, eocd - 20 + 8).unwrap_or(0);
            let record = read_at(&mut file, record_at, 56)?;
            if u32_at(&record, 0) == Some(EOCD64) {
                count = u64_at(&record, 32).unwrap_or(count);
                cd_size = u64_at(&record, 40).unwrap_or(cd_size);
                cd_offset = u64_at(&record, 48).unwrap_or(cd_offset);
            }
        }
        if count as usize > MAX_MEMBERS || cd_offset.saturating_add(cd_size) > len {
            return Err(bad(format!(
                "the central directory is out of bounds ({count} members, {cd_size} bytes at {cd_offset})"
            )));
        }
        let cd = read_at(&mut file, cd_offset, cd_size)?;
        let mut members = Vec::with_capacity(count as usize);
        let mut at = 0usize;
        while at + 46 <= cd.len() && u32_at(&cd, at) == Some(CENTRAL) {
            let flags = u16_at(&cd, at + 8).unwrap_or(0);
            let method = u16_at(&cd, at + 10).unwrap_or(0);
            let mut compressed = u64::from(u32_at(&cd, at + 20).unwrap_or(0));
            let mut size = u64::from(u32_at(&cd, at + 24).unwrap_or(0));
            let name_len = usize::from(u16_at(&cd, at + 28).unwrap_or(0));
            let extra_len = usize::from(u16_at(&cd, at + 30).unwrap_or(0));
            let comment_len = usize::from(u16_at(&cd, at + 32).unwrap_or(0));
            let mut offset = u64::from(u32_at(&cd, at + 42).unwrap_or(0));
            let name_bytes = cd
                .get(at + 46..at + 46 + name_len)
                .ok_or_else(|| bad("a member name runs past the central directory"))?;
            // Bit 11 marks UTF-8; older packs use the DOS code page, which is ASCII for the
            // names a game mod carries.
            let name = String::from_utf8_lossy(name_bytes).replace('\\', "/");
            let extra = cd
                .get(at + 46 + name_len..at + 46 + name_len + extra_len)
                .unwrap_or(&[]);
            // The ZIP64 extra field carries the values whose 32-bit slot is saturated, in order.
            let mut e = 0usize;
            while e + 4 <= extra.len() {
                let id = u16_at(extra, e).unwrap_or(0);
                let data_len = usize::from(u16_at(extra, e + 2).unwrap_or(0));
                if id == 0x0001 {
                    let mut p = e + 4;
                    if size == u64::from(u32::MAX) {
                        size = u64_at(extra, p).unwrap_or(size);
                        p += 8;
                    }
                    if compressed == u64::from(u32::MAX) {
                        compressed = u64_at(extra, p).unwrap_or(compressed);
                        p += 8;
                    }
                    if offset == u64::from(u32::MAX) {
                        offset = u64_at(extra, p).unwrap_or(offset);
                    }
                }
                e += 4 + data_len;
            }
            members.push(Member {
                name,
                method,
                compressed,
                size,
                offset,
                flags,
            });
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Zip { file, members })
    }

    /// The bytes of `member`, inflated.
    pub fn read(&mut self, member: &Member) -> R<Vec<u8>> {
        if member.flags & 1 != 0 {
            return Err(
                Error::new(ErrorKind::Unsupported).context(format!("{} is encrypted", member.name))
            );
        }
        if member.size > MAX_MEMBER || member.compressed > MAX_MEMBER {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "{} is larger than this reader inflates ({} bytes)",
                member.name, member.size
            )));
        }
        let header = read_at(&mut self.file, member.offset, 30)?;
        if u32_at(&header, 0) != Some(LOCAL) {
            return Err(bad(format!("{}: no local header", member.name)));
        }
        let name_len = u64::from(u16_at(&header, 26).unwrap_or(0));
        let extra_len = u64::from(u16_at(&header, 28).unwrap_or(0));
        let data_at = member.offset + 30 + name_len + extra_len;
        let raw = read_at(&mut self.file, data_at, member.compressed)?;
        match member.method {
            0 => Ok(raw),
            8 => {
                let mut out = Vec::with_capacity(member.size as usize);
                flate2::read::DeflateDecoder::new(raw.as_slice())
                    .read_to_end(&mut out)
                    .map_err(|e| bad(format!("{}: inflate: {e}", member.name)))?;
                Ok(out)
            }
            93 => {
                // One zstd frame, decompressed into the member's recorded size (bounded above
                // by MAX_MEMBER): a frame that disagrees is corrupt, never a guess.
                let cap = usize::try_from(member.size).map_err(|_| {
                    bad(format!(
                        "{}: size {} is not a memory size",
                        member.name, member.size
                    ))
                })?;
                let out = zstd::bulk::decompress(&raw, cap)
                    .map_err(|e| bad(format!("{}: zstd: {e}", member.name)))?;
                if out.len() as u64 != member.size {
                    return Err(bad(format!(
                        "{}: {} bytes inflated, {} recorded",
                        member.name,
                        out.len(),
                        member.size
                    )));
                }
                Ok(out)
            }
            other => Err(Error::new(ErrorKind::Unsupported).context(format!(
                "{}: compression method {other} is not read (stored, deflate and zstd are)",
                member.name
            ))),
        }
    }
}

fn read_at(file: &mut File, at: u64, len: u64) -> R<Vec<u8>> {
    if len > MAX_MEMBER {
        return Err(bad(format!(
            "a {len}-byte read is past this reader's bound"
        )));
    }
    file.seek(SeekFrom::Start(at))
        .map_err(|e| Error::new(ErrorKind::Io).context(e.to_string()))?;
    let mut out = vec![0u8; len as usize];
    file.read_exact(&mut out)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("read {len} bytes at {at}: {e}")))?;
    Ok(out)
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
    use std::io::Write;

    /// A two-member archive written by hand: one stored, one deflated.
    fn fixture(path: &Path) {
        let stored = b"hello stored".to_vec();
        let plain = b"deflate me deflate me deflate me".to_vec();
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&plain).unwrap();
        let deflated = enc.finish().unwrap();
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, method, data, size) in [
            ("texture/a.dds", 0u16, &stored, stored.len()),
            ("Mod/sound/music/b.wav", 8u16, &deflated, plain.len()),
        ] {
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(size as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            central.extend_from_slice(&CENTRAL.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(size as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn a_stored_and_a_deflated_member_read_back() {
        let dir = std::env::temp_dir().join(format!("openforce-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pack.zip");
        fixture(&path);
        let mut zip = Zip::open(&path).unwrap();
        assert_eq!(zip.members.len(), 2);
        let members = zip.members.clone();
        assert_eq!(zip.read(&members[0]).unwrap(), b"hello stored");
        assert_eq!(
            zip.read(&members[1]).unwrap(),
            b"deflate me deflate me deflate me"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_zip_is_refused() {
        let dir = std::env::temp_dir().join(format!("openforce-nozip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pack.zip");
        std::fs::write(&path, b"MASSIVE PAKFILE V 4.0").unwrap();
        assert!(Zip::open(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
