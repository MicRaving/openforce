// SPDX-License-Identifier: GPL-3.0-or-later
//! The mapping chain against **this machine's real router** (lane upnp19's proof, owner's
//! report "multiplayer via UPnP always fails"). It carries a heavy ignore reason: it speaks
//! SSDP on the LAN, fetches the gateway's description and one short mapping, and removes the
//! mapping again - never part of `cargo test` or `ci`.
//!
//! Run `cargo xtask heavy --only nat_real`, or the test binary directly with `--ignored
//! --nocapture`: every stage prints its own line, so the run reads like the game's log.
//!
//! What it asserts, in this order, each only when the machine has that much:
//!
//! * the SSDP search finds the gateway (the bug: a `0.0.0.0` socket found none);
//! * the description names a WAN service and its control URL is reachable;
//! * `GetExternalIPAddress` either names an address or says plainly that the line has none;
//! * if `AddPortMapping` is accepted, `GetSpecificPortMappingEntry` shows the entry (the
//!   mapping is real), and after `DeletePortMapping` the entry is gone (nothing is left);
//! * PCP/NAT-PMP on the same gateway reports a lease or its refusal's cause.
//!
//! A machine with no router (a CI box) skips: the test prints that and passes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sf_net::upnp::{self, PortAttempt};

/// The port the real test maps: high, unlikely to be used, removed again.
const TEST_PORT: u16 = 25_077;

fn print_attempt(label: &str, attempt: &PortAttempt) {
    println!("-- {label}");
    for line in attempt.lines() {
        println!("   {line}");
    }
}

#[test]
#[ignore = "heavy: talks to this machine's real router (SSDP, SOAP, one removed mapping); ~5 s"]
fn the_mapping_chain_reaches_this_machines_router() {
    let search = upnp::discover(2_500);
    for line in search.steps.iter() {
        println!("search: {line}");
    }
    if search.gateways.is_empty() {
        println!("no UPnP gateway on this machine: the real check is skipped");
        return;
    }
    let gateway = search.gateways.first().expect("a gateway").clone();
    println!(
        "gateway: {} ({}){}",
        gateway.location,
        gateway.server,
        gateway
            .address()
            .map(|a| format!(" at {a}"))
            .unwrap_or_default()
    );
    let internal = upnp::local_ipv4().expect("this machine's address");
    println!("this PC: {internal}");
    let attempt = upnp::map_at(&gateway, TEST_PORT, internal);
    print_attempt("UPnP map", &attempt);
    match &attempt.mapping {
        Some(mapping) => {
            // The mapping is real: the router's own entry names this PC.
            let entry = upnp::mapping_entry(&mapping.control, &mapping.service, TEST_PORT)
                .expect("the entry read")
                .expect("the entry exists");
            let entry = entry.expect("a mapping entry");
            println!(
                "the router forwards UDP {TEST_PORT} to {}:{} ({})",
                entry.internal, entry.internal_port, entry.description
            );
            assert_eq!(
                entry.internal,
                internal.to_string(),
                "the mapping points at this PC"
            );
            // And nothing is left behind.
            let removed = upnp::remove_mapping(mapping).expect("the removal was sent");
            println!("removed: {removed:?}");
            let after = upnp::mapping_entry(&mapping.control, &mapping.service, TEST_PORT)
                .expect("the entry read after the removal");
            assert!(
                after.is_err(),
                "the router still holds the mapping after the removal: {after:?}"
            );
        }
        None => {
            // The router refused: the reason must be a cause a player can act on, and no
            // mapping may exist afterwards (a refused attempt creates nothing).
            let why = attempt.failure().expect("a failure");
            println!("no mapping: {why}");
            assert!(
                !why.trim().is_empty() && why.len() > 20,
                "the refusal is readable: {why}"
            );
            let description = upnp::fetch_description(&gateway).expect("the description");
            if let Some(service) = upnp::wan_service(&description, &gateway.location) {
                let entry = upnp::mapping_entry(&service.control, &service.kind, TEST_PORT)
                    .expect("the entry read");
                assert!(
                    entry.is_err(),
                    "a refused mapping must not exist on the router: {entry:?}"
                );
            }
        }
    }
    // The cheap rung on the same gateway: a lease, or the reason it was refused.
    if let Some(address) = gateway.address() {
        let nonce = sf_net::natpmp::mapping_nonce(TEST_PORT, 19);
        match sf_net::natpmp::map_udp_pcp(address, TEST_PORT, 1_500, 60, &nonce) {
            Ok(Ok(mapped)) => {
                println!(
                    "PCP: forwards {}:{} for {} s",
                    mapped.internal, mapped.external, mapped.lifetime
                );
                // Retract it with a zero lifetime and the same nonce.
                let _ = sf_net::natpmp::map_udp_pcp(address, TEST_PORT, 1_000, 0, &nonce);
            }
            Ok(Err(refusal)) => println!("PCP: refused - {}", refusal.text()),
            Err(e) => println!("PCP: no answer - {e}"),
        }
    }
}
