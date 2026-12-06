// SPDX-License-Identifier: GPL-3.0-or-later
//! The install profile: where the three installs are, and one product mounted as one VFS.
//!
//! The scheme is one environment variable per install (`SPELLFORCE2_INSTALL` = Gold,
//! `SPELLFORCE2_FID`, `SPELLFORCE2_DOTP`; the older `SPELLFORCE2_FID_INSTALL` and
//! `SPELLFORCE2_DOTP_INSTALL` names are accepted too), then the Steam-sibling fallback: the other
//! installs sit beside the one that was found, under the folder names of the registry
//! (`docs/spec/SF2-PRODUCTS.md`, SF2-PRODUCTS-PROFILE).
//!
//! A product mounts as one [`Mount`]: every `<layer>\pak\*.pak` of the layers in its slot table, in
//! slot order (so a later layer's archive wins), and the install root as the loose tree that beats
//! all of them (SF2-PAK-MOUNT). The user-mod slot is optional: a product whose install has no `mod`
//! folder mounts nothing for it (`docs/spec/SF2-ADDONS.md`, SF2-ADDONS-LAYER-SLOTS). A campaign asked
//! for without its release's install is refused with a plain "needs ..." message, never silently
//! played on another release's data.

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::products::{Campaign, Layer, Product};
use crate::{Mount, PakError};

/// Where each product is installed, when it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installs {
    roots: BTreeMap<Product, PathBuf>,
}

/// A folder is an install root when it has a `base` folder.
fn is_root(path: &Path) -> bool {
    path.join("base").is_dir()
}

impl Installs {
    /// Discover the installs from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(&|name| std::env::var_os(name))
    }

    /// Discover the installs through a variable lookup (tests pass a map).
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let mut roots: BTreeMap<Product, PathBuf> = BTreeMap::new();
        for product in Product::ALL {
            let named = product
                .info()
                .env_vars
                .iter()
                .filter_map(|name| get(name))
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .find(|p| is_root(p));
            if let Some(root) = named {
                roots.insert(product, root);
            }
        }
        // The siblings of every install that was named: the Steam library holds all three.
        let parents: Vec<PathBuf> = roots
            .values()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        for product in Product::ALL {
            if roots.contains_key(&product) {
                continue;
            }
            let sibling = parents
                .iter()
                .map(|parent| parent.join(product.info().sibling_dir))
                .find(|p| is_root(p));
            if let Some(root) = sibling {
                roots.insert(product, root);
            }
        }
        Self { roots }
    }

    /// Installs at explicit roots (a root that has no `base` folder is ignored).
    pub fn with_roots(gold: Option<PathBuf>, fid: Option<PathBuf>, dotp: Option<PathBuf>) -> Self {
        let mut roots = BTreeMap::new();
        for (product, root) in [
            (Product::Gold, gold),
            (Product::FaithInDestiny, fid),
            (Product::DemonsOfThePast, dotp),
        ] {
            if let Some(root) = root.filter(|p| is_root(p)) {
                roots.insert(product, root);
            }
        }
        Self { roots }
    }

    /// The install root of a product.
    pub fn root(&self, product: Product) -> Option<&Path> {
        self.roots.get(&product).map(PathBuf::as_path)
    }
    /// The products that are installed.
    pub fn available(&self) -> Vec<Product> {
        Product::ALL
            .into_iter()
            .filter(|p| self.root(*p).is_some())
            .collect()
    }

    /// Mount one product. Fails with [`ProfileError::NeedsInstall`] when it is not installed.
    pub fn open(&self, product: Product) -> Result<ProductMount, ProfileError> {
        let root = self.root(product).ok_or(ProfileError::NeedsInstall {
            product,
            campaign: None,
        })?;
        ProductMount::open(product, root)
    }

    /// Mount the product a campaign plays on (SF2-PRODUCTS-CAMPAIGNS). Shadow Wars and Dragon
    /// Storm without Gold report that they need Gold.
    pub fn open_campaign(&self, campaign: Campaign) -> Result<ProductMount, ProfileError> {
        let product = campaign.product();
        let root = self.root(product).ok_or(ProfileError::NeedsInstall {
            product,
            campaign: Some(campaign),
        })?;
        ProductMount::open(product, root)
    }
}

/// One product as one virtual file system.
#[derive(Debug)]
pub struct ProductMount {
    product: Product,
    root: PathBuf,
    layers: Vec<Layer>,
    mount: Mount,
}

impl ProductMount {
    /// Mount `product` from `root`: the archives of every layer of its slot table in slot order, the
    /// loose tree on top. Every layer the table names must be installed (its marker present, or its
    /// database for the base), except the user mod: `mod` is optional, so a product whose install has
    /// no `mod` folder mounts nothing for it and does not fail
    /// (`docs/spec/SF2-ADDONS.md`, SF2-ADDONS-LAYER-SLOTS).
    pub fn open(product: Product, root: &Path) -> Result<Self, ProfileError> {
        let mut mount = Mount::new();
        for layer in product.layers() {
            let dir = root.join(layer.name()).join("pak");
            if dir.is_dir() {
                mount.mount_dir(&dir).map_err(ProfileError::Pak)?;
            }
        }
        mount.mount_loose(root);
        let mut layers = Vec::new();
        for layer in product.layers() {
            if *layer == Layer::Mod {
                // A user mod is a folder a player adds, never a part of a retail install: mount it
                // when its database is there and mount nothing (no error) when it is not.
                if mount.source(&layer.database_path()).is_some() {
                    layers.push(*layer);
                }
                continue;
            }
            let installed = match layer.marker_path() {
                None => {
                    root.join(layer.database_path()).is_file()
                        || mount.source(&layer.database_path()).is_some()
                }
                Some(marker) => mount.source(&marker).is_some(),
            };
            if !installed {
                return Err(ProfileError::LayerMissing {
                    product,
                    layer: *layer,
                });
            }
            layers.push(*layer);
        }
        Ok(Self {
            product,
            root: root.to_path_buf(),
            layers,
            mount,
        })
    }

    /// The product.
    pub fn product(&self) -> Product {
        self.product
    }

    /// The install root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The layers mounted, in slot order: the product's table minus the user mod when the install
    /// has none.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The slot of a mounted layer in this product's table: the shift of its origin bit
    /// (`Product::slot_of`, SF2-ADDONS-LAYER-ORIGIN).
    pub fn slot_of(&self, layer: Layer) -> Option<u8> {
        if self.layers.contains(&layer) {
            self.product.slot_of(layer)
        } else {
            None
        }
    }

    /// The underlying mount (loose tree first, then the archives, last archive wins).
    pub fn mount(&self) -> &Mount {
        &self.mount
    }

    /// Whether a name resolves.
    pub fn contains(&self, name: &str) -> bool {
        self.mount.source(name).is_some()
    }

    /// Read a file by its install-relative name.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, PakError> {
        self.mount.read(name)
    }

    /// The bytes of a layer's `GameData.cff`, if the layer is mounted and carries one.
    pub fn read_database(&self, layer: Layer) -> Option<Result<Vec<u8>, PakError>> {
        if !self.layers.contains(&layer) {
            return None;
        }
        let path = layer.database_path();
        self.contains(&path).then(|| self.read(&path))
    }
}

/// Why a product or campaign could not be opened.
#[derive(Debug)]
pub enum ProfileError {
    /// The release the request needs is not installed.
    NeedsInstall {
        /// The product that is missing.
        product: Product,
        /// The campaign that asked for it, when one did.
        campaign: Option<Campaign>,
    },
    /// The install lacks one of the layers the product lists.
    LayerMissing {
        /// The product.
        product: Product,
        /// The layer whose marker or database is absent.
        layer: Layer,
    },
    /// An archive of the install is unreadable.
    Pak(PakError),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsInstall { product, campaign } => {
                let var = product.info().env_vars.first().copied().unwrap_or("");
                match campaign {
                    Some(c) => write!(
                        f,
                        "{} needs {} (set {var} or install it beside the other SpellForce 2 games)",
                        c.name(),
                        product.name()
                    ),
                    None => write!(
                        f,
                        "{} is not installed (set {var} or install it beside the other SpellForce 2 games)",
                        product.name()
                    ),
                }
            }
            Self::LayerMissing { product, layer } => {
                write!(f, "{} lacks its {} layer", product.name(), layer.name())
            }
            Self::Pak(e) => write!(f, "{e}"),
        }
    }
}

impl Error for ProfileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Pak(e) => Some(e),
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn scratch(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sf2-profile-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// A fake install: `base` plus the named layers, each with a marker and a database file.
    fn fake_install(root: &Path, layers: &[&str]) {
        std::fs::create_dir_all(root.join("base").join("data")).unwrap();
        std::fs::write(root.join("base/data/GameData.cff"), b"base").unwrap();
        for layer in layers {
            let data = root.join(layer).join("data");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join(format!("{layer}.xml")), b"").unwrap();
            std::fs::write(data.join("GameData.cff"), layer.as_bytes()).unwrap();
        }
    }

    fn lookup(map: HashMap<&'static str, PathBuf>) -> impl Fn(&str) -> Option<OsString> {
        move |name| map.get(name).map(|p| p.clone().into_os_string())
    }

    #[test]
    fn both_variable_names_work_and_siblings_are_found() {
        let library = scratch("siblings");
        let gold = library.join("Spellforce 2 Gold Edition");
        let fid = library.join("Spellforce 2 - Faith in Destiny");
        let dotp = library.join("elsewhere-dotp");
        fake_install(&gold, &["addon1"]);
        fake_install(&fid, &["addon1", "addon2", "dlc"]);
        fake_install(&dotp, &["addon1", "addon2", "addon3", "dlc"]);

        // Gold only: FiD is found beside it, DotP (renamed folder) is not.
        let installs = Installs::from_lookup(&lookup(HashMap::from([(
            "SPELLFORCE2_INSTALL",
            gold.clone(),
        )])));
        assert_eq!(installs.root(Product::Gold), Some(gold.as_path()));
        assert_eq!(installs.root(Product::FaithInDestiny), Some(fid.as_path()));
        assert_eq!(installs.root(Product::DemonsOfThePast), None);

        // The old name of the FiD variable and the explicit DotP root.
        let installs = Installs::from_lookup(&lookup(HashMap::from([
            ("SPELLFORCE2_FID_INSTALL", fid.clone()),
            ("SPELLFORCE2_DOTP", dotp.clone()),
        ])));
        assert_eq!(installs.root(Product::FaithInDestiny), Some(fid.as_path()));
        assert_eq!(
            installs.root(Product::DemonsOfThePast),
            Some(dotp.as_path())
        );
        // Gold is a sibling of FiD, so it is found without a variable.
        assert_eq!(installs.root(Product::Gold), Some(gold.as_path()));
        assert_eq!(installs.available().len(), 3);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn a_folder_without_base_is_not_an_install() {
        let dir = scratch("nobase");
        let installs = Installs::from_lookup(&lookup(HashMap::from([(
            "SPELLFORCE2_INSTALL",
            dir.clone(),
        )])));
        assert!(installs.available().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gold_campaign_without_gold_says_it_needs_gold() {
        let library = scratch("needsgold");
        let fid = library.join("Spellforce 2 - Faith in Destiny");
        fake_install(&fid, &["addon1", "addon2", "dlc"]);
        let installs = Installs::with_roots(None, Some(fid), None);
        let error = installs.open_campaign(Campaign::ShadowWars).unwrap_err();
        assert!(matches!(
            error,
            ProfileError::NeedsInstall {
                product: Product::Gold,
                campaign: Some(Campaign::ShadowWars)
            }
        ));
        assert!(
            error
                .to_string()
                .starts_with("Shadow Wars needs Spellforce 2 Gold Edition"),
            "{error}"
        );
        // The FiD campaign plays on FiD, and the optional mod slot mounts nothing without a folder.
        let mount = installs.open_campaign(Campaign::FaithInDestiny).unwrap();
        assert_eq!(mount.product(), Product::FaithInDestiny);
        assert_eq!(
            mount.layers(),
            [Layer::Base, Layer::Addon1, Layer::Addon2, Layer::Dlc]
        );
        assert!(!mount.layers().contains(&Layer::Mod));
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn a_missing_layer_is_named() {
        let dir = scratch("nolayer");
        fake_install(&dir, &["addon1", "addon2"]); // no dlc
        let error = ProductMount::open(Product::FaithInDestiny, &dir).unwrap_err();
        assert!(matches!(
            error,
            ProfileError::LayerMissing {
                layer: Layer::Dlc,
                ..
            }
        ));
        assert_eq!(
            error.to_string(),
            "Spellforce 2 - Faith in Destiny lacks its dlc layer"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_product_is_one_vfs_loose_first() {
        let dir = scratch("vfs");
        fake_install(&dir, &["addon1"]);
        let mount = ProductMount::open(Product::Gold, &dir).unwrap();
        assert_eq!(mount.layers(), [Layer::Base, Layer::Addon1]);
        assert_eq!(
            mount.read_database(Layer::Addon1).unwrap().unwrap(),
            b"addon1"
        );
        assert_eq!(mount.read_database(Layer::Base).unwrap().unwrap(), b"base");
        // A layer the product does not mount is not offered even if it were on disk.
        assert!(mount.read_database(Layer::Addon2).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_optional_mod_mounts_in_its_slot_when_the_install_carries_one() {
        let dir = scratch("mod");
        // Both products' required layers; FiD ignores the addon3 folder beside them.
        fake_install(&dir, &["addon1", "addon2", "addon3", "dlc"]);
        // None of the three installs ships a `mod` folder: the slot mounts nothing, no error.
        let mount = ProductMount::open(Product::FaithInDestiny, &dir).unwrap();
        assert_eq!(
            mount.layers(),
            [Layer::Base, Layer::Addon1, Layer::Addon2, Layer::Dlc]
        );
        assert!(mount.read_database(Layer::Mod).is_none());
        assert_eq!(mount.slot_of(Layer::Mod), None, "not mounted, no slot");

        // A player's mod is a `mod` folder with its own database; it mounts in the table's slot 3,
        // before the dlc layer (SF2-ADDONS-LAYER-SLOTS).
        std::fs::create_dir_all(dir.join("mod").join("data")).unwrap();
        std::fs::write(dir.join("mod/data/GameData.cff"), b"mod").unwrap();
        let mount = ProductMount::open(Product::FaithInDestiny, &dir).unwrap();
        assert_eq!(
            mount.layers(),
            [
                Layer::Base,
                Layer::Addon1,
                Layer::Addon2,
                Layer::Mod,
                Layer::Dlc
            ]
        );
        assert_eq!(mount.read_database(Layer::Mod).unwrap().unwrap(), b"mod");
        assert_eq!(mount.slot_of(Layer::Mod), Some(3));
        assert_eq!(mount.slot_of(Layer::Dlc), Some(4));
        assert_eq!(mount.slot_of(Layer::Addon1), Some(1));
        // Demons of the Past keeps addon3 at 3 and moves the mod to 4: the same folder is another
        // bit (SF2-ADDONS-LAYER-ORIGIN).
        let dotp = ProductMount::open(Product::DemonsOfThePast, &dir).unwrap();
        assert_eq!(dotp.slot_of(Layer::Mod), Some(4));
        assert_eq!(dotp.slot_of(Layer::Dlc), Some(5));
        assert_eq!(dotp.layers().last(), Some(&Layer::Dlc));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
