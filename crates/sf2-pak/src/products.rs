// SPDX-License-Identifier: GPL-3.0-or-later
//! The product registry: which layers each SpellForce 2 release mounts, which campaigns it carries.
//!
//! Every add-on rule of the port lives in the tables of this file and nowhere else
//! (`docs/spec/SF2-PRODUCTS.md`, SF2-PRODUCTS-LAYERS, -PRODUCTS, -CAMPAIGNS): a caller asks a
//! [`Layer`], a [`Product`] or a [`Campaign`] and never tests for "addon1".
//!
//! A layer's **slot** is a property of the product, not of the enum: slot 3 holds the user mod in
//! Faith in Destiny and `addon3` in Demons of the Past, so the origin mask a record carries means a
//! different layer in the two (`docs/spec/SF2-ADDONS.md`, SF2-ADDONS-LAYER-ORIGIN). Ask
//! [`Product::slot_of`], never a fixed number per layer.
//!
//! ```
//! use sf2_pak::products::{Campaign, Layer, Product};
//! // Each campaign plays on its own release's data (owner decision 2026-12-02).
//! assert_eq!(Campaign::ShadowWars.product(), Product::Gold);
//! assert_eq!(Campaign::Survival.product(), Product::DemonsOfThePast);
//! // The slot table of Faith in Destiny: base, addon1, addon2, mod, dlc (SF2-ADDONS-LAYER-SLOTS).
//! assert_eq!(
//!     Product::FaithInDestiny.layers(),
//!     &[Layer::Base, Layer::Addon1, Layer::Addon2, Layer::Mod, Layer::Dlc]
//! );
//! assert_eq!(Product::FaithInDestiny.slot_of(Layer::Mod), Some(3));
//! assert_eq!(Product::DemonsOfThePast.slot_of(Layer::Addon3), Some(3));
//! ```

/// One layer of a product's slot table: a folder beside `base` with its own `data\GameData.cff`.
///
/// The declaration order is the stack order of the widest product (Demons of the Past); a product
/// mounts the variants in this order, minus the ones its table does not carry. The **slot index** is
/// not this order — it belongs to the product ([`Product::slot_of`]), because `addon3`, `mod` and
/// `dlc` sit at different positions in Faith in Destiny and Demons of the Past
/// (`docs/spec/SF2-ADDONS.md`, SF2-ADDONS-LAYER-SLOTS, -LAYER-ORIGIN).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// The base game.
    Base,
    /// Dragon Storm. Part of every product.
    Addon1,
    /// Faith in Destiny: the first layer that rebalances earlier records and adds race ids 50-52.
    Addon2,
    /// Demons of the Past: survival mode, achievements.
    Addon3,
    /// The user-mod slot: a `mod\data\GameData.cff` a player installs. Faith in Destiny and Demons
    /// of the Past carry the slot; no install of the three ships a `mod` folder, so it mounts
    /// nothing unless one is added (SF2-ADDONS-LAYER-SLOTS).
    Mod,
    /// The downloadable campaign folder (`P601-P603`). The last slot wherever it exists.
    Dlc,
}

impl Layer {
    /// Every layer, in the stack order of the widest product.
    pub const ALL: [Layer; 6] = [
        Layer::Base,
        Layer::Addon1,
        Layer::Addon2,
        Layer::Addon3,
        Layer::Mod,
        Layer::Dlc,
    ];

    /// The folder name, which is also the layer's name in every path (`addon2\data\...`).
    pub const fn name(self) -> &'static str {
        match self {
            Layer::Base => "base",
            Layer::Addon1 => "addon1",
            Layer::Addon2 => "addon2",
            Layer::Addon3 => "addon3",
            Layer::Mod => "mod",
            Layer::Dlc => "dlc",
        }
    }

    /// The layer a folder name belongs to (case-insensitive).
    pub fn from_name(name: &str) -> Option<Layer> {
        Layer::ALL
            .into_iter()
            .find(|l| l.name().eq_ignore_ascii_case(name))
    }

    /// The layer's database, relative to the install root.
    ///
    /// src: 0x00717760 [decomp] - the bootstrap builds `"<layer>/data/"` per slot and appends
    /// `"GameData.cff"`; an empty slot is skipped (0x00717820).
    pub fn database_path(self) -> String {
        format!("{}/data/GameData.cff", self.name())
    }

    /// The "this layer is installed" marker: a zero-byte `<layer>/data/<layer>.xml`. The base needs
    /// none, and a user mod has none (no install of the three ships a `mod` folder, so whether a
    /// mod carries one is unread).
    ///
    /// src: 0x005f7c60 [decomp] - tests `./addon1/data/addon1.xml`; `[data]` Faith in Destiny and
    /// Demons of the Past ship `addon1.xml`, `addon2.xml`, `addon3.xml` and `dlc.xml` (0 bytes),
    /// Gold carries `addon1\data\addon1.xml` inside `sf2_base25.pak`.
    pub fn marker_path(self) -> Option<String> {
        match self {
            Layer::Base | Layer::Mod => None,
            other => Some(format!("{0}/data/{0}.xml", other.name())),
        }
    }

    /// The second-namespace database the layer carries, if any. Its records are never merged into
    /// the main stack.
    ///
    /// src: [data] DotP exe string `.\addon3\data\Survival.cff` (SF2-PRODUCTS-SURVIVAL)
    pub const fn survival_database(self) -> Option<&'static str> {
        match self {
            Layer::Addon3 => Some("addon3/data/Survival.cff"),
            _ => None,
        }
    }

    /// The achievements database the layer carries, if any (chunk 9058, layout open).
    ///
    /// src: [data] DotP exe string `.\addon3\data\achievements.cff` (SF2-PRODUCTS-SURVIVAL)
    pub const fn achievements_database(self) -> Option<&'static str> {
        match self {
            Layer::Addon3 => Some("addon3/data/Achievements.cff"),
            _ => None,
        }
    }

    /// The profile key the exe reads the layer's save folder from.
    ///
    /// src: 0x00b5a94c [data] `savedir_addon1`, `savedir` (Gold exe); FiD exe `savedir_addon2`;
    /// DotP exe `savedir_addon3`; exe string `savedir_mod` (SF2-PRODUCTS, Open). No exe names a DLC
    /// key.
    pub const fn save_dir_key(self) -> Option<&'static str> {
        match self {
            Layer::Base => Some("savedir"),
            Layer::Addon1 => Some("savedir_addon1"),
            Layer::Addon2 => Some("savedir_addon2"),
            Layer::Addon3 => Some("savedir_addon3"),
            Layer::Mod => Some("savedir_mod"),
            Layer::Dlc => None,
        }
    }

    /// The profile key of the layer's player template id (same exe strings as the save folder). No
    /// exe names a mod key.
    pub const fn player_template_key(self) -> Option<&'static str> {
        match self {
            Layer::Base => Some("playertemplateid"),
            Layer::Addon1 => Some("playertemplateid_addon1"),
            Layer::Addon2 => Some("playertemplateid_addon2"),
            Layer::Addon3 => Some("playertemplateid_addon3"),
            Layer::Mod | Layer::Dlc => None,
        }
    }

    /// The intro video the exe names for the layer. Demons of the Past ships `intro.bik` and
    /// `intro_01.bik` but no exe string names them (open), the DLC ships three named clips instead.
    /// The mod slot's entry is the exe's **pattern** `mod/video/intro_*.bik`, so it names a folder's
    /// clips and not one file (SF2-PRODUCTS, Open).
    ///
    /// src: 0x00b4f8e0 [data] `base/video/intro_0.bik`; 0x00b4fdf0 `addon1/video/intro_0.bik`; FiD exe
    /// string `addon2/video/intro_0.bik`; exe string `mod/video/intro_*.bik`.
    pub const fn intro_video(self) -> Option<&'static str> {
        match self {
            Layer::Base => Some("base/video/intro_0.bik"),
            Layer::Addon1 => Some("addon1/video/intro_0.bik"),
            Layer::Addon2 => Some("addon2/video/intro_0.bik"),
            Layer::Mod => Some("mod/video/intro_*.bik"),
            Layer::Addon3 | Layer::Dlc => None,
        }
    }
}

/// A set of layers: the engine's layer bit mask. The bit is `1 << slot`, and the **slot belongs to
/// the product** the mask was written by, so a mask carries that product with it: bit 8 is the
/// user mod in Faith in Destiny and `addon3` in Demons of the Past (SF2-ADDONS-LAYER-ORIGIN).
///
/// src: 0x00715b00 / 0x007117b0 / 0x0070e7f0 [decomp] - the generic item, prefix and suffix
/// loaders keep `1 << layer` on each record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerMask {
    product: Product,
    bits: u8,
}

impl LayerMask {
    /// The empty set of a product.
    pub const fn empty(product: Product) -> Self {
        LayerMask { product, bits: 0 }
    }

    /// The mask with one layer of the product set. A layer the product's slot table does not name
    /// has no bit: the set is empty.
    pub const fn of(product: Product, layer: Layer) -> Self {
        let bit = match product.slot_of(layer) {
            Some(slot) => 1 << slot,
            None => 0,
        };
        LayerMask { product, bits: bit }
    }

    /// The product whose slot table the bits belong to.
    pub const fn product(self) -> Product {
        self.product
    }

    /// The raw bits.
    pub const fn bits(self) -> u8 {
        self.bits
    }

    /// Whether the layer is in the set. A layer of another product's table is never in it.
    pub const fn contains(self, layer: Layer) -> bool {
        match self.product.slot_of(layer) {
            Some(slot) => self.bits & (1 << slot) != 0,
            None => false,
        }
    }

    /// The set with `layer` added (unchanged when the product does not name the layer).
    #[must_use]
    pub const fn with(self, layer: Layer) -> Self {
        match self.product.slot_of(layer) {
            Some(slot) => LayerMask {
                product: self.product,
                bits: self.bits | (1 << slot),
            },
            None => self,
        }
    }

    /// Number of layers in the set.
    pub const fn len(self) -> u32 {
        self.bits.count_ones()
    }

    /// Whether the set is empty.
    pub const fn is_empty(self) -> bool {
        self.bits == 0
    }

    /// The layers in the product's slot order.
    pub fn layers(self) -> impl Iterator<Item = Layer> {
        self.product
            .layers()
            .iter()
            .copied()
            .filter(move |l| self.contains(*l))
    }
}

/// A retail release. Each one is a strictly cumulative stack of layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Product {
    /// Gold Edition 2.01: base + Dragon Storm.
    Gold,
    /// Faith in Destiny: base + addon1 + addon2 + mod + dlc.
    FaithInDestiny,
    /// Demons of the Past: all six slots (base, addon1, addon2, addon3, mod, dlc).
    DemonsOfThePast,
}

/// The registry row of one product.
#[derive(Debug, Clone, Copy)]
pub struct ProductInfo {
    /// Which product.
    pub product: Product,
    /// The name the install folder carries, and the one a message shows.
    pub name: &'static str,
    /// The named entries of the slot table, in slot order.
    pub layers: &'static [Layer],
    /// The engine's slot-table bound: entries `layers.len()..slots` are empty names the loop skips.
    pub slots: u8,
    /// Environment variables that name the install root, first one wins.
    pub env_vars: &'static [&'static str],
    /// The Steam folder name beside the other installs, for the sibling fallback.
    pub sibling_dir: &'static str,
    /// The game executable.
    pub game_exe: &'static str,
}

/// The registry. src: SF2-PRODUCTS-PRODUCTS, SF2-ADDONS-LAYER-SLOTS.
///
/// - slots: `src: 0x00717760 / 0x00665420 / 0x00669010 [decomp]` - the Gold game's table is bounded
///   4 with two empty entries, the FiD editor's 5 and the DotP editor's 6
///   (SF2-ADDONS-LAYER-SLOTS). Faith in Destiny has no `addon3` slot and its `mod` sits at 3;
///   Demons of the Past inserts `addon3` at 3 and moves `mod` to 4, `dlc` to 5.
/// - the databases the installs carry: `[data]` Gold 2, FiD 4, DotP 5 `GameData.cff` files; no
///   install ships a `mod` folder, so that entry mounts nothing.
/// - exes and folder names: `[data]` the three installs.
pub const PRODUCTS: [ProductInfo; 3] = [
    ProductInfo {
        product: Product::Gold,
        name: "Spellforce 2 Gold Edition",
        layers: &[Layer::Base, Layer::Addon1],
        slots: 4,
        env_vars: &["SPELLFORCE2_INSTALL"],
        sibling_dir: "Spellforce 2 Gold Edition",
        game_exe: "SpellForce2.exe",
    },
    ProductInfo {
        product: Product::FaithInDestiny,
        name: "Spellforce 2 - Faith in Destiny",
        layers: &[
            Layer::Base,
            Layer::Addon1,
            Layer::Addon2,
            Layer::Mod,
            Layer::Dlc,
        ],
        slots: 5,
        env_vars: &["SPELLFORCE2_FID", "SPELLFORCE2_FID_INSTALL"],
        sibling_dir: "Spellforce 2 - Faith in Destiny",
        game_exe: "SpellForce2FaithInDestiny.exe",
    },
    ProductInfo {
        product: Product::DemonsOfThePast,
        name: "SpellForce 2 - Demons of the Past",
        layers: &[
            Layer::Base,
            Layer::Addon1,
            Layer::Addon2,
            Layer::Addon3,
            Layer::Mod,
            Layer::Dlc,
        ],
        slots: 6,
        env_vars: &["SPELLFORCE2_DOTP", "SPELLFORCE2_DOTP_INSTALL"],
        sibling_dir: "SpellForce 2 - Demons of the Past",
        game_exe: "SpellForce2DemonsofthePast.exe",
    },
];

impl Product {
    /// Every product, oldest first.
    pub const ALL: [Product; 3] = [
        Product::Gold,
        Product::FaithInDestiny,
        Product::DemonsOfThePast,
    ];

    /// The registry row.
    pub fn info(self) -> &'static ProductInfo {
        match self {
            Product::Gold => &PRODUCTS[0],
            Product::FaithInDestiny => &PRODUCTS[1],
            Product::DemonsOfThePast => &PRODUCTS[2],
        }
    }

    /// The display name.
    pub fn name(self) -> &'static str {
        self.info().name
    }

    /// The layers the product's slot table names, in slot order.
    ///
    /// The user-mod slot is part of Faith in Destiny's and Demons of the Past's tables even though
    /// no install ships it; a mount lists it only when the install carries `mod\data\GameData.cff`
    /// ([`crate::profile::ProductMount::layers`]).
    pub fn layers(self) -> &'static [Layer] {
        self.info().layers
    }

    /// The engine's slot-table bound: how many prefix entries the product's loop walks. Gold's
    /// table holds four entries of which the last two are empty; FiD's five and DotP's six are all
    /// named (SF2-ADDONS-LAYER-SLOTS).
    pub fn slot_bound(self) -> u8 {
        self.info().slots
    }

    /// The slot a layer occupies in this product's table: the shift of the layer's origin bit
    /// (`1 << slot`, SF2-ADDONS-LAYER-ORIGIN). `None` when the product's table does not name it.
    ///
    /// `addon3`, `mod` and `dlc` sit at different slots in Faith in Destiny and Demons of the Past,
    /// so the same mask names a different layer in the two products. The table is written out per
    /// product as SF2-ADDONS-LAYER-SLOTS states it; a unit test ties it to [`Product::layers`].
    pub const fn slot_of(self, layer: Layer) -> Option<u8> {
        match self {
            // src: 0x00717760 [decomp] - four entries, `base/data/` and `addon1/data/` named and
            // the other two empty.
            Product::Gold => match layer {
                Layer::Base => Some(0),
                Layer::Addon1 => Some(1),
                Layer::Addon2 | Layer::Addon3 | Layer::Mod | Layer::Dlc => None,
            },
            // src: 0x00665420 [decomp] - five entries, no addon3, `mod/data/` at 3.
            Product::FaithInDestiny => match layer {
                Layer::Base => Some(0),
                Layer::Addon1 => Some(1),
                Layer::Addon2 => Some(2),
                Layer::Mod => Some(3),
                Layer::Dlc => Some(4),
                Layer::Addon3 => None,
            },
            // src: 0x00669010 [decomp] - six entries, `addon3` at 3, `mod` at 4, `dlc` at 5.
            Product::DemonsOfThePast => match layer {
                Layer::Base => Some(0),
                Layer::Addon1 => Some(1),
                Layer::Addon2 => Some(2),
                Layer::Addon3 => Some(3),
                Layer::Mod => Some(4),
                Layer::Dlc => Some(5),
            },
        }
    }

    /// The layer at a slot of this product's table, if the table names one there.
    pub fn layer_at(self, slot: u8) -> Option<Layer> {
        self.layers().get(usize::from(slot)).copied()
    }

    /// Whether the product's slot table names the layer. A user mod is named by Faith in Destiny
    /// and Demons of the Past even though no install of the three ships one.
    pub fn has_layer(self, layer: Layer) -> bool {
        self.slot_of(layer).is_some()
    }

    /// The campaigns whose maps this product carries (SF2-PRODUCTS-CAMPAIGNS).
    pub fn campaigns(self) -> impl Iterator<Item = Campaign> {
        Campaign::ALL
            .into_iter()
            .filter(move |c| c.product() == self)
    }
}

/// A campaign (or the survival map set): a group of maps that plays on one product's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Campaign {
    /// Shadow Wars, 20 maps.
    ShadowWars,
    /// Dragon Storm, 11 maps.
    DragonStorm,
    /// Faith in Destiny, 5 maps.
    FaithInDestiny,
    /// The three downloadable maps (Secret Diary, Drakkar Hunt, The Last Stand).
    Dlc,
    /// Demons of the Past, 9 maps.
    DemonsOfThePast,
    /// Survival mode, 9 maps, a second `Survival.cff` namespace.
    Survival,
}

/// The registry row of one campaign.
#[derive(Debug, Clone, Copy)]
pub struct CampaignInfo {
    /// Which campaign.
    pub campaign: Campaign,
    /// The display name.
    pub name: &'static str,
    /// The layer whose `map\<kind>\` folder holds the maps.
    pub layer: Layer,
    /// The folder under the layer: `campaign` or `survival`.
    pub map_dir: &'static str,
    /// The map-name codes `pNNN_*` the campaign's maps use, inclusive.
    pub codes: (u32, u32),
    /// How many maps the campaign has.
    pub maps: u32,
    /// The product whose stack the campaign plays on. Owner decision 2026-12-02: each campaign
    /// plays on its own release's data; the DLC and the survival maps ship only with the product
    /// named here.
    pub product: Product,
}

/// The campaign table. src: SF2-PRODUCTS-CAMPAIGNS, `[data]` the map folders of the three installs
/// (`sf2addons\maps.json`): Gold `base\map\campaign\p300..p320` (20), `addon1\map\campaign\p401..p412`
/// (11, no 408); FiD `addon2\map\campaign\p500..p504` (5), `dlc\map\campaign\p601..p603` (3), none
/// of them in Gold or DotP; DotP `addon3\map\campaign\p701..p710` (9, no 705) and
/// `addon3\map\survival\p741..p748` (8 files plus the `rotg` sub-map of `p742`, 9).
pub const CAMPAIGNS: [CampaignInfo; 6] = [
    CampaignInfo {
        campaign: Campaign::ShadowWars,
        name: "Shadow Wars",
        layer: Layer::Base,
        map_dir: "campaign",
        codes: (300, 320),
        maps: 20,
        product: Product::Gold,
    },
    CampaignInfo {
        campaign: Campaign::DragonStorm,
        name: "Dragon Storm",
        layer: Layer::Addon1,
        map_dir: "campaign",
        codes: (401, 412),
        maps: 11,
        product: Product::Gold,
    },
    CampaignInfo {
        campaign: Campaign::FaithInDestiny,
        name: "Faith in Destiny",
        layer: Layer::Addon2,
        map_dir: "campaign",
        codes: (500, 504),
        maps: 5,
        product: Product::FaithInDestiny,
    },
    CampaignInfo {
        campaign: Campaign::Dlc,
        name: "Downloadable campaign",
        layer: Layer::Dlc,
        map_dir: "campaign",
        codes: (601, 603),
        maps: 3,
        product: Product::FaithInDestiny,
    },
    CampaignInfo {
        campaign: Campaign::DemonsOfThePast,
        name: "Demons of the Past",
        layer: Layer::Addon3,
        map_dir: "campaign",
        codes: (701, 710),
        maps: 9,
        product: Product::DemonsOfThePast,
    },
    CampaignInfo {
        campaign: Campaign::Survival,
        name: "Survival",
        layer: Layer::Addon3,
        map_dir: "survival",
        codes: (741, 748),
        maps: 9,
        product: Product::DemonsOfThePast,
    },
];

impl Campaign {
    /// Every campaign, in release order.
    pub const ALL: [Campaign; 6] = [
        Campaign::ShadowWars,
        Campaign::DragonStorm,
        Campaign::FaithInDestiny,
        Campaign::Dlc,
        Campaign::DemonsOfThePast,
        Campaign::Survival,
    ];

    /// The registry row.
    pub fn info(self) -> &'static CampaignInfo {
        match self {
            Campaign::ShadowWars => &CAMPAIGNS[0],
            Campaign::DragonStorm => &CAMPAIGNS[1],
            Campaign::FaithInDestiny => &CAMPAIGNS[2],
            Campaign::Dlc => &CAMPAIGNS[3],
            Campaign::DemonsOfThePast => &CAMPAIGNS[4],
            Campaign::Survival => &CAMPAIGNS[5],
        }
    }

    /// The display name.
    pub fn name(self) -> &'static str {
        self.info().name
    }

    /// The product whose layer stack this campaign plays on.
    pub fn product(self) -> Product {
        self.info().product
    }

    /// The campaign a map belongs to, from its code (`501` of `p501_iron_fields`).
    pub fn from_code(code: u32) -> Option<Campaign> {
        CAMPAIGNS
            .iter()
            .find(|c| (c.codes.0..=c.codes.1).contains(&code))
            .map(|c| c.campaign)
    }

    /// The campaign a map file name belongs to: `p501_iron_fields.map`, with or without a path.
    pub fn from_map_name(name: &str) -> Option<Campaign> {
        let file = name.rsplit(['/', '\\']).next()?;
        let rest = file.strip_prefix(['p', 'P'])?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.len() != 3 {
            return None;
        }
        Campaign::from_code(digits.parse().ok()?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn stacks_are_cumulative_and_in_stack_order() {
        for product in Product::ALL {
            let layers = product.layers();
            assert_eq!(layers.first(), Some(&Layer::Base));
            assert!(layers.windows(2).all(|w| w[0] < w[1]), "{product:?}");
            // The mask of every named layer is a distinct bit inside the table's bound.
            assert!(
                usize::from(product.slot_bound()) >= layers.len(),
                "{product:?}"
            );
            let mut masks: Vec<u8> = layers
                .iter()
                .map(|l| LayerMask::of(product, *l).bits())
                .collect();
            masks.sort_unstable();
            masks.dedup();
            assert_eq!(masks.len(), layers.len(), "{product:?}");
            assert!(masks.iter().all(|m| *m != 0 && *m < 0x40), "{product:?}");
        }
        assert_eq!(Product::Gold.layers().len(), 2);
        assert_eq!(Product::FaithInDestiny.layers().len(), 5);
        assert_eq!(Product::DemonsOfThePast.layers().len(), 6);
        assert!(!Product::Gold.has_layer(Layer::Addon2));
        assert!(!Product::Gold.has_layer(Layer::Mod));
        assert!(!Product::FaithInDestiny.has_layer(Layer::Addon3));
        assert!(Product::FaithInDestiny.has_layer(Layer::Mod));
    }

    #[test]
    fn each_product_has_its_own_slot_table() {
        // SF2-ADDONS-LAYER-SLOTS: `[base, addon1, addon2]` plus a per-product tail, `dlc` last
        // wherever it exists; Gold names two of its four entries and skips the empty ones.
        assert_eq!(
            Product::Gold.layers(),
            [Layer::Base, Layer::Addon1],
            "Gold 2.01 game"
        );
        assert_eq!(Product::Gold.slot_bound(), 4);
        assert_eq!(
            Product::FaithInDestiny.layers(),
            [
                Layer::Base,
                Layer::Addon1,
                Layer::Addon2,
                Layer::Mod,
                Layer::Dlc
            ],
            "FiD editor: no addon3, the mod at 3, the dlc at 4"
        );
        assert_eq!(Product::FaithInDestiny.slot_bound(), 5);
        assert_eq!(
            Product::DemonsOfThePast.layers(),
            [
                Layer::Base,
                Layer::Addon1,
                Layer::Addon2,
                Layer::Addon3,
                Layer::Mod,
                Layer::Dlc
            ],
            "DotP editor: addon3 at 3, the mod at 4, the dlc at 5"
        );
        assert_eq!(Product::DemonsOfThePast.slot_bound(), 6);
        // The slot of a layer is its position in the table, and `layer_at` inverts it.
        for product in Product::ALL {
            for (position, layer) in product.layers().iter().enumerate() {
                let slot = u8::try_from(position).unwrap();
                assert_eq!(product.slot_of(*layer), Some(slot), "{product:?} {layer:?}");
                assert_eq!(product.layer_at(slot), Some(*layer));
            }
            // Past the last named entry there is only the empty tail of the table.
            for slot in u8::try_from(product.layers().len()).unwrap()..product.slot_bound() {
                assert_eq!(product.layer_at(slot), None, "{product:?} slot {slot}");
            }
            assert_eq!(product.layer_at(product.slot_bound()), None);
            // A layer of another product's table has no slot here.
            for layer in Layer::ALL {
                if !product.layers().contains(&layer) {
                    assert_eq!(product.slot_of(layer), None, "{product:?} {layer:?}");
                }
            }
        }
    }

    #[test]
    fn registry_rows_match_their_enums() {
        for product in Product::ALL {
            assert_eq!(product.info().product, product);
        }
        for campaign in Campaign::ALL {
            assert_eq!(campaign.info().campaign, campaign);
        }
        for layer in Layer::ALL {
            assert_eq!(Layer::from_name(layer.name()), Some(layer));
        }
        assert_eq!(Layer::from_name("MOD"), Some(Layer::Mod));
        assert_eq!(Layer::from_name("addon4"), None);
    }

    #[test]
    fn campaigns_map_to_the_stack_that_carries_their_maps() {
        let count = |p: Product| p.campaigns().map(|c| c.info().maps).sum::<u32>();
        assert_eq!(count(Product::Gold), 31, "Shadow Wars 20 + Dragon Storm 11");
        assert_eq!(count(Product::FaithInDestiny), 8, "FiD 5 + DLC 3");
        assert_eq!(
            count(Product::DemonsOfThePast),
            18,
            "campaign 9 + survival 9"
        );
        for c in Campaign::ALL {
            // A campaign's maps sit in a layer its product mounts.
            assert!(c.product().has_layer(c.info().layer), "{c:?}");
        }
    }

    #[test]
    fn a_map_name_selects_its_campaign() {
        assert_eq!(
            Campaign::from_map_name("base\\map\\campaign\\p300_westguard.map"),
            Some(Campaign::ShadowWars)
        );
        assert_eq!(
            Campaign::from_map_name("p412_king_ulfs_palace.map"),
            Some(Campaign::DragonStorm)
        );
        assert_eq!(Campaign::from_code(603), Some(Campaign::Dlc));
        assert_eq!(Campaign::from_code(745), Some(Campaign::Survival));
        assert_eq!(Campaign::from_code(100), None);
        assert_eq!(Campaign::from_map_name("coop_map.map"), None);
    }

    #[test]
    fn the_origin_mask_is_the_products_slot() {
        // The same numeric bit names a different layer in FiD and DotP (SF2-ADDONS-LAYER-ORIGIN).
        let fid = Product::FaithInDestiny;
        let dotp = Product::DemonsOfThePast;
        assert_eq!(LayerMask::of(fid, Layer::Mod).bits(), 8, "FiD mod");
        assert_eq!(LayerMask::of(fid, Layer::Dlc).bits(), 16, "FiD dlc");
        assert_eq!(LayerMask::of(dotp, Layer::Addon3).bits(), 8, "DotP addon3");
        assert_eq!(LayerMask::of(dotp, Layer::Mod).bits(), 16, "DotP mod");
        assert_eq!(LayerMask::of(dotp, Layer::Dlc).bits(), 32, "DotP dlc");
        assert_eq!(LayerMask::of(Product::Gold, Layer::Addon1).bits(), 2);
        // Bit 8: the mod in FiD, addon3 in DotP.
        let fid_mod = LayerMask::of(fid, Layer::Mod);
        let dotp_addon3 = LayerMask::of(dotp, Layer::Addon3);
        assert_eq!(fid_mod.bits(), dotp_addon3.bits());
        assert!(fid_mod.contains(Layer::Mod) && !fid_mod.contains(Layer::Addon3));
        assert!(dotp_addon3.contains(Layer::Addon3) && !dotp_addon3.contains(Layer::Mod));
        assert_eq!(fid_mod.product(), Product::FaithInDestiny);
        // A layer the product's table does not name has no bit.
        assert!(LayerMask::of(Product::Gold, Layer::Addon2).is_empty());
        assert!(!LayerMask::of(Product::Gold, Layer::Addon2)
            .with(Layer::Addon2)
            .contains(Layer::Addon2));

        let mask = LayerMask::of(dotp, Layer::Base).with(Layer::Mod);
        assert!(mask.contains(Layer::Base) && mask.contains(Layer::Mod));
        assert!(!mask.contains(Layer::Addon1));
        assert_eq!(mask.bits(), 0b1_0001);
        assert_eq!(mask.layers().collect::<Vec<_>>(), [Layer::Base, Layer::Mod]);
        assert_eq!(mask.len(), 2);
        assert_eq!(LayerMask::empty(dotp).len(), 0);
    }

    #[test]
    fn markers_and_second_namespaces_belong_to_one_layer_each() {
        assert_eq!(Layer::Base.marker_path(), None);
        assert_eq!(
            Layer::Addon2.marker_path().as_deref(),
            Some("addon2/data/addon2.xml")
        );
        assert_eq!(
            Layer::Dlc.marker_path().as_deref(),
            Some("dlc/data/dlc.xml")
        );
        // A user mod has no marker in the three installs, and no install ships the folder.
        assert_eq!(Layer::Mod.marker_path(), None);
        assert_eq!(Layer::Mod.database_path(), "mod/data/GameData.cff");
        assert_eq!(Layer::Mod.save_dir_key(), Some("savedir_mod"));
        assert_eq!(Layer::Mod.player_template_key(), None);
        assert_eq!(Layer::Mod.intro_video(), Some("mod/video/intro_*.bik"));
        let with_survival: Vec<Layer> = Layer::ALL
            .into_iter()
            .filter(|l| l.survival_database().is_some())
            .collect();
        assert_eq!(with_survival, [Layer::Addon3]);
    }
}
