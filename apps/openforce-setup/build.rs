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
    embed_included_mod(&root);
    println!("cargo:rerun-if-changed=build.rs");
}

/// Every file of `assets/mods/restored-content/` as `(path under the mod, bytes)`, in path order:
/// `src/included.rs` includes the generated list and writes the files as one `.ofpak` package. A
/// tree without the folder (a source package) embeds nothing, and the setup then offers no mod.
fn embed_included_mod(root: &std::path::Path) {
    use std::fmt::Write;
    fn walk(
        dir: &std::path::Path,
        base: &std::path::Path,
        out: &mut Vec<(String, std::path::PathBuf)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                out.push((rel.to_string_lossy().replace('\\', "/"), path.clone()));
            }
        }
    }
    let dir = root.join("assets").join("mods").join("restored-content");
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files);
    files.sort();
    let mut text = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (rel, path) in &files {
        let _ = writeln!(
            text,
            "    ({rel:?}, include_bytes!({:?})),",
            path.to_string_lossy()
        );
    }
    text.push_str("];\n");
    let out =
        std::path::Path::new(&std::env::var("OUT_DIR").unwrap_or_default()).join("included_mod.rs");
    let _ = std::fs::write(out, text);
    println!("cargo:rerun-if-changed={}", dir.display());
}
