// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat's emotes ([`strims_emote_stage`]) for the app's screen.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[allow(clippy::disallowed_types)] // The app applies bundles off its UI thread.
use std::sync::{Mutex, MutexGuard, PoisonError};

use prost::Message;
use strims_base::time::Duration;
use strims_emote::{Glyph, Glyphs, Image, LineMetrics, Texture};
use strims_emote_stage::{Decoders, Limits, LineId, Piece, RoomId, Show, Stage, ViewId, Worker};
use strims_proto::chat::v1::AssetBundle;

use crate::NodeError;

/// The font size emoji are drawn at, to be scaled from: about the pixels
/// that emoji fonts' pictures have.
const EM: f32 = 96.0;
/// The most emoji kept, and the longest text drawn of one.
const MAX_GLYPHS: usize = 256;
const MAX_GLYPH_BYTES: usize = 64;

/// What the emotes need of the app.
#[uniffi::export(with_foreign)]
pub trait EmoteHost: Send + Sync {
    /// There are pictures the next frame will show. Called on the drawing
    /// thread, and mustn't call back.
    fn wake(&self);

    /// `text` at a font size of `size` px, none if it can't be drawn. This and
    /// `line` are called within [`EmoteStage::frame`], and mustn't call back.
    fn glyph(&self, text: String, size: f32) -> Option<EmoteGlyph>;

    /// The font's extents at a size of `size` px.
    fn line(&self, size: f32) -> EmoteLineMetrics;
}

/// Text drawn, in px from where its baseline starts.
#[derive(Clone, Debug, uniffi::Record)]
pub struct EmoteGlyph {
    pub width: u32,
    pub height: u32,
    /// 8-bit premultiplied RGBA.
    pub pixels: Vec<u8>,
    /// Its left edge, rightwards.
    pub left: f32,
    /// Its top edge, upwards.
    pub top: f32,
    pub advance: f32,
}

#[derive(Clone, Copy, Debug, uniffi::Record)]
pub struct EmoteLineMetrics {
    /// Both from the baseline, and positive.
    pub ascent: f32,
    pub descent: f32,
}

/// One of the elements beside each other in a line; text isn't told of.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum EmotePiece {
    Emote {
        name: String,
        modifiers: Vec<String>,
    },
    /// By its classes on the web.
    Element { classes: Vec<String> },
}

#[derive(Clone, Copy, Debug, uniffi::Record)]
pub struct EmoteShow {
    pub animate_forever: bool,
    /// Whether typed modifiers count.
    pub modifiers: bool,
    /// Without it, emotes stay as they are when they appear.
    pub motion: bool,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct EmoteLine {
    pub id: u64,
    /// For each piece, if it's an emote.
    pub views: Vec<Option<u64>>,
}

/// The room an emote takes up in its line with its margins, in dp.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct EmoteSize {
    pub width: f32,
    pub height: f32,
}

/// Premultiplied 8-bit RGBA, rows top to bottom without padding.
#[derive(Clone, Copy, Debug, uniffi::Record)]
pub struct EmoteTexture {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Where its pixels are until the next [`EmoteStage::frame`] or the
    /// stage's end.
    pub address: u64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct EmoteLayer {
    pub texture: u64,
    /// From the texture's pixels to px from the view's corner: x is
    /// `a * x + c * y + e` and y is `b * x + d * y + f`.
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
    pub opacity: f32,
    /// The convex polygon it shows within, each corner's x and y in turn;
    /// everywhere if none.
    pub clip: Option<Vec<f32>>,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct EmoteFrame {
    pub view: u64,
    /// Bottom first.
    pub layers: Vec<EmoteLayer>,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct EmoteFrames {
    pub frames: Vec<EmoteFrame>,
    /// Those of the layers' that weren't in earlier frames.
    pub textures: Vec<EmoteTexture>,
    /// The textures that no frame will have again.
    pub freed: Vec<u64>,
    /// When the views next change by themselves, in ns.
    pub next: Option<i64>,
    /// Whether pictures are still missing.
    pub late: bool,
}

struct Inner {
    stage: Stage,
    worker: Worker,
    glyphs: HostGlyphs,
    given: BTreeSet<u64>,
    /// Whose addresses the app has.
    fresh: Vec<Arc<Texture>>,
    /// How many of each room's problems have been logged.
    told: BTreeMap<RoomId, usize>,
}

/// The emotes on the app's screen. Times are ns of any clock that only goes
/// on.
#[derive(uniffi::Object)]
#[allow(clippy::disallowed_types)]
pub struct EmoteStage(Mutex<Inner>);

#[uniffi::export]
impl EmoteStage {
    /// `draw_rate` is [`Limits::draw_rate`], none for its default.
    #[uniffi::constructor]
    #[allow(clippy::disallowed_types)]
    pub fn new(host: Arc<dyn EmoteHost>, draw_rate: Option<u64>) -> Result<Arc<Self>, NodeError> {
        let defaults = Limits::default();
        let limits = Limits {
            draw_rate: draw_rate.unwrap_or(defaults.draw_rate),
            ..defaults
        };
        let waking = host.clone();
        let worker = Worker::spawn(Some(Box::new(Decoders)), move || waking.wake())
            .map_err(|e| NodeError::Start(e.to_string()))?;
        Ok(Arc::new(EmoteStage(Mutex::new(Inner {
            stage: Stage::new(limits),
            worker,
            glyphs: HostGlyphs {
                host,
                drawn: BTreeMap::new(),
                line: None,
            },
            given: BTreeSet::new(),
            fresh: Vec::new(),
            told: BTreeMap::new(),
        }))))
    }

    pub fn open_room(&self) -> u64 {
        self.lock().stage.open_room().0
    }

    /// Closes a room and hides its lines.
    pub fn close_room(&self, room: u64) {
        let mut inner = self.lock();
        inner.stage.close_room(RoomId(room));
        inner.told.remove(&RoomId(room));
    }

    /// Gives a room its next `chat.v1.AssetBundle`. Returns whether emotes
    /// that show take up another size for it, or none.
    pub fn apply(&self, room: u64, bundle: Vec<u8>) -> bool {
        // Before taking the lock, which frames wait for.
        let bundle = match AssetBundle::decode(&*bundle) {
            Ok(bundle) => bundle,
            Err(e) => {
                tracing::warn!("a room's assets can't be read: {e}");
                return false;
            }
        };
        let mut inner = self.lock();
        if !bundle.is_delta {
            inner.told.remove(&RoomId(room));
        }
        let changed = inner.stage.apply(RoomId(room), bundle);
        inner.tell(RoomId(room));
        !changed.is_empty()
    }

    /// Shows the emotes among a line's elements, whose animations start `now`.
    pub fn show(&self, now: i64, room: u64, pieces: Vec<EmotePiece>, show: EmoteShow) -> EmoteLine {
        let pieces: Vec<Piece> = pieces.into_iter().map(Piece::from).collect();
        let show = Show {
            animate_forever: show.animate_forever,
            modifiers: show.modifiers,
            motion: show.motion,
        };
        let mut inner = self.lock();
        let now = Duration::from_nanos(now);
        let line = inner.stage.show(now, RoomId(room), &pieces, show);
        inner.tell(RoomId(room));
        EmoteLine {
            id: line.id.0,
            views: line.views.iter().map(|v| v.map(|v| v.0)).collect(),
        }
    }

    pub fn hide(&self, line: u64) {
        self.lock().stage.hide(LineId(line));
    }

    /// None if the view's room has no such emote: it shows as typed.
    pub fn size(&self, view: u64) -> Option<EmoteSize> {
        self.lock().size(ViewId(view))
    }

    /// What [`EmoteStage::size`] would be of each of a room's emotes by itself.
    pub fn sizes(&self, room: u64, names: Vec<String>) -> Vec<Option<EmoteSize>> {
        let mut inner = self.lock();
        let mut out = Vec::with_capacity(names.len());
        for name in &names {
            let piece = [Piece::emote(name, &[])];
            let line = inner
                .stage
                .show(Duration::ZERO, RoomId(room), &piece, Show::default());
            let view = line.views.first().copied().flatten();
            out.push(view.and_then(|v| inner.size(v)));
            inner.stage.hide(line.id);
        }
        inner.tell(RoomId(room));
        out
    }

    /// What `views` show, at `scale` px to a dp: every one on the screen, as
    /// nothing is drawn for the others.
    pub fn frame(&self, now: i64, scale: f32, views: Vec<u64>) -> EmoteFrames {
        self.lock().frame(Duration::from_nanos(now), scale, views)
    }
}

impl EmoteStage {
    #[allow(clippy::disallowed_types)]
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Inner {
    fn size(&self, view: ViewId) -> Option<EmoteSize> {
        let layout = self.stage.layout(view)?;
        Some(EmoteSize {
            width: layout.width,
            height: layout.height,
        })
    }

    fn frame(&mut self, now: Duration, scale: f32, views: Vec<u64>) -> EmoteFrames {
        self.fresh.clear();
        let views: Vec<ViewId> = views.into_iter().map(ViewId).collect();
        let glyphs = &mut self.glyphs;
        let shown = self
            .worker
            .frame(&mut self.stage, now, scale, &views, glyphs);
        let mut out = EmoteFrames {
            frames: Vec::with_capacity(shown.len()),
            textures: Vec::new(),
            freed: Vec::new(),
            next: None,
            late: shown.iter().any(|f| f.is_late),
        };
        for frame in &shown {
            for layer in &frame.layers {
                let texture = &layer.texture;
                if self.given.insert(texture.id()) {
                    out.textures.push(EmoteTexture {
                        id: texture.id(),
                        width: texture.width(),
                        height: texture.height(),
                        address: texture.data().as_ptr().addr() as u64,
                    });
                    self.fresh.push(texture.clone());
                }
            }
            out.frames.push(EmoteFrame {
                view: frame.view.0,
                layers: frame.layers.iter().map(EmoteLayer::from).collect(),
            });
        }
        drop(shown);
        out.freed = self.stage.take_freed();
        for id in &out.freed {
            self.given.remove(id);
        }
        out.next = self.stage.next_change(now).map(|t| t.as_nanos());
        out
    }

    fn tell(&mut self, room: RoomId) {
        let told = self.told.entry(room).or_default();
        let problems = self.stage.problems(room);
        for problem in problems.iter().skip(*told) {
            tracing::warn!("emote style {:?}: {}", problem.name, problem.what);
        }
        *told = problems.len();
    }
}

impl From<EmotePiece> for Piece {
    fn from(piece: EmotePiece) -> Piece {
        match piece {
            EmotePiece::Emote { name, modifiers } => Piece::Emote { name, modifiers },
            EmotePiece::Element { classes } => Piece::Element { classes },
        }
    }
}

impl From<&strims_emote::Layer> for EmoteLayer {
    fn from(layer: &strims_emote::Layer) -> EmoteLayer {
        let m = layer.matrix;
        let clip = layer.clip.as_ref();
        EmoteLayer {
            texture: layer.texture.id(),
            a: m.a,
            b: m.b,
            c: m.c,
            d: m.d,
            e: m.e,
            f: m.f,
            opacity: layer.opacity,
            clip: clip.map(|c| c.points().iter().flat_map(|p| [p.0, p.1]).collect()),
        }
    }
}

/// The app's emoji, each drawn once.
struct HostGlyphs {
    host: Arc<dyn EmoteHost>,
    /// At [`EM`]. Bound: [`MAX_GLYPHS`].
    drawn: BTreeMap<String, Option<Glyph>>,
    line: Option<EmoteLineMetrics>,
}

impl Glyphs for HostGlyphs {
    fn text(&mut self, text: &str, size: f32) -> Option<Glyph> {
        if text.len() > MAX_GLYPH_BYTES {
            return None;
        }
        if !self.drawn.contains_key(text) {
            if self.drawn.len() >= MAX_GLYPHS {
                self.drawn.clear();
            }
            let drawn = self.host.glyph(text.to_owned(), EM).and_then(|g| {
                let image = Image::from_premultiplied(g.width, g.height, g.pixels).ok()?;
                Some(Glyph {
                    image,
                    left: g.left,
                    top: g.top,
                    width: g.width as f32,
                    height: g.height as f32,
                    advance: g.advance,
                })
            });
            self.drawn.insert(text.to_owned(), drawn);
        }
        let glyph = self.drawn.get(text)?.clone()?;
        let k = size / EM;
        Some(Glyph {
            left: glyph.left * k,
            top: glyph.top * k,
            width: glyph.width * k,
            height: glyph.height * k,
            advance: glyph.advance * k,
            ..glyph
        })
    }

    fn line(&mut self, size: f32) -> LineMetrics {
        let line = *self.line.get_or_insert_with(|| self.host.line(EM));
        // Browsers round them.
        LineMetrics {
            ascent: (line.ascent * size / EM).round(),
            descent: (line.descent * size / EM).round(),
        }
    }
}
