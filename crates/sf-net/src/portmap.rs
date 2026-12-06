// SPDX-License-Identifier: GPL-3.0-or-later
//! The port ladder (MP-01-18): UPnP IGD first, then PCP/NAT-PMP, then the manual forward the
//! lobby tells the player. Every rung reports what it did and why it stopped, so a player
//! reads the cause instead of a silent "the connection failed" (the owner's bug report, lane
//! upnp19).
//!
//! The ladder's rules, from what the two protocols can and cannot do:
//!
//! * A router that refuses UPnP's `AddPortMapping` often refuses PCP for the *same* reason
//!   (its port-sharing switch is off - the owner's FRITZ!Box answers `403 Not available
//!   Action` to UPnP and `NOT_AUTHORIZED` to PCP). The ladder still asks, because the two
//!   settings are separate on some routers, and because PCP reports the cause in two
//!   datagrams where UPnP needs an SSDP search and an HTTP fetch.
//! * A gateway that reports **no IPv4 address of its own** (DS-Lite, carrier NAT) cannot have
//!   a port forwarded *for the internet's IPv4 side*: the mapping is still made (it is free
//!   and it works for the carrier's own CGNAT addresses) but the line says plainly that a
//!   forwarded port is not reachable from the internet on this connection.
//! * Nothing is left behind: the caller drops [`PortGuard`], which removes whichever rung
//!   made the mapping.

use std::net::Ipv4Addr;

use sf_core::error::R;

use crate::natpmp;
use crate::upnp::{self, Mapping, Step};

/// What one run of the ladder may do, and where its gateway is when the caller knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Ask the router over UPnP (the `Net.Upnp` setting).
    pub upnp: bool,
    /// Ask the router over PCP/NAT-PMP (cheap: no SSDP, no HTTP).
    pub pcp: bool,
    /// A gateway the caller already knows (the tests' loopback server; a LAN host's
    /// remembered gateway). `None` asks SSDP, then guesses `x.y.z.1`.
    pub gateway: Option<Ipv4Addr>,
    /// The whole run's time budget.
    pub ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            upnp: true,
            pcp: true,
            gateway: None,
            ms: 2_500,
        }
    }
}

/// Which rung made the mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    /// UPnP IGD (`DeletePortMapping` removes it).
    Upnp(Mapping),
    /// PCP's MAP opcode (the lease runs out; PCP has no delete, a zero-lifetime map retracts).
    Pcp {
        /// The gateway that granted it.
        gateway: Ipv4Addr,
        /// The nonce the mapping holds.
        nonce: [u8; 12],
    },
    /// NAT-PMP's opcode 1 (a zero-lifetime UDP map retracts it).
    NatPmp {
        /// The gateway that granted it.
        gateway: Ipv4Addr,
    },
}

/// A port mapped on the internet side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedPort {
    /// The internal port (the session's own).
    pub internal: u16,
    /// The external port the router forwards.
    pub external: u16,
    /// The router's internet address, when it has one.
    pub address: Option<Ipv4Addr>,
    /// The lease granted (0 for a permanent UPnP entry).
    pub lifetime: u32,
    /// Which rung made it.
    pub how: How,
}

impl MappedPort {
    /// The protocol that made the mapping.
    pub fn rung(&self) -> &'static str {
        match &self.how {
            How::Upnp(_) => "UPnP",
            How::Pcp { .. } => "PCP",
            How::NatPmp { .. } => "NAT-PMP",
        }
    }

    /// The log's line for a mapping.
    pub fn line(&self) -> String {
        let rung = self.rung();
        let address = self.address.map_or_else(
            || "no internet (IPv4) address on this line".to_string(),
            |ip| format!("internet address {ip}"),
        );
        format!(
            "router: {rung} forwards UDP {} to this PC's {} ({address})",
            self.external, self.internal
        )
    }
}

/// A whole run: the mapped port if one exists, every stage, and the advice when none does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The stages, in order.
    pub steps: Vec<Step>,
    /// The mapping, when a rung made one.
    pub mapping: Option<MappedPort>,
    /// What to do instead, when nothing mapped (the manual forward, in the player's words).
    pub advice: Option<String>,
    /// This PC's IPv4 address, when it has one (what the manual forward names).
    pub internal: Option<Ipv4Addr>,
}

impl Report {
    /// The log's lines, one per stage.
    pub fn lines(&self) -> Vec<String> {
        self.steps.iter().map(|s| s.to_string()).collect()
    }

    /// The first stage that failed, in its own words.
    pub fn failure(&self) -> Option<String> {
        self.steps
            .iter()
            .find(|s| !s.ok)
            .map(|s| format!("{}: {}", s.stage, s.result))
    }
}

/// Run the ladder for `port` (the session's UDP port; the same port inside and outside).
pub fn map_udp(port: u16, config: &Config) -> Report {
    let mut report = Report::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(config.ms.max(500));
    let internal = match upnp::local_ipv4() {
        Ok(ip) => ip,
        Err(e) => {
            report.steps.push(Step::failed(
                "this PC's address",
                "the route to the internet",
                e.to_string(),
            ));
            report.advice = Some(manual_forward(port, None));
            return report;
        }
    };
    report.internal = Some(internal);
    report.steps.push(Step::ok(
        "this PC's address",
        internal.to_string(),
        "the address the router must forward to",
    ));
    let mut gateway: Option<Ipv4Addr> = config.gateway;
    // A caller that named a gateway has already found it (a test's loopback box, a lobby's
    // remembered one): no SSDP search is sent on that machine's LAN.
    if config.upnp && config.gateway.is_none() {
        let search = upnp::discover(remaining(deadline));
        report.steps.extend(search.steps.iter().cloned());
        if let Some(found) = search.gateways.first() {
            if gateway.is_none() {
                gateway = found.address();
            }
            for candidate in &search.gateways {
                let attempt = upnp::map_at(candidate, port, internal);
                report.steps.extend(attempt.steps.iter().cloned());
                if let Some(mapping) = attempt.mapping {
                    report.mapping = Some(MappedPort {
                        internal: mapping.internal_port,
                        external: mapping.external_port,
                        address: mapping.external,
                        lifetime: mapping.lease,
                        how: How::Upnp(mapping),
                    });
                    break;
                }
            }
        }
    }
    if report.mapping.is_none() && config.pcp {
        let gateway = gateway.unwrap_or_else(|| upnp::gateway_hint(internal));
        pcp_rung(&mut report, gateway, port, internal, deadline);
    }
    if report.mapping.is_none() {
        report.advice = Some(manual_forward(port, Some(internal)));
    }
    report
}

/// The PCP rung, then NAT-PMP's if PCP was refused as unsupported.
fn pcp_rung(
    report: &mut Report,
    gateway: Ipv4Addr,
    port: u16,
    internal: Ipv4Addr,
    deadline: std::time::Instant,
) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1);
    let budget = remaining(deadline).min(800);
    let nonce = natpmp::mapping_nonce(port, seed);
    match natpmp::map_udp_pcp(gateway, port, budget, natpmp::DEFAULT_LIFETIME, &nonce) {
        Ok(Ok(mapped)) => {
            report.steps.push(Step::ok(
                "PCP map",
                format!("{gateway} UDP {port}"),
                format!(
                    "the router forwards port {} for {} s",
                    mapped.external, mapped.lifetime
                ),
            ));
            report.mapping = Some(MappedPort {
                internal: mapped.internal,
                external: mapped.external,
                address: None,
                lifetime: mapped.lifetime,
                how: How::Pcp { gateway, nonce },
            });
            return;
        }
        Ok(Err(refusal)) => {
            report.steps.push(Step::failed(
                "PCP map",
                format!("{gateway} UDP {port}"),
                refusal.text(),
            ));
            if refusal.code != 4 && refusal.code != 1 {
                // A refusal with a reason (authorization, resources) is the answer; NAT-PMP
                // would say the same. Still try it once: the settings differ on some boxes.
            }
        }
        Err(e) => {
            report.steps.push(Step::failed(
                "PCP map",
                format!("{gateway} UDP {port}"),
                e.to_string(),
            ));
        }
    }
    match natpmp::map_udp(
        gateway,
        port,
        remaining(deadline).min(600),
        natpmp::DEFAULT_LIFETIME,
    ) {
        Ok(Ok(mapped)) => {
            report.steps.push(Step::ok(
                "NAT-PMP map",
                format!("{gateway} UDP {port}"),
                format!("the router forwards port {}", mapped.external),
            ));
            report.mapping = Some(MappedPort {
                internal: mapped.internal,
                external: mapped.external,
                address: None,
                lifetime: mapped.lifetime,
                how: How::NatPmp { gateway },
            });
        }
        Ok(Err(refusal)) => report.steps.push(Step::failed(
            "NAT-PMP map",
            format!("{gateway} UDP {port}"),
            refusal.text(),
        )),
        Err(e) => report.steps.push(Step::failed(
            "NAT-PMP map",
            format!("{gateway} UDP {port}"),
            e.to_string(),
        )),
    }
    let _ = internal;
}

/// The milliseconds left of `deadline` (at least a call's own minimum).
fn remaining(deadline: std::time::Instant) -> u64 {
    deadline
        .saturating_duration_since(std::time::Instant::now())
        .as_millis()
        .try_into()
        .unwrap_or(0)
}

/// A mapping that removes itself: the lobby holds one while it hosts, and every exit path -
/// leaving the lobby, the session's end, the window closing, an unwinding error - drops it.
/// A crash is the one path that leaks; a UPnP entry dies with the router's next boot, a
/// PCP/NAT-PMP lease runs out by itself.
#[derive(Debug)]
pub struct PortGuard {
    mapping: Option<MappedPort>,
}

impl PortGuard {
    /// Hold `mapping` until drop.
    pub fn new(mapping: MappedPort) -> Self {
        PortGuard {
            mapping: Some(mapping),
        }
    }

    /// The mapping held.
    pub fn mapping(&self) -> Option<&MappedPort> {
        self.mapping.as_ref()
    }

    /// Remove the mapping now (idempotent).
    pub fn release(&mut self) -> R<()> {
        match self.mapping.take() {
            Some(m) => release(&m),
            None => Ok(()),
        }
    }
}

impl Drop for PortGuard {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// The manual forward's sentence, `{port}` and `{ip}` filled in (the lobby translates it). The
/// session is UDP only: the game opens no TCP port.
pub const MANUAL_FORWARD: &str =
    "Forward UDP {port} to {ip} in your router, or allow port sharing for this PC.";

/// What `{ip}` says when this PC has no IPv4 address to name.
pub const THIS_PC: &str = "this PC's IPv4 address";

/// Where a FRITZ!Box keeps the two switches, in AVM's own menu names (knowledge base #894
/// "Setting up automatic port sharing" and #893 "Configuring static port sharing", current
/// FRITZ!OS; models differ in the longer name of the checkbox). "Allow access for
/// applications" is not one of them: that switch is the box's TR-064 settings access.
pub const FRITZ_HINT: &str =
    "FRITZ!Box: Home Network > Network > Network Connections > edit this PC > 'Permit \
     independent port sharing for this device' (on some models '... and clearing and \
     restoring the internet connection ...'). By hand: Internet > Permit Access > Port \
     Sharing > Add Device for Sharing.";

/// The manual forward, in a player's words: what to forward and to where.
pub fn manual_forward(port: u16, internal: Option<Ipv4Addr>) -> String {
    let to = internal.map_or_else(|| THIS_PC.to_string(), |ip| ip.to_string());
    MANUAL_FORWARD
        .replace("{port}", &port.to_string())
        .replace("{ip}", &to)
}

/// The ladder's report for a router that refuses `AddPortMapping` with UPnP error `code`,
/// without asking any router: the scenarios' stand-in for a refusing box. 403 `Not available
/// Action` is the owner's FRITZ!Box's recorded answer; 606 `Action not authorized` is the
/// device architecture's name for the same refusal. `None` for another code.
pub fn recorded_refusal(code: u16, port: u16, internal: Ipv4Addr) -> Option<Report> {
    let description = match code {
        403 => "Not available Action",
        606 => "Action not authorized",
        _ => return None,
    };
    let fault = upnp::Fault {
        code: Some(code),
        description: description.to_string(),
    };
    Some(Report {
        steps: vec![
            Step::ok(
                "this PC's address",
                internal.to_string(),
                "the address the router must forward to",
            ),
            Step::failed(
                "AddPortMapping",
                format!("recorded router, UDP {port}"),
                fault.text(),
            ),
        ],
        mapping: None,
        advice: Some(manual_forward(port, Some(internal))),
        internal: Some(internal),
    })
}

/// Remove a mapping made by [`map_udp`] (idempotent, best effort: a PCP/NAT-PMP mapping is
/// also retracted with a zero lifetime).
pub fn release(mapping: &MappedPort) -> R<()> {
    match &mapping.how {
        How::Upnp(upnp_mapping) => {
            let outcome = upnp::remove_mapping(upnp_mapping)?;
            outcome.map_err(|fault| {
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(fault.text())
            })
        }
        How::Pcp { gateway, nonce } => {
            // PCP has no delete: a MAP with lifetime 0 retracts the mapping.
            let outcome = natpmp::map_udp_pcp(*gateway, mapping.internal, 600, 0, nonce)?;
            outcome.map(|_| ()).map_err(|refusal| {
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(refusal.text())
            })
        }
        How::NatPmp { gateway } => {
            let outcome = natpmp::map_udp(*gateway, mapping.internal, 600, 0)?;
            outcome.map(|_| ()).map_err(|refusal| {
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(refusal.text())
            })
        }
    }
}
