// SPDX-License-Identifier: GPL-3.0-or-later
//! The live playtest driver's wire (`openforce run --serve ADDR`, `docs/TESTING.md`, "Live
//! playtest driver").
//!
//! A scenario file is a fixed list of steps read up front; a *session* is the same driver fed one
//! request at a time over a loopback socket, so a person (or a tool) plays the real game through
//! the real input path - the steps are the scenario grammar's own, the clock is the scenario
//! clock, the pictures are the window's - and looks at state and pictures between the requests.
//!
//! The wire is newline-delimited JSON, one request per line, one reply per request:
//!
//! ```text
//! {"id":1,"op":"hello","settings":["set window 1280 720","set autostart on"]}
//! {"id":2,"op":"step","line":"click button StartCampaign(OrderOfDawn)"}
//! {"id":3,"op":"steps","lines":["wait 2s","key space"]}
//! {"id":4,"op":"read","paths":["map.platform","hero.cell"]}
//! {"id":5,"op":"snapshot"}
//! {"id":6,"op":"capture","name":"after_dialog"}
//! {"id":7,"op":"report"}
//! {"id":8,"op":"quit"}
//! ```
//!
//! Every reply is `{"id","ok","detail","tick","frame","ms", ...}`. This module is the wire only
//! (parsing, the listener thread, reply envelopes, the replay recording); the driver
//! (`driver.rs`) owns what a request does to the game.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

/// The longest request line accepted (a longer one is refused and the connection dropped).
pub const MAX_LINE: usize = 1 << 20;
/// The most steps one `steps` request may carry.
pub const MAX_STEPS: usize = 2000;
/// The most paths one `read` request may carry.
pub const MAX_PATHS: usize = 500;

/// What a request asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// The run's settings (`set` lines), once, before the game boots.
    Hello(Vec<String>),
    /// One scenario line.
    Step(String),
    /// Several scenario lines; the first failure stops the list.
    Steps(Vec<String>),
    /// Probe paths.
    Read(Vec<String>),
    /// The whole probe tree.
    Snapshot,
    /// A picture of the window; the reply carries the PNG's absolute path.
    Capture(String),
    /// The log so far, the ledgers and the replay's path.
    Report,
    /// Write the report and leave.
    Quit,
}

/// One parsed request.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: Value,
    pub op: Op,
}

fn strings(value: Option<&Value>, what: &str, limit: usize) -> Result<Vec<String>, String> {
    let list = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("`{what}` must be a list of strings"))?;
    if list.len() > limit {
        return Err(format!(
            "`{what}` holds {} entries; at most {limit}",
            list.len()
        ));
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("`{what}` must hold only strings"))
        })
        .collect()
}

/// Parse one request line. On failure the error carries the request's id when it could be read, so
/// the refusal can be matched to it.
pub fn parse_request(line: &str) -> Result<Request, (Value, String)> {
    let value: Value =
        serde_json::from_str(line.trim()).map_err(|e| (Value::Null, format!("not JSON: {e}")))?;
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    let fail = |why: String| (id.clone(), why);
    let name = value
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("a request needs an `op`".into()))?;
    let op = match name {
        "hello" => Op::Hello(
            strings(
                value.get("settings").or(Some(&json!([]))),
                "settings",
                MAX_STEPS,
            )
            .map_err(fail)?,
        ),
        "step" => Op::Step(
            value
                .get("line")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("`step` needs a `line` string".into()))?
                .to_string(),
        ),
        "steps" => Op::Steps(strings(value.get("lines"), "lines", MAX_STEPS).map_err(fail)?),
        "read" => Op::Read(strings(value.get("paths"), "paths", MAX_PATHS).map_err(fail)?),
        "snapshot" => Op::Snapshot,
        "capture" => Op::Capture(
            value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("capture")
                .to_string(),
        ),
        "report" => Op::Report,
        "quit" => Op::Quit,
        other => {
            return Err(fail(format!(
                "unknown op '{other}' (hello, step, steps, read, snapshot, capture, report, quit)"
            )))
        }
    };
    Ok(Request { id, op })
}

/// The reply envelope: `{id, ok, detail, tick, frame, ms}` plus the fields of `extra` (an object).
pub fn envelope(
    id: &Value,
    ok: bool,
    detail: &str,
    tick: u64,
    frame: u64,
    ms: u128,
    extra: Value,
) -> Value {
    let mut out = json!({
        "id": id, "ok": ok, "detail": detail, "tick": tick, "frame": frame, "ms": ms as u64,
    });
    if let (Some(base), Value::Object(more)) = (out.as_object_mut(), extra) {
        for (k, v) in more {
            base.insert(k, v);
        }
    }
    out
}

/// Write one JSON line to the connection (a closed connection drops the reply).
fn write_line(writer: &Mutex<Option<TcpStream>>, value: &Value) {
    let Ok(mut slot) = writer.lock() else {
        return;
    };
    if let Some(stream) = slot.as_mut() {
        let mut text = value.to_string();
        text.push('\n');
        if stream.write_all(text.as_bytes()).is_err() || stream.flush().is_err() {
            *slot = None;
        }
    }
}

/// The listening side: requests arrive on a channel for the frame thread, replies go out through
/// the connection the requests came in on.
pub struct Serve {
    rx: Receiver<Request>,
    writer: Arc<Mutex<Option<TcpStream>>>,
    addr: SocketAddr,
}

impl Serve {
    /// Bind `addr` (loopback only; port 0 picks a free one) and start accepting. Connections are
    /// served one after another, so a tool that connects, asks and leaves can come back.
    pub fn start(addr: &str) -> Result<Serve, String> {
        let parsed: SocketAddr = addr
            .parse()
            .map_err(|e| format!("--serve '{addr}': expected 127.0.0.1:PORT ({e})"))?;
        if !parsed.ip().is_loopback() {
            return Err(format!(
                "--serve '{addr}': only a loopback address is served (127.0.0.1 or ::1)"
            ));
        }
        let listener = TcpListener::bind(parsed).map_err(|e| format!("--serve '{addr}': {e}"))?;
        let bound = listener
            .local_addr()
            .map_err(|e| format!("--serve '{addr}': {e}"))?;
        let (tx, rx) = channel();
        let writer: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&writer);
        std::thread::Builder::new()
            .name("serve-listener".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let Ok(stream) = conn else {
                        continue;
                    };
                    if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
                        continue;
                    }
                    let _ = stream.set_nodelay(true);
                    if let Ok(mut slot) = shared.lock() {
                        *slot = stream.try_clone().ok();
                    }
                    let mut reader = BufReader::new(stream);
                    loop {
                        let mut line = String::new();
                        let read = (&mut reader).take(MAX_LINE as u64 + 1).read_line(&mut line);
                        match read {
                            Ok(0) | Err(_) => break,
                            Ok(_) if line.len() > MAX_LINE => {
                                write_line(
                                    &shared,
                                    &envelope(
                                        &Value::Null,
                                        false,
                                        &format!("request longer than {MAX_LINE} bytes"),
                                        0,
                                        0,
                                        0,
                                        json!({}),
                                    ),
                                );
                                break;
                            }
                            Ok(_) => {}
                        }
                        if line.trim().is_empty() {
                            continue;
                        }
                        match parse_request(&line) {
                            Ok(request) => {
                                if tx.send(request).is_err() {
                                    return;
                                }
                            }
                            Err((id, why)) => {
                                write_line(
                                    &shared,
                                    &envelope(&id, false, &why, 0, 0, 0, json!({})),
                                );
                            }
                        }
                    }
                    if let Ok(mut slot) = shared.lock() {
                        *slot = None;
                    }
                }
            })
            .map_err(|e| format!("--serve: cannot start the listener thread: {e}"))?;
        Ok(Serve {
            rx,
            writer,
            addr: bound,
        })
    }

    /// The address the listener is bound to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The next request, if one is waiting.
    pub fn try_next(&self) -> Option<Request> {
        self.rx.try_recv().ok()
    }

    /// The next request, waiting for it; `None` when the listener is gone.
    pub fn wait_next(&self) -> Option<Request> {
        self.rx.recv().ok()
    }

    /// Send a reply to the connected client (dropped when nobody is connected).
    pub fn reply(&self, value: &Value) {
        write_line(&self.writer, value);
    }
}

/// The steps a session ran, in order, as a replayable scenario: the settings the `hello` gave, then
/// every step line that ran (a failed one as a comment, so a replay is not stopped by it).
#[derive(Clone, Debug, Default)]
pub struct Recording {
    settings: Vec<String>,
    lines: Vec<String>,
    /// The session line number of the last line recorded as passed.
    last: Option<usize>,
}

impl Recording {
    pub fn new(settings: Vec<String>) -> Self {
        Self {
            settings,
            lines: Vec::new(),
            last: None,
        }
    }

    /// A step line ran and passed. A line that stands for several steps (`repeat 15 ...`) is
    /// recorded once, by its line number.
    pub fn passed(&mut self, number: usize, line: &str) {
        if self.last == Some(number) {
            return;
        }
        self.last = Some(number);
        self.lines.push(line.to_string());
    }

    /// A step line failed: it stays as a comment.
    pub fn failed(&mut self, number: usize, line: &str, why: &str) {
        self.last = Some(number);
        let why = why.replace(['\r', '\n'], " ");
        self.lines.push(format!("# failed: {line}  ({why})"));
    }

    /// The `.scn` text.
    pub fn scn(&self) -> String {
        let mut out = String::from(
            "# A live playtest session, recorded by `openforce run --serve`; replay it with\n\
             # `openforce run --scenario <this file>`.\n",
        );
        for s in &self.settings {
            out.push_str(s);
            out.push('\n');
        }
        for l in &self.lines {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// How many step lines are recorded.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.lines.len()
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

    #[test]
    fn requests_parse_and_a_bad_one_names_its_id() {
        let r = parse_request(r#"{"id":7,"op":"step","line":"wait 1s"}"#).unwrap();
        assert_eq!(r.id, json!(7));
        assert_eq!(r.op, Op::Step("wait 1s".into()));
        let r =
            parse_request(r#"{"id":"a","op":"steps","lines":["wait 1s","key space"]}"#).unwrap();
        assert_eq!(r.op, Op::Steps(vec!["wait 1s".into(), "key space".into()]));
        let r = parse_request(r#"{"op":"hello"}"#).unwrap();
        assert_eq!(r.op, Op::Hello(vec![]));
        let r = parse_request(r#"{"op":"capture"}"#).unwrap();
        assert_eq!(r.op, Op::Capture("capture".into()));
        let (id, why) = parse_request(r#"{"id":3,"op":"fly"}"#).unwrap_err();
        assert_eq!(id, json!(3));
        assert!(why.contains("unknown op"));
        let (id, _) = parse_request(r#"{"id":4,"op":"step"}"#).unwrap_err();
        assert_eq!(id, json!(4));
        let (id, _) = parse_request(r#"{"id":5,"op":"read","paths":[1]}"#).unwrap_err();
        assert_eq!(id, json!(5));
        assert!(parse_request("not json").is_err());
        assert!(parse_request("[]").is_err());
    }

    #[test]
    fn the_envelope_carries_the_fixed_fields_and_the_extras() {
        let e = envelope(&json!(1), true, "ok", 10, 20, 5, json!({"value": 3}));
        for key in ["id", "ok", "detail", "tick", "frame", "ms", "value"] {
            assert!(e.get(key).is_some(), "{key}");
        }
        assert_eq!(e["tick"], 10);
    }

    #[test]
    fn only_a_loopback_address_is_served() {
        assert!(Serve::start("0.0.0.0:0").is_err());
        assert!(Serve::start("192.168.1.2:0").is_err());
        assert!(Serve::start("nonsense").is_err());
    }

    /// A real connection: a request reaches the frame side, its reply comes back, a bad line gets
    /// an error reply without ending the connection, and a second connection is served after the
    /// first leaves.
    #[test]
    fn a_request_goes_in_and_a_reply_comes_back() {
        let serve = Serve::start("127.0.0.1:0").unwrap();
        let addr = serve.addr();
        let mut one = TcpStream::connect(addr).unwrap();
        one.write_all(b"garbage\n{\"id\":9,\"op\":\"report\"}\n")
            .unwrap();
        let mut lines = BufReader::new(one.try_clone().unwrap());
        let mut first = String::new();
        lines.read_line(&mut first).unwrap();
        let first: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(first["ok"], false);
        let request = serve.wait_next().unwrap();
        assert_eq!(request.op, Op::Report);
        serve.reply(&envelope(
            &request.id,
            true,
            "done",
            1,
            2,
            3,
            json!({"x": 1}),
        ));
        let mut second = String::new();
        lines.read_line(&mut second).unwrap();
        let second: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(second["id"], 9);
        assert_eq!(second["x"], 1);
        drop(lines);
        drop(one);
        let mut two = TcpStream::connect(addr).unwrap();
        two.write_all(b"{\"id\":10,\"op\":\"quit\"}\n").unwrap();
        assert_eq!(serve.wait_next().unwrap().op, Op::Quit);
    }

    #[test]
    fn a_recording_keeps_failed_steps_as_comments() {
        let mut r = Recording::new(vec!["set window 800 600".into()]);
        r.passed(1, "wait 1s");
        // A `repeat 15 ...` line is fifteen steps of one line: recorded once.
        for _ in 0..15 {
            r.passed(2, "repeat 15 key space");
        }
        r.failed(3, "click nowhere", "no such\nbutton");
        let text = r.scn();
        assert_eq!(text.matches("repeat 15 key space").count(), 1);
        assert!(text
            .contains("set window 800 600\nwait 1s\nrepeat 15 key space\n# failed: click nowhere"));
        assert!(!text.contains("such\nbutton"));
        assert_eq!(r.len(), 3);
    }
}
