// SPDX-License-Identifier: GPL-3.0-or-later
//! The sf-net proofs (brief phase P2): every message kind and every command variant round
//! trips through the frame codec; malformed input is refused with a reason and never panics
//! (fuzz over random bytes and mutated frames); four sessions over the chaos'd fake link
//! converge to the same command order and equal hashes; the lobby joins three clients,
//! assigns owners in seat order, and starts. No game data: `Command` is a plain enum.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;

use sf_game::orders::{CastTarget, Order, OrderMode};
use sf_game::rts::{ProductionItem, Resource};
use sf_game::stance::FollowerRole;
use sf_game::{Cell, Command};
use sf_net::link::{Link, PeerId};
use sf_net::lobby::{assign_owners, team_bytes, Client, ClientState, Host, Setup, StartSeat};
use sf_net::proto::{
    decode, decode_modlist_payload, encode_message, encode_modlist_frames, password_hash,
    validate_modlist, DecodeError, Message, ModListAssembly, ModListData, ModListEntry,
    ModListRepo, Refusal, SeatByte, CHAT_ALL, KIND_CMD, KIND_MODLIST, KIND_MODLIST_CHUNK,
    KIND_PING, KIND_SAVE_OFFER, KIND_WELCOME, MAX_COMMANDS, MAX_GROUP, MAX_MODLIST_ENTRIES,
    MAX_PAYLOAD, MAX_SEATS, MAX_SESSION_ID, MAX_TEXT, PROTOCOL_VERSION, SYNC_CHECK, SYNC_STEPS,
};
use sf_net::session::{is_hash_tick, Session, HASH_EVERY};
use sf_net::testkit::{BusLink, FakeBus};
use sf_net::{RecvLog, SendLog};

// ---------------------------------------------------------------- the codec

/// The identity a lobby test hands the host and its joiners (NET-01-01): the rules and map
/// hashes the test names, and three file hashes both sides share.
fn id(rules: u64, map: u64) -> sf_net::lobby::Identity {
    sf_net::lobby::Identity {
        rules,
        map,
        exe: 0xE1,
        gamedata: 0xDA7A,
        jobdata: 0x10B,
        mods: 0,
    }
}

/// One command per variant of `sf_game::Command`, in declaration order: a tag a direction is
/// missing is a compile error in `encode_command`/`decode_command`, and this list is what the
/// round trip walks.
fn every_command() -> Vec<Command> {
    let cell = Cell::new(17, 23);
    let group = vec![1, 2, 3];
    vec![
        Command::Issue {
            figure: 7,
            order: Order::Walk {
                to: cell,
                run: true,
            },
            mode: OrderMode::Queue,
        },
        Command::Walk {
            figure: 7,
            to: cell,
            run: false,
        },
        Command::GroupWalk {
            group: group.clone(),
            to: cell,
            run: true,
        },
        Command::QueueGroupWalk {
            group: group.clone(),
            to: cell,
            run: false,
        },
        Command::Stop { figure: 9 },
        Command::Follow {
            figure: 3,
            master: Some(11),
        },
        Command::Hold {
            figure: 4,
            hold: true,
        },
        Command::FollowerRole {
            figure: 5,
            role: FollowerRole::Aggressive,
        },
        Command::Formation {
            group: group.clone(),
            kind: 2,
        },
        Command::Cast {
            caster: 8,
            spell: 42,
            target: CastTarget::Figure(13),
            queued: true,
        },
        Command::UsePortal {
            figure: 2,
            portal: 9_999,
        },
        Command::Loot {
            figure: 6,
            corpse: 12,
        },
        Command::LootNow {
            figure: 6,
            corpse: 14,
        },
        Command::TalkObject {
            figure: 3,
            object: 21,
        },
        Command::AttackMonument {
            figure: 3,
            object: 22,
            all: true,
        },
        Command::Gather {
            figure: 3,
            object: 23,
        },
        Command::GatherArea {
            figure: 3,
            cell,
            resource: Resource::Iron,
        },
        Command::Employ {
            figure: 3,
            building: 31,
        },
        Command::Build {
            workers: group.clone(),
            building: 32,
        },
        Command::ClaimMonument {
            player: 2,
            object: 33,
        },
        Command::ReleaseMonument {
            player: 2,
            object: 34,
        },
        Command::UnbindMonumentPlace {
            player: 2,
            place: 6,
        },
        Command::QueueProduction {
            player: 2,
            monument: 35,
            item: ProductionItem::Unit(777),
        },
        Command::SetRallyPoint {
            player: 2,
            monument: 35,
            cell,
        },
        Command::SetRallyFollow {
            player: 2,
            monument: 35,
            figure: 40,
        },
        Command::CancelProduction {
            player: 2,
            monument: 35,
        },
        Command::SummonHero {
            player: 2,
            monument: 35,
            slot: 3,
        },
        Command::ArmyLevel {
            player: 2,
            side: 1,
            level: 2,
        },
        Command::Upgrade {
            player: 2,
            building: 50,
            upgrade: 51,
        },
        Command::Teleport {
            player: 2,
            to: cell,
        },
        Command::RequestRespawn { player: 2 },
        Command::SpawnBindstone { at: cell },
        Command::Kill {
            figure: 60,
            amount: 61,
        },
        Command::RetargetWalk {
            figure: 62,
            to: cell,
        },
        // The character window's writes (MP-01-17): every UI write is a command, and every
        // command rides the wire (the tag matches both ways, a new variant is a compile error
        // until its wire form exists).
        Command::EquipWaitingHero {
            owner: 1,
            place: 2,
            slot: 3,
            item: 70,
        },
        Command::UnequipWaitingHero {
            owner: 1,
            place: 2,
            slot: 3,
        },
        Command::EquipCharacter {
            subject: 9,
            slot: 1,
            item: 71,
        },
        Command::UnequipCharacter {
            subject: 9,
            slot: 1,
        },
        Command::EquipAvatar {
            owner: 1,
            hero: 5,
            index: 7,
            slot: 2,
        },
        Command::UnequipAvatar {
            owner: 1,
            hero: 5,
            slot: 2,
        },
        Command::SpendStat { owner: 1, stat: 4 },
        Command::SpendAbility {
            owner: 1,
            slot: 65535,
        },
        Command::LowerStat { owner: 1, stat: 6 },
        Command::LowerAbility { owner: 1, slot: 3 },
        Command::LearnAbility {
            owner: 1,
            school: 1,
            spec: 2,
        },
        Command::PlaceRune {
            owner: 1,
            item: 72,
            slot: Some(sf_game::heroes::BoardSlot::Hero(2)),
        },
        Command::TakeRune {
            owner: 1,
            slot: sf_game::heroes::BoardSlot::Worker(3),
        },
        Command::LearnPlan { owner: 1, item: 73 },
        Command::LearnSpell {
            owner: 1,
            index: 12,
        },
        Command::MemoriseSpell {
            owner: 1,
            hero: 5,
            item: 74,
            slot: Some(3),
        },
        Command::MoveMemory {
            owner: 1,
            hero: 5,
            from: 1,
            to: 4,
        },
        Command::ForgetSpell {
            owner: 1,
            hero: 5,
            slot: 2,
        },
        Command::SortInventory {
            owner: 1,
            places: vec![(1, 0), (1, 1), (2, 0)],
        },
        Command::MoveInventoryItem {
            owner: 1,
            index: 4,
            slot: 9,
        },
        Command::DestroyItem { owner: 1, index: 8 },
        Command::TakeFromChest {
            hero: 5,
            chest: 31,
            pick: Some(2),
        },
        Command::TakeLootItem {
            hero: 5,
            corpse: 17,
            index: 1,
        },
        Command::TakeLoot {
            hero: 5,
            corpse: 17,
        },
        Command::TradeBuy {
            hero: 5,
            merchant: 40,
            item: 75,
            count: 2,
        },
        Command::TradeSell {
            hero: 5,
            merchant: 40,
            entry: 9,
            count: 1,
        },
        Command::RevealLootScrolls {
            owner: 1,
            corpse: Some(17),
            chest: Some(31),
        },
        Command::SetLootWindowMode { on: true },
        Command::SetTalking {
            figure: 8,
            on: false,
        },
        Command::ClearDialogLatch { figure: 8 },
        Command::DestroyBuilding {
            player: 1,
            building: 12,
        },
        Command::PlaceBuilding {
            player: 1,
            kind: 4,
            cell: sf_game::Cell::new(190, 297),
            angle: 90,
            ready: vec![5, 6],
            later: vec![7],
            keep_selection: true,
        },
        Command::SetOrderStagger { on: true },
        Command::SetAutoAttack { avatar: 0, hero: 2 },
        Command::SetAvatarChase { on: false },
        Command::DissolveFormation { group: vec![3, 4] },
        Command::GroupAttackMove {
            group: vec![3, 4],
            to: Cell::new(7, 9),
        },
        Command::SetFormationFight { on: true },
        Command::BindStone {
            player: 2,
            cell: Cell::new(20, 21),
        },
    ]
}

/// The command list as `Cmd` frames of at most [`MAX_COMMANDS`] (the payload's bound): the list
/// outgrew one frame's count, and the codec's bound holds in both directions.
fn command_messages() -> Vec<Message> {
    every_command()
        .chunks(MAX_COMMANDS)
        .enumerate()
        .map(|(n, chunk)| Message::Cmd {
            epoch: 0,
            tick: 18 + n as u64,
            player: 2,
            seq: 33 + u16::try_from(n).unwrap_or(0),
            commands: chunk.to_vec(),
        })
        .collect()
}

fn every_message() -> Vec<Message> {
    vec![
        Message::Discover {
            magic: 0x1234,
            version: PROTOCOL_VERSION,
            name: "host".into(),
        },
        Message::Announce {
            magic: 0x1234,
            version: PROTOCOL_VERSION,
            name: "the host".into(),
            map_stem: "Coop_17_light".into(),
            seats_used: 2,
            seats_total: 3,
            players: vec!["a".into(), "b".into()],
            password: false,
            difficulty: 3,
        },
        Message::Hello {
            version: PROTOCOL_VERSION,
            rules_hash: 0xAA,
            map_hash: 0xBB,
            seat_count: 3,
            name: "joiner".into(),
            nonce: 7,
            password: 0,
            exe_hash: 0xE1,
            gamedata_hash: 0xDA7A,
            jobdata_hash: 0x10B,
            sync_check: SYNC_CHECK,
            sync_steps: SYNC_STEPS,
            mods_hash: 0,
            mods_override: false,
        },
        Message::Welcome {
            player: 2,
            seats: vec![
                SeatByte {
                    kind: 0,
                    owner: 1,
                    race: 1,
                    team: 0,
                },
                SeatByte {
                    kind: 1,
                    owner: 0,
                    race: 5,
                    team: 0,
                },
            ],
            difficulty: 1,
            seed: 42,
            start_tick: 0,
            session: 9,
        },
        Message::Refused {
            reason: Refusal::Map,
            text: "you do not have this map".into(),
        },
        Message::Lobby {
            version: 4,
            setup: vec![1, 2, 3, 4],
        },
        Message::Chat {
            player: 2,
            to: 1,
            text: "hello all".into(),
        },
        Message::Start {
            seed: 42,
            start_tick: 0,
        },
        Message::Ack {
            epoch: 0,
            player: 2,
            seq: 33,
            applied: 17,
        },
        Message::Hash {
            epoch: 0,
            tick: 16,
            world: 0xDEAD,
            beside: 0xBEEF,
        },
        Message::Desync {
            epoch: 0,
            tick: 16,
            subsystem: 4,
            expected: 1,
            actual: 2,
        },
        Message::Ping { nonce: 0x77 },
        Message::Pong { nonce: 0x77 },
        Message::SaveOffer {
            epoch: 1,
            tick: 500,
            chunks: 3,
            size: 9_000,
            crc: 0xABCD,
        },
        Message::SaveChunk {
            epoch: 1,
            index: 1,
            crc: 0xC0FFEE,
            data: vec![9; 40],
        },
        Message::SaveAck { epoch: 1, index: 1 },
        Message::Resume { epoch: 2, go: true },
        Message::Resume {
            epoch: 2,
            go: false,
        },
        Message::Relay {
            to: 3,
            from: 2,
            frame: vec![7, 1, 0, 9],
        },
        Message::ModList {
            set_hash: 0x1234,
            entries: vec![ModListEntry {
                id: "demo".into(),
                version: "1.2.0".into(),
                mod_hash: 0xABCD,
                sha256: Some([7; 32]),
                repo: Some(ModListRepo {
                    id: "openforce-community".into(),
                    root_fingerprint: "a".repeat(64),
                    url: "https://example.org/index/".into(),
                }),
                inert: false,
                options: Vec::new(),
            }],
        },
        Message::ModListChunk {
            index: 0,
            last: true,
            crc: sf_net::hero::crc32(b"mod list bytes"),
            data: b"mod list bytes".to_vec(),
        },
        Message::ModListRequest,
        Message::Race { player: 2, race: 7 },
        Message::StartPoint {
            player: 2,
            start: 3,
        },
        Message::Leave,
        Message::PartAsk {
            epoch: 1,
            player: 3,
            seq: 65_535,
        },
        Message::PartHave {
            epoch: 1,
            player: 3,
            seq: 0,
            closed: true,
        },
        Message::Part {
            epoch: 1,
            player: 3,
            seq: 7,
            tick: 90_000,
        },
    ]
    .into_iter()
    .chain(command_messages())
    .collect()
}

#[test]
fn every_message_kind_round_trips() {
    for message in every_message() {
        let frame = encode_message(&message).expect("the message encodes");
        let decoded = decode(&frame).expect("the frame decodes");
        assert_eq!(decoded, message, "{message:?}");
        assert_eq!(decoded.kind(), message.kind());
    }
}

#[test]
fn an_announce_without_its_difficulty_byte_is_listed_as_normal() {
    // A version-9 host's answer ends after the password flag (version 10 appended the
    // difficulty, UI-01-292). It still decodes - the browser lists an older game on the LAN
    // instead of dropping it as a short datagram - and reads as the default, normal.
    let announce = |difficulty: u8| Message::Announce {
        magic: 0x1234,
        version: PROTOCOL_VERSION - 1,
        name: "old host".into(),
        map_stem: "Coop_17_light".into(),
        seats_used: 1,
        seats_total: 4,
        players: vec!["old".into()],
        password: false,
        difficulty,
    };
    let mut frame = encode_message(&announce(1)).expect("encodes");
    frame.pop();
    let len = u16::from_le_bytes([frame[1], frame[2]])
        .checked_sub(1)
        .expect("a payload with its byte");
    frame[1..3].copy_from_slice(&len.to_le_bytes());
    assert_eq!(
        decode(&frame).expect("a version-9 announce decodes"),
        announce(1)
    );
    // A difficulty past the four levels is refused by both sides, never read as some level.
    assert!(encode_message(&announce(5)).is_err());
    let mut bad = encode_message(&announce(1)).expect("encodes");
    let last = bad.len() - 1;
    bad[last] = 5;
    assert!(decode(&bad).is_err(), "difficulty 5 is out of range");
}

#[test]
fn a_frame_is_exactly_header_plus_payload_and_bounds_hold() {
    let frame = encode_message(&Message::Ping { nonce: 1 }).expect("encodes");
    assert_eq!(frame.len(), 3 + 8);
    assert_eq!(frame.first().copied(), Some(KIND_PING));
    // A payload over the bound is the encoder's error, never a long frame.
    let big = vec![0u8; MAX_PAYLOAD + 1];
    assert!(encode_message(&Message::Lobby {
        version: 1,
        setup: big
    })
    .is_err());
    // The command count is the same bound the decoder holds: more is the encoder's error, so
    // the codec never writes a frame its peer refuses.
    let too_many = vec![Command::Stop { figure: 1 }; MAX_COMMANDS + 1];
    assert!(encode_message(&Message::Cmd {
        epoch: 0,
        tick: 1,
        player: 1,
        seq: 1,
        commands: too_many,
    })
    .is_err());
}

#[test]
fn truncated_frames_are_refused_and_whole_frames_decode() {
    for message in command_messages() {
        let frame = encode_message(&message).expect("encodes");
        for end in 0..frame.len() {
            let cut = frame.get(..end).expect("a prefix");
            assert!(decode(cut).is_err(), "a {end}-byte prefix must not decode");
        }
        assert!(decode(&frame).is_ok());
    }
    let frame = encode_message(&Message::Ping { nonce: 1 }).expect("encodes");
    for end in 0..frame.len() {
        let cut = frame.get(..end).expect("a prefix");
        assert!(decode(cut).is_err(), "a {end}-byte prefix must not decode");
    }
    assert!(decode(&frame).is_ok());
    // Trailing bytes are refused too: a datagram is exactly one frame.
    let mut trailing = frame.clone();
    trailing.push(0);
    assert_eq!(decode(&trailing), Err(DecodeError::LengthMismatch));
}

#[test]
fn unknown_kinds_and_bad_fields_name_themselves() {
    // An unknown kind: refused with its number.
    let mut frame = encode_message(&Message::Ping { nonce: 1 }).expect("encodes");
    frame[0] = 200;
    assert_eq!(decode(&frame), Err(DecodeError::UnknownKind(200)));
    // A bad flag inside a known kind: refused with the kind and the field.
    let mut walk = encode_message(&Message::Cmd {
        epoch: 0,
        tick: 1,
        player: 1,
        seq: 1,
        commands: vec![Command::Hold {
            figure: 1,
            hold: true,
        }],
    })
    .expect("encodes");
    let last = walk.len() - 1;
    walk[last] = 5; // the Hold's flag byte: not 0 or 1
    assert!(matches!(
        decode(&walk),
        Err(DecodeError::BadField { kind: KIND_CMD, .. })
    ));
    // The reserved save-transfer kinds decode (v1.1 keeps them).
    let offer = encode_message(&Message::SaveOffer {
        epoch: 1,
        tick: 1,
        chunks: 1,
        size: 2,
        crc: 0,
    })
    .expect("encodes");
    assert_eq!(offer.first().copied(), Some(KIND_SAVE_OFFER));
    assert!(decode(&offer).is_ok());
}

/// The fuzz's own xorshift (the test's stream, not the sim's).
struct Fuzz(u64);

impl Fuzz {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() % bound as u64) as usize
        }
    }
}

#[test]
fn random_bytes_never_panic_and_malformed_frames_are_refused() {
    let mut rng = Fuzz(0xC0FFEE);
    // Fully random byte strings: decode returns or errors, never panics.
    for _ in 0..20_000 {
        let len = rng.below(600);
        let bytes: Vec<u8> = (0..len).map(|_| (rng.next() & 0xFF) as u8).collect();
        let _ = decode(&bytes);
    }
    // Valid frames with one byte replaced: decode returns or errors, never panics.
    for message in every_message() {
        let frame = encode_message(&message).expect("encodes");
        for _ in 0..200 {
            let mut broken = frame.clone();
            let at = rng.below(broken.len());
            if let Some(slot) = broken.get_mut(at) {
                *slot = (rng.next() & 0xFF) as u8;
            }
            let _ = decode(&broken);
        }
        // A length field that lies: every declared length is bounded or refused.
        let mut lying = frame.clone();
        if let Some(b) = lying.get_mut(1) {
            *b = 0xFF;
        }
        if let Some(b) = lying.get_mut(2) {
            *b = 0xFF;
        }
        let _ = decode(&lying);
    }
}

#[test]
fn the_count_bounds_refuse_oversized_lists_before_allocating() {
    // A `Cmd` claiming more commands than the bound: refused, nothing decoded.
    let mut over = encode_message(&Message::Cmd {
        epoch: 0,
        tick: 1,
        player: 1,
        seq: 1,
        commands: Vec::new(),
    })
    .expect("encodes");
    let count_at = 3 + 1 + 8 + 1 + 2; // header, epoch, tick, player, seq
    if let Some(b) = over.get_mut(count_at) {
        *b = u8::try_from(MAX_COMMANDS).unwrap_or(u8::MAX) + 1;
    }
    assert!(matches!(
        decode(&over),
        Err(DecodeError::BadField { kind: KIND_CMD, .. })
    ));
    // A group over its bound is refused too.
    let mut over_group = encode_message(&Message::Cmd {
        epoch: 0,
        tick: 1,
        player: 1,
        seq: 1,
        commands: vec![Command::GroupWalk {
            group: Vec::new(),
            to: Cell::new(1, 1),
            run: false,
        }],
    })
    .expect("encodes");
    let group_at = 3 + 8 + 1 + 2 + 1 + 2; // header, tick, player, seq, count, tag, figure
    if let Some(b) = over_group.get_mut(group_at) {
        *b = u8::try_from(MAX_GROUP).unwrap_or(u8::MAX) + 1;
    }
    assert!(decode(&over_group).is_err());
    // A seat table over its bound: hand-patched, because the encoder refuses first.
    let seats: Vec<SeatByte> = (0..MAX_SEATS as u8)
        .map(|i| SeatByte {
            kind: 1,
            owner: i,
            race: 1,
            team: 0,
        })
        .collect();
    let mut welcome = encode_message(&Message::Welcome {
        player: 1,
        seats,
        difficulty: 1,
        seed: 1,
        start_tick: 0,
        session: 1,
    })
    .expect("encodes");
    let count_at = 3 + 1; // header, player
    if let Some(b) = welcome.get_mut(count_at) {
        *b = u8::try_from(MAX_SEATS).unwrap_or(u8::MAX) + 1;
    }
    assert!(matches!(
        decode(&welcome),
        Err(DecodeError::BadField {
            kind: KIND_WELCOME,
            ..
        })
    ));
}

// ---------------------------------------------------------------- the sessions

/// The plan of the session proof: deterministic commands per (player, tick), the same shape
/// on every peer (each player issues a couple of orders a second).
fn plan(player: u16, tick: u64) -> Vec<Command> {
    let mut out = Vec::new();
    if tick.is_multiple_of(7) {
        out.push(Command::Stop {
            figure: player * 100 + (tick % 11) as u16,
        });
    }
    if tick.is_multiple_of(13) {
        out.push(Command::Walk {
            figure: player * 100,
            to: Cell::new(
                u16::try_from(10 + tick % 20).unwrap_or(1),
                u16::try_from(10 + (tick / 2) % 20).unwrap_or(1),
            ),
            run: tick.is_multiple_of(26),
        });
    }
    if tick.is_multiple_of(29) {
        out.push(Command::Issue {
            figure: player * 100,
            order: Order::AttackMove {
                to: Cell::new(30, 30),
            },
            mode: OrderMode::Now,
        });
    }
    out
}

/// The applied commands of one session, per tick (the convergence's subject).
type Applied = BTreeMap<u64, Vec<Command>>;

/// One tick's digest over the applied commands (the session test's stand-in world hash: what
/// the real session compares is the caller's `World::sync_report`).
fn digest_of(commands: &[Command]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for command in commands {
        for b in format!("{command:?}").as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

const SESSION_TICKS: u64 = 300;

fn run_sessions(seed: u64, chaos: (u32, u32, u32, u64)) -> (Vec<Applied>, Vec<Session>, FakeBus) {
    let players: Vec<PeerId> = (1..=4).map(PeerId).collect();
    let bus = FakeBus::new(seed, chaos.0, chaos.1, chaos.2, chaos.3);
    let mut links: Vec<BusLink> = players.iter().map(|p| bus.endpoint(*p)).collect();
    let mut sessions: Vec<Session> = players
        .iter()
        .map(|p| Session::new(*p, players.clone(), 0))
        .collect();
    let mut applied: Vec<Applied> = (0..4).map(|_| BTreeMap::new()).collect();
    let mut round = 0u64;
    let max_rounds = SESSION_TICKS * 8 + 1000;
    while round < max_rounds {
        round += 1;
        bus.set_step(round);
        for (session, link) in sessions.iter_mut().zip(links.iter_mut()) {
            session.pump(link, round);
        }
        for (i, session) in sessions.iter_mut().enumerate() {
            let next = session.next_tick();
            if next > SESSION_TICKS {
                continue;
            }
            if session.can_run(next) {
                session.queue_local(next, plan(players[i].0, next));
                if let Some(commands) = session.run(next) {
                    applied[i].insert(next, commands);
                    if is_hash_tick(0, next) {
                        // Both digests hash the same applied commands, so they are equal on
                        // every peer exactly when the peers applied the same commands.
                        let world = digest_of(applied[i].get(&next).unwrap_or(&Vec::new()));
                        let beside = world.rotate_left(17);
                        session.observe(next, world, beside);
                    }
                }
            }
        }
        if sessions.iter().all(|s| s.next_tick() > SESSION_TICKS) {
            break;
        }
    }
    (applied, sessions, bus)
}

#[test]
fn four_sessions_converge_under_chaos() {
    let (applied, sessions, bus) = run_sessions(1234, (200, 200, 300, 2));
    // Every session ran every tick.
    for (i, map) in applied.iter().enumerate() {
        assert_eq!(map.len() as u64, SESSION_TICKS, "session {i} skipped ticks");
    }
    // The same commands in the same order on every peer, per tick.
    for tick in 1..=SESSION_TICKS {
        let reference = applied[0].get(&tick).expect("the first session applied");
        for other in applied.iter().skip(1) {
            assert_eq!(
                other.get(&tick),
                Some(reference),
                "tick {tick} differs between peers"
            );
        }
    }
    // No session reported a desync (the hashes agreed on the wire).
    for session in &sessions {
        assert!(session.desync().is_none(), "{:?}", session.desync());
        let (sent, received, refused, _) = session.stats();
        assert!(sent > 0 && received > 0);
        assert_eq!(refused, 0, "nothing was refused in a clean run");
    }
    // The chaos did real work.
    let (sent, delivered, dropped, duplicated, reordered) = bus.counters();
    assert!(sent > 0 && dropped > 0 && duplicated > 0 && reordered > 0 && delivered > 0);
}

#[test]
fn a_differing_hash_is_a_desync_naming_the_tick_and_the_peer() {
    // The protocol's negative control: one session observes a hash that differs from a
    // peer's; the session reports the desync and tells the peer.
    let players: Vec<PeerId> = vec![PeerId(1), PeerId(2)];
    let bus = FakeBus::new(5, 0, 0, 0, 0);
    let mut link_a = bus.endpoint(PeerId(1));
    let mut link_b = bus.endpoint(PeerId(2));
    let mut a = Session::new(PeerId(1), players.clone(), 0);
    let mut b = Session::new(PeerId(2), players.clone(), 0);
    for round in 1..40u64 {
        bus.set_step(round);
        a.pump(&mut link_a, round);
        b.pump(&mut link_b, round);
        for (session, salt) in [(&mut a, 0u64), (&mut b, 1)] {
            let next = session.next_tick();
            if session.can_run(next) {
                session.queue_local(next, plan(1, next));
                if let Some(commands) = session.run(next) {
                    if is_hash_tick(0, next) {
                        session.observe(next, digest_of(&commands) + salt, 0);
                    }
                }
            }
        }
    }
    let desync_a = a.desync().expect("the honest session saw the divergence");
    let desync_b = b.desync().expect("the diverging session was told");
    assert_eq!(desync_a.tick, desync_b.tick);
    assert!(
        desync_a.tick.is_multiple_of(HASH_EVERY),
        "the first hashed tick"
    );
    assert_eq!(desync_a.from, PeerId(2));
    assert_eq!(desync_b.from, PeerId(1));
}

#[test]
fn the_first_input_delay_ticks_run_without_receipts_and_the_window_holds() {
    let players: Vec<PeerId> = vec![PeerId(1), PeerId(2)];
    let bus = FakeBus::new(0, 0, 0, 0, 0);
    let mut link_a = bus.endpoint(PeerId(1));
    let mut link_b = bus.endpoint(PeerId(2));
    let mut a = Session::new(PeerId(1), players.clone(), 0);
    let mut b = Session::new(PeerId(2), players, 0);
    // Ticks 1 and 2 run before anything arrived.
    assert!(a.can_run(1) && a.can_run(2));
    assert!(!a.can_run(3), "tick 3 needs every player's stream");
    // a runs its first two ticks; b queues markers for ticks 1..=8 (stamps 3..=10) and
    // runs nothing.
    a.queue_local(1, vec![]);
    assert!(a.run(1).is_some());
    a.queue_local(2, vec![]);
    assert!(a.run(2).is_some());
    for t in 1..=8u64 {
        b.queue_local(t, vec![]);
    }
    for step in 1..4u64 {
        bus.set_step(step);
        a.pump(&mut link_a, step);
        b.pump(&mut link_b, step);
    }
    // a's own stream reaches stamp 5 (tick 3's marker), so from here the stream gate no
    // longer binds at 5 and the window is what refuses it: b has applied nothing.
    a.queue_local(3, vec![]);
    assert!(
        a.can_run(3) && a.can_run(4),
        "b's stream passed, b applied 0, window 4"
    );
    assert!(
        !a.can_run(5),
        "the window: b applied nothing, 5 is past 0+4"
    );
    // b runs 1..=3; a queues further markers (stamps 6..=8) so only the window can refuse
    // 8 once b's applied tick reaches a in its acks.
    for t in 1..=3u64 {
        assert!(b.run(t).is_some(), "b runs {t}");
    }
    a.queue_local(4, vec![]);
    a.queue_local(5, vec![]);
    a.queue_local(6, vec![]);
    for step in 4..8u64 {
        bus.set_step(step);
        a.pump(&mut link_a, step);
        b.pump(&mut link_b, step);
    }
    // a runs its queued ticks: its own applied tick (6) is no longer the floor; b's applied 3 is.
    for t in 3..=6u64 {
        assert!(a.run(t).is_some(), "a runs {t}");
    }
    assert!(a.can_run(7), "b applied 3: the window reaches 7");
    assert!(!a.can_run(8), "the window is 4 ticks past b's applied tick");
}

#[test]
fn the_recv_log_dedupes_and_keeps_stream_order() {
    // The reliability window's rules, directly (MP-01-13): dedupe by seq, gaps held,
    // contiguity promoted, one copy applied.
    let players: Vec<PeerId> = vec![PeerId(1), PeerId(2)];
    let bus = FakeBus::new(0, 0, 0, 0, 0);
    let mut link_a = bus.endpoint(PeerId(1));
    let mut link_b = bus.endpoint(PeerId(2));
    let mut a = Session::new(PeerId(1), players, 0);
    // Player 2's stream: seq 1 (tick 10), then seq 2 (tick 20) twice - the resend and its
    // duplicate are deduped by seq, and only the first copy applies.
    let stream = [
        (1u16, 10u64, vec![Command::Stop { figure: 1 }]),
        (2, 20, vec![Command::Stop { figure: 2 }]),
    ];
    for (seq, tick, commands) in stream {
        let message = Message::Cmd {
            epoch: 0,
            tick,
            player: 2,
            seq,
            commands: commands.clone(),
        };
        link_b.send(PeerId(1), &encode_message(&message).expect("encodes"));
    }
    link_b.send(
        PeerId(1),
        &encode_message(&Message::Cmd {
            epoch: 0,
            tick: 20,
            player: 2,
            seq: 2,
            commands: vec![],
        })
        .expect("encodes"),
    );
    bus.set_step(1);
    for _ in 0..2 {
        a.pump(&mut link_a, 1);
    }
    let applied = a.take_for(10);
    assert_eq!(
        applied,
        vec![Command::Stop { figure: 1 }],
        "one copy, in order"
    );
    let applied = a.take_for(20);
    assert_eq!(
        applied,
        vec![Command::Stop { figure: 2 }],
        "the duplicates are deduped by seq"
    );
    let applied = a.take_for(30);
    assert!(applied.is_empty());
}

#[test]
fn the_first_command_in_a_stream_reaches_the_receiver() {
    // MP-01-14's loopback: a peer's own first command is complete the moment it queues. The
    // receiver's stream starts with nothing received, so its next expected seq is the first
    // one the sender stamps - never treat that first message as a duplicate.
    let mut send = SendLog::default();
    let mut recv = RecvLog::default();
    let order = Command::Stop { figure: 7 };
    let (seq, tick, sent) = send.push(3, vec![order.clone()], &[PeerId(2)]);
    assert_eq!(tick, 3);
    assert!(recv.offer(seq, tick, sent), "the first message is new");
    assert!(recv.passed(tick), "the stream passed the stamped tick");
    assert_eq!(recv.take_for(tick), vec![order], "the command is applied");
}

#[test]
fn a_stream_runs_past_the_sixteen_bit_sequence_wrap() {
    // The wire seq is 16 bits: a long game sends more than 65535 messages. Every message past
    // the wrap must still be new to the receiver, applied in stream order, and acked by number.
    let mut send = SendLog::default();
    let mut recv = RecvLog::default();
    let peers = [PeerId(2)];
    let total = 70_000u64;
    let mut applied = 0u64;
    let mut held_back: Option<(u16, u64, Vec<Command>)> = None;
    for i in 1..=total {
        let command = Command::Stop {
            figure: (i % 60_000) as u16,
        };
        let (seq, tick, sent) = send.push(i, vec![command.clone()], &peers);
        // Around the wrap one message arrives after its successor (a reordered datagram).
        if (65_530..65_545).contains(&i) && i % 2 == 0 {
            held_back = Some((seq, tick, sent));
            continue;
        }
        assert!(
            recv.offer(seq, tick, sent),
            "message {i} (seq {seq}) is new"
        );
        send.ack(PeerId(2), seq);
        if let Some((s, t, c)) = held_back.take() {
            assert!(recv.offer(s, t, c), "the reordered message {s} is new");
            send.ack(PeerId(2), s);
        }
        // A duplicate of any message is refused, across the wrap too.
        assert!(
            !recv.offer(seq, tick, vec![command.clone()]),
            "message {i} twice"
        );
        let got = recv.take_for(i);
        assert!(
            got.len() <= 2,
            "at most the reordered pair arrives together"
        );
        applied += got.len() as u64;
    }
    assert_eq!(applied, total, "every message was applied exactly once");
    assert_eq!(
        recv.applied(),
        (total & 0xFFFF) as u16,
        "applied wraps like the wire"
    );
    assert_eq!(
        send.pending(),
        0,
        "every ack matched its message across the wrap"
    );
    assert!(send.resends().is_empty());
}

// ---------------------------------------------------------------- the lobby

/// The host's address on the test wire; a client's return address is `100 + index` until
/// its `Welcome` names its player number, after which the host writes to that number.
const HOST: PeerId = PeerId(0);

/// One routing round: the frames in transit reach their destination (the host, or the client
/// that sent them or owns the player number), the answers go back into transit.
fn route(wire: &mut Vec<(PeerId, Vec<u8>)>, host: &mut Host, clients: &mut [Client]) {
    let frames = std::mem::take(wire);
    for (to, frame) in frames {
        let Ok(message) = decode(&frame) else {
            continue;
        };
        if to == HOST {
            for (dest, reply) in host.handle(to, &message) {
                wire.push((dest, reply));
            }
        } else if to.0 >= 100 {
            let index = (to.0 - 100) as usize;
            if let Some(client) = clients.get_mut(index) {
                client.handle(&message);
            }
        } else if let Some(client) = clients.iter_mut().find(|c| {
            matches!(
                c.state,
                ClientState::Joined { player }
                    | ClientState::Ready { player }
                    | ClientState::Started { player, .. }
                    if u16::from(player) == to.0
            )
        }) {
            client.handle(&message);
        }
    }
}

#[test]
fn three_clients_join_in_seat_order_and_start() {
    let setup = Setup {
        levels: Vec::new(),
        map_stem: "Coop_02_light".into(),
        // Four human seats (the host and three clients) and one computer seat.
        slots: vec![
            SeatByte {
                kind: 0,
                owner: 0,
                race: 1,
                team: 0,
            },
            SeatByte {
                kind: 0,
                owner: 0,
                race: 1,
                team: 0,
            },
            SeatByte {
                kind: 0,
                owner: 0,
                race: 5,
                team: 0,
            },
            SeatByte {
                kind: 0,
                owner: 0,
                race: 2,
                team: 0,
            },
            SeatByte {
                kind: 1,
                owner: 0,
                race: 2,
                team: 0,
            },
        ],
        difficulty: 1,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let mut host = Host::new(setup.clone(), "host".into(), id(0xAA, 0xBB), 42);
    let mut clients: Vec<Client> = (0..3).map(|_| Client::new()).collect();
    // The owners were assigned once, in seat order, over the open seats.
    let owners: Vec<u8> = host
        .seat_table()
        .iter()
        .filter(|s| s.kind == 0)
        .map(|s| s.owner)
        .collect();
    assert_eq!(owners, vec![1, 2, 3, 4], "owners 1..n in seat order");

    // The join: each client says hello from its own return address (`100 + i`); the host
    // answers there and broadcasts the setup to the joined players.
    let mut wire: Vec<(PeerId, Vec<u8>)> = Vec::new();
    // The hellos carry no return address on this wire: the host answers PeerId(0) unless the
    // test says otherwise, so route each join separately with its own address.
    for i in 0..clients.len() {
        let mut join: Vec<(PeerId, Vec<u8>)> = Vec::new();
        let hello = clients[i]
            .hello(
                id(0xAA, 0xBB),
                u8::try_from(setup.slots.len()).unwrap_or(16),
                "the joiner",
            )
            .expect("the hello encodes");
        join.push((HOST, hello));
        // The host must see the client's return address: send it as one addressed frame.
        let frames = std::mem::take(&mut join);
        for (_, frame) in frames {
            let message = decode(&frame).expect("decodes");
            for (dest, reply) in host.handle(PeerId(100 + i as u16), &message) {
                wire.push((dest, reply));
            }
        }
        route(&mut wire, &mut host, &mut clients);
        route(&mut wire, &mut host, &mut clients);
    }
    // Every client is joined, with its own player number, and holds the same setup.
    for (i, client) in clients.iter().enumerate() {
        assert!(
            matches!(client.state, ClientState::Joined { player: p } if p == i as u8 + 2),
            "client {i}: {:?}",
            client.state
        );
        assert_eq!(
            client.seat_table(),
            Some(&host.seat_table()),
            "the same seat table"
        );
        let (_, decoded) = client.setup.as_ref().expect("the lobby setup");
        assert_eq!(decoded.map_stem, "Coop_02_light");
    }
    // Every player has its hero before readying: the waiting line names a player without one,
    // and the host's automatic start only fires once that line is empty.
    let host_card = sf_net::hero::HeroCard {
        name: "host".into(),
        ..Default::default()
    };
    wire.extend(host.set_own_hero(host_card.encode().expect("the host hero encodes")));
    for i in 0..clients.len() {
        let player = i as u8 + 2;
        let card = sf_net::hero::HeroCard {
            name: format!("client {player}"),
            ..Default::default()
        };
        let blob = card.encode().expect("a client hero encodes");
        let mut frames = Vec::new();
        sf_net::lobby::hero_frames(player, &blob, HOST, &mut frames);
        for (_, frame) in frames {
            let message = decode(&frame).expect("decodes");
            for (dest, reply) in host.handle(PeerId(u16::from(player)), &message) {
                wire.push((dest, reply));
            }
        }
    }
    route(&mut wire, &mut host, &mut clients);
    // Ready, then start: the host's human seats are all ready with their heroes, so the game
    // starts.
    for (i, _) in clients.iter().enumerate() {
        let player = i as u8 + 2;
        wire.extend(host.ready(player, true));
    }
    route(&mut wire, &mut host, &mut clients);
    for client in &clients {
        assert!(
            matches!(
                client.state,
                ClientState::Started {
                    seed: 42,
                    start_tick: 0,
                    ..
                }
            ),
            "{:?}",
            client.state
        );
    }
    assert!(host.started);
}

#[test]
fn a_wrong_version_or_a_full_lobby_is_refused_with_a_readable_reason() {
    let setup = Setup {
        levels: Vec::new(),
        map_stem: "The_Pit".into(),
        slots: vec![
            SeatByte {
                kind: 0,
                owner: 1,
                race: 1,
                team: 0,
            },
            SeatByte {
                kind: 0,
                owner: 2,
                race: 5,
                team: 0,
            },
        ],
        difficulty: 0,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let mut host = Host::new(setup, "host".into(), id(0xAA, 0xBB), 7);
    // A client of another protocol version is refused with the reason.
    let wrong = encode_message(&Message::Hello {
        version: PROTOCOL_VERSION + 1,
        rules_hash: 0xAA,
        map_hash: 0xBB,
        seat_count: 1,
        name: "late".into(),
        nonce: 0,
        password: 0,
        exe_hash: 0xE1,
        gamedata_hash: 0xDA7A,
        jobdata_hash: 0x10B,
        sync_check: SYNC_CHECK,
        sync_steps: SYNC_STEPS,
        mods_hash: 0,
        mods_override: false,
    })
    .expect("encodes");
    let replies = host.handle(PeerId(9), &decode(&wrong).expect("decodes"));
    assert_eq!(replies.len(), 1);
    match decode(&replies[0].1).expect("decodes") {
        Message::Refused { reason, text } => {
            assert_eq!(reason, Refusal::Version);
            assert!(text.contains("version"), "{text}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // A different rules hash is refused before the map is even discussed.
    let wrong_rules = encode_message(&Message::Hello {
        version: PROTOCOL_VERSION,
        rules_hash: 0xFF,
        map_hash: 0xBB,
        seat_count: 1,
        name: "late".into(),
        nonce: 0,
        password: 0,
        exe_hash: 0xE1,
        gamedata_hash: 0xDA7A,
        jobdata_hash: 0x10B,
        sync_check: SYNC_CHECK,
        sync_steps: SYNC_STEPS,
        mods_hash: 0,
        mods_override: false,
    })
    .expect("encodes");
    let replies = host.handle(PeerId(9), &decode(&wrong_rules).expect("decodes"));
    match decode(&replies[0].1).expect("decodes") {
        Message::Refused { reason, .. } => assert_eq!(reason, Refusal::Rules),
        other => panic!("expected a refusal, got {other:?}"),
    }
    // The sync-check setting and its steps are compared too (MP-01-15, the original's connect
    // strings 0x00BBAE00): a peer that checks at another setting or another interval is refused.
    for (sync_check, sync_steps, reason) in [
        (SYNC_CHECK.wrapping_add(1), SYNC_STEPS, Refusal::SyncCheck),
        (
            SYNC_CHECK,
            SYNC_STEPS.wrapping_add(1),
            Refusal::SyncCheckSteps,
        ),
    ] {
        let other = encode_message(&Message::Hello {
            version: PROTOCOL_VERSION,
            rules_hash: 0xAA,
            map_hash: 0xBB,
            seat_count: 1,
            name: "late".into(),
            nonce: 0,
            password: 0,
            exe_hash: 0xE1,
            gamedata_hash: 0xDA7A,
            jobdata_hash: 0x10B,
            sync_check,
            sync_steps,
            mods_hash: 0,
            mods_override: false,
        })
        .expect("encodes");
        let replies = host.handle(PeerId(9), &decode(&other).expect("decodes"));
        match decode(&replies[0].1).expect("decodes") {
            Message::Refused { reason: got, text } => {
                assert_eq!(got, reason);
                assert!(text.contains("sync-check"), "{text}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    // Two joins fill the two seats; the third is full.
    let good = encode_message(&Message::Hello {
        version: PROTOCOL_VERSION,
        rules_hash: 0xAA,
        map_hash: 0xBB,
        seat_count: 1,
        name: "joiner".into(),
        nonce: 0,
        password: 0,
        exe_hash: 0xE1,
        gamedata_hash: 0xDA7A,
        jobdata_hash: 0x10B,
        sync_check: SYNC_CHECK,
        sync_steps: SYNC_STEPS,
        mods_hash: 0,
        mods_override: false,
    })
    .expect("encodes");
    let message = decode(&good).expect("decodes");
    let _ = host.handle(PeerId(2), &message);
    let _ = host.handle(PeerId(3), &message);
    let replies = host.handle(PeerId(4), &message);
    match decode(&replies[0].1).expect("decodes") {
        Message::Refused { reason, text } => {
            assert_eq!(reason, Refusal::Full);
            assert!(text.contains("seats"), "{text}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn assign_owners_walks_the_open_seats_in_order() {
    let mut slots = vec![
        SeatByte {
            kind: 1,
            owner: 9,
            race: 1,
            team: 0,
        },
        SeatByte {
            kind: 0,
            owner: 9,
            race: 1,
            team: 0,
        },
        SeatByte {
            kind: 2,
            owner: 9,
            race: 1,
            team: 0,
        },
        SeatByte {
            kind: 0,
            owner: 9,
            race: 5,
            team: 0,
        },
        SeatByte {
            kind: 0,
            owner: 9,
            race: 6,
            team: 0,
        },
    ];
    assign_owners(&mut slots);
    let owners: Vec<u8> = slots.iter().map(|s| s.owner).collect();
    assert_eq!(
        owners,
        vec![0, 1, 0, 2, 3],
        "the open seats take 1..n in order"
    );
}

#[test]
fn chat_is_relayed_and_bounded() {
    let setup = Setup {
        levels: Vec::new(),
        map_stem: "The_Pit".into(),
        slots: vec![
            SeatByte {
                kind: 0,
                owner: 1,
                race: 1,
                team: 0,
            },
            SeatByte {
                kind: 0,
                owner: 2,
                race: 5,
                team: 0,
            },
        ],
        difficulty: 0,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let mut host = Host::new(setup, "host".into(), id(0, 0), 7);
    let hello = encode_message(&Message::Hello {
        version: PROTOCOL_VERSION,
        rules_hash: 0,
        map_hash: 0,
        seat_count: 1,
        name: "joiner".into(),
        nonce: 0,
        password: 0,
        exe_hash: 0xE1,
        gamedata_hash: 0xDA7A,
        jobdata_hash: 0x10B,
        sync_check: SYNC_CHECK,
        sync_steps: SYNC_STEPS,
        mods_hash: 0,
        mods_override: false,
    })
    .expect("encodes");
    let _ = host.handle(PeerId(2), &decode(&hello).expect("decodes"));
    let chat = encode_message(&Message::Chat {
        player: 2,
        to: CHAT_ALL,
        text: "hi".into(),
    })
    .expect("encodes");
    let replies = host.handle(PeerId(2), &decode(&chat).expect("decodes"));
    assert_eq!(replies.len(), 1, "the relay goes to the other players");
    match decode(&replies[0].1).expect("decodes") {
        Message::Chat { player, to, text } => {
            assert_eq!(player, 2);
            assert_eq!(to, CHAT_ALL);
            assert_eq!(text, "hi");
        }
        other => panic!("expected the relayed chat, got {other:?}"),
    }
    // A chat line over the bound is refused, not truncated into something else.
    let long = "x".repeat(MAX_TEXT + 1);
    let message = Message::Chat {
        player: 2,
        to: CHAT_ALL,
        text: long,
    };
    assert!(encode_message(&message).is_err());
}

#[test]
fn the_setup_round_trips_its_teams_and_the_hashes_gate_the_handshake() {
    let setup = Setup {
        levels: vec![1, 1, 3],
        map_stem: "Coop_02_light".into(),
        slots: vec![
            SeatByte {
                kind: 0,
                owner: 1,
                race: 1,
                team: 1,
            },
            SeatByte {
                kind: 0,
                owner: 2,
                race: 1,
                team: 1,
            },
            SeatByte {
                kind: 1,
                owner: 0,
                race: 5,
                team: 2,
            },
        ],
        difficulty: 1,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let encoded = setup.encode().expect("the setup encodes");
    let decoded = Setup::decode(&encoded).expect("the setup decodes");
    assert_eq!(decoded, setup, "the teams ride the setup");
    assert_eq!(decoded.slots[0].team, 1, "the team byte round-trips");

    // The host's handshake: the same rules and map hashes join (MP-01-19: the joiner hashes
    // its own copy of the announced map; the earlier "zero = not verified yet" is gone, a zero
    // now reads "you do not have the map"); a different rules hash refuses readably.
    let mut host = Host::new(setup.clone(), "host".into(), id(0xAA, 0xBB), 7);
    let join = |rules_hash, map_hash| {
        decode(
            &encode_message(&Message::Hello {
                version: PROTOCOL_VERSION,
                rules_hash,
                map_hash,
                seat_count: 1,
                name: "joiner".into(),
                nonce: 0,
                password: 0,
                exe_hash: 0xE1,
                gamedata_hash: 0xDA7A,
                jobdata_hash: 0x10B,
                sync_check: SYNC_CHECK,
                sync_steps: SYNC_STEPS,
                mods_hash: 0,
                mods_override: false,
            })
            .expect("encodes"),
        )
        .expect("decodes")
    };
    let replies = host.handle(PeerId(9), &join(0xAA, 0xBB));
    assert!(replies
        .iter()
        .any(|(_, f)| { matches!(decode(f), Ok(Message::Welcome { player: 2, .. })) }));
    let replies = host.handle(PeerId(10), &join(0xCC, 0));
    assert!(replies.iter().any(|(_, f)| {
        matches!(
            decode(f),
            Ok(Message::Refused {
                reason: Refusal::Rules,
                ..
            })
        )
    }));
    // A nonzero map mismatch refuses too.
    let replies = host.handle(PeerId(11), &join(0xAA, 0xDEAD));
    assert!(replies.iter().any(|(_, f)| {
        matches!(
            decode(f),
            Ok(Message::Refused {
                reason: Refusal::Map,
                ..
            })
        )
    }));
}

/// NET-01-01: the three file hashes are compared after the map and before the password (the
/// engine's order, `0x00612250` / UI-01-218), each with its own refusal and a line naming the
/// file; a zero on either side is a file nobody could read and refuses.
#[test]
fn the_hellos_file_hashes_are_compared_in_the_engines_order() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 3);
    host.set_password("pw");
    let join = |exe: u64, gamedata: u64, jobdata: u64, password: u64| {
        decode(
            &encode_message(&Message::Hello {
                version: PROTOCOL_VERSION,
                rules_hash: 0xAA,
                map_hash: 0xBB,
                seat_count: 1,
                name: "joiner".into(),
                nonce: 0,
                password,
                exe_hash: exe,
                gamedata_hash: gamedata,
                jobdata_hash: jobdata,
                sync_check: SYNC_CHECK,
                sync_steps: SYNC_STEPS,
                mods_hash: 0,
                mods_override: false,
            })
            .expect("encodes"),
        )
        .expect("decodes")
    };
    let refusal = |replies: &[(PeerId, Vec<u8>)]| match decode(&replies[0].1) {
        Ok(Message::Refused { reason, text }) => (reason, text),
        other => panic!("expected a refusal, got {other:?}"),
    };
    // The right password would have joined: the file checks run first, in order.
    let (reason, text) = refusal(&host.handle(
        PeerId(20),
        &join(0xE1 ^ 1, 0xDA7A, 0x10B, password_hash("pw")),
    ));
    assert_eq!(reason, Refusal::Exe);
    assert!(text.contains("executable"), "{text}");
    let (reason, text) = refusal(&host.handle(
        PeerId(21),
        &join(0xE1, 0xDA7A ^ 1, 0x10B, password_hash("pw")),
    ));
    assert_eq!(reason, Refusal::Gamedata);
    assert!(text.contains("gamedata.cff"), "{text}");
    let (reason, text) = refusal(&host.handle(
        PeerId(22),
        &join(0xE1, 0xDA7A, 0x10B ^ 1, password_hash("pw")),
    ));
    assert_eq!(reason, Refusal::Jobdata);
    assert!(text.contains("jobdata.des"), "{text}");
    // A zero (a file neither side could read) refuses too.
    let (reason, text) =
        refusal(&host.handle(PeerId(23), &join(0xE1, 0, 0x10B, password_hash("pw"))));
    assert_eq!(reason, Refusal::Gamedata);
    assert!(text.contains("could not be read"), "{text}");
    // With the files equal, the password is what is left.
    let (reason, _) = refusal(&host.handle(PeerId(24), &join(0xE1, 0xDA7A, 0x10B, 0)));
    assert_eq!(reason, Refusal::Password);
    // And the right values join.
    let replies = host.handle(PeerId(25), &join(0xE1, 0xDA7A, 0x10B, password_hash("pw")));
    assert!(replies
        .iter()
        .any(|(_, f)| matches!(decode(f), Ok(Message::Welcome { player: 2, .. }))));
}

// ---------------------------------------------------------------- the P6 lobby (MP-01-19)

fn seat(kind: u8, race: u8, team: u8) -> SeatByte {
    SeatByte {
        kind,
        owner: 0,
        race,
        team,
    }
}

fn two_v_two_setup() -> Setup {
    Setup {
        levels: Vec::new(),
        map_stem: "lan/The_Pit".into(),
        slots: vec![seat(0, 1, 1), seat(0, 1, 1), seat(0, 5, 2), seat(1, 5, 2)],
        difficulty: 1,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    }
}

/// Deliver host frames to clients by player number (`100 + i` before the Welcome).
fn deliver(out: Vec<(PeerId, Vec<u8>)>, clients: &mut [Client]) {
    for (to, frame) in out {
        let Ok(message) = decode(&frame) else {
            continue;
        };
        if to.0 >= 100 {
            if let Some(c) = clients.get_mut(usize::from(to.0 - 100)) {
                c.handle(&message);
            }
        } else if let Some(c) = clients
            .iter_mut()
            .find(|c| c.player().map(u16::from) == Some(to.0))
        {
            c.handle(&message);
        }
    }
}

#[test]
fn a_two_v_two_lobby_seats_teams_heroes_and_starts_only_when_everyone_is_ready() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.auto_start = false;
    let mut clients = vec![Client::new(), Client::new()];
    for (i, name) in ["ann", "bob"].iter().enumerate() {
        let hello = clients[i].hello(id(0xAA, 0xBB), 1, name).unwrap();
        let out = host.handle(PeerId(100 + i as u16), &decode(&hello).unwrap());
        assert_eq!(host.admitted, Some(i as u8 + 2));
        deliver(out, &mut clients);
    }
    assert_eq!(clients[0].player(), Some(2));
    assert_eq!(clients[1].player(), Some(3));
    // The waiting line names the first player who is not ready yet.
    assert_eq!(
        host.waiting().as_deref(),
        Some("waiting for host"),
        "no host hero yet"
    );
    let card = sf_net::hero::HeroCard {
        name: "Host".into(),
        level: 1,
        stats: [25; 7],
        ..Default::default()
    };
    let out = host.set_own_hero(card.encode().unwrap());
    deliver(out, &mut clients);
    assert_eq!(host.waiting().as_deref(), Some("waiting for ann"));
    // Bob moves to team 1 (a player picks its own seat's team); a team over the limit is
    // ignored.
    let out = host.handle(PeerId(3), &Message::Team { player: 3, team: 1 });
    deliver(out, &mut clients);
    let out = host.handle(PeerId(3), &Message::Team { player: 3, team: 7 });
    assert!(out.is_empty(), "team 7 is over the limit");
    // Bob picks his own seat's race (FACTION-02-4), whatever player number the payload claims;
    // race 0 and a sender that is no player change nothing.
    let out = host.handle(PeerId(3), &Message::Race { player: 2, race: 7 });
    assert!(!out.is_empty());
    deliver(out, &mut clients);
    let races: Vec<u8> = host.setup.slots.iter().map(|s| s.race).collect();
    assert_eq!(races, vec![1, 1, 7, 5]);
    for (peer, race) in [(3, 0), (9, 7), (3, 7)] {
        let out = host.handle(PeerId(peer), &Message::Race { player: 3, race });
        assert!(out.is_empty(), "peer {peer} race {race}");
    }
    let out = host.set_seat_race(2, 5);
    deliver(out, &mut clients);
    assert!(host.set_seat_race(9, 7).is_empty(), "no such seat");
    // Each joiner sends its hero (a blob over one chunk) and readies.
    for (i, player) in [2u8, 3].iter().enumerate() {
        let blob = sf_net::hero::HeroCard {
            name: format!("hero {player}"),
            save: vec![*player; 20_000],
            ..Default::default()
        }
        .encode()
        .unwrap();
        let mut frames = Vec::new();
        sf_net::lobby::hero_frames(*player, &blob, PeerId(1), &mut frames);
        assert!(frames.len() > 1, "a 20 kB blob takes several chunks");
        for (_, frame) in frames {
            let out = host.handle(PeerId(u16::from(*player)), &decode(&frame).unwrap());
            deliver(out, &mut clients);
        }
        assert!(host.start().is_err(), "player {player} is not ready yet");
        let out = host.handle(
            PeerId(u16::from(*player)),
            &Message::Ready {
                player: *player,
                ready: true,
            },
        );
        deliver(out, &mut clients);
        let _ = i;
    }
    assert_eq!(host.waiting(), None);
    // Every peer holds the same setup: the seat table with its teams, the names, the heroes.
    for c in &clients {
        let (_, setup) = c.setup.as_ref().unwrap();
        assert_eq!(
            setup.slots, host.setup.slots,
            "the same seat table, teams included"
        );
        assert_eq!(
            setup.players, host.setup.players,
            "the same names, ready flags, hero CRCs"
        );
        assert_eq!(setup.slots[1].team, 1, "bob's own pick");
    }
    // The heroes reached the other joiner whole (CRC equal to the host's record).
    let bob_crc = host.setup.players[2].hero_crc;
    assert_eq!(sf_net::hero::crc32(&clients[0].heroes[&3]), bob_crc);
    assert_eq!(
        sf_net::hero::HeroCard::decode(&clients[1].heroes[&1]).unwrap(),
        card
    );
    // The game's team bytes: team 1 -> engine byte 0 (`Player`), team 2 -> byte 1; the
    // computer seat is owner 4 (after the three humans).
    assert_eq!(
        team_bytes(&host.setup.slots),
        vec![(1, 0), (2, 0), (3, 0), (4, 1)]
    );
    let out = host.start().expect("everyone is ready");
    deliver(out, &mut clients);
    assert!(clients
        .iter()
        .all(|c| matches!(c.state, ClientState::Started { seed: 9, .. })));
}

#[test]
fn auto_start_waits_for_every_players_hero_as_well_as_ready() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 9);
    let card = sf_net::hero::HeroCard {
        name: "Host".into(),
        ..Default::default()
    };
    let out = host.set_own_hero(card.encode().unwrap());
    assert!(out.is_empty(), "no joiner yet");
    let mut clients = vec![Client::new(), Client::new()];
    for (i, name) in ["ann", "bob"].iter().enumerate() {
        let hello = clients[i].hello(id(0xAA, 0xBB), 1, name).unwrap();
        let out = host.handle(PeerId(100 + i as u16), &decode(&hello).unwrap());
        deliver(out, &mut clients);
    }
    let starts = |out: &[(PeerId, Vec<u8>)]| {
        out.iter()
            .filter(|(_, frame)| matches!(decode(frame), Ok(Message::Start { .. })))
            .count()
    };
    // Ready before the hero arrives: no Start until the lobby's waiting line is empty.
    let out = host.handle(
        PeerId(2),
        &Message::Ready {
            player: 2,
            ready: true,
        },
    );
    assert_eq!(starts(&out), 0, "ann has no hero yet");
    deliver(out, &mut clients);
    assert!(!host.started);
    // Ann's hero arrives; Bob is not ready yet.
    let ann_hero = sf_net::hero::HeroCard {
        name: "ann".into(),
        ..Default::default()
    }
    .encode()
    .unwrap();
    let mut frames = Vec::new();
    sf_net::lobby::hero_frames(2, &ann_hero, PeerId(1), &mut frames);
    for (_, frame) in frames {
        let out = host.handle(PeerId(2), &decode(&frame).unwrap());
        assert_eq!(starts(&out), 0, "bob is not ready yet");
        deliver(out, &mut clients);
    }
    // Bob readies (before his hero): still no Start.
    let out = host.handle(
        PeerId(3),
        &Message::Ready {
            player: 3,
            ready: true,
        },
    );
    assert_eq!(starts(&out), 0, "bob has no hero yet");
    deliver(out, &mut clients);
    assert!(!host.started);
    // Bob's hero completes the lobby: the host starts every joiner.
    let bob_hero = sf_net::hero::HeroCard {
        name: "bob".into(),
        ..Default::default()
    }
    .encode()
    .unwrap();
    let mut frames = Vec::new();
    sf_net::lobby::hero_frames(3, &bob_hero, PeerId(1), &mut frames);
    let mut started = 0;
    for (_, frame) in frames {
        let out = host.handle(PeerId(3), &decode(&frame).unwrap());
        started += starts(&out);
        deliver(out, &mut clients);
    }
    assert_eq!(started, 2, "one Start goes to each of the two joiners");
    assert!(host.started);
    assert!(clients
        .iter()
        .all(|c| matches!(c.state, ClientState::Started { seed: 9, .. })));
}

#[test]
fn a_password_a_full_lobby_and_a_resent_hello_answer_readably() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.set_password("secret");
    let refusal = |out: &[(PeerId, Vec<u8>)]| {
        out.iter().find_map(|(_, f)| match decode(f) {
            Ok(Message::Refused { reason, text }) => Some((reason, text)),
            _ => None,
        })
    };
    let mut c = Client::new();
    let out = host.handle(
        PeerId(100),
        &decode(&c.hello(id(0xAA, 0xBB), 1, "x").unwrap()).unwrap(),
    );
    assert_eq!(
        refusal(&out),
        Some((Refusal::Password, "this lobby wants a password".into()))
    );
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0xBB), 1, "x", "guess").unwrap();
    let out = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(
        refusal(&out),
        Some((Refusal::Password, "wrong password".into()))
    );
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0xBB), 1, "x", "secret").unwrap();
    let out = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert!(refusal(&out).is_none());
    assert_eq!(host.admitted, Some(2));
    // The same Hello again (its Welcome was lost): the same seat, no second player.
    let out = host.handle(PeerId(101), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    assert!(out
        .iter()
        .any(|(to, f)| *to == PeerId(101)
            && matches!(decode(f), Ok(Message::Welcome { player: 2, .. }))));
    assert_eq!(host.players.len(), 2);
    // A different rules hash and a different map name themselves.
    let mut c = Client::new();
    let hello = c.hello_with(id(0xCC, 0xBB), 1, "y", "secret").unwrap();
    let (reason, text) = refusal(&host.handle(PeerId(102), &decode(&hello).unwrap())).unwrap();
    assert_eq!(reason, Refusal::Rules);
    assert!(text.contains("rules"), "{text}");
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0xDD), 1, "y", "secret").unwrap();
    let (reason, text) = refusal(&host.handle(PeerId(102), &decode(&hello).unwrap())).unwrap();
    assert_eq!(reason, Refusal::Map);
    assert!(text.contains("lan/The_Pit"), "{text}");
    // A joiner without the map file at all (hash 0) is refused too, and told so.
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0), 1, "y", "secret").unwrap();
    let (reason, text) = refusal(&host.handle(PeerId(102), &decode(&hello).unwrap())).unwrap();
    assert_eq!(reason, Refusal::Map);
    assert!(text.contains("do not have the map"), "{text}");
    // The third human seat fills; a fourth joiner is refused as full.
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0xBB), 1, "z", "secret").unwrap();
    host.handle(PeerId(103), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(3));
    let mut c = Client::new();
    let hello = c.hello_with(id(0xAA, 0xBB), 1, "w", "secret").unwrap();
    let (reason, _) = refusal(&host.handle(PeerId(104), &decode(&hello).unwrap())).unwrap();
    assert_eq!(reason, Refusal::Full);
}

#[test]
fn the_team_limit_is_capped_at_the_engines_four_teams() {
    let mut setup = two_v_two_setup();
    setup.team_limit = 5;
    let host = Host::new(setup, "host".into(), id(0, 0), 1);
    assert!(host.start_refusal().is_some());
    // The start refusal names the engine's assert text when a limit over four is forced.
    let mut forced = Host::new(two_v_two_setup(), "host".into(), id(0, 0), 1);
    forced.setup.team_limit = 6;
    assert_eq!(
        forced.start_refusal().as_deref(),
        Some("Teamlimit (6) exceeds maxTeams (4)")
    );
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0, 0), 1);
    host.set_team_limit(9);
    assert_eq!(host.setup.team_limit, 4, "capped");
    host.set_team_limit(1);
    assert!(
        host.setup.slots.iter().all(|s| s.team <= 1),
        "teams over a lowered limit drop"
    );
}

/// The_Pit's 2-team section (MAP-01-15): 8 starts, 0..3 team 1 (races 6, 5, 1, 2) and 4..7
/// team 2 (races 1, 5, 6, 2). Host at start 0, start 1 open, 2 and 3 closed, 4 and 5 computers,
/// 6 and 7 closed.
fn the_pit_teamed_setup() -> Setup {
    let races = [6u8, 5, 1, 2, 1, 5, 6, 2];
    let kinds = [0u8, 0, 2, 2, 1, 1, 2, 2];
    Setup {
        levels: Vec::new(),
        map_stem: "lan/The_Pit".into(),
        slots: (0..8)
            .map(|i| SeatByte {
                kind: kinds[i],
                owner: 0,
                race: races[i],
                team: 0,
            })
            .collect(),
        difficulty: 1,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    }
}

/// MAP-01-15 (lane versus226): a versus map is seated by its section's teams. Every playing
/// seat takes its start's team, a closed seat none; a team pick moves the player to the first
/// free start of that team (the original refills the start list with the team's starts), and a
/// start pick moves the team with the start. The game's team bytes follow the seat's team
/// (team 1 -> byte 0, team 2 -> byte 1); the computer seats take the owners after the humans.
#[test]
fn a_versus_map_is_seated_by_its_sections_teams_and_team_picks_move_the_start() {
    let mut host = Host::new(the_pit_teamed_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.auto_start = false;
    host.set_seat_teams(vec![1, 1, 1, 1, 2, 2, 2, 2]);
    let teams: Vec<u8> = host.setup.slots.iter().map(|s| s.team).collect();
    assert_eq!(
        teams,
        [1, 1, 0, 0, 2, 2, 0, 0],
        "each playing seat its start's team"
    );
    // A joiner takes the open start 1 (team 1, owner 2).
    let mut client = Client::new();
    let hello = client.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    let out = host.handle(PeerId(100), &decode(&hello).unwrap());
    deliver(out, &mut [client]);
    assert_eq!(host.admitted, Some(2));
    assert_eq!(
        (host.setup.slots[1].kind, host.setup.slots[1].owner),
        (0, 2)
    );
    // Picking team 2 moves the joiner to the first free start of team 2: start 4 holds a
    // computer, which takes the start left behind (1) and that start's own race (Orcs, 5).
    let _ = host.handle(PeerId(2), &Message::Team { player: 2, team: 2 });
    assert_eq!(
        (
            host.setup.slots[4].kind,
            host.setup.slots[4].owner,
            host.setup.slots[4].team
        ),
        (0, 2, 2),
        "the joiner at start 4, team 2"
    );
    assert_eq!(
        (
            host.setup.slots[1].kind,
            host.setup.slots[1].race,
            host.setup.slots[1].team
        ),
        (1, 5, 1),
        "the computer at start 1, start 1's race and team"
    );
    // A start pick moves the team with the start: start 6 is a closed seat of team 2; the closed
    // seat that goes to start 4 has no team.
    let _ = host.handle(
        PeerId(2),
        &Message::StartPoint {
            player: 2,
            start: 6,
        },
    );
    assert_eq!(
        (
            host.setup.slots[6].kind,
            host.setup.slots[6].owner,
            host.setup.slots[6].team
        ),
        (0, 2, 2),
        "the joiner at start 6"
    );
    assert_eq!(
        (host.setup.slots[4].kind, host.setup.slots[4].team),
        (2, 0),
        "the closed seat at start 4"
    );
    // The host picks team 2: it moves from start 0 to the first free start of team 2, now the
    // closed start 4; the closed seat takes start 0 and no team. Two machines of one team are
    // allowed (the host and the joiner are allies on team 2).
    host.set_team(0, 2);
    assert_eq!(
        (
            host.setup.slots[4].kind,
            host.setup.slots[4].owner,
            host.setup.slots[4].team
        ),
        (0, 1, 2),
        "the host at start 4, team 2"
    );
    assert_eq!((host.setup.slots[0].kind, host.setup.slots[0].team), (2, 0));
    // The engine's team bytes: team 2 -> byte 1 for both humans; the computers (owners 3 and 4,
    // after the two humans) are at start 1 in team 1 (byte 0) and start 5 in team 2 (byte 1).
    assert_eq!(
        team_bytes(&host.setup.slots),
        vec![(3, 0), (1, 1), (4, 1), (2, 1)]
    );
    // A pick of the own team moves nothing.
    let before = host.setup.slots.clone();
    assert!(host.set_team(4, 2).is_empty());
    assert_eq!(host.setup.slots, before);
    // A team the section lacks (the limit is 2 here) is refused.
    let before = host.setup.slots.clone();
    assert!(host.set_team(0, 3).is_empty());
    assert_eq!(host.setup.slots, before);
}

/// Owner decisions kept on a versus map seated by its section's teams (lane versus226,
/// FACTION-02-4, FACTION-02-6): start and race stay separate per seat (a chosen race goes with
/// its player to another start, an unchosen one is the start's own); allies may share a race
/// (two seats of one team take the same race); computer players take seats and their start's
/// team; every open seat is joinable and a lobby whose seats are all taken refuses a further
/// joiner readably (Full).
#[test]
fn owner_decisions_hold_on_a_section_teamed_versus_lobby() {
    let mut host = Host::new(the_pit_teamed_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.auto_start = false;
    host.set_seat_teams(vec![1, 1, 1, 1, 2, 2, 2, 2]);
    // A computer seat plays in the team of its start: start 5 is a computer of team 2.
    assert_eq!((host.setup.slots[5].kind, host.setup.slots[5].team), (1, 2));
    // The host (start 0, team 1) chooses a race, then moves to start 2 (closed, team 1): the
    // chosen race goes with it; the closed seat taking start 0 keeps start 0's own race (6).
    host.set_seat_race(0, 7);
    host.set_seat_start(0, 2).unwrap();
    assert_eq!(
        (
            host.setup.slots[2].kind,
            host.setup.slots[2].race,
            host.setup.slots[2].team
        ),
        (0, 7, 1),
        "the host at start 2 with its chosen race"
    );
    assert_eq!(
        (
            host.setup.slots[0].kind,
            host.setup.slots[0].race,
            host.setup.slots[0].team
        ),
        (2, 6, 0),
        "the closed seat at start 0: start 0's own race, no team"
    );
    // Allies may share a race: the computer at start 1 is in the host's team and takes race 7.
    let _ = host.set_seat_race(1, 7);
    assert_eq!((host.setup.slots[1].race, host.setup.slots[2].race), (7, 7));
    // The one open seat (start 1, owner 2) is joinable; a further joiner is refused readably.
    let mut ann = Client::new();
    let hello = ann.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    let out = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    assert!(out.iter().any(|(_, f)| matches!(
        decode(f),
        Ok(Message::Welcome { player: 2, .. } | Message::Lobby { .. })
    )));
    let mut bob = Client::new();
    let hello = bob.hello(id(0xAA, 0xBB), 1, "bob").unwrap();
    let out = host.handle(PeerId(101), &decode(&hello).unwrap());
    assert!(
        out.iter().any(|(_, f)| matches!(
            decode(f),
            Ok(Message::Refused {
                reason: Refusal::Full,
                ..
            })
        )),
        "the lobby is full"
    );
    assert_eq!(host.admitted, None);
}

/// MAP-01-15 / `0x0098FD20` / `0x00991220` (lane versus226 follow-up): changing the team
/// limit of a versus lobby rebuilds the seat table from the map's section for the new limit.
/// Every seated player and computer stays (owner, kind, chosen race, difficulty; ready marks
/// are the players' and stay); a chosen race goes with its occupant and an unchosen one is
/// the new start's own; each occupant takes a start of its own team when there is one, else
/// the first free start; the remaining starts are open seats with fresh owners.
#[test]
fn a_team_limit_change_rebuilds_the_seats_from_the_maps_section() {
    let two: Vec<StartSeat> = vec![1u8, 1, 1, 1, 2, 2, 2, 2]
        .into_iter()
        .zip([6u8, 5, 1, 2, 1, 5, 6, 2])
        .map(|(team, race)| StartSeat { team, race })
        .collect();
    let four: Vec<StartSeat> = vec![1u8, 1, 2, 2, 3, 3, 4, 4]
        .into_iter()
        .zip([3u8, 4, 5, 6, 1, 2, 3, 4])
        .map(|(team, race)| StartSeat { team, race })
        .collect();
    let mut host = Host::new(the_pit_teamed_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.auto_start = false;
    host.set_seat_sections([two, Vec::new(), four.clone()]);
    host.set_seat_teams(vec![1, 1, 1, 1, 2, 2, 2, 2]);
    // A joiner on the second open start (team 1, owner 2); the host picks race 7 (a chosen
    // race); computer seat 4 gets level 2; the joiner is ready.
    let mut ann = Client::new();
    let hello = ann.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    let _ = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    host.set_seat_race(0, 7);
    host.set_seat_level(4, 2);
    let _ = host.handle(
        PeerId(2),
        &Message::Ready {
            player: 2,
            ready: true,
        },
    );
    assert!(host.players.iter().any(|p| p.player == 2 && p.ready));
    // Four teams: the 4-team section's starts, 2 per team.
    let out = host.set_team_limit(4);
    assert!(!out.is_empty(), "the new setup is broadcast");
    assert_eq!(host.setup.team_limit, 4);
    let row = |s: &SeatByte| (s.kind, s.owner, s.team);
    let rows: Vec<_> = host.setup.slots.iter().map(row).collect();
    assert_eq!(
        rows,
        [
            (0, 1, 1),
            (0, 2, 1),
            (1, 0, 2),
            (1, 0, 2),
            (0, 3, 3),
            (0, 4, 3),
            (0, 5, 4),
            (0, 6, 4)
        ],
        "host and joiner on team 1, the computers on team 2, fresh open seats on 3 and 4"
    );
    assert_eq!(
        host.setup.slots[0].race, 7,
        "the host's chosen race goes with it"
    );
    assert_eq!(
        host.setup.slots[1].race, four[1].race,
        "an unchosen race is the new start's own"
    );
    assert_eq!(host.setup.slots[2].race, four[2].race);
    assert_eq!(
        host.setup.levels[2], 2,
        "the computer's difficulty goes with it"
    );
    assert_eq!(host.setup.levels[0], 1);
    assert!(
        host.players.iter().any(|p| p.player == 2 && p.ready),
        "the joiner's ready mark stays on the player"
    );
    assert_eq!(host.players.len(), 2, "no seated player is lost");
    // Back to two teams: the same occupants in the 2-team section (4 + 4).
    let out = host.set_team_limit(2);
    assert!(!out.is_empty());
    let rows: Vec<_> = host.setup.slots.iter().map(row).collect();
    assert_eq!(
        rows,
        [
            (0, 1, 1),
            (0, 2, 1),
            (0, 3, 1),
            (0, 4, 1),
            (1, 0, 2),
            (1, 0, 2),
            (0, 5, 2),
            (0, 6, 2)
        ]
    );
    assert_eq!(host.setup.slots[0].race, 7);
    assert_eq!(host.setup.levels[4], 2);
    assert!(host.players.iter().any(|p| p.player == 2 && p.ready));
}

/// MAP-01-15 / `0x0099D3E0`: a team limit the map has no section for, or whose section cannot
/// seat every player and computer seated now, is refused: the setup is unchanged and nothing
/// is sent (no one is dropped).
#[test]
fn a_team_limit_without_a_big_enough_section_is_refused_and_loses_nobody() {
    let setup = Setup {
        levels: Vec::new(),
        map_stem: "lan/Test_Map".into(),
        // Host (team 1) and two computers (team 3): three occupants.
        slots: vec![seat(0, 1, 1), seat(1, 2, 3), seat(1, 3, 3)],
        difficulty: 1,
        team_limit: 3,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let mut host = Host::new(setup, "host".into(), id(0xAA, 0xBB), 5);
    host.auto_start = false;
    // Fallfire's shape: 2 starts at 2 teams, 3 starts at 3 teams, no 4-team section.
    let two: Vec<StartSeat> = vec![
        StartSeat { team: 1, race: 1 },
        StartSeat { team: 2, race: 2 },
    ];
    let three: Vec<StartSeat> = vec![
        StartSeat { team: 1, race: 1 },
        StartSeat { team: 2, race: 2 },
        StartSeat { team: 3, race: 3 },
    ];
    host.set_seat_sections([two, three, Vec::new()]);
    host.set_seat_teams(vec![1, 3, 3]);
    let before = host.setup.clone();
    assert!(
        host.set_team_limit(2).is_empty(),
        "2 teams seat 2 starts, 3 occupants are seated"
    );
    assert_eq!(host.setup, before);
    assert!(
        host.set_team_limit(4).is_empty(),
        "the map has no 4-team section"
    );
    assert_eq!(host.setup, before);
    assert_eq!(host.players.len(), 1);
}

/// MAP-01-15 / `0x19C1`: the host page's player limit refuses a further joiner readably; a
/// resent Hello of an already joined player is still answered.
#[test]
fn the_host_page_player_limit_refuses_a_further_joiner() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 3);
    host.auto_start = false;
    host.set_player_limit(Some(2));
    assert_eq!(host.player_limit(), Some(2));
    let mut ann = Client::new();
    let hello = ann.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    let _ = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    let mut bob = Client::new();
    let other = bob.hello(id(0xAA, 0xBB), 2, "bob").unwrap();
    let out = host.handle(PeerId(101), &decode(&other).unwrap());
    assert!(
        out.iter().any(|(_, f)| matches!(
            decode(f),
            Ok(Message::Refused {
                reason: Refusal::Full,
                text
            }) if text.contains("player limit")
        )),
        "the player limit is 2: a third player is refused readably"
    );
    assert_eq!(host.players.len(), 2);
    let _ = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
}

/// MAP-01-15 (lane versus226): the lobby's wire does not change for a versus map's section
/// seats. The same `Setup` record carries the section's slot count (8 for The_Pit's 2-team
/// section, the largest any shipped versus map needs) with its team bytes, and encodes and
/// decodes to the same setup byte for byte as any other seat table.
#[test]
fn a_versus_lobby_of_eight_section_slots_round_trips_the_same_setup_record() {
    let mut setup = the_pit_teamed_setup();
    setup.slots = setup
        .slots
        .iter()
        .enumerate()
        .map(|(i, s)| SeatByte {
            team: if i < 4 { 1 } else { 2 },
            ..*s
        })
        .collect();
    // The wire carries one difficulty byte per seat; the host fills the missing ones from the
    // lobby difficulty.
    setup.levels = vec![setup.difficulty.min(3); setup.slots.len()];
    let bytes = setup.encode().expect("eight slots fit MAX_SEATS");
    assert_eq!(Setup::decode(&bytes).unwrap(), setup);
    // The same 8 slots as before the change (no field added): the payload starts with the map
    // stem's length byte and the stem, then the slot count byte 8.
    assert_eq!(
        bytes.first().map(|b| usize::from(*b)),
        Some(setup.map_stem.len()),
        "the map stem's length byte first"
    );
    assert_eq!(
        bytes.get(1 + setup.map_stem.len()),
        Some(&8u8),
        "one count byte, then eight 5-byte slots"
    );
}

#[test]
fn the_host_sets_seat_kinds_only_while_alone_and_owners_follow_the_seat_order() {
    let seat = |kind| SeatByte {
        kind,
        owner: 0,
        race: 1,
        team: 0,
    };
    let setup = Setup {
        levels: Vec::new(),
        map_stem: "The_Pit".into(),
        slots: vec![seat(0), seat(0), seat(2), seat(2)],
        difficulty: 1,
        team_limit: 2,
        template: String::new(),
        players: Vec::new(),
        password: false,
        order_stagger: false,
        formation_fight: false,
    };
    let mut host = Host::new(setup, "host".into(), id(0xAA, 0xBB), 3);
    // Seat 2 becomes a player seat, seat 3 a computer: owners 1..3 over the open seats.
    host.set_seat_kind(2, 0).unwrap();
    host.set_seat_kind(3, 1).unwrap();
    let table: Vec<(u8, u8)> = host.setup.slots.iter().map(|s| (s.kind, s.owner)).collect();
    assert_eq!(table, vec![(0, 1), (0, 2), (0, 3), (1, 0)]);
    // The host's own seat and an unknown kind are refused readably.
    assert!(host
        .set_seat_kind(0, 2)
        .unwrap_err()
        .contains("host's own seat"));
    assert!(host.set_seat_kind(1, 7).is_err());
    // After a join the seats are fixed.
    let mut c = Client::new();
    let hello = c.hello(id(0xAA, 0xBB), 1, "x").unwrap();
    host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    assert!(host.set_seat_kind(2, 2).unwrap_err().contains("fixed"));
}

#[test]
fn hero_blobs_round_trip_and_refuse_garbage() {
    let card = sf_net::hero::HeroCard {
        name: "Rhian".into(),
        female: true,
        head: 7,
        archetype: 3,
        spec: 2,
        stats: [30, 25, 25, 40, 25, 25, 30],
        level: 12,
        template: "pdm_03".into(),
        save: (0..5000u32).map(|i| (i % 251) as u8).collect(),
    };
    let blob = card.encode().unwrap();
    assert_eq!(sf_net::hero::HeroCard::decode(&blob).unwrap(), card);
    let mut asm = sf_net::hero::Assembly::default();
    let parts = sf_net::hero::chunks(&blob).unwrap();
    let mut whole = None;
    for (i, t, d) in parts.iter().rev() {
        whole = asm.offer(*i, *t, d).or(whole);
    }
    assert_eq!(whole.as_deref(), Some(blob.as_slice()), "any chunk order");
    // Truncations and random bytes never panic and are refused.
    for cut in 0..blob.len().min(200) {
        assert!(sf_net::hero::HeroCard::decode(&blob[..cut]).is_err());
    }
    let mut x = 0x1234_5678u32;
    for _ in 0..2000 {
        let len = (x % 300) as usize;
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let _ = sf_net::hero::HeroCard::decode(&bytes);
        let _ = Setup::decode(&bytes);
    }
    // A chunk outside its blob is refused.
    assert!(asm.offer(5, 3, &[1]).is_none());
    assert!(asm.offer(0, 0, &[1]).is_none());
}

// ---------------------------------------------------------------- MODREPO L5: the mod list and refusal

/// MODREPO-01-139, -140: `ModList` round-trips whole and in chunks; every bound refuses oversized
/// or malformed entries without panicking.
#[test]
fn modrepo_01_139_modlist_round_trips_and_chunks_reassemble() {
    let entry = ModListEntry {
        id: "greyfell_extended".into(),
        version: "1.2.0".into(),
        mod_hash: 0x0123_4567_89AB_CDEF,
        sha256: Some([0xAB; 32]),
        repo: Some(ModListRepo {
            id: "openforce-community".into(),
            root_fingerprint: "cd".repeat(32),
            url: format!("https://example.org/{}", "p".repeat(1900)),
        }),
        inert: false,
        options: Vec::new(),
    };
    let small = ModListData {
        set_hash: 0xDEAD_BEEF,
        entries: vec![entry.clone()],
    };
    let frames = encode_modlist_frames(&small).expect("encodes");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].first().copied(), Some(KIND_MODLIST));
    let decoded = decode(&frames[0]).expect("decodes");
    assert_eq!(
        decoded,
        Message::ModList {
            set_hash: small.set_hash,
            entries: small.entries.clone(),
        }
    );

    // A list over one datagram's budget splits into 1024-byte chunks and reassembles under the
    // same bounds, even out of order and with duplicates.
    let mut big = ModListData {
        set_hash: 0xCAFE,
        entries: Vec::new(),
    };
    for i in 0..40u32 {
        big.entries.push(ModListEntry {
            id: format!("mod_{i:02}"),
            version: format!("1.0.{i}"),
            mod_hash: u64::from(i) + 1,
            sha256: None,
            repo: Some(ModListRepo {
                id: "repo".into(),
                root_fingerprint: "0f".repeat(32),
                url: format!("https://example.org/{}/{}", i, "x".repeat(1900)),
            }),
            inert: false,
            options: Vec::new(),
        });
    }
    validate_modlist(&big).expect("within bounds");
    let frames = encode_modlist_frames(&big).expect("chunked frames");
    assert!(frames.len() > 1, "over 64 KiB splits into chunks");
    let mut messages: Vec<Message> = frames
        .iter()
        .map(|f| decode(f).expect("a chunk decodes"))
        .collect();
    assert!(messages
        .iter()
        .all(|m| matches!(m, Message::ModListChunk { .. })));
    assert_eq!(messages[0].kind(), KIND_MODLIST_CHUNK);
    messages.reverse();
    messages.push(messages[0].clone()); // a duplicate chunk is harmless
    let mut assembly = ModListAssembly::new();
    let mut whole = None;
    for message in &messages {
        whole = assembly.push(message).expect("valid chunk").or(whole);
    }
    let whole = whole.expect("every chunk arrived");
    assert_eq!(whole, big);

    // A corrupt chunk (bad crc) is refused.
    let mut bad = messages[0].clone();
    if let Message::ModListChunk { crc, .. } = &mut bad {
        *crc ^= 1;
    }
    assert!(ModListAssembly::new().push(&bad).is_err());
    // The body decoder refuses a trailing byte and over-long input.
    let mut payload = vec![0u8; 10];
    payload[9] = 0;
    assert!(decode_modlist_payload(&payload).is_ok());
    payload.push(0);
    assert_eq!(
        decode_modlist_payload(&payload),
        Err(DecodeError::LengthMismatch)
    );
}

/// MODREPO-01-140: every decoder bound of `ModList` refuses a bad entry.
#[test]
fn modrepo_01_140_modlist_bounds_refuse_bad_entries() {
    let good = ModListData {
        set_hash: 1,
        entries: vec![ModListEntry {
            id: "core".into(),
            version: "1.0".into(),
            mod_hash: 2,
            sha256: None,
            repo: Some(ModListRepo {
                id: "repo".into(),
                root_fingerprint: "ab".repeat(32),
                url: "https://example.org/".into(),
            }),
            inert: false,
            options: Vec::new(),
        }],
    };
    let frame = encode_message(&Message::ModList {
        set_hash: good.set_hash,
        entries: good.entries.clone(),
    })
    .expect("encodes");
    assert!(decode(&frame).is_ok());

    // Over 256 entries: the encoder refuses, and the decoder refuses the patched count.
    let many = ModListData {
        set_hash: 1,
        entries: (0..=MAX_MODLIST_ENTRIES)
            .map(|i| ModListEntry {
                id: format!("m{i}"),
                version: "1".into(),
                mod_hash: i as u64,
                sha256: None,
                repo: None,
                inert: false,
                options: Vec::new(),
            })
            .collect(),
    };
    assert!(encode_modlist_frames(&many).is_err());
    assert!(validate_modlist(&many).is_err());
    let mut over = frame.clone();
    over[11] = 1;
    over[12] = 1; // 257 = 0x0101 at the count (header 3 + set_hash 8)
    assert!(matches!(decode(&over), Err(DecodeError::BadField { .. })));

    // Bad entry fields are refused by the encoder...
    let bad = |edit: &dyn Fn(&mut ModListEntry)| {
        let mut e = good.entries[0].clone();
        edit(&mut e);
        let list = ModListData {
            set_hash: 1,
            entries: vec![e],
        };
        validate_modlist(&list).is_err() && encode_modlist_frames(&list).is_err()
    };
    assert!(bad(&|e| e.id = "bad/id".into()), "not a plain id");
    assert!(bad(&|e| e.id = ".".into()), "dot-only id");
    assert!(bad(&|e| e.version = "1.2.3.4.5".into()), "too many parts");
    assert!(bad(&|e| e.version = "1.x".into()), "not a version");
    assert!(bad(&|e| e.version = "1.0".repeat(12)), "over 32 bytes");
    assert!(bad(&|e| {
        if let Some(r) = &mut e.repo {
            r.url = "http://example.org/".into();
        }
    }));
    assert!(bad(&|e| {
        if let Some(r) = &mut e.repo {
            r.root_fingerprint = "zz".into();
        }
    }));
    assert!(bad(&|e| {
        if let Some(r) = &mut e.repo {
            r.id = "x".repeat(65);
        }
    }));

    // ...and the decoder refuses mutated wire bytes too (not only the encoder).
    let mut mutated = frame.clone();
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let at = find(&mutated, b"https://").expect("url");
    mutated[at + 4] = b'x'; // https -> httpx
    assert!(matches!(
        decode(&mutated),
        Err(DecodeError::BadField { .. })
    ));
    let mut mutated = frame.clone();
    let at = find(&mutated, b"abababab").expect("fingerprint");
    mutated[at] = b'z';
    assert!(matches!(
        decode(&mutated),
        Err(DecodeError::BadField { .. })
    ));
    let mut mutated = frame.clone();
    let at = find(&mutated, b"1.0").expect("version");
    mutated[at] = b'x';
    assert!(matches!(
        decode(&mutated),
        Err(DecodeError::BadField { .. })
    ));
    let mut trailing = frame.clone();
    trailing.push(0);
    let len = u16::from_le_bytes([trailing[1], trailing[2]]) + 1;
    trailing[1..3].copy_from_slice(&len.to_le_bytes());
    assert_eq!(decode(&trailing), Err(DecodeError::LengthMismatch));
    // An unknown refusal code in Refused is refused.
    let mut refused = encode_message(&Message::Refused {
        reason: Refusal::Other,
        text: "x".into(),
    })
    .expect("encodes");
    refused[3] = 99;
    assert!(matches!(
        decode(&refused),
        Err(DecodeError::BadField { .. })
    ));
}

/// MODREPO-01-162: a mod's options and its inert mark round-trip; an option list over its bound, out
/// of order, with a key twice or with a key that is not plain is refused. A session layer's id passes.
#[test]
fn modrepo_01_162_the_options_of_a_mod_round_trip_in_one_form() {
    let list = |id: &str, options: Vec<(String, i32)>| ModListData {
        set_hash: 1,
        entries: vec![ModListEntry {
            id: id.into(),
            version: "1.0".into(),
            mod_hash: 2,
            sha256: None,
            repo: None,
            inert: true,
            options,
        }],
    };
    let opt = |key: &str, value: i32| (key.to_string(), value);
    let good = list(
        "restored-content",
        vec![opt("mage-war", 1), opt("versus-solo", -7)],
    );
    let frames = encode_modlist_frames(&good).expect("encodes");
    assert_eq!(
        decode(&frames[0]),
        Ok(Message::ModList {
            set_hash: 1,
            entries: good.entries.clone(),
        })
    );
    for bad in [
        vec![opt("b", 1), opt("a", 1)],
        vec![opt("a", 1), opt("a", 0)],
        vec![opt("no/slash", 1)],
        (0..33).map(|i| opt(&format!("o{i:02}"), 1)).collect(),
    ] {
        assert!(encode_modlist_frames(&list("m", bad)).is_err());
    }
    // The decoder refuses the same: the two keys swapped on the wire.
    let mut frame = encode_modlist_frames(&list("m", vec![opt("ka", 1), opt("kb", 1)]))
        .expect("encodes")
        .remove(0);
    let a = frame.windows(2).position(|w| w == b"ka").expect("key");
    let b = frame.windows(2).position(|w| w == b"kb").expect("key");
    frame.swap(a + 1, b + 1);
    assert!(matches!(decode(&frame), Err(DecodeError::BadField { .. })));
    for id in [
        "overhaul:old-overhaul",
        "overhaul:old-overhaul#big",
        "overhaul:old-overhaul#Big Ü-Pak #1",
        "campaign:folder#name",
        "campaign:Mein Feld Ü#Teil 1",
    ] {
        assert!(encode_modlist_frames(&list(id, Vec::new())).is_ok(), "{id}");
    }
    // A session layer's id may be longer than a plain mod id: a 64-byte manifest id plus
    // `overhaul:` and a package name, and a campaign folder and file name.
    let long_id = "a".repeat(64);
    for id in [
        format!("overhaul:{long_id}"),
        format!("overhaul:{long_id}#Hinters Hof Ü"),
        format!("campaign:{}#{}", "b".repeat(200), "c".repeat(120)),
    ] {
        let frames = encode_modlist_frames(&list(&id, Vec::new())).expect("encodes");
        assert_eq!(
            decode(&frames[0]),
            Ok(Message::ModList {
                set_hash: 1,
                entries: list(&id, Vec::new()).entries,
            }),
            "{id}"
        );
    }
    let too_long = format!("campaign:{}", "d".repeat(MAX_SESSION_ID + 1));
    for bad in [
        "overhaul:old-overhaul#",
        "overhaul:bad id#pak",
        "overhaul:old-overhaul#a\nb",
        "campaign:",
        "campaign:bad\u{0}name",
        too_long.as_str(),
    ] {
        assert!(
            encode_modlist_frames(&list(bad, Vec::new())).is_err(),
            "{bad:?}"
        );
    }
    assert!(encode_modlist_frames(&list("other:x", Vec::new())).is_err());
}

/// MODREPO-01-138 + owner 2026-12-20: a differing gameplay mod set is a warning the joiner can
/// override with "Join anyway"; the file checks and password still come first, and the host
/// sends its ModList with the warning and on request.
#[test]
fn modrepo_01_138_mod_mismatch_warns_with_modlist_and_join_anyway_admits() {
    let mut host_id = id(0xAA, 0xBB);
    host_id.mods = 0xA0;
    let mut their_id = id(0xAA, 0xBB);
    their_id.mods = 0xB0;
    let mut host = Host::new(two_v_two_setup(), "host".into(), host_id, 7);
    let list = ModListData {
        set_hash: host_id.mods,
        entries: vec![ModListEntry {
            id: "core_lib".into(),
            version: "0.4.0".into(),
            mod_hash: 0x44,
            sha256: Some([1; 32]),
            repo: None,
            inert: false,
            options: Vec::new(),
        }],
    };
    host.set_mod_list(Some(list.clone()));
    let mut c = Client::new();
    let hello = c.hello(their_id, 1, "joiner").expect("hello");
    let out = host.handle(PeerId(100), &decode(&hello).unwrap());
    assert!(out.iter().any(|(_, f)| matches!(
        decode(f),
        Ok(Message::Refused {
            reason: Refusal::Mods,
            ..
        })
    )));
    assert!(out
        .iter()
        .any(|(_, f)| matches!(decode(f), Ok(Message::ModList { .. }))));
    assert_eq!(host.admitted, None, "not admitted until Join anyway");
    for (_, frame) in &out {
        c.handle(&decode(frame).expect("decodes"));
    }
    match &c.refusal {
        Some((Refusal::Mods, text)) => assert!(text.contains("other mods"), "{text}"),
        other => panic!("expected the mod warning, got {other:?}"),
    }
    assert_eq!(c.mod_list.as_ref(), Some(&list));

    // On request the host sends the list again.
    let req = c.request_mod_list().expect("request encodes");
    let out = host.handle(PeerId(100), &decode(&req).unwrap());
    assert!(out
        .iter()
        .any(|(_, f)| matches!(decode(f), Ok(Message::ModList { .. }))));

    // Password is still a hard refusal, checked before the warning.
    host.set_password("pw");
    let mut c2 = Client::new();
    let bad = c2.hello_with(their_id, 1, "joiner", "wrong").unwrap();
    let out = host.handle(PeerId(101), &decode(&bad).unwrap());
    assert!(out.iter().any(|(_, f)| matches!(
        decode(f),
        Ok(Message::Refused {
            reason: Refusal::Password,
            ..
        })
    )));

    // An older protocol is refused as a version mismatch.
    let mut old = decode(
        &encode_message(&Message::Hello {
            version: PROTOCOL_VERSION - 1,
            rules_hash: 0xAA,
            map_hash: 0xBB,
            seat_count: 1,
            name: "old".into(),
            nonce: 0,
            password: 0,
            exe_hash: 0xE1,
            gamedata_hash: 0xDA7A,
            jobdata_hash: 0x10B,
            sync_check: SYNC_CHECK,
            sync_steps: SYNC_STEPS,
            mods_hash: 0xA0,
            mods_override: false,
        })
        .unwrap(),
    )
    .unwrap();
    if let Message::Hello { version, .. } = &mut old {
        *version = PROTOCOL_VERSION - 1;
    }
    let out = host.handle(PeerId(102), &old);
    assert!(out.iter().any(|(_, f)| matches!(
        decode(f),
        Ok(Message::Refused {
            reason: Refusal::Version,
            ..
        })
    )));

    // The file checks run before the mod warning.
    let mut bad_exe = their_id;
    bad_exe.exe ^= 1;
    let mut c3 = Client::new();
    let hello = c3.hello_with(bad_exe, 1, "joiner", "pw").unwrap();
    let out = host.handle(PeerId(103), &decode(&hello).unwrap());
    assert!(out.iter().any(|(_, f)| matches!(
        decode(f),
        Ok(Message::Refused {
            reason: Refusal::Exe,
            ..
        })
    )));

    // "Join anyway": the override Hello admits the differing mod set.
    let mut c4 = Client::new();
    let hello = c4
        .hello_with_override(their_id, 1, "joiner", "pw", true)
        .unwrap();
    let out = host.handle(PeerId(104), &decode(&hello).unwrap());
    assert!(out
        .iter()
        .any(|(_, f)| matches!(decode(f), Ok(Message::Welcome { .. }))));
    assert_eq!(host.admitted, Some(2));
    // The same mod set joins with no warning and no override.
    let mut host2 = Host::new(two_v_two_setup(), "host".into(), host_id, 7);
    let mut c5 = Client::new();
    let hello = c5.hello(host_id, 1, "same").unwrap();
    let out = host2.handle(PeerId(105), &decode(&hello).unwrap());
    assert!(out
        .iter()
        .any(|(_, f)| matches!(decode(f), Ok(Message::Welcome { .. }))));
    assert_eq!(host2.admitted, Some(2));
}

/// The stream-0 game must have bumped the protocol number like every earlier change; an older
/// peer is refused by the version check. Version 19 adds the leave agreement messages (MP-01-34) and the batch-29 shared-play rules (0x006E0B00, 0x006F4A57).
#[test]
fn protocol_version_is_bumped_for_the_mod_handshake_the_race_and_the_start_request() {
    assert_eq!(PROTOCOL_VERSION, 19);
}

/// FACTION-02-6: every player picks its start. The occupants change places; the owner number, the
/// team, the difficulty and a chosen race go with the player, a race nobody chose is the start's.
/// Another player's start is refused, the seat comes from the link, and Start ends it.
#[test]
fn a_player_picks_its_start_and_keeps_its_race_team_and_number() {
    let mut setup = two_v_two_setup();
    setup.slots = vec![seat(0, 6, 1), seat(0, 5, 1), seat(1, 1, 2), seat(1, 8, 2)];
    setup.levels = vec![1, 1, 0, 3];
    let mut host = Host::new(setup, "host".into(), id(0xAA, 0xBB), 9);
    host.set_own_races(&[6, 5, 1, 2]);
    let table = |h: &Host| -> Vec<(u8, u8, u8, u8)> {
        h.setup
            .slots
            .iter()
            .map(|s| (s.kind, s.owner, s.race, s.team))
            .collect()
    };
    let mut c = Client::new();
    let hello = c.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
    // Ann plays race 7 and takes start 3, where a computer had race 8 chosen for it. The payload's
    // player number (the host's) is not read.
    host.handle(PeerId(2), &Message::Race { player: 1, race: 7 });
    let out = host.handle(
        PeerId(2),
        &Message::StartPoint {
            player: 1,
            start: 3,
        },
    );
    assert!(!out.is_empty());
    assert_eq!(
        table(&host),
        vec![(0, 1, 6, 1), (1, 0, 8, 2), (1, 0, 1, 2), (0, 2, 7, 1)]
    );
    assert_eq!(host.setup.levels, vec![1, 3, 0, 1]);
    // The host's own start: its unchosen race is the new start's, and so is the computer's.
    host.set_seat_start(0, 2).unwrap();
    assert_eq!(
        table(&host),
        vec![(1, 0, 6, 2), (1, 0, 8, 2), (0, 1, 1, 1), (0, 2, 7, 1)]
    );
    // Refused: another player's start (both ways), a start the map lacks, another player's seat,
    // a sender without a seat; the table stays.
    let before = table(&host);
    assert!(host.set_seat_start(2, 3).unwrap_err().contains("holds"));
    assert!(host.set_seat_start(0, 3).unwrap_err().contains("holds"));
    assert!(host.set_seat_start(3, 0).unwrap_err().contains("its own"));
    assert!(host.set_seat_start(2, 9).is_err());
    for (peer, start) in [(2, 2), (2, 9), (2, 3), (7, 0)] {
        let out = host.handle(PeerId(peer), &Message::StartPoint { player: 2, start });
        assert!(out.is_empty(), "peer {peer} start {start}");
    }
    assert_eq!(table(&host), before);
    host.started = true;
    assert!(host
        .handle(
            PeerId(2),
            &Message::StartPoint {
                player: 2,
                start: 0
            }
        )
        .is_empty());
    assert_eq!(table(&host), before);
}

/// FACTION-02-6: the host keeps number 1 on any start, also when it then changes seat kinds, and
/// the next player takes the open seat before it.
#[test]
fn a_host_on_a_later_start_keeps_its_number() {
    let mut host = Host::new(two_v_two_setup(), "host".into(), id(0xAA, 0xBB), 9);
    host.set_seat_start(0, 3).unwrap();
    host.set_seat_kind(1, 1).unwrap();
    host.set_seat_kind(0, 0).unwrap();
    let owners: Vec<(u8, u8)> = host.setup.slots.iter().map(|s| (s.kind, s.owner)).collect();
    assert_eq!(owners, vec![(0, 2), (1, 0), (0, 3), (0, 1)]);
    assert!(host.set_seat_kind(3, 2).is_err(), "the host's own seat");
    let mut c = Client::new();
    let hello = c.hello(id(0xAA, 0xBB), 1, "ann").unwrap();
    host.handle(PeerId(100), &decode(&hello).unwrap());
    assert_eq!(host.admitted, Some(2));
}
