// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the three installs mount as one VFS per product (`docs/spec/SF2-PRODUCTS.md`).
//! A product whose install is absent is skipped.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf2_pak::{Campaign, Installs, Layer, Product, ProfileError};

#[test]
fn every_installed_product_mounts_its_own_stack() {
    let installs = Installs::from_env();
    if installs.available().is_empty() {
        eprintln!("skipped: set SPELLFORCE2_INSTALL (and _FID / _DOTP)");
        return;
    }
    for product in installs.available() {
        let mount = installs.open(product).unwrap();
        assert_eq!(mount.product(), product);
        // The mount holds the product's table in slot order, minus the user-mod slot when the
        // install carries no `mod` folder (none of the three does; SF2-ADDONS-LAYER-SLOTS).
        let mounted_required: Vec<Layer> = mount
            .layers()
            .iter()
            .copied()
            .filter(|layer| *layer != Layer::Mod)
            .collect();
        let table_required: Vec<Layer> = product
            .layers()
            .iter()
            .copied()
            .filter(|layer| *layer != Layer::Mod)
            .collect();
        assert_eq!(mounted_required, table_required, "{product:?}");
        assert!(
            product
                .layers()
                .iter()
                .filter(|layer| mount.layers().contains(layer))
                .eq(mount.layers().iter()),
            "{product:?}: the mount is not the table's order"
        );
        assert_eq!(
            mount.layers().contains(&Layer::Mod),
            mount.contains(&Layer::Mod.database_path()),
            "{product:?}: the mod slot mounts what the install carries"
        );
        for layer in mount.layers() {
            // Every mounted layer has its database, reachable loose or from an archive.
            let bytes = mount.read_database(*layer).unwrap().unwrap();
            assert!(
                bytes.len() > 20_000,
                "{product:?} {layer:?}: {} bytes",
                bytes.len()
            );
            assert_eq!(mount.slot_of(*layer), product.slot_of(*layer));
            // The installed marker of an add-on layer resolves (Gold keeps its one in a PAK).
            if let Some(marker) = layer.marker_path() {
                assert!(mount.contains(&marker), "{product:?}: {marker}");
            }
        }
        // A layer the product does not carry is not offered.
        if product == Product::Gold {
            assert!(mount.read_database(Layer::Addon2).is_none());
        }
    }
}

#[test]
fn campaign_maps_sit_in_the_layer_the_registry_names() {
    let installs = Installs::from_env();
    for campaign in Campaign::ALL {
        let Ok(mount) = installs.open_campaign(campaign) else {
            continue;
        };
        let info = campaign.info();
        let dir = format!("{}/map/{}/", info.layer.name(), info.map_dir).replace('/', "\\");
        let found = campaign_map_count(&mount, &dir, info.codes);
        eprintln!("{}: {found} maps under {dir}", campaign.name());
        assert!(found >= 1, "{}", campaign.name());
    }
}

/// Count the `pNNN_*.map` files of a folder that sit in a campaign's code range, loose or in an
/// archive (the survival folder holds one more map in a sub-folder).
fn campaign_map_count(mount: &sf2_pak::ProductMount, dir: &str, codes: (u32, u32)) -> usize {
    let mut names: std::collections::BTreeSet<String> = mount
        .mount()
        .keys()
        .into_iter()
        .filter(|k| k.starts_with(&dir.to_ascii_lowercase()))
        .map(str::to_string)
        .collect();
    let loose = mount.root().join(dir.replace('\\', "/"));
    if let Ok(read) = std::fs::read_dir(&loose) {
        for entry in read.flatten() {
            names.insert(format!(
                "{}{}",
                dir.to_ascii_lowercase(),
                entry.file_name().to_string_lossy().to_ascii_lowercase()
            ));
        }
    }
    names
        .iter()
        .filter(|n| n.ends_with(".map"))
        .filter(|n| {
            Campaign::from_map_name(n).is_some_and(|c| {
                (codes.0..=codes.1).contains(&code_of(n)) && c.info().codes == codes
            })
        })
        .count()
}

fn code_of(name: &str) -> u32 {
    let file = name.rsplit(['/', '\\']).next().unwrap();
    file[1..4].parse().unwrap()
}

#[test]
fn a_campaign_without_its_release_says_so() {
    let installs = Installs::from_env();
    // Pretend nothing is installed: the refusal names the product and the variable.
    let none = Installs::with_roots(None, None, None);
    let error = none.open_campaign(Campaign::DragonStorm).unwrap_err();
    assert!(matches!(
        error,
        ProfileError::NeedsInstall {
            product: Product::Gold,
            ..
        }
    ));
    assert!(error
        .to_string()
        .contains("needs Spellforce 2 Gold Edition"));
    assert!(error.to_string().contains("SPELLFORCE2_INSTALL"));
    let _ = installs;
}
