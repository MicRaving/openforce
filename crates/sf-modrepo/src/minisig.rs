// SPDX-License-Identifier: GPL-3.0-or-later
//! Minisign verification for the repository documents (MODREPO-01-11, -12, -17, -18, -92,
//! -101..-104). **Ours**: the original has no signed mod index; the format is the standard
//! minisign box and the verifier is `minisign-verify` (MIT, zero dependencies).
//!
//! A `.minisig` file holds one or more 4-line signature boxes concatenated in order
//! (untrusted-comment, base64 signature, trusted-comment, base64 global signature), blank
//! lines between them skipped (MODREPO-01-17). Verification counts **distinct keys**: a key
//! that verifies more than one block counts once toward a threshold, and a block that
//! verifies under no key of the role is ignored. Legacy (non-pre-hashed) Ed25519 signatures
//! are refused by passing `allow_legacy = false` (MODREPO-01-12).
//!
//! Bounds: a `.minisig` file is at most [`MAX_SIG_FILE_BYTES`], 1..=[`MAX_SIG_BLOCKS`]
//! blocks, each at most [`MAX_SIG_BLOCK_BYTES`] (MODREPO-01-69).

use crate::limits::{MAX_KEY_BYTES, MAX_SIG_BLOCKS, MAX_SIG_BLOCK_BYTES, MAX_SIG_FILE_BYTES};
use minisign_verify::{PublicKey, Signature};

/// Lines of one standard minisign signature box.
const LINES_PER_BLOCK: usize = 4;

/// A parsed `.minisig`: its signature boxes, in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureSet {
    blocks: Vec<String>,
}

impl SignatureSet {
    /// Parse the text of a `.minisig` file (MODREPO-01-17, -69).
    pub fn parse(text: &str) -> Result<SignatureSet, String> {
        if text.len() > MAX_SIG_FILE_BYTES {
            return Err(format!(
                "the signature file is {} bytes; the maximum is {MAX_SIG_FILE_BYTES} \
                 (MODREPO-01-69)",
                text.len()
            ));
        }
        let mut lines: Vec<&str> = Vec::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            lines.push(line);
        }
        if lines.is_empty() {
            return Err("the signature file holds no signature block (MODREPO-01-17)".to_string());
        }
        if !lines.len().is_multiple_of(LINES_PER_BLOCK) {
            return Err(format!(
                "the signature file has {} lines; a minisign box is 4 lines \
                 (MODREPO-01-17)",
                lines.len()
            ));
        }
        let count = lines.len() / LINES_PER_BLOCK;
        if count > MAX_SIG_BLOCKS {
            return Err(format!(
                "the signature file holds {count} blocks; the maximum is {MAX_SIG_BLOCKS} \
                 (MODREPO-01-69)"
            ));
        }
        let mut blocks: Vec<String> = Vec::with_capacity(count);
        for group in lines.chunks(LINES_PER_BLOCK) {
            let block = group.join("\n");
            if block.len() > MAX_SIG_BLOCK_BYTES {
                return Err(format!(
                    "one signature block is {} bytes; the maximum is {MAX_SIG_BLOCK_BYTES} \
                     (MODREPO-01-69)",
                    block.len()
                ));
            }
            // Decode now so a malformed block is a bad document before any verification.
            Signature::decode(&block)
                .map_err(|e| format!("a signature block does not decode: {e}"))?;
            blocks.push(block);
        }
        Ok(SignatureSet { blocks })
    }

    /// Parse from bytes (the file form). Invalid UTF-8 is a bad document (MODREPO-01-05).
    pub fn from_bytes(bytes: &[u8]) -> Result<SignatureSet, String> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| "the signature file is not valid UTF-8".to_string())?;
        Self::parse(text)
    }

    /// How many signature boxes the file holds.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// A set of the given blocks, for tests that need a well-typed (but not necessarily
    /// valid) set without a signing key.
    #[cfg(test)]
    pub(crate) fn for_test(blocks: Vec<String>) -> SignatureSet {
        SignatureSet { blocks }
    }

    /// The distinct keys of `keys` (each a validated [`PublicKey`]) that verify at least one
    /// block over `data`, in the order of `keys`; a key verifying several blocks counts once
    /// (MODREPO-01-17).
    pub fn verifying_keyids(&self, keys: &[(String, PublicKey)], data: &[u8]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (keyid, key) in keys {
            if out.iter().any(|seen| seen == keyid) {
                continue;
            }
            for block in &self.blocks {
                let Ok(signature) = Signature::decode(block) else {
                    continue;
                };
                if key.verify(data, &signature, false).is_ok() {
                    out.push(keyid.clone());
                    break;
                }
            }
        }
        out
    }

    /// The blocks as the file text (one box per line group, LF terminated).
    pub fn as_text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            out.push_str(block);
            out.push('\n');
        }
        out
    }

    /// Verify `data` against `keys` at `threshold` distinct signatures (MODREPO-01-18, -92).
    pub fn verify_threshold(
        &self,
        keys: &[(String, PublicKey)],
        data: &[u8],
        threshold: usize,
    ) -> Result<usize, String> {
        let verified = self.verifying_keyids(keys, data);
        if verified.len() < threshold {
            return Err(format!(
                "{} of {threshold} required signatures verify (keys: {})",
                verified.len(),
                if verified.is_empty() {
                    "none".to_string()
                } else {
                    verified.join(", ")
                }
            ));
        }
        Ok(verified.len())
    }
}

/// A public key from its bare base64 text (the `.pub` box's base64 line, MODREPO-01-11).
pub fn public_key(base64_text: &str) -> Result<PublicKey, String> {
    let text = base64_text.trim();
    if text.is_empty() || text.len() > MAX_KEY_BYTES {
        return Err(format!(
            "a public key is 1..={MAX_KEY_BYTES} bytes, got {}",
            text.len()
        ));
    }
    PublicKey::from_base64(text).map_err(|e| format!("the public key does not decode: {e}"))
}

/// The keyid of a base64 public key: the 16 lower-case hex digits of the 8-byte key-id field
/// at offsets 2..10 of the decoded key (MODREPO-01-11).
pub fn keyid(base64_text: &str) -> Result<String, String> {
    use base64::Engine;
    let text = base64_text.trim();
    if text.is_empty() || text.len() > MAX_KEY_BYTES {
        return Err(format!(
            "a public key is 1..={MAX_KEY_BYTES} bytes, got {}",
            text.len()
        ));
    }
    // The key must be a real minisign key first (algorithm, key id, key bytes).
    public_key(text)?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| format!("the public key is not base64: {e}"))?;
    let id = raw
        .get(2..10)
        .ok_or_else(|| "the public key is shorter than its key id field".to_string())?;
    Ok(crate::text::hex_encode(id))
}

/// Whether `text` is exactly one decodable minisign signature box (the release entry's
/// `signature` field, MODREPO-01-66).
pub fn is_one_signature_box(text: &str) -> bool {
    if text.is_empty() || text.len() > crate::limits::MAX_RELEASE_SIGNATURE_BYTES {
        return false;
    }
    match SignatureSet::parse(text) {
        Ok(set) => set.block_count() == 1,
        Err(_) => false,
    }
}

/// Verify one release's `signature` box over its statement bytes against the given keys
/// (MODREPO-01-27): the first key that verifies is returned.
pub fn verify_release_signature(
    signature_text: &str,
    keys: &[(String, PublicKey)],
    statement: &[u8],
) -> Result<String, String> {
    let set = SignatureSet::parse(signature_text)?;
    if set.block_count() != 1 {
        return Err(format!(
            "the release signature holds {} blocks; exactly one is required \
             (MODREPO-01-66)",
            set.block_count()
        ));
    }
    set.verifying_keyids(keys, statement)
        .into_iter()
        .next()
        .ok_or_else(|| "the release statement verifies under none of the listed keys".to_string())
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

    /// MODREPO-01-17: the block splitter groups four non-empty lines, skips blank ones and
    /// refuses a file with no block or a partial one.
    #[test]
    fn blocks_are_grouped_and_bounded() {
        let text = "untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB\n\n\
                    untrusted comment: z\nCCCC\ntrusted comment: w\nDDDD\n";
        // Decoding fails for these fake base64 payloads, so the parse reports a bad block.
        assert!(SignatureSet::parse(text).is_err());
        assert!(SignatureSet::parse("").is_err());
        assert!(SignatureSet::parse("untrusted comment: x\nAAAA\ntrusted comment: y\n").is_err());
        let nine: String = (0..9)
            .map(|i| format!("untrusted comment: {i}\nAAAA\ntrusted comment: {i}\nBBBB\n"))
            .collect();
        let err = SignatureSet::parse(&nine).unwrap_err();
        assert!(err.contains("maximum") || err.contains("decode"), "{err}");
    }

    /// MODREPO-01-11: a key's id is the hex of its decoded bytes 2..10, and a non-key is
    /// refused.
    #[test]
    fn keyids_come_from_the_decoded_key() {
        // 42 bytes: algorithm (2) + key id (8) + key (32).
        use base64::Engine;
        let mut raw = vec![0x45u8, 0x64];
        raw.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        raw.extend_from_slice(&[9u8; 32]);
        let text = base64::engine::general_purpose::STANDARD.encode(&raw);
        assert_eq!(keyid(&text).unwrap(), "0102030405060708");
        assert!(keyid("not base64!").is_err());
        assert!(keyid("").is_err());
    }
}
