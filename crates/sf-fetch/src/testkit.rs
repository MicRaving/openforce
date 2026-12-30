// SPDX-License-Identifier: GPL-3.0-or-later
//! `LocalServer`: a fake HTTP/1.1 server on a loopback port for tests and fixtures - the
//! std-only stand-in for a mirror. It serves in-memory files and/or a directory, honours
//! `Range`/`If-Range`/`If-None-Match`, and carries the knobs the fetch tests need (drop or
//! corrupt a body part-way, ignore `Range`, answer a status, pause until released, drip).
//!
//! Knobs that damage a body (`drop_after`, `corrupt_after`) fire **once**, on the next
//! response, then clear themselves: a caller's retry/resume can then succeed, which is the
//! point of the exercise. `pause_after` waits until [`LocalServer::release`] (or shutdown)
//! before sending more, for stable progress captures.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Largest request head read (request line + headers); beyond it the connection is dropped.
const MAX_HEAD_BYTES: usize = 64 * 1024;
/// How much body a response writes per syscall unless the drip knob says otherwise.
const WRITE_CHUNK: usize = 8 * 1024;

/// One request the server saw, for assertions about `Range`/`If-None-Match` behaviour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRecord {
    pub method: String,
    /// The request target as sent (path plus any query).
    pub path: String,
    /// Headers as (lower-cased name, value) pairs, in wire order.
    pub headers: Vec<(String, String)>,
}

impl RequestRecord {
    /// A header's value, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Inner {
    /// Files by normalised path (no leading '/'), served before the directory.
    files: BTreeMap<String, Vec<u8>>,
    serve_dir: Option<PathBuf>,
    /// path -> (status, Retry-After): answered before any file.
    status_overrides: BTreeMap<String, (u16, Option<String>)>,
    /// path -> Location.
    redirects: BTreeMap<String, String>,
    /// One-shot: close the connection after this many body bytes of the next response.
    drop_after: Option<u64>,
    /// One-shot: flip every body byte at or after this offset of the next response.
    corrupt_after: Option<u64>,
    /// Answer 200 with the whole body even to a Range request.
    ignore_range: bool,
    /// Wait (until released or shut down) once this many body bytes were sent.
    pause_after: Option<u64>,
    released: bool,
    /// Drip: write at most this many bytes, then wait this long between chunks.
    drip_chunk: Option<usize>,
    drip_delay: Duration,
    requests: Vec<RequestRecord>,
}

impl Inner {
    fn lock(mutex: &Arc<Mutex<Inner>>) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock (a panicked handler) still holds usable state; recover it rather
        // than panicking in a test server.
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The fake server. Dropping it shuts it down (including one parked in `pause_after`).
pub struct LocalServer {
    addr: SocketAddr,
    inner: Arc<Mutex<Inner>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LocalServer {
    /// Serve a directory (plus any in-memory files added later).
    pub fn serve_dir(dir: impl Into<PathBuf>) -> std::io::Result<LocalServer> {
        let inner = Inner {
            serve_dir: Some(dir.into()),
            ..Inner::default()
        };
        Self::start(inner)
    }

    /// Serve only in-memory files ([`LocalServer::add_file`]).
    pub fn in_memory() -> std::io::Result<LocalServer> {
        Self::start(Inner::default())
    }

    fn start(inner: Inner) -> std::io::Result<LocalServer> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let inner = Arc::new(Mutex::new(inner));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_inner = Arc::clone(&inner);
        let thread_shutdown = Arc::clone(&shutdown);
        let handle = std::thread::spawn(move || {
            serve_loop(listener, thread_inner, thread_shutdown);
        });
        Ok(LocalServer {
            addr,
            inner,
            shutdown,
            handle: Some(handle),
        })
    }

    /// This server's bound address.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The http URL of `path` on this server (the loopback-test policy's URLs).
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, slash_path(path))
    }

    /// Add (or replace) an in-memory file served at `path`.
    pub fn add_file(&self, path: &str, bytes: Vec<u8>) {
        let key = path.trim_start_matches('/').to_string();
        Inner::lock(&self.inner).files.insert(key, bytes);
    }

    /// Answer `status` (with an optional `Retry-After` seconds value) for `path`, before
    /// any file is consulted.
    pub fn set_status(&self, path: &str, status: u16, retry_after: Option<&str>) {
        let key = path_only(path);
        Inner::lock(&self.inner)
            .status_overrides
            .insert(key, (status, retry_after.map(str::to_string)));
    }

    /// Answer 302 with `Location: to` for `from`.
    pub fn redirect(&self, from: &str, to: &str) {
        Inner::lock(&self.inner)
            .redirects
            .insert(path_only(from), to.to_string());
    }

    /// One-shot: the next response body is cut off after `n` bytes and the connection
    /// closed, as if the mirror dropped mid-download.
    pub fn drop_after(&self, n: u64) {
        Inner::lock(&self.inner).drop_after = Some(n);
    }

    /// One-shot: every byte at or after `n` in the next response body is flipped.
    pub fn corrupt_after(&self, n: u64) {
        Inner::lock(&self.inner).corrupt_after = Some(n);
    }

    /// Whether Range requests get a plain 200 with the whole body.
    pub fn set_ignore_range(&self, ignore: bool) {
        Inner::lock(&self.inner).ignore_range = ignore;
    }

    /// Park the next response once `n` body bytes were sent, until [`LocalServer::release`]
    /// (or shutdown). For stable progress captures.
    pub fn pause_after(&self, n: u64) {
        Inner::lock(&self.inner).pause_after = Some(n);
    }

    /// Release a parked response (and never park again on this server).
    pub fn release(&self) {
        Inner::lock(&self.inner).released = true;
    }

    /// Drip bodies out `chunk` bytes at a time, `delay` between chunks.
    pub fn drip(&self, chunk: usize, delay: Duration) {
        let mut guard = Inner::lock(&self.inner);
        guard.drip_chunk = Some(chunk.max(1));
        guard.drip_delay = delay;
    }

    /// Every request seen so far, in order.
    pub fn requests(&self) -> Vec<RequestRecord> {
        Inner::lock(&self.inner).requests.clone()
    }

    /// How many requests were seen so far.
    pub fn request_count(&self) -> usize {
        Inner::lock(&self.inner).requests.len()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn slash_path(path: &str) -> String {
    if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

/// A request target's path part (no query), normalised without a leading '/'.
fn path_only(target: &str) -> String {
    let path = target
        .split('?')
        .next()
        .unwrap_or("")
        .trim_start_matches('/');
    path.to_string()
}

fn serve_loop(listener: TcpListener, inner: Arc<Mutex<Inner>>, shutdown: Arc<AtomicBool>) {
    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                // On Windows a socket accepted from a non-blocking listener inherits the
                // non-blocking mode: a request that has not arrived yet would fail `read_head`
                // with `WouldBlock`, close the connection and hand the client a reset (10053).
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                handle(stream, &inner, &shutdown);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

/// One request/response. Any failure just closes the connection: a fixture server has no
/// caller to report to.
fn handle(mut stream: TcpStream, inner: &Arc<Mutex<Inner>>, shutdown: &Arc<AtomicBool>) {
    let Some(head) = read_head(&mut stream) else {
        return;
    };
    let ParsedHead {
        method,
        target,
        headers,
    } = match parse_head(&head) {
        Some(parsed) => parsed,
        None => {
            let _ = write_response(
                &mut stream,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                &[],
                &Drip::Off,
                &BodyKnobs::default(),
                inner,
                shutdown,
            );
            return;
        }
    };
    let record = RequestRecord {
        method,
        path: target.clone(),
        headers: headers.clone(),
    };
    let path = path_only(&target);
    let header = |name: &str| -> Option<String> {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };

    // Snapshot the per-request knobs (the one-shot ones clear as they are taken).
    let (knobs, drip) = {
        let mut guard = Inner::lock(inner);
        guard.requests.push(record);
        let knobs = BodyKnobs {
            drop_after: guard.drop_after.take(),
            corrupt_after: guard.corrupt_after.take(),
            pause_after: guard.pause_after,
        };
        let drip = if let Some(chunk) = guard.drip_chunk {
            Drip::On {
                chunk,
                delay: guard.drip_delay,
            }
        } else {
            Drip::Off
        };
        let ignore_range = guard.ignore_range;
        drop(guard);
        (knobs, (drip, ignore_range))
    };
    let (drip, ignore_range) = drip;

    // Status override, then redirect, then the file.
    {
        let guard = Inner::lock(inner);
        if let Some((status, retry_after)) = guard.status_overrides.get(&path) {
            let mut head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Length: 0\r\nConnection: close\r\n",
                reason(*status)
            );
            if let Some(retry_after) = retry_after {
                head.push_str(&format!("Retry-After: {retry_after}\r\n"));
            }
            head.push_str("\r\n");
            drop(guard);
            let _ = write_response(&mut stream, &head, &[], &drip, &knobs, inner, shutdown);
            return;
        }
        if let Some(location) = guard.redirects.get(&path) {
            let head = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            drop(guard);
            let _ = write_response(&mut stream, &head, &[], &drip, &knobs, inner, shutdown);
            return;
        }
    }
    let Some(data) = lookup(inner, &path) else {
        let _ = write_response(
            &mut stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            &[],
            &drip,
            &knobs,
            inner,
            shutdown,
        );
        return;
    };
    let etag = format!("\"test-{}\"", data.len());
    if header("if-none-match").as_deref() == Some(etag.as_str()) {
        let head = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n";
        let _ = write_response(&mut stream, head, &[], &drip, &knobs, inner, shutdown);
        return;
    }
    let len = data.len() as u64;
    let range = if ignore_range { None } else { header("range") };
    let if_range_ok = match header("if-range") {
        None => true,
        Some(value) => value == etag,
    };
    let parsed_range = if if_range_ok {
        range.as_deref().and_then(|v| parse_range(v, len))
    } else {
        None
    };
    match parsed_range {
        Some((start, end)) => {
            let segment = slice(&data, start, end).to_vec();
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{len}\r\nETag: {etag}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                segment.len()
            );
            let _ = write_response(&mut stream, &head, &segment, &drip, &knobs, inner, shutdown);
        }
        None if range.is_some() && if_range_ok => {
            let head = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = write_response(&mut stream, &head, &[], &drip, &knobs, inner, shutdown);
        }
        None => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nETag: {etag}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
            );
            let _ = write_response(&mut stream, &head, &data, &drip, &knobs, inner, shutdown);
        }
    }
}

/// Read until the end of the request head (bounded), returning it as text.
fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_HEAD_BYTES {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(chunk.get(..n)?);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

/// A parsed request head: method, target, and (lower-cased name, value) headers.
struct ParsedHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

/// Parse the request line and headers of a head.
fn parse_head(head: &str) -> Option<ParsedHead> {
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Some(ParsedHead {
        method,
        target,
        headers,
    })
}

/// The bytes for a path: memory first, then the served directory (no traversal out of it).
fn lookup(inner: &Arc<Mutex<Inner>>, path: &str) -> Option<Vec<u8>> {
    let (memory, dir) = {
        let guard = Inner::lock(inner);
        (guard.files.get(path).cloned(), guard.serve_dir.clone())
    };
    if let Some(bytes) = memory {
        return Some(bytes);
    }
    let dir = dir?;
    if path.split('/').any(|part| part == ".." || part.is_empty()) {
        return None;
    }
    std::fs::read(dir.join(path)).ok()
}

/// Parse `bytes=a-b`, `bytes=a-`, `bytes=-b` against a body length: (start, end inclusive).
fn parse_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (start_text, end_text) = spec.split_once('-')?;
    if len == 0 {
        return None;
    }
    let last = len - 1;
    if start_text.is_empty() {
        let suffix: u64 = end_text.trim().parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((len.saturating_sub(suffix), last));
    }
    let start: u64 = start_text.trim().parse().ok()?;
    if start >= len {
        return None;
    }
    let end = if end_text.trim().is_empty() {
        last
    } else {
        end_text.trim().parse::<u64>().ok()?.min(last)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

fn slice(data: &[u8], start: u64, end: u64) -> &[u8] {
    let from = start as usize;
    let to = (end as usize).saturating_add(1).min(data.len());
    if from >= to {
        &[]
    } else {
        data.get(from..to).unwrap_or(&[])
    }
}

#[derive(Clone, Copy, Default)]
struct BodyKnobs {
    drop_after: Option<u64>,
    corrupt_after: Option<u64>,
    pause_after: Option<u64>,
}

#[derive(Clone, Copy)]
enum Drip {
    Off,
    On { chunk: usize, delay: Duration },
}

/// Write a head plus body, applying the drip / pause / corrupt / drop knobs to the body.
fn write_response(
    stream: &mut TcpStream,
    head: &str,
    body: &[u8],
    drip: &Drip,
    knobs: &BodyKnobs,
    inner: &Arc<Mutex<Inner>>,
    shutdown: &Arc<AtomicBool>,
) -> std::io::Result<()> {
    stream.write_all(head.as_bytes())?;
    let chunk_size = match drip {
        Drip::On { chunk, .. } => (*chunk).max(1),
        Drip::Off => WRITE_CHUNK,
    };
    let mut written: u64 = 0;
    let mut offset = 0usize;
    while offset < body.len() {
        if shutdown.load(Ordering::Acquire) {
            return Ok(());
        }
        // Pause once, when the pause point is reached, until released.
        if let Some(pause_at) = knobs.pause_after {
            if written >= pause_at && !Inner::lock(inner).released {
                loop {
                    if shutdown.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if Inner::lock(inner).released {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        if let Some(drop_at) = knobs.drop_after {
            if written >= drop_at {
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
        }
        let mut end = (offset + chunk_size).min(body.len());
        if let Some(drop_at) = knobs.drop_after {
            let allowed = drop_at.saturating_sub(written) as usize;
            end = end.min(offset + allowed);
        }
        if end <= offset {
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
        let mut piece: Vec<u8> = body.get(offset..end).unwrap_or(&[]).to_vec();
        if let Some(corrupt_at) = knobs.corrupt_after {
            for i in 0..piece.len() {
                let at = written + i as u64;
                if at >= corrupt_at {
                    if let Some(byte) = piece.get_mut(i) {
                        *byte ^= 0xff;
                    }
                }
            }
        }
        stream.write_all(&piece)?;
        written = written.saturating_add(piece.len() as u64);
        offset = end;
        if let Drip::On { delay, .. } = drip {
            std::thread::sleep(*delay);
        }
    }
    // A drop scheduled exactly at the end still closes without the tail being read as whole.
    if let Some(drop_at) = knobs.drop_after {
        if written >= drop_at && (body.len() as u64) > drop_at {
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
    stream.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        404 => "Not Found",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}
