// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign chain: map nodes and the portals that link them.
//!
//! There is no ordered chain table (`docs/spec/CAMPAIGN-CHAIN.md` §1). The chain is the set of
//! maps table 2052 names for one campaign folder, in the table's own row order, and an **edge**
//! exists only where a map carries a chunk-`0x23` portal record whose portal id resolves in table
//! 2053 to another platform (`CAMPAIGN-01-01`, `-03`):
//!
//! ```text
//! map file, chunk 0x23 v1: {u16 x, u16 y, u16 angle, u16 portal_id}   one record per portal
//! portal_id -> table 2053 {PlatformID, TargetX, TargetY}               the edge and the arrival
//! ```
//!
//! So a map's outgoing edges are read **from the map**, not from a table, and this module reads a
//! map only when asked: 47 map parses are seconds, and a view needs one or two. A record whose
//! destination is its own platform is an interior teleport (`self`, `CAMPAIGN-MAPS` §2).

use std::path::Path;

use crate::campaign::data::CampaignData;

/// One portal standing on a map: where it is, and where it leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainPortal {
    /// The row key of table 2053 (the object's x-data `0x1F`, `CAMPAIGN-01-01`).
    pub portal_id: u16,
    /// The portal object's cell.
    pub cell: (u16, u16),
    /// The object's facing in degrees.
    pub angle: u16,
    /// The destination platform; `None` when table 2053 has no such row (the portal is inert).
    pub to_platform: Option<u32>,
    /// The arrival cell table 2053 gives (near, not equal to, the destination portal's own cell).
    pub arrival: Option<(u16, u16)>,
    pub to_title: Option<String>,
}

impl ChainPortal {
    /// Whether the portal leads back onto its own platform (an interior teleport).
    pub fn is_self(&self, from: u32) -> bool {
        self.to_platform == Some(from)
    }
}

/// One map node of the chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainMap {
    pub platform: u32,
    pub title: String,
    /// Table 2052's path without `.map`.
    pub file: String,
    /// The map's portals, once the map file was read; `None` before that.
    pub portals: Option<Vec<ChainPortal>>,
    /// The map file is missing from the install (the row names a map that is not there).
    pub missing_file: bool,
}

/// One campaign: its maps in table 2052's row order, plus whatever the last read reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chain {
    pub campaign: String,
    pub maps: Vec<ChainMap>,
    /// The campaign's hidden start slot: the tutorial map (`PLAY-01-06`), when table 2052 has
    /// one. It is not part of [`Chain::maps`] and never appears in the walk order; the view lists
    /// it under its own collapsed entry.
    pub tutorial: Option<ChainMap>,
    pub notes: Vec<String>,
}

/// What crosses a map change (`docs/spec/CAMPAIGN-01.md` -12, -09). The editor shows these as the
/// rules the chain is played by; they are the engine's, not data a mod writes.
pub const CARRYOVER: [(&str, &str); 5] = [
    (
        "player database",
        "hero block, inventory, spells, quests, merchants, bind points and script variables: live \
         in the app for the whole campaign, never per map",
    ),
    (
        "the map left behind",
        "its whole dynamic state in that map's platform dump (save\\temp\\<map>.sav), loaded on a \
         revisit",
    ),
    (
        "the map entered",
        "its own dump when it was visited before, else built from the .map",
    ),
    (
        "the avatar",
        "re-created from the player's hero block at the portal's arrival cell",
    ),
    (
        "companions",
        "only a figure the player has a hero slot for travels; the rest stay with their map",
    ),
];

impl Chain {
    /// The campaign's maps, unread. `campaign` is a table-2052 folder name (`Campaign`,
    /// `Campaign2`, `Campaign3`); an unknown name yields an empty chain.
    pub fn build(data: &CampaignData, campaign: &str) -> Chain {
        let mut chain = Chain {
            campaign: campaign.to_string(),
            ..Chain::default()
        };
        for platform in data.platforms_in(campaign) {
            let Some(row) = data.platforms.get(&platform) else {
                continue;
            };
            chain.maps.push(ChainMap {
                platform,
                title: data.map_title(platform),
                file: row.file.clone(),
                portals: None,
                missing_file: false,
            });
        }
        // The tutorial is table 2052's `Type` 0 row named `tutorial` in this campaign's folder: a
        // playable map that is a start slot, not a link in the chain (`PLAY-01-06`).
        if let Some(platform) = data.tutorial_platform(campaign) {
            if let Some(row) = data.platforms.get(&platform) {
                chain.tutorial = Some(ChainMap {
                    platform,
                    title: data.map_title(platform),
                    file: row.file.clone(),
                    portals: None,
                    missing_file: false,
                });
            }
        }
        if chain.maps.is_empty() {
            chain
                .notes
                .push(format!("the map table names no map in {campaign:?}"));
        }
        chain
    }

    /// The chain of every campaign table 2052 names, in the order the folders first appear.
    pub fn build_all(data: &CampaignData) -> Vec<Chain> {
        data.campaigns
            .iter()
            .map(|campaign| Chain::build(data, campaign))
            .collect()
    }

    /// The map node of a platform, the tutorial included.
    pub fn map(&self, platform: u32) -> Option<&ChainMap> {
        self.maps
            .iter()
            .find(|m| m.platform == platform)
            .or_else(|| self.tutorial.as_ref().filter(|m| m.platform == platform))
    }

    /// The node of a platform for writing, the tutorial included.
    fn node_mut(&mut self, platform: u32) -> Option<&mut ChainMap> {
        if self.maps.iter().any(|m| m.platform == platform) {
            return self.maps.iter_mut().find(|m| m.platform == platform);
        }
        self.tutorial.as_mut().filter(|m| m.platform == platform)
    }

    /// The maps in the order the chain is walked: breadth first from [`Chain::start`] over the
    /// edges read so far, then every map the walk did not reach, in table order. Before any map
    /// is read that is the table order with the start map first.
    pub fn ordered(&self) -> Vec<&ChainMap> {
        let mut out: Vec<&ChainMap> = Vec::with_capacity(self.maps.len());
        if let Some(start) = self.start() {
            for platform in self.order_from(start) {
                if let Some(map) = self.map(platform) {
                    out.push(map);
                }
            }
        }
        for map in &self.maps {
            if !out.iter().any(|m| m.platform == map.platform) {
                out.push(map);
            }
        }
        out
    }

    /// The index of a platform's node.
    pub fn index_of(&self, platform: u32) -> Option<usize> {
        self.maps.iter().position(|m| m.platform == platform)
    }

    /// Read one map's chunk-`0x23` records into its node. Returns whether the file was read; a
    /// missing or unreadable map is recorded in the node and in [`Chain::notes`], never fatal.
    pub fn read_portals(&mut self, data: &CampaignData, index: usize) -> bool {
        let Some(platform) = self.maps.get(index).map(|node| node.platform) else {
            return false;
        };
        self.read_platform(data, platform)
    }

    /// Read one platform's map, whether it is a chain node or the tutorial.
    pub fn read_platform(&mut self, data: &CampaignData, platform: u32) -> bool {
        let Some(path) = data.map_path(platform) else {
            self.notes
                .push(format!("platform {platform} has no map file"));
            return false;
        };
        self.read_into(data, platform, &path)
    }

    /// Read one map file (the path is passed so a test can hand in a fixture).
    pub fn read_map_file(&mut self, data: &CampaignData, index: usize, path: &Path) -> bool {
        let Some(platform) = self.maps.get(index).map(|node| node.platform) else {
            return false;
        };
        self.read_into(data, platform, path)
    }

    /// Fill `platform`'s node from `path`.
    fn read_into(&mut self, data: &CampaignData, platform: u32, path: &Path) -> bool {
        if self.node_mut(platform).is_none() {
            return false;
        }
        let document = match crate::staged::read(path)
            .ok_or_else(|| format!("{}: cannot be read", path.display()))
            .and_then(|bytes| {
                sf_map::MapDocument::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))
            }) {
            Ok(document) => document,
            Err(e) => {
                if let Some(node) = self.node_mut(platform) {
                    node.missing_file = !crate::staged::is_file(path);
                    node.portals = Some(Vec::new());
                }
                self.notes.push(e);
                return false;
            }
        };
        let portals: Vec<ChainPortal> = document
            .views
            .portals
            .iter()
            .map(|p| {
                let target = data.portals.get(&p.prop).copied();
                ChainPortal {
                    portal_id: p.prop,
                    cell: (p.cell.x(), p.cell.y()),
                    angle: p.x,
                    to_platform: target.map(|t| t.platform),
                    arrival: target.map(|t| (t.x, t.y)),
                    to_title: target.and_then(|t| {
                        data.platforms
                            .contains_key(&t.platform)
                            .then(|| data.map_title(t.platform))
                    }),
                }
            })
            .collect();
        if let Some(node) = self.node_mut(platform) {
            node.missing_file = false;
            node.portals = Some(portals);
        }
        true
    }

    /// Read every map of the chain that has not been read yet, the tutorial included; returns how
    /// many were read.
    pub fn read_all(&mut self, data: &CampaignData) -> usize {
        let mut platforms: Vec<u32> = self.maps.iter().map(|m| m.platform).collect();
        if let Some(tutorial) = &self.tutorial {
            platforms.push(tutorial.platform);
        }
        let mut read = 0;
        for platform in platforms {
            if self.map(platform).is_some_and(|m| m.portals.is_none())
                && self.read_platform(data, platform)
            {
                read += 1;
            }
        }
        read
    }

    /// The platforms reachable from `start`, breadth first over the read edges, `start` first.
    /// An edge that is not read yet cannot be followed; [`Chain::read_all`] fills them in.
    pub fn order_from(&self, start: u32) -> Vec<u32> {
        if self.index_of(start).is_none() {
            return Vec::new();
        }
        let mut order = vec![start];
        let mut next = 0;
        while let Some(platform) = order.get(next).copied() {
            next += 1;
            let Some(node) = self.map(platform) else {
                continue;
            };
            for portal in node.portals.iter().flatten() {
                let Some(target) = portal.to_platform else {
                    continue;
                };
                if order.contains(&target) || self.index_of(target).is_none() {
                    continue;
                }
                order.push(target);
            }
        }
        order
    }

    /// Every edge of the read maps, as `(from, to, portal id)`.
    pub fn edges(&self) -> Vec<(u32, u32, u16)> {
        let mut out = Vec::new();
        for node in &self.maps {
            for portal in node.portals.iter().flatten() {
                if let Some(to) = portal.to_platform {
                    out.push((node.platform, to, portal.portal_id));
                }
            }
        }
        out
    }

    /// The map a campaign starts on.
    ///
    /// Table 2052 has no start marker. The start maps are the ones `CAMPAIGN-MAPS` §1 names: the
    /// Order campaign starts on Greyfell (`000_Greyfell`), Breath of Winter on Mirraw Thur
    /// (`P101_Mirraw_Thur`), Shadow of the Phoenix on Blackwater Coast or City Of Souls by the
    /// character's side (`PLAY-01-06`; the first is taken here). Any other folder - a custom
    /// campaign - starts on the first row its folder names.
    pub fn start(&self) -> Option<u32> {
        let wanted = match self.campaign.as_str() {
            "Campaign" => Some("000_greyfell"),
            "Campaign2" => Some("p101_mirraw_thur"),
            "Campaign3" => Some("p201_blackwater_coast"),
            _ => None,
        };
        if let Some(stem) = wanted {
            let found = self.maps.iter().find_map(|map| {
                let name = map
                    .file
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(&map.file)
                    .to_ascii_lowercase();
                (name == stem).then_some(map.platform)
            });
            if found.is_some() {
                return found;
            }
        }
        self.maps.first().map(|map| map.platform)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn portal(portal_id: u16, to: u32, arrival: (u16, u16)) -> ChainPortal {
        ChainPortal {
            portal_id,
            cell: (0, 0),
            angle: 0,
            to_platform: Some(to),
            arrival: Some(arrival),
            to_title: Some(format!("map {to}")),
        }
    }

    fn chain(edges: &[(u32, u32, u16)]) -> Chain {
        let mut chain = Chain {
            campaign: "Campaign".to_string(),
            ..Chain::default()
        };
        for platform in [1u32, 2, 4, 5] {
            chain.maps.push(ChainMap {
                platform,
                title: format!("map {platform}"),
                file: format!("Campaign\\00{platform}"),
                portals: None,
                missing_file: false,
            });
        }
        for (from, to, id) in edges {
            if let Some(index) = chain.index_of(*from) {
                if let Some(node) = chain.maps.get_mut(index) {
                    node.portals
                        .get_or_insert_with(Vec::new)
                        .push(portal(*id, *to, (1, 1)));
                }
            }
        }
        chain
    }

    #[test]
    fn the_breadth_first_order_follows_the_edges_once() {
        // Liannon -> Eloni -> Leafshade -> the Shiel, plus a back edge to Liannon.
        let chain = chain(&[(1, 2, 1127), (2, 4, 1141), (4, 5, 1170), (5, 1, 1171)]);
        assert_eq!(chain.order_from(1), vec![1, 2, 4, 5]);
        assert_eq!(chain.order_from(4), vec![4, 5, 1, 2]);
        assert!(chain.order_from(99).is_empty());
        assert_eq!(chain.edges().len(), 4);
        // No file is named `000_greyfell`, so the start map is the first row.
        assert_eq!(chain.start(), Some(1));
        assert_eq!(
            chain
                .ordered()
                .iter()
                .map(|m| m.platform)
                .collect::<Vec<_>>(),
            vec![1, 2, 4, 5]
        );
    }

    #[test]
    fn a_portal_back_to_its_own_platform_is_a_self_link() {
        let chain = chain(&[(5, 5, 1180)]);
        let portal = chain
            .map(5)
            .and_then(|m| m.portals.as_ref())
            .and_then(|p| p.first());
        assert!(portal.is_some_and(|p| p.is_self(5)));
        // And it does not make the walk leave the map.
        assert_eq!(chain.order_from(5), vec![5]);
    }

    #[test]
    fn an_unread_map_has_no_edges_yet() {
        let mut chain = chain(&[]);
        assert!(chain.order_from(1) == vec![1]);
        assert!(chain.maps.iter().all(|m| m.portals.is_none()));
        // Reading a map that is not there reports it and leaves the node empty.
        let data = CampaignData::default();
        assert!(!chain.read_portals(&data, 0));
        assert!(chain.maps[0].portals.is_none());
        assert!(!chain.notes.is_empty());
        assert!(!chain.read_map_file(&data, 99, Path::new("nowhere.map")));
    }

    /// The tutorial is the `Type` 0 row named `tutorial` in the campaign's folder: a node the view
    /// can select, never a map of the walk order (`PLAY-01-06`).
    #[test]
    fn the_tutorial_is_a_start_slot_and_not_a_chain_node() {
        use crate::campaign::data::PlatformRow;
        let mut platforms = std::collections::BTreeMap::new();
        platforms.insert(
            1u32,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 0,
            },
        );
        platforms.insert(
            78u32,
            PlatformRow {
                file: "Campaign\\tutorial".to_string(),
                kind: 0,
                string_id: 0,
                order: 1,
            },
        );
        let data = CampaignData {
            platforms,
            platform_order: vec![1, 78],
            ..CampaignData::default()
        };
        let chain = Chain::build(&data, "Campaign");
        assert_eq!(chain.maps.len(), 1);
        assert_eq!(chain.tutorial.as_ref().map(|m| m.platform), Some(78));
        assert_eq!(
            chain.tutorial.as_ref().map(|m| m.title.as_str()),
            Some("Tutorial")
        );
        // The walk order and the start map are the chain's, not the tutorial's.
        assert_eq!(chain.ordered().len(), 1);
        assert_eq!(chain.start(), Some(1));
        // But the node is addressable (the view selects and reads it).
        assert!(chain.map(78).is_some());
        // No tutorial row: no start slot, and no note about it.
        let empty = Chain::build(&data, "Campaign2");
        assert!(empty.tutorial.is_none());
        assert!(empty.maps.is_empty());
    }

    /// The base campaign on the real install: the used maps (table 2052's `Type` 1 rows of the
    /// `Campaign` folder), and Greyfell's and Liannon's portals with the destinations
    /// `CAMPAIGN-01-E` lists.
    ///
    /// The install marks the tutorial platform (78) `Type` 0, so the chain is the 21 maps
    /// `CAMPAIGN-MAPS` §1 lists as the first campaign; the tutorial is its own start slot
    /// (`PLAY-01-06`).
    #[test]
    fn the_corpus_chain_reads_greyfells_and_liannons_portals() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let data = CampaignData::load(Path::new(&install), None).expect("the install loads");
        let mut chain = Chain::build(&data, "Campaign");
        assert_eq!(chain.maps.len(), 21, "{:?}", chain.notes);
        assert_eq!(chain.start(), Some(63));
        assert_eq!(chain.map(63).map(|m| m.title.as_str()), Some("Greyfell"));
        // The start map leads the walk order even though table 2052 lists it last.
        assert_eq!(chain.ordered().first().map(|m| m.platform), Some(63));

        let greyfell = chain.index_of(63).expect("Greyfell is in the chain");
        assert!(chain.read_portals(&data, greyfell));
        let portals = chain
            .map(63)
            .and_then(|m| m.portals.clone())
            .unwrap_or_default();
        let cells: Vec<(u16, u16, u16)> = portals
            .iter()
            .map(|p| (p.cell.0, p.cell.1, p.portal_id))
            .collect();
        assert_eq!(
            cells,
            vec![(470, 340, 1117), (470, 230, 1147), (420, 142, 1155)]
        );
        assert_eq!(portals[0].to_platform, Some(1));
        assert_eq!(portals[0].arrival, Some((114, 23)));
        assert_eq!(portals[0].to_title.as_deref(), Some("Liannon"));
        assert_eq!(portals[1].to_platform, Some(21));
        assert_eq!(portals[2].to_platform, Some(9));

        // Walking the whole chain from Greyfell reaches Liannon, Eloni and beyond. The tutorial is
        // read too (the 21st read), but it is not a chain node.
        let read = chain.read_all(&data);
        assert_eq!(read, 21, "{:?}", chain.notes);
        assert_eq!(chain.tutorial.as_ref().map(|m| m.platform), Some(78));
        assert_eq!(
            chain.tutorial.as_ref().map(|m| m.title.as_str()),
            Some("Tutorial")
        );
        assert_eq!(
            chain
                .tutorial
                .as_ref()
                .and_then(|m| m.portals.as_ref())
                .map(Vec::len),
            Some(2)
        );
        assert!(!chain.ordered().iter().any(|m| m.platform == 78));
        let order = chain.order_from(63);
        assert!(order.starts_with(&[63, 1]), "{order:?}");
        assert!(
            order.contains(&2) && order.contains(&4) && order.contains(&5),
            "{order:?}"
        );
        assert!(chain
            .edges()
            .iter()
            .any(|(from, to, id)| (*from, *to, *id) == (1, 2, 1127)));
        assert_eq!(chain.ordered().len(), 21);
    }

    /// The expansions' chains load and read their portals too (spot check of table 2052's folders).
    #[test]
    fn the_corpus_expansion_chains_read() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let data = CampaignData::load(Path::new(&install), None).expect("the install loads");
        let mut second = Chain::build(&data, "Campaign2");
        assert_eq!(second.maps.len(), 12);
        assert_eq!(second.start(), Some(101));
        let read = second.read_all(&data);
        assert_eq!(read, 12, "{:?}", second.notes);
        // Every edge the expansion's maps carry resolves in table 2053.
        assert!(second.edges().iter().all(
            |(from, to, _)| second.index_of(*from).is_some() && second.index_of(*to).is_some()
        ));
        let mut third = Chain::build(&data, "Campaign3");
        assert_eq!(third.maps.len(), 14);
        assert_eq!(third.start(), Some(201));
        assert_eq!(third.read_all(&data), 14, "{:?}", third.notes);
    }
}
