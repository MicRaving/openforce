// SPDX-License-Identifier: GPL-3.0-or-later
//! SHA-256 (FIPS 180-4) — the digest the peer-oracle parity runner pins a peer revision with.
//!
//! `docs/PARITY.md` §5 asks a comparison run to record the revision it compared against; for a
//! binary peer that revision is its **path, size and SHA-256** (`crate::parity`). The workspace
//! carries no digest crate, and this project adds a dependency only with the owner's word
//! (`AGENTS.md` section 4, "Parallel agents"), so the algorithm lives here: standard, safe, and written so that no
//! array access can panic (every read goes through `get`/`get_mut`/`zip`, never `[]`).
//!
//! Verified against the published FIPS 180-4 vectors and the empty-string digest
//! (`tests::known_vectors`), which is the positive control this instrument needs.

/// The 64 round constants: the first 32 bits of the fractional parts of the cube roots of the
/// first 64 primes (`FIPS 180-4` §4.2.2).
const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// The eight initial state words (`FIPS 180-4` §5.3.3).
const H0: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// A streaming SHA-256 state.
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    length: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: H0,
            buffer: [0u8; 64],
            buffered: 0,
            length: 0,
        }
    }

    /// Fold `bytes` into the digest.
    pub fn update(&mut self, bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        let mut rest = bytes;

        if self.buffered > 0 {
            let need = 64usize.saturating_sub(self.buffered);
            let take = need.min(rest.len());
            let end = self.buffered.saturating_add(take);
            if let (Some(dst), Some(src)) =
                (self.buffer.get_mut(self.buffered..end), rest.get(..take))
            {
                dst.copy_from_slice(src);
            }
            self.buffered = end;
            rest = rest.get(take..).unwrap_or(&[]);
            if self.buffered == 64 {
                self.compress();
                self.buffered = 0;
            }
        }

        let (blocks, tail) = rest.as_chunks::<64>();
        for block in blocks {
            self.compress_block(block);
        }
        if !tail.is_empty() {
            if let Some(dst) = self.buffer.get_mut(..tail.len()) {
                dst.copy_from_slice(tail);
            }
            self.buffered = tail.len();
        }
    }

    /// Compress the full internal block buffer.
    fn compress(&mut self) {
        let block = self.buffer;
        compress_block(&mut self.state, &block);
    }

    /// Compress one 64-byte block straight from the caller's slice.
    fn compress_block(&mut self, block: &[u8]) {
        compress_block(&mut self.state, block);
    }

    /// Finish: pad, absorb the bit length, and return the 32-byte digest.
    pub fn finish(mut self) -> [u8; 32] {
        let bit_length = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffered != 56 {
            self.update(&[0u8]);
        }
        self.update(&bit_length.to_be_bytes());

        let mut out = [0u8; 32];
        for (chunk, word) in out.chunks_mut(4).zip(self.state.iter()) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

/// The compression function: one 64-byte block into the eight state words.
fn compress_block(state: &mut [u32; 8], block: &[u8]) {
    let mut schedule = [0u32; 64];
    for i in 0..16usize {
        let base = i.saturating_mul(4);
        let mut word = 0u32;
        for j in 0..4usize {
            let byte = block.get(base.saturating_add(j)).copied().unwrap_or(0);
            word = word.wrapping_shl(8) | u32::from(byte);
        }
        if let Some(slot) = schedule.get_mut(i) {
            *slot = word;
        }
    }
    for i in 16..64usize {
        let w15 = schedule.get(i.saturating_sub(15)).copied().unwrap_or(0);
        let w2 = schedule.get(i.saturating_sub(2)).copied().unwrap_or(0);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        let w16 = schedule.get(i.saturating_sub(16)).copied().unwrap_or(0);
        let w7 = schedule.get(i.saturating_sub(7)).copied().unwrap_or(0);
        let next = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
        if let Some(slot) = schedule.get_mut(i) {
            *slot = next;
        }
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (word, constant) in schedule.iter().zip(K.iter()) {
        let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(big_s1)
            .wrapping_add(choose)
            .wrapping_add(*constant)
            .wrapping_add(*word);
        let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = big_s0.wrapping_add(majority);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    *state = [
        state.first().copied().unwrap_or(0).wrapping_add(a),
        state.get(1).copied().unwrap_or(0).wrapping_add(b),
        state.get(2).copied().unwrap_or(0).wrapping_add(c),
        state.get(3).copied().unwrap_or(0).wrapping_add(d),
        state.get(4).copied().unwrap_or(0).wrapping_add(e),
        state.get(5).copied().unwrap_or(0).wrapping_add(f),
        state.get(6).copied().unwrap_or(0).wrapping_add(g),
        state.get(7).copied().unwrap_or(0).wrapping_add(h),
    ];
}

/// The lowercase hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finish())
}

/// Lowercase hex of a raw digest.
pub fn hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 0x0F), 16).unwrap_or('0'));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The published vectors are the positive control: this digest decides whether a peer
    /// binary is the revision a parity report names, so it must be right, not merely stable.
    #[test]
    fn known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    /// The streaming path must agree with the one-shot path across the block boundary: a file
    /// hash is read in pieces, and a chunk-boundary bug would pin the wrong revision.
    #[test]
    fn streaming_matches_one_shot_across_the_block_boundary() {
        let data: Vec<u8> = (0..500u32)
            .map(|i| (i.wrapping_mul(31) & 0xFF) as u8)
            .collect();
        let expected = sha256_hex(&data);
        for piece in [1usize, 63, 64, 65, 127, 128, 129, 300] {
            let mut hasher = Sha256::new();
            for chunk in data.chunks(piece) {
                hasher.update(chunk);
            }
            assert_eq!(hex(&hasher.finish()), expected, "piece size {piece}");
        }
    }

    /// A famous long vector (one million `a`) pins the padding path at scale.
    #[test]
    fn a_million_a() {
        let mut hasher = Sha256::new();
        let block = [b'a'; 1000];
        for _ in 0..1000 {
            hasher.update(&block);
        }
        assert_eq!(
            hex(&hasher.finish()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }
}
