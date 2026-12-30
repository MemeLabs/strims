// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! This device's preferences, in a file of its own: they don't follow the
//! profile.

use std::path::PathBuf;

use gtk::glib::KeyFile;
use strims_video::text::CueKind;

const GROUP: &str = "strims";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// The file they are kept in, if any.
    pub path: Option<PathBuf>,
    pub scheme: Scheme,
    pub chat_left: bool,
    pub show_chat: bool,
    /// The network rail shows names.
    pub wide_nav: bool,
    pub volume: f64,
    pub muted: bool,
    /// The cues shown over a stream that has some.
    pub captions: Option<CueKind>,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs {
            path: None,
            scheme: Scheme::System,
            chat_left: false,
            show_chat: true,
            wide_nav: false,
            volume: 1.0,
            muted: false,
            captions: None,
        }
    }
}

impl Prefs {
    /// Those in the file at `path`; the default for each it lacks.
    pub fn load(path: PathBuf) -> Prefs {
        let file = KeyFile::new();
        let _ = file.load_from_file(&path, gtk::glib::KeyFileFlags::NONE);
        let defaults = Prefs::default();
        let flag = |key, default| file.boolean(GROUP, key).unwrap_or(default);
        Prefs {
            scheme: match file.string(GROUP, "scheme").as_deref() {
                Ok("light") => Scheme::Light,
                Ok("dark") => Scheme::Dark,
                _ => Scheme::System,
            },
            chat_left: flag("chat-left", defaults.chat_left),
            show_chat: flag("show-chat", defaults.show_chat),
            wide_nav: flag("wide-nav", defaults.wide_nav),
            volume: file
                .double(GROUP, "volume")
                .ok()
                .filter(|v| v.is_finite())
                .map_or(defaults.volume, |v| v.clamp(0.0, 1.0)),
            muted: flag("muted", defaults.muted),
            captions: match file.string(GROUP, "captions").as_deref() {
                Ok("subtitles") => Some(CueKind::Subtitles),
                Ok("captions") => Some(CueKind::Captions),
                _ => None,
            },
            path: Some(path),
        }
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let file = KeyFile::new();
        let scheme = match self.scheme {
            Scheme::System => "system",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        };
        file.set_string(GROUP, "scheme", scheme);
        file.set_boolean(GROUP, "chat-left", self.chat_left);
        file.set_boolean(GROUP, "show-chat", self.show_chat);
        file.set_boolean(GROUP, "wide-nav", self.wide_nav);
        file.set_double(GROUP, "volume", self.volume);
        file.set_boolean(GROUP, "muted", self.muted);
        let captions = match self.captions {
            Some(CueKind::Subtitles) => "subtitles",
            Some(CueKind::Captions) => "captions",
            None => "off",
        };
        file.set_string(GROUP, "captions", captions);
        if let Err(e) = file.save_to_file(path) {
            tracing::warn!(error = %e, "couldn't save the preferences");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_and_bad_values_dont() {
        let path = std::env::temp_dir().join(format!("strims-prefs-{}", std::process::id()));
        let prefs = Prefs {
            path: Some(path.clone()),
            scheme: Scheme::Dark,
            chat_left: true,
            volume: 0.25,
            captions: Some(CueKind::Captions),
            ..Prefs::default()
        };
        prefs.save();
        assert_eq!(Prefs::load(path.clone()), prefs);
        let _ = std::fs::write(&path, "[strims]\nvolume=nan\nscheme=7\n");
        let loaded = Prefs::load(path.clone());
        assert_eq!((loaded.volume, loaded.scheme), (1.0, Scheme::System));
        let _ = std::fs::remove_file(path);
    }
}
