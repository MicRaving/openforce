// SPDX-License-Identifier: GPL-3.0-or-later
//! The transport surface the mod repository code drives: a bounded conditional `get` for
//! small documents (the index, the root chain), and a resumable, verified `download` to a
//! `.part` file for release assets. The real client is `crate::UreqFetch` (feature `net`);
//! tests drive the same calls against `crate::testkit::LocalServer`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::error::FetchError;
use crate::policy::{Expect, Progress};

/// A cancellation flag a download polls between chunks. Clone it into a worker or a UI
/// callback; setting it stops the download with [`FetchError::Cancelled`] and keeps the
/// `.part` file, so a later call resumes where this one stopped.
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    /// A fresh, unset token.
    pub fn new() -> CancelToken {
        CancelToken::default()
    }

    /// Ask every download holding this token to stop at the next chunk.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    /// Whether cancellation has been asked for.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

/// A downloaded small document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GetResponse {
    pub body: Vec<u8>,
    /// The server's `ETag`, to send back as `If-None-Match` next time.
    pub etag: Option<String>,
    /// The URL after any redirects (for messages naming the host that served it).
    pub final_url: String,
}

/// The outcome of a conditional `get`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GetOutcome {
    /// Fresh bytes (200).
    Downloaded(GetResponse),
    /// The server answered 304: the caller's copy is still current.
    NotModified { etag: Option<String> },
}

/// What a finished download left behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadOutcome {
    /// The `.part` file (the caller renames it to its cache name after its own checks).
    pub dest: PathBuf,
    /// Total bytes in the file.
    pub total_bytes: u64,
    /// Bytes already present when this call resumed (0 for a fresh download).
    pub resumed_from: u64,
    /// Whether this call threw away a previous partial body and started over (a 200 answer
    /// to a Range request, or a part that could not be the expected file).
    pub restarted: bool,
    /// The SHA-256 of the finished file, lower-case hex (always computed).
    pub sha256: String,
    /// The server's `ETag`, if it sent one.
    pub etag: Option<String>,
}

/// The network, as the repository code needs it. Object-safe and `Send + Sync`: one client
/// is shared by the setup's worker threads.
pub trait Fetch: Send + Sync {
    /// Download a small document, refusing a body over `max_bytes`. When `etag` is given it
    /// goes out as `If-None-Match`, and a 304 comes back as
    /// [`GetOutcome::NotModified`]. Redirects are followed within the policy, every hop
    /// re-checked against it.
    fn get(&self, url: &str, etag: Option<&str>, max_bytes: u64) -> Result<GetOutcome, FetchError>;

    /// Download `url` into the `.part` file `dest`, resuming from its current length when
    /// one is there (`Range` + `If-Range` when `etag` is given; a 200 answer restarts).
    ///
    /// `expect` bounds and verifies the result: a body longer than the expected size is
    /// refused mid-stream, and a finished file whose SHA-256 differs is deleted and reported
    /// as [`FetchError::HashMismatch`] (corrupt bytes are never resumable). A dropped
    /// connection reports [`FetchError::Incomplete`] with the partial file kept; cancelling
    /// keeps it too. `progress` is called after every chunk written.
    fn download(
        &self,
        url: &str,
        dest: &Path,
        expect: &Expect,
        etag: Option<&str>,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<DownloadOutcome, FetchError>;
}
