// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Drawing apart from placing: an emote is placed with the pictures there
//! are, and what's missing becomes jobs that any thread can draw.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::Layer;
use crate::image::{Image, Part, Parts, Texture, Textures};
use crate::raster::{Cache, Cut, Grid, Rasterizer, Shelf};
use crate::scene::Group;

/// The most drawings that can't be made remembered of an emote.
const MAX_REFUSED: usize = 64;
/// The most emotes a [`Painter`] keeps the inner pictures of, and the bytes
/// of them all.
const MAX_INNER: usize = 64;
const MAX_INNER_BYTES: usize = 16 << 20;

#[derive(Clone, Debug, PartialEq)]
enum Want {
    Part(Image, Part),
    Group(Box<(Group, Grid)>),
}

/// A picture an emote lacks.
#[derive(Clone, Debug)]
pub struct Job {
    emote: u64,
    want: Want,
    spot: usize,
    blank: bool,
}

impl Job {
    /// Which of its emote's pictures it's for: a later job for the same one
    /// takes its place.
    pub fn spot(&self) -> usize {
        self.spot
    }

    /// Whether nothing shows until it's done.
    pub fn is_blank(&self) -> bool {
        self.blank
    }

    /// Whether both draw the same picture.
    pub fn is_same(&self, other: &Job) -> bool {
        self.emote == other.emote && self.want == other.want
    }
}

/// A job done.
#[derive(Clone, Debug)]
pub struct Drawn {
    job: Job,
    /// None if it can't be drawn.
    texture: Option<Arc<Texture>>,
    cost: u64,
}

impl Drawn {
    /// What it took, in pixels times the steps each took.
    pub fn cost(&self) -> u64 {
        self.cost
    }

    pub fn job(&self) -> &Job {
        &self.job
    }
}

/// Does jobs, and keeps what later ones may need again.
#[derive(Default)]
pub struct Painter {
    textures: Textures,
    /// By emote, with when each was last used.
    inner: BTreeMap<u64, (Cache, u64)>,
    clock: u64,
}

impl Painter {
    pub fn new(textures: Textures) -> Painter {
        Painter {
            textures,
            ..Painter::default()
        }
    }

    pub fn draw(&mut self, job: Job) -> Drawn {
        let made = self.textures.made();
        let mut cost = 0;
        let texture = match &job.want {
            Want::Part(image, part) => self.textures.part(image, *part),
            Want::Group(group) => {
                self.clock += 1;
                let (inner, used) = self.inner.entry(job.emote).or_default();
                *used = self.clock;
                let mut rasterizer = Rasterizer::new(&mut self.textures, inner);
                let texture = rasterizer.draw(&group.0, group.1);
                cost = rasterizer.spent();
                self.trim();
                texture.map(Arc::new)
            }
        };
        Drawn {
            job,
            texture,
            cost: cost + self.textures.made() - made,
        }
    }

    fn trim(&mut self) {
        let bytes = |inner: &BTreeMap<u64, (Cache, u64)>| -> usize {
            inner.values().map(|(cache, _)| cache.bytes()).sum()
        };
        while self.inner.len() > 1
            && (self.inner.len() > MAX_INNER || bytes(&self.inner) > MAX_INNER_BYTES)
            && let Some(oldest) = self
                .inner
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(emote, _)| *emote)
        {
            self.inner.remove(&oldest);
        }
    }
}

struct Own {
    drawn: Cache,
    refused: VecDeque<(Group, Grid)>,
    used: u64,
}

/// The pictures drawn for a screenful of emotes, up to a size.
pub struct Pictures {
    parts: Parts,
    /// By emote.
    own: BTreeMap<u64, Own>,
    most: usize,
    clock: u64,
}

impl Pictures {
    /// The most drawings kept of one emote.
    const MAX_OWN: usize = 512;

    /// Keeps `most` bytes at most, besides one picture of each emote.
    pub fn new(most: usize) -> Pictures {
        Pictures {
            parts: Parts::new(),
            own: BTreeMap::new(),
            most,
            clock: 0,
        }
    }

    pub fn bytes(&self) -> usize {
        self.parts.bytes() + self.own_bytes()
    }

    fn own_bytes(&self) -> usize {
        self.own.values().map(|own| own.drawn.bytes()).sum()
    }

    fn own(&mut self, emote: u64) -> &mut Own {
        self.clock += 1;
        let clock = self.clock;
        let own = self.own.entry(emote).or_insert_with(|| Own {
            // One emote can't push out all the others'.
            drawn: Cache::new(Self::MAX_OWN, self.most / 4),
            refused: VecDeque::new(),
            used: 0,
        });
        own.used = clock;
        own
    }

    pub fn keep(&mut self, drawn: &Drawn) {
        let half = self.most / 2;
        match (&drawn.job.want, &drawn.texture) {
            (Want::Part(image, part), Some(texture)) => {
                self.parts.keep(image, *part, texture, half);
            }
            // The image knows.
            (Want::Part(..), None) => {}
            (Want::Group(group), texture) => {
                let own = self.own(drawn.job.emote);
                match texture {
                    Some(texture) => own.drawn.keep(&group.0, group.1, texture),
                    None => own.refused.push_back((group.0.clone(), group.1)),
                }
                if own.refused.len() > MAX_REFUSED {
                    own.refused.pop_front();
                }
                while self.own_bytes() > half
                    && let Some(oldest) = self
                        .own
                        .iter()
                        .filter(|(_, own)| own.drawn.bytes() > 0)
                        .min_by_key(|(_, own)| own.used)
                        .map(|(emote, _)| *emote)
                    && oldest != drawn.job.emote
                {
                    self.own.remove(&oldest);
                }
            }
        }
    }

    /// Lets go of an emote's own.
    pub fn forget(&mut self, emote: u64) {
        self.own.remove(&emote);
    }
}

enum Spot {
    Empty,
    Part(Box<Layer>, Image),
    Group(Shape, Arc<Texture>, Grid),
}

/// What tells one group from another whatever is animated in it.
type Shape = (usize, usize, bool);

/// What one showing of an emote last showed, to go on with until what comes
/// next is drawn.
#[derive(Default)]
pub struct Spots {
    list: Vec<Spot>,
    scale: f32,
}

/// Takes the pictures there are, and asks for those there aren't.
pub(crate) struct Placer<'a> {
    pictures: &'a mut Pictures,
    spots: &'a mut Spots,
    emote: u64,
    next: usize,
    jobs: Vec<Job>,
    part: Option<Image>,
}

impl<'a> Placer<'a> {
    pub fn new(
        pictures: &'a mut Pictures,
        spots: &'a mut Spots,
        emote: u64,
        scale: f32,
    ) -> Placer<'a> {
        if spots.scale != scale {
            // Whole layers are only right where they were.
            for spot in &mut spots.list {
                if matches!(spot, Spot::Part(..)) {
                    *spot = Spot::Empty;
                }
            }
            spots.scale = scale;
        }
        Placer {
            pictures,
            spots,
            emote,
            next: 0,
            jobs: Vec::new(),
            part: None,
        }
    }

    pub fn finish(self) -> Vec<Job> {
        self.spots.list.truncate(self.next);
        self.jobs
    }

    fn spot(&mut self) -> usize {
        let at = self.next;
        self.next += 1;
        if self.spots.list.len() < self.next {
            self.spots.list.push(Spot::Empty);
        }
        at
    }

    fn set(&mut self, at: usize, spot: Spot) {
        if let Some(old) = self.spots.list.get_mut(at) {
            *old = spot;
        }
    }

    fn ask(&mut self, spot: usize, want: Want, blank: bool) {
        self.jobs.push(Job {
            emote: self.emote,
            want,
            spot,
            blank,
        });
    }
}

impl Shelf for Placer<'_> {
    fn part(&mut self, image: &Image, part: Part) -> Option<Cut> {
        let at = self.spot();
        if image.is_bad() {
            self.set(at, Spot::Empty);
            return None;
        }
        let ready = image.whole(part);
        if let Some(texture) = ready.or_else(|| self.pictures.parts.find(image, part)) {
            self.part = Some(image.clone());
            return Some(Cut::Now(texture));
        }
        let before = match self.spots.list.get(at) {
            Some(Spot::Part(layer, of)) if of.is_of(image) => Some(Cut::Before((**layer).clone())),
            _ => None,
        };
        self.ask(at, Want::Part(image.clone(), part), before.is_none());
        before
    }

    fn drawn(&mut self, group: &Group, grid: Grid) -> Option<(Arc<Texture>, Grid)> {
        let at = self.spot();
        let shape = (group.items.len(), group.filter.len(), group.mask.is_some());
        let own = self.pictures.own(self.emote);
        if let Some(texture) = own.drawn.find(group, &grid) {
            self.set(at, Spot::Group(shape, texture.clone(), grid));
            return Some((texture, grid));
        }
        if own.refused.iter().any(|(g, r)| *r == grid && g == group) {
            self.set(at, Spot::Empty);
            return None;
        }
        let before = match self.spots.list.get(at) {
            Some(Spot::Group(s, texture, grid)) if *s == shape => Some((texture.clone(), *grid)),
            _ => None,
        };
        let want = Want::Group(Box::new((group.clone(), grid)));
        self.ask(at, want, before.is_none());
        before
    }

    fn shown(&mut self, layer: &Layer) {
        if let Some(image) = self.part.take() {
            let at = self.next.saturating_sub(1);
            self.set(at, Spot::Part(Box::new(layer.clone()), image));
        }
    }
}

#[cfg(test)]
#[path = "job_test.rs"]
mod tests;
