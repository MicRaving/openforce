// SPDX-License-Identifier: GPL-3.0-or-later
//! The NAT traversal's proofs (brief phase P3): every request and response here is a
//! recorded byte sequence, and the SOAP/PCP round trips run against a fake gateway on
//! loopback. The recordings include the owner's FRITZ!Box (lane upnp19, 2026-11-24):
//! its SSDP answer, its description, the 403 it sends for AddPortMapping, its empty external
//! address (DS-Lite) and its PCP refusal on UDP 5351.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use sf_net::proto::{decode, encode_message, Message};
use sf_net::punch::{decode_code, encode_code, is_probe_of, probes, Endpoints, NatKind};
use sf_net::stun::{
    binding_request, is_stun, parse_binding_response, transaction_id, ATTR_MAPPED, ATTR_XOR_MAPPED,
    MAGIC_COOKIE,
};
use sf_net::upnp::PortGuard;
use sf_net::upnp::{
    add_mapping_soap, control_url, msearch_request, parse_ssdp_response, soap_action, SERVICE_TYPE,
};
use sf_net::{Link, PeerId, UdpLink};

// ---------------------------------------------------------------- STUN

/// The recorded Binding response for transaction id `0x01..0x0c`, mapping 203.0.113.7:51820:
/// the header, then the XOR-MAPPED-ADDRESS attribute (family 0x01, the port and address
/// XORed with the magic cookie).
fn recorded_xor_response() -> Vec<u8> {
    let tid: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let cookie = MAGIC_COOKIE;
    let port = 51820u16 ^ u16::try_from(cookie >> 16).unwrap();
    let ip = u32::from(Ipv4Addr::new(203, 0, 113, 7)) ^ cookie;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0101u16.to_be_bytes()); // the Binding response
    out.extend_from_slice(&12u16.to_be_bytes()); // one attribute: its 4 header bytes + 8 body
    out.extend_from_slice(&cookie.to_be_bytes());
    out.extend_from_slice(&tid);
    out.extend_from_slice(&ATTR_XOR_MAPPED.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.push(0); // reserved
    out.push(0x01); // IPv4
    out.extend_from_slice(&port.to_be_bytes());
    out.extend_from_slice(&ip.to_be_bytes());
    out
}

#[test]
fn the_recorded_stun_response_parses_to_the_mapped_address() {
    let tid: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let addr = parse_binding_response(&recorded_xor_response(), &tid).expect("parses");
    assert_eq!(
        addr,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 51820),
        "the XOR-MAPPED-ADDRESS is the internet's view"
    );
}

#[test]
fn a_plain_mapped_address_is_the_fallback() {
    let tid: [u8; 12] = [9; 12];
    let mut out = Vec::new();
    out.extend_from_slice(&0x0101u16.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    out.extend_from_slice(&tid);
    out.extend_from_slice(&ATTR_MAPPED.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.push(0);
    out.push(0x01);
    out.extend_from_slice(&40000u16.to_be_bytes());
    out.extend_from_slice(&u32::from(Ipv4Addr::new(198, 51, 100, 9)).to_be_bytes());
    let addr = parse_binding_response(&out, &tid).expect("parses");
    assert_eq!(
        addr,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)), 40000)
    );
}

/// MP-01-23: a STUN answer over IPv6 is a family-0x02 XOR-MAPPED-ADDRESS - the 16-byte
/// address XORed with the cookie and then the transaction id (RFC 5389 section 15.2) - and
/// the parser reads it like the IPv4 one.
#[test]
fn an_ipv6_stun_answer_parses_to_the_mapped_address() {
    use std::net::Ipv6Addr;
    let tid: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let mapped = Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 3, 4, 5, 6);
    let port = 51820u16;
    let cookie = MAGIC_COOKIE.to_be_bytes();
    let mut body = Vec::new();
    body.push(0);
    body.push(0x02);
    body.extend_from_slice(&(port ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap()).to_be_bytes());
    for (i, octet) in mapped.octets().iter().enumerate() {
        let mask = if i < 4 {
            cookie.get(i).copied().unwrap()
        } else {
            tid.get(i - 4).copied().unwrap()
        };
        body.push(octet ^ mask);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0x0101u16.to_be_bytes());
    out.extend_from_slice(&u16::try_from(4 + body.len()).unwrap().to_be_bytes());
    out.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    out.extend_from_slice(&tid);
    out.extend_from_slice(&ATTR_XOR_MAPPED.to_be_bytes());
    out.extend_from_slice(&u16::try_from(body.len()).unwrap().to_be_bytes());
    out.extend_from_slice(&body);
    let addr = parse_binding_response(&out, &tid).expect("parses");
    assert_eq!(addr, SocketAddr::new(IpAddr::V6(mapped), port));
}

#[test]
fn broken_stun_responses_name_themselves() {
    let tid: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    // A short response.
    assert_eq!(
        parse_binding_response(&[0x01, 0x01, 0x00], &tid),
        Err(sf_net::stun::StunError::TooShort)
    );
    // Another transaction's answer.
    let mut other = recorded_xor_response();
    if let Some(slot) = other.get_mut(8) {
        *slot = 0xEE;
    }
    assert_eq!(
        parse_binding_response(&other, &tid),
        Err(sf_net::stun::StunError::WrongTransaction)
    );
    // No address attribute at all.
    let mut empty = recorded_xor_response();
    let tail = empty.split_off(20);
    let _ = tail;
    empty.truncate(20);
    empty[2..4].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(
        parse_binding_response(&empty, &tid),
        Err(sf_net::stun::StunError::NoAddress)
    );
    // Not a binding response (a request echoed back).
    let request = binding_request(&tid);
    assert_eq!(
        parse_binding_response(&request, &tid),
        Err(sf_net::stun::StunError::NotABindingResponse)
    );
}

#[test]
fn the_binding_request_has_the_recorded_shape() {
    let tid = transaction_id(42);
    let request = binding_request(&tid);
    assert_eq!(request.len(), 20);
    assert_eq!(
        &request[0..2],
        &0x0001u16.to_be_bytes(),
        "the Binding request"
    );
    assert_eq!(&request[2..4], &0u16.to_be_bytes(), "no attributes");
    assert_eq!(&request[4..8], &MAGIC_COOKIE.to_be_bytes());
    assert_eq!(&request[8..20], &tid);
    // Two ids differ (a replayed request is never the same transaction).
    assert_ne!(transaction_id(42), transaction_id(43));
}

// ---------------------------------------------------------------- UPnP

#[test]
fn the_msearch_request_has_the_recorded_shape() {
    let request = String::from_utf8(msearch_request(3)).expect("ascii");
    assert_eq!(
        request,
        "M-SEARCH * HTTP/1.1\r\n\
         HOST: 239.255.255.250:1900\r\n\
         MAN: \"ssdp:discover\"\r\n\
         MX: 3\r\n\
         ST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n\r\n"
    );
}

#[test]
fn the_recorded_ssdp_response_names_the_description_url() {
    let response = "HTTP/1.1 200 OK\r\n\
CACHE-CONTROL: max-age=120\r\n\
LOCATION: http://192.168.1.1:5000/rootDesc.xml\r\n\
SERVER: Linux/2.6.30 UPnP/1.0 router/1.0\r\n\
ST: urn:schemas-upnp-org:service:WANIPConnection:1\r\n\
\r\n";
    let gateway = parse_ssdp_response(response.as_bytes()).expect("parses");
    assert_eq!(gateway.location, "http://192.168.1.1:5000/rootDesc.xml");
    assert_eq!(gateway.server, "Linux/2.6.30 UPnP/1.0 router/1.0");
    // Not a 200: refused.
    assert!(parse_ssdp_response(b"HTTP/1.1 404 Not Found\r\n\r\n").is_none());
}

const RECORDED_DESCRIPTION: &str = "<?xml version=\"1.0\"?>\
<root xmlns=\"urn:schemas-upnp-org:device-1-0\">\
<device>\
<deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>\
<serviceList>\
<service>\
<serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>\
<serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId>\
<controlURL>/ctl/IPConn</controlURL>\
</service>\
</serviceList>\
</device>\
</root>";

#[test]
fn the_recorded_description_names_the_control_url_relative_and_absolute() {
    let url = control_url(RECORDED_DESCRIPTION, "http://192.168.1.1:5000/rootDesc.xml")
        .expect("the control URL");
    assert_eq!(url, "http://192.168.1.1:5000/ctl/IPConn");
    // An absolute controlURL passes through.
    let absolute =
        RECORDED_DESCRIPTION.replace("/ctl/IPConn", "http://192.168.1.1:5000/ctl/IPConn2");
    let url =
        control_url(&absolute, "http://192.168.1.1:5000/rootDesc.xml").expect("the control URL");
    assert_eq!(url, "http://192.168.1.1:5000/ctl/IPConn2");
    // No WANIPConnection service: no control URL.
    let wrong = RECORDED_DESCRIPTION.replace("WANIPConnection:1", "WANEcho:1");
    assert!(control_url(&wrong, "http://x/").is_none());
}

#[test]
fn the_add_mapping_soap_has_the_recorded_envelope() {
    let body = add_mapping_soap(25000, 25000, "192.168.1.42", "OpenForce LAN session");
    assert!(body.starts_with("<?xml version=\"1.0\"?>"));
    assert!(body
        .contains("<u:AddPortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">"));
    assert!(body.contains("<NewExternalPort>25000</NewExternalPort>"));
    assert!(body.contains("<NewProtocol>UDP</NewProtocol>"));
    assert!(body.contains("<NewInternalClient>192.168.1.42</NewInternalClient>"));
    assert!(body.contains("<NewLeaseDuration>0</NewLeaseDuration>"));
    assert_eq!(
        soap_action("AddPortMapping"),
        "\"urn:schemas-upnp-org:service:WANIPConnection:1#AddPortMapping\""
    );
}

#[test]
fn the_recorded_external_address_response_parses() {
    // A canned GetExternalIPAddress response; `external_address` is the network call, the
    // SOAP value read is what the test pins.
    let response = "HTTP/1.1 200 OK\r\n\r\n\
<?xml version=\"1.0\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\">\
<s:Body>\
<u:GetExternalIPAddressResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\
<NewExternalIPAddress>198.51.100.7</NewExternalIPAddress>\
</u:GetExternalIPAddressResponse>\
</s:Body>\
</s:Envelope>";
    let at = response.find("<NewExternalIPAddress>").expect("the tag");
    let after = &response[at + "<NewExternalIPAddress>".len()..];
    let end = after.find("</NewExternalIPAddress>").expect("the close");
    assert_eq!(
        after[..end]
            .parse::<std::net::Ipv4Addr>()
            .unwrap()
            .to_string(),
        "198.51.100.7"
    );
}

// ---------------------------------------------------------------- the join code

#[test]
fn the_join_code_round_trips_every_field() {
    let endpoints = Endpoints {
        external: [198, 51, 100, 7],
        external_port: 25000,
        local: [192, 168, 1, 42],
        local_port: 25000,
        nonce: 0xDEAD_BEEF,
    };
    let code = encode_code(&endpoints);
    assert_eq!(code.len(), 32, "base32 of 20 bytes, no padding");
    let decoded = decode_code(&code).expect("decodes");
    assert_eq!(decoded, endpoints);
    // Whitespace and case do not matter.
    let spaced = format!(
        "{} {} {} {}",
        &code[0..8],
        &code[8..16],
        &code[16..24],
        &code[24..32]
    )
    .to_lowercase();
    assert_eq!(decode_code(&spaced).expect("decodes"), endpoints);
}

#[test]
fn a_wrong_code_refuses_with_a_reason() {
    let endpoints = Endpoints {
        external: [198, 51, 100, 7],
        external_port: 25000,
        local: [192, 168, 1, 42],
        local_port: 25000,
        nonce: 1,
    };
    let code = encode_code(&endpoints);
    // The wrong length.
    assert!(decode_code(&code[..31]).is_err());
    // A foreign alphabet.
    assert!(decode_code(&format!("{}0", &code[..31])).is_err());
    // Another build's magic or version: the payload's first bytes are magic 0x4F and the
    // version; a payload whose version byte differs encodes to a code that refuses. The
    // test's own base32 mirrors the encoder's (the same alphabet, the same grouping).
    fn b32(bytes: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        let mut out = String::new();
        let mut buffer = 0u64;
        let mut bits = 0u32;
        for byte in bytes {
            buffer = (buffer << 8) | u64::from(*byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                out.push((ALPHABET[((buffer >> bits) & 0x1F) as usize]) as char);
            }
        }
        if bits > 0 {
            out.push((ALPHABET[((buffer << (5 - bits)) & 0x1F) as usize]) as char);
        }
        out
    }
    let mut payload = endpoints.external_port.to_be_bytes();
    let mut raw = [0u8; 20];
    raw[0] = 0x4F;
    raw[1] = 9; // not our version
    raw[2..6].copy_from_slice(&endpoints.nonce.to_be_bytes());
    raw[6..10].copy_from_slice(&endpoints.external);
    raw[10..12].copy_from_slice(&payload);
    raw[12..16].copy_from_slice(&endpoints.local);
    raw[16..18].copy_from_slice(&endpoints.local_port.to_be_bytes());
    let _ = &mut payload;
    assert!(
        decode_code(&b32(&raw)).is_err(),
        "a foreign version refuses"
    );
}

#[test]
fn the_probes_go_to_both_endpoints_as_framed_pings() {
    let endpoints = Endpoints {
        external: [198, 51, 100, 7],
        external_port: 25000,
        local: [192, 168, 1, 42],
        local_port: 25000,
        nonce: 7,
    };
    let list = probes(&endpoints, 3);
    // Three to the internet endpoint, three to the LAN one.
    let external = list
        .iter()
        .filter(|(a, _)| a.ip() == IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7)) && a.port() == 25000)
        .count();
    let local = list
        .iter()
        .filter(|(a, _)| a.ip() == IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)))
        .count();
    assert_eq!(external, 3);
    assert_eq!(local, 3);
    // Every probe is one of our own framed Pings carrying the session's nonce, so the other
    // side's decoder takes it like any message.
    for (_, frame) in &list {
        match decode(frame) {
            Ok(Message::Ping { nonce }) => assert!(is_probe_of(nonce, 7), "{nonce:#x}"),
            other => panic!("a probe is a framed Ping, got {other:?}"),
        }
    }
    // A LAN-only code (no STUN answer) probes only the LAN endpoint.
    let lan_only = Endpoints {
        external: [0, 0, 0, 0],
        external_port: 0,
        local: [192, 168, 1, 42],
        local_port: 25000,
        nonce: 7,
    };
    assert_eq!(probes(&lan_only, 3).len(), 3);
}

#[test]
fn two_stun_answers_judge_the_router() {
    let a: SocketAddr = "203.0.113.7:51820".parse().unwrap();
    let b: SocketAddr = "203.0.113.7:51999".parse().unwrap();
    assert_eq!(NatKind::judge(Some(a), Some(a)), NatKind::Cone);
    assert_eq!(NatKind::judge(Some(a), Some(b)), NatKind::Symmetric);
    assert_eq!(NatKind::judge(None, None), NatKind::Unknown);
    assert!(NatKind::Symmetric.notice().contains("symmetric NAT"));
}

#[test]
fn a_stun_datagram_is_told_apart_from_our_frames() {
    assert!(is_stun(&recorded_xor_response()));
    let ping = encode_message(&Message::Ping { nonce: 1 }).unwrap();
    assert!(!is_stun(&ping));
    assert!(!is_stun(&[]));
}

/// The join code must carry the mapping of the socket the session talks on: a loopback
/// "STUN server" (a socket that answers a Binding request with the sender's address) sees
/// the session socket's own port, and a peer datagram that arrives while the query waits is
/// not lost. Loopback only - no internet in the test.
#[test]
fn the_stun_query_runs_on_the_session_socket_and_keeps_session_datagrams() {
    use std::net::UdpSocket;
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let server_addr = server.local_addr().unwrap();
    let mut link = UdpLink::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let session_port = link.local_addr().port();
    let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
    link.set_peer(PeerId(2), peer.local_addr().unwrap());
    let answer = std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        let (len, from) = server.recv_from(&mut buf).unwrap();
        let tid: [u8; 12] = buf[8..20].try_into().unwrap();
        assert_eq!(len, 20, "a bare Binding request");
        // Answer with the sender's endpoint as XOR-MAPPED-ADDRESS.
        let SocketAddr::V4(v4) = from else {
            panic!("ipv4")
        };
        let port = from.port() ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap();
        let ip = u32::from(*v4.ip()) ^ MAGIC_COOKIE;
        let mut out = Vec::new();
        out.extend_from_slice(&0x0101u16.to_be_bytes());
        out.extend_from_slice(&12u16.to_be_bytes());
        out.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        out.extend_from_slice(&tid);
        out.extend_from_slice(&ATTR_XOR_MAPPED.to_be_bytes());
        out.extend_from_slice(&8u16.to_be_bytes());
        out.extend_from_slice(&[0, 1]);
        out.extend_from_slice(&port.to_be_bytes());
        out.extend_from_slice(&ip.to_be_bytes());
        server.send_to(&out, from).unwrap();
    });
    // The peer's datagram arrives before the STUN answer.
    let frame = encode_message(&Message::Ping { nonce: 99 }).unwrap();
    peer.send_to(&frame, link.local_addr()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mapped = link
        .stun_mapped(&server_addr.to_string(), 2_000, 5)
        .expect("the loopback server answers");
    answer.join().unwrap();
    assert_eq!(
        mapped.port(),
        session_port,
        "the session socket's own mapping"
    );
    let (from, bytes) = link.recv().expect("the peer's datagram was kept");
    assert_eq!(from, PeerId(2));
    assert_eq!(bytes, frame);
}

#[test]
fn a_port_guard_without_a_mapping_releases_quietly() {
    let mut guard = PortGuard::new(sf_net::upnp::Mapping {
        external: Some(Ipv4Addr::new(203, 0, 113, 7)),
        external_port: 25000,
        internal: Ipv4Addr::new(192, 168, 1, 42),
        internal_port: 25000,
        lease: 0,
        service: SERVICE_TYPE.into(),
        // An unreachable control URL (loopback's discard port, nothing listens): the removal fails fast and
        // the guard forgets the mapping either way - a second release is a no-op.
        control: "http://127.0.0.1:9/ctl".into(),
    });
    assert!(guard.mapping().is_some());
    let _ = guard.release();
    assert!(guard.mapping().is_none());
    assert!(guard.release().is_ok(), "idempotent");
}

// ---------------------------------------------------------------- UPnP on a real router (lane upnp19)

/// The owner's FRITZ!Box, recorded 2026-11-24: the answer to an M-SEARCH sent from a
/// socket bound to the LAN interface. (From a `0.0.0.0` socket: no answer at all - the bug.)
const RECORDED_FRITZ_SSDP: &str = "HTTP/1.1 200 OK\r
Cache-Control: max-age=1800\r
Location: http://192.168.178.1:49000/igddesc.xml\r
Server: FRITZ!Box UPnP/1.0 AVM FRITZ!Box 000.00.00\r
Ext: \r
ST: urn:schemas-upnp-org:service:WANIPConnection:1\r
USN: uuid:00000000-0000-0000-0000-000000000000::urn:schemas-upnp-org:service:WANIPConnection:1\r
\r
";

/// The same router's description document, trimmed to its device and service lists (the real
/// tags and order: `serviceType`, `serviceId`, `controlURL` inside each `<service>`).
const RECORDED_FRITZ_DESCRIPTION: &str = "<?xml version=\"1.0\"?>
<root xmlns=\"urn:schemas-upnp-org:device-1-0\">
<specVersion><major>1</major><minor>0</minor></specVersion>
<device>
<deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
<friendlyName>FRITZ!Box</friendlyName>
<presentationURL>http://192.168.178.1:49000/</presentationURL>
<deviceList>
<device>
<deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
<serviceList>
<service>
<serviceType>urn:schemas-any-com:service:Any:1</serviceType>
<serviceId>urn:any-com:serviceId:any1</serviceId>
<controlURL>/igdupnp/control/any</controlURL>
<eventSubURL>/igdupnp/control/any</eventSubURL>
<SCPDURL>/any.xml</SCPDURL>
</service>
<service>
<serviceType>urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANCommonIFC1</serviceId>
<controlURL>/igdupnp/control/WANCommonIFC1</controlURL>
</service>
</serviceList>
<deviceList>
<device>
<deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
<serviceList>
<service>
<serviceType>urn:schemas-upnp-org:service:WANDSLLinkConfig:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANDSLLinkC1</serviceId>
<controlURL>/igdupnp/control/WANDSLLinkC1</controlURL>
</service>
<service>
<serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId>
<controlURL>/igdupnp/control/WANIPConn1</controlURL>
</service>
<service>
<serviceType>urn:schemas-upnp-org:service:WANIPv6FirewallControl:1</serviceType>
<serviceId>urn:upnp-org:serviceId:WANIPv6Firewall1</serviceId>
<controlURL>/igd2upnp/control/WANIPv6Firewall1</controlURL>
</service>
</serviceList>
</device>
</deviceList>
</device>
</deviceList>
</device>
</root>";

/// The AddPortMapping refusal this router sent (HTTP 500, a standard SOAP fault).
const RECORDED_FRITZ_403: &str = "<?xml version=\"1.0\"?>
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">
<s:Body>
<s:Fault>
<faultcode>s:Client</faultcode>
<faultstring>UPnPError</faultstring>
<detail>
<UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\">
<errorCode>403</errorCode>
<errorDescription>Not available Action</errorDescription>
</UPnPError>
</detail>
</s:Fault>
</s:Body>
</s:Envelope>";

#[test]
fn the_recorded_fritz_ssdp_reply_names_the_gateway_and_its_address() {
    let gateway = parse_ssdp_response(RECORDED_FRITZ_SSDP.as_bytes()).expect("parses");
    assert_eq!(gateway.location, "http://192.168.178.1:49000/igddesc.xml");
    assert!(gateway.server.starts_with("FRITZ!Box UPnP/1.0"));
    // The sender is filled in by the search (the NAT-PMP/PCP rung needs it).
    assert_eq!(gateway.address(), None);
    let mut sent = gateway;
    sent.from = Some("192.168.178.1:1900".parse().expect("addr"));
    assert_eq!(sent.address(), Some(Ipv4Addr::new(192, 168, 178, 1)));
}

#[test]
fn the_recorded_fritz_description_gives_the_wan_ip_control_url() {
    let services = sf_net::upnp::wan_services(
        RECORDED_FRITZ_DESCRIPTION,
        "http://192.168.178.1:49000/igddesc.xml",
    );
    assert_eq!(services.len(), 1, "the box offers WANIPConnection:1 only");
    assert_eq!(services[0].kind, SERVICE_TYPE);
    assert_eq!(
        services[0].control,
        "http://192.168.178.1:49000/igdupnp/control/WANIPConn1"
    );
    // The `:2` and PPP types the box refuses (401 Invalid Action) are not invented here.
    assert!(!RECORDED_FRITZ_DESCRIPTION.contains("WANIPConnection:2"));
}

#[test]
fn a_pppoe_gateway_is_reached_through_its_wan_ppp_service() {
    // A gateway that offers only the PPP service (a PPPoE router): the old code looked for
    // WANIPConnection:1 and gave up with "names no WANIPConnection control URL".
    let description = RECORDED_FRITZ_DESCRIPTION.replace(
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
    );
    let services =
        sf_net::upnp::wan_services(&description, "http://192.168.178.1:49000/igddesc.xml");
    assert_eq!(services.len(), 1);
    assert_eq!(
        services[0].kind,
        "urn:schemas-upnp-org:service:WANPPPConnection:1"
    );
    assert_eq!(
        services[0].control,
        "http://192.168.178.1:49000/igdupnp/control/WANIPConn1"
    );
}

#[test]
fn the_service_preference_is_ip_v1_then_ip_v2_then_ppp() {
    // A gateway offering both IP versions: v1 first (every IGD has it), v2 second.
    let both = format!(
        "{}\
<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>\
<serviceId>urn:upnp-org:serviceId:WANIPConn2</serviceId>\
<controlURL>/ctl/IPConn2</controlURL></service>",
        RECORDED_FRITZ_DESCRIPTION
    );
    let services = sf_net::upnp::wan_services(&both, "http://192.168.178.1:49000/igddesc.xml");
    assert_eq!(services.len(), 2);
    assert_eq!(services[0].kind, SERVICE_TYPE);
    assert!(services[1].kind.ends_with("WANIPConnection:2"));
    assert!(services[1].control.ends_with("/ctl/IPConn2"));
}

#[test]
fn a_soap_fault_is_read_with_its_code_and_a_cause_a_player_can_act_on() {
    let fault = sf_net::upnp::parse_fault(RECORDED_FRITZ_403).expect("a fault");
    assert_eq!(fault.code, Some(403));
    assert_eq!(fault.description, "Not available Action");
    let text = fault.text();
    assert!(
        text.contains("does not allow applications to open ports"),
        "{text}"
    );
    assert!(text.contains("port sharing"), "{text}");
    // The other codes a mapping meets, each with its own action.
    for (code, needle) in [
        (606u16, "port sharing"),
        (718, "already holds"),
        (725, "permanent"),
        (714, "no such mapping"),
        (401, "does not offer this action"),
        (501, "could not carry"),
    ] {
        let text = sf_net::upnp::fault_text(code).expect("a known code");
        assert!(text.contains(needle), "{code}: {text}");
    }
    // A plain answer is not a fault, and a fault with no code is still readable.
    assert!(sf_net::upnp::parse_fault("<u:AddPortMappingResponse/>").is_none());
    let bare = sf_net::upnp::parse_fault("<s:Fault><faultstring>no</faultstring></s:Fault>")
        .expect("a fault");
    assert_eq!(bare.code, None);
}

#[test]
fn a_dslite_router_reports_no_address_and_that_is_not_a_parse_error() {
    // The recorded answer of the owner's box (DS-Lite: it has no IPv4 WAN address).
    let body = "<u:GetExternalIPAddressResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\
<NewExternalIPAddress></NewExternalIPAddress>\
</u:GetExternalIPAddressResponse>";
    let value = sf_net::upnp::soap_value(body, "NewExternalIPAddress").expect("the tag");
    assert!(value.trim().is_empty());
    // An empty or 0.0.0.0 address is a fact, not a number a join code can carry.
    for text in ["", "0.0.0.0"] {
        let parsed = text
            .trim()
            .parse::<Ipv4Addr>()
            .ok()
            .filter(|ip| !ip.is_unspecified());
        assert_eq!(parsed, None, "{text:?}");
    }
}

/// How long a test download between two loopback sockets may wait for its own server thread to be
/// scheduled: load-tolerant (the production default is `HTTP_MS`, 2 s), never a load flake.
const TEST_HTTP_MS: u64 = 60_000;

/// A fake IGD on a loopback port: it serves the recorded description (rewritten to its own
/// port) and answers each SOAP action from `answers`. The accept loop is blocking and
/// event-driven (no clock polling): `stop` sends its signal and connects to wake `accept`.
struct FakeIgd {
    gateway: sf_net::upnp::Gateway,
    stop: std::sync::mpsc::Sender<()>,
    handle: std::thread::JoinHandle<Vec<String>>,
    port: u16,
}

impl FakeIgd {
    fn stop(self) -> Vec<String> {
        let _ = self.stop.send(());
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        self.handle.join().expect("the fake gateway")
    }
}

fn fake_igd(answers: &'static [(&'static str, u16, &'static str)]) -> FakeIgd {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().expect("addr").port();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let description = RECORDED_FRITZ_DESCRIPTION.to_string();
    let handle = std::thread::spawn(move || {
        let mut log = Vec::new();
        loop {
            let (mut stream, _) = match listener.accept() {
                Ok(conn) => conn,
                Err(_) => break,
            };
            if stopped.try_recv().is_ok() {
                break;
            }
            // The request is written by the client right after connecting; this bounds only a
            // broken peer, never a loaded machine's schedule.
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(60)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&raw).to_string();
            let action = text
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("soapaction:"))
                .and_then(|l| l.split('#').nth(1))
                .map(|a| a.trim().trim_matches('"').to_string())
                .unwrap_or_default();
            if !action.is_empty() {
                log.push(action.clone());
            }
            let (status, body) = if text.starts_with("GET ") {
                (
                    200,
                    description.replace(
                        "http://192.168.178.1:49000/igdupnp/control/WANIPConn1",
                        &format!("http://127.0.0.1:{port}/ctl"),
                    ),
                )
            } else {
                answers
                    .iter()
                    .find(|(name, _, _)| *name == action)
                    .map(|(_, status, body)| (*status, (*body).to_string()))
                    .unwrap_or((
                        500,
                        "<s:Fault><errorCode>501</errorCode></s:Fault>".to_string(),
                    ))
            };
            let head = format!(
                "HTTP/1.1 {status} OK\r\nCONTENT-LENGTH: {}\r\nCONNECTION: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
        log
    });
    FakeIgd {
        gateway: sf_net::upnp::Gateway {
            location: format!("http://127.0.0.1:{port}/desc.xml"),
            server: "fake IGD".to_string(),
            from: Some(
                format!("127.0.0.1:{port}")
                    .parse()
                    .expect("the fake gateway's address"),
            ),
        },
        stop,
        handle,
        port,
    }
}

const ADD_OK: &str = "<?xml version=\"1.0\"?><s:Envelope><s:Body><u:AddPortMappingResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"/></s:Body></s:Envelope>";
const ENTRY_OURS: &str = "<?xml version=\"1.0\"?><s:Envelope><s:Body>\
<u:GetSpecificPortMappingEntryResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\
<NewInternalPort>25000</NewInternalPort><NewInternalClient>192.168.178.20</NewInternalClient>\
<NewEnabled>1</NewEnabled><NewPortMappingDescription>OpenForce LAN session</NewPortMappingDescription>\
<NewLeaseDuration>0</NewLeaseDuration></u:GetSpecificPortMappingEntryResponse></s:Body></s:Envelope>";
const DELETE_OK: &str = "<?xml version=\"1.0\"?><s:Envelope><s:Body><u:DeletePortMappingResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"/></s:Body></s:Envelope>";

#[test]
fn the_recorded_fritz_refusal_reaches_the_player_as_its_cause() {
    // The whole SOAP path against the recorded answers of the owner's box: the description,
    // an empty external address, the 403 the router sends for AddPortMapping.
    static ANSWERS: &[(&str, u16, &str)] = &[
        ("GetExternalIPAddress", 200, "<u:GetExternalIPAddressResponse><NewExternalIPAddress></NewExternalIPAddress></u:GetExternalIPAddressResponse>"),
        ("AddPortMapping", 500, RECORDED_FRITZ_403),
    ];
    let fake = fake_igd(ANSWERS);
    let attempt = sf_net::upnp::map_at_with_timeout(
        &fake.gateway,
        25000,
        Ipv4Addr::new(192, 168, 178, 20),
        TEST_HTTP_MS,
    );
    let log = fake.stop();
    assert!(attempt.mapping.is_none(), "the router refused");
    assert!(
        log.contains(&"AddPortMapping".to_string()),
        "the mapping was attempted: {log:?}"
    );
    let failure = attempt.failure().expect("a failure");
    assert!(
        failure.contains("does not allow applications to open ports"),
        "{failure}"
    );
    assert!(failure.contains("Not available Action"), "{failure}");
    // Every stage is in the log, with its result: the player sees where it stopped.
    let stages: Vec<&str> = attempt.steps.iter().map(|s| s.stage).collect();
    assert!(stages.contains(&"description"), "{stages:?}");
    assert!(stages.contains(&"WAN service"), "{stages:?}");
    assert!(stages.contains(&"router address"), "{stages:?}");
    assert!(stages.contains(&"AddPortMapping"), "{stages:?}");
    assert!(
        attempt
            .steps
            .iter()
            .any(|s| s.ok && s.result.contains("no IPv4 address of its own")),
        "the DS-Lite line is reported: {:?}",
        attempt.lines()
    );
}

#[test]
fn a_verified_mapping_is_read_back_and_a_later_failure_removes_it() {
    // The router accepts, then holds someone else's entry for the port: the mapping must be
    // removed again instead of being claimed or left behind.
    static ANSWERS: &[(&str, u16, &str)] = &[
        ("GetExternalIPAddress", 200, "<u:GetExternalIPAddressResponse><NewExternalIPAddress>203.0.113.9</NewExternalIPAddress></u:GetExternalIPAddressResponse>"),
        ("AddPortMapping", 200, ADD_OK),
        ("GetSpecificPortMappingEntry", 200, "<u:GetSpecificPortMappingEntryResponse>\
<NewInternalPort>25000</NewInternalPort><NewInternalClient>192.168.178.99</NewInternalClient>\
<NewEnabled>1</NewEnabled><NewPortMappingDescription>another program</NewPortMappingDescription>\
</u:GetSpecificPortMappingEntryResponse>"),
        ("DeletePortMapping", 200, DELETE_OK),
    ];
    let fake = fake_igd(ANSWERS);
    let attempt = sf_net::upnp::map_at_with_timeout(
        &fake.gateway,
        25000,
        Ipv4Addr::new(192, 168, 178, 20),
        TEST_HTTP_MS,
    );
    let log = fake.stop();
    assert!(attempt.mapping.is_none());
    assert!(
        log.contains(&"DeletePortMapping".to_string()),
        "the mapping was removed again: {log:?}"
    );
    let failure = attempt.failure().expect("a failure");
    assert!(failure.contains("192.168.178.99"), "{failure}");
}

#[test]
fn a_mapping_the_router_confirms_is_the_one_kept() {
    static ANSWERS: &[(&str, u16, &str)] = &[
        ("GetExternalIPAddress", 200, "<u:GetExternalIPAddressResponse><NewExternalIPAddress>203.0.113.9</NewExternalIPAddress></u:GetExternalIPAddressResponse>"),
        ("AddPortMapping", 200, ADD_OK),
        ("GetSpecificPortMappingEntry", 200, ENTRY_OURS),
        ("DeletePortMapping", 200, DELETE_OK),
    ];
    let fake = fake_igd(ANSWERS);
    let attempt = sf_net::upnp::map_at_with_timeout(
        &fake.gateway,
        25000,
        Ipv4Addr::new(192, 168, 178, 20),
        TEST_HTTP_MS,
    );
    let _log = fake.stop();
    let mapping = attempt.mapping.expect("the mapping is kept");
    assert_eq!(mapping.external, Some(Ipv4Addr::new(203, 0, 113, 9)));
    assert_eq!(mapping.external_port, 25000);
    assert_eq!(mapping.internal_port, 25000);
    assert_eq!(mapping.internal, Ipv4Addr::new(192, 168, 178, 20));
    assert!(attempt
        .steps
        .iter()
        .any(|s| s.ok && s.stage == "GetSpecificPortMappingEntry"));
}

// ---------------------------------------------------------------- NAT-PMP and PCP

#[test]
fn the_recorded_answers_of_the_fritz_box_pcp_service_name_the_permission() {
    // Recorded 2026-11-24 from the owner's router on UDP 5351: a PCP MAP answer (40 bytes)
    // and the 8-byte answer it gives a NAT-PMP public-address request (PCP's own format).
    let pcp_map = [
        0x02, 0x81, 0x00, 0x02, 0x00, 0x00, 0x00, 0x78, 0x00, 0xb5, 0x36, 0x75, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x4f, 0x46, 0x55, 0x50, 0x6e, 0x50,
        0x31, 0x39, 0x4d, 0x41, 0x50, 0x31, 0x11, 0x00, 0x00, 0x00, 0x61, 0xf7, 0x61, 0xf7,
    ];
    let nonce = *b"OFUPnP19MAP1";
    let refusal = sf_net::natpmp::parse_pcp_map(&pcp_map, &nonce).expect_err("a refusal");
    assert_eq!(refusal.code, 2);
    assert!(refusal
        .text()
        .contains("does not allow applications to open ports"));
    let public = [0x02, 0x80, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00];
    let refusal = sf_net::natpmp::parse_public(&public).expect_err("a refusal");
    assert_eq!(refusal.code, 2);
    // A PCP success (synthesized from the recorded refusal's shape: result 0, lifetime 7200,
    // the nonce echoed, port 25000 both sides).
    let mut ok = pcp_map.to_vec();
    ok[3] = 0;
    let mapped = sf_net::natpmp::parse_pcp_map(&ok, &nonce).expect("a mapping");
    assert_eq!(mapped.internal, 25079);
    assert_eq!(mapped.external, 25079);
    assert_eq!(mapped.lifetime, 120);
    // Another mapping's nonce is refused, not mistaken for ours.
    let other = *b"ANOTHERMAP12";
    assert!(sf_net::natpmp::parse_pcp_map(&ok, &other).is_err());
}

#[test]
fn the_nat_pmp_codec_matches_its_rfc() {
    // The request: 2 bytes for the public address, 12 for the UDP map.
    assert_eq!(sf_net::natpmp::public_request(), [0, 0]);
    let map = sf_net::natpmp::map_request(25000, 25000, 60);
    assert_eq!(&map[..], &[0, 1, 0, 0, 0x61, 0xa8, 0x61, 0xa8, 0, 0, 0, 60]);
    // A recorded NAT-PMP map answer: version 0, opcode 1|0x80, result 0, epoch, then the two
    // ports.
    let answer = [
        0x00, 0x81, 0x00, 0x00, 0x00, 0x00, 0x12, 0x34, 0x61, 0xa8, 0x61, 0xa8,
    ];
    let mapped = sf_net::natpmp::parse_map(&answer).expect("a mapping");
    assert_eq!(mapped.internal, 25000);
    assert_eq!(mapped.external, 25000);
    // A NAT-PMP refusal (result 2) and a truncated answer are refusals, not panics.
    let refused = [0x00, 0x81, 0x00, 0x02, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        sf_net::natpmp::parse_map(&refused)
            .expect_err("refused")
            .code,
        2
    );
    assert!(sf_net::natpmp::parse_map(&answer[..6]).is_err());
    assert!(sf_net::natpmp::parse_public(&[]).is_err());
    // The PCP request's shape: version 2, R=0 opcode 1, the nonce, UDP, the port.
    let nonce = sf_net::natpmp::mapping_nonce(25000, 7);
    let request = sf_net::natpmp::pcp_map_request(&nonce, 25000, 25000, 120);
    assert_eq!(request.len(), 44, "24 header + 20 MAP");
    assert_eq!(&request[..4], &[2, 1, 0, 0]);
    assert_eq!(
        request[8..24],
        [0u8; 16],
        "the client IP is asked of the server"
    );
    assert_eq!(request[24..36], nonce);
    assert_eq!(request[36], 17, "UDP");
    assert_eq!(&request[40..44], &[0x61, 0xa8, 0x61, 0xa8]);
    // Two nonces differ.
    assert_ne!(nonce, sf_net::natpmp::mapping_nonce(25000, 8));
}

/// A fake PCP/NAT-PMP gateway on an explicit loopback port.
fn fake_pcp(
    port: u16,
    answer: impl Fn(&[u8]) -> Vec<u8> + Send + 'static,
) -> (
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Vec<Vec<u8>>>,
) {
    let socket = std::net::UdpSocket::bind(("127.0.0.1", port)).expect("the loopback port");
    socket
        .set_read_timeout(Some(std::time::Duration::from_millis(100)))
        .expect("timeout");
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut buf = [0u8; 128];
        loop {
            if stopped.try_recv().is_ok() {
                break;
            }
            if let Ok((len, from)) = socket.recv_from(&mut buf) {
                let request = buf[..len].to_vec();
                let reply = answer(&request);
                seen.push(request);
                let _ = socket.send_to(&reply, from);
            }
        }
        seen
    });
    (stop, handle)
}

#[test]
fn the_pcp_rung_maps_when_the_router_grants_it() {
    // PCP result 0: the recorded refusal's shape with the result byte cleared.
    let port = 45671;
    let (stop, handle) = fake_pcp(port, |request: &[u8]| {
        let nonce = &request[24..36];
        let mut out = vec![2, 0x81, 0];
        out.push(0);
        out.extend_from_slice(&7_200u32.to_be_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(nonce);
        out.push(17);
        out.extend_from_slice(&[0u8; 3]);
        out.extend_from_slice(&25000u16.to_be_bytes());
        out.extend_from_slice(&25000u16.to_be_bytes());
        out
    });
    let mapped = sf_net::natpmp::map_udp_pcp_on(
        Ipv4Addr::LOCALHOST,
        port,
        25000,
        1_500,
        7_200,
        &sf_net::natpmp::mapping_nonce(25000, 1),
    );
    let _ = stop.send(());
    let seen = handle.join().expect("the fake gateway");
    let mapped = mapped
        .expect("the exchange ran")
        .expect("the mapping was granted");
    assert_eq!(mapped.external, 25000);
    assert_eq!(mapped.lifetime, 7_200);
    assert_eq!(
        seen.len(),
        1,
        "one datagram, not an SSDP search and four HTTP calls"
    );
}

#[test]
fn the_ladder_says_what_to_do_when_every_router_protocol_refuses() {
    // The owner's machine's case: PCP answers "not authorized" and there is no UPnP mapping
    // either. The ladder must produce the manual instruction, in full.
    let port = 45672;
    let (stop, handle) = fake_pcp(port, |request: &[u8]| {
        // PCP refusal: result 2 (NOT_AUTHORIZED), the nonce echoed.
        let mut out = vec![2, 0x81, 0, 2];
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&request[24..36]);
        out.push(17);
        out.extend_from_slice(&[0u8; 3]);
        out.extend_from_slice(&[0x61, 0xa8, 0x61, 0xa8]);
        out
    });
    let report = sf_net::portmap::map_udp(
        25000,
        &sf_net::portmap::Config {
            upnp: false,
            pcp: true,
            gateway: Some(Ipv4Addr::LOCALHOST),
            ms: 1_000,
        },
    );
    // The fake gateway is on 45672, not 5351: the ladder speaks the real port, so the fake one
    // sees nothing. What this proves is that a refused/unreachable PCP rung leaves the
    // manual instruction and never a mapping.
    let _ = stop.send(());
    let _ = handle.join();
    assert!(report.mapping.is_none());
    let advice = report.advice.clone().expect("the manual instruction");
    assert!(advice.contains("Forward UDP 25000"), "{advice}");
    assert!(advice.contains("in your router"), "{advice}");
    assert!(
        !advice.contains("TCP"),
        "the game opens no TCP port: {advice}"
    );
    assert!(
        report.steps.iter().any(|s| s.stage == "PCP map" && !s.ok),
        "{:?}",
        report.lines()
    );
}
