// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The emoji, by group, with what they are searched by and their skin tones.

use std::borrow::Cow;
use std::sync::LazyLock;

/// See emoji.py.
const TABLE: &str = include_str!("emoji.tsv");

/// The skin tones, `""` for none, and their names.
pub const TONES: [(&str, &str); 6] = [
    ("", "Default"),
    ("\u{1f3fb}", "Light"),
    ("\u{1f3fc}", "Medium light"),
    ("\u{1f3fd}", "Medium"),
    ("\u{1f3fe}", "Medium dark"),
    ("\u{1f3ff}", "Dark"),
];

#[derive(Debug, PartialEq, Eq)]
pub struct Emoji {
    text: &'static str,
    pub name: &'static str,
    /// Its search words, spaced.
    tags: &'static str,
    /// It with a `~` in place of each skin tone, if it takes one.
    toned: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Group {
    pub key: &'static str,
    pub title: &'static str,
    pub emoji: Vec<Emoji>,
}

static GROUPS: LazyLock<Vec<Group>> = LazyLock::new(|| {
    let mut groups: Vec<Group> = Vec::new();
    for line in TABLE.lines().filter(|l| !l.starts_with("##")) {
        let mut cells = line.strip_prefix("# ").unwrap_or(line).split('\t');
        let (Some(first), Some(name)) = (cells.next(), cells.next()) else {
            continue;
        };
        if line.starts_with("# ") {
            groups.push(Group {
                key: first,
                title: name,
                emoji: Vec::new(),
            });
        } else if let Some(group) = groups.last_mut() {
            group.emoji.push(Emoji {
                text: first,
                name,
                tags: cells.next().unwrap_or_default(),
                toned: cells.next(),
            });
        }
    }
    groups
});

pub fn groups() -> &'static [Group] {
    &GROUPS
}

impl Emoji {
    /// Whether its name or a tag holds `query`, which is in lower case.
    pub fn matches(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.tags.split(' ').any(|t| t.contains(query))
    }

    /// It in a skin tone of [`TONES`], if it takes one.
    pub fn in_tone(&self, tone: &str) -> Cow<'static, str> {
        let known = TONES.iter().any(|(t, _)| *t == tone) && !tone.is_empty();
        match self.toned.filter(|_| known) {
            Some(toned) => Cow::Owned(toned.replace('~', tone)),
            None => Cow::Borrowed(self.text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str) -> Vec<&'static Emoji> {
        let all = groups().iter().flat_map(|g| &g.emoji);
        all.filter(|e| e.matches(query)).collect()
    }

    #[test]
    fn the_table_is_whole() {
        assert_eq!(groups().len(), 9);
        let count: usize = groups().iter().map(|g| g.emoji.len()).sum();
        assert_eq!(count, 1923);
        let empty = |e: &&Emoji| e.text.is_empty() || e.name.is_empty();
        assert!(groups().iter().all(|g| !g.emoji.iter().any(|e| empty(&e))));
        assert_eq!(found("keycap: #").len(), 1);
    }

    #[test]
    fn names_and_tags_are_searched() {
        assert!(found("waving hand").iter().any(|e| e.text == "👋"));
        assert!(found("ttyl").iter().any(|e| e.text == "👋"));
        assert!(found("no such emoji").is_empty());
    }

    #[test]
    fn tones_go_where_they_belong() {
        let of = |name: &str, tone| {
            let e = found(name).into_iter().find(|e| e.name == name);
            e.map(|e| e.in_tone(tone).into_owned()).unwrap_or_default()
        };
        assert_eq!(of("waving hand", "\u{1f3fd}"), "👋🏽");
        assert_eq!(of("waving hand", ""), "👋");
        assert_eq!(of("waving hand", "x"), "👋");
        assert_eq!(of("hand with fingers splayed", "\u{1f3fb}"), "🖐🏻");
        assert_eq!(of("woman technologist", "\u{1f3ff}"), "👩🏿‍💻");
        assert_eq!(of("pizza", "\u{1f3ff}"), "🍕");
    }
}
