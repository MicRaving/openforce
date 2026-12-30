// SPDX-License-Identifier: GPL-3.0-or-later
//! The full-campaign proof (M-E9, round 59): a four-map mini-campaign built with the editor's own
//! modules, packed, installed as a mod and walked headless.
//!
//! Everything this module does is a step a modder takes in the Map, Campaign, Cinematics, Scripts
//! and Mod settings tabs, driven from code so it can be repeated (`docs/EDITOR-PLAN.md` 9, M-E9;
//! the findings are in `docs/spec/CAMPAIGN-PROOF.md`). The outputs go under `ED_CAMPAIGN_OUT`
//! (never the repository); the tests skip when it, the install or the corpus is absent.

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use crate::campaign::data::CampaignData;
    use crate::campaign::dialog::{self, DialogEdit, NewHandler, NewLine};
    use crate::campaign::edit::{self, ChainAdd, ChainStart, NewText, QuestRow};
    use crate::campaign::link;
    use crate::campaign::manifest::Manifest;
    use crate::campaign::scripts::{HandlerKind, LineKind};
    use crate::place::{Family, Pick, PlaceState, Selection};
    use crate::terrain::brush::{self, Brush, BrushKind, Heights};
    use crate::terrain::map::OpenMap;

    const MOD_ID: &str = "ember-road";
    const FOLDER: &str = "EmberRoad";
    const PLATFORMS: [u32; 4] = [901, 902, 903, 904];
    const PORTALS: [u16; 3] = [9101, 9102, 9103];
    /// The NPC ids the platforms' scripts name: the talker of each map, and the one to kill.
    const TALKER: [u16; 4] = [61001, 61002, 61003, 61004];
    const TARGET: [u16; 4] = [0, 61012, 0, 61014];

    /// The corpus map each campaign map is made from, and the stem it is saved under.
    const MAPS: [(&str, &str); 4] = [
        ("map/campaign2/P107_Winterdeep.map", "e1_Watchfire"),
        ("map/campaign3/P201_Blackwater_Coast.map", "e2_Saltmarch"),
        ("map/campaign/001_liannon.map", "e3_Hollow"),
        ("map/campaign2/P115_Frostweaver_Rift.map", "e4_Emberkeep"),
    ];

    fn env_dir(name: &str) -> Option<PathBuf> {
        std::env::var_os(name).map(PathBuf::from)
    }

    fn clean(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).expect("dir");
    }

    /// One map of the campaign as the proof makes it.
    struct Made {
        stem: String,
        /// The first start point: where the player arrives.
        start: (u16, u16),
        /// The cell of the exit portal (None on the last map).
        exit: Option<(u16, u16)>,
        /// The cell the talker stands on / the cell of the target.
        talker: (u16, u16),
        target: Option<(u16, u16)>,
        log: Vec<String>,
    }

    /// Cells of the map the player can walk to from `start`, nearest first, with their walking
    /// distance in steps: the editor's own passability reading (`terrain::passability`), the
    /// grid the Map tab's lint flood-fills from the start points. Cells with an object on them
    /// are left out, so a placed thing never lands on a tree.
    fn reachable(doc: &sf_map::MapDocument, start: (u16, u16)) -> Vec<((u16, u16), u32)> {
        let pass = crate::terrain::passability::PassabilityGrid::analyse(doc, None).expect("grid");
        let placements = crate::terrain::lint::Placements::from_document(doc);
        let side = pass.side();
        let mut seen = std::collections::HashSet::from([start]);
        let mut queue = std::collections::VecDeque::from([(start, 0u32)]);
        let mut out = Vec::new();
        while let Some((cell, d)) = queue.pop_front() {
            if !placements.object_on(cell) {
                out.push((cell, d));
            }
            for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (i32::from(cell.0) + dx, i32::from(cell.1) + dy);
                if nx < 0 || ny < 0 || nx >= i32::from(side) || ny >= i32::from(side) {
                    continue;
                }
                let next = (nx as u16, ny as u16);
                if pass.passable(next.0, next.1) && seen.insert(next) {
                    queue.push_back((next, d + 1));
                }
            }
        }
        out
    }

    /// The Map tab's steps on one corpus map: raise a hill, replace the portals, place a talker
    /// (and a target), all on ground the player can reach from the start; saved into the mod;
    /// then the links the campaign tab writes.
    fn make_map(
        corpus: &Path,
        mod_dir: &Path,
        cat: &sf_walk::Catalogs,
        index: usize,
        last: bool,
    ) -> Made {
        let (rel, stem) = MAPS[index];
        let src = corpus.join(rel);
        let mut log = Vec::new();
        let mut map = OpenMap::open(&src).expect("open");
        let doc = map.document().clone();
        let start = doc
            .views
            .start_points
            .first()
            .map(|s| (s.w0, s.w1))
            .expect("start point");
        // Units to copy: the map's own NPC (the talker's look) and a hostile one (the target's).
        let npc = doc
            .views
            .objects
            .iter()
            .find(|o| o.w4 != 0 && !o.is_loader_skipped())
            .or_else(|| doc.views.objects.first())
            .expect("a unit");
        // The target: the weakest figure the battle rules set against a new game's avatar, found
        // in the corpus map's own world (a unit with no creature body never becomes a figure, and
        // one the rules do not call hostile is not the player's to strike: the walker, like a
        // player, only fights what the rules say is an enemy).
        let (hostile_unit, hostile_clan, hostile_level) = {
            let (mut w, d) = cat.build_world(&src).expect("world");
            let avatar = cat.place_new_avatar(&mut w, &d).expect("avatar");
            let me = w.figure(avatar).expect("avatar figure");
            let rules = w.battle.as_ref().expect("battle rules");
            w.figures()
                .filter(|(i, f)| {
                    *i != avatar
                        && !f.is_free()
                        && rules.hostile(me, f, |m| w.master_race(m), |o| w.clan_of(o))
                })
                .min_by_key(|(_, f)| f.level)
                .map(|(_, f)| (f.unit_id, f.clan, f.level))
                .expect("a hostile figure")
        };
        let cells = reachable(&doc, start);
        let at_least = |d: u32, not: &[(u16, u16)]| {
            cells
                .iter()
                .find(|(c, dist)| *dist >= d && !not.contains(c))
                .map(|(c, _)| *c)
                .expect("a reachable cell")
        };
        let talker_cell = at_least(6, &[]);
        let target_cell = (TARGET[index] != 0).then(|| at_least(18, &[talker_cell]));
        let exit = (!last).then(|| at_least(30, &[talker_cell]));
        log.push(format!(
            "reachable {} cells; talker {talker_cell:?}, target {target_cell:?}, exit {exit:?}",
            cells.len()
        ));
        let mut place = PlaceState::new();
        place.load(&map);

        // 1. Terrain: a low hill beside the start (Raise, radius 6, three seconds of stroke).
        let side = map.side();
        let mut field = map.heights().to_vec();
        let mut changes = Vec::new();
        let flatten = map.height(start.0, start.1).unwrap_or(0);
        for _ in 0..30 {
            changes.extend(brush::apply(
                &mut Heights {
                    side,
                    values: &mut field,
                },
                Brush {
                    kind: BrushKind::Raise,
                    radius: 6.0,
                    strength: 0.2,
                },
                (f32::from(start.0), f32::from(start.1) + 14.0),
                0.1,
                flatten,
            ));
        }
        for c in &changes {
            map.set_height(
                c.x,
                c.y,
                field[usize::from(c.y) * usize::from(side) + usize::from(c.x)],
            );
        }
        log.push(format!("terrain: {} cells changed", map.changed_cells()));

        // 2. Portals: the vanilla ones lead into the shipped campaign; delete them all.
        while place.count(Family::Portal) > 0 {
            place.selection = Selection::Portal(0);
            assert!(place.delete_selected(&mut map), "delete a portal");
        }
        if let Some(cell) = exit {
            assert!(place.place_pick(
                &mut map,
                &Pick::with_angle(Family::Portal, 0, "Portal", 0),
                cell
            ));
        }

        // 3. The talker is a copy of the map's own NPC; the target a copy of a hostile unit.
        assert!(place.place_pick(
            &mut map,
            &Pick::new(Family::Unit, npc.unit_id(), "Talker"),
            talker_cell
        ));
        if let Some(cell) = target_cell {
            assert!(place.place_pick(
                &mut map,
                &Pick::new(Family::Unit, hostile_unit, "Target"),
                cell
            ));
            log.push(format!(
                "target is unit {hostile_unit} (clan {hostile_clan}, level {hostile_level}; hostile to the avatar by the battle rules)"
            ));
        }
        place.sync(&mut map);
        // 3b. The source map carries no overview (chunk 0x35), so the game would paint its minimap
        // flat blue: build one from the tiles and let the save add the chunk (r60 residue).
        if map.stored_minimap().is_none() {
            let colours = crate::terrain::minimap::fallback_colours(map.document(), None);
            assert!(map.regenerate_minimap(&colours), "the overview is added");
            log.push("minimap: overview built from the tiles (the source had none)".to_string());
        }
        let save = mod_dir.join("map").join(FOLDER).join(format!("{stem}.map"));
        let report = map.save_to(&save).expect("save");
        log.push(format!(
            "saved {} ({} bytes, {} height cells, {} placement chunks)",
            save.display(),
            report.bytes,
            report.height_cells,
            report.placements
        ));

        // 4. The links the placement tool cannot set: the portal's table row, the NPC ids.
        let mut bytes = std::fs::read(&save).expect("read");
        if let Some(cell) = exit {
            bytes = link::set_portal_id(&bytes, cell, PORTALS[index]).expect("portal id");
        }
        bytes = link::set_unit_npc(&bytes, talker_cell, TALKER[index]).expect("talker");
        if let Some(cell) = target_cell {
            bytes = link::set_unit_npc(&bytes, cell, TARGET[index]).expect("target");
            if (1..=27).contains(&hostile_clan) {
                bytes = link::set_unit_clan(&bytes, cell, hostile_clan).expect("clan");
            }
        }
        std::fs::write(&save, &bytes).expect("write");
        log.push(format!(
            "links: portals {:?}, new npc ids {:?}",
            link::portals_of(&bytes).expect("portals"),
            link::npcs_of(&bytes)
                .expect("npcs")
                .into_iter()
                .filter(|(_, _, n)| *n >= 61000)
                .collect::<Vec<_>>()
        ));
        Made {
            stem: stem.to_string(),
            start,
            exit,
            talker: talker_cell,
            target: target_cell,
            log,
        }
    }
    fn write_script(dir: &Path, name: &str, text: &str) {
        sf_lua::check(name, text.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
        std::fs::create_dir_all(dir).expect("dir");
        crate::script::buffer::write_atomic(&dir.join(name), text.as_bytes()).expect("write");
    }

    /// The platform machine (`n0.lua`): the map's quest and what solves it.
    fn n0_text(index: usize, quest: u32, made: &Made, cutscene: Option<&str>) -> String {
        let mut text = String::from(
            "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n",
        );
        if let Some(file) = cutscene {
            text.push_str(&format!(
                "dofile(\"script/p{}/{file}\")\r\n",
                PLATFORMS[index]
            ));
        }
        text.push_str(&format!(
            "\r\nOnOneTimeEvent\r\n{{\r\n\tConditions = {{}},\r\n\tActions = {{ QuestBegin{{QuestId = {quest}}} }},\r\n}}\r\n"
        ));
        match index {
            // Map 1 is solved by the talker's dialog (its last answer solves the quest).
            0 => {}
            // Map 2: defeat the marked figure.
            1 | 3 => {
                let finale = if index == 3 {
                    ",\r\n\t\tCGdsEndGame:new()"
                } else {
                    ""
                };
                text.push_str(&format!(
                    "\r\nOnOneTimeEvent\r\n{{\r\n\tConditions = {{\r\n\t\tQuestState{{QuestId = {quest}, State = StateActive, UpdateInterval = 10}},\r\n\t\tFigureDead{{NpcId = {}, UpdateInterval = 10}},\r\n\t}},\r\n\tActions = {{\r\n\t\tQuestSolve{{QuestId = {quest}}}{finale}\r\n\t}},\r\n}}\r\n",
                    TARGET[index]
                ));
            }
            // Map 3: walk to the marked place.
            _ => {
                let (x, y) = made.exit.unwrap_or(made.start);
                text.push_str(&format!(
                    "\r\nOnOneTimeEvent\r\n{{\r\n\tConditions = {{\r\n\t\tQuestState{{QuestId = {quest}, State = StateActive}},\r\n\t\tFigureInRange{{X = {x}, Y = {y}, Range = 6, NpcId = Avatar}},\r\n\t}},\r\n\tActions = {{ QuestSolve{{QuestId = {quest}}} }},\r\n}}\r\n"
                ));
            }
        }
        text.push_str("\r\nEndDefinition()\r\nend\r\n");
        text
    }

    #[test]
    #[ignore = "heavy: builds, packs, installs and walks a four-map campaign (minutes)"]
    fn the_mini_campaign_is_built_packed_installed_and_walked() {
        let (Some(out), Some(corpus), Some(install)) = (
            env_dir("ED_CAMPAIGN_OUT"),
            env_dir("SPELLFORCE_CORPUS"),
            env_dir("SPELLFORCE_INSTALL"),
        ) else {
            return;
        };
        let root = out.join("proof");
        clean(&root);
        let mod_dir = root.join("mod");
        let mut report = Vec::<String>::new();

        // --- Mod settings: the project and its manifest -------------------------------------
        let project_file = mod_dir.join(format!("{MOD_ID}.sfedit"));
        let mut project = crate::project::Project::new();
        project.mod_id = MOD_ID.into();
        project.display_name = "Ember Road".into();
        project.version = "0.1.0".into();
        project.save(&project_file).expect("project");

        let plain = sf_walk::Catalogs::load(&install, &corpus).expect("plain catalogs");
        // --- Map tab: four maps ---------------------------------------------------------------
        let made: Vec<Made> = (0..4)
            .map(|i| make_map(&corpus, &mod_dir, &plain, i, i == 3))
            .collect();
        for m in &made {
            report.extend(m.log.iter().map(|l| format!("{}: {l}", m.stem)));
        }
        for m in &made {
            project.add_content(format!("map/{FOLDER}/{}.map", m.stem), "map");
        }
        project.save(&project_file).expect("project");

        // --- Campaign tab: the chain (platform and portal rows) -------------------------------
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        ChainStart {
            campaign: FOLDER.into(),
            platform: PLATFORMS[0],
            stem: made[0].stem.clone(),
        }
        .write(&data, &mod_dir)
        .expect("start row");
        for i in 0..3 {
            let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
            ChainAdd {
                campaign: FOLDER.into(),
                platform: PLATFORMS[i + 1],
                stem: made[i + 1].stem.clone(),
                from_platform: PLATFORMS[i],
                portal_id: PORTALS[i],
                arrival: made[i + 1].start,
            }
            .write(&data, &mod_dir)
            .unwrap_or_else(|e| panic!("chain add {i}: {e}"));
        }

        // --- Campaign tab: quests and their texts ---------------------------------------------
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        let first_quest = QuestRow::free(&data).id.max(9000);
        let quests: Vec<u32> = (0..4).map(|i| first_quest + i).collect();
        let titles = [
            "The Watchfire",
            "The Salt March",
            "The Hollow",
            "The Emberkeep",
        ];
        let details = [
            "Speak to the keeper of the watchfire and take up the road.",
            "Defeat the warden who holds the salt road.",
            "Cross the hollow to the gate on the far side.",
            "Break the lord of the Emberkeep and end the war.",
        ];
        let ids = NewText::free_ids(&data, 8);
        let mut new_texts = Vec::new();
        for i in 0..4 {
            new_texts.push(NewText {
                text_id: ids[2 * i],
                tag: String::new(),
                text: titles[i].into(),
                language: data.display_language(),
            });
            new_texts.push(NewText {
                text_id: ids[2 * i + 1],
                tag: String::new(),
                text: details[i].into(),
                language: data.display_language(),
            });
        }
        edit::write_new_texts(&data, &new_texts, &mod_dir).expect("texts");
        let pending: Vec<u16> = ids.clone();
        let mut quest_edits = crate::dbedit::model::DocEdits::default();
        for i in 0..4 {
            let row = QuestRow {
                id: quests[i],
                parent: 0,
                main: true,
                title: ids[2 * i],
                detail: ids[2 * i + 1],
                sort: i as u32,
            };
            let set = row.add_set_with(&data, &pending).expect("quest row");
            quest_edits.rows.extend(set.rows);
            quest_edits.row_sets.extend(set.row_sets);
        }
        edit::write_quest_edits(&quest_edits, &mod_dir).expect("quests");
        report.push(format!("quests {quests:?}, texts {ids:?}"));

        // --- Campaign tab: the talker's dialog (a new NPC: create, add lines, finish) ---------
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        let tag = |i: usize, n: usize| format!("ember_{i}_{n}");
        let line_texts = [
            (
                "The watchfire burns low. Will you carry it down the Ember Road?",
                "I will.",
            ),
            ("Then go. Four ways lie ahead; the last ends the war.", ""),
        ];
        let mut texts = Vec::new();
        let free = NewText::free_ids(&data, 40);
        let mut free = free.into_iter().filter(|id| !ids.contains(id));
        let mut keep = |tag: String, text: &str| {
            let id = free.next().expect("free text id");
            texts.push(NewText {
                text_id: id,
                tag,
                text: text.into(),
                language: data.display_language(),
            });
        };
        keep(tag(1, 1), line_texts[0].0);
        keep(tag(1, 2), line_texts[0].1);
        keep(tag(1, 3), line_texts[1].0);
        edit::write_new_texts(&data, &texts, &mod_dir).expect("dialog texts");
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        let talker = u32::from(TALKER[0]);
        dialog::create_script(
            &data,
            PLATFORMS[0],
            talker,
            NewLine::say(&tag(1, 1), line_texts[0].0),
        )
        .expect("new npc script");
        let write = |edit: DialogEdit| {
            dialog::write_edit(&data, PLATFORMS[0], talker, &edit).expect("dialog edit");
        };
        write(DialogEdit::AddLine {
            handler: 0,
            at: 1,
            line: NewLine {
                kind: LineKind::Offer,
                tag: tag(1, 2),
                text: line_texts[0].1.into(),
                answer_id: Some(1),
                color: None,
            },
        });
        write(DialogEdit::AddHandler(NewHandler {
            kind: HandlerKind::Answer,
            answer: Some(1),
            conditions: String::new(),
            lines: vec![
                NewLine::say(&tag(1, 3), line_texts[1].0),
                NewLine {
                    kind: LineKind::Answer,
                    tag: String::new(),
                    text: String::new(),
                    answer_id: Some(2),
                    color: None,
                },
            ],
        }));
        // The last answer solves the quest and ends the dialog: those actions are not dialog
        // lines, so they are typed in the code view (a script edit, checked by the same parser).
        let npc_file = mod_dir
            .join("script")
            .join(format!("p{}", PLATFORMS[0]))
            .join(format!("n{talker}.lua"));
        let mut npc_text = std::fs::read_to_string(&npc_file).expect("npc script");
        let finish = format!(
            "\tOnAnswer{{2;\r\n\t\tConditions = {{}},\r\n\t\tActions = {{\r\n\t\t\tQuestSolve{{QuestId = {}}},\r\n\t\t\tEndDialog(),\r\n\t\t}}}}\r\n\r\n",
            quests[0]
        );
        let at = npc_text.rfind("\tEndDefinition()").expect("end definition");
        npc_text.insert_str(at, &finish);
        write_script(
            npc_file.parent().expect("dir"),
            npc_file.file_name().and_then(|n| n.to_str()).expect("name"),
            &npc_text,
        );

        // --- Cinematics tab: an opening cutscene on map 1 -------------------------------------
        let lua_root = data.lua_root.clone();
        let cut = crate::cinematic::writer::new_cutscene(
            &lua_root,
            &mod_dir,
            PLATFORMS[0],
            "Watchfire opening",
        )
        .expect("new cutscene");
        let mut scene = crate::cinematic::writer::SceneDoc::empty("Watchfire opening");
        let say = crate::cinematic::palette::kind("CutSceneSay").expect("say kind");
        let item = crate::cinematic::palette::build(
            say,
            &[
                ("NpcId".to_string(), talker.to_string()),
                ("Tag".to_string(), "ember_cs_1".to_string()),
                ("String".to_string(), "The road begins here.".to_string()),
            ],
        )
        .expect("say block");
        if let Some(step) = scene.steps.iter_mut().find(|s| s.key == 0) {
            step.items.push(item);
        }
        let scene_bytes = scene.render_bytes();
        sf_lua::check(&cut.file_name, &scene_bytes).expect("scene parses");
        crate::script::buffer::write_atomic(&cut.script, &scene_bytes).expect("scene");
        report.push(format!(
            "cutscene {} registered in {}",
            cut.file_name,
            cut.registry.display()
        ));

        // --- Scripts tab: the platform machines -----------------------------------------------
        for i in 0..4 {
            let cutscene = (i == 0).then_some(cut.file_name.as_str());
            let text = n0_text(i, quests[i], &made[i], cutscene);
            write_script(
                &mod_dir.join("script").join(format!("p{}", PLATFORMS[i])),
                "n0.lua",
                &text,
            );
        }

        // --- Mod settings: the campaign manifest, check, export, install ----------------------
        let manifest = Manifest {
            name: "Ember Road".into(),
            author: "OpenForce editor proof".into(),
            description: "A four-map campaign made with the editor.".into(),
            campaign_folder: FOLDER.into(),
            start_map: made[0].stem.clone(),
            avatar_type: None,
        };
        manifest.write(&mod_dir).expect("manifest");
        let checked = crate::package::steps::check_project(&mod_dir, Some(&install));
        report.push(format!("check: {}", checked.summary()));
        for finding in &checked.report.findings {
            report.push(format!("  finding: {finding:?}"));
        }
        assert!(
            !checked.report.blocks_export(),
            "the check blocks the export"
        );
        let pak_dir = root.join("export");
        let package = crate::package::steps::export_project(&mod_dir, &pak_dir).expect("export");
        report.push(format!("package {}", package.display()));

        let mods = root.join("mods-root");
        // One file, installed once: the pack is both the mod (rows) and the campaign (maps,
        // scripts). It sits in `mods/`; discovery lists the campaign from there, and no copy
        // goes to a campaigns folder.
        let installed = crate::package::install::install(&package, &mods).expect("install");
        let payload_path = installed.path.clone();
        report.push(format!(
            "installed {} ({} files), the campaign is read from the same file",
            installed.path.display(),
            installed.files
        ));
        // The editor opens a campaign pack by unpacking it into a project folder: the files
        // come back byte for byte.
        let reopened = crate::package::unpack::unpack_campaign(&package, &root.join("reopened"))
            .expect("the pack unpacks into a project");
        for m in &made {
            let rel = format!("map/{FOLDER}/{}.map", m.stem);
            assert_eq!(
                std::fs::read(reopened.dir.join(&rel)).expect("unpacked map"),
                std::fs::read(mod_dir.join(&rel)).expect("source map"),
                "{rel} is the same after the pack"
            );
        }
        report.push(format!(
            "reopened as a project: {} ({} files)",
            reopened.project_file.display(),
            reopened.files
        ));

        // --- The game's side: discovery, the merged database, then the walk -------------------
        let list = sf_mod::campaign::discover_campaigns_with_packs(
            &install,
            &[],
            std::slice::from_ref(&mods),
            &[corpus.clone(), install.clone()],
        );
        report.push(format!(
            "discovery: {} registered, skipped {:?}",
            list.campaigns.len(),
            list.skipped
        ));
        assert!(
            list.campaigns.iter().any(|c| c.def.name == "Ember Road"),
            "the game's discovery finds the campaign"
        );

        let set = sf_mod::ModSet::resolve(&mods);
        assert_eq!(
            set.ids(),
            vec![MOD_ID.to_string()],
            "notes: {:?}",
            set.notes()
        );
        let database = set
            .load_database(&install.join("data").join("GameData.cff"))
            .expect("merged database");
        let cat = sf_walk::Catalogs::load_with(
            &install,
            &corpus,
            Some(database),
            Some(payload_path.clone()),
        )
        .expect("catalogs");
        let walk = sf_walk::walk(&cat, PLATFORMS[0], 40_000, 4, sf_walk::Assists::default())
            .expect("walk");
        // Where did each scripted figure end up? (a figure the world never built cannot die)
        for (i, platform) in PLATFORMS.iter().enumerate() {
            let map = cat.map_of(*platform).expect("map of the platform");
            let (world, _) = cat.build_world(&map).expect("world");
            for npc in [TALKER[i], TARGET[i]].into_iter().filter(|n| *n != 0) {
                let line = match world.find_npc(u32::from(npc)) {
                    Some(slot) => {
                        let f = world.figure(slot).expect("figure");
                        format!(
                            "platform {platform} npc {npc}: slot {slot}, unit {}, level {}, cell {:?}",
                            f.unit_id, f.level, f.cell
                        )
                    }
                    None => format!("platform {platform} npc {npc}: NO FIGURE"),
                };
                report.push(line);
            }
        }
        let text = serde_json::to_string_pretty(&walk).expect("json");
        std::fs::write(root.join("walk.json"), &text).expect("walk.json");
        std::fs::write(root.join("report.txt"), report.join("\n")).expect("report");
        // The campaign is played through: each map's quest is solved by the player, the portals
        // chain the four platforms, the last map ends the game, and no assist was needed.
        let maps = walk
            .get("maps")
            .and_then(|m| m.as_array())
            .expect("a maps list");
        assert_eq!(maps.len(), 4, "four maps walked: see walk.json");
        for (i, map) in maps.iter().enumerate() {
            let solved: Vec<u64> = map["quests_solved"]
                .as_array()
                .map(|a| a.iter().filter_map(|q| q.as_u64()).collect())
                .unwrap_or_default();
            assert!(
                solved.contains(&u64::from(quests[i])),
                "map {i}: quest {} not solved ({solved:?}); stalls {:?}",
                quests[i],
                map["stalls"]
            );
            assert_eq!(
                map["assists"].as_object().map_or(0, |a| a.len()),
                0,
                "map {i} used an assist"
            );
        }
        assert_eq!(maps[3]["end"], "EndGame");
        assert_eq!(
            walk["route"],
            serde_json::json!([[901, 9101, 902], [902, 9102, 903], [903, 9103, 904]])
        );
    }

    /// Keep only the portals standing on `keep` (a test-side split/join; the Map tab deletes a
    /// portal with its own tool).
    fn keep_portals(map: &[u8], keep: &[(u16, u16)]) -> Vec<u8> {
        use sf_map::project::{self, EntityRecords};
        let doc = sf_map::MapDocument::parse(map).expect("parse");
        let mut split = project::split(&doc, map).expect("split");
        for chunk in &mut split.entities.chunks {
            if let EntityRecords::Portals(portals) = &mut chunk.body {
                portals.retain(|p| keep.contains(&(p.x, p.y)));
            }
        }
        project::join(&split).expect("join")
    }

    /// The quest editor's proof (round 70, `docs/spec/EDITOR-CAMPAIGN.md` 5): a two-map campaign
    /// whose one quest is made in the quest editor's model (two objectives - talk to the keeper,
    /// reach the lookout - and a reward) and whose portal is locked by the map progression's
    /// gate until the quest is solved. Then the game's side: the script host begins the quest,
    /// the gate stands closed, the walker solves both steps, the reward is paid, the gate opens
    /// and the portal takes the avatar to the second map.
    #[test]
    #[ignore = "heavy: builds a two-map campaign with the quest editor and plays it headless (minutes)"]
    fn a_quest_made_in_the_quest_editor_runs_and_opens_the_next_map() {
        use crate::campaign::chain::Chain;
        use crate::campaign::progress::{self, Lock, Progression};
        use crate::campaign::quest::{self, Goal, Objective, Reward};
        use crate::catalog::Kind;

        let (Some(out), Some(corpus), Some(install)) = (
            env_dir("ED_CAMPAIGN_OUT"),
            env_dir("SPELLFORCE_CORPUS"),
            env_dir("SPELLFORCE_INSTALL"),
        ) else {
            return;
        };
        const QMOD: &str = "keepers-gate";
        const QFOLDER: &str = "KeepersGate";
        const P: [u32; 2] = [911, 912];
        const PORTAL: u16 = 9201;
        const KEEPER: u16 = 63001;
        let root = out.join("quest-proof");
        clean(&root);
        let mod_dir = root.join("mod");
        let mut report = Vec::<String>::new();
        let project_file = mod_dir.join(format!("{QMOD}.sfedit"));
        let mut project = crate::project::Project::new();
        project.mod_id = QMOD.into();
        project.display_name = "The Keeper's Gate".into();
        project.version = "0.1.0".into();
        project.save(&project_file).expect("project");

        // --- Map tab: map 1 is Liannon with its gated Eloni portal; a keeper stands near the start.
        let src1 = corpus.join("map/campaign/001_liannon.map");
        let mut map = OpenMap::open(&src1).expect("open");
        let doc = map.document().clone();
        let start = doc
            .views
            .start_points
            .first()
            .map(|s| (s.w0, s.w1))
            .expect("start");
        let npc_unit = doc
            .views
            .objects
            .iter()
            .find(|o| o.w4 != 0 && !o.is_loader_skipped())
            .or_else(|| doc.views.objects.first())
            .expect("a unit")
            .unit_id();
        let cells = reachable(&doc, start);
        let keeper_cell = cells
            .iter()
            .find(|(_, d)| *d >= 6)
            .map(|(c, _)| *c)
            .expect("keeper cell");
        // The lookout: a cell the game's own grid (object footprints included) lets the avatar
        // stand on, in the start's walk sector.
        let lookout = {
            let plain = sf_walk::Catalogs::load(&install, &corpus).expect("plain catalogs");
            let (world, _) = plain.build_world(&src1).expect("world");
            let s = sf_game::Cell::new(start.0, start.1);
            let home = world
                .grid
                .sector(world.free_standing_near(s, 0, 4).unwrap_or(s));
            cells
                .iter()
                .filter(|(c, d)| *d >= 16 && *c != keeper_cell)
                .map(|(c, _)| *c)
                .find(|c| {
                    let cell = sf_game::Cell::new(c.0, c.1);
                    (-1i32..=1).all(|dx| {
                        (-1i32..=1).all(|dy| {
                            let x = u16::try_from(i32::from(c.0) + dx).unwrap_or(0);
                            let y = u16::try_from(i32::from(c.1) + dy).unwrap_or(0);
                            let n = sf_game::Cell::new(x, y);
                            world.grid.passable(n) && world.grid.sector(n) == home
                        })
                    }) && world.grid.sector(cell) == home
                })
                .expect("lookout")
        };
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(place.place_pick(
            &mut map,
            &Pick::new(Family::Unit, npc_unit, "Keeper"),
            keeper_cell
        ));
        place.sync(&mut map);
        if map.stored_minimap().is_none() {
            let colours = crate::terrain::minimap::fallback_colours(map.document(), None);
            map.regenerate_minimap(&colours);
        }
        let save1 = mod_dir.join("map").join(QFOLDER).join("k1_Gate.map");
        map.save_to(&save1).expect("save");
        let mut bytes = std::fs::read(&save1).expect("read");
        bytes = link::set_unit_npc(&bytes, keeper_cell, KEEPER).expect("keeper id");
        let gate = link::objects_of(&bytes)
            .expect("objects")
            .into_iter()
            .find(|o| o.script == 3132)
            .expect("Liannon's Eloni gate (script 3132)");
        let portal_cell = link::portals_of(&bytes)
            .expect("portals")
            .into_iter()
            .map(|(c, _)| c)
            .min_by_key(|c| c.0.abs_diff(gate.cell.0).max(c.1.abs_diff(gate.cell.1)))
            .expect("a portal");
        bytes = keep_portals(&bytes, &[portal_cell]);
        bytes = link::set_portal_id(&bytes, portal_cell, PORTAL).expect("portal id");
        std::fs::write(&save1, &bytes).expect("write");
        report.push(format!(
            "map 1: start {start:?}, keeper {keeper_cell:?}, lookout {lookout:?}, gate {:?} type {}, portal {portal_cell:?}",
            gate.cell, gate.object
        ));
        // Map 2: Winterdeep without its portals.
        let src2 = std::fs::read(corpus.join("map/campaign2/P107_Winterdeep.map")).expect("map 2");
        let bytes2 = keep_portals(&src2, &[]);
        let arrival = sf_map::MapDocument::parse(&bytes2)
            .expect("parse")
            .views
            .start_points
            .first()
            .map(|s| (s.w0, s.w1))
            .expect("arrival");
        let save2 = mod_dir.join("map").join(QFOLDER).join("k2_Beyond.map");
        std::fs::write(&save2, &bytes2).expect("write map 2");
        project.add_content(format!("map/{QFOLDER}/k1_Gate.map"), "map");
        project.add_content(format!("map/{QFOLDER}/k2_Beyond.map"), "map");
        project.save(&project_file).expect("project");

        // --- Campaign tab: the chain rows.
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        ChainStart {
            campaign: QFOLDER.into(),
            platform: P[0],
            stem: "k1_Gate".into(),
        }
        .write(&data, &mod_dir)
        .expect("start row");
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        ChainAdd {
            campaign: QFOLDER.into(),
            platform: P[1],
            stem: "k2_Beyond".into(),
            from_platform: P[0],
            portal_id: PORTAL,
            arrival,
        }
        .write(&data, &mod_dir)
        .expect("chain add");

        // --- Campaign tab > Quest editor: one quest, two objectives, a reward.
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        let mut book = quest::load_book(&data, P[0]);
        assert!(book.quests.is_empty(), "a new map has no quests");
        let previous = book.clone();
        let table: std::collections::BTreeSet<u32> = data.quests.keys().copied().collect();
        let q = book.add_quest(&table, "The Keeper's Gate");
        if let Some(quest) = book.quest_mut(q) {
            quest.description = "The keeper holds the gate to the north. Earn his trust.".into();
            quest.main = true;
            quest.objectives = vec![
                Objective {
                    text: "Speak to the keeper".into(),
                    goal: Goal::TalkTo {
                        npc: u32::from(KEEPER),
                        line: "None pass the gate unless they have seen the land. Will you look?"
                            .into(),
                        answer: "I will climb to the lookout.".into(),
                    },
                    text_id: 0,
                    line_id: 0,
                    answer_id: 0,
                },
                Objective {
                    text: "Climb to the lookout".into(),
                    goal: Goal::Reach {
                        x: lookout.0,
                        y: lookout.1,
                        range: 4,
                    },
                    text_id: 0,
                    line_id: 0,
                    answer_id: 0,
                },
            ];
            quest.reward = Reward {
                xp: 250,
                items: Vec::new(),
                gold: 0,
                silver: 3,
                copper: 0,
            };
        }
        let items = data
            .catalog
            .entries(Kind::Items)
            .iter()
            .map(|e| e.id)
            .collect();
        let facts = quest::map_facts(data.map_path(P[0]).as_deref(), items);
        assert!(
            facts.npcs.contains_key(&u32::from(KEEPER)),
            "the keeper is a character of the map"
        );
        let written = quest::write_book(&data, &mut book, &previous, &facts).expect("write quests");
        report.push(format!(
            "quest {q}: {} file{}, {} text{}",
            written.files.len(),
            crate::ui::widgets::plural_suffix(written.files.len()),
            written.texts,
            crate::ui::widgets::plural_suffix(written.texts)
        ));
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        assert_eq!(
            quest::load_book(&data, P[0]),
            book,
            "the book reads back from the mod"
        );
        for (id, parent) in [(q, 0), (q + 1, q), (q + 2, q)] {
            assert_eq!(
                data.quests.get(&id).map(|d| d.parent),
                Some(parent),
                "table 2061 row {id}"
            );
        }
        assert_eq!(
            data.quest_title(q, data.display_language()),
            "The Keeper's Gate"
        );

        // --- Campaign tab > Map progression: the portal opens when the quest is solved.
        let lock = progress::write_lock(&data, P[0], portal_cell, &Lock { quest: q, level: 0 })
            .expect("lock");
        assert_eq!(lock.script_id, 3132, "the map's own gate is taken");
        assert!(!lock.placed);
        let data = CampaignData::load(&install, Some(&mod_dir)).expect("data");
        let mut chain = Chain::build(&data, QFOLDER);
        chain.read_all(&data);
        let progression = Progression::build(&data, &chain);
        let known: std::collections::BTreeSet<u32> = data.quests.keys().copied().collect();
        let problems = progression.check(&data, &known);
        report.push(format!("progression problems: {problems:?}"));
        assert!(problems.iter().all(|p| !p.error), "{problems:?}");
        assert_eq!(progression.reachable().len(), 2);
        let link = progression
            .links
            .iter()
            .find(|l| l.portal_id == PORTAL)
            .expect("the link");
        assert_eq!(
            link.gate.as_ref().and_then(|g| g.lock.clone()),
            Some(Lock { quest: q, level: 0 })
        );
        // The gate check on the game's walk grid: Liannon's keep, closed, cuts the start off the
        // portal; the same doorway with the open type stamped leaks, next to the gate.
        assert_eq!(link.gate.as_ref().and_then(|g| g.leak.clone()), None);
        let doc1 = sf_map::MapDocument::parse(&std::fs::read(&save1).expect("map 1")).expect("doc");
        let keep = progress::gate_named("PortalKeep").expect("keep");
        let ajar = progress::GateType {
            closed: keep.open,
            ..keep
        };
        let leak = progress::gate_leak(
            &doc1,
            &data.footprints,
            gate.cell,
            ajar,
            portal_cell,
            &[start],
        )
        .expect("grid")
        .expect("an open gate leaks");
        report.push(format!("open gate: leak cells {leak:?}"));
        assert!(leak
            .iter()
            .any(|c| c.0.abs_diff(gate.cell.0).max(c.1.abs_diff(gate.cell.1)) <= 6));

        // --- Mod settings: manifest, check, export, install.
        Manifest {
            name: "The Keeper's Gate".into(),
            author: "OpenForce editor proof".into(),
            description: "A quest made in the quest editor opens the way.".into(),
            campaign_folder: QFOLDER.into(),
            start_map: "k1_Gate".into(),
            avatar_type: None,
        }
        .write(&mod_dir)
        .expect("manifest");
        let checked = crate::package::steps::check_project(&mod_dir, Some(&install));
        report.push(format!("check: {}", checked.summary()));
        assert!(
            !checked.report.blocks_export(),
            "the check blocks the export"
        );
        let package =
            crate::package::steps::export_project(&mod_dir, &root.join("export")).expect("export");
        let mods = root.join("mods-root");
        let installed = crate::package::install::install(&package, &mods).expect("install");
        let set = sf_mod::ModSet::resolve(&mods);
        let database = set
            .load_database(&install.join("data").join("GameData.cff"))
            .expect("merged database");
        let cat = sf_walk::Catalogs::load_with(
            &install,
            &corpus,
            Some(database),
            Some(installed.path.clone()),
        )
        .expect("catalogs");

        // --- The game's script host, headless: the quest begins and the gate is closed.
        let map_file = cat.map_of(P[0]).expect("map of 911");
        let (mut world, doc) = cat.build_world(&map_file).expect("world");
        let avatar = cat.place_new_avatar(&mut world, &doc).expect("avatar");
        let mut run = sf_walk::MapRun::start(
            &cat,
            map_file,
            world,
            avatar,
            None,
            sf_walk::StartConfig {
                assists: sf_walk::Assists::default(),
                chests: Vec::new(),
                honest: false,
            },
        )
        .expect("run");
        for _ in 0..40 {
            run.tick();
        }
        let gate_kind = |run: &sf_walk::MapRun| {
            run.world
                .map_objects
                .iter()
                .find(|o| (o.cell.x, o.cell.y) == gate.cell)
                .map(|o| o.kind)
        };
        let quests = run.quests();
        report.push(format!(
            "after 40 ticks: quests {quests:?}, gate {:?}",
            gate_kind(&run)
        ));
        assert_eq!(quests.get(&q), Some(&3), "the quest is active");
        assert_eq!(quests.get(&(q + 1)), Some(&3), "its first step is active");
        assert_eq!(quests.get(&(q + 2)).copied().unwrap_or(0), 0);
        assert_eq!(gate_kind(&run), Some(2013), "the gate stands closed");
        let sector = |run: &sf_walk::MapRun, cell: (u16, u16)| {
            let c = sf_game::Cell::new(cell.0, cell.1);
            let near = run.world.free_standing_near(c, 0, 4).unwrap_or(c);
            run.world.grid.sector(near)
        };
        let avatar_cell = |run: &sf_walk::MapRun| {
            run.world
                .figure(run.avatar)
                .map(|f| (f.cell.x, f.cell.y))
                .expect("avatar")
        };
        let locked = sector(&run, avatar_cell(&run)) != sector(&run, portal_cell);
        report.push(format!(
            "closed gate: the portal is {} from the avatar",
            if locked { "cut off" } else { "still reachable" }
        ));
        assert!(locked, "the closed gate cuts the portal off");
        let xp_before = run.api.experience();
        let end = run.play(40_000);
        let quests = run.quests();
        report.push(format!(
            "after play: end {:?}, quests {quests:?}, gate {:?}, xp {} -> {}, stalls {:?}",
            match &end {
                sf_walk::MapEnd::Portal(c) => format!("portal {:?}", c),
                sf_walk::MapEnd::EndGame => "end game".into(),
                sf_walk::MapEnd::Exhausted => "exhausted".into(),
                sf_walk::MapEnd::Budget => "budget".into(),
            },
            gate_kind(&run),
            xp_before,
            run.api.experience(),
            run.stalls
        ));
        report.push(format!(
            "run: {}\nlog: {:?}",
            serde_json::to_string_pretty(&run.report()).expect("json"),
            run.log.iter().rev().take(30).collect::<Vec<_>>()
        ));
        std::fs::write(root.join("report.txt"), report.join("\n")).expect("report");
        for id in [q, q + 1, q + 2] {
            assert_eq!(quests.get(&id), Some(&4), "quest {id} solved");
        }
        assert_eq!(gate_kind(&run), Some(2024), "the gate opened");
        assert!(
            run.api.experience() >= xp_before + 250,
            "the reward's 250 XP were paid"
        );
        assert_eq!(
            sector(&run, avatar_cell(&run)),
            sector(&run, portal_cell),
            "the open gate lets the avatar reach the portal"
        );

        // --- The walk: the portal takes the avatar to the second map.
        let walk = sf_walk::walk(&cat, P[0], 40_000, 2, sf_walk::Assists::default()).expect("walk");
        std::fs::write(
            root.join("walk.json"),
            serde_json::to_string_pretty(&walk).expect("json"),
        )
        .expect("walk.json");
        assert_eq!(walk["route"], serde_json::json!([[911, 9201, 912]]));
        let first = &walk["maps"][0];
        assert_eq!(
            first["assists"].as_object().map_or(0, |a| a.len()),
            0,
            "no assist used"
        );
    }

    /// Diagnostic: step platform `ED_DIAG_PLATFORM` of the installed proof campaign and print the
    /// scripted figures' state, so a stall can be read off (run after the main proof).
    #[test]
    #[ignore = "diagnostic: needs the proof's output"]
    fn diagnose_a_platform() {
        let (Some(out), Some(corpus), Some(install)) = (
            env_dir("ED_CAMPAIGN_OUT"),
            env_dir("SPELLFORCE_CORPUS"),
            env_dir("SPELLFORCE_INSTALL"),
        ) else {
            return;
        };
        let root = out.join("proof");
        let index: usize = std::env::var("ED_DIAG_INDEX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let set = sf_mod::ModSet::resolve(&root.join("mods-root"));
        let database = set
            .load_database(&install.join("data").join("GameData.cff"))
            .expect("database");
        let cat = sf_walk::Catalogs::load_with(
            &install,
            &corpus,
            Some(database),
            Some(root.join("mods-root").join(format!("{MOD_ID}.ofpak"))),
        )
        .expect("catalogs");
        let map = cat.map_of(PLATFORMS[index]).expect("map");
        let (mut world, doc) = cat.build_world(&map).expect("world");
        let avatar = cat.place_new_avatar(&mut world, &doc).expect("avatar");
        let mut run = sf_walk::MapRun::start(
            &cat,
            map,
            world,
            avatar,
            None,
            sf_walk::StartConfig {
                assists: sf_walk::Assists::default(),
                chests: Vec::new(),
                honest: false,
            },
        )
        .expect("run");
        let mut lines = Vec::new();
        let shown = CampaignData::load(&install, Some(&root.join("mod"))).expect("data");
        lines.push(format!(
            "campaign data: {} platforms, folders {:?}, notes {:?}",
            shown.platforms.len(),
            shown.campaigns,
            shown.notes
        ));
        let mut said = std::collections::BTreeSet::new();
        for tick in 0..400u32 {
            run.tick();
            if let Some(line) = &run.api.cutscene().line {
                said.insert(format!("{} says {:?} ({})", line.npc, line.text, line.tag));
            }
            if tick % 20 == 0 {
                let state = |npc: u16| {
                    run.world
                        .find_npc(u32::from(npc))
                        .and_then(|s| run.world.figure(s))
                        .map_or("none".to_string(), |f| {
                            format!("flags {:#x} cell {:?}", f.flags, f.cell)
                        })
                };
                lines.push(format!(
                    "tick {tick}: talker {} | target {} | quests {:?} | fired {}",
                    state(TALKER[index]),
                    if TARGET[index] == 0 {
                        "-".into()
                    } else {
                        state(TARGET[index])
                    },
                    run.api
                        .quest_rows()
                        .iter()
                        .map(|r| (r.quest, r.state))
                        .collect::<Vec<_>>(),
                    run.api.fired().len()
                ));
            }
        }
        lines.push(format!("cutscene lines seen: {said:?}"));
        std::fs::write(root.join(format!("diag-{index}.txt")), lines.join("\n")).expect("diag");
    }
}
