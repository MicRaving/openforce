// SPDX-License-Identifier: GPL-3.0-or-later
//! Script files: the install's paks, read through the virtual file system.
//!
//! The shipped scripts are compiled Lua 4.0 chunks inside the paks (`script/...`, `object/...`);
//! `config.lua` is a loose file in the install root. Nothing here writes or caches game data.

use std::path::{Path, PathBuf};

use sf_io::vfs::Vfs;

/// The files a script run can reach.
pub struct ScriptFiles {
    vfs: Vfs,
    root: PathBuf,
    /// The keys the install's own paks serve, before the mods and the overlay: a mod script
    /// with one of these keys shadows a base file and must not also run as an event script.
    base: std::collections::BTreeSet<String>,
}

impl ScriptFiles {
    /// Mount every `pak/*.pak` of the install in the engine's numeric order (`sf2` before
    /// `sf10`), so later archives win.
    pub fn open(install: &Path) -> Result<ScriptFiles, String> {
        Self::open_overlaid(install, None)
    }

    /// [`ScriptFiles::open`] with a campaign payload mounted **over** the paks (MOD-02-20): the
    /// overlay is a read-only directory whose files shadow the install's by the VFS rule that a
    /// later mount wins, so a self-contained campaign's `script\...` and
    /// `figure_template\starterkit\...` are the ones the scripts see. Loose install files stay
    /// reachable through the install root as before.
    pub fn open_overlaid(install: &Path, overlay: Option<&Path>) -> Result<ScriptFiles, String> {
        Self::open_mounted(install, &|_| {}, overlay)
    }

    /// [`ScriptFiles::open_overlaid`] with a hook that mounts more sources **after the paks and
    /// before the campaign overlay**: the app passes the mod set's script folders and packages
    /// there, in load order (the later mount wins), so a mod's `script/p63/n0.lua` shadows the
    /// install's copy (`docs/MODS.md` 4). The scriptapi crate sits below `sf-mod` and cannot name
    /// the mod set itself.
    pub fn open_mounted(
        install: &Path,
        mods: &dyn Fn(&mut Vfs),
        overlay: Option<&Path>,
    ) -> Result<ScriptFiles, String> {
        let mut vfs = Vfs::new();
        // The base paks, or a packed install's `base.ofpak` (the same names): the shipped
        // scripts are compiled Lua 4.0 chunks inside them (`script/...`, `object/...`).
        sf_assets::gamedata::mount_install_base(&mut vfs, install, "")
            .map_err(|e| format!("cannot mount {}: {e}", install.display()))?;
        let base = vfs.keys().into_iter().map(str::to_string).collect();
        mods(&mut vfs);
        if let Some(overlay) = overlay {
            vfs.add_directory("", overlay).map_err(|e| {
                format!(
                    "cannot mount the campaign overlay {}: {e:?}",
                    overlay.display()
                )
            })?;
        }
        Ok(ScriptFiles {
            vfs,
            root: install.to_path_buf(),
            base,
        })
    }

    /// The bytes of a script, by the path a script spells (`script\x.lua` and `script/X.lua`
    /// are the same file). The paks come first, then a loose file under the install root.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let unified = name.replace('\\', "/");
        if let Ok(bytes) = self.vfs.read_virtual(&unified) {
            return Some(bytes);
        }
        let loose = self.root.join(&unified);
        std::fs::read(loose).ok()
    }

    /// The paths the paks hold under `prefix` (normalised: lower case, `/`), sorted.
    pub fn list(&self, prefix: &str) -> Vec<String> {
        let prefix = sf_io::vfs::normalise(prefix);
        self.vfs
            .keys()
            .into_iter()
            .filter(|k| k.starts_with(&prefix))
            .map(str::to_string)
            .collect()
    }

    /// Whether `read` would find the file.
    pub fn exists(&self, name: &str) -> bool {
        let unified = name.replace('\\', "/");
        self.vfs.resolve(&unified).is_some() || self.root.join(&unified).is_file()
    }

    /// Whether the **install** serves `name` (the paks or a loose install file), without the
    /// mods and the campaign overlay: a mod script with this key shadows a base file.
    pub fn base_exists(&self, name: &str) -> bool {
        let unified = sf_io::vfs::normalise(name);
        self.base.contains(&unified) || self.root.join(&unified).is_file()
    }

    /// The source of a module `name` that `asking` (a script key) requires, read through
    /// the same mounted file set the script itself came from.
    ///
    /// Resolution is relative to the requiring file's own folder -
    /// `<dir>/<name with dots as separators>.lua`, then `<dir>/<name>/init.lua` - which is
    /// the sandbox: a module cannot name `..`, an absolute path, a drive, or a file of
    /// another mod's folder. The returned key is the resolved virtual path, so
    /// `package.loaded` keeps two mods' modules of the same name apart.
    pub fn module_source(&self, asking: &str, name: &str) -> Option<sf_lua::LoadedModule> {
        let name = name.replace('\\', "/");
        let parts: Vec<&str> = name.split('/').collect();
        if parts
            .iter()
            .any(|p| !p.is_empty() && (*p == ".." || *p == "." || p.contains(':')))
        {
            return None;
        }
        let rel: Vec<String> = parts
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| p.replace('.', "/"))
            .collect();
        if rel.is_empty() {
            return None;
        }
        let rel = rel.join("/");
        let asking = asking.replace('\\', "/");
        let dir = asking.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        for cand in [format!("{dir}/{rel}.lua"), format!("{dir}/{rel}/init.lua")] {
            let key = cand.trim_start_matches('/').to_string();
            if let Some(source) = self.read(&key) {
                return Some(sf_lua::LoadedModule { key, source });
            }
        }
        None
    }
}
