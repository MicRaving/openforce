// SPDX-License-Identifier: GPL-3.0-or-later
//! The text and speech languages (ours, LANG-01): which the install offers, which the settings
//! pick, and what changes when the player picks another without a restart.
//!
//! The text table holds seven languages in one file; the speech is one language per install plus
//! any language folder the player adds as `languages\<tag>\` beside the game (loose
//! `sound\speech\...` files and/or paks). The two settings are `Language.Text` and
//! `Language.Audio`, both defaulting to the install's own language.

use std::path::{Path, PathBuf};

use sf_data::language as lang;

use super::*;

/// What the shell remembers between two applications of the language settings.
#[derive(Debug, Default)]
pub(super) struct LangState {
    /// The speech language whose overlay the current sound system holds (`None`: not installed
    /// yet, e.g. the sound system was just started).
    pub(super) speech_applied: Option<u8>,
}

/// The folder a language's speech overlay lives in: `<install>\languages\<tag>`.
pub(super) fn overlay_dir(install: &Path, tag: &str) -> PathBuf {
    install.join("languages").join(tag)
}

/// The one-file form of a language: `<install>\languages\<tag>.ofpak` (owner 2026-12-05). Its
/// entries carry a `<tag>/` prefix, cut off when it is mounted.
fn language_pack(install: &Path, tag: &str) -> PathBuf {
    install.join("languages").join(format!("{tag}.ofpak"))
}

/// Whether a language folder holds speech: loose files under `sound\speech` or any `.pak`.
fn overlay_has_speech(dir: &Path) -> bool {
    if dir.join("sound").join("speech").is_dir() {
        return true;
    }
    std::fs::read_dir(dir).is_ok_and(|d| {
        d.filter_map(Result::ok).any(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pak"))
        })
    })
}

/// Whether a language's `.ofpak` holds speech: a `<tag>/sound/speech...` entry. The pack is read
/// through the same reader the game mounts it with, so a corrupt one is simply not offered.
fn pack_has_speech(install: &Path, tag: &str) -> bool {
    let pack = language_pack(install, tag);
    if !pack.is_file() {
        return false;
    }
    let Ok(archive) = sf_pack::Archive::open(&pack) else {
        return false;
    };
    let prefix = format!("{tag}/sound/speech");
    archive
        .entries()
        .iter()
        .any(|e| e.name.starts_with(&prefix))
}

/// The bit set of the languages that have speech here: the install's own plus every
/// `languages\<tag>` folder or `languages\<tag>.ofpak` pack that holds some.
fn scan_audio_languages(install: &Path) -> u32 {
    let mut mask = 0u32;
    for l in lang::LANGUAGES {
        if overlay_has_speech(&overlay_dir(install, l.tag)) || pack_has_speech(install, l.tag) {
            mask |= 1u32 << u32::from(l.index);
        }
    }
    mask
}

/// The bit set of the languages whose own font sheets (`font_fonttable_ru_...`) the art source
/// reads: from the install since patch 1.61, else from `languages\<tag>\texture\`.
fn scan_font_languages(install: &Path, corpus: Option<&Path>) -> u32 {
    let mut loader = super::art_loader(install, corpus);
    let mut mask = 0u32;
    for l in lang::LANGUAGES.iter().filter(|l| !l.font) {
        let stem = format!("font_fonttable_{}0512_10px", lang::font_prefix(l.index));
        if loader.texture(&stem).is_some() {
            mask |= 1u32 << u32::from(l.index);
        }
    }
    mask
}

/// A language overlay as a mount: its `.ofpak` (owner 2026-12-05), its paks (later over earlier)
/// and its loose tree, later sources over earlier ones.
fn overlay_mount(install: &Path, tag: &str) -> R<sf_io::vfs::Vfs> {
    let dir = overlay_dir(install, tag);
    let mut vfs = sf_io::vfs::Vfs::new();
    // The one-file form: entries `<tag>/...`, the prefix cut off so `sound/speech/...` resolves.
    let _ =
        sf_assets::gamedata::mount_archive_folder(&mut vfs, &language_pack(install, tag), tag, "");
    let mut paks: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    paks.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")));
    sf_render::art::sort_paks(&mut paks);
    for pak in paks {
        vfs.add_pak("", &pak)?;
    }
    if dir.is_dir() {
        vfs.add_directory("", &dir)?;
    }
    Ok(vfs)
}

/// The install's own language: `sound\speech\langid.lua`'s `ClientLanguage`, read from the loose
/// tree when it is there and from the paks otherwise. English when it cannot be read.
fn read_install_language(install: &Path, corpus: Option<&Path>) -> u8 {
    let rel = Path::new("sound").join("speech").join("langid.lua");
    for root in corpus.into_iter().chain(std::iter::once(install)) {
        if let Ok(text) = std::fs::read_to_string(root.join(&rel)) {
            if let Ok(id) = sf_audio::LangId::parse(&text) {
                return id.client_language.index();
            }
        }
    }
    let mut vfs = sf_io::vfs::Vfs::new();
    // The paks, or a packed install's `base.ofpak` (the same names).
    let _ = sf_assets::gamedata::mount_install_base(&mut vfs, install, "");
    sf_audio::LangId::from_mount(&vfs).map_or(lang::ENGLISH, |id| id.client_language.index())
}

impl Shell {
    /// At boot, once the text table is loaded: read the install's language, record which text and
    /// speech languages are present, and pick the languages the settings ask for.
    pub(super) fn init_languages(&mut self, db: Option<&sf_data::Database>) {
        let install = self.options.install.clone();
        let own = read_install_language(&install, self.options.corpus.as_deref());
        lang::set_install_language(own);
        lang::set_text_present(db.map_or(1 << own, lang::scan_text_languages));
        lang::set_audio_present(scan_audio_languages(&install));
        lang::set_font_present(scan_font_languages(
            &install,
            self.options.corpus.as_deref(),
        ));
        let (text, audio) = self.wanted_languages();
        lang::set_text_language(text);
        lang::set_audio_language(audio);
        self.note(format!(
            "language: the install is {}; text {}, speech {}",
            tag(own),
            tag(text),
            tag(audio)
        ));
    }

    /// The languages the settings ask for, each replaced by the install's own when its data is
    /// not here (a settings file moved from another machine, a removed overlay).
    fn wanted_languages(&self) -> (u8, u8) {
        let own = lang::install_language();
        let pick = |key: (&str, &str), usable: fn(u8) -> bool| {
            let want = self
                .settings
                .int(key.0, key.1, i32::from(own))
                .clamp(0, i32::from(u8::MAX));
            u8::try_from(want)
                .ok()
                .filter(|l| usable(*l))
                .unwrap_or(own)
        };
        (
            pick(sf_ui::options_language::TEXT_KEY, lang::text_selectable),
            pick(sf_ui::options_language::AUDIO_KEY, lang::audio_present),
        )
    }

    /// Carry the language settings into the running game: the text everywhere it is built from
    /// the table, the speech into the sound system. Cheap when nothing changed.
    pub(super) fn apply_language(&mut self) {
        let (text, audio) = self.wanted_languages();
        if lang::set_text_language(text) {
            self.note(format!("language: text is now {}", tag(text)));
            self.refresh_text_language();
        }
        if lang::set_audio_language(audio) {
            self.note(format!("language: speech is now {}", tag(audio)));
        }
        self.apply_speech_language();
    }

    /// Hand the sound system the current speech language's files.
    fn apply_speech_language(&mut self) {
        let audio = lang::audio_language();
        if self.sound.is_none() || self.lang.speech_applied == Some(audio) {
            return;
        }
        let overlay = if audio == lang::install_language() {
            None
        } else {
            match overlay_mount(&self.options.install, tag(audio)) {
                Ok(vfs) => Some((tag(audio).to_string(), vfs)),
                Err(e) => {
                    self.note(format!(
                        "language: cannot mount the {} speech: {e}; the install's speech plays",
                        tag(audio)
                    ));
                    None
                }
            }
        };
        if let Some(sound) = self.sound.as_mut() {
            sound.set_speech_overlay(overlay);
        }
        self.lang.speech_applied = Some(audio);
    }

    /// Rebuild what was made from the text table: the menu's strings, the screens built with
    /// them, and the running game's tables.
    pub(super) fn refresh_text_language(&mut self) {
        let Some(boot) = self.boot.as_mut() else {
            return;
        };
        let Some(db) = boot.catalogs.database.as_deref() else {
            return;
        };
        boot.strings = sf_ui::UiStrings::from_database(db, lang::text_language());
        // The screens that took the old strings are built again the next time they open.
        self.options_ui = None;
        // Russian and Polish draw with their own font sheets: the faces load again.
        self.ui_fonts = None;
        self.menu = None;
        self.pregame = None;
        // The warm worker took the old strings when it started: a new language starts it afresh
        // (`warm_screens`), or it would go on building the campaign and creation screens in the
        // old language (the pass in 6 languages showed "New Character" under a German menu).
        self.warmer = None;
        self.pending_pregame_picture = false;
        self.pending_pregame = None;
        self.pending_pregame_rows = false;
        self.pending_creator = None;
        self.pending_saveload = None;
        if self.game.is_none() {
            self.saveload = None;
        }
        if let Some(mut ui) = self.creator.take() {
            // Keep the 3-D preview (its pipelines are built once per session, J6).
            if ui.preview.is_some() {
                self.preview_cache = ui.preview.take().map(Box::new);
            }
        }
        self.warm_screens = WarmScreens::new();
        self.warm_creators = WarmCreators::new();
        self.warm_saveload.clear();
        self.warm_pregame_list = None;
        self.warm_custom = None;
        if let (Some(game), Some(boot)) = (self.game.as_deref_mut(), self.boot.as_ref()) {
            if let Some(db) = boot.catalogs.database.as_deref() {
                game.set_rts_texts(crate::play::RtsTexts::from_database(db));
                if let Some(ui) = game.ui_mut() {
                    ui.refresh_language(db, &boot.strings, boot.catalogs.spells.as_ref());
                }
            }
        }
    }
}

/// A language index's three-letter tag (`?` for an index the release does not have).
pub(super) fn tag(index: u8) -> &'static str {
    lang::language(index).map_or("?", |l| l.tag)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_language_folder_with_speech_is_found_and_mounts() {
        let root = std::env::temp_dir().join("openforce_lang_r60_scan");
        let _ = std::fs::remove_dir_all(&root);
        let speech = overlay_dir(&root, "ger").join("sound").join("speech");
        std::fs::create_dir_all(&speech).unwrap();
        std::fs::write(speech.join("darius001.mp3"), b"not audio").unwrap();
        // An empty folder is not a language.
        std::fs::create_dir_all(overlay_dir(&root, "fra")).unwrap();
        assert_eq!(scan_audio_languages(&root), 1 << 0);
        // The setup's own import writes converted `.opus` twins (SETUP-01-16): a folder holding
        // only those is still a language the options offer.
        let converted = overlay_dir(&root, "ita").join("sound").join("speech");
        std::fs::create_dir_all(&converted).unwrap();
        std::fs::write(converted.join("darius001.opus"), b"not audio").unwrap();
        assert_eq!(scan_audio_languages(&root), (1 << 0) | (1 << 4));
        let vfs = overlay_mount(&root, "ger").unwrap();
        assert_eq!(
            vfs.read_virtual("sound/speech/darius001.mp3").unwrap(),
            b"not audio"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The setup's one-file form (owner 2026-12-05): a `languages\<tag>.ofpak` holding
    /// `sound/speech` is a language the options offer and the sound system mounts, its `<tag>/`
    /// prefix cut off.
    #[test]
    fn a_language_pack_with_speech_is_found_and_mounts() {
        let root = std::env::temp_dir().join("openforce_lang_r28_pack");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("languages")).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::stored(
            "ger/sound/speech/darius001.opus".to_string(),
            b"not audio".to_vec(),
        ));
        writer.add(sf_pack::EntryInput::stored(
            "ger/speech.json".to_string(),
            br#"{"format":"openforce.language.v1","language":"ger"}"#.to_vec(),
        ));
        let bytes = writer.finish().unwrap();
        std::fs::write(language_pack(&root, "ger"), bytes).unwrap();
        assert_eq!(scan_audio_languages(&root), 1 << 0);
        let vfs = overlay_mount(&root, "ger").unwrap();
        assert_eq!(
            vfs.read_virtual("sound/speech/darius001.opus").unwrap(),
            b"not audio"
        );
        // A tag with no folder and no pack is not offered.
        assert_eq!(scan_audio_languages(&root) & (1 << 4), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_tags_are_the_releases_three_letters() {
        assert_eq!(tag(0), "ger");
        assert_eq!(tag(6), "pol");
        assert_eq!(tag(9), "?");
    }
}
