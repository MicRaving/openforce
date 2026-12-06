// SPDX-License-Identifier: GPL-3.0-or-later
//! Boot: find the install, mount the campaign's product, start or load a campaign and build the
//! stage of its map. All of this happens before the window opens (a loading screen is later work).

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use sf2_data::layers::LayerStack;
use sf2_map::Map;
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};
use sf2_render::stage::{MapStage, StageConfig};
use sf2_render::MapArt;
use sf2_save::campaign::{file_key, CampaignGame, Files};

use crate::text::Texts;

/// The seed of a run that names none.
pub const DEFAULT_SEED: u64 = 0x5F32_0001;

/// What a run is booted from.
#[derive(Debug, Clone)]
pub struct BootOptions {
    /// The install root of the campaign's product; without one the environment names it.
    pub install: Option<PathBuf>,
    /// The campaign to start. A campaign save to load names its own.
    pub campaign: Campaign,
    /// The random seed of a new campaign.
    pub seed: u64,
    /// A campaign save to load instead of starting a new campaign.
    pub load: Option<PathBuf>,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            install: None,
            campaign: Campaign::ShadowWars,
            seed: DEFAULT_SEED,
            load: None,
        }
    }
}

/// Why the game could not start or a world could not be drawn, in words for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootError(pub String);

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for BootError {}

fn words(e: impl fmt::Display) -> BootError {
    BootError(e.to_string())
}

/// The campaign a `--campaign` word names. Only the two campaigns whose first map is known.
#[must_use]
pub fn campaign_by_name(name: &str) -> Option<Campaign> {
    match name.to_ascii_lowercase().as_str() {
        "shadowwars" => Some(Campaign::ShadowWars),
        "dragonstorm" => Some(Campaign::DragonStorm),
        _ => None,
    }
}

/// The mounted product of a campaign and its database stack.
#[derive(Clone)]
pub struct Install {
    mount: Rc<ProductMount>,
    stack: Rc<LayerStack>,
}

impl fmt::Debug for Install {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Install")
            .field("root", &self.mount.root())
            .finish_non_exhaustive()
    }
}

impl Install {
    /// Mount the product `campaign` plays on: from `root` when given, else from the environment
    /// (`SPELLFORCE2_INSTALL` and its siblings).
    ///
    /// # Errors
    ///
    /// An install that is missing or cannot be mounted.
    pub fn open(root: Option<&Path>, campaign: Campaign) -> Result<Self, BootError> {
        let names = campaign.product().info().env_vars;
        let installs = Installs::from_lookup(&|name| match root {
            Some(root) if names.contains(&name) => Some(root.as_os_str().to_owned()),
            _ => std::env::var_os(name),
        });
        let mount = installs.open_campaign(campaign).map_err(words)?;
        let stack = LayerStack::from_mount(&mount).map_err(words)?;
        Ok(Self {
            mount: Rc::new(mount),
            stack: Rc::new(stack),
        })
    }

    /// The display text of the product's language; a file that does not decode is reported on the
    /// console and skipped.
    #[must_use]
    pub fn texts(&self) -> Texts {
        let (texts, problems) = Texts::load(&|path| self.read(path));
        for problem in problems {
            eprintln!("openforce-sf2: text: {problem}");
        }
        texts
    }

    /// The database stack of the product.
    #[must_use]
    pub fn stack(&self) -> &Rc<LayerStack> {
        &self.stack
    }

    /// The product's mounted files, shared: the speech resolver and the map's cutscene takes read
    /// through it (`SF2-AUDIO-SPEECH-PATH`).
    #[must_use]
    pub fn mount(&self) -> Rc<ProductMount> {
        Rc::clone(&self.mount)
    }

    /// One file of the product by any spelling of its path.
    #[must_use]
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.mount.read(&file_key(path)).ok()
    }

    /// The campaign driver's file source.
    #[must_use]
    pub fn files(&self) -> Files {
        let mount = Rc::clone(&self.mount);
        Rc::new(move |key: &str| mount.read(key).ok())
    }

    /// Start a new campaign.
    ///
    /// # Errors
    ///
    /// The first map, the player template or the world could not be built.
    pub fn new_campaign(&self, campaign: Campaign, seed: u64) -> Result<CampaignGame, BootError> {
        CampaignGame::start(campaign, Rc::clone(&self.stack), self.files(), seed, None)
            .map_err(words)
    }

    /// Load a campaign save made on this product.
    ///
    /// # Errors
    ///
    /// Bytes that are no campaign save, or one that does not fit this install.
    pub fn load_campaign(&self, bytes: &[u8]) -> Result<CampaignGame, BootError> {
        CampaignGame::load(bytes, Rc::clone(&self.stack), self.files()).map_err(words)
    }

    /// The stage of the campaign's current map, and the map's size in cells.
    ///
    /// # Errors
    ///
    /// The map file, its render inputs or the stage cannot be built.
    pub fn stage(&self, game: &CampaignGame) -> Result<(MapStage, (u16, u16)), BootError> {
        let bytes = self
            .read(game.map())
            .ok_or_else(|| BootError(format!("the map {} cannot be read", game.map())))?;
        let map = Map::parse(&bytes).map_err(words)?;
        let art = MapArt::from_map(&map).map_err(words)?;
        let read = |path: &str| self.read(path);
        // The tree models are looked up by `data.txt`, their `.spt` and composite maps; the mount's
        // names are that set (`SF2-RENDER-TREE-STAGE`).
        let config = StageConfig {
            tree_files: Some(sf2_assets::treeatlas::Names::new(self.mount.mount().keys())),
            ..StageConfig::default()
        };
        let stage = MapStage::load(&map, &art, game.game().world(), &self.stack, &read, config)
            .map_err(words)?;
        Ok((stage, (art.ground.width(), art.ground.depth())))
    }
}

/// What a boot produced.
pub struct Booted {
    /// The mounted install.
    pub install: Install,
    /// The campaign being played.
    pub campaign: CampaignGame,
    /// The stage of its map.
    pub stage: MapStage,
    /// The map's size in cells.
    pub size: (u16, u16),
}

impl fmt::Debug for Booted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Booted")
            .field("map", &self.campaign.map())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Mount, start or load, and build the stage.
///
/// # Errors
///
/// [`BootError`] names what is missing; nothing panics.
pub fn boot(options: &BootOptions) -> Result<Booted, BootError> {
    let saved = match &options.load {
        Some(path) => {
            let bytes =
                std::fs::read(path).map_err(|e| BootError(format!("{}: {e}", path.display())))?;
            Some(bytes)
        }
        None => None,
    };
    let campaign = match &saved {
        Some(bytes) => CampaignGame::saved_campaign(bytes).map_err(words)?,
        None => options.campaign,
    };
    let started = Instant::now();
    let install = Install::open(options.install.as_deref(), campaign)?;
    let mounted = started.elapsed();
    let game = match &saved {
        Some(bytes) => install.load_campaign(bytes)?,
        None => install.new_campaign(campaign, options.seed)?,
    };
    let loaded = started.elapsed();
    let (stage, size) = install.stage(&game)?;
    let built = started.elapsed();
    println!(
        "openforce-sf2: loaded in {:.1} s (mount {:.1}, campaign {:.1}, stage {:.1})",
        built.as_secs_f32(),
        mounted.as_secs_f32(),
        (loaded - mounted).as_secs_f32(),
        (built - loaded).as_secs_f32()
    );
    Ok(Booted {
        install,
        campaign: game,
        stage,
        size,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn campaign_words_are_read_in_any_case() {
        assert_eq!(campaign_by_name("shadowwars"), Some(Campaign::ShadowWars));
        assert_eq!(campaign_by_name("DragonStorm"), Some(Campaign::DragonStorm));
        assert_eq!(campaign_by_name("survival"), None);
        assert_eq!(campaign_by_name(""), None);
    }

    #[test]
    fn a_missing_install_and_a_missing_save_are_words_not_panics() {
        let nowhere = std::env::temp_dir().join("openforce-sf2-no-such-install");
        let bad = BootOptions {
            load: Some(nowhere.join("none.of2c")),
            ..BootOptions::default()
        };
        assert!(boot(&bad).unwrap_err().0.contains("none.of2c"));
    }
}
