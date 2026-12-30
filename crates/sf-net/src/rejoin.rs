// SPDX-License-Identifier: GPL-3.0-or-later
//! Who may rejoin a running game (brief phase P8, MP-01-21): the host's judgement of a `Hello`
//! that arrives while the game runs. The lobby is over, so a stranger cannot take a seat;
//! what a returning player can do is take back **its own** - the seat of a human whose
//! datagrams stopped - and it proves who it is the way the lobby did: the same handshake
//! (version, rules hash, map hash, password) and the name it joined under. LAN play trusts its
//! peers (MP-01): this keeps a stranger and a still-connected player's seat apart, it is not a
//! secret against a capture.

use crate::proto::{Message, Refusal, PROTOCOL_VERSION};

/// What the host checks a returning player against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect {
    pub rules_hash: u64,
    pub map_hash: u64,
    /// The three files the lobby's handshake compares beside the map (NET-01-01): the running
    /// executable and the install's `gamedata.cff` and `jobdata.des`.
    pub exe_hash: u64,
    pub gamedata_hash: u64,
    pub jobdata_hash: u64,
    /// The lobby's password hash (0 for none).
    pub password: u64,
}

/// The host's decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The player takes back this owner's seat.
    Accept { owner: u16 },
    /// Refused, with the reason and the line the player reads.
    Refuse { reason: Refusal, text: String },
}

fn refuse(reason: Refusal, text: impl Into<String>) -> Verdict {
    Verdict::Refuse {
        reason,
        text: text.into(),
    }
}

/// Judge a `Hello` against the running game. `humans` are the game's human seats
/// `(owner, name)` as the lobby named them; `silent` are the owners not heard for the drop
/// threshold. The host's own seat (`host_owner`) and a seat whose player is still talking are
/// never given away.
pub fn judge(
    hello: &Message,
    expect: &Expect,
    humans: &[(u16, String)],
    silent: &[u16],
    host_owner: u16,
) -> Verdict {
    let Message::Hello {
        version,
        rules_hash,
        map_hash,
        name,
        password,
        exe_hash,
        gamedata_hash,
        jobdata_hash,
        sync_check,
        sync_steps,
        ..
    } = hello
    else {
        return refuse(Refusal::Other, "not a join request");
    };
    if *version != PROTOCOL_VERSION {
        return refuse(
            Refusal::Version,
            format!("the game runs protocol {PROTOCOL_VERSION}, this is {version}"),
        );
    }
    // The sync-check setting and its steps, as the lobby's connect compares them (MP-01-15).
    if *sync_check != crate::proto::SYNC_CHECK {
        return refuse(
            Refusal::SyncCheck,
            "this install runs another sync-check setting",
        );
    }
    if *sync_steps != crate::proto::SYNC_STEPS {
        return refuse(
            Refusal::SyncCheckSteps,
            "this install runs another sync-check interval",
        );
    }
    if *rules_hash != expect.rules_hash {
        return refuse(
            Refusal::Rules,
            "this install plays other rules than the game",
        );
    }
    if *map_hash != expect.map_hash {
        return refuse(
            Refusal::Map,
            "this install has another copy of the game's map",
        );
    }
    // The three files the lobby checks (NET-01-01): a returning player must run the same game.
    for (theirs, ours, reason, name) in [
        (
            *exe_hash,
            expect.exe_hash,
            Refusal::Exe,
            "the game's executable",
        ),
        (
            *gamedata_hash,
            expect.gamedata_hash,
            Refusal::Gamedata,
            "the game's data/gamedata.cff",
        ),
        (
            *jobdata_hash,
            expect.jobdata_hash,
            Refusal::Jobdata,
            "the game's data/jobdata.des",
        ),
    ] {
        if theirs != ours || theirs == 0 {
            return refuse(
                reason,
                format!("this install has another {name} than the running game's"),
            );
        }
    }
    if expect.password != 0 && *password != expect.password {
        return refuse(Refusal::Password, "the game's password is wrong");
    }
    let wanted = name.trim().to_lowercase();
    let same_name: Vec<u16> = humans
        .iter()
        .filter(|(owner, n)| *owner != host_owner && n.trim().to_lowercase() == wanted)
        .map(|(owner, _)| *owner)
        .collect();
    if same_name.is_empty() {
        return refuse(
            Refusal::Other,
            format!("the game is running and no player named {name} was in it"),
        );
    }
    match same_name.iter().copied().find(|o| silent.contains(o)) {
        Some(owner) => Verdict::Accept { owner },
        None => refuse(
            Refusal::Other,
            format!("{name} is still connected to the game"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(name: &str, map_hash: u64, password: u64) -> Message {
        Message::Hello {
            version: PROTOCOL_VERSION,
            rules_hash: 7,
            map_hash,
            seat_count: 4,
            name: name.to_string(),
            nonce: 1,
            password,
            exe_hash: 0xE1,
            gamedata_hash: 0xDA7A,
            jobdata_hash: 0x10B,
            sync_check: crate::proto::SYNC_CHECK,
            sync_steps: crate::proto::SYNC_STEPS,
            mods_hash: 0,
            mods_override: false,
        }
    }

    fn humans() -> Vec<(u16, String)> {
        vec![
            (1, "Host".to_string()),
            (2, "Anna".to_string()),
            (3, "Bo".to_string()),
        ]
    }

    fn expect() -> Expect {
        Expect {
            rules_hash: 7,
            map_hash: 9,
            exe_hash: 0xE1,
            gamedata_hash: 0xDA7A,
            jobdata_hash: 0x10B,
            password: 5,
        }
    }

    #[test]
    fn a_silent_players_name_takes_its_seat_back() {
        assert_eq!(
            judge(&hello("anna", 9, 5), &expect(), &humans(), &[2], 1),
            Verdict::Accept { owner: 2 }
        );
    }

    #[test]
    fn a_connected_player_a_stranger_and_the_host_keep_their_seats() {
        let connected = judge(&hello("Anna", 9, 5), &expect(), &humans(), &[3], 1);
        assert!(
            matches!(connected, Verdict::Refuse { text, .. } if text.contains("still connected"))
        );
        let stranger = judge(&hello("Cleo", 9, 5), &expect(), &humans(), &[2, 3], 1);
        assert!(
            matches!(stranger, Verdict::Refuse { text, .. } if text.contains("no player named"))
        );
        let host = judge(&hello("Host", 9, 5), &expect(), &humans(), &[1, 2], 1);
        assert!(matches!(host, Verdict::Refuse { .. }));
    }

    #[test]
    fn the_handshake_still_applies() {
        let wrong_map = judge(&hello("Anna", 8, 5), &expect(), &humans(), &[2], 1);
        assert!(matches!(
            wrong_map,
            Verdict::Refuse {
                reason: Refusal::Map,
                ..
            }
        ));
        let wrong_password = judge(&hello("Anna", 9, 6), &expect(), &humans(), &[2], 1);
        assert!(matches!(
            wrong_password,
            Verdict::Refuse {
                reason: Refusal::Password,
                ..
            }
        ));
        let not_hello = judge(&Message::Ping { nonce: 1 }, &expect(), &humans(), &[2], 1);
        assert!(matches!(not_hello, Verdict::Refuse { .. }));
    }

    /// Two players who share a name: the silent one is the one that returns.
    #[test]
    fn players_with_one_name_are_told_apart_by_silence() {
        let twins = vec![
            (1, "Host".to_string()),
            (2, "player".to_string()),
            (3, "player".to_string()),
        ];
        assert_eq!(
            judge(&hello("player", 9, 5), &expect(), &twins, &[3], 1),
            Verdict::Accept { owner: 3 }
        );
    }
}
