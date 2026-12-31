// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What's on the screen: which emotes, since when, with which pictures.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use strims_base::time::Duration;
use strims_emote::{
    Beside, Drawn, Emote, Glyphs, Job, Layer, Layout, Modifier, Neighbors, Options, Pictures,
    Source, Spots, Texture,
};
use strims_proto::chat::v1::AssetBundle;

use crate::room::{Problem, Room};

/// The most rooms open, lines on the stage and pieces in a line; more of them
/// don't show.
const MAX_ROOMS: usize = 256;
const MAX_LINES: usize = 4096;
const MAX_PIECES: usize = 512;
/// The most modifiers typed on an emote that are looked at.
const MAX_TYPED: usize = 32;
/// The most emotes kept, once nothing shows them, for when something does.
const MAX_IDLE: usize = 64;
/// The most jobs given out at a time, and what they may cost together: later
/// ones can still be put before those that wait.
const MAX_SENT: usize = 64;
const MAX_SENT_COST: u64 = 2 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoomId(pub u64);

/// A line of a chat on the stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineId(pub u64);

/// An emote in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ViewId(pub u64);

/// What a stage may take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The bytes of the pictures kept, not counting the worker's.
    pub picture_bytes: usize,
    /// The drawing done in a second, in pixels times the steps each takes.
    /// Emotes that need more change less often.
    pub draw_rate: u64,
    /// The least time between two versions of a picture whose pixels change.
    pub redraw_interval: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            picture_bytes: 64 << 20,
            draw_rate: 64 << 20,
            redraw_interval: Duration::ZERO,
        }
    }
}

/// One of a line's elements; its text isn't told of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Emote {
        name: String,
        /// As typed after it.
        modifiers: Vec<String>,
    },
    /// Anything else, by its classes on the web: emotes can be styled by what
    /// they're beside.
    Element { classes: Vec<String> },
}

impl Piece {
    pub fn emote(name: &str, modifiers: &[&str]) -> Piece {
        Piece::Emote {
            name: name.to_owned(),
            modifiers: modifiers.iter().map(|&m| m.to_owned()).collect(),
        }
    }
}

/// How a line's emotes show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Show {
    /// Whether animations go on for as long as they show.
    pub animate_forever: bool,
    /// Whether typed modifiers count; an emote's own always do.
    pub modifiers: bool,
    /// Without it, emotes show as their styles have them without animations,
    /// under the pointer too.
    pub motion: bool,
}

impl Default for Show {
    fn default() -> Show {
        Show {
            animate_forever: false,
            modifiers: true,
            motion: true,
        }
    }
}

/// A line shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: LineId,
    /// For each piece, if it's an emote.
    pub views: Vec<Option<ViewId>>,
}

/// What a view shows.
#[derive(Clone, Debug)]
pub struct Frame {
    pub view: ViewId,
    /// Bottom first, from the top left corner of its [`Layout`].
    pub layers: Vec<Layer>,
    /// Whether some of it still has to be drawn, and shows as it was or not
    /// at all.
    pub is_late: bool,
}

/// An emote as it's styled; two alike are one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Look {
    emote: u64,
    modifiers: Vec<u64>,
    animate_forever: bool,
    hover: bool,
    still: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Nothing,
    Look(Look),
    Element(Vec<String>),
}

/// Which [`Emote`] it takes: a look in a room, and what's beside it if that
/// matters.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    room: RoomId,
    own: Look,
    before: Side,
    after: Side,
}

struct Shared {
    emote: Emote,
    users: usize,
    /// When it last had one.
    used: u64,
}

struct Script {
    room: RoomId,
    show: Show,
    pieces: Vec<Piece>,
    views: Vec<Option<ViewId>>,
    hovered: Option<ViewId>,
}

struct View {
    line: LineId,
    since: Duration,
    /// None if its room has no such emote.
    key: Option<Key>,
    spots: Spots,
    /// What drawing it has cost, for taking turns.
    spent: u64,
}

struct Wanted {
    view: ViewId,
    job: Job,
}

struct Sent {
    view: ViewId,
    job: Job,
    /// Every spot of every view that waits for it.
    spots: Vec<(ViewId, usize)>,
    cost: u64,
}

/// What can still be drawn, in the unit of [`Limits::draw_rate`].
struct Budget {
    left: i64,
    rate: i64,
    at: Option<Duration>,
}

impl Budget {
    /// The most saved up.
    fn full(&self) -> i64 {
        self.rate / 4
    }

    fn refill(&mut self, now: Duration) {
        let Some(at) = self.at.filter(|at| *at <= now) else {
            self.at = Some(now);
            return;
        };
        let gained = i128::from((now - at).as_nanos()) * i128::from(self.rate) / 1_000_000_000;
        if gained > 0 {
            let left = i128::from(self.left) + gained;
            self.left = i64::try_from(left).unwrap_or(i64::MAX).min(self.full());
            self.at = Some(now);
        }
    }

    /// What must be left for a job to go. A small one can go on credit, and so
    /// can one for what shows nothing yet; others are saved up for.
    fn needs(&self, job: &Job) -> i64 {
        let cost = i64::try_from(job.cost()).unwrap_or(i64::MAX);
        match job.is_blank() || cost <= self.full() / 32 {
            true => 1 - self.rate,
            false => cost.min(self.full()),
        }
    }

    /// When there will be `needed`.
    fn when(&self, needed: i64, now: Duration) -> Duration {
        let short = i128::from(needed) - i128::from(self.left);
        let nanos = short.max(0) * 1_000_000_000 / i128::from(self.rate.max(1));
        now + Duration::from_nanos(i64::try_from(nanos).unwrap_or(i64::MAX))
    }
}

/// The emotes on a screen. It keeps no time and draws nothing: `now` is from
/// any clock that only goes on, and [`Stage::next_job`]'s jobs are for a
/// [`strims_emote::Painter`], as [`crate::Worker`] runs one.
pub struct Stage {
    limits: Limits,
    rooms: BTreeMap<RoomId, Room>,
    lines: BTreeMap<LineId, Script>,
    views: BTreeMap<ViewId, View>,
    emotes: BTreeMap<Key, Shared>,
    pictures: Pictures,
    /// What the last frame lacked.
    wanted: Vec<Wanted>,
    sent: Vec<Sent>,
    budget: Budget,
    /// What the view last drawn for had spent, which the next one starts at.
    turn: u64,
    /// In the last frame.
    shown: Vec<ViewId>,
    given: BTreeMap<u64, Weak<Texture>>,
    clock: u64,
}

impl Stage {
    pub fn new(limits: Limits) -> Stage {
        let rate = i64::try_from(limits.draw_rate).unwrap_or(i64::MAX).max(1);
        let mut budget = Budget {
            left: 0,
            rate,
            at: None,
        };
        budget.left = budget.full();
        Stage {
            limits,
            rooms: BTreeMap::new(),
            lines: BTreeMap::new(),
            views: BTreeMap::new(),
            emotes: BTreeMap::new(),
            pictures: Pictures::new(limits.picture_bytes),
            wanted: Vec::new(),
            sent: Vec::new(),
            budget,
            turn: 0,
            shown: Vec::new(),
            given: BTreeMap::new(),
            clock: 0,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    pub fn open_room(&mut self) -> RoomId {
        let id = RoomId(self.tick());
        if self.rooms.len() < MAX_ROOMS {
            self.rooms.insert(id, Room::new());
        }
        id
    }

    /// Closes a room and hides its lines.
    pub fn close_room(&mut self, room: RoomId) {
        let lines = self.lines.iter().filter(|(_, line)| line.room == room);
        let lines: Vec<LineId> = lines.map(|(id, _)| *id).collect();
        lines.into_iter().for_each(|line| self.hide(line));
        self.rooms.remove(&room);
        self.drop_idle(|key| key.room == room);
    }

    /// Gives a room its next bundle. Returns the views that take up another
    /// size for it, or none any more.
    pub fn apply(&mut self, room: RoomId, bundle: AssetBundle) -> Vec<ViewId> {
        let Some(assets) = self.rooms.get_mut(&room) else {
            return Vec::new();
        };
        assets.apply(bundle);
        let lines = self.lines.iter().filter(|(_, line)| line.room == room);
        let lines: Vec<LineId> = lines.map(|(id, _)| *id).collect();
        let mut out = Vec::new();
        for line in lines {
            let views = self.lines.get(&line).map(|l| l.views.clone());
            let views: Vec<ViewId> = views.into_iter().flatten().flatten().collect();
            let before: Vec<_> = views.iter().map(|v| self.layout(*v)).collect();
            self.cast(line);
            let now = views.iter().map(|v| self.layout(*v));
            let changed = views.iter().zip(before).zip(now);
            out.extend(changed.filter(|((_, a), b)| a != b).map(|((v, _), _)| *v));
        }
        out
    }

    /// What's wrong with the style sheets of a room that have been used.
    pub fn problems(&self, room: RoomId) -> &[Problem] {
        self.rooms.get(&room).map_or(&[], Room::problems)
    }

    /// Shows a line's emotes, whose animations start `now`.
    pub fn show(&mut self, now: Duration, room: RoomId, pieces: &[Piece], show: Show) -> Line {
        let id = LineId(self.tick());
        if self.lines.len() >= MAX_LINES || !self.rooms.contains_key(&room) {
            let views = pieces.iter().map(|_| None).collect();
            return Line { id, views };
        }
        let mut views = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            if i >= MAX_PIECES || !matches!(piece, Piece::Emote { .. }) {
                views.push(None);
                continue;
            }
            let view = ViewId(self.tick());
            let state = View {
                line: id,
                since: now,
                key: None,
                spots: Spots::default(),
                spent: self.turn,
            };
            self.views.insert(view, state);
            views.push(Some(view));
        }
        let script = Script {
            room,
            show,
            pieces: pieces.iter().take(MAX_PIECES).cloned().collect(),
            views: views.clone(),
            hovered: None,
        };
        self.lines.insert(id, script);
        self.cast(id);
        Line { id, views }
    }

    /// The room an emote takes up by itself, without showing it.
    pub fn measure(&mut self, room: RoomId, name: &str) -> Option<Layout> {
        let assets = self.rooms.get_mut(&room)?;
        let script = Script {
            room,
            show: Show::default(),
            pieces: Vec::new(),
            views: Vec::new(),
            hovered: None,
        };
        match Actor::new(assets, &Piece::emote(name, &[]), &script, None) {
            Actor::Emote(own) => {
                let emote = own.build(None, None, self.limits.redraw_interval)?;
                Some(emote.layout())
            }
            _ => None,
        }
    }

    /// Takes a line off the stage.
    pub fn hide(&mut self, line: LineId) {
        let Some(script) = self.lines.remove(&line) else {
            return;
        };
        for view in script.views.into_iter().flatten() {
            if let Some(key) = self.views.remove(&view).and_then(|v| v.key) {
                self.leave(&key);
            }
            self.wanted.retain(|w| w.view != view);
            self.shown.retain(|v| *v != view);
        }
        self.drop_idle(|_| false);
    }

    /// Whether the pointer is over a view.
    pub fn set_hover(&mut self, view: ViewId, on: bool) {
        let Some(line) = self.views.get(&view).map(|v| v.line) else {
            return;
        };
        let Some(script) = self.lines.get_mut(&line) else {
            return;
        };
        let hovered = match on {
            true => Some(view),
            false => script.hovered.filter(|v| *v != view),
        };
        if hovered != script.hovered {
            script.hovered = hovered;
            self.cast(line);
        }
    }

    /// The room a view takes up, or none if its room has no such emote: it
    /// shows as the text it was typed as.
    pub fn layout(&self, view: ViewId) -> Option<Layout> {
        let key = self.views.get(&view)?.key.as_ref()?;
        Some(self.emotes.get(key)?.emote.layout())
    }

    /// What each of `views` shows, at `scale` device px to a CSS px. The
    /// others cost nothing, and nothing is drawn for them.
    pub fn frame(
        &mut self,
        now: Duration,
        scale: f32,
        views: &[ViewId],
        glyphs: &mut dyn Glyphs,
    ) -> Vec<Frame> {
        self.budget.refill(now);
        self.wanted.clear();
        self.shown.clear();
        let mut out = Vec::new();
        for id in views {
            let Some(view) = self.views.get_mut(id) else {
                continue;
            };
            let Some(shared) = view.key.as_ref().and_then(|key| self.emotes.get(key)) else {
                continue;
            };
            self.shown.push(*id);
            // One that was away takes its turn like the others.
            view.spent = view.spent.max(self.turn);
            let (time, spots) = (view.time(now), &mut view.spots);
            let (layers, jobs) = shared
                .emote
                .place(time, scale, &mut self.pictures, spots, glyphs);
            for layer in &layers {
                let texture = &layer.texture;
                self.given
                    .entry(texture.id())
                    .or_insert_with(|| Arc::downgrade(texture));
            }
            out.push(Frame {
                view: *id,
                layers,
                is_late: !jobs.is_empty(),
            });
            let wanted = jobs.into_iter().map(|job| Wanted { view: *id, job });
            self.wanted.extend(wanted);
        }
        out
    }

    /// The next picture to draw, if there's one that needn't wait. Once it's
    /// drawn it goes to [`Stage::done`].
    pub fn next_job(&mut self) -> Option<Job> {
        self.wanted.retain(|w| {
            let mut sent = self.sent.iter_mut();
            let Some(sent) = sent.find(|s| s.job.is_same(&w.job)) else {
                return true;
            };
            let spot = (w.view, w.job.spot());
            if !sent.spots.contains(&spot) {
                sent.spots.push(spot);
            }
            false
        });
        let sent: u64 = self.sent.iter().map(|s| s.cost).sum();
        if self.sent.len() >= MAX_SENT || sent >= MAX_SENT_COST {
            return None;
        }
        let left = self.budget.left.saturating_sub_unsigned(sent);
        let views = &self.views;
        let spent = |w: &Wanted| views.get(&w.view).map_or(0, |v| v.spent);
        let (at, _) = self
            .wanted
            .iter()
            .enumerate()
            .filter(|(_, w)| left >= self.budget.needs(&w.job))
            .min_by_key(|(_, w)| (spent(w), w.view))?;
        let Wanted { view, job } = self.wanted.swap_remove(at);
        let cost = job.cost();
        self.sent.push(Sent {
            spots: vec![(view, job.spot())],
            view,
            job: job.clone(),
            cost,
        });
        // Charged as it goes out, so that its view's next one waits its turn.
        if let Some(view) = self.views.get(&view) {
            self.turn = self.turn.max(view.spent);
        }
        self.charge(view, cost);
        Some(job)
    }

    fn charge(&mut self, view: ViewId, cost: u64) {
        if let Some(view) = self.views.get_mut(&view) {
            view.spent = view.spent.saturating_add(cost);
        }
    }

    /// Takes a picture drawn, for the frames from here on.
    pub fn done(&mut self, drawn: &Drawn) {
        let Some(at) = self.sent.iter().position(|s| s.job.is_same(drawn.job())) else {
            return;
        };
        let Sent {
            view, cost, spots, ..
        } = self.sent.swap_remove(at);
        for (view, spot) in spots {
            if let Some(view) = self.views.get_mut(&view) {
                view.spots.show(spot, drawn);
            }
        }
        self.budget.left = self.budget.left.saturating_sub_unsigned(drawn.cost());
        self.charge(view, drawn.cost().saturating_sub(cost));
        let kept = |shared: &Shared| shared.emote.id() == drawn.job().emote();
        // Its emote may have gone meanwhile.
        if self.emotes.values().any(kept) {
            self.pictures.keep(drawn);
        }
    }

    /// When to call [`Stage::frame`] again for the same views, if they
    /// change by themselves: `now` for the next frame there is. Pictures
    /// being drawn come on top, whenever they're done.
    pub fn next_change(&self, now: Duration) -> Option<Duration> {
        let views = self.shown.iter().filter_map(|id| self.views.get(id));
        let changes = views.filter_map(|view| {
            let shared = self.emotes.get(view.key.as_ref()?)?;
            let next = shared.emote.next_change(view.time(now))?;
            Some(view.since + next)
        });
        // What can't be afforded yet.
        let saved = self.sent.is_empty().then(|| {
            let needed = self.wanted.iter().map(|w| self.budget.needs(&w.job));
            needed.min().map(|needed| self.budget.when(needed, now))
        });
        changes.chain(saved.flatten()).min().map(|t| t.max(now))
    }

    /// The ids of textures that were in layers and won't be again, once the
    /// app has let go of the layers themselves. They add up until it's asked.
    pub fn take_freed(&mut self) -> Vec<u64> {
        let gone = self.given.iter().filter(|(_, t)| t.strong_count() == 0);
        let gone: Vec<u64> = gone.map(|(id, _)| *id).collect();
        gone.iter().for_each(|id| {
            self.given.remove(id);
        });
        gone
    }

    /// The bytes of the pictures kept.
    pub fn picture_bytes(&self) -> usize {
        self.pictures.bytes()
    }

    /// Gives a line's views the emotes they're now to show.
    fn cast(&mut self, line: LineId) {
        let Some(script) = self.lines.get(&line) else {
            return;
        };
        let Some(room) = self.rooms.get_mut(&script.room) else {
            return;
        };
        let room_id = script.room;
        let actors: Vec<Actor> = script
            .pieces
            .iter()
            .zip(&script.views)
            .map(|(piece, view)| Actor::new(room, piece, script, *view))
            .collect();
        let mut keys = Vec::new();
        for (i, (view, actor)) in script.views.iter().zip(&actors).enumerate() {
            let Some(view) = view else { continue };
            let Actor::Emote(own) = actor else {
                keys.push((*view, None));
                continue;
            };
            let beside = |i: Option<usize>| i.and_then(|i| actors.get(i));
            let (before, after) = (beside(i.checked_sub(1)), beside(Some(i + 1)));
            let (before, after) = (
                before.filter(|a| own.minds(a)),
                after.filter(|a| own.minds(a)),
            );
            let side = |a: Option<&Actor>| match a {
                None | Some(Actor::Nothing) => Side::Nothing,
                Some(Actor::Emote(e)) => Side::Look(e.look.clone()),
                Some(Actor::Element(classes)) => Side::Element(classes.clone()),
            };
            let key = Key {
                room: room_id,
                own: own.look.clone(),
                before: side(before),
                after: side(after),
            };
            if !self.emotes.contains_key(&key) {
                let Some(emote) = own.build(before, after, self.limits.redraw_interval) else {
                    keys.push((*view, None));
                    continue;
                };
                let shared = Shared {
                    emote,
                    users: 0,
                    used: 0,
                };
                self.emotes.insert(key.clone(), shared);
            }
            keys.push((*view, Some(key)));
        }
        for (_, key) in &keys {
            if let Some(shared) = key.as_ref().and_then(|key| self.emotes.get_mut(key)) {
                shared.users += 1;
            }
        }
        for (view, key) in keys {
            let old = self.views.get_mut(&view).map(|view| {
                if key.is_none() {
                    view.spots = Spots::default();
                }
                std::mem::replace(&mut view.key, key)
            });
            if let Some(Some(old)) = old {
                self.leave(&old);
            }
        }
        self.drop_idle(|_| false);
    }

    fn leave(&mut self, key: &Key) {
        let now = self.tick();
        if let Some(shared) = self.emotes.get_mut(key) {
            shared.users = shared.users.saturating_sub(1);
            shared.used = now;
        }
    }

    /// Lets go of emotes nothing shows: those that are `over`, and the
    /// longest unused of too many.
    fn drop_idle(&mut self, over: impl Fn(&Key) -> bool) {
        let idle = self.emotes.iter().filter(|(_, e)| e.users == 0);
        let mut idle: Vec<(bool, u64, Key)> = idle
            .map(|(key, e)| (!over(key), e.used, key.clone()))
            .collect();
        idle.sort_unstable();
        let spare = idle.len().saturating_sub(MAX_IDLE);
        for (i, (stays, _, key)) in idle.into_iter().enumerate() {
            if (!stays || i < spare)
                && let Some(gone) = self.emotes.remove(&key)
            {
                self.pictures.forget(gone.emote.id());
            }
        }
    }
}

impl View {
    /// How long it has been showing.
    fn time(&self, now: Duration) -> Duration {
        (now - self.since).max(Duration::ZERO)
    }
}

/// A piece of a line, looked up in its room.
enum Actor {
    Nothing,
    Emote(Box<Lead>),
    Element(Vec<String>),
}

struct Lead {
    look: Look,
    name: String,
    images: Vec<(strims_emote::Image, f32)>,
    sprite: Option<strims_emote::Sprite>,
    modifiers: Vec<Arc<Modifier>>,
}

impl Actor {
    fn new(room: &mut Room, piece: &Piece, script: &Script, view: Option<ViewId>) -> Actor {
        let (name, modifiers) = match piece {
            Piece::Emote { name, modifiers } => (name, modifiers),
            Piece::Element { classes } => return Actor::Element(classes.clone()),
        };
        let typed = match script.show.modifiers {
            true => modifiers.get(..modifiers.len().min(MAX_TYPED)),
            false => None,
        };
        let Some(found) = room.resolve(name, typed.unwrap_or_default()) else {
            return Actor::Nothing;
        };
        Actor::Emote(Box::new(Lead {
            look: Look {
                emote: found.stamp,
                modifiers: found.stamps,
                animate_forever: script.show.animate_forever,
                hover: script.show.motion && view.is_some() && view == script.hovered,
                still: !script.show.motion,
            },
            name: found.name.to_owned(),
            images: found.images.to_vec(),
            sprite: found.sprite,
            modifiers: found.modifiers,
        }))
    }

    fn classes(&self) -> Vec<&str> {
        match self {
            Actor::Element(classes) => classes.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }

    /// As a neighbor, given its classes.
    fn beside<'a>(&'a self, classes: &'a [&'a str], redraw_interval: Duration) -> Beside<'a> {
        match self {
            Actor::Nothing => Beside::Nothing,
            Actor::Element(_) => Beside::Element(classes),
            Actor::Emote(e) => Beside::Emote {
                name: &e.name,
                animated: e.sprite.is_some(),
                modifiers: &e.modifiers,
                options: e.options(redraw_interval),
            },
        }
    }
}

impl Lead {
    /// Whether what's drawn of it can depend on `other`, beside it.
    fn minds(&self, other: &Actor) -> bool {
        let beside = |list: &[Arc<Modifier>]| list.iter().any(|m| m.is_beside());
        beside(&self.modifiers) || matches!(other, Actor::Emote(e) if beside(&e.modifiers))
    }

    fn options(&self, redraw_interval: Duration) -> Options {
        Options {
            animate_forever: self.look.animate_forever,
            hover: self.look.hover,
            still: self.look.still,
            redraw_interval,
        }
    }

    fn build(
        &self,
        before: Option<&Actor>,
        after: Option<&Actor>,
        redraw_interval: Duration,
    ) -> Option<Emote> {
        let (before, after) = (
            before.unwrap_or(&Actor::Nothing),
            after.unwrap_or(&Actor::Nothing),
        );
        let (left, right) = (before.classes(), after.classes());
        let neighbors = Neighbors {
            before: before.beside(&left, redraw_interval),
            after: after.beside(&right, redraw_interval),
        };
        let source = Source {
            name: &self.name,
            images: self.images.clone(),
            sprite: self.sprite,
        };
        let options = self.options(redraw_interval);
        Emote::new(source, &self.modifiers, options, neighbors).ok()
    }
}

#[cfg(test)]
#[path = "stage_test.rs"]
mod tests;
