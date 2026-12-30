// SPDX-License-Identifier: GPL-3.0-or-later
//! UPnP IGD port mapping (brief phase P3, owner decision: internet play in v1): the host
//! asks the router to forward its `Net.Port` so a join code's address works from the
//! internet without a manual port forward. The dance is the Internet Gateway Device spec's:
//! an SSDP M-SEARCH finds the gateway's description URL, the description names the
//! WAN[IP|PPP]Connection service's control URL, and the SOAP calls over plain HTTP do the
//! work - `GetExternalIPAddress`, `AddPortMapping`, `GetSpecificPortMappingEntry` (the
//! proof), `DeletePortMapping`.
//!
//! Measured on the owner's machine (lane upnp19, 2026-11-24, FRITZ!Box) and fixed here:
//!
//! * **The search must leave by the interface that reaches the gateway.** A socket bound to
//!   `0.0.0.0` lets Windows choose the multicast interface, and with VPN/Bluetooth adapters
//!   present it chooses one the router never answers on: zero replies, so the whole mapping
//!   failed at its first step. Binding the socket to the routed address (`local_ipv4`) makes
//!   the router answer on the first M-SEARCH. Rust's `std` has no `IP_MULTICAST_IF`, so the
//!   source address is the way to say it.
//! * **One M-SEARCH is lossy.** The datagram is UDP: three rounds over the same window.
//! * **More than one WAN service exists.** A PPPoE gateway answers only
//!   `WANPPPConnection:1`; IGDv2 adds `WANIPConnection:2`; the owner's box answers `:2` and
//!   the PPP type with `401 Invalid Action`. The services are tried in order and each
//!   service's own `<controlURL>` is used.
//! * **A SOAP fault is the answer a player needs.** 403/606 "not authorized" is the router's
//!   port-sharing switch being off, 718 a mapping someone else holds, 725 a permanent-lease
//!   only router, 714 no such entry. The fault's code and text are read, not thrown away in
//!   one vague line.
//! * **A router with no IPv4 WAN address (DS-Lite/CGNAT) is not a bug in the mapping**: its
//!   `GetExternalIPAddress` is empty. That is a fact to report, not a parse error that fails
//!   *after* the mapping succeeded and leaks it.
//! * **Nothing is left behind.** The mapping is created only after every read that can fail,
//!   verified, and removed when the caller drops its [`PortGuard`] - including the failure
//!   paths of the caller's own later steps.
//!
//! std only: `std::net::TcpStream` for the HTTP, one UDP socket for the SSDP. The XML is
//! read by bounded tag search, never by a parser that could panic; every network read has a
//! deadline and a size bound. The engine's own NAT traversal was DirectPlay's NAT resolver
//! (A.1 of the assessment); ours needs no DirectPlay and no extra program.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use sf_core::error::{Error, ErrorKind, R};

/// The SSDP multicast address every IGD gateway listens on.
pub const SSDP_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);

/// The service the mapping calls are made on when a gateway offers only the first version
/// (v1 of the WAN IP connection).
pub const SERVICE_TYPE: &str = "urn:schemas-upnp-org:service:WANIPConnection:1";

/// The WAN connection services, in the order they are tried: v1 IP first (every IGD has it),
/// then the IGDv2 IP service, then the PPP one a PPPoE gateway offers instead of an IP
/// service. Each has its own control URL in the description.
pub const SERVICE_TYPES: [&str; 3] = [
    SERVICE_TYPE,
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

/// The most bytes of one SSDP response or description document.
pub const MAX_HTTP: usize = 64 * 1024;

/// How long one HTTP call (connect + answer) may take.
pub const HTTP_MS: u64 = 2_000;

/// How many M-SEARCH rounds the discovery sends (a datagram each per service type).
pub const SEARCH_ROUNDS: u32 = 3;

/// How long one round listens before the next one sends.
const ROUND_MS: u64 = 400;

/// The description the mapping is listed under on the router (the player's own box shows it
/// in the port-sharing list, so it says what it is).
pub const MAPPING_DESCRIPTION: &str = "OpenForce LAN session";

/// One gateway found by the SSDP search: its description URL and where the answer came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    /// The description document's URL (`http://192.168.1.1:5000/rootDesc.xml`).
    pub location: String,
    /// The server banner (`Linux/2.6 UPnP/1.0 router/1.0`), for the log.
    pub server: String,
    /// The address that answered: the gateway itself, which the NAT-PMP/PCP fallback also
    /// needs.
    pub from: Option<SocketAddr>,
}

impl Gateway {
    /// The gateway's own address, when the answer named one (the SSDP reply's sender).
    pub fn address(&self) -> Option<Ipv4Addr> {
        match self.from {
            Some(SocketAddr::V4(v4)) => Some(*v4.ip()),
            _ => None,
        }
    }
}

/// One stage of the mapping and its result, in the words the player's log shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The stage (`"UPnP search"`, `"AddPortMapping"`, ...).
    pub stage: &'static str,
    /// What the stage spoke to (an interface, a URL, the gateway).
    pub target: String,
    /// What came back, in plain words.
    pub result: String,
    /// Whether the stage did what it set out to do.
    pub ok: bool,
}

impl Step {
    /// A stage that worked.
    pub fn ok(stage: &'static str, target: impl Into<String>, result: impl Into<String>) -> Step {
        Step {
            stage,
            target: target.into(),
            result: result.into(),
            ok: true,
        }
    }

    /// A stage that did not.
    pub fn failed(
        stage: &'static str,
        target: impl Into<String>,
        result: impl Into<String>,
    ) -> Step {
        Step {
            stage,
            target: target.into(),
            result: result.into(),
            ok: false,
        }
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mark = if self.ok { "ok" } else { "failed" };
        write!(
            f,
            "{}: {} - {} ({mark})",
            self.stage, self.target, self.result
        )
    }
}

/// The M-SEARCH request bytes (the recorded shape the tests assert).
pub fn msearch_request(mx: u32) -> Vec<u8> {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: {mx}\r\nST: {SERVICE_TYPE}\r\n\r\n"
    )
    .into_bytes()
}

/// The same request for one service type (or `ssdp:all`).
pub fn msearch_for(st: &str, mx: u32) -> Vec<u8> {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: {mx}\r\nST: {st}\r\n\r\n"
    )
    .into_bytes()
}

/// Parse one SSDP response (an HTTP/1.1 200 head): the LOCATION and the SERVER headers.
pub fn parse_ssdp_response(bytes: &[u8]) -> Option<Gateway> {
    let head = std::str::from_utf8(bytes).ok()?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return None;
    }
    let location = header(head, "LOCATION")?;
    let server = header(head, "SERVER").unwrap_or_default();
    Some(Gateway {
        location,
        server,
        from: None,
    })
}

/// One header's value from an HTTP head, case-insensitive, bounded by the line.
fn header(head: &str, name: &str) -> Option<String> {
    for line in head.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// What the search did: the gateways found and every attempt with its result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    /// The gateways that answered, in the order they did.
    pub gateways: Vec<Gateway>,
    /// Every interface and round tried, for the log.
    pub steps: Vec<Step>,
}

/// Search the LAN for IGD gateways: an M-SEARCH per service type, `SEARCH_ROUNDS` rounds,
/// from the interface that routes to the internet. `ms` bounds the whole search; it returns
/// as soon as one round brought an answer.
///
/// The socket is bound to the routed address on purpose (see the module's note): a
/// `0.0.0.0` socket lets Windows pick the outgoing interface, and with a VPN or Bluetooth
/// adapter present it can pick one the router never answers on. A plain `0.0.0.0` socket is
/// still tried when the bound one finds nothing, because a machine whose route to the
/// internet is not its LAN (an unusual split route) may need it.
pub fn discover(ms: u64) -> Search {
    let mut search = Search::default();
    let sources = match local_ipv4() {
        Ok(ip) => {
            search.steps.push(Step::ok(
                "UPnP search interface",
                ip.to_string(),
                "the address that routes to the internet",
            ));
            vec![Some(ip), None]
        }
        Err(e) => {
            search.steps.push(Step::failed(
                "UPnP search interface",
                "this machine",
                format!("no IPv4 route to the internet: {e}"),
            ));
            vec![None]
        }
    };
    let deadline = Instant::now() + Duration::from_millis(ms.max(ROUND_MS));
    for source in sources {
        if !search.gateways.is_empty() || Instant::now() >= deadline {
            break;
        }
        let label = source.map_or_else(|| "any interface".to_string(), |ip| ip.to_string());
        search_on(source, deadline, &mut search, &label);
    }
    search
}

/// One interface's rounds of M-SEARCH.
fn search_on(source: Option<Ipv4Addr>, deadline: Instant, search: &mut Search, label: &str) {
    let socket = match source {
        Some(ip) => UdpSocket::bind(SocketAddr::new(IpAddr::V4(ip), 0)),
        None => UdpSocket::bind("0.0.0.0:0"),
    };
    let socket = match socket {
        Ok(socket) => socket,
        Err(e) => {
            search.steps.push(Step::failed(
                "UPnP search",
                label,
                format!("the SSDP socket could not bind: {e}"),
            ));
            return;
        }
    };
    if let Err(e) = socket.set_read_timeout(Some(Duration::from_millis(150))) {
        search.steps.push(Step::failed(
            "UPnP search",
            label,
            format!("the SSDP timeout could not be set: {e}"),
        ));
        return;
    }
    let mut buf = vec![0u8; MAX_HTTP];
    let mut sent = 0u32;
    for round in 0..SEARCH_ROUNDS {
        if Instant::now() >= deadline {
            break;
        }
        for st in SERVICE_TYPES {
            if socket.send_to(&msearch_for(st, 2), SSDP_ADDR).is_ok() {
                sent += 1;
            }
        }
        // Listen the round out (the router answers within a few hundred ms at most).
        let until = (Instant::now() + Duration::from_millis(ROUND_MS)).min(deadline);
        while Instant::now() < until {
            match socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    let Some(bytes) = buf.get(..len) else {
                        continue;
                    };
                    if let Some(mut gateway) = parse_ssdp_response(bytes) {
                        gateway.from = Some(from);
                        if !search
                            .gateways
                            .iter()
                            .any(|g: &Gateway| g.location == gateway.location)
                        {
                            search.steps.push(Step::ok(
                                "UPnP gateway",
                                gateway.location.clone(),
                                format!(
                                    "answered on {label} in round {}: {}",
                                    round + 1,
                                    gateway.server
                                ),
                            ));
                            search.gateways.push(gateway);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => break,
            }
        }
        if !search.gateways.is_empty() {
            break;
        }
    }
    if search.gateways.is_empty() {
        search.steps.push(Step::failed(
            "UPnP search",
            format!("{label} ({sent} M-SEARCH datagrams)"),
            "no gateway answered - the router's UPnP may be off, or it blocks the search",
        ));
    }
}

/// One HTTP response: the status line's code and the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpReply {
    /// The status code (`200`, `500` for a SOAP fault).
    pub status: u16,
    /// The body, bounded by [`MAX_HTTP`].
    pub body: String,
}

/// One HTTP GET or POST against the gateway, bounded by time and size.
fn http_request(method: &str, url: &str, post: Option<(&str, &str)>, ms: u64) -> R<HttpReply> {
    // Only http:// URLs: an https gateway is outside v1 (no TLS dependency).
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| err_kind(ErrorKind::Schema, "the gateway's URL is not http"))?;
    let (host_part, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match host_part.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().unwrap_or(80)),
        None => (host_part, 80u16),
    };
    let addr = format!("{host}:{port}");
    let target = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the gateway {addr}: {e}")))?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("the gateway {addr} names no address"))
        })?;
    let budget = Duration::from_millis(ms.clamp(200, 120_000));
    let mut stream = TcpStream::connect_timeout(&target, budget)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the gateway {addr}: {e}")))?;
    stream
        .set_read_timeout(Some(budget))
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the gateway timeout: {e}")))?;
    let request = match post {
        Some((soap_action, soap_body)) => format!(
            "{method} /{path} HTTP/1.1\r\nHOST: {host_part}\r\nCONTENT-TYPE: text/xml; charset=\"utf-8\"\r\nSOAPACTION: {soap_action}\r\nCONTENT-LENGTH: {}\r\nCONNECTION: close\r\n\r\n{soap_body}",
            soap_body.len()
        ),
        None => format!(
            "{method} /{path} HTTP/1.1\r\nHOST: {host_part}\r\nCONNECTION: close\r\n\r\n"
        ),
    };
    stream
        .write_all(request.as_bytes())
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("the gateway write: {e}")))?;
    let deadline = Instant::now() + budget;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(buf.get(..n).unwrap_or(&[]));
                if raw.len() > MAX_HTTP {
                    break;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => break,
            Err(e) => {
                return Err(Error::new(ErrorKind::Io).context(format!("the gateway read: {e}")))
            }
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    Ok(HttpReply {
        status,
        body: body.to_string(),
    })
}

fn err_kind(kind: ErrorKind, what: &str) -> Error {
    Error::new(kind).context(what.to_string())
}

/// One WAN connection service of a gateway: its type and its control URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WanService {
    /// The service type string (`urn:schemas-upnp-org:service:WANIPConnection:1`).
    pub kind: String,
    /// The absolute control URL, resolved against the description's own.
    pub control: String,
}

/// The WAN connection service of a description document, in [`SERVICE_TYPES`] order. Each
/// `<service>` block is read as a unit (some devices order the tags differently) and its
/// relative `<controlURL>` is resolved against the description's URL.
pub fn wan_service(description: &str, location: &str) -> Option<WanService> {
    wan_services(description, location).into_iter().next()
}

/// Every WAN connection service of a description document, in [`SERVICE_TYPES`] order (a
/// gateway that answers two is tried on both).
pub fn wan_services(description: &str, location: &str) -> Vec<WanService> {
    let mut found: Vec<WanService> = Vec::new();
    for block in description.split("<service>").skip(1) {
        let block = block.split("</service>").next().unwrap_or(block);
        let Some(kind) = tag_value(block, "serviceType") else {
            continue;
        };
        let Some(control) = tag_value(block, "controlURL") else {
            continue;
        };
        if !SERVICE_TYPES.contains(&kind.as_str()) {
            continue;
        }
        let service = WanService {
            kind,
            control: resolve_url(location, &control),
        };
        if !found.iter().any(|s| s.kind == service.kind) {
            found.push(service);
        }
    }
    let mut ordered: Vec<WanService> = Vec::new();
    for kind in SERVICE_TYPES {
        for s in found.iter().filter(|s| s.kind == kind) {
            ordered.push(s.clone());
        }
    }
    ordered
}

/// The first `WANIPConnection:1` service's control URL (the compatibility entry point the
/// recorded description test uses).
pub fn control_url(description: &str, location: &str) -> Option<String> {
    wan_services(description, location)
        .into_iter()
        .find(|s| s.kind == SERVICE_TYPE)
        .map(|s| s.control)
}

/// One element's trimmed text from an XML block, bounded by the element.
pub fn tag_value(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let at = block.find(&open)?;
    let after = block.get(at + open.len()..)?;
    let end = after.find(&close)?;
    Some(after.get(..end)?.trim().to_string())
}

/// Resolve a possibly relative URL against the description's own.
fn resolve_url(base: &str, url: &str) -> String {
    let url = url.trim();
    if url.starts_with("http://") {
        return url.to_string();
    }
    let Some(scheme_end) = base.find("://") else {
        return url.to_string();
    };
    let Some(host) = base.get(..scheme_end) else {
        return url.to_string();
    };
    let Some(after_scheme) = base.get(scheme_end + 3..) else {
        return url.to_string();
    };
    match after_scheme.find('/') {
        Some(slash) => format!(
            "{host}://{}/{}",
            after_scheme.get(..slash).unwrap_or(""),
            url.trim_start_matches('/')
        ),
        None => format!("{base}/{url}"),
    }
}

/// The SOAP call's action header value for one call.
pub fn soap_action(action: &str) -> String {
    format!("\"{SERVICE_TYPE}#{action}\"")
}

/// The action header for any service type.
pub fn soap_action_of(service: &str, action: &str) -> String {
    format!("\"{service}#{action}\"")
}

/// A SOAP fault: the router's refusal, with its own code and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The UPnP error code (`<errorCode>`), when the answer named one.
    pub code: Option<u16>,
    /// The router's own description of the error.
    pub description: String,
}

impl Fault {
    /// What the code means, in a player's words, followed by the router's own text.
    pub fn text(&self) -> String {
        let known = self.code.and_then(fault_text);
        match (known, self.description.is_empty()) {
            (Some(known), true) => format!("{known} ({})", self.code.unwrap_or(0)),
            (Some(known), false) => {
                format!("{known} ({}, {})", self.code.unwrap_or(0), self.description)
            }
            (None, true) => "the router refused without a reason".to_string(),
            (None, false) => self.description.clone(),
        }
    }
}

/// The UPnP error codes a mapping meets, in plain words (UPnP Device Architecture's control
/// error table and the IGD's own).
pub fn fault_text(code: u16) -> Option<&'static str> {
    Some(match code {
        401 => "the router does not offer this action for this service",
        402 => "the router rejected the request's arguments",
        403 => {
            "the router does not allow applications to open ports - its UPnP port sharing is \
             off"
        }
        501 => "the router could not carry the action out",
        606 => {
            "the router does not allow applications to open ports - its UPnP port sharing is \
             off"
        }
        713 => "the router has no such mapping entry",
        714 => "the router has no such mapping entry",
        715 => "the router refused the protocol (only TCP or UDP)",
        716 => "the router rejected the port",
        718 => "another device already holds that port's mapping",
        724 => "the router wants the same internal and external port",
        725 => "the router only accepts permanent (lease 0) mappings",
        726 => "the router wants a remote host",
        727 => "the router only accepts a wildcard remote host",
        728 => "the router only accepts a wildcard remote host",
        729 => "the router rejected the internal client address",
        732 => "the router rejected the internal port",
        733 => "the router rejected the description",
        _ => return None,
    })
}

/// Read a SOAP fault from a response body (a fault is also sent with HTTP 500).
pub fn parse_fault(body: &str) -> Option<Fault> {
    if !body.contains(":Fault") && !body.contains("<Fault>") {
        return None;
    }
    let code = tag_value(body, "errorCode").and_then(|c| c.parse::<u16>().ok());
    let description = tag_value(body, "errorDescription").unwrap_or_default();
    Some(Fault { code, description })
}

/// One SOAP call and its answer: the body, or the fault the router sent.
pub fn soap_call(
    control: &str,
    service: &str,
    action: &str,
    args: &str,
    ms: u64,
) -> R<Result<String, Fault>> {
    let body = format!(
        "<?xml version=\"1.0\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body>\
<u:{action} xmlns:u=\"{service}\">{args}</u:{action}>\
</s:Body>\
</s:Envelope>"
    );
    let reply = http_request(
        "POST",
        control,
        Some((&soap_action_of(service, action), &body)),
        ms,
    )?;
    if let Some(fault) = parse_fault(&reply.body) {
        return Ok(Err(fault));
    }
    if reply.status == 200 {
        return Ok(Ok(reply.body));
    }
    Ok(Err(Fault {
        code: None,
        description: format!("the router answered HTTP {}", reply.status),
    }))
}

/// One simple value of a SOAP response (`<Tag>value</Tag>`), bounded.
pub fn soap_value(body: &str, tag: &str) -> Option<String> {
    tag_value(body, tag)
}

/// The AddPortMapping request's arguments (the recorded shape the tests assert).
pub fn add_mapping_args(
    external_port: u16,
    internal_port: u16,
    internal_client: &str,
    description: &str,
    lease: u32,
) -> String {
    format!(
        "<NewRemoteHost></NewRemoteHost>\
<NewExternalPort>{external_port}</NewExternalPort>\
<NewProtocol>UDP</NewProtocol>\
<NewInternalPort>{internal_port}</NewInternalPort>\
<NewInternalClient>{internal_client}</NewInternalClient>\
<NewEnabled>1</NewEnabled>\
<NewPortMappingDescription>{description}</NewPortMappingDescription>\
<NewLeaseDuration>{lease}</NewLeaseDuration>"
    )
}

/// The AddPortMapping envelope (the whole SOAP body, for the recorded-shape test and for a
/// caller that speaks to a gateway itself).
pub fn add_mapping_soap(
    external_port: u16,
    internal_port: u16,
    internal_client: &str,
    description: &str,
) -> String {
    format!(
        "<?xml version=\"1.0\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body>\
<u:AddPortMapping xmlns:u=\"{SERVICE_TYPE}\">\
{}\
</u:AddPortMapping>\
</s:Body>\
</s:Envelope>",
        add_mapping_args(external_port, internal_port, internal_client, description, 0)
    )
}

/// What one mapping attempt did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    /// The internet address the gateway reports (`GetExternalIPAddress`), when it has one:
    /// a DS-Lite/CGNAT line has no IPv4 address of its own and reports an empty one.
    pub external: Option<Ipv4Addr>,
    /// The port mapped (the session's port).
    pub external_port: u16,
    /// The address on this machine the port maps to.
    pub internal: Ipv4Addr,
    /// The port on this machine the router forwards to (the session's own).
    pub internal_port: u16,
    /// The control URL, so the same gateway is addressed on removal.
    pub control: String,
    /// The service type, for the SOAP action header.
    pub service: String,
    /// The lease asked for (0 is the spec's permanent).
    pub lease: u32,
}

/// The result of a whole attempt: every stage's outcome, the mapping if one exists, and what
/// the gateway says its internet address is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortAttempt {
    /// The stages, in the order they ran.
    pub steps: Vec<Step>,
    /// The mapping, when one was created and verified.
    pub mapping: Option<Mapping>,
    /// The gateway's internet address, when it has one.
    pub external: Option<Ipv4Addr>,
    /// The gateway found by the search.
    pub gateway: Option<Gateway>,
}

impl PortAttempt {
    /// The log's lines, one per stage.
    pub fn lines(&self) -> Vec<String> {
        self.steps.iter().map(|s| s.to_string()).collect()
    }

    /// The first stage that failed, in its own words (the line a player reads first).
    pub fn failure(&self) -> Option<String> {
        self.steps
            .iter()
            .find(|s| !s.ok)
            .map(|s| format!("{}: {}", s.stage, s.result))
    }
}

/// Ask the gateway for its internet address (the `GetExternalIPAddress` call). `Ok(None)` is
/// a gateway with no IPv4 WAN address (a DS-Lite or CGNAT line reports an empty one) - a
/// fact, not an error.
pub fn external_address(control: &str, service: &str) -> R<Result<Option<Ipv4Addr>, Fault>> {
    external_address_ms(control, service, HTTP_MS)
}

fn external_address_ms(
    control: &str,
    service: &str,
    ms: u64,
) -> R<Result<Option<Ipv4Addr>, Fault>> {
    let response = soap_call(control, service, "GetExternalIPAddress", "", ms)?;
    let body = match response {
        Ok(body) => body,
        Err(fault) => return Ok(Err(fault)),
    };
    let Some(text) = soap_value(&body, "NewExternalIPAddress") else {
        return Ok(Err(Fault {
            code: None,
            description: "the router's answer named no external address".to_string(),
        }));
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(Ok(None));
    }
    match text.parse::<Ipv4Addr>() {
        Ok(ip) if !ip.is_unspecified() => Ok(Ok(Some(ip))),
        Ok(_) => Ok(Ok(None)),
        Err(_) => Ok(Err(Fault {
            code: None,
            description: format!("the router reported '{text}' as its address"),
        })),
    }
}

/// Remove a mapping (the `DeletePortMapping` call).
pub fn remove_mapping(mapping: &Mapping) -> R<Result<(), Fault>> {
    remove_mapping_ms(mapping, HTTP_MS)
}

fn remove_mapping_ms(mapping: &Mapping, ms: u64) -> R<Result<(), Fault>> {
    let args = format!(
        "<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort><NewProtocol>UDP</NewProtocol>",
        mapping.external_port
    );
    let response = soap_call(
        &mapping.control,
        &mapping.service,
        "DeletePortMapping",
        &args,
        ms,
    )?;
    Ok(response.map(|_| ()).map_err(|fault| Fault {
        code: fault.code,
        description: if fault.description.is_empty() {
            "the port mapping could not be removed".to_string()
        } else {
            fault.description
        },
    }))
}

/// The `GetSpecificPortMappingEntry` answer: who holds the port on the LAN side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappingEntry {
    /// The internal client the router forwards to.
    pub internal: String,
    /// The internal port.
    pub internal_port: u16,
    /// Whether the entry is enabled.
    pub enabled: bool,
    /// The entry's description.
    pub description: String,
}

/// Read the entry the router holds for `port` (the mapping's proof, and the answer a 718
/// conflict needs).
pub fn mapping_entry(control: &str, service: &str, port: u16) -> R<Result<MaybeEntry, Fault>> {
    mapping_entry_ms(control, service, port, HTTP_MS)
}

fn mapping_entry_ms(
    control: &str,
    service: &str,
    port: u16,
    ms: u64,
) -> R<Result<MaybeEntry, Fault>> {
    let args = format!(
        "<NewRemoteHost></NewRemoteHost><NewExternalPort>{port}</NewExternalPort><NewProtocol>UDP</NewProtocol>"
    );
    let response = soap_call(control, service, "GetSpecificPortMappingEntry", &args, ms)?;
    let body = match response {
        Ok(body) => body,
        Err(fault) => return Ok(Err(fault)),
    };
    Ok(Ok(Some(MappingEntry {
        internal: soap_value(&body, "NewInternalClient").unwrap_or_default(),
        internal_port: soap_value(&body, "NewInternalPort")
            .and_then(|p| p.parse().ok())
            .unwrap_or(0),
        enabled: soap_value(&body, "NewEnabled").as_deref() == Some("1"),
        description: soap_value(&body, "NewPortMappingDescription").unwrap_or_default(),
    })))
}

/// What the router holds for a port: nothing (714), or an entry.
pub type MaybeEntry = Option<MappingEntry>;

/// Map `port` on the gateway with one service. The external address is read first (a router
/// without one is not a reason to fail), then the mapping is added, then read back - so
/// nothing fails after the mapping exists. A refusal is returned as a stage's text and no
/// mapping is left behind.
/// Map `port` on a gateway with one service. The router's address is read first (a router
/// without one is not a reason to fail), then the mapping is added, then read back - so
/// nothing fails after the mapping exists, and nothing is left behind.
fn map_with_service(
    service: &WanService,
    port: u16,
    internal: Ipv4Addr,
    attempt: &mut PortAttempt,
    ms: u64,
) {
    let name = service
        .kind
        .rsplit("service:")
        .next()
        .unwrap_or(&service.kind)
        .to_string();
    let target = format!("{name} {}", service.control);
    // The router's own internet address: informational, and empty on a DS-Lite/CGNAT line.
    match external_address_ms(&service.control, &service.kind, ms) {
        Ok(Ok(Some(ip))) => {
            attempt.external = Some(ip);
            attempt.steps.push(Step::ok(
                "router address",
                service.control.clone(),
                format!("the internet sees the router as {ip}"),
            ));
        }
        Ok(Ok(None)) => {
            attempt.steps.push(Step::ok(
                "router address",
                service.control.clone(),
                "the router reports no IPv4 address of its own (DS-Lite or carrier NAT): a \
                 forwarded port cannot be reached from the internet on this line",
            ));
        }
        Ok(Err(fault)) => {
            attempt.steps.push(Step::failed(
                "router address",
                service.control.clone(),
                fault.text(),
            ));
            // A service that does not answer this is not the mapping service (a PPP one may
            // still be): try the next, nothing was created.
            return;
        }
        Err(e) => {
            attempt.steps.push(Step::failed(
                "router address",
                service.control.clone(),
                e.to_string(),
            ));
            return;
        }
    }
    // Add the mapping. A refusal may be worth one retry: 718 is an entry someone (often our
    // own earlier run) holds - remove it and try once more; 725 is a router that only takes a
    // timed lease - try 3600 s.
    let mut added = false;
    let mut last: Option<Fault> = None;
    let mut deleted_stale = false;
    for lease in [0u32, 3_600] {
        let args = add_mapping_args(
            port,
            port,
            &internal.to_string(),
            MAPPING_DESCRIPTION,
            lease,
        );
        match soap_call(&service.control, &service.kind, "AddPortMapping", &args, ms) {
            Ok(Ok(_)) => {
                added = true;
                break;
            }
            Ok(Err(fault)) => {
                let code = fault.code;
                last = Some(fault);
                if code == Some(718) && !deleted_stale {
                    deleted_stale = true;
                    let stale = Mapping {
                        external: attempt.external,
                        external_port: port,
                        internal: Ipv4Addr::UNSPECIFIED,
                        internal_port: port,
                        control: service.control.clone(),
                        service: service.kind.clone(),
                        lease,
                    };
                    let _ = remove_mapping_ms(&stale, ms);
                    attempt.steps.push(Step::ok(
                        "AddPortMapping",
                        format!("{target} UDP {port}"),
                        "an earlier entry held the port; it was removed and the mapping retried",
                    ));
                    let args = add_mapping_args(
                        port,
                        port,
                        &internal.to_string(),
                        MAPPING_DESCRIPTION,
                        lease,
                    );
                    match soap_call(&service.control, &service.kind, "AddPortMapping", &args, ms) {
                        Ok(Ok(_)) => {
                            added = true;
                            break;
                        }
                        Ok(Err(f)) => last = Some(f),
                        Err(e) => {
                            attempt.steps.push(Step::failed(
                                "AddPortMapping",
                                format!("{target} UDP {port}"),
                                e.to_string(),
                            ));
                            return;
                        }
                    }
                } else if code != Some(725) {
                    break;
                }
            }
            Err(e) => {
                attempt.steps.push(Step::failed(
                    "AddPortMapping",
                    format!("{target} UDP {port}"),
                    e.to_string(),
                ));
                return;
            }
        }
    }
    if !added {
        // Someone else's entry: name it, so a player can see why the port is taken.
        let holder = mapping_entry_ms(&service.control, &service.kind, port, ms)
            .ok()
            .and_then(Result::ok)
            .flatten()
            .map(|entry| {
                format!(
                    "; the router forwards UDP {port} to {}:{} ({})",
                    entry.internal, entry.internal_port, entry.description
                )
            })
            .unwrap_or_default();
        let why = last.map_or_else(
            || "the router refused the mapping".to_string(),
            |fault| fault.text(),
        );
        attempt.steps.push(Step::failed(
            "AddPortMapping",
            format!("{target} UDP {port}"),
            format!("{why}{holder}"),
        ));
        return;
    }
    attempt.steps.push(Step::ok(
        "AddPortMapping",
        format!("{target} UDP {port}"),
        format!("the router accepted the mapping to {internal}:{port}"),
    ));
    // The proof: the router's own entry, read back.
    let mapping = Mapping {
        external: attempt.external,
        external_port: port,
        internal,
        internal_port: port,
        control: service.control.clone(),
        service: service.kind.clone(),
        lease: 0,
    };
    match mapping_entry_ms(&service.control, &service.kind, port, ms) {
        Ok(Ok(Some(entry)))
            if entry.internal == internal.to_string() && entry.internal_port == port =>
        {
            attempt.steps.push(Step::ok(
                "GetSpecificPortMappingEntry",
                format!("UDP {port}"),
                format!(
                    "the router confirms {internal}:{port} (enabled {}, {})",
                    entry.enabled, entry.description
                ),
            ));
            attempt.mapping = Some(mapping);
        }
        Ok(Ok(Some(entry))) => {
            let _ = remove_mapping_ms(&mapping, ms);
            attempt.steps.push(Step::failed(
                "GetSpecificPortMappingEntry",
                format!("UDP {port}"),
                format!(
                    "the router forwards it to {}:{} instead; the mapping was removed again",
                    entry.internal, entry.internal_port
                ),
            ));
        }
        Ok(Ok(None)) => {
            let _ = remove_mapping_ms(&mapping, ms);
            attempt.steps.push(Step::failed(
                "GetSpecificPortMappingEntry",
                format!("UDP {port}"),
                "the router accepted the mapping but holds no entry for it; removed again",
            ));
        }
        Ok(Err(fault)) => {
            let _ = remove_mapping_ms(&mapping, ms);
            attempt.steps.push(Step::failed(
                "GetSpecificPortMappingEntry",
                format!("UDP {port}"),
                format!("{}; the mapping was removed again", fault.text()),
            ));
        }
        Err(e) => {
            let _ = remove_mapping_ms(&mapping, ms);
            attempt.steps.push(Step::failed(
                "GetSpecificPortMappingEntry",
                format!("UDP {port}"),
                format!("{e}; the mapping was removed again"),
            ));
        }
    }
}

/// The gateway's description document (one bounded HTTP GET).
pub fn fetch_description(gateway: &Gateway) -> R<String> {
    let reply = http_request("GET", &gateway.location, None, HTTP_MS)?;
    if reply.status != 200 {
        return Err(err_kind(
            ErrorKind::Io,
            &format!("the router answered HTTP {}", reply.status),
        ));
    }
    Ok(reply.body)
}

/// Map a port at a gateway whose description URL is known: fetch the description, pick a WAN
/// service, read the address, add the mapping, read it back. No SSDP (the caller has the
/// gateway already), which also makes the whole SOAP path testable against a local server.
pub fn map_at(gateway: &Gateway, port: u16, internal: Ipv4Addr) -> PortAttempt {
    map_at_with_timeout(gateway, port, internal, HTTP_MS)
}

/// [`map_at`] with an explicit per-HTTP-call budget in milliseconds: the production default is
/// [`HTTP_MS`]; tests that run under a loaded machine pass a wider budget so a thread that is
/// scheduled late does not turn a working gateway into a timeout.
#[doc(hidden)]
pub fn map_at_with_timeout(
    gateway: &Gateway,
    port: u16,
    internal: Ipv4Addr,
    ms: u64,
) -> PortAttempt {
    let mut attempt = PortAttempt {
        gateway: Some(gateway.clone()),
        ..PortAttempt::default()
    };
    let description = match http_request("GET", &gateway.location, None, ms) {
        Ok(reply) if reply.status == 200 => {
            attempt.steps.push(Step::ok(
                "description",
                gateway.location.clone(),
                format!("{} bytes", reply.body.len()),
            ));
            reply.body
        }
        Ok(reply) => {
            attempt.steps.push(Step::failed(
                "description",
                gateway.location.clone(),
                format!("the router answered HTTP {}", reply.status),
            ));
            return attempt;
        }
        Err(e) => {
            attempt.steps.push(Step::failed(
                "description",
                gateway.location.clone(),
                e.to_string(),
            ));
            return attempt;
        }
    };
    let services = wan_services(&description, &gateway.location);
    if services.is_empty() {
        attempt.steps.push(Step::failed(
            "WAN service",
            gateway.location.clone(),
            "the description names no WANIPConnection or WANPPPConnection service",
        ));
        return attempt;
    }
    attempt.steps.push(Step::ok(
        "WAN service",
        gateway.location.clone(),
        services
            .iter()
            .map(|s| s.kind.rsplit(':').next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join(", "),
    ));
    for service in &services {
        map_with_service(service, port, internal, &mut attempt, ms);
        if attempt.mapping.is_some() {
            break;
        }
    }
    attempt
}

/// The whole path: find a gateway, map the port at the first that takes it, report what the
/// internet sees. The mapping's removal is the caller's exit-path duty
/// ([`PortGuard`] does it on drop).
pub fn map_port(port: u16, internal_port: u16, ms: u64) -> R<Mapping> {
    let internal = local_ipv4()?;
    let search = discover(ms);
    let mut first_failure = None;
    for gateway in &search.gateways {
        let attempt = map_at(gateway, internal_port, internal);
        if let Some(mapping) = attempt.mapping {
            return Ok(mapping);
        }
        if first_failure.is_none() {
            first_failure = attempt.failure();
        }
    }
    let why = first_failure.unwrap_or_else(|| {
        search
            .failure()
            .unwrap_or_else(|| "no UPnP gateway answered the SSDP search".to_string())
    });
    let _ = port;
    Err(err_kind(ErrorKind::Io, &why))
}

impl Search {
    /// The first failed stage's text (why the search found nothing).
    pub fn failure(&self) -> Option<String> {
        self.steps
            .iter()
            .rev()
            .find(|s| !s.ok)
            .map(|s| format!("{}: {}", s.stage, s.result))
    }
}

/// A mapping that removes itself (MP-01-18): the lobby holds one while it hosts, and every
/// exit path - leaving the lobby, the session's end, the window closing, an unwinding
/// error - drops it, which sends `DeletePortMapping`. A crash is the one path that leaks;
/// the router clears that mapping at its next boot.
#[derive(Debug)]
pub struct PortGuard {
    mapping: Option<Mapping>,
}

impl PortGuard {
    /// Hold `mapping` until drop.
    pub fn new(mapping: Mapping) -> Self {
        PortGuard {
            mapping: Some(mapping),
        }
    }

    /// The mapping held.
    pub fn mapping(&self) -> Option<&Mapping> {
        self.mapping.as_ref()
    }

    /// Remove the mapping now (idempotent); the result says whether the router agreed.
    pub fn release(&mut self) -> R<Result<(), Fault>> {
        match self.mapping.take() {
            Some(m) => remove_mapping(&m),
            None => Ok(Ok(())),
        }
    }
}

impl Drop for PortGuard {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// This host's LAN address (the mapping's internal client, and the interface the SSDP search
/// leaves by): the address the OS routes with, IPv4 when there is one, else IPv6.
pub fn local_address() -> R<IpAddr> {
    match crate::addrs::routed_v4() {
        Some(ip) => Ok(IpAddr::V4(ip)),
        None => match crate::addrs::routed_v6() {
            Some(ip) => Ok(IpAddr::V6(ip)),
            None => Err(Error::new(ErrorKind::Io)
                .context("this machine has no address on any default route")),
        },
    }
}

/// This host's IPv4 address: what UPnP and PCP map, because both carry an IPv4 internal
/// client and an IPv4 external address. A machine whose only route is IPv6 has none, and says
/// so - an IPv6 route is never reported as `0.0.0.0` (MP-01-23).
pub fn local_ipv4() -> R<Ipv4Addr> {
    crate::addrs::routed_v4().ok_or_else(|| {
        Error::new(ErrorKind::Io).context(
            "this machine has no IPv4 address on its default route (IPv6 only): UPnP and PCP \
             map an IPv4 address, and internet play over IPv6 needs no mapping",
        )
    })
}

/// The local address the route to `target` uses (a `connect` on a UDP socket only fixes the
/// local endpoint; nothing is sent).
pub fn route_to(target: &str) -> R<IpAddr> {
    let target: SocketAddr = target
        .parse()
        .map_err(|e| Error::new(ErrorKind::Internal).context(format!("the probe address: {e}")))?;
    crate::addrs::routed(target.ip()).ok_or_else(|| {
        Error::new(ErrorKind::Io).context(format!("the local route to {target}: no address"))
    })
}

/// The gateway hint for the protocols that need an address and no SSDP: our own address with
/// the last octet set to 1 (the home gateway's usual place). Used only when nothing found a
/// gateway and the address is not a loopback.
pub fn gateway_hint(local: Ipv4Addr) -> Ipv4Addr {
    let [a, b, c, _] = local.octets();
    Ipv4Addr::new(a, b, c, 1)
}
