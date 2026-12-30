// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Chat threads: a room's or a whisper thread's messages, and a room's
//! assets.

use std::collections::{BTreeMap, VecDeque};

use strims_proto::chat::v1::ui_config::{ShowRemoved, UserPresenceIndicator};
use strims_proto::chat::v1::{
    AssetBundle, Emote, Message, MessageState, Modifier, Tag, UiConfig, UiConfigHighlight,
    UiConfigIgnore, UiConfigTag, WhisperRecord, watch_ui_config_response,
};
use strims_proto::network::v1::directory::FrontendGetUsersResponse;
use strims_proto::r#type::Image;

/// The settings a profile starts with.
pub fn default_config() -> UiConfig {
    UiConfig {
        show_flair_icons: true,
        timestamp_format: "HH:mm".into(),
        max_lines: 1024,
        notification_whisper: true,
        notification_highlight: true,
        highlight: true,
        show_removed: ShowRemoved::Remove.into(),
        show_whispers_in_chat: true,
        notification_timeout: true,
        autocomplete_helper: true,
        autocomplete_emote_preview: true,
        animate_forever: true,
        formatter_green: true,
        formatter_emote: true,
        formatter_combo: true,
        emote_modifiers: true,
        shorten_links: true,
        normalize_alias_case: true,
        user_presence_indicator: UserPresenceIndicator::Bar.into(),
        replicate: true,
        ..Default::default()
    }
}

/// The chat settings, and what the user marked peers with, by peer key.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub config: UiConfig,
    pub highlights: BTreeMap<Vec<u8>, UiConfigHighlight>,
    pub tags: BTreeMap<Vec<u8>, UiConfigTag>,
    pub ignores: BTreeMap<Vec<u8>, UiConfigIgnore>,
    /// The config the node has.
    stored: UiConfig,
    /// A change is on its way to the node, and one made since waits.
    saving: bool,
    unsaved: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            config: default_config(),
            highlights: BTreeMap::new(),
            tags: BTreeMap::new(),
            ignores: BTreeMap::new(),
            stored: default_config(),
            saving: false,
            unsaved: false,
        }
    }
}

impl Settings {
    pub fn apply(&mut self, event: watch_ui_config_response::Config) {
        use watch_ui_config_response::Config;
        match event {
            Config::UiConfig(c) => {
                self.stored = c;
                // It may be older than what is being saved.
                if !self.saving {
                    self.config = self.stored.clone();
                }
            }
            Config::UiConfigHighlight(h) => {
                self.highlights.insert(h.peer_key.clone(), h);
            }
            Config::UiConfigHighlightDelete(h) => {
                self.highlights.remove(&h.peer_key);
            }
            Config::UiConfigTag(t) => {
                self.tags.insert(t.peer_key.clone(), t);
            }
            Config::UiConfigTagDelete(t) => {
                self.tags.remove(&t.peer_key);
            }
            Config::UiConfigIgnore(i) => {
                self.ignores.insert(i.peer_key.clone(), i);
            }
            Config::UiConfigIgnoreDelete(i) => {
                self.ignores.remove(&i.peer_key);
            }
        }
    }

    /// Changes the config, and returns it to be saved; `None` if one is being
    /// saved, which this one is to follow.
    pub fn change(&mut self, f: impl FnOnce(&mut UiConfig)) -> Option<UiConfig> {
        f(&mut self.config);
        self.unsaved = true;
        if self.saving { None } else { self.next_save() }
    }

    /// The config to save next; `None` once all changes are.
    pub fn next_save(&mut self) -> Option<UiConfig> {
        self.saving = std::mem::take(&mut self.unsaved);
        self.saving.then(|| self.config.clone())
    }

    /// The node has `config`, or for `None` refused it: the changes in it go,
    /// unless a later one is still to be saved with them.
    pub fn saved(&mut self, config: Option<UiConfig>) {
        match config {
            Some(c) => self.stored = c,
            None if !self.unsaved => self.config = self.stored.clone(),
            None => {}
        }
    }

    /// Whether the user ignores the message's author, or with harsh ignore
    /// anyone it mentions.
    pub fn ignores(&self, m: &Message) -> bool {
        self.ignores.contains_key(&m.peer_key)
            || self.config.ignore_mentions
                && m.entities
                    .iter()
                    .flat_map(|e| &e.nicks)
                    .any(|n| self.ignores.contains_key(&n.peer_key))
    }

    /// Whether `m` stands out to the user with the key `own`: it mentions
    /// them, holds a phrase they chose, or is from a peer they highlight.
    pub fn highlights(&self, m: &Message, own: &[u8]) -> bool {
        if m.peer_key == own {
            return false;
        }
        let mentioned = self.config.highlight
            && m.entities
                .iter()
                .flat_map(|e| &e.nicks)
                .any(|n| n.peer_key == own);
        let phrase = self
            .config
            .custom_highlight
            .iter()
            .any(|h| !h.is_empty() && m.body.contains(h));
        mentioned || phrase || self.highlights.contains_key(&m.peer_key)
    }
}

/// What a view of a thread's messages does to follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Append,
    ReplaceLast,
    /// The first `n` messages went, after one was appended.
    Prune(usize),
    Reset,
}

/// A thread's messages, the oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Messages(VecDeque<Message>);

impl Messages {
    /// Adds a room's message. A combo replaces the message it continues.
    /// Once there are twice `max` messages, they are cut to `max`, unless
    /// the user is `reading` back.
    pub fn push(&mut self, m: Message, max: usize, reading: bool) -> Change {
        if combo(&m).is_some() && !self.0.is_empty() {
            self.0.pop_back();
            self.0.push_back(m);
            return Change::ReplaceLast;
        }
        self.0.push_back(m);
        let max = max.max(1);
        if !reading && self.0.len() > 2 * max {
            let over = self.0.len() - max;
            self.0.drain(..over);
            return Change::Prune(over);
        }
        Change::Append
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Message> + ExactSizeIterator {
        self.0.iter()
    }

    pub fn last(&self) -> Option<&Message> {
        self.0.back()
    }
}

impl FromIterator<Message> for Messages {
    fn from_iter<I: IntoIterator<Item = Message>>(iter: I) -> Messages {
        Messages(iter.into_iter().collect())
    }
}

/// How many hits a combo message has.
pub fn combo(m: &Message) -> Option<u32> {
    match m.entities.as_ref()?.emotes.as_slice() {
        [e] if e.combo > 0 => Some(e.combo),
        _ => None,
    }
}

/// Whether sending the message's body again makes or extends a combo.
pub fn can_combo(m: &Message) -> bool {
    combo(m).is_some()
        || m.entities
            .as_ref()
            .and_then(|e| e.emotes.first())
            .is_some_and(|e| e.can_combo)
}

/// A room's name, icon, emotes and tags, from its server's asset bundles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assets {
    pub name: String,
    pub icon: Option<Image>,
    pub emotes: BTreeMap<u64, Emote>,
    pub modifiers: BTreeMap<u64, Modifier>,
    pub tags: BTreeMap<u64, Tag>,
}

impl Assets {
    /// Applies a bundle: a delta over those before it, else in their place.
    pub fn apply(&mut self, b: AssetBundle) {
        if !b.is_delta {
            self.emotes.clear();
            self.modifiers.clear();
            self.tags.clear();
        }
        for id in &b.removed_ids {
            self.emotes.remove(id);
            self.modifiers.remove(id);
            self.tags.remove(id);
        }
        self.emotes.extend(b.emotes.into_iter().map(|e| (e.id, e)));
        self.modifiers
            .extend(b.modifiers.into_iter().map(|m| (m.id, m)));
        self.tags.extend(b.tags.into_iter().map(|t| (t.id, t)));
        if let Some(room) = b.room {
            self.name = room.name;
        }
        if b.icon.is_some() {
            self.icon = b.icon;
        }
    }

    pub fn emote(&self, name: &str) -> Option<&Emote> {
        self.emotes.values().find(|e| e.name == name)
    }

    /// The emotes by name.
    pub fn sorted(&self) -> Vec<&Emote> {
        let mut emotes: Vec<&Emote> = self.emotes.values().collect();
        emotes.sort_by_cached_key(|e| e.name.to_lowercase());
        emotes
    }

    /// Whether the message has a tag the room marks sensitive.
    pub fn is_sensitive(&self, m: &Message) -> bool {
        m.entities.iter().flat_map(|e| &e.tags).any(|t| {
            self.tags
                .values()
                .any(|tag| tag.sensitive && tag.name == t.name)
        })
    }
}

/// A whisper thread's records by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Whispers(BTreeMap<u64, WhisperRecord>);

impl Whispers {
    pub fn put(&mut self, record: WhisperRecord) {
        self.0.insert(record.id, record);
    }

    pub fn remove(&mut self, id: u64) {
        self.0.remove(&id);
    }

    /// The network the newest went over.
    pub fn network_key(&self) -> Option<Vec<u8>> {
        self.0
            .values()
            .filter(|r| !r.network_key.is_empty())
            .max_by_key(|r| r.message.as_ref().map_or(0, |m| m.server_time))
            .map(|r| r.network_key.clone())
    }

    /// The messages in the order they were sent, and each one's state.
    pub fn messages(&self) -> Vec<(&Message, MessageState)> {
        let mut messages: Vec<_> = self
            .0
            .values()
            .filter_map(|r| Some((r.message.as_ref()?, r.state())))
            .collect();
        messages.sort_by_key(|(m, _)| m.server_time);
        messages
    }
}

/// The keys of the networks a peer is on, those of its first name first.
pub fn peer_networks(users: &FrontendGetUsersResponse, peer_key: &[u8]) -> Vec<Vec<u8>> {
    users
        .users
        .iter()
        .filter(|u| u.peer_key == peer_key)
        .flat_map(|u| &u.aliases)
        .flat_map(|a| &a.network_ids)
        .filter_map(|id| Some(users.networks.get(id)?.key.clone()))
        .collect()
}

/// The network to whisper to a peer over: of those it is `on`, or of the
/// user's while it is away, the `last` one used, else the first.
pub fn whisper_network(on: &[Vec<u8>], last: Option<&[u8]>, mine: &[Vec<u8>]) -> Vec<u8> {
    let among = if on.is_empty() { mine } else { on };
    last.filter(|l| among.iter().any(|n| n == l))
        .or(among.first().map(Vec::as_slice))
        .unwrap_or_default()
        .to_vec()
}

/// What the composer completes the word before the caret to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub text: String,
    /// What it is, or takes.
    pub detail: String,
}

/// The completions of `word`, the word typed so far, the best first: a
/// command after a slash at the message's `start`, a nick after `@`, else
/// emotes and nicks from two letters on, and modifiers after an emote's
/// colon.
pub fn complete(
    word: &str,
    start: bool,
    assets: &Assets,
    nicks: &[String],
    max: usize,
) -> Vec<Completion> {
    let entry = |text: String, detail: &str| Completion {
        text,
        detail: detail.to_owned(),
    };
    let mut found: Vec<(bool, Completion)> = Vec::new();
    let mut search = |query: &str, name: &str, c: Completion| {
        let (query, name) = (query.to_lowercase(), name.to_lowercase());
        if name.contains(&query) {
            found.push((!name.starts_with(&query), c));
        }
    };
    if let Some(query) = word.strip_prefix('/').filter(|_| start) {
        for (name, takes) in crate::command::COMMANDS {
            search(query, name, entry(format!("/{name}"), takes));
        }
    } else if let Some((emote, query)) = word
        .rsplit_once(':')
        .filter(|(e, _)| assets.emote(e.split(':').next().unwrap_or(e)).is_some())
    {
        for m in assets.modifiers.values().filter(|m| !m.internal) {
            search(
                query,
                &m.name,
                entry(format!("{emote}:{}", m.name), "modifier"),
            );
        }
    } else {
        let at = word.strip_prefix('@');
        let query = at.unwrap_or(word);
        if at.is_none() && query.chars().count() < 2 {
            return Vec::new();
        }
        if at.is_none() {
            for e in assets.emotes.values() {
                search(query, &e.name, entry(e.name.clone(), "emote"));
            }
        }
        let prefix = if at.is_some() { "@" } else { "" };
        for n in nicks {
            search(query, n, entry(format!("{prefix}{n}"), "user"));
        }
    }
    found.sort_by_cached_key(|(inner, c)| (*inner, c.text.to_lowercase()));
    found.dedup_by(|a, b| a.1.text == b.1.text);
    found.into_iter().take(max).map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests {
    use strims_proto::chat::v1::message::{Entities, entities};

    use super::*;

    fn message(body: &str, combo: u32) -> Message {
        Message {
            body: body.into(),
            entities: Some(Entities {
                emotes: vec![entities::Emote {
                    name: body.into(),
                    combo,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn emote(id: u64, name: &str) -> Emote {
        Emote {
            id,
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn combos_replace_and_old_messages_go_unless_read() {
        let mut m = Messages::default();
        assert_eq!(m.push(message("PEPE", 0), 2, false), Change::Append);
        assert_eq!(m.push(message("PEPE", 2), 2, false), Change::ReplaceLast);
        assert_eq!(m.len(), 1);
        for _ in 0..4 {
            assert_eq!(m.push(message("a", 0), 2, true), Change::Append);
        }
        assert_eq!(m.push(message("b", 0), 2, false), Change::Prune(4));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn asset_deltas_build_on_the_bundle_before() {
        let mut a = Assets::default();
        a.apply(AssetBundle {
            emotes: vec![emote(1, "a"), emote(2, "b")],
            ..Default::default()
        });
        a.apply(AssetBundle {
            is_delta: true,
            removed_ids: vec![1],
            emotes: vec![emote(3, "A")],
            ..Default::default()
        });
        assert_eq!(a.sorted().iter().map(|e| e.id).collect::<Vec<_>>(), [3, 2]);
        a.apply(AssetBundle::default());
        assert!(a.emotes.is_empty());
    }

    #[test]
    fn completions_put_prefixes_first() {
        let mut a = Assets::default();
        a.apply(AssetBundle {
            emotes: vec![emote(1, "MonkaPep"), emote(2, "PEPE"), emote(3, "PepoG")],
            modifiers: vec![Modifier {
                id: 9,
                name: "spin".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let nicks = ["pepper".to_owned()];
        let of = |word, start| {
            complete(word, start, &a, &nicks, 10)
                .into_iter()
                .map(|c| c.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(of("pep", true), ["PEPE", "PepoG", "pepper", "MonkaPep"]);
        assert_eq!(of("@pep", false), ["@pepper"]);
        assert_eq!(of("PEPE:s", false), ["PEPE:spin"]);
        assert_eq!(of("p", true), [""; 0]);
        assert!(of("/uni", true).contains(&"/unignore".to_owned()));
        assert_eq!(of("/uni", false), [""; 0]);
    }

    #[test]
    fn saves_keep_later_changes_and_undo_refused_ones() {
        use watch_ui_config_response::Config;
        let lines = |n| UiConfig {
            max_lines: n,
            ..default_config()
        };
        let mut s = Settings::default();
        assert_eq!(s.change(|c| c.max_lines = 64), Some(lines(64)));
        assert_eq!(s.change(|c| c.max_lines = 96), None, "one save at a time");
        s.apply(Config::UiConfig(lines(64)));
        assert_eq!(s.config, lines(96), "the first save's echo is old");
        s.saved(Some(lines(64)));
        assert_eq!(s.next_save(), Some(lines(96)));
        s.saved(None);
        assert_eq!((s.next_save(), &s.config), (None, &lines(64)));

        // A refused change goes with the next.
        assert_eq!(s.change(|c| c.max_lines = 128), Some(lines(128)));
        s.change(|c| c.highlight = false);
        s.saved(None);
        let next = s.next_save().unwrap_or_default();
        assert_eq!((next.max_lines, next.highlight), (128, false));
        s.saved(Some(next));
        assert_eq!(s.next_save(), None);
        s.apply(Config::UiConfig(lines(256)));
        assert_eq!(s.config, lines(256), "another device's");
    }

    #[test]
    fn whispers_go_where_the_peer_is() {
        let [a, b, c] = [vec![1], vec![2], vec![3]];
        let mine = [a.clone(), b.clone(), c.clone()];
        let of = |on: &[Vec<u8>], last: Option<&[u8]>| whisper_network(on, last, &mine);
        assert_eq!(of(&[b.clone(), c.clone()], None), b);
        assert_eq!(of(&[b.clone(), c.clone()], Some(&c)), c);
        assert_eq!(
            of(std::slice::from_ref(&b), Some(&c)),
            b,
            "it left that one"
        );
        assert_eq!(of(&[], Some(&c)), c, "it is away");
        assert_eq!(of(&[], Some(&[9])), a, "the user left that one");
        assert_eq!(whisper_network(&[], None, &[]), Vec::<u8>::new());
    }

    #[test]
    fn harsh_ignore_hides_mentions_too() {
        let mut s = Settings::default();
        s.ignores.insert(vec![1], UiConfigIgnore::default());
        let m = Message {
            peer_key: vec![2],
            entities: Some(Entities {
                nicks: vec![entities::Nick {
                    peer_key: vec![1],
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(!s.ignores(&m));
        s.config.ignore_mentions = true;
        assert!(s.ignores(&m));
        assert!(s.highlights(&m, &[1]));
        assert!(!s.highlights(&m, &[2]));
    }
}
