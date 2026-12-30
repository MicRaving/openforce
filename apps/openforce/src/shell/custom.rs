// SPDX-License-Identifier: GPL-3.0-or-later
//! The Custom Campaigns screen (MOD-02-16 .. MOD-02-26): the list of the SFSF-format campaigns
//! found on disk, its input and image, and the start of one campaign. A start goes through the
//! campaign's pre-game screen (the hero step), uses the campaign's starter kit, plays its intro
//! when the manifest names one, and keeps its saves in its own folder.

use super::*;
use sf_game::rts::PlanKit;
use sf_mod::CampaignEntry;
use sf_scriptapi::files::ScriptFiles;
use sf_ui::custom::{CampaignRow, CustomCampaigns, CustomCampaignsAction};

/// The Custom Campaigns screen and the campaigns it lists.
pub(super) struct CustomUi {
    pub(super) screen: CustomCampaigns,
    /// The registered campaigns, in the list's order (one row each).
    pub(super) entries: Vec<CampaignEntry>,
    /// The installed overhauls: one row each after the campaigns (MOD-02-39).
    pub(super) variants: Vec<sf_mod::Variant>,
}

/// The folders the campaigns are looked for in (see [`Shell::custom_sources`]).
#[derive(Clone)]
pub(super) struct CustomSources {
    pub(super) install: PathBuf,
    pub(super) extra: Vec<PathBuf>,
    pub(super) map_roots: Vec<PathBuf>,
}

/// One discovery and one built screen: what the warmer hands over (`WarmRequest::Custom`).
pub(super) struct CustomBuild {
    pub(super) screen: CustomCampaigns,
    pub(super) entries: Vec<CampaignEntry>,
    pub(super) variants: Vec<sf_mod::Variant>,
    /// Rejected manifests, as `file: reasons` lines, shown at the foot of the list.
    pub(super) rejected: Vec<String>,
}

/// The list built ahead; its tree holds the picture at `view`'s size when the worker drew it.
pub(super) struct WarmCustom {
    pub(super) entries: Vec<CampaignEntry>,
    pub(super) variants: Vec<sf_mod::Variant>,
    pub(super) rejected: Vec<String>,
    pub(super) screen: CustomCampaigns,
    pub(super) view: Viewport,
}

/// Discover the campaigns and build the screen over the install's art. Pure reads of the
/// folders and the loader, so the warmer can run it (J6).
pub(super) fn build_custom(loader: &mut AssetLoader, src: &CustomSources) -> R<CustomBuild> {
    // A pack in the mods folder that carries `campaign.json` is the mod and the campaign at once.
    // Pack campaign files live in `<mods root>/mods/<id>.ofpak` (or at the root itself).
    let mods_root = sf_mod::mods_root(&src.install);
    let pack_dirs = [mods_root.clone(), mods_root.join("mods")];
    let mods = sf_mod::ModSet::resolve(&mods_root);
    let mod_dirs = mods.sfsf_campaign_roots();
    let list = sf_mod::discover_campaigns_with_mods(
        &src.install,
        &src.extra,
        &pack_dirs,
        &mod_dirs,
        &src.map_roots,
    );
    let rejected: Vec<String> = list
        .skipped
        .iter()
        .map(|s| {
            let file = s.manifest.file_name().map_or_else(
                || s.manifest.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            format!("{file}: {}", s.reasons.join("; "))
        })
        .collect();
    // The overhauls (MOD-02-32): one row each after the campaigns, titled from their manifest.
    let scan = sf_mod::variant::list(&sf_mod::mods_root(&src.install));
    let mut rejected = rejected;
    for note in &scan.notes {
        eprintln!("spellforce: note: overhaul: {note}");
        rejected.push(format!("overhaul: {note}"));
    }
    let mut rows: Vec<CampaignRow> = list
        .campaigns
        .iter()
        .map(|c| CampaignRow {
            name: c.def.name.clone(),
            author: c.def.author.clone(),
            description: c.def.description.clone(),
            legacy: false,
        })
        .collect();
    rows.extend(scan.variants.iter().map(|v| {
        let mut description = if v.legacy {
            // A mod of the original's layout: the banner first, then what it is (MOD-02-55).
            format!(
                "{}\n\nGame variant (overhaul) {} from the original's files.\n{}",
                sf_ui::custom::legacy_banner(&v.title),
                v.version,
                v.description
            )
        } else {
            format!(
                "Game variant (overhaul) {}. Its data, maps and scripts replace the original's for \
                 this game; its saves are kept apart.\n{}",
                v.version, v.description
            )
        };
        // Another source of the same id is not mounted (MOD-02-52): a neutral line beside the
        // winner, never the red "not registered" list, which is for real errors.
        let mods_root = sf_mod::mods_root(&src.install);
        for loser in &v.shadowed {
            let path = loser.strip_prefix(&mods_root).unwrap_or(loser);
            let shown = path.to_string_lossy().replace('/', "\\");
            let unconverted = !loser.join(sf_mod::MANIFEST_NAME).is_file();
            let line = if unconverted && !v.legacy {
                sf_ui::own_text::tr_with(sf_ui::custom::SHADOWED_LEGACY, &shown)
            } else {
                sf_ui::own_text::tr_with(sf_ui::custom::SHADOWED_OTHER, &shown)
            };
            eprintln!("spellforce: note: overhaul \"{}\": {line}", v.id);
            description.push('\n');
            description.push_str(&line);
        }
        CampaignRow {
            name: v.title.clone(),
            author: v.author.clone(),
            description,
            legacy: v.legacy,
        }
    }));
    let screen = CustomCampaigns::build(loader, &rows, &rejected)?;
    Ok(CustomBuild {
        screen,
        entries: list.campaigns,
        variants: scan.variants,
        rejected,
    })
}

/// The prefix of the custom campaign's session identity in the mod ids a world (and its save)
/// records: `campaign:<campaign_folder>` (SAV-10, MOD-02-35). A mark, not a module.
pub(super) const CAMPAIGN_MARK: &str = "campaign:";

/// The starter kit a custom campaign names, as read: the **whole** preset SFSF loads
/// (`startGame_helper` reads the file through `load_character_preset` `0x0018FC90`, whose reader
/// `0x0059F930` fills the avatar's equipment, spell book, memorized spells and rune board, and
/// the plan board). Round 25 applies every block, not only `[Plans]`/`[Creo][Runeboard]`
/// (SAV-10, MOD-02-24).
#[derive(Clone, Debug)]
pub(super) struct CustomKit {
    pub(super) plans: PlanKit,
    pub(super) starter: sf_game::avatar::StarterKit,
}

/// The custom campaign being played.
#[derive(Clone, Debug)]
pub(super) struct CustomStart {
    /// The campaign's name, for the probes and the notes.
    pub(super) name: String,
    /// Where the campaign's own files sit: overlaid read-only on the install (MOD-02-20).
    pub(super) payload_root: PathBuf,
    /// The campaign's folder name under OpenForce's save root (`save\<folder>\`, MOD-02-14).
    pub(super) save_folder: String,
    /// The avatar type the campaign claims (its `avatar_type`, else `8 + index`; MOD-02-11).
    pub(super) avatar_type: i16,
    /// The campaign's `campaign_name_id` (a UI string id): the save list's header names the
    /// campaign through it, and the manifest's `name` stands in when it is unset or the table
    /// holds no text there (`MOD-02-43`).
    pub(super) title_id: Option<u16>,
    /// The intro movie's stem (`videos\<stem>.bik`), when the manifest names one (ours).
    pub(super) intro: Option<String>,
    /// The campaign's starter kit; `None` keeps the Order's default kit.
    pub(super) kit: Option<CustomKit>,
    /// Where the kit came from: `overlay`, `paks`, or `default` (no kit named, or not found).
    pub(super) kit_source: &'static str,
}

/// Read the starter kit a campaign names (MOD-02-24). SFSF's `startGame_helper` loads
/// `figure_template\starterkit\<starterkit>` when it exists in the engine's files, which are the
/// paks plus the loose files (its `checkFileExists`); the campaign's overlay is one of those
/// files, so it is read first and the install's paks are the fallback. A missing kit falls back
/// to the default kit, as SFSF does (`SK_ALL.des`). Returns the kit, its source and a note.
fn resolve_kit(
    install: &Path,
    payload: &Path,
    name: &str,
) -> (Option<CustomKit>, &'static str, String) {
    if name.is_empty() {
        return (None, "default", String::new());
    }
    let mount_payload = |vfs: &mut sf_io::vfs::Vfs| {
        if let Err(e) = sf_mod::mount_payload(vfs, payload) {
            eprintln!(
                "spellforce: note: the campaign payload {} is not mounted: {e}",
                payload.display()
            );
        }
    };
    let files = match ScriptFiles::open_mounted(install, &mount_payload, None) {
        Ok(files) => files,
        Err(e) => return (None, "default", format!("starter kit \"{name}\": {e}")),
    };
    let overlay_file = format!("figure_template/starterkit/{name}");
    let bytes = [
        format!("figure_template/starterkit/{name}"),
        format!("figure_templates/starterkit/{name}"),
    ]
    .iter()
    .find_map(|path| files.read(path));
    let Some(bytes) = bytes else {
        return (
            None,
            "default",
            format!(
                "starter kit \"{name}\" is not in the campaign or the install: the default kit"
            ),
        );
    };
    let Ok(doc) = sf_assets::DesDocument::parse(&bytes) else {
        return (
            None,
            "default",
            format!("starter kit \"{name}\" is not a readable kit: the default kit"),
        );
    };
    let source = if sf_mod::payload_has(payload, &overlay_file) {
        "overlay"
    } else {
        "paks"
    };
    let kit = CustomKit {
        plans: PlanKit::from_des(&doc),
        starter: sf_game::avatar::StarterKit::from_des(&doc),
    };
    (Some(kit), source, String::new())
}

/// The game variant (overhaul) being played (MOD-02-33).
#[derive(Clone, Debug)]
pub(super) struct VariantStart {
    pub(super) id: String,
    pub(super) title: String,
    /// The variant's version: a save of another version of the same id warns when it loads
    /// (MOD-02-53).
    pub(super) version: String,
    /// Started from the menu (it ends back at the menu); not fixed by `OPENFORCE_VARIANT`.
    pub(super) from_menu: bool,
}

impl Shell {
    /// The game variant being played, for the scenario probes (`null`: the original game).
    pub(crate) fn variant_probe(&self) -> serde_json::Value {
        match self.variant.as_ref() {
            Some(v) => serde_json::json!({
                "id": v.id,
                "title": v.title,
                "version": v.version,
                "legacy": sf_mod::variant::find(&sf_mod::mods_root(&self.options.install), &v.id)
                    .is_some_and(|found| found.legacy),
                "save_dir": self.save_dir().map(|d| d.display().to_string()).unwrap_or_default(),
            }),
            None => serde_json::Value::Null,
        }
    }

    /// Start the overhaul at `index` of the variants (MOD-02-33): its database and files become
    /// the session's, then the Order's pre-game flow runs with the variant's save folder.
    fn start_variant(&mut self, index: usize) {
        let Some(found) = self
            .custom_ui
            .as_ref()
            .and_then(|ui| ui.variants.get(index))
            .cloned()
        else {
            return;
        };
        // The variant's data: the catalogues are read again over its layers, and the original's
        // are kept for the main menu (what the data holds that this build cannot read is said
        // in the log, MOD-02-35).
        sf_mod::variant::set_active(Some(&found.id));
        if !self.swap_session_boot(&format!("overhaul \"{}\"", found.id)) {
            sf_mod::variant::set_active(None);
            return;
        }
        self.variant = Some(VariantStart {
            id: found.id.clone(),
            title: found.title.clone(),
            version: found.version.clone(),
            from_menu: true,
        });
        // The tuning (the mod ids and the hash a save records) now names the variant.
        self.load_tuning();
        self.custom_ui = None;
        self.custom = None;
        self.note(format!(
            "menu: game variant \"{}\" ({}) starts; saves go to {}",
            found.title,
            found.id,
            self.save_dir()
                .map_or_else(|e| format!("(no folder: {e})"), |d| d.display().to_string())
        ));
        self.game_type = GameType::OrderOfDawn;
        self.sotp_side = false;
        self.sotp_template = None;
        self.imported = false;
        self.tutorial = false;
        self.options.load = None;
        self.options.map = self.launch_map.clone();
        self.options.hero_at = self.launch_hero_at;
        if let Err(e) = self.open_pregame() {
            self.note(format!("cannot open the pre-game screen: {e}"));
        }
    }

    /// A run that starts in a variant (`OPENFORCE_VARIANT`, a headless or scenario run) plays it
    /// from the first menu: its catalogues are the boot's own. An id nothing installed answers
    /// to is dropped with a note, so the original runs and its saves stay the original's.
    pub(super) fn adopt_env_variant(&mut self) {
        let Some(id) = sf_mod::variant::active_id() else {
            return;
        };
        match sf_mod::variant::find(&sf_mod::mods_root(&self.options.install), &id) {
            Some(found) => {
                self.note(format!(
                    "game variant \"{}\" ({id}) is the session's, from {}",
                    found.title,
                    sf_mod::variant::VARIANT_ENV
                ));
                self.variant = Some(VariantStart {
                    id,
                    title: found.title,
                    version: found.version,
                    from_menu: false,
                });
            }
            None => {
                self.note(format!(
                    "game variant \"{id}\" is not installed: the original game runs"
                ));
                sf_mod::variant::set_active(None);
            }
        }
    }

    /// Back at the main menu the variant is over: the original's data and saves return
    /// (MOD-02-33). A no-op when none is running.
    pub(super) fn leave_variant(&mut self) {
        let campaign = sf_mod::variant::campaign_payload();
        let menu_variant = self.variant.as_ref().is_some_and(|v| v.from_menu);
        // A custom campaign without converted overrides mounts no layer, but its id is in the mod
        // list (`start_custom`); back at the menu the list is the install's mods again.
        let campaign_mark = self
            .tuning_mods
            .iter()
            .any(|m| m.starts_with(CAMPAIGN_MARK));
        if campaign.is_none() && !menu_variant && !campaign_mark {
            // Nothing the menu started is running (a variant the environment fixed stays for the
            // whole process).
            return;
        }
        sf_mod::variant::set_campaign_payload(None);
        if menu_variant {
            self.variant = None;
            sf_mod::variant::set_active(None);
        }
        if let Some(boot) = self.stashed_boot.take() {
            self.boot = Some(boot);
        }
        // The textures, HD models and audio are the original's (and the enabled mods') again:
        // the layers are re-read, and the sound system is rebuilt over them by the menu.
        sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install)).register_asset_layers();
        self.sound = None;
        self.load_tuning();
        self.note(format!(
            "menu: the session's layers are unmounted ({}{}); the original game's data is back",
            if menu_variant { "game variant" } else { "" },
            if campaign.is_some() {
                " campaign overrides"
            } else {
                ""
            },
        ));
    }

    /// Read the catalogues again over the session's layers (the variant's and the campaign's
    /// `.ofpak` files, MOD-02-33, -40) and keep the original's for the menu. `false`: the layers
    /// do not load (the log says why) and the boot data is as it was.
    fn swap_session_boot(&mut self, what: &str) -> bool {
        let install = self.options.install.clone();
        let catalogs = match Catalogs::load(Some(&install)) {
            Ok(catalogs) => catalogs,
            Err(e) => {
                self.note(format!("{what} does not start: {e}"));
                return false;
            }
        };
        for note in &catalogs.notes {
            self.note(format!("note: {note}"));
        }
        if let Some(db) = catalogs.database.as_deref() {
            for line in sf_mod::variant::report_of(db).lines() {
                self.note(format!("{what}: {line}"));
            }
        }
        let strings = match &catalogs.database {
            Some(db) => UiStrings::from_database(db, sf_data::language::text_language()),
            None => UiStrings::default(),
        };
        let boot = Boot {
            catalogs,
            strings,
            addons: AddOns::detect(&install),
        };
        if self.stashed_boot.is_none() {
            self.stashed_boot = self.boot.take();
        }
        self.boot = Some(boot);
        // The session's audio: the sound system is rebuilt over the layers the load registered.
        if self.sound.is_some() {
            self.sound = None;
            if self.options.audio != AudioMode::Off {
                self.sound = self.start_sound();
                self.lang.speech_applied = None;
                self.apply_sound_settings();
            }
        }
        true
    }

    /// The Custom Campaigns screen, while it is up (the scenario probe reads its buttons).
    pub(crate) fn custom_screen(&self) -> Option<&CustomCampaigns> {
        self.custom_ui.as_ref().map(|ui| &ui.screen)
    }

    /// The custom campaign being played, for the scenario probes (`null` when none is).
    pub(crate) fn custom_probe(&self) -> Option<serde_json::Value> {
        let c = self.custom.as_ref()?;
        let kit_plans: usize = c.kit.as_ref().map_or(0, |k| {
            k.plans
                .buildings
                .iter()
                .chain(k.plans.units.iter())
                .map(|(_, items)| items.len())
                .sum()
        });
        Some(serde_json::json!({
            "name": c.name,
            "title": self.pregame_title_text(),
            "kit": c.kit_source,
            "kit_plans": kit_plans,
            "intro": c.intro,
            "avatar_type": c.avatar_type,
            "save_folder": c.save_folder,
        }))
    }

    /// Where the campaigns are looked for: the install, the extra folders (the scenario's and
    /// `Documents\OpenForce\campaigns`) and the map roots. Read once when the warmer starts.
    pub(super) fn custom_sources(&self) -> CustomSources {
        let mut extra: Vec<PathBuf> = self.options.campaign_dir.iter().cloned().collect();
        if let Some(dir) = sf_mod::default_openforce_dir() {
            if !extra.contains(&dir) {
                extra.push(dir);
            }
        }
        // A legacy campaign folder (the original's layout with a campaign.json, MOD-02-50) is
        // scanned like a campaigns folder: its stripped root holds the manifest.
        for legacy in
            sf_mod::legacy::scan(&sf_mod::mods_root(&self.options.install).join("mods")).mods
        {
            if legacy.kind == sf_mod::ModKind::Campaign && !extra.contains(&legacy.root) {
                extra.push(legacy.root);
            }
        }
        let mut map_roots: Vec<PathBuf> = match &self.options.corpus {
            Some(root) => vec![root.clone(), self.options.install.clone()],
            None => vec![self.options.install.clone()],
        };
        // The setup's game folder (its `map.ofpak`) when it is not the install itself.
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            if !map_roots.iter().any(|r| r == gamedata.root()) {
                map_roots.push(gamedata.root().to_path_buf());
            }
        }
        CustomSources {
            install: self.options.install.clone(),
            extra,
            map_roots,
        }
    }

    /// Open the screen (MOD-02-16). The list is built ahead by the warmer (`warm.rs`), so the
    /// click only installs it; without a warmer (the headless smoke) it is built in line.
    pub(super) fn open_custom_campaigns(&mut self) {
        if self.install_warm_custom() {
            return;
        }
        if self.warmer.is_some() {
            // Not built yet: the click waits for the worker (`resolve_pending_screens`).
            self.pending_custom = true;
            self.request_screen(super::warm::WarmRequest::Custom);
            self.note("menu: Custom Campaigns: the list is being built");
            return;
        }
        self.open_custom_in_line();
    }

    /// Build the list on the window thread (the no-warmer path).
    pub(super) fn open_custom_in_line(&mut self) {
        let src = self.custom_sources();
        let view = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1));
        let mut loader = self.asset_loader();
        match build_custom(&mut loader, &src) {
            Ok(built) => {
                self.warm_custom = Some(WarmCustom {
                    entries: built.entries,
                    variants: built.variants,
                    rejected: built.rejected,
                    screen: built.screen,
                    view,
                });
                self.install_warm_custom();
            }
            Err(e) => self.note(format!("cannot open the Custom Campaigns screen: {e}")),
        }
    }

    /// Install the warmed list as the open screen. Returns `false` when none is ready. The
    /// warmer is asked again, so the next open reads the folders afresh (a campaign added in
    /// the meantime then shows).
    pub(super) fn install_warm_custom(&mut self) -> bool {
        let Some(warm) = self.warm_custom.take() else {
            return false;
        };
        for line in &warm.rejected {
            self.note(format!("custom campaigns: not registered: {line}"));
        }
        self.note(format!(
            "menu: Custom Campaigns ({} found, {} not registered)",
            warm.entries.len(),
            warm.rejected.len()
        ));
        let mut screen = warm.screen;
        // The worker's picture stays the kept one when the window's fonts are the size it drew at.
        if let Some((_, fonts)) = self
            .ui_fonts
            .as_ref()
            .filter(|(height, _)| *height == warm.view.height)
        {
            screen.adopt(fonts, warm.view);
        }
        self.custom_ui = Some(CustomUi {
            screen,
            entries: warm.entries,
            variants: warm.variants,
        });
        self.request_screen(super::warm::WarmRequest::Custom);
        true
    }

    /// A press or a release on the screen: the list, the details, PLAY and Back.
    pub(super) fn custom_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut action = None;
        if let Some(ui) = self.custom_ui.as_mut() {
            // One route through the tree: the buttons pass no hover skin, so a move damages
            // nothing; a press or release only the button it touched (perf2-r39; UI-TREE-04).
            action = ui.screen.pointer(x, y, pressed);
        }
        match action {
            Some(CustomCampaignsAction::Select(index)) => {
                if let Some(ui) = self.custom_ui.as_mut() {
                    // The name, author and description change: only the detail panel repaints.
                    ui.screen.select(Some(index));
                }
            }
            Some(CustomCampaignsAction::Start) => {
                let chosen = self.custom_ui.as_ref().and_then(|ui| ui.screen.selected());
                if let Some(index) = chosen {
                    // Rows after the campaigns are the overhauls (MOD-02-39).
                    let campaigns = self.custom_ui.as_ref().map_or(0, |ui| ui.entries.len());
                    match index.checked_sub(campaigns) {
                        Some(variant) => self.start_variant(variant),
                        None => self.start_custom(index),
                    }
                }
            }
            Some(CustomCampaignsAction::GetMore) => {
                // MODREPO-01-150: the setup's browser opens at campaigns; the game keeps running.
                self.launch_setup(&["--browse", "--filter", "kind=campaign"]);
            }
            Some(CustomCampaignsAction::Back) => self.custom_ui = None,
            None => {}
        }
    }

    /// Start the campaign at `index` (MOD-02-21): its start map, its files, its kit, its intro
    /// and its save folder, then its pre-game screen, where the hero is chosen as in the campaign
    /// flow (MOD-02-12). Its intro plays after the hero, as the Order's does.
    fn start_custom(&mut self, index: usize) {
        let Some(entry) = self
            .custom_ui
            .as_ref()
            .and_then(|ui| ui.entries.get(index))
            .cloned()
        else {
            return;
        };
        let Some(map) = entry.resolve_map(&entry.def.start_map) else {
            self.note(format!(
                "custom campaign \"{}\": the start map \"{}\" is not on disk",
                entry.def.name, entry.def.start_map
            ));
            return;
        };
        let (kit, kit_source, kit_note) = resolve_kit(
            &self.options.install,
            &entry.payload_root,
            &entry.def.starterkit,
        );
        if !kit_note.is_empty() {
            self.note(kit_note);
        }
        // SFSF's default avatar type is `8 + index` (MOD-02-11); the index is the list's.
        let avatar_type = entry.def.avatar_type.unwrap_or_else(|| {
            sf_mod::AVATAR_TYPE_MIN.saturating_add(i16::try_from(index).unwrap_or(i16::MAX))
        });
        self.custom_ui = None;
        self.note(format!(
            "menu: custom campaign \"{}\" starts on {} (kit: {kit_source}, intro: {})",
            entry.def.name,
            map.display(),
            entry.def.intro_stem().unwrap_or("none")
        ));
        // The campaign's own converted overrides (`<folder>\overrides\*.ofpak`) mount for this
        // campaign only, and the catalogues are read over them (MOD-02-40).
        // A campaign imported as one package is its own layer (`<mods>\<id>.ofpak`).
        let has_layers = entry.payload_root.is_file()
            || !sf_mod::variant::override_paks(&entry.payload_root).is_empty();
        if entry.origin == sf_mod::CampaignOrigin::OpenForceFolder && has_layers {
            sf_mod::variant::set_campaign_payload(Some(&entry.payload_root));
            if !self.swap_session_boot(&format!("campaign \"{}\"", entry.def.name)) {
                sf_mod::variant::set_campaign_payload(None);
                return;
            }
            // The tuning (the entries and the hash a save records) now names the campaign.
            self.load_tuning();
        }
        self.custom = Some(CustomStart {
            name: entry.def.name.clone(),
            payload_root: entry.payload_root.clone(),
            save_folder: entry.def.campaign_folder.clone(),
            avatar_type,
            title_id: entry.def.campaign_name_id,
            intro: entry.def.intro_stem().map(str::to_string),
            kit,
            kit_source,
        });
        // The campaign is a **session identity** in the save's mod list (SAV-10, MOD-02-14's
        // second half): the folder keys the save file, and this entry names the campaign inside
        // it, so a save of one campaign loaded beside another is reported (the tuning record's
        // `mismatch`) instead of silently continuing in the wrong campaign. It is a mark, not a
        // module: no file of it is hashed for the mod-set hash.
        let mark = format!("{CAMPAIGN_MARK}{}", entry.def.campaign_folder);
        self.tuning_mods.retain(|m| !m.starts_with(CAMPAIGN_MARK));
        self.tuning_mods.insert(0, mark);
        // The new game is the Order's kind for the pre-game screen and the creation screen;
        // the custom campaign's own map, kit, intro and folder replace the Order's.
        self.game_type = GameType::OrderOfDawn;
        self.sotp_side = false;
        self.sotp_template = None;
        self.imported = false;
        self.tutorial = false;
        self.options.load = None;
        self.options.map = Some(map);
        if let Err(e) = self.open_pregame() {
            self.note(format!("cannot open the pre-game screen: {e}"));
        }
    }
}
