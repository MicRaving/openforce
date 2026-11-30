// SPDX-License-Identifier: GPL-3.0-or-later
//! The fake bus: the in-memory transport the protocol proofs run over. One endpoint per
//! session (the shape of one UDP socket per peer, C.3), whole datagrams in flight, and a
//! seeded chaos shim that drops, duplicates, reorders and delays them. A step clock the
//! tests advance decides when a packet is recv-able. The shim's xorshift decides nothing in
//! the simulation (the worlds' one stream is the world's `GameRng`, MP-01-02); it only moves
//! bytes.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::link::{Link, PeerId};

/// The shared state of one fake network: a queue per endpoint, the chaos shim, the clock.
struct BusState {
    queues: BTreeMap<u16, std::collections::VecDeque<(u64, PeerId, Vec<u8>)>>,
    chaos: Chaos,
    loss_permille: u32,
    duplicate_permille: u32,
    reorder_permille: u32,
    latency_rounds: u64,
    step: u64,
    sent: u64,
    dropped: u64,
    duplicated: u64,
    reordered: u64,
    delivered: u64,
}

/// The harness's own xorshift: it decides only what the bus does to a packet.
struct Chaos {
    state: u64,
}

impl Chaos {
    fn new(seed: u64) -> Self {
        Chaos {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).max(1),
        }
    }

    fn next(&mut self) -> u64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }

    fn permille(&mut self, permille: u32) -> bool {
        self.below(1000) < u64::from(permille)
    }
}

/// One fake network. `seed 0` is a clean link (no loss, no delay).
pub struct FakeBus {
    state: Rc<RefCell<BusState>>,
}

impl FakeBus {
    /// A bus with the given chaos, in permille (loss, duplication, reorder) and the latency
    /// bound in rounds (0..=latency extra rounds per packet). Seed 0 = a clean link.
    pub fn new(seed: u64, loss: u32, duplicate: u32, reorder: u32, latency: u64) -> Self {
        FakeBus {
            state: Rc::new(RefCell::new(BusState {
                queues: BTreeMap::new(),
                chaos: Chaos::new(seed.max(1)),
                loss_permille: if seed == 0 { 0 } else { loss },
                duplicate_permille: if seed == 0 { 0 } else { duplicate },
                reorder_permille: if seed == 0 { 0 } else { reorder },
                latency_rounds: if seed == 0 { 0 } else { latency },
                step: 0,
                sent: 0,
                dropped: 0,
                duplicated: 0,
                reordered: 0,
                delivered: 0,
            })),
        }
    }

    /// Advance the clock to `step`: packets whose due time has come are recv-able.
    pub fn set_step(&self, step: u64) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.step = step;
        }
    }

    /// One endpoint of the bus: what a session pumps (a session never sees another's queue).
    pub fn endpoint(&self, me: PeerId) -> BusLink {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.queues.entry(me.0).or_default();
        }
        BusLink {
            me,
            bus: Rc::clone(&self.state),
        }
    }

    /// The counters: `(sent, delivered, dropped, duplicated, reordered)`.
    pub fn counters(&self) -> (u64, u64, u64, u64, u64) {
        match self.state.try_borrow() {
            Ok(state) => (
                state.sent,
                state.delivered,
                state.dropped,
                state.duplicated,
                state.reordered,
            ),
            Err(_) => (0, 0, 0, 0, 0),
        }
    }
}

/// One session's endpoint on a [`FakeBus`].
pub struct BusLink {
    me: PeerId,
    bus: Rc<RefCell<BusState>>,
}

impl Link for BusLink {
    fn send(&mut self, to: PeerId, datagram: &[u8]) {
        let Ok(mut state) = self.bus.try_borrow_mut() else {
            return;
        };
        state.sent += 1;
        // The shim's decisions first, each from the chaos stream in a fixed order (loss,
        // duplication, reorder, then the latency draw), so a change elsewhere never shifts
        // what the shim does to one packet.
        let loss_permille = state.loss_permille;
        let duplicate_permille = state.duplicate_permille;
        let reorder_permille = state.reorder_permille;
        let latency_rounds = state.latency_rounds;
        let (drop_it, duplicate, reorder, latency) = {
            let chaos = &mut state.chaos;
            (
                chaos.permille(loss_permille),
                chaos.permille(duplicate_permille),
                chaos.permille(reorder_permille),
                latency_rounds,
            )
        };
        if drop_it {
            state.dropped += 1;
            return;
        }
        if duplicate {
            state.duplicated += 1;
        }
        let due = state.step
            + if latency > 0 {
                state.chaos.below(latency + 1)
            } else {
                0
            };
        let queue = state.queues.entry(to.0).or_default();
        queue.push_back((due, self.me, datagram.to_vec()));
        if duplicate {
            queue.push_back((due, self.me, datagram.to_vec()));
        }
        let length = queue.len();
        let swapped = length >= 2 && reorder;
        if swapped {
            queue.swap(length - 2, length - 1);
        }
        if swapped {
            state.reordered += 1;
        }
    }

    fn recv(&mut self) -> Option<(PeerId, Vec<u8>)> {
        let mut state = self.bus.try_borrow_mut().ok()?;
        let step = state.step;
        let queue = state.queues.get_mut(&self.me.0)?;
        let index = queue.iter().position(|(due, _, _)| *due <= step)?;
        let (_, from, bytes) = queue.remove(index)?;
        state.delivered += 1;
        Some((from, bytes))
    }

    fn sent(&self) -> u64 {
        self.bus.try_borrow().map(|s| s.sent).unwrap_or(0)
    }

    fn delivered(&self) -> u64 {
        self.bus.try_borrow().map(|s| s.delivered).unwrap_or(0)
    }
}

/// A kept alias under the old name, so the harness's wording ("the fake link") and the bus
/// (its shape) stay one thing in the reports.
pub type FakeLink = FakeBus;

/// A chaos shim above any link (the UDP socket included): the same loss, duplication,
/// reorder and latency the in-memory bus applies, wrapped around the real transport for the
/// transport tests. Seed 0 passes everything through untouched.
pub struct Lossy<L: Link> {
    pub inner: L,
    chaos: Chaos,
    loss_permille: u32,
    duplicate_permille: u32,
    latency_rounds: u64,
    step: u64,
    held: std::collections::VecDeque<(u64, PeerId, Vec<u8>)>,
    dropped: u64,
    duplicated: u64,
}

impl<L: Link> Lossy<L> {
    pub fn new(inner: L, seed: u64, loss: u32, duplicate: u32, latency: u64) -> Self {
        Lossy {
            inner,
            chaos: Chaos::new(seed.max(1)),
            loss_permille: if seed == 0 { 0 } else { loss },
            duplicate_permille: if seed == 0 { 0 } else { duplicate },
            latency_rounds: if seed == 0 { 0 } else { latency },
            step: 0,
            held: std::collections::VecDeque::new(),
            dropped: 0,
            duplicated: 0,
        }
    }

    pub fn set_step(&mut self, step: u64) {
        self.step = step;
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn duplicated(&self) -> u64 {
        self.duplicated
    }
}

impl<L: Link> Link for Lossy<L> {
    fn send(&mut self, to: PeerId, datagram: &[u8]) {
        let drop_it = self.chaos.permille(self.loss_permille);
        let duplicate = self.chaos.permille(self.duplicate_permille);
        if drop_it {
            self.dropped += 1;
            return;
        }
        if duplicate {
            self.duplicated += 1;
            self.inner.send(to, datagram);
        }
        self.inner.send(to, datagram);
    }

    fn recv(&mut self) -> Option<(PeerId, Vec<u8>)> {
        // Whatever the inner link hands over first, then what the latency held back.
        if let Some(packet) = self.inner.recv() {
            if self.latency_rounds > 0 && self.chaos.below(2) == 0 {
                let due = self.step + self.chaos.below(self.latency_rounds + 1);
                self.held.push_back((due, packet.0, packet.1));
            } else {
                return Some(packet);
            }
        }
        let step = self.step;
        let index = self.held.iter().position(|(due, _, _)| *due <= step)?;
        let (_, from, bytes) = self.held.remove(index)?;
        Some((from, bytes))
    }

    fn sent(&self) -> u64 {
        self.inner.sent()
    }

    fn delivered(&self) -> u64 {
        self.inner.delivered()
    }
}
