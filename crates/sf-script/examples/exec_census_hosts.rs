// SPDX-License-Identifier: GPL-3.0-or-later
//! The execution census with the engine host surface installed: how far do the shipped chunks
//! get once the *named* barrier of WP-06's census has a placeholder behind it?
//!
//! WP-06's census (`crates/sf-lua/examples/exec_census.rs`) runs every shipped compiled chunk
//! against the standard library alone: **7,640 / 10,518 execute**, **2,876 stop at a call or an
//! index of a nil** (`evidence/wave-s-06-lua.md`). This instrument re-runs the same population
//! with [`sf_script::host`] installed, so the number that changes is the host surface's size and
//! the categories say where it now stops.
//!
//! Four environments, same chunks, same budget:
//!
//! * **bare** - the standard library only. The "before" figure, reproduced here so the two
//!   numbers come from one instrument.
//! * **host** - standard library + the 765-name host surface, **globals only**
//!   (`host::install_globals`): the layer wave T measured.
//! * **host+members** - the same, plus the 186 measured members of the 126 table-shaped
//!   globals (`host::install`). The difference between this pass and the one above is the member
//!   surface's whole contribution, and nothing else.
//! * **host+register** - standard library + the tolua register (`ScriptServer`, 757
//!   declarations, unimplemented ones loud) + the host globals. A stop at a register declaration
//!   and a stop at a host global are different categories.
//!
//! Cross-pass transitions are reported per chunk (blocked -> executed, executed -> failed, ...),
//! because installing a global can change a script's `if X == nil` branch as easily as it can
//! unblock a call. A chunk that executes here **executed against placeholders**: that is not
//! engine behaviour, and the report says so.
//!
//! Run from `Rust/` (release; the install is read in place, nothing is written):
//!
//! ```text
//!     SF_CENSUS_BUDGET=2000000 cargo run -q -p sf-script --example exec_census_hosts --release
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use sf_lua::{State, Value};
use sf_script::census::Category;
use sf_script::host::{self, HostApi, StubHost};
use sf_script::ScriptServer;

fn budget() -> u64 {
    std::env::var("SF_CENSUS_BUDGET")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000_000)
}

/// A host that counts the calls that reached it and delegates to [`StubHost`].
///
/// The counter is an observation, not an input: it cannot change a value the stub returns.
struct CountingHost {
    stub: StubHost,
    calls: RefCell<BTreeMap<&'static str, u64>>,
    members: RefCell<BTreeMap<(String, String), u64>>,
    instance_members: RefCell<BTreeMap<(String, String), u64>>,
    instances: RefCell<BTreeMap<String, u64>>,
    other: RefCell<BTreeMap<String, u64>>,
}

impl CountingHost {
    fn new() -> CountingHost {
        CountingHost {
            stub: StubHost::new(),
            calls: RefCell::new(BTreeMap::new()),
            members: RefCell::new(BTreeMap::new()),
            instance_members: RefCell::new(BTreeMap::new()),
            instances: RefCell::new(BTreeMap::new()),
            other: RefCell::new(BTreeMap::new()),
        }
    }

    fn note(&self, name: &str) {
        match host::find(name) {
            Some(entry) => {
                let mut calls = self.calls.borrow_mut();
                let slot = calls.entry(entry.name).or_insert(0);
                *slot = slot.saturating_add(1);
            }
            None => {
                let mut other = self.other.borrow_mut();
                let slot = other.entry(name.to_string()).or_insert(0);
                *slot = slot.saturating_add(1);
            }
        }
    }
}

impl HostApi for CountingHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_lua::R<Vec<Value>> {
        self.note(name);
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_lua::R<Option<Value>> {
        self.stub.data(name)
    }

    fn member(
        &self,
        owner: &str,
        member: &str,
        args: &[Value],
        form: host::MemberShape,
    ) -> sf_lua::R<Vec<Value>> {
        let mut reached = self.members.borrow_mut();
        let slot = reached
            .entry((owner.to_string(), member.to_string()))
            .or_insert(0);
        *slot = slot.saturating_add(1);
        self.stub.member(owner, member, args, form)
    }

    fn member_data(&self, owner: &str, member: &str) -> sf_lua::R<Option<Value>> {
        self.stub.member_data(owner, member)
    }

    fn instance(&self, class: &str, args: &[Value]) -> sf_lua::R<Option<Value>> {
        let mut reached = self.instances.borrow_mut();
        let slot = reached.entry(class.to_string()).or_insert(0);
        *slot = slot.saturating_add(1);
        self.stub.instance(class, args)
    }

    fn instance_member(
        &self,
        class: &str,
        member: &str,
        args: &[Value],
        form: host::MemberShape,
    ) -> sf_lua::R<Vec<Value>> {
        let mut reached = self.instance_members.borrow_mut();
        let slot = reached
            .entry((class.to_string(), member.to_string()))
            .or_insert(0);
        *slot = slot.saturating_add(1);
        self.stub.instance_member(class, member, args, form)
    }

    fn instance_data(&self, class: &str, member: &str) -> sf_lua::R<Option<Value>> {
        self.stub.instance_data(class, member)
    }
}

/// What one environment did with one chunk.
#[derive(Clone)]
struct Outcome {
    category: Category,
    reason: String,
}

/// The environments a pass can install.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Environment {
    Bare,
    Host,
    HostMembers,
    HostLocalInstances,
    HostInstances,
    HostTables,
    HostAndRegister,
}

impl Environment {
    fn label(self) -> String {
        match self {
            Environment::Bare => "bare (standard library only)".to_string(),
            Environment::Host => {
                "host (standard library + 765-name globals, no members)".to_string()
            }
            Environment::HostMembers => format!(
                "host+members (standard library + 765-name globals + {} measured members, no \
                 instance protocol)",
                host::MEMBER_ENTRIES
            ),
            Environment::HostLocalInstances => format!(
                "host+members+instances-local (standard library + 765-name globals + {} measured \
                 members + {} local-flow instance members of {} classes, `new` returns an object)",
                host::MEMBER_ENTRIES,
                host::INSTANCE_ENTRIES,
                host::INSTANCE_CLASS_COUNT
            ),
            Environment::HostInstances => format!(
                "host+members+instances (standard library + 765-name globals + {} measured \
                 members + {} local + {} interprocedural instance members of {} classes, `new` \
                 returns an object)",
                host::MEMBER_ENTRIES,
                host::INSTANCE_ENTRIES,
                host::INTERPROC_ENTRIES,
                host::INSTANCE_CLASS_COUNT
            ),
            Environment::HostTables => format!(
                "host+members+instances+tables (standard library + 765-name globals + {} measured \
                 members + {} local + {} interprocedural + {} constant-keyed table instance \
                 members of {} classes, `new` returns an object)",
                host::MEMBER_ENTRIES,
                host::INSTANCE_ENTRIES,
                host::INTERPROC_ENTRIES,
                host::TABLE_ENTRIES,
                host::INSTANCE_CLASS_COUNT
            ),
            Environment::HostAndRegister => {
                "host+register (standard library + tolua register + host globals)".to_string()
            }
        }
    }

    /// Build a fresh state for one chunk, and return the counting host if one was installed.
    fn build(self, budget: u64) -> (State, Option<Rc<CountingHost>>) {
        let mut st = State::new();
        sf_lua::install(&mut st);
        let counting = match self {
            Environment::Bare => None,
            Environment::Host
            | Environment::HostMembers
            | Environment::HostLocalInstances
            | Environment::HostInstances
            | Environment::HostTables
            | Environment::HostAndRegister => {
                if self == Environment::HostAndRegister {
                    // 757 declarations: implemented ones stay, the rest are loud stubs. It
                    // must be installed before the host surface, which never overwrites.
                    let server = ScriptServer::new();
                    server.install(&mut st).expect("register install");
                }
                let counting = Rc::new(CountingHost::new());
                let host_trait: Rc<dyn HostApi> = counting.clone();
                match self {
                    Environment::Host => {
                        host::install_globals(&mut st, host_trait).expect("host install");
                    }
                    Environment::HostMembers => {
                        host::install_members(&mut st, host_trait).expect("host install");
                    }
                    Environment::HostLocalInstances => {
                        host::install_local_instances(&mut st, host_trait).expect("host install");
                    }
                    Environment::HostInstances => {
                        host::install_interproc_instances(&mut st, host_trait)
                            .expect("host install");
                    }
                    Environment::HostTables => {
                        host::install(&mut st, host_trait).expect("host install");
                    }
                    _ => {
                        // `host+register` stays what wave T measured: the register plus the
                        // global surface alone, so its column is comparable across waves.
                        host::install_globals(&mut st, host_trait).expect("host install");
                    }
                }
                Some(counting)
            }
        };
        st.set_step_budget(Some(budget));
        (st, counting)
    }
}

fn main() {
    let install = common::install_root();
    if !install.is_dir() {
        println!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        return;
    }
    let corpus = common::collect_chunks(&install);
    let stdlib = common::stdlib_names();
    let b = budget();

    println!(
        "population: {} distinct compiled chunks across the install's PAK archives \
         ({} source-shaped entry, {} unreadable); standard library: {} globals; \
         budget: {b} instructions/chunk",
        corpus.chunks.len(),
        corpus.source_entries,
        corpus.unreadable,
        stdlib.len()
    );
    println!(
        "host surface: {} unresolved globals ({} functions, {} tables, {} values); {} spellings \
         also in the tolua register ({} free functions, {} class tables); source {}",
        host::HOST_NAMES,
        host::HOST_FUNCTIONS,
        host::HOST_TABLES,
        host::HOST_SCALARS,
        host::HOST_REGISTER_NAMES + host::HOST_REGISTER_CLASSES,
        host::HOST_REGISTER_NAMES,
        host::HOST_REGISTER_CLASSES,
        describe_root(&install)
    );
    println!(
        "member surface: {} members of the {} table-shaped globals at {} owner paths ({} methods, \
         {} functions, {} tables, {} values; {} registered)",
        host::MEMBER_ENTRIES,
        host::HOST_TABLES,
        host::MEMBER_OWNER_PATHS,
        host::MEMBER_METHODS,
        host::MEMBER_FUNCTIONS,
        host::MEMBER_TABLES,
        host::MEMBER_SCALARS,
        host::MEMBER_REGISTERED
    );
    println!(
        "instance surface: {} members of the {} class tables at {} classes that have one ({} \
         methods, {} functions, {} tables, {} values; {} registered); {} constructor calls, {} \
         bound to a local, {} indexed directly; the rest escape and are not followed",
        host::INSTANCE_ENTRIES,
        host::INSTANCE_CLASS_COUNT,
        host::INSTANCE_CLASSES_WITH_MEMBERS,
        host::INSTANCE_METHODS,
        host::INSTANCE_FUNCTIONS,
        host::INSTANCE_TABLES,
        host::INSTANCE_SCALARS,
        host::INSTANCE_REGISTERED,
        host::INSTANCE_CONSTRUCTORS,
        host::INSTANCE_LOCAL_BINDINGS,
        host::INSTANCE_DIRECT_CHAINS
    );
    println!(
        "interprocedural instance surface: {} members over {} classes ({} via return, {} via \
         parameter, {} via global; {} corroborated of {}); no entry repeats the local layer \
         ({} overlaps)",
        host::INTERPROC_ENTRIES,
        host::INTERPROC_CLASSES_WITH_MEMBERS,
        host::INTERPROC_VIA_RETURN,
        host::INTERPROC_VIA_PARAMETER,
        host::INTERPROC_VIA_GLOBAL,
        host::INTERPROC_CORROBORATED,
        host::INTERPROC_ENTRIES,
        host::INTERPROC_LOCAL_OVERLAP
    );
    println!(
        "constant-keyed table instance surface: {} members over {} classes ({} via a run-local \
         table, {} via a named table; {} corroborated of {}); no entry repeats a local or \
         interprocedural layer ({} / {} overlaps); literal-key instance stores {} (field {}, list \
         {}, map {}), runtime-key stores {}; literal-key reads {} (empty {}, unstable {}, \
         ambiguous {})",
        host::TABLE_ENTRIES,
        host::TABLE_CLASSES_WITH_MEMBERS,
        host::TABLE_VIA_RUN,
        host::TABLE_VIA_NAMED,
        host::TABLE_CORROBORATED,
        host::TABLE_ENTRIES,
        host::TABLE_LOCAL_OVERLAP,
        host::TABLE_INTERPROC_OVERLAP,
        host::TABLE_LITERAL_STORES,
        host::TABLE_FIELD_STORES,
        host::TABLE_LIST_STORES,
        host::TABLE_MAP_STORES,
        host::TABLE_DYNAMIC_STORES,
        host::TABLE_LITERAL_READS,
        host::TABLE_EMPTY_READS,
        host::TABLE_UNSTABLE_READS,
        host::TABLE_AMBIGUOUS_READS
    );

    // The "before" pass, isolated. `host+members` is wave U's layer (kept for attribution);
    // `host+members+instances` is this wave, and the difference between the two is the object
    // protocol and nothing else.
    let bare = run_pass(&corpus.chunks, Environment::Bare, b);
    let mut host_counts = Counts::default();
    let host_only = run_pass_counting(&corpus.chunks, Environment::Host, b, &mut host_counts);
    let mut member_counts = Counts::default();
    let host_members = run_pass_counting(
        &corpus.chunks,
        Environment::HostMembers,
        b,
        &mut member_counts,
    );
    let mut instance_counts = Counts::default();
    let host_instances = run_pass_counting(
        &corpus.chunks,
        Environment::HostInstances,
        b,
        &mut instance_counts,
    );
    let mut table_counts = Counts::default();
    let host_tables = run_pass_counting(
        &corpus.chunks,
        Environment::HostTables,
        b,
        &mut table_counts,
    );
    let mut local_counts = Counts::default();
    let host_local = run_pass_counting(
        &corpus.chunks,
        Environment::HostLocalInstances,
        b,
        &mut local_counts,
    );
    let combined = run_pass(&corpus.chunks, Environment::HostAndRegister, b);

    report(&Environment::Bare.label(), &bare, corpus.chunks.len());
    report(&Environment::Host.label(), &host_only, corpus.chunks.len());
    report(
        &Environment::HostMembers.label(),
        &host_members,
        corpus.chunks.len(),
    );
    report(
        &Environment::HostLocalInstances.label(),
        &host_local,
        corpus.chunks.len(),
    );
    report(
        &Environment::HostInstances.label(),
        &host_instances,
        corpus.chunks.len(),
    );
    report(
        &Environment::HostTables.label(),
        &host_tables,
        corpus.chunks.len(),
    );
    report(
        &Environment::HostAndRegister.label(),
        &combined,
        corpus.chunks.len(),
    );

    transitions("bare -> host", &bare, &host_only, &corpus.chunks);
    transitions(
        "host -> host+members (the member layer alone)",
        &host_only,
        &host_members,
        &corpus.chunks,
    );
    transitions(
        "host+members -> host+members+instances-local (the local instance layer alone)",
        &host_members,
        &host_local,
        &corpus.chunks,
    );
    transitions(
        "host+members+instances-local -> host+members+instances (the interprocedural layer alone)",
        &host_local,
        &host_instances,
        &corpus.chunks,
    );
    transitions(
        "host+members+instances -> host+members+instances+tables (the table layer alone)",
        &host_instances,
        &host_tables,
        &corpus.chunks,
    );
    transitions("bare -> host+register", &bare, &combined, &corpus.chunks);

    composition(&corpus, &bare, &host_instances);

    println!("\n  first 12 chunks still blocked against the host+member+instance surface:");
    let mut listed = 0usize;
    for (index, outcome) in host_tables.iter().enumerate() {
        if outcome.category == Category::Executed || listed >= 12 {
            continue;
        }
        if let Some((key, _)) = corpus.chunks.get(index) {
            println!("    {key}: {}", outcome.reason);
            listed = listed.saturating_add(1);
        }
    }

    let total: u64 = host_counts.globals.values().copied().sum();
    println!(
        "\nhost calls that reached the stub (host pass, globals): {total} over {} distinct names",
        host_counts.globals.len()
    );
    let mut ranked: Vec<(&str, u64)> = host_counts.globals.iter().map(|(n, c)| (*n, *c)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    println!("  top 30 reached host names (calls):");
    for (name, calls) in ranked.iter().take(30) {
        println!("    {calls:>6}  {name}");
    }

    let member_total: u64 = instance_counts.members.values().copied().sum();
    println!(
        "\nmember calls that reached the stub (host+members+instances pass): {member_total} over \
         {} distinct members",
        instance_counts.members.len()
    );
    let mut ranked: Vec<(&(String, String), u64)> = instance_counts
        .members
        .iter()
        .map(|(key, calls)| (key, *calls))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    println!("  top 30 reached members (calls):");
    for ((owner, member), calls) in ranked.iter().take(30) {
        println!("    {calls:>6}  {owner}.{member}");
    }

    // The instance layer's own observation: how many objects were constructed, and which
    // measured instance members the chunks then call.
    let instances: u64 = instance_counts.instances.values().copied().sum();
    println!(
        "\ninstances constructed through the stub (host+members+instances pass): {instances} over \
         {} classes",
        instance_counts.instances.len()
    );
    let mut ranked: Vec<(&String, u64)> = instance_counts
        .instances
        .iter()
        .map(|(class, n)| (class, *n))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (class, n) in ranked.iter().take(15) {
        println!("    {n:>6}  {class}");
    }
    let instance_total: u64 = instance_counts.instance_members.values().copied().sum();
    let table_instance_total: u64 = table_counts.instance_members.values().copied().sum();
    println!(
        "instance-member calls that reached the stub: before (instances) {instance_total} over {} \
         distinct members; after (instances+tables) {table_instance_total} over {} distinct members",
        instance_counts.instance_members.len(),
        table_counts.instance_members.len()
    );
    let mut ranked: Vec<(&(String, String), u64)> = table_counts
        .instance_members
        .iter()
        .map(|(key, calls)| (key, *calls))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for ((class, member), calls) in ranked.iter().take(30) {
        println!("    {calls:>6}  {class}.{member}");
    }

    // The shared pass is the one the WP-06 census also ran: one state across all chunks in
    // sorted path order, so an earlier script's globals are visible to a later one. Its second
    // lap is the informative one here: by then every chunk that could define a global has run,
    // so a chunk still blocked is blocked by something the corpus itself cannot provide.
    //
    // `host` is wave T's environment (globals only); `host+members` adds the member layer;
    // `host+members+instances` adds the object protocol. Lap 2's differences attribute the
    // member layer and the instance layer separately.
    if std::env::var("SF_CENSUS_SHARED")
        .map(|v| v != "0")
        .unwrap_or(true)
    {
        let environments = [
            Environment::Host,
            Environment::HostMembers,
            Environment::HostLocalInstances,
            Environment::HostInstances,
            Environment::HostTables,
        ];
        let mut lap2: Vec<(Environment, Vec<Outcome>)> = Vec::new();
        for environment in environments {
            let mut shared = State::new();
            sf_lua::install(&mut shared);
            let counting = {
                let counting = Rc::new(CountingHost::new());
                let host_trait: Rc<dyn HostApi> = counting.clone();
                match environment {
                    Environment::Host => {
                        host::install_globals(&mut shared, host_trait).expect("host install");
                    }
                    Environment::HostMembers => {
                        host::install_members(&mut shared, host_trait).expect("host install");
                    }
                    Environment::HostLocalInstances => {
                        host::install_local_instances(&mut shared, host_trait)
                            .expect("host install");
                    }
                    Environment::HostInstances => {
                        host::install_interproc_instances(&mut shared, host_trait)
                            .expect("host install");
                    }
                    _ => {
                        host::install(&mut shared, host_trait).expect("host install");
                    }
                }
                counting
            };
            let mut first: Vec<Outcome> = Vec::with_capacity(corpus.chunks.len());
            for (key, bytes) in &corpus.chunks {
                first.push(shared_call(&mut shared, key, bytes, b));
            }
            let reached = counting.calls.borrow().values().copied().sum::<u64>();
            report(
                &format!(
                    "shared, {} - lap 1 (sorted path order)",
                    environment.label()
                ),
                &first,
                corpus.chunks.len(),
            );
            println!("  host calls reached in lap 1: {reached}");

            let mut second: Vec<Outcome> = Vec::with_capacity(corpus.chunks.len());
            for (key, bytes) in &corpus.chunks {
                second.push(shared_call(&mut shared, key, bytes, b));
            }
            report(
                &format!(
                    "shared, {} - lap 2 (all definitions now exist)",
                    environment.label()
                ),
                &second,
                corpus.chunks.len(),
            );
            let member_total = counting.members.borrow().values().copied().sum::<u64>();
            println!(
                "  member calls reached over both laps: {member_total} over {} distinct members",
                counting.members.borrow().len()
            );
            let instance_total = counting
                .instance_members
                .borrow()
                .values()
                .copied()
                .sum::<u64>();
            let instances = counting.instances.borrow().values().copied().sum::<u64>();
            println!(
                "  instances constructed over both laps: {instances} over {} classes; \
                 instance-member calls: {instance_total} over {} distinct members",
                counting.instances.borrow().len(),
                counting.instance_members.borrow().len()
            );
            if environment == Environment::HostInstances || environment == Environment::HostTables {
                let reached = counting.instance_members.borrow();
                let mut ranked: Vec<(&(String, String), u64)> =
                    reached.iter().map(|(key, calls)| (key, *calls)).collect();
                ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
                println!("  instance members reached ({}):", environment.label());
                for ((class, member), calls) in ranked.iter().take(20) {
                    println!("    {calls:>6}  {class}.{member}");
                }
            }
            transitions(
                &format!("shared {} lap 1 -> lap 2", environment.label()),
                &first,
                &second,
                &corpus.chunks,
            );
            lap2.push((environment, second));
        }

        // The net effect on lap 2, named rather than counted: a chunk that executes with a layer
        // and not without it, and the reverse.
        let compare = |label: &str, without: &[Outcome], with: &[Outcome]| {
            let mut gained: Vec<&str> = Vec::new();
            let mut lost: Vec<(&str, &'static str)> = Vec::new();
            for (index, (a, b)) in without.iter().zip(with.iter()).enumerate() {
                let Some((key, _)) = corpus.chunks.get(index) else {
                    continue;
                };
                if a.category != Category::Executed && b.category == Category::Executed {
                    gained.push(key.as_str());
                } else if a.category == Category::Executed && b.category != Category::Executed {
                    lost.push((key.as_str(), b.category.label()));
                }
            }
            println!("\n== lap 2, {label} ==");
            println!("  executed with the layer, not without: {}", gained.len());
            for key in gained.iter().take(30) {
                println!("    {key}");
            }
            println!("  executed without the layer, not with: {}", lost.len());
            for (key, to) in lost.iter().take(30) {
                println!("    {key} -> {to}");
            }
        };
        let find = |environment: Environment| {
            lap2.iter()
                .find(|(e, _)| *e == environment)
                .map(|(_, outcomes)| outcomes.as_slice())
        };
        if let (Some(host), Some(members), Some(local), Some(instances), Some(tables)) = (
            find(Environment::Host),
            find(Environment::HostMembers),
            find(Environment::HostLocalInstances),
            find(Environment::HostInstances),
            find(Environment::HostTables),
        ) {
            compare(
                "host+members against host (the member layer's net effect)",
                host,
                members,
            );
            compare(
                "instances-local against host+members (the local instance layer's net effect)",
                members,
                local,
            );
            compare(
                "instances(+interprocedural) against instances-local (the interprocedural layer's \
                 net effect)",
                local,
                instances,
            );
            compare(
                "instances+tables against instances (the constant-keyed table layer's net effect)",
                instances,
                tables,
            );
            compare(
                "host+members+instances against host (all layers' net effect)",
                host,
                instances,
            );
            transitions(
                "shared lap 2, instances-local -> instances (every category)",
                local,
                instances,
                &corpus.chunks,
            );
            transitions(
                "shared lap 2, instances -> instances+tables (the table layer alone)",
                instances,
                tables,
                &corpus.chunks,
            );
            for (index, (a, b)) in local.iter().zip(instances.iter()).enumerate() {
                if a.category == b.category {
                    continue;
                }
                if let Some((key, _)) = corpus.chunks.get(index) {
                    println!(
                        "    {key}: {} ({}) -> {} ({})",
                        a.category.label(),
                        a.reason,
                        b.category.label(),
                        b.reason
                    );
                }
            }
        }
    }
}

/// Run one chunk in a shared state, resetting the budget first.
fn shared_call(shared: &mut State, key: &str, bytes: &[u8], budget: u64) -> Outcome {
    shared.set_step_budget(Some(budget));
    let _ = shared.take_output();
    match sf_lua::undump(&format!("pak `{key}'"), bytes) {
        Ok(proto) => {
            let closure = sf_lua::bytecode::chunk_value(proto);
            outcome_of(sf_lua::call_value(shared, &closure, Vec::new()))
        }
        Err(e) => Outcome {
            category: Category::LoadRefused,
            reason: sf_script::census::first_line(&e.message),
        },
    }
}

fn describe_root(root: &std::path::Path) -> String {
    root.display().to_string()
}

fn outcome_of(result: sf_lua::R<Vec<Value>>) -> Outcome {
    let (category, reason) = sf_script::census::outcome_of(result);
    Outcome { category, reason }
}

/// Everything the counting host observed on one pass, merged across chunks.
#[derive(Default)]
struct Counts {
    globals: BTreeMap<&'static str, u64>,
    members: BTreeMap<(String, String), u64>,
    instance_members: BTreeMap<(String, String), u64>,
    instances: BTreeMap<String, u64>,
}

fn run_pass(chunks: &[(String, Vec<u8>)], environment: Environment, budget: u64) -> Vec<Outcome> {
    run_pass_counting(chunks, environment, budget, &mut Counts::default())
}

fn run_pass_counting(
    chunks: &[(String, Vec<u8>)],
    environment: Environment,
    budget: u64,
    counts: &mut Counts,
) -> Vec<Outcome> {
    let mut outcomes: Vec<Outcome> = Vec::with_capacity(chunks.len());
    for (key, bytes) in chunks {
        let (mut st, host) = environment.build(budget);
        let outcome = match sf_lua::undump(&format!("pak `{key}'"), bytes) {
            Ok(proto) => {
                let closure = sf_lua::bytecode::chunk_value(proto);
                outcome_of(sf_lua::call_value(&mut st, &closure, Vec::new()))
            }
            Err(e) => Outcome {
                category: Category::LoadRefused,
                reason: sf_script::census::first_line(&e.message),
            },
        };
        if let Some(host) = host {
            {
                let calls = host.calls.borrow();
                for (name, n) in calls.iter() {
                    let slot = counts.globals.entry(name).or_insert(0);
                    *slot = slot.saturating_add(*n);
                }
            }
            {
                let reached = host.members.borrow();
                for (name, n) in reached.iter() {
                    let slot = counts.members.entry(name.clone()).or_insert(0);
                    *slot = slot.saturating_add(*n);
                }
            }
            {
                let reached = host.instance_members.borrow();
                for (name, n) in reached.iter() {
                    let slot = counts.instance_members.entry(name.clone()).or_insert(0);
                    *slot = slot.saturating_add(*n);
                }
            }
            {
                let reached = host.instances.borrow();
                for (name, n) in reached.iter() {
                    let slot = counts.instances.entry(name.clone()).or_insert(0);
                    *slot = slot.saturating_add(*n);
                }
            }
        }
        outcomes.push(outcome);
    }
    outcomes
}

/// What the chunks blocked *with the host installed* reference, as a population statement.
///
/// This is a **static** composition, not a first-blocker: it says how many of the blocked
/// chunks read at least one name of each kind, not which name they stopped at. It exists to
/// show that the isolated pass's barrier is not only the host surface: a name another chunk
/// writes is present in the same chunk set, so the scan cannot call it unresolved - and a fresh
/// state per chunk cannot provide it either, which is exactly the WP-06 caveat.
fn composition(corpus: &common::Corpus, bare: &[Outcome], blocked: &[Outcome]) {
    let mut written: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut per_chunk: Vec<std::collections::BTreeSet<String>> =
        Vec::with_capacity(corpus.chunks.len());
    for (key, bytes) in &corpus.chunks {
        let mut reads = BTreeMap::new();
        let mut writes = std::collections::BTreeSet::new();
        if let Ok(proto) = sf_lua::undump(&format!("pak `{key}'"), bytes) {
            common::scan_globals(&proto, &mut reads, &mut writes);
            written.extend(writes);
        }
        per_chunk.push(reads.into_keys().collect());
    }
    let mut host_refs = 0usize;
    let mut script_refs = 0usize;
    let mut both = 0usize;
    let mut neither = 0usize;
    let mut stayed = 0usize;
    for (index, outcome) in blocked.iter().enumerate() {
        if outcome.category == Category::Executed {
            continue;
        }
        stayed = stayed.saturating_add(1);
        let Some(reads) = per_chunk.get(index) else {
            continue;
        };
        let host = reads.iter().any(|name| host::is_host_name(name));
        let script = reads.iter().any(|name| written.contains(name));
        if host {
            host_refs = host_refs.saturating_add(1);
        }
        if script {
            script_refs = script_refs.saturating_add(1);
        }
        if host && script {
            both = both.saturating_add(1);
        } else if !host && !script {
            neither = neither.saturating_add(1);
        }
    }
    println!("\n== static composition of the {stayed} chunks blocked with the host installed ==");
    println!(
        "  read at least one host-surface name:        {host_refs}\n  \
         read at least one name another chunk writes: {script_refs}\n  \
         both:                                       {both}\n  \
         neither:                                    {neither}\n  \
         (chunks that executed before and after:     {})",
        bare.iter()
            .zip(blocked.iter())
            .filter(|(a, b)| a.category == Category::Executed && b.category == Category::Executed)
            .count()
    );
}

fn report(pass: &str, outcomes: &[Outcome], total: usize) {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    for outcome in outcomes {
        let slot = counts.entry(outcome.category.label()).or_insert(0);
        *slot = slot.saturating_add(1);
        if outcome.category != Category::Executed && !outcome.reason.is_empty() {
            let slot = reasons.entry(outcome.reason.clone()).or_insert(0);
            *slot = slot.saturating_add(1);
        }
    }
    println!("\n== {pass}: {total} chunks ==");
    let order = [
        Category::Executed,
        Category::NeedsHost,
        Category::NeedsRegister,
        Category::HostShapeMismatch,
        Category::RefusedArity,
        Category::RuntimeError,
        Category::Budget,
        Category::Depth,
        Category::LoadRefused,
    ];
    for category in order {
        let n = counts.get(category.label()).copied().unwrap_or(0);
        let pct = if total == 0 {
            0.0
        } else {
            100.0 * n as f64 / total as f64
        };
        println!("  {:<22} {n:>6}  ({pct:.1}%)", category.label());
    }
    if !reasons.is_empty() {
        println!("  top reasons:");
        let mut ranked: Vec<(&String, &usize)> = reasons.iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (reason, n) in ranked.iter().take(15) {
            println!("    {n:>6}  {reason}");
        }
    }
}

/// What changed between two passes, chunk by chunk.
///
/// A chunk that **executed before and fails after** is the interesting direction: installing a
/// global can change an `if X == nil` branch, so the pass names every such regression (there are
/// few) rather than burying it in a total.
fn transitions(label: &str, before: &[Outcome], after: &[Outcome], chunks: &[(String, Vec<u8>)]) {
    let mut moved: BTreeMap<(&'static str, &'static str), usize> = BTreeMap::new();
    let mut names: Vec<(&str, &'static str, &'static str)> = Vec::new();
    let mut reasons_moved: Vec<(&str, &str, &str)> = Vec::new();
    for (index, (a, b)) in before.iter().zip(after.iter()).enumerate() {
        if a.category == b.category {
            if a.reason != b.reason && !a.reason.is_empty() && !b.reason.is_empty() {
                if let Some((key, _)) = chunks.get(index) {
                    reasons_moved.push((key.as_str(), a.reason.as_str(), b.reason.as_str()));
                }
            }
            continue;
        }
        let slot = moved
            .entry((a.category.label(), b.category.label()))
            .or_insert(0);
        *slot = slot.saturating_add(1);
        if let Some((key, _)) = chunks.get(index) {
            names.push((key.as_str(), a.category.label(), b.category.label()));
        }
    }
    println!("\n== transitions, {label} ==");
    if moved.is_empty() {
        println!("  no chunk changed category");
    } else {
        let mut ranked: Vec<((&'static str, &'static str), usize)> =
            moved.iter().map(|(pair, n)| (*pair, *n)).collect();
        ranked.sort_by_key(|x| std::cmp::Reverse(x.1));
        for ((from, to), n) in ranked {
            println!("  {n:>6}  {from} -> {to}");
        }
        // Bounded: at most 10 names per direction, so a thousand-chunk swing stays readable and a
        // regression is never buried in a total.
        let mut listed: BTreeMap<(&'static str, &'static str), usize> = BTreeMap::new();
        for (key, from, to) in &names {
            let seen = listed.entry((from, to)).or_insert(0);
            if *seen >= 10 {
                continue;
            }
            *seen = seen.saturating_add(1);
            println!("    {key}: {from} -> {to}");
        }
    }
    if !reasons_moved.is_empty() {
        println!(
            "  {} chunk(s) stayed in the same category but stopped at a different reason:",
            reasons_moved.len()
        );
        for (key, from, to) in reasons_moved.iter().take(10) {
            println!("    {key}: {from} -> {to}");
        }
    }
}
