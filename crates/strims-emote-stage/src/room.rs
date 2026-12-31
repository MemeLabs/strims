// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A room's emotes and modifiers, as its asset bundles have them.

use std::collections::BTreeMap;
use std::sync::Arc;

use strims_base::time::Duration;
use strims_emote::{Image, MAX_MODIFIERS, Modifier, ModifierSource, SheetError, Sprite};
use strims_proto::chat::v1::emote_effect::Effect;
use strims_proto::chat::v1::{AssetBundle, Emote, EmoteScale, StyleSheet};

/// The most bytes of files and style sheets kept of a room; what comes after
/// is left out.
pub const MAX_ROOM_BYTES: usize = 128 << 20;
/// The most emotes, and the most modifiers, of a room.
const MAX_ENTRIES: usize = 8192;
/// The most images of an emote or a style sheet.
const MAX_IMAGES: usize = 64;
/// The most problems told of.
const MAX_PROBLEMS: usize = 256;

/// Something of a room's that doesn't show as it should.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The modifier or, for an emote's own style sheet, the emote.
    pub name: String,
    pub what: String,
}

struct Styles {
    /// The modifier's name, or its emote's.
    name: String,
    css: String,
    assets: BTreeMap<String, Image>,
    priority: i64,
    extra_wraps: u32,
    /// The emote these are the own styles of.
    own: Option<u64>,
    order: u64,
    /// Read when they're first used; none if they're refused.
    read: Option<Option<Arc<Modifier>>>,
}

struct Entry<T> {
    value: T,
    /// Among the room's, by when its id came.
    seat: u64,
    /// Another for each change.
    stamp: u64,
    bytes: usize,
}

struct Cast {
    name: String,
    images: Vec<(Image, f32)>,
    sprite: Option<Sprite>,
    /// By name, or its own.
    modifiers: Vec<Option<String>>,
    styles: Option<Styles>,
}

/// An emote with the modifiers it has where it was typed.
pub(crate) struct Resolved<'a> {
    pub stamp: u64,
    pub name: &'a str,
    pub images: &'a [(Image, f32)],
    pub sprite: Option<Sprite>,
    pub modifiers: Vec<Arc<Modifier>>,
    /// For each modifier.
    pub stamps: Vec<u64>,
}

/// A room's emotes and modifiers.
#[derive(Default)]
pub struct Room {
    emotes: BTreeMap<u64, Entry<Cast>>,
    modifiers: BTreeMap<u64, Entry<Styles>>,
    emote_names: BTreeMap<String, u64>,
    modifier_names: BTreeMap<String, u64>,
    /// Of what the entries hold.
    bytes: usize,
    clock: u64,
    problems: Vec<Problem>,
}

impl Room {
    pub fn new() -> Room {
        Room::default()
    }

    /// Takes a bundle: a delta over those before it, or one in their place.
    pub fn apply(&mut self, bundle: AssetBundle) {
        if !bundle.is_delta {
            self.emotes.clear();
            self.modifiers.clear();
            self.bytes = 0;
            self.problems.clear();
        }
        for id in &bundle.removed_ids {
            let emote = self.emotes.remove(id).map_or(0, |e| e.bytes);
            let modifier = self.modifiers.remove(id).map_or(0, |m| m.bytes);
            self.bytes -= emote + modifier;
        }
        for emote in bundle.emotes {
            let (id, bytes) = (emote.id, size_of_emote(&emote));
            let old = self.emotes.get(&id).map(|e| (e.bytes, e.seat));
            if let Some(entry) = self.entry(self.emotes.len(), old, &emote.name, bytes) {
                self.emotes.insert(id, entry.with(cast(emote)));
            }
        }
        for m in bundle.modifiers {
            let sheet = m.style_sheet.unwrap_or_default();
            let bytes = size_of(&sheet) + m.name.len();
            let old = self.modifiers.get(&m.id).map(|m| (m.bytes, m.seat));
            if let Some(entry) = self.entry(self.modifiers.len(), old, &m.name, bytes) {
                let order = entry.seat;
                let styles = styles(m.name, sheet, m.priority.into(), m.extra_wrap_count, order);
                self.modifiers.insert(m.id, entry.with(styles));
            }
        }
        // Of two with one name, the later one counts.
        fn names<T>(all: &BTreeMap<u64, Entry<T>>, name: fn(&T) -> &str) -> BTreeMap<String, u64> {
            let mut by_seat: Vec<_> = all
                .iter()
                .map(|(id, e)| (e.seat, name(&e.value), *id))
                .collect();
            by_seat.sort_unstable();
            by_seat
                .into_iter()
                .map(|(_, n, id)| (n.to_owned(), id))
                .collect()
        }
        self.emote_names = names(&self.emotes, |e| &e.name);
        self.modifier_names = names(&self.modifiers, |m| &m.name);
    }

    /// Makes room for an entry in place of an `old` one, given its bytes and
    /// seat, if there is any.
    fn entry(
        &mut self,
        count: usize,
        old: Option<(usize, u64)>,
        name: &str,
        bytes: usize,
    ) -> Option<Entry<()>> {
        let left = self.bytes - old.map_or(0, |(bytes, _)| bytes);
        if left.saturating_add(bytes) > MAX_ROOM_BYTES || (old.is_none() && count >= MAX_ENTRIES) {
            self.tell(name, "the room has too much".to_owned());
            return None;
        }
        self.bytes = left + bytes;
        self.clock += 1;
        Some(Entry {
            value: (),
            seat: old.map_or(self.clock, |(_, seat)| seat),
            stamp: self.clock,
            bytes,
        })
    }

    fn tell(&mut self, name: &str, what: String) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                name: name.to_owned(),
                what,
            });
        }
    }

    /// The style sheets used so far that are refused, and what of others
    /// isn't drawn.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The emote called `name` with its own modifiers and, after them, those
    /// typed.
    pub(crate) fn resolve(&mut self, name: &str, typed: &[String]) -> Option<Resolved<'_>> {
        let id = *self.emote_names.get(name)?;
        let own = &self.emotes.get(&id)?.value.modifiers;
        let named = own.iter().cloned();
        let named: Vec<Option<String>> = named.chain(typed.iter().cloned().map(Some)).collect();

        let mut modifiers: Vec<Arc<Modifier>> = Vec::new();
        let mut stamps = Vec::new();
        for name in named {
            let (stamp, read, problem) = match name {
                Some(name) => {
                    let id = self.modifier_names.get(&name);
                    let Some(entry) = id.and_then(|id| self.modifiers.get_mut(id)) else {
                        continue;
                    };
                    let (read, problem) = entry.value.read();
                    (entry.stamp, read, problem)
                }
                None => {
                    let entry = self.emotes.get_mut(&id)?;
                    let Some(styles) = &mut entry.value.styles else {
                        continue;
                    };
                    let (read, problem) = styles.read();
                    (entry.stamp, read, problem)
                }
            };
            if let Some(Problem { name, what }) = problem {
                self.tell(&name, what);
            }
            if let Some(read) = read
                && !stamps.contains(&stamp)
                && modifiers.len() < MAX_MODIFIERS
            {
                modifiers.push(read);
                stamps.push(stamp);
            }
        }
        let entry = self.emotes.get(&id)?;
        Some(Resolved {
            stamp: entry.stamp,
            name: &entry.value.name,
            images: &entry.value.images,
            sprite: entry.value.sprite,
            modifiers,
            stamps,
        })
    }
}

impl Entry<()> {
    fn with<T>(self, value: T) -> Entry<T> {
        Entry {
            value,
            seat: self.seat,
            stamp: self.stamp,
            bytes: self.bytes,
        }
    }
}

impl Styles {
    /// The modifier, and what's wrong with it when it's first read.
    fn read(&mut self) -> (Option<Arc<Modifier>>, Option<Problem>) {
        if let Some(read) = &self.read {
            return (read.clone(), None);
        }
        let parsed: Result<Modifier, SheetError> = match self.own {
            Some(id) => {
                Modifier::for_emote(id, &self.css, &self.assets, self.extra_wraps, self.order)
            }
            None => Modifier::parse(ModifierSource {
                name: &self.name,
                css: &self.css,
                assets: &self.assets,
                priority: self.priority,
                extra_wraps: self.extra_wraps,
                order: self.order,
            }),
        };
        let what = match &parsed {
            Ok(m) if m.unsupported().is_empty() => None,
            Ok(m) => Some(format!("skips {}", m.unsupported().join(", "))),
            Err(e) => Some(e.to_string()),
        };
        let name = self.name.clone();
        let read = parsed.ok().map(Arc::new);
        self.read = Some(read.clone());
        // What was read has all that's needed of them.
        self.css = String::new();
        self.assets = BTreeMap::new();
        (read, what.map(|what| Problem { name, what }))
    }
}

fn styles(name: String, sheet: StyleSheet, priority: i64, extra_wraps: u32, order: u64) -> Styles {
    let assets = sheet.assets.into_iter().take(MAX_IMAGES).map(|a| {
        let image = a.image.unwrap_or_default();
        // The rest of the sheet still counts if one can't be read.
        let image = later(image.data, image.width, image.height).or_else(nothing);
        (a.name, image)
    });
    Styles {
        name,
        css: sheet.css,
        assets: assets.filter_map(|(name, i)| Some((name, i?))).collect(),
        priority,
        extra_wraps,
        own: None,
        order,
        read: None,
    }
}

/// An image of a pixel that doesn't show.
fn nothing() -> Option<Image> {
    Image::from_rgba(1, 1, vec![0; 4]).ok()
}

fn later(file: Vec<u8>, width: u32, height: u32) -> Option<Image> {
    match file.starts_with(b"\x89PNG") {
        true => Image::later_png(file).ok(),
        false => Image::later(file, width, height).ok(),
    }
}

fn cast(emote: Emote) -> Cast {
    let mut out = Cast {
        images: Vec::new(),
        sprite: None,
        modifiers: Vec::new(),
        styles: None,
        name: emote.name,
    };
    for image in emote.images.into_iter().take(MAX_IMAGES) {
        let density = match image.scale() {
            EmoteScale::EmoteScale1x => 1.0,
            EmoteScale::EmoteScale2x => 2.0,
            EmoteScale::EmoteScale4x => 4.0,
        };
        if let Some(image) = later(image.data, image.width, image.height) {
            out.images.push((image, density));
        }
    }
    for effect in emote.effects.into_iter().filter_map(|e| e.effect) {
        match effect {
            Effect::SpriteAnimation(s) => {
                out.sprite = Some(Sprite {
                    frame_count: s.frame_count,
                    duration: Duration::from_millis(s.duration_ms.into()),
                    iteration_count: s.iteration_count,
                    end_on_frame: s.end_on_frame,
                    loop_forever: s.loop_forever,
                    alternate_direction: s.alternate_direction,
                });
            }
            Effect::DefaultModifiers(m) => {
                let left = MAX_MODIFIERS.saturating_sub(out.modifiers.len());
                out.modifiers
                    .extend(m.modifiers.into_iter().take(left).map(Some));
            }
            Effect::CustomCss(own) => {
                let sheet = own.style_sheet.unwrap_or_default();
                let order = after_modifiers(&out.name);
                let name = out.name.clone();
                out.styles = Some(Styles {
                    own: Some(emote.id),
                    ..styles(name, sheet, -1, own.extra_wrap_count, order)
                });
                if out.modifiers.len() < MAX_MODIFIERS && !out.modifiers.contains(&None) {
                    out.modifiers.push(None);
                }
            }
        }
    }
    out
}

/// Where an emote's own styles go in the room's order: after every
/// modifier's, by as much of the emotes' names as fits.
fn after_modifiers(name: &str) -> u64 {
    let rank = |b: u8| match b.to_ascii_lowercase() {
        b'_' => 1,
        d @ b'0'..=b'9' => 2 + u64::from(d - b'0'),
        l @ b'a'..=b'z' => 12 + u64::from(l - b'a'),
        _ => 63,
    };
    let ranks = name.bytes().map(rank).chain(std::iter::repeat(0));
    (1 << 63) | ranks.take(10).fold(0, |all, r| (all << 6) | r)
}

fn size_of(sheet: &StyleSheet) -> usize {
    let assets = sheet.assets.iter();
    let assets = assets.map(|a| a.name.len() + a.image.as_ref().map_or(0, |i| i.data.len()));
    sheet.css.len() + assets.sum::<usize>()
}

fn size_of_emote(emote: &Emote) -> usize {
    let effects = emote.effects.iter().filter_map(|e| e.effect.as_ref());
    let effects = effects.map(|e| match e {
        Effect::CustomCss(own) => own.style_sheet.as_ref().map_or(0, size_of),
        Effect::DefaultModifiers(m) => m.modifiers.iter().map(String::len).sum(),
        Effect::SpriteAnimation(_) => 0,
    });
    let images: usize = emote.images.iter().map(|i| i.data.len()).sum();
    emote.name.len() + images + effects.sum::<usize>()
}

#[cfg(test)]
#[path = "room_test.rs"]
mod tests;
