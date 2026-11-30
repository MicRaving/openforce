// SPDX-License-Identifier: GPL-3.0-or-later
//! The JSON control channel: newline-delimited JSON over a **loopback** socket, off unless an
//! operator starts it (`sfkit control`).
//!
//! It answers every line with the same registry the CLI and the MCP server use
//! (`docs/AGENT_SURFACE.md` §3), so a command added to the table appears here with no change to
//! this file. The socket binds loopback only — [`bind`] refuses anything else before a socket
//! exists — and the driver is never started by the game itself (`docs/ARCHITECTURE.md` section 5).

use crate::commands::Context;
use crate::wire;
use sf_core::error::{Error, ErrorKind, R};
use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};

/// Turn a host argument into a loopback [`IpAddr`], or refuse it.
///
/// This is the mechanism behind "the control channel binds loopback": a misconfiguration cannot
/// expose the driver on a routable interface, because the address never reaches `bind`.
pub fn loopback_addr(host: &str) -> R<IpAddr> {
    let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .map_err(|e| {
                Error::new(ErrorKind::Schema)
                    .context(format!("'{host}' is not an IP address"))
                    .context(e.to_string())
            })?
    };
    if ip.is_loopback() {
        Ok(ip)
    } else {
        Err(Error::new(ErrorKind::Schema).context(format!(
            "refusing to bind {ip}: the control channel is loopback-only"
        )))
    }
}

/// Bind the control channel to `host:port`. The host must be loopback.
pub fn bind(host: &str, port: u16) -> R<TcpListener> {
    let ip = loopback_addr(host)?;
    TcpListener::bind((ip, port)).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("bind {ip}:{port}"))
            .context(e.to_string())
    })
}

/// Serve connections until the process ends.
///
/// One [`Context`] — one session — is shared by every connection, so a client can create a
/// world on one connection and step it on the next. Connections are handled one at a time;
/// that is this channel's documented concurrency limit, not an accident.
pub fn serve(listener: &TcpListener, ctx: &Context) -> R<()> {
    for connection in listener.incoming() {
        match connection {
            Ok(stream) => {
                // A broken client must not take the server down; the session survives it.
                let _ = handle_connection(&stream, ctx);
            }
            Err(e) => {
                return Err(Error::new(ErrorKind::Io)
                    .context("accept a control connection")
                    .context(e.to_string()))
            }
        }
    }
    Ok(())
}

/// Answer every request line on one connection, then close it.
pub fn handle_connection(stream: &TcpStream, ctx: &Context) -> R<()> {
    let clone = stream.try_clone().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("clone control socket")
            .context(e.to_string())
    })?;
    let mut reader = BufReader::new(clone);
    let mut writer = stream;
    wire::serve_lines(ctx, &mut reader, &mut writer)
}

/// The bound address, as a `host:port` string a client can connect to.
pub fn describe(listener: &TcpListener) -> R<String> {
    let addr = listener.local_addr().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("local_addr")
            .context(e.to_string())
    })?;
    Ok(addr.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    #[test]
    fn only_loopback_hosts_are_accepted() {
        assert!(loopback_addr("127.0.0.1").is_ok());
        assert!(loopback_addr("localhost").is_ok());
        assert!(loopback_addr("::1").is_ok());
        assert!(loopback_addr("0.0.0.0").is_err());
        assert!(loopback_addr("192.168.1.10").is_err());
        assert!(loopback_addr("8.8.8.8").is_err());
        assert!(loopback_addr("example.com").is_err());
    }

    #[test]
    fn a_non_loopback_host_never_reaches_bind() {
        assert!(bind("0.0.0.0", 0).is_err());
        let listener = bind("127.0.0.1", 0).unwrap();
        assert!(describe(&listener).unwrap().starts_with("127.0.0.1:"));
    }

    #[test]
    fn the_loopback_refusal_carries_the_reason() {
        let err = bind("0.0.0.0", 0).unwrap_err();
        assert!(err.to_string().contains("loopback-only"), "{err}");
    }
}
