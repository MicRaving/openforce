// SPDX-License-Identifier: GPL-3.0-or-later
//! The one-vocabulary gate (`docs/ARCHITECTURE.md` section 5).
//!
//! A registry command that is not reachable from **each** front — the CLI, the JSON control
//! channel and the MCP server — is not done. These tests drive the real binary over the real
//! transports and ask it about every command in the registry, so a front that grows its own
//! hardcoded list (or drops one) fails here.
//!
//! Reachability is measured by the registry's own refusal: an unknown id is answered with the
//! text `unknown command`. So the gate asserts, for every known id, that the refusal does **not**
//! appear — and, as the positive control that makes that meaningful
//! (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8), that a bogus id *does* produce it on every front.
//!
//! Every command is called with `{}` params against a **scratch** environment: the corpus
//! variables point at the scratch tree's empty `env` folder, so no front test walks a real
//! installation and no census depends on the corpus's size or on the machine's load. A census
//! (`verify.*`, `corpus.manifest`) therefore answers its stated "not present" skip at once,
//! which is still a reach - the registry routed the id to its handler, which then refused - the
//! command's own walk is covered by its own tests. `OPENFORCE_GAMEDATA` always points at an
//! empty folder of the scratch tree too, so a converter whose default is the owner's real
//! curated folder can never be started by a parameterless probe.
//!
//! Two rules keep the probe honest and quick (`crate::probe`):
//!
//! * **A probe is a reach, not a job.** A parameterless call answers at once - a dry answer or a
//!   refusal - and never converts, packs, measures, walks a corpus or curated folder, plays a
//!   match or opens a window, whatever class `crate::probe` gives it. The class table is still
//!   read here, so a command that forgets to classify itself fails by name.
//! * **Every probe has one time budget.** A command that starts doing the work fails here with
//!   its id and its time, instead of hanging the binary for hours. The budget does not depend on
//!   what the command would do with a real corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const REFUSAL: &str = "unknown command";

/// The budget one CLI invocation that is not a probe (a batch session, a bogus id) may take.
const CLI_BUDGET: Duration = Duration::from_secs(60);

/// A run directory with an empty corpus beside it: every corpus variable points at its `env`
/// folder, so no probe - and no census in particular - walks a real installation.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-fronts-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("env")).expect("create scratch");
    root
}

/// A `sfkit` invocation pinned to a scratch run directory, the empty corpus variables and an
/// empty game folder: nothing a parameterless probe does can read or write the machine's real
/// data, and no answer depends on how large the machine's corpus is (`scratch`).
fn sfkit(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sfkit"));
    command.current_dir(root);
    let env = root.join("env");
    command
        .env("SPELLFORCE_INSTALL", &env)
        .env("SPELLFORCE_CORPUS", &env)
        .env("SPELLFORCE_LUA", &env)
        .env("OPENFORCE_GAMEDATA", &env);
    command
}

/// The budget a command's parameterless probe is held to. One budget for every class: the probe
/// runs against the empty scratch corpus, so even a census answers its "not present" skip at
/// once. The class is still read, so a command that is not classified in
/// `apps/sfkit/src/probe.rs` fails here by name (owner row 2026-11-25: reachability must not run
/// full corpus verifications).
fn probe_budget(id: &str) -> Duration {
    // The classification is read so an unclassified command fails here by name (a new id cannot
    // slip in), but the budget is the one probe budget: the empty scratch corpus means even a
    // census does no work.
    let _class = sfkit::commands::by_id(id)
        .and_then(sfkit::probe::probe_class_of)
        .unwrap_or_else(|| panic!("'{id}' has no probe class (apps/sfkit/src/probe.rs)"));
    Duration::from_millis(sfkit::probe::PROBE_BUDGET_MS as u64)
}

/// Run a command to completion, or fail naming it after `budget`.
///
/// `Command::output` has no deadline; a probe that starts doing real work would otherwise hold
/// the whole binary. The child is killed when the budget runs out, so a regression fails here
/// instead of leaving a converter running.
fn output_within(mut command: Command, what: &str, budget: Duration) -> std::process::Output {
    let started = Instant::now();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{what}: spawn sfkit: {e}"));
    let stdout = child.stdout.take().expect("child stdout");
    let stderr = child.stderr.take().expect("child stderr");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut o = stdout;
        let mut e = stderr;
        let _ = o.read_to_end(&mut out);
        let _ = e.read_to_end(&mut err);
        (out, err)
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let (stdout, stderr) = reader.join().unwrap_or_default();
                return std::process::Output {
                    status,
                    stdout,
                    stderr,
                };
            }
            Ok(None) => {
                if started.elapsed() > budget {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!(
                        "{what}: still running after {:.1} s (budget {:.1} s) - a parameterless \
                         probe must answer at once (apps/sfkit/src/probe.rs)",
                        started.elapsed().as_secs_f64(),
                        budget.as_secs_f64()
                    );
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{what}: wait on sfkit: {e}"),
        }
    }
}

/// The params a front sends for one id.
///
/// `{}` everywhere, except the one command whose parameterless call would do real work in a
/// **stateful** front: the control channel and the MCP server keep one session for the process,
/// so the earlier `game.world.create` probe leaves a flat world behind and `render.capture` would
/// then render a real 640x480 frame (6 s on an idle machine, past the 15 s budget under load -
/// the 2026-11-25 `fronts` flake). A map path that does not exist is the command's own
/// argument-validation path: it still proves the route, and answers at once.
fn probe_params(id: &str) -> &'static str {
    match id {
        "render.capture" => r#"{"map_path":"probe/no-such-map.map"}"#,
        _ => "{}",
    }
}

fn registry_ids() -> Vec<&'static str> {
    sfkit::commands::COMMANDS.iter().map(|c| c.id).collect()
}

/// A spawned front, killed when the test ends — including when an assertion panics, so a
/// regression can never leave a socket or stdio server running past the test that started it.
struct Front(Child);

impl Front {
    fn spawn(command: &mut Command) -> Self {
        Self(command.spawn().expect("spawn a front"))
    }

    fn child(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---- the CLI front -------------------------------------------------------------------------

#[test]
fn every_registry_command_is_reachable_from_the_cli() {
    let root = scratch("cli");
    for id in registry_ids() {
        let mut command = sfkit(&root);
        command.args(["command", "call", id, "--params", probe_params(id)]);
        let out = output_within(command, id, probe_budget(id));
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !text.contains(REFUSAL),
            "the CLI did not reach '{id}': {text}"
        );
    }
}

#[test]
fn a_bogus_command_is_refused_by_the_cli() {
    let root = scratch("cli-bogus");
    let mut command = sfkit(&root);
    command.args(["command", "call", "no.such.command"]);
    let out = output_within(command, "no.such.command", CLI_BUDGET);
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains(REFUSAL), "stderr: {text}");
}

/// The session lines every CLI test below sends: a flat world, one figure, a walking order, five
/// ticks, then the state.
const GAME_SESSION: [&str; 5] = [
    r#"{"id":1,"command":"game.world.create","params":{"size":32,"install":"no-install"}}"#,
    r#"{"id":2,"command":"game.figure.spawn","params":{"index":1,"cell":{"x":0,"y":0}}}"#,
    r#"{"id":3,"command":"game.order.walk","params":{"index":1,"to":{"x":8,"y":8}}}"#,
    r#"{"id":4,"command":"game.step","params":{"ticks":5}}"#,
    r#"{"id":5,"command":"game.state","params":{}}"#,
];

fn run_batch(root: &Path, lines: &[&str]) -> Vec<Value> {
    let script = root.join("session.jsonl");
    std::fs::write(&script, lines.join("\n")).expect("write script");
    let mut command = sfkit(root);
    command.args(["command", "batch", "--file", &script.to_string_lossy()]);
    let out = output_within(command, "command batch", CLI_BUDGET);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("reply is JSON"))
        .collect()
}

#[test]
fn a_full_game_session_runs_headlessly_on_the_cli() {
    let root = scratch("cli-session");
    let replies = run_batch(&root, &GAME_SESSION);
    assert_eq!(replies.len(), GAME_SESSION.len(), "one reply per request");
    for reply in &replies {
        assert_eq!(
            reply.get("ok").and_then(Value::as_bool),
            Some(true),
            "{reply}"
        );
    }
    let state = &replies[4];
    assert_eq!(
        state.pointer("/result/tick").and_then(Value::as_u64),
        Some(5)
    );
    assert_eq!(
        state.pointer("/result/figures").and_then(Value::as_u64),
        Some(1)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_game_session_is_deterministic_across_invocations() {
    let root = scratch("cli-replay");
    let hash_of = |replies: &[Value]| -> String {
        replies[4]
            .pointer("/result/state_hash")
            .and_then(Value::as_str)
            .expect("state hash")
            .to_string()
    };
    let a = hash_of(&run_batch(&root, &GAME_SESSION));
    let b = hash_of(&run_batch(&root, &GAME_SESSION));
    assert_eq!(a, b);
    // A different order moves the digest.
    let mut other = GAME_SESSION;
    other[2] = r#"{"id":3,"command":"game.order.walk","params":{"index":1,"to":{"x":9,"y":8}}}"#;
    let c = hash_of(&run_batch(&root, &other));
    assert_ne!(a, c);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_session_writes_only_under_its_run_directory() {
    let root = scratch("cli-escape");
    let lines = [
        r#"{"id":1,"command":"game.world.create","params":{"size":4,"install":"no-install"}}"#,
        r#"{"id":2,"command":"render.capture","params":{"path":"../escaped.png","placeholder":true}}"#,
    ];
    let replies = run_batch(&root, &lines);
    assert_eq!(
        replies[1].get("ok").and_then(Value::as_bool),
        Some(false),
        "an escaping path must be refused"
    );
    let message = replies[1]
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(message.contains("leaves the run directory"), "{message}");
    let escaped = root.parent().map(|p| p.join("escaped.png"));
    assert!(
        !escaped.map(|p| p.exists()).unwrap_or(false),
        "nothing may be written outside the run directory"
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ---- the control channel front -------------------------------------------------------------

/// One request on its own connection, with a read deadline that names the command.
///
/// The deadline matters as much as the write: a command that stops answering would otherwise
/// block the read forever (the reported `os error 10060` is a TCP read that gave up after two
/// hours). The socket is pinned to the loopback interface, so no other process on the machine -
/// a game window, another lane - can be the peer.
fn send_one(addr: &str, line: &str, what: &str, budget: Duration) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect to the control channel");
    stream
        .set_read_timeout(Some(budget))
        .expect("set read deadline");
    stream
        .set_write_timeout(Some(budget))
        .expect("set write deadline");
    stream
        .write_all(line.as_bytes())
        .unwrap_or_else(|e| panic!("{what}: write request: {e}"));
    stream
        .write_all(b"\n")
        .unwrap_or_else(|e| panic!("{what}: write newline: {e}"));
    stream
        .shutdown(Shutdown::Write)
        .unwrap_or_else(|e| panic!("{what}: half-close: {e}"));
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap_or_else(|e| {
        panic!(
            "{what}: read reply after {:.1} s: {e}",
            budget.as_secs_f64()
        )
    });
    reply
}

/// Spawn `sfkit control --port 0` and return the guard plus the address it bound.
fn start_control(root: &Path) -> (Front, String) {
    let mut child = Front::spawn(
        sfkit(root)
            .args([
                "control",
                "--port",
                "0",
                "--run-dir",
                &root.to_string_lossy(),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let stdout = child.child().stdout.take().expect("control stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .expect("read the listening line");
    let listening: Value = serde_json::from_str(line.trim()).expect("listening JSON");
    assert_eq!(
        listening.get("event").and_then(Value::as_str),
        Some("control.listening")
    );
    let addr = listening
        .get("addr")
        .and_then(Value::as_str)
        .expect("addr")
        .to_string();
    (child, addr)
}

#[test]
fn every_registry_command_is_reachable_from_the_control_channel() {
    let root = scratch("control");
    let (_child, addr) = start_control(&root);
    for id in registry_ids() {
        let request = format!(
            r#"{{"id":1,"command":"{id}","params":{}}}"#,
            probe_params(id)
        );
        let reply = send_one(&addr, &request, id, probe_budget(id));
        assert!(
            !reply.contains(REFUSAL),
            "the control channel did not reach '{id}': {reply}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_bogus_command_is_refused_by_the_control_channel() {
    let root = scratch("control-bogus");
    let (_child, addr) = start_control(&root);
    let reply = send_one(
        &addr,
        r#"{"id":1,"command":"no.such.command"}"#,
        "no.such.command",
        CLI_BUDGET,
    );
    assert!(reply.contains(REFUSAL), "reply: {reply}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_control_channel_refuses_to_bind_a_non_loopback_address() {
    assert!(sfkit::control::bind("0.0.0.0", 0).is_err());
    assert!(sfkit::control::bind("192.168.0.1", 0).is_err());
    assert!(sfkit::control::bind("127.0.0.1", 0).is_ok());
}

// ---- the MCP front -------------------------------------------------------------------------

/// One JSON-RPC message, answered within `budget`.
///
/// The reply is read on a worker thread and handed back through a channel, so a front that stops
/// answering fails the probe by name instead of blocking the reader forever. A front that exits
/// (a panic in the child) closes the pipe, which ends the read at once.
fn mcp_request(
    child: &mut Child,
    reader: &mut BufReader<std::process::ChildStdout>,
    message: &Value,
    what: &str,
    budget: Duration,
) -> Value {
    let stdin = child.stdin.as_mut().expect("mcp stdin");
    writeln!(stdin, "{message}").unwrap_or_else(|e| panic!("{what}: write MCP message: {e}"));
    stdin
        .flush()
        .unwrap_or_else(|e| panic!("{what}: flush MCP message: {e}"));
    let (sender, receiver) = mpsc::channel();
    // A reader thread per message: the reader is a `BufReader` over the child's stdout, which
    // cannot be moved out and back, so it is borrowed for the read and the borrow ends with the
    // join. The thread is scoped, so a timeout can return without leaking it.
    let started = Instant::now();
    let line = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let mut line = String::new();
            let result = reader.read_line(&mut line);
            let _ = sender.send((result, line));
        });
        match receiver.recv_timeout(budget) {
            Ok((Ok(_), line)) => {
                let _ = handle.join();
                line
            }
            Ok((Err(e), _)) => {
                let _ = handle.join();
                panic!("{what}: read MCP reply: {e}")
            }
            Err(_) => panic!(
                "{what}: no MCP reply after {:.1} s (budget {:.1} s) - a parameterless probe must \
                 answer within its budget (apps/sfkit/src/probe.rs)",
                started.elapsed().as_secs_f64(),
                budget.as_secs_f64()
            ),
        }
    });
    serde_json::from_str(line.trim())
        .unwrap_or_else(|e| panic!("reply is not JSON: {line:?} ({e})"))
}

#[test]
fn every_registry_command_is_reachable_from_the_mcp_front() {
    let root = scratch("mcp");
    let mut child = Front::spawn(
        sfkit(&root)
            .args(["mcp", "--run-dir", &root.to_string_lossy()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let stdout = child.child().stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    let init = mcp_request(
        child.child(),
        &mut reader,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        "initialize",
        CLI_BUDGET,
    );
    assert_eq!(
        init.pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("sfkit")
    );

    let list = mcp_request(
        child.child(),
        &mut reader,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        "tools/list",
        CLI_BUDGET,
    );
    let tool_names: Vec<&str> = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .expect("tools array")
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for id in registry_ids() {
        assert!(tool_names.contains(&id), "MCP tools/list is missing '{id}'");
    }

    for id in registry_ids() {
        let reply = mcp_request(
            child.child(),
            &mut reader,
            &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":id,"arguments":serde_json::from_str::<Value>(probe_params(id)).expect("probe params are JSON")}}),
            id,
            probe_budget(id),
        );
        assert!(
            !reply.to_string().contains(REFUSAL),
            "the MCP front did not reach '{id}': {reply}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_bogus_command_is_refused_by_the_mcp_front() {
    let root = scratch("mcp-bogus");
    let mut child = Front::spawn(
        sfkit(&root)
            .args(["mcp", "--run-dir", &root.to_string_lossy()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let stdout = child.child().stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);
    let reply = mcp_request(
        child.child(),
        &mut reader,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"no.such.command"}}),
        "no.such.command",
        CLI_BUDGET,
    );
    assert_eq!(
        reply.pointer("/error/code").and_then(Value::as_i64),
        Some(-32601)
    );
    assert!(reply.to_string().contains(REFUSAL), "{reply}");
    let _ = std::fs::remove_dir_all(&root);
}
