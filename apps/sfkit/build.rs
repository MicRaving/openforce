// SPDX-License-Identifier: GPL-3.0-or-later
//! The exe's icon and VERSIONINFO (`assets/icon`, embedded on Windows; a no-op elsewhere).

#[path = "../../assets/icon/embed_icon.rs"]
mod embed_icon;

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    embed_icon::embed_exe(
        &root,
        &embed_icon::ExeInfo {
            product: "OpenForce Tools",
            description: "OpenForce tools (sfkit)",
            original: "sfkit.exe",
            version: env!("CARGO_PKG_VERSION"),
        },
    );
    println!("cargo:rerun-if-changed=build.rs");
}
