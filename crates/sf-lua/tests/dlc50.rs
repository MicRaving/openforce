// SPDX-License-Identifier: GPL-3.0-or-later
//! Faith in Destiny's three DLC campaigns, run from their precompiled chunks.
//!
//! Each campaign ships **only** as Lua 5.0 bytecode: P601 Secret Diary (47 files), P602
//! Drakkar Hunt (61) and P603 The Last Stand (109). The engine loads a map's platform script
//! `script\_<Map>.lua` through GDS's `DoScript`, which loads the script list
//! `script\_<Map>_ScriptList.lua` and then every script it names; the GDS state machines are
//! built at the end of each `DoScript`. This test does exactly that against the recording
//! stub host, with GDS's own `tConfig.bNoCode` switch on (the engine's "no engine objects"
//! scriptcheck mode, measured in `GdsApiWrappers.lua`), and reports states and transitions
//! per map.
//!
//! Skip when the Demons of the Past install (the GDS library) or Faith in Destiny's DLC
//! folder is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod sf2;

use std::collections::BTreeMap;

use sf_lua::{State, Value};

/// One campaign: the platform script's name (`_<Map>`), its tag's platform id, and the
/// install-relative path of its script folder.
struct Campaign {
    name: &'static str,
    dir: &'static str,
    platform_id: f64,
}

const CAMPAIGNS: [Campaign; 3] = [
    Campaign {
        name: "_P601_SecretDiary",
        dir: "dlc/map/campaign/p601_secretdiary/script/",
        platform_id: 601.0,
    },
    Campaign {
        name: "_P602_Drakkar_Hunt",
        dir: "dlc/map/campaign/p602_drakkar_hunt/script/",
        platform_id: 602.0,
    },
    Campaign {
        name: "_P603_The_Last_Stand",
        dir: "dlc/map/campaign/p603_the_last_stand/script/",
        platform_id: 603.0,
    },
];

fn number_field(st: &State, table: &str, field: &str) -> Option<f64> {
    match st.get_global(table) {
        Value::Table(t) => t.borrow().raw_get(&Value::str(field)).as_number(),
        _ => None,
    }
}

fn failures(st: &State) -> Vec<String> {
    match st.get_global("LaneTotals") {
        Value::Table(t) => match t.borrow().raw_get(&Value::str("failures")) {
            Value::Table(f) => f
                .borrow()
                .array_slice()
                .into_iter()
                .filter_map(|v| {
                    v.to_bytes()
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                })
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[test]
fn each_dlc_campaign_builds_its_state_machines() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let Some(dotp) = installs.dotp.clone() else {
        println!("skip: the Demons of the Past install (the GDS library) is absent");
        return;
    };
    let gds_dir = dotp.join("base").join("script").join("GDS");
    if !gds_dir.is_dir() {
        println!("skip: the GDS library is absent");
        return;
    }
    let Some(fid) = installs.fid.clone() else {
        println!("skip: the Faith in Destiny DLC install is absent");
        return;
    };
    let dlc = fid.join("dlc").join("map").join("campaign");
    if !dlc.is_dir() {
        println!("skip: the Faith in Destiny DLC folder is absent");
        return;
    }

    // 1. One scan for the whole run: every global GDS and the DLC chunks call or index.
    let mut scan = sf2::Scan::default();
    let mut gds_sources = 0usize;
    let mut stack = vec![gds_dir.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lua"))
                .unwrap_or(false)
            {
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                if bytes.starts_with(b"\x1bLua") {
                    continue;
                }
                if let Ok(chunk) = sf_lua::parse50(&path.to_string_lossy(), &bytes) {
                    let s = sf2::source_globals(&chunk);
                    scan.called.extend(s.called);
                    scan.indexed.extend(s.indexed);
                    scan.assigned.extend(s.assigned);
                    gds_sources += 1;
                }
            }
        }
    }
    let mut dlc_chunks = 0usize;
    for campaign in &CAMPAIGNS {
        // `campaign.dir` is install-relative (`dlc/map/campaign/<map>/script/`).
        let dir = fid.join(campaign.dir.replace('/', std::path::MAIN_SEPARATOR_STR));
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lua"))
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(proto) = sf_lua::undump50(&path.to_string_lossy(), &bytes) else {
                continue;
            };
            let s = sf2::chunk_globals(&proto);
            scan.called.extend(s.called);
            scan.indexed.extend(s.indexed);
            scan.assigned.extend(s.assigned);
            dlc_chunks += 1;
        }
    }
    println!("GDS sources scanned: {gds_sources}; DLC chunks scanned: {dlc_chunks}");

    // 2. The host: recording engine stand-ins, a file reader over the install layers, and the
    //    one global the engine sets before it loads GdsBase.lua.
    let host = sf2::RecordingHost::new(&installs);
    let gds_entry = "base/script/gds/GdsBase.lua";
    if sf2::read_layered(&mut host.mounts.borrow_mut(), gds_entry).is_none() {
        panic!("GdsBase.lua is not readable through the mount");
    }

    // 3. GDS's scriptcheck switch (`tConfig.bNoCode`) plus a wrapper that accumulates what
    //    each DoScript build, so a failure in one script is reported instead of aborting.
    let setup = br#"
tConfig = tConfig or {}
tConfig.bNoCode = true
LaneTotals = { states = 0, transitions = 0, scripts = 0, failures = {}, perMap = {} }
local _laneOrigDoScript = DoScript
function DoScript(p)
  local ok, err = pcall(_laneOrigDoScript, p)
  local tag = tostring(p and p.sScriptTag or "?")
  if not ok then
    table.insert(LaneTotals.failures, tag .. ": " .. tostring(err))
    return
  end
  LaneTotals.scripts = LaneTotals.scripts + 1
  if tStateMachine and tStateMachine.tStates then
    local n = table.getn(tStateMachine.tStates)
    LaneTotals.states = LaneTotals.states + n
    table.foreachi(tStateMachine.tStates, function(_, s)
      LaneTotals.transitions = LaneTotals.transitions + table.getn(s.tEvents or {})
    end)
  end
end
"#;

    // 4. One fresh state per campaign, as the engine loads GdsBase once per map load:
    //    initialize GDS, install the recording wrapper, and let the engine's `DoScript`
    //    load the platform script (which loads its script list).
    let mounts = std::rc::Rc::clone(&host.mounts);
    let mut report: BTreeMap<&str, (f64, f64, f64)> = BTreeMap::new();
    let mut failed_scripts: Vec<String> = Vec::new();
    for campaign in &CAMPAIGNS {
        let cst = sf2::RecordingHost::with_mounts(std::rc::Rc::clone(&mounts));
        let mut state = cst.state(&scan);
        state.set_global("ksToolLuaPath", Value::str("base\\script\\"));
        let Some(src) = sf2::read_layered(&mut cst.mounts.borrow_mut(), gds_entry) else {
            panic!("GdsBase.lua is not readable through the mount");
        };
        sf_lua::run50(&mut state, "file `base/script/gds/GdsBase.lua'", &src)
            .unwrap_or_else(|e| panic!("{}: GdsBase.lua did not initialize: {e}", campaign.name));
        sf_lua::run50(&mut state, "setup", setup).expect("the recording wrapper did not install");
        let call = format!(
            "DoScript{{ sScriptTag = '{name}', sScriptFile = '{file}{name}.lua', \
             sPlatform = '{name}', iPlatformId = {id}, bPlatformScript = true, \
             bHasDialog = false }}",
            name = campaign.name,
            file = campaign.dir,
            id = campaign.platform_id,
        );
        sf_lua::run50(&mut state, "engine DoScript", call.as_bytes())
            .unwrap_or_else(|e| panic!("{}: DoScript failed to run: {e}", campaign.name));
        let states = number_field(&state, "LaneTotals", "states").unwrap_or(0.0);
        let transitions = number_field(&state, "LaneTotals", "transitions").unwrap_or(0.0);
        let scripts = number_field(&state, "LaneTotals", "scripts").unwrap_or(0.0);
        let failed = failures(&state);
        for failure in failed.iter().take(10) {
            println!("  -- {}: {failure}", campaign.name);
        }
        println!(
            "  {}: {scripts:.0} scripts, {states:.0} states, {transitions:.0} transitions, \
             {} failure(s)",
            campaign.name,
            failed.len()
        );
        failed_scripts.extend(failed);
        report.insert(campaign.name, (scripts, states, transitions));
    }

    let totals = report.values().fold((0.0, 0.0, 0.0), |acc, (s, st, tr)| {
        (acc.0 + s, acc.1 + st, acc.2 + tr)
    });
    println!(
        "DLC total: {:.0} scripts, {:.0} states, {:.0} transitions, {} failure(s)",
        totals.0,
        totals.1,
        totals.2,
        failed_scripts.len()
    );
    assert!(
        failed_scripts.is_empty(),
        "{} DLC scripts failed",
        failed_scripts.len()
    );
    for (name, (scripts, states, transitions)) in &report {
        assert!(*scripts > 0.0, "{name}: no script ran");
        assert!(*states > 0.0, "{name}: no state was built");
        assert!(*transitions > 0.0, "{name}: no transition was built");
    }
    assert_eq!(report.len(), 3);
}
