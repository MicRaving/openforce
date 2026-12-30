// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce asset packs as Steam Workshop items (MOD-WS-6, ours): which items carry which
//! pack, and how far Steam is with each of them.
//!
//! An item is the bare `.ofpak` the download holds, nothing round it. A pack over the size of one
//! item is several items, each one part (`crate::packs`, "Parts"). The setup never talks to Steam
//! itself: it opens the item's page, the player subscribes, and Steam's own record on this
//! machine (`steamapps/workshop/appworkshop_<app>.acf`) says when the files are complete.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::sources::Asset;

/// The items of each pack, part by part. **Placeholders**: nothing is published, and an id that
/// starts with `0` is no Workshop id, so no row offers it ([`items`]). Set the real ids here when
/// the owner has published the items; the rows and the "Get the pack" menu follow by themselves.
const ITEMS: [(Asset, &[&str]); 3] = [
    (
        Asset::Textures,
        &["0000000001", "0000000002", "0000000003", "0000000004"],
    ),
    (Asset::Models, &["0000000005"]),
    (Asset::Faces, &["0000000006"]),
];

/// Try items before they are published: `faces=123;textures=456,789`.
const TRY_ITEMS: &str = "OPENFORCE_WORKSHOP_PACKS";

/// What a player without the game on Steam should know, under a row on the Workshop.
pub const NEEDS_STEAM_GAME: &str =
    "The Workshop needs SpellForce Platinum in your Steam library. With a disc or GOG copy, take \
     the pack from ModDB or Nexus Mods (Get the pack): it is the same file.";

/// A decimal Workshop id (a placeholder is none).
fn is_item_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('0') && id.chars().all(|c| c.is_ascii_digit())
}

/// The items `built_in` and the text of [`TRY_ITEMS`] name. A pack one of whose parts is no
/// Workshop id is not published.
fn items_of(built_in: &[(Asset, &[&str])], tried: &str) -> BTreeMap<Asset, Vec<String>> {
    let mut out: BTreeMap<Asset, Vec<String>> = built_in
        .iter()
        .map(|(asset, ids)| (*asset, ids.iter().map(|id| (*id).to_string()).collect()))
        .collect();
    for pair in tried.split(';') {
        let Some((key, ids)) = pair.split_once('=') else {
            continue;
        };
        let asset = [Asset::Textures, Asset::Models, Asset::Faces]
            .into_iter()
            .find(|a| a.key() == key.trim());
        if let Some(asset) = asset {
            let ids = ids.split(',').map(|id| id.trim().to_string()).collect();
            out.insert(asset, ids);
        }
    }
    out.retain(|_, ids| !ids.is_empty() && ids.iter().all(|id| is_item_id(id)));
    out
}

/// The published items of a row's pack, part by part (empty: none).
pub fn items(asset: Asset) -> &'static [String] {
    static ALL: OnceLock<BTreeMap<Asset, Vec<String>>> = OnceLock::new();
    ALL.get_or_init(|| items_of(&ITEMS, &std::env::var(TRY_ITEMS).unwrap_or_default()))
        .get(&asset)
        .map_or(&[], Vec::as_slice)
}

/// How far Steam is with one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// No Steam library on this machine.
    NoSteam,
    /// Steam does not know the item here: the player has not subscribed.
    NotSubscribed,
    /// Subscribed, and the files are not all there. `seen`: the bytes in the item's folder and in
    /// Steam's download folder, to tell a download that moves from one that does not.
    Loading { seen: u64 },
    /// Loading, and nothing moved for [`STUCK_AFTER`] ([`Watch`]). Still waited for.
    Stuck,
    /// The files are there, and Steam knows a newer version it has not loaded.
    Outdated,
    /// Complete and the newest version: its folder, and the version's id.
    Ready { dir: PathBuf, version: String },
}

/// One item of a pack and its state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub state: State,
}

impl Item {
    /// What the player is told while the item is not ready (`None`: it is).
    pub fn note(&self) -> Option<&'static str> {
        match self.state {
            State::NoSteam => Some(
                "Steam was not found on this PC. The same pack is on ModDB and Nexus Mods: choose \
                 one under Get the pack",
            ),
            State::NotSubscribed => Some(
                "not subscribed yet: open its page in Steam and press Subscribe, this window \
                 waits for the download",
            ),
            State::Loading { .. } => {
                Some("Steam is loading it: this window goes on when the download is complete")
            }
            State::Stuck => Some(
                "no progress seen for 5 minutes. Look at Steam's downloads: it may be paused or \
                 waiting. If Steam says it is done, unsubscribe and subscribe again. Or take the \
                 pack from ModDB (Get the pack). This window keeps waiting",
            ),
            State::Outdated => {
                Some("Steam has a newer version and is still to load it: look at Steam's downloads")
            }
            State::Ready { .. } => None,
        }
    }

    /// Whether the item's page in Steam helps the player on.
    pub fn page_helps(&self) -> bool {
        matches!(
            self.state,
            State::NotSubscribed | State::Outdated | State::Stuck
        )
    }
}

/// How long a loading item may show no change before the row says what to do.
const STUCK_AFTER: Duration = Duration::from_secs(5 * 60);

/// Since when each loading item has shown the same bytes.
#[derive(Debug, Default)]
pub struct Watch(BTreeMap<String, (u64, Instant)>);

impl Watch {
    /// Mark the items of a fresh look that have not moved for [`STUCK_AFTER`].
    pub fn mark(&mut self, packs: &mut BTreeMap<Asset, Vec<Item>>, now: Instant) {
        for item in packs.values_mut().flatten() {
            let State::Loading { seen } = item.state else {
                self.0.remove(&item.id);
                continue;
            };
            let since = self.0.entry(item.id.clone()).or_insert((seen, now));
            if since.0 != seen {
                *since = (seen, now);
            } else if now.saturating_duration_since(since.1) >= STUCK_AFTER {
                item.state = State::Stuck;
            }
        }
    }
}

/// The folders and versions of `items` when every one of them is ready.
pub fn ready(items: &[Item]) -> Option<Vec<(PathBuf, String)>> {
    items
        .iter()
        .map(|item| match &item.state {
            State::Ready { dir, version } => Some((dir.clone(), version.clone())),
            _ => None,
        })
        .collect()
}

/// What Steam's record says of one item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Record {
    installed: bool,
    size: Option<u64>,
    manifest: String,
    latest: String,
}

/// The quoted words and the braces of a VDF text (`\"` and `\\` inside quotes).
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => out.push(c.to_string()),
            '"' => {
                // A quote before the word tells it from a brace.
                let mut word = String::from('"');
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        _ => word.push(c),
                    }
                }
                out.push(word);
            }
            _ => {}
        }
    }
    out
}

/// The items of an `appworkshop_<app>.acf`: `WorkshopItemsInstalled` has the version on the disk
/// with its size, `WorkshopItemDetails` the newest version Steam knows.
fn records(acf: &str) -> BTreeMap<String, Record> {
    let mut out: BTreeMap<String, Record> = BTreeMap::new();
    let mut path: Vec<String> = Vec::new();
    let mut key: Option<String> = None;
    for word in words(acf) {
        match (word.as_str(), key.take()) {
            ("{", name) => path.push(name.unwrap_or_default()),
            ("}", _) => {
                path.pop();
            }
            (word, None) => key = Some(word.trim_start_matches('"').to_string()),
            (word, Some(name)) => {
                let value = word.strip_prefix('"').unwrap_or(word);
                let [_, section, id] = path.as_slice() else {
                    continue;
                };
                let record = out.entry(id.clone()).or_default();
                match (section.as_str(), name.as_str()) {
                    ("WorkshopItemsInstalled", "size") => record.size = value.parse().ok(),
                    ("WorkshopItemsInstalled", "manifest") => {
                        record.installed = true;
                        record.manifest = value.to_string();
                    }
                    ("WorkshopItemDetails", "latest_manifest") => record.latest = value.to_string(),
                    _ => {}
                }
            }
        }
    }
    out
}

/// The bytes of an item's folder as Steam counts them: every file's length. The two files Windows
/// Explorer may leave in a folder the player looked into are not Steam's.
fn item_bytes(dir: &Path) -> u64 {
    let explorers: u64 = ["desktop.ini", "Thumbs.db"]
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|meta| meta.len())
        .sum();
    crate::workshop::dir_size(dir).saturating_sub(explorers)
}

/// The state of an item in one library, `None` when the library does not know it.
fn state_in(library: &Path, app: u32, id: &str, record: Option<&Record>) -> Option<State> {
    let record = record?;
    let workshop = library.join("steamapps").join("workshop");
    let dir = workshop.join("content").join(app.to_string()).join(id);
    // The record is written when the files are in place; a folder the player emptied, or one
    // Steam is writing to, does not have the record's size. Steam's `size` is the plain sum of
    // the file lengths (MOD-WS-6.3).
    let bytes = item_bytes(&dir);
    if !record.installed || !dir.is_dir() || record.size != Some(bytes) {
        let loading = workshop.join("downloads").join(app.to_string());
        return Some(State::Loading {
            seen: bytes.saturating_add(crate::workshop::dir_size(&loading)),
        });
    }
    let known = |manifest: &str| !manifest.is_empty() && manifest != "0" && manifest != "-1";
    if known(&record.latest) && record.latest != record.manifest {
        return Some(State::Outdated);
    }
    Some(State::Ready {
        dir,
        version: record.manifest.clone(),
    })
}

/// The states of the items `wanted` names, in Steam's `libraries`.
fn read_in(
    libraries: &[PathBuf],
    app: u32,
    wanted: &[(Asset, Vec<String>)],
) -> BTreeMap<Asset, Vec<Item>> {
    let libraries: Vec<(&PathBuf, BTreeMap<String, Record>)> = libraries
        .iter()
        .filter(|l| l.join("steamapps").is_dir())
        .map(|l| {
            let acf = l
                .join("steamapps")
                .join("workshop")
                .join(format!("appworkshop_{app}.acf"));
            let text = std::fs::read_to_string(acf).unwrap_or_default();
            (l, records(&text))
        })
        .collect();
    let state = |id: &str| {
        if libraries.is_empty() {
            return State::NoSteam;
        }
        let mut found = State::NotSubscribed;
        for (library, records) in &libraries {
            match state_in(library, app, id, records.get(id)) {
                Some(ready @ State::Ready { .. }) => return ready,
                Some(other) => found = other,
                None => {}
            }
        }
        found
    };
    wanted
        .iter()
        .map(|(asset, ids)| {
            let items = ids
                .iter()
                .map(|id| Item {
                    id: id.clone(),
                    state: state(id),
                })
                .collect();
            (*asset, items)
        })
        .collect()
}

/// The states of every published pack's items on this machine (empty: nothing is published).
pub fn read_machine(app: u32) -> BTreeMap<Asset, Vec<Item>> {
    let wanted: Vec<(Asset, Vec<String>)> = Asset::ALL
        .into_iter()
        .filter(|a| !items(*a).is_empty())
        .map(|a| (a, items(a).to_vec()))
        .collect();
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let libraries = sf_install::steam_libraries(&sf_install::steam_roots());
    read_in(&libraries, app, &wanted)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const APP: u32 = 39540;

    /// Steam's record as it writes it, with one item on the disk and one only subscribed to.
    fn acf(size: u64, latest: &str) -> String {
        format!(
            "\"AppWorkshop\"\n{{\n\t\"appid\"\t\t\"39540\"\n\t\"WorkshopItemsInstalled\"\n\t{{\n\
             \t\t\"111\"\n\t\t{{\n\t\t\t\"size\"\t\t\"{size}\"\n\t\t\t\"timeupdated\"\t\t\"5\"\n\
             \t\t\t\"manifest\"\t\t\"77\"\n\t\t}}\n\t}}\n\t\"WorkshopItemDetails\"\n\t{{\n\
             \t\t\"111\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"77\"\n\t\t\t\"latest_manifest\"\t\t\
             \"{latest}\"\n\t\t}}\n\t\t\"222\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"-1\"\n\t\t\t\
             \"latest_manifest\"\t\t\"9\"\n\t\t}}\n\t}}\n}}\n"
        )
    }

    fn state(library: &Path, id: &str) -> State {
        let wanted = [(Asset::Faces, vec![id.to_string()])];
        let read = read_in(&[library.to_path_buf()], APP, &wanted);
        read[&Asset::Faces][0].state.clone()
    }

    #[test]
    fn the_state_of_an_item_follows_steams_own_record() {
        let root = crate::packs::tests::scratch("steam-states");
        assert_eq!(state(&root, "111"), State::NoSteam);
        let workshop = root.join("steamapps").join("workshop");
        let dir = workshop.join("content").join("39540").join("111");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(state(&root, "111"), State::NotSubscribed);
        let record = workshop.join("appworkshop_39540.acf");
        std::fs::write(&record, acf(4, "77")).unwrap();
        let loading = |seen| State::Loading { seen };
        assert_eq!(state(&root, "111"), loading(0), "the folder is empty");
        std::fs::write(dir.join("faces.ofpak"), b"ab").unwrap();
        assert_eq!(state(&root, "111"), loading(2), "half the bytes");
        std::fs::write(dir.join("faces.ofpak"), b"abcd").unwrap();
        let ready = State::Ready {
            dir: dir.clone(),
            version: "77".to_string(),
        };
        assert_eq!(state(&root, "111"), ready);
        std::fs::write(dir.join("desktop.ini"), b"explorer").unwrap();
        assert_eq!(state(&root, "111"), ready, "Explorer's file is not Steam's");
        assert_eq!(state(&root, "222"), loading(0), "only subscribed to");
        let coming = workshop.join("downloads").join("39540").join("222");
        std::fs::create_dir_all(&coming).unwrap();
        std::fs::write(coming.join("faces.ofpak"), b"abc").unwrap();
        assert_eq!(state(&root, "222"), loading(3), "a download that moves");
        assert_eq!(state(&root, "333"), State::NotSubscribed);
        std::fs::write(&record, acf(4, "78")).unwrap();
        assert_eq!(state(&root, "111"), State::Outdated);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A download that moves is waited for in silence; one that does not gets a message that
    /// helps, and the row still goes on when Steam is done.
    #[test]
    fn a_download_that_does_not_move_says_what_the_player_can_do() {
        let start = Instant::now();
        let mut watch = Watch::default();
        let mut look = |state: State, minutes: u64| {
            let id = "1".to_string();
            let mut packs = BTreeMap::from([(Asset::Faces, vec![Item { id, state }])]);
            watch.mark(&mut packs, start + Duration::from_secs(minutes * 60));
            packs[&Asset::Faces][0].clone()
        };
        let loading = |seen| State::Loading { seen };
        assert_eq!(look(loading(0), 0).state, loading(0));
        assert_eq!(look(loading(0), 4).state, loading(0));
        assert_eq!(look(loading(9), 6).state, loading(9), "it moved");
        assert_eq!(look(loading(9), 10).state, loading(9));
        let stuck = look(loading(9), 11);
        assert_eq!(stuck.state, State::Stuck);
        assert!(stuck.page_helps() && ready(std::slice::from_ref(&stuck)).is_none());
        let words = stuck.note().unwrap();
        assert!(words.contains("Steam's downloads") && words.contains("ModDB"));
        assert_eq!(look(loading(12), 12).state, loading(12), "it moves again");
        let done = State::Ready {
            dir: PathBuf::from("w/1"),
            version: "7".to_string(),
        };
        assert_eq!(look(done.clone(), 30).state, done);
        assert_eq!(look(loading(12), 31).state, loading(12), "a new download");
    }

    #[test]
    fn every_state_but_ready_says_what_to_do() {
        let item = |state| Item {
            id: "1".to_string(),
            state,
        };
        for state in [
            State::NoSteam,
            State::NotSubscribed,
            State::Loading { seen: 0 },
            State::Stuck,
            State::Outdated,
        ] {
            assert!(item(state.clone()).note().is_some(), "{state:?}");
            assert!(ready(&[item(state)]).is_none());
        }
        let done = item(State::Ready {
            dir: PathBuf::from("w/1"),
            version: "7".to_string(),
        });
        assert_eq!(done.note(), None);
        assert_eq!(ready(&[done]).map(|r| r.len()), Some(1));
        // A PC without Steam is sent to the download, not to a Steam page.
        assert!(!item(State::NoSteam).page_helps());
        assert!(item(State::NoSteam).note().unwrap().contains("ModDB"));
    }

    #[test]
    fn a_placeholder_id_is_not_published() {
        assert!(items_of(&ITEMS, "").is_empty(), "nothing is published yet");
        // The combined HD texture pack (6.9 GB: 4,803 textures) is four parts at PART_BYTES
        // (1.9 GB), so the table holds a placeholder for each of them (MOD-WS-6.2).
        let textures = ITEMS
            .iter()
            .find(|(asset, _)| *asset == Asset::Textures)
            .map(|(_, ids)| ids.len());
        assert_eq!(textures, Some(4));
        let tried = items_of(&ITEMS, "faces=3862723144; textures=1,02;video=5");
        assert_eq!(tried.keys().collect::<Vec<_>>(), [&Asset::Faces]);
        let several = items_of(&[], "textures = 11, 12, 13, 14");
        assert_eq!(several[&Asset::Textures], ["11", "12", "13", "14"]);
    }
}
