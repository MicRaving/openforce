// SPDX-License-Identifier: GPL-3.0-or-later
//! The exe's icon and VERSIONINFO (`assets/icon`, embedded on Windows; a no-op elsewhere).

#[path = "../../assets/icon/embed_icon.rs"]
mod embed_icon;

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    embed_icon::embed_exe(
        &root,
        &embed_icon::ExeInfo {
            // The launcher is called OpenForce on its window title, its usage text and its Play
            // screen (`SETUP-01-18-1`); Explorer's Details tab says the same, and the file name
            // stays `openforce-setup.exe`, which the copy stage and the shortcuts depend on.
            product: "OpenForce",
            description: "OpenForce Setup and Launcher",
            original: "openforce-setup.exe",
            version: env!("CARGO_PKG_VERSION"),
        },
    );
    println!("cargo:rerun-if-changed=build.rs");
}
