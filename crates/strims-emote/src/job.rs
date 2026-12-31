// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Drawing apart from placing: an emote is placed with the pictures there
//! are, and what's missing becomes jobs that any thread can draw.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::image::{Image, Part, Parts, READING, Texture, Textures};
use crate::raster::{Cache, Grid, Rasterizer, Shelf};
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
    /// [`crate::Emote::id`] of the emote it is for.
    pub fn emote(&self) -> u64 {
        self.emote
    }

    /// Which of its emote's pictures it's for: a later job for the same one
    /// takes its place.
    pub fn spot(&self) -> usize {
        self.spot
    }

    /// About what it will take, as [`Drawn::cost`] counts it.
    pub fn cost(&self) -> u64 {
        match &self.want {
            Want::Part(image, part) => {
                let area = |w: u32, h: u32| u64::from(w) * u64::from(h);
                let read = match image.is_read() {
                    true => 0,
                    false => READING * area(image.width(), image.height()),
                };
                read + area(part.width, part.height)
            }
            Want::Group(group) => crate::raster::cost(&group.0, &group.1, true),
        }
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

#[derive(Clone)]
enum Spot {
    Empty,
    Part(Image, Part, Arc<Texture>),
    Group(Shape, Arc<Texture>, Grid),
}

/// What tells one group from another whatever is animated in it.
type Shape = (usize, usize, bool);

fn shape(group: &Group) -> Shape {
    (group.items.len(), group.filter.len(), group.mask.is_some())
}

/// What one showing of an emote last showed, to go on with until what comes
/// next is drawn.
#[derive(Default)]
pub struct Spots(Vec<Spot>);

impl Spots {
    /// Shows a job done at the spot it, or one that [is the same](Job::is_same),
    /// was for. What comes next may be on its way already.
    pub fn show(&mut self, spot: usize, drawn: &Drawn) {
        let Some(texture) = drawn.texture.clone() else {
            return;
        };
        self.set(
            spot,
            match &drawn.job.want {
                Want::Part(image, part) => Spot::Part(image.clone(), *part, texture),
                Want::Group(group) => Spot::Group(shape(&group.0), texture, group.1),
            },
        );
    }

    fn set(&mut self, at: usize, spot: Spot) {
        if let Some(old) = self.0.get_mut(at) {
            *old = spot;
        }
    }
}

/// Takes the pictures there are, and asks for those there aren't.
pub(crate) struct Placer<'a> {
    pictures: &'a mut Pictures,
    spots: &'a mut Spots,
    emote: u64,
    next: usize,
    jobs: Vec<Job>,
}

impl<'a> Placer<'a> {
    pub fn new(pictures: &'a mut Pictures, spots: &'a mut Spots, emote: u64) -> Placer<'a> {
        Placer {
            pictures,
            spots,
            emote,
            next: 0,
            jobs: Vec::new(),
        }
    }

    pub fn finish(self) -> Vec<Job> {
        self.spots.0.truncate(self.next);
        self.jobs
    }

    fn spot(&mut self) -> usize {
        let at = self.next;
        self.next += 1;
        if self.spots.0.len() < self.next {
            self.spots.0.push(Spot::Empty);
        }
        at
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
    fn part(&mut self, image: &Image, part: Part) -> Option<Arc<Texture>> {
        let at = self.spot();
        if image.is_bad() {
            self.spots.set(at, Spot::Empty);
            return None;
        }
        let ready = image.whole(part);
        if let Some(texture) = ready.or_else(|| self.pictures.parts.find(image, part)) {
            let spot = Spot::Part(image.clone(), part, texture.clone());
            self.spots.set(at, spot);
            return Some(texture);
        }
        // A sprite's frame before this one goes where this one will.
        let size = |p: &Part| (p.level, p.width, p.height);
        let before = match self.spots.0.get(at) {
            Some(Spot::Part(of, p, texture)) if of.is_of(image) && size(p) == size(&part) => {
                Some(texture.clone())
            }
            _ => None,
        };
        self.ask(at, Want::Part(image.clone(), part), before.is_none());
        before
    }

    fn drawn(&mut self, group: &Group, grid: Grid) -> Option<(Arc<Texture>, Grid)> {
        let at = self.spot();
        let own = self.pictures.own(self.emote);
        if let Some(texture) = own.drawn.find(group, &grid) {
            let spot = Spot::Group(shape(group), texture.clone(), grid);
            self.spots.set(at, spot);
            return Some((texture, grid));
        }
        if own.refused.iter().any(|(g, r)| *r == grid && g == group) {
            self.spots.set(at, Spot::Empty);
            return None;
        }
        let before = match self.spots.0.get(at) {
            Some(Spot::Group(s, texture, grid)) if *s == shape(group) => {
                Some((texture.clone(), *grid))
            }
            _ => None,
        };
        let want = Want::Group(Box::new((group.clone(), grid)));
        self.ask(at, want, before.is_none());
        before
    }
}

#[cfg(test)]
#[path = "job_test.rs"]
mod tests;
