// SPDX-License-Identifier: GPL-3.0-or-later
//! The lobby's network box (OURS, MP-01-R26-netui29): what a hosting player has to pass on
//! and to do - the join code, this PC's addresses, the router's refusal with the manual forward,
//! the router's kind - in a fixed order that is never cut. The join code stays at the top beside
//! its Copy button; the rows under it that do not fit go to further pages behind a More button,
//! and the long technical reason is behind Details.
//!
//! The texts are keys of `assets/own_text.json` (English is the key); the shell translates and
//! fills them, the panel only lays them out.

use crate::freegame::wrap;

/// The caption over the host's code, and over a joiner's.
pub const JOIN_CODE: &str = "Join code";
pub const ANSWER_CODE: &str = "Answer code";
pub const COPY_CODE: &str = "Copy code";
pub const DETAILS: &str = "Details";
/// The Details button while the details show (the original's own word, row 4411).
pub const CLOSE: &str = "Close";
/// The button and mark of rows that do not fit.
pub const MORE: &str = "More...";
/// Before this PC's first address.
pub const DIRECT_IP: &str = "Join by direct IP";
pub const REFUSED: &str = "The router did not open the port automatically.";
pub const UPNP_OFF: &str = "Automatic port forwarding is off (Net.Upnp: 0).";
/// `sf_net::portmap::MANUAL_FORWARD` and `THIS_PC`.
pub const MANUAL_FORWARD: &str =
    "Forward UDP {port} to {ip} in your router, or allow port sharing for this PC.";
pub const THIS_PC: &str = "this PC's IPv4 address";
/// `sf_net::portmap::FRITZ_HINT`.
pub const FRITZ_HINT: &str =
    "FRITZ!Box: Home Network > Network > Network Connections > edit this PC > 'Permit \
     independent port sharing for this device' (on some models '... and clearing and \
     restoring the internet connection ...'). By hand: Internet > Permit Access > Port \
     Sharing > Add Device for Sharing.";
pub const MAPPED: &str = "The router forwards UDP {port} to this PC ({rung}).";
pub const INTERNET_ADDRESS: &str = "Internet address: {ip}";
pub const NO_WAN: &str =
    "The router has no internet (IPv4) address of its own (DS-Lite or carrier NAT): a \
     forwarded port cannot be reached from the internet on this line.";
pub const IPV6_ONLY: &str =
    "This PC's route is IPv6: the join code needs IPv4. A joiner on this LAN types the \
     address above.";
/// `sf_net::punch::NatKind::notice`, in the three kinds.
pub const NAT_UNKNOWN: &str =
    "no STUN server answered: internet play is unavailable; LAN and direct IP work";
pub const NAT_CONE: &str = "your router passes the join code's hole punch";
pub const NAT_SYMMETRIC: &str =
    "your router keeps a separate mapping for every destination (symmetric NAT): the join \
     code may not get through; use LAN play or direct IP";
pub const PORT_STILL_WORKS: &str = "The forwarded port still works.";
pub const SEND_CODE: &str = "Send the code: the joiner pastes it into Join at.";
pub const HOST_HANGS: &str =
    "If the join hangs, paste the joiner's answer code into the chat line.";
pub const JOINER_HANGS: &str = "If the join hangs, copy the answer code and send it to the host.";
pub const JOINING: &str = "Joining {target}";
pub const ASKING_ROUTER: &str = "Asking the router and the STUN servers ...";
pub const ASKING_STUN: &str = "Asking the STUN servers, then punching toward the host ...";
pub const PUNCHING: &str = "Punching toward the joiner's answer code.";
pub const OTHER_LOBBY: &str = "That answer code belongs to another lobby (another join code).";
pub const FIREWALL: &str = "Windows firewall: allow OpenForce (inbound UDP {port}).";
pub const ON_CLIPBOARD: &str = "The code is on the clipboard.";

/// Every key above (`own_text`'s test asks for each in every language).
pub const TEXTS: [&str; 30] = [
    JOIN_CODE,
    ANSWER_CODE,
    COPY_CODE,
    DETAILS,
    CLOSE,
    MORE,
    DIRECT_IP,
    REFUSED,
    UPNP_OFF,
    MANUAL_FORWARD,
    THIS_PC,
    FRITZ_HINT,
    MAPPED,
    INTERNET_ADDRESS,
    NO_WAN,
    IPV6_ONLY,
    NAT_UNKNOWN,
    NAT_CONE,
    NAT_SYMMETRIC,
    PORT_STILL_WORKS,
    SEND_CODE,
    HOST_HANGS,
    JOINER_HANGS,
    JOINING,
    ASKING_ROUTER,
    ASKING_STUN,
    PUNCHING,
    OTHER_LOBBY,
    FIREWALL,
    ON_CLIPBOARD,
];

/// A row's characters at most (the box is 475 px wide; the label font's advance is near 7 px).
pub const WRAP: usize = 60;
/// The rows under the code that one page holds (above the lower frame's dividing line).
pub const PAGE_ROWS: usize = 9;

/// What the box shows besides the code (which `LobbyView::code` holds), already in the player's
/// language. The fields are drawn in this order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetBox {
    /// "Join code" or "Answer code".
    pub code_label: String,
    /// This PC's addresses, `address:port`.
    pub addresses: Vec<String>,
    /// The router did not open the port, or the host refused the join.
    pub warning: Option<String>,
    /// What to do instead: the manual forward.
    pub advice: Option<String>,
    /// The router's kind.
    pub nat: Option<String>,
    /// Every other line, the more urgent first.
    pub notes: Vec<String>,
    /// The long technical reason, behind the Details button.
    pub details: Vec<String>,
}

/// How a row is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Warning,
    Advice,
    Muted,
}

impl NetBox {
    /// Everything but the details as one text, in the box's order (the `mp.notice` probe).
    pub fn flat(&self, code: Option<&str>) -> String {
        let mut out = Vec::new();
        if let Some(code) = code {
            out.push(format!("{}: {code}", self.code_label));
        }
        if !self.addresses.is_empty() {
            out.push(format!(
                "{}: {}",
                crate::own_text::tr(DIRECT_IP),
                self.addresses.join("\n")
            ));
        }
        out.extend(self.warning.clone());
        out.extend(self.advice.clone());
        out.extend(self.nat.clone());
        out.extend(self.notes.iter().cloned());
        out.join("\n")
    }

    /// The rows under the code: the details when `details`, else the addresses, the warning, the
    /// advice, the router's kind, `status` (the lobby's own lines) and the notes. Nothing is
    /// dropped here; [`page`] says which rows show.
    pub fn rows(&self, status: &[String], details: bool) -> Vec<(String, Tone)> {
        let mut out = Vec::new();
        let mut put = |text: &str, tone: Tone| {
            out.extend(wrap(text, WRAP).into_iter().map(|line| (line, tone)));
        };
        if details {
            for line in &self.details {
                put(line, Tone::Muted);
            }
            return out;
        }
        for (i, address) in self.addresses.iter().enumerate() {
            if i == 0 {
                put(
                    &format!("{}: {address}", crate::own_text::tr(DIRECT_IP)),
                    Tone::Plain,
                );
            } else {
                put(address, Tone::Plain);
            }
        }
        if let Some(text) = &self.warning {
            put(text, Tone::Warning);
        }
        if let Some(text) = &self.advice {
            put(text, Tone::Advice);
        }
        if let Some(text) = &self.nat {
            put(text, Tone::Plain);
        }
        for line in status {
            put(line, Tone::Plain);
        }
        for line in &self.notes {
            put(line, Tone::Muted);
        }
        out
    }
}

/// The page of `rows` that starts at `first`, `room` rows high: its range, and whether there are
/// rows on another page (the caller then shows the More mark). A `first` past the end shows the
/// first page.
pub fn page(rows: usize, first: usize, room: usize) -> (std::ops::Range<usize>, bool) {
    let room = room.max(1);
    let first = if first < rows { first } else { 0 };
    (first..rows.min(first + room), rows > room)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hosting player behind a refusing router, with the longest lines there are.
    fn refused() -> NetBox {
        NetBox {
            code_label: JOIN_CODE.into(),
            addresses: vec![
                "192.168.178.165:25000".into(),
                "[2001:db8:1234:5678:9abc:def0:1234:5678]:25000".into(),
            ],
            warning: Some(REFUSED.into()),
            advice: Some(
                MANUAL_FORWARD
                    .replace("{port}", "25000")
                    .replace("{ip}", "192.168.178.165"),
            ),
            nat: Some(NAT_SYMMETRIC.into()),
            notes: vec![
                SEND_CODE.into(),
                HOST_HANGS.into(),
                FIREWALL.replace("{port}", "25000"),
            ],
            details: vec![format!("router: {}", "x ".repeat(150)), FRITZ_HINT.into()],
        }
    }

    /// The addresses, the refusal, the advice and the router's kind are whole on the first page,
    /// and every later row is reachable by paging. The canvas is 1024 x 768 at every window size
    /// (1280x720 and 1920x1080 scale it), so one layout serves both.
    #[test]
    fn the_box_never_cuts_the_advice() {
        let net = refused();
        let status = ["waiting for a player to take the open seat".to_string()];
        let rows = net.rows(&status, false);
        let (first, more) = page(rows.len(), 0, PAGE_ROWS);
        let shown: Vec<&str> = rows[first.clone()].iter().map(|r| r.0.as_str()).collect();
        let text = shown.join(" ");
        for want in [
            "192.168.178.165:25000",
            REFUSED,
            "Forward UDP 25000 to 192.168.178.165 in your router, or allow port sharing for this PC.",
            "use LAN play or direct IP",
        ] {
            assert!(text.contains(want), "{want} is not on the first page: {text}");
        }
        let mut seen = Vec::new();
        let mut at = 0;
        loop {
            let (range, _) = page(rows.len(), at, PAGE_ROWS);
            at = range.end;
            seen.extend_from_slice(&rows[range]);
            if at >= rows.len() {
                break;
            }
        }
        assert_eq!(seen, rows);
        assert_eq!(more, rows.len() > PAGE_ROWS);
        assert!(rows.iter().all(|r| r.0.chars().count() <= WRAP), "{rows:?}");
        // The details page too, with the whole router hint.
        let details: String = net
            .rows(&status, true)
            .into_iter()
            .map(|r| r.0)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(details.contains("Add Device for Sharing."), "{details}");
    }

    #[test]
    fn pages_cover_the_rows_and_wrap_around() {
        assert_eq!(page(5, 0, 11), (0..5, false));
        assert_eq!(page(9, 0, PAGE_ROWS), (0..9, false));
        assert_eq!(page(14, 0, 11), (0..11, true));
        assert_eq!(page(14, 11, 11), (11..14, true));
        assert_eq!(page(14, 22, 11), (0..11, true));
    }
}
