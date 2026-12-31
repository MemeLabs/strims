// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Emotes with their modifiers, as layers at a time.

use std::collections::BTreeMap;
use std::sync::Arc;

use strims_base::time::Duration;
use tiny_skia::{BlendMode, Pixmap};

use crate::anim::Ms;
use crate::css::{Element, Family, Part, Sheet, SheetError, Specificity, Tok};
use crate::geom::{Matrix, Polygon, Rect};
use crate::image::{Image, ImageSet, Texture, Textures};
use crate::job::{Job, Pictures, Placer, Spots};
use crate::raster::{Cache, Rasterizer, Shelf, paint};
use crate::scene::{Boxed, Group, Node, Painter, View, layout};
use crate::style::{Computed, Sheets, compute, custom};
use crate::value::Decl;

/// The most elements an emote is wrapped in.
pub const MAX_WRAPS: usize = 32;
/// The most modifiers' rules an emote is styled by.
pub const MAX_MODIFIERS: usize = 16;
/// The largest emote, in CSS px along a side.
pub const MAX_EMOTE_SIDE: f32 = 512.0;
/// How far outside its emote's box a modifier can paint, in CSS px.
const REACH: f32 = 160.0;

/// The web's own rules (src/components/Chat/Emote.scss).
const BASE: &str = include_str!("base.css");

/// A modifier as its room describes it.
#[derive(Clone, Copy, Debug)]
pub struct ModifierSource<'a> {
    pub name: &'a str,
    pub css: &'a str,
    /// The style sheet's images by name.
    pub assets: &'a BTreeMap<String, Image>,
    /// The higher, the nearer the emote.
    pub priority: i64,
    pub extra_wraps: u32,
    /// Its place among the room's modifiers. Of two modifiers' rules that
    /// weigh the same, the later modifier's counts, whichever is typed first.
    pub order: u64,
}

/// A modifier's style sheet, read.
#[derive(Clone, Debug)]
pub struct Modifier {
    name: String,
    order: u64,
    priority: i64,
    extra_wraps: u32,
    sheet: Sheet,
}

impl Modifier {
    /// Reads a modifier's CSS under the web's rules: every selector starts
    /// with `.this` or holds `:has(+ .this)`, boxes are positioned relative or absolute, and every
    /// image is one of the assets. A sheet that breaks one is refused whole.
    pub fn parse(source: ModifierSource<'_>) -> Result<Modifier, SheetError> {
        let ModifierSource {
            name,
            css,
            assets,
            priority,
            extra_wraps,
            order,
        } = source;
        let class = Arc::from(format!("chat__emote_container--{name}"));
        let sheet = Sheet::scoped(css, &class, assets)?;
        Ok(Modifier {
            name: name.to_owned(),
            order,
            priority,
            extra_wraps,
            sheet,
        })
    }

    /// Reads an emote's own CSS, of the emote with this id in its room. It goes
    /// in the emote's modifiers, all around the others. Its `order` is after
    /// every modifier of the room, by the emotes' names; an emote's default
    /// modifiers go before those typed.
    pub fn for_emote(
        id: u64,
        css: &str,
        assets: &BTreeMap<String, Image>,
        extra_wraps: u32,
        order: u64,
    ) -> Result<Modifier, SheetError> {
        Modifier::parse(ModifierSource {
            name: &format!("css_{id}"),
            css,
            assets,
            priority: -1,
            extra_wraps,
            order,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it styles emotes by what is beside them.
    pub fn is_beside(&self) -> bool {
        self.sheet.is_beside()
    }

    /// The properties, at-rules and selectors that were skipped because this
    /// crate doesn't draw them.
    pub fn unsupported(&self) -> &[String] {
        &self.sheet.unsupported
    }
}

/// A sprite sheet's frames, side by side in the emote's images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub frame_count: u32,
    pub duration: Duration,
    pub iteration_count: u32,
    pub end_on_frame: u32,
    pub loop_forever: bool,
    pub alternate_direction: bool,
}

/// An emote as its room describes it.
#[derive(Clone, Debug)]
pub struct Source<'a> {
    pub name: &'a str,
    /// Its picture at each density, the room's first one first.
    pub images: Vec<(Image, f32)>,
    pub sprite: Option<Sprite>,
}

/// How an emote is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    /// Whether its animations go on for as long as it shows.
    pub animate_forever: bool,
    /// Whether the pointer is over it.
    pub hover: bool,
    /// Whether nothing moves: it shows as its styles have it without their
    /// animations, and its images' first frames.
    pub still: bool,
    /// The least time between two versions of a picture whose pixels change,
    /// which costs far more than moving it.
    pub redraw_interval: Duration,
}

/// What is right beside an emote in its line, text aside.
#[derive(Clone, Copy, Debug, Default)]
pub enum Beside<'a> {
    #[default]
    Nothing,
    /// Another emote, shown by the same rules as [`Emote::new`]'s.
    Emote {
        name: &'a str,
        /// Whether it has a [`Sprite`].
        animated: bool,
        modifiers: &'a [Arc<Modifier>],
        options: Options,
    },
    /// Any other element, by its classes on the web.
    Element(&'a [&'a str]),
}

/// What is beside an emote, which its modifiers can style and whose modifiers
/// can style it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Neighbors<'a> {
    pub before: Beside<'a>,
    pub after: Beside<'a>,
}

/// Why an emote can't be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EmoteError {
    #[error("the emote has no usable image")]
    Image,
    #[error("the emote's sprite has no frames")]
    Sprite,
    #[error("the emote has too many modifiers")]
    TooManyModifiers,
}

/// One line of text drawn, in CSS px from where its baseline starts.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub image: Image,
    /// The image's left edge, rightwards.
    pub left: f32,
    /// The image's top edge, upwards.
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// How far the text moves the pen.
    pub advance: f32,
}

/// A font's extents either side of its baseline, in CSS px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
}

/// The platform's fonts, for modifiers that draw emoji. Asked on every frame
/// that shows text, so it should keep what it draws.
pub trait Glyphs {
    /// `text` in the platform's colours at `size` CSS px, or none if it can't
    /// be drawn.
    fn text(&mut self, text: &str, size: f32) -> Option<Glyph>;

    /// The text font's extents at `size` CSS px, which place the baseline.
    fn line(&mut self, size: f32) -> LineMetrics;
}

/// For a host with no fonts: modifiers' text doesn't show.
pub struct NoGlyphs;

impl Glyphs for NoGlyphs {
    fn text(&mut self, _: &str, _: f32) -> Option<Glyph> {
        None
    }

    fn line(&mut self, _: f32) -> LineMetrics {
        LineMetrics::default()
    }
}

/// A texture to draw, and how.
#[derive(Clone, Debug)]
pub struct Layer {
    pub texture: Arc<Texture>,
    /// From the texture's pixels to the output's.
    pub matrix: Matrix,
    pub opacity: f32,
    /// What it shows within, in the output's pixels; everywhere if none.
    pub clip: Option<Polygon>,
    pub(crate) blend: BlendMode,
}

impl Layer {
    /// The output's pixels this can touch.
    pub fn bounds(&self) -> Rect {
        let quad = Rect::sized(self.texture.width() as f32, self.texture.height() as f32);
        let bounds = Polygon::from(quad).map(self.matrix).bounds();
        self.clip
            .as_ref()
            .map_or(bounds, |c| bounds.meet(c.bounds()))
    }
}

/// `layers` drawn over each other into one picture, whose top left is at `x`,
/// `y` in theirs. None for an empty picture.
pub fn flatten(layers: &[Layer], x: f32, y: f32, width: u32, height: u32) -> Option<Texture> {
    let mut pixmap = Pixmap::new(width, height)?;
    for layer in layers {
        paint(&mut pixmap, layer, Matrix::translate(-x, -y));
    }
    Some(Texture::new(width, height, pixmap.take()))
}

/// The room an emote takes up in a line, in CSS px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// The emote's own box in it, before any transform.
    pub picture: Rect,
}

struct Styled {
    own: Computed,
    before: Computed,
    after: Computed,
}

/// An emote with its modifiers applied. One serves every place that shows it
/// with the same options, each at its own time.
pub struct Emote {
    id: u64,
    /// Outermost first; the last is the emote.
    nodes: Vec<Styled>,
    layout: Layout,
    still: bool,
    redraw_interval: Duration,
    cache: Cache,
}

fn ms(d: Duration) -> Ms {
    d.as_nanos() as f64 / 1e6
}

/// `modifiers` without those that repeat an earlier one's name.
fn unique<'a>(modifiers: impl IntoIterator<Item = &'a Arc<Modifier>>) -> Vec<&'a Modifier> {
    let mut out: Vec<&Modifier> = Vec::new();
    for m in modifiers {
        if !out.iter().any(|u| u.name == m.name) {
            out.push(m);
        }
    }
    out
}

/// The elements the web makes of an emote, outermost first.
fn chain(
    emote: &str,
    animated: bool,
    modifiers: &[Arc<Modifier>],
    options: Options,
) -> Result<Vec<Element>, EmoteError> {
    if modifiers.len() > MAX_MODIFIERS {
        return Err(EmoteError::TooManyModifiers);
    }
    let mut wraps: Vec<&Modifier> = unique(modifiers);
    wraps.sort_by_key(|m| std::cmp::Reverse(m.priority));

    // Classes from the emote outwards, turned round at the end.
    let class = |s: String| Arc::<str>::from(s);
    let common = |list: &mut Vec<Arc<str>>, kind: &str| {
        if animated {
            list.push(class(format!("{kind}--animated")));
        }
        if options.animate_forever {
            list.push(class(format!("{kind}--animate_forever")));
        }
    };
    let mut classes = vec![
        "chat__emote".into(),
        class(format!("chat__emote--{}", emote)),
    ];
    common(&mut classes, "chat__emote");
    let mut path = vec![classes];
    let sprite_wrap = animated.then_some(("meme", 0));
    for (name, extra) in sprite_wrap
        .into_iter()
        .chain(wraps.iter().map(|m| (m.name.as_str(), m.extra_wraps)))
    {
        for i in (0..=extra).rev() {
            let mut classes = vec![
                "chat__emote_container".into(),
                class(format!("chat__emote_container--emote_{}", emote)),
            ];
            classes.push(class(match i {
                0 => format!("chat__emote_container--{name}"),
                i => format!("chat__emote_container--{name}__extra_{i}"),
            }));
            common(&mut classes, "chat__emote_container");
            path.push(classes);
            if path.len() > MAX_WRAPS {
                return Err(EmoteError::TooManyModifiers);
            }
        }
    }
    if let Some(outermost) = path.last_mut() {
        outermost.push(if sprite_wrap.is_none() && wraps.is_empty() {
            "chat__emote--root".into()
        } else {
            "chat__emote_container--root".into()
        });
    }
    path.reverse();
    Ok(path
        .into_iter()
        .map(|classes| Element {
            classes,
            hover: options.hover,
        })
        .collect())
}

impl<'a> Beside<'a> {
    fn chain(&self) -> Vec<Element> {
        match *self {
            Beside::Nothing => Vec::new(),
            // One that can't be drawn isn't there.
            Beside::Emote {
                name,
                animated,
                modifiers,
                options,
            } => chain(name, animated, modifiers, options).unwrap_or_default(),
            Beside::Element(classes) => vec![Element {
                classes: classes.iter().map(|c| Arc::from(*c)).collect(),
                hover: false,
            }],
        }
    }

    fn modifiers(&self) -> &'a [Arc<Modifier>] {
        match *self {
            Beside::Emote { modifiers, .. } if modifiers.len() <= MAX_MODIFIERS => modifiers,
            _ => &[],
        }
    }
}

impl Emote {
    /// `modifiers` are in the order typed. The nearer the emote, the higher
    /// the priority, and the earlier it's typed among equals.
    pub fn new(
        source: Source<'_>,
        modifiers: &[Arc<Modifier>],
        options: Options,
        neighbors: Neighbors<'_>,
    ) -> Result<Emote, EmoteError> {
        let path = chain(source.name, source.sprite.is_some(), modifiers, options)?;
        let (first, density) = source.images.first().cloned().ok_or(EmoteError::Image)?;
        let (width, height) = (
            first.width() as f32 / density,
            first.height() as f32 / density,
        );
        let frames = source.sprite.map_or(1, |s| s.frame_count);
        if frames == 0 {
            return Err(EmoteError::Sprite);
        }
        let side = |v: f32| v > 0.0 && v <= MAX_EMOTE_SIDE;
        if !side(width / frames as f32) || !side(height) {
            return Err(EmoteError::Image);
        }
        let images = ImageSet::new(source.images).ok_or(EmoteError::Image)?;

        let vars = variables(&first, width, height, source.sprite);
        let picture = Decl {
            important: false,
            body: crate::value::Body::Set(crate::style::Value::BackgroundImage(vec![
                crate::value::Picture::Images(images),
            ])),
        };
        let base = Sheet::global(BASE).unwrap_or_default();
        let Neighbors { before, after } = neighbors;
        let mut all = unique(
            modifiers
                .iter()
                .chain(before.modifiers())
                .chain(after.modifiers()),
        );
        all.sort_by_key(|m| m.order);
        let depth = path.len();
        let family = Family([before.chain(), path, after.chain()]);
        let sheets = Sheets::new(
            std::iter::once(&base).chain(all.iter().map(|m| &m.sheet)),
            &family,
        );
        let mut nodes: Vec<Styled> = Vec::new();
        for n in 0..depth {
            let mut own = vars.clone();
            if n + 1 == depth {
                own.push(picture.clone());
            }
            let weight: Specificity = (1, 1, 0);
            let own = compute(
                &sheets,
                n,
                Part::Element,
                nodes.last().map(|p| &p.own),
                &[(weight, own)],
            );
            let before = compute(&sheets, n, Part::Before, Some(&own), &[]);
            let after = compute(&sheets, n, Part::After, Some(&own), &[]);
            let mut node = Styled { own, before, after };
            if options.still {
                for part in [&mut node.own, &mut node.before, &mut node.after] {
                    part.animations.clear();
                }
            }
            nodes.push(node);
        }

        let placed = layout(nodes.iter().map(|n| &n.own.style));
        let (width, height) = placed.first().map(|p| p.outer).unwrap_or_default();
        // A sprite's box is its frame's.
        let shown = placed.len() - usize::from(source.sprite.is_some());
        let picture = placed
            .iter()
            .take(shown)
            .fold(Rect::default(), |at, p| Rect {
                x: at.x + p.rect.x,
                y: at.y + p.rect.y,
                ..p.rect
            });
        let layout = Layout {
            width,
            height,
            picture,
        };
        Ok(Emote {
            id: crate::image::next_id(),
            nodes,
            layout,
            still: options.still,
            redraw_interval: options.redraw_interval,
            cache: Cache::default(),
        })
    }

    /// The room it takes up, which its modifiers can widen but animations
    /// never change.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// What to draw `time` after it appeared, at `scale` device px to a CSS
    /// px, bottom layer first. The origin is [`Layout`]'s top left corner.
    ///
    /// Textures are kept in `textures`, which emotes share, or in the emote,
    /// so one that only moves or fades keeps its [`Texture::id`].
    pub fn layers(
        &mut self,
        time: Duration,
        scale: f32,
        textures: &mut Textures,
        glyphs: &mut dyn Glyphs,
    ) -> Vec<Layer> {
        let Some((scene, clip)) = self.scene(time, scale, glyphs) else {
            return Vec::new();
        };
        Rasterizer::new(textures, &mut self.cache).layers(
            &scene,
            Matrix::scale(scale, scale),
            &clip,
        )
    }

    /// What tells it from every other emote made.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// As [`Emote::layers`], with only the pictures there are. For each that
    /// is missing there's a job, and until that's done the place shows what
    /// it last did. `spots` belongs to one showing of the emote.
    pub fn place(
        &self,
        time: Duration,
        scale: f32,
        pictures: &mut Pictures,
        spots: &mut Spots,
        glyphs: &mut dyn Glyphs,
    ) -> (Vec<Layer>, Vec<Job>) {
        let Some((scene, clip)) = self.scene(time, scale, glyphs) else {
            return (Vec::new(), Vec::new());
        };
        let mut placer = Placer::new(pictures, spots, self.id);
        let layers = placer.layers(&scene, Matrix::scale(scale, scale), &clip);
        (layers, placer.finish())
    }

    /// What shows at `time`, and within what of the output's pixels.
    fn scene(
        &self,
        time: Duration,
        scale: f32,
        glyphs: &mut dyn Glyphs,
    ) -> Option<(Group, Polygon)> {
        if !(0.05..=16.0).contains(&scale) {
            return None;
        }
        let t = if self.still { 0.0 } else { ms(time) };
        let coarse = self.coarse(t);
        let nodes: Vec<Node> = self
            .nodes
            .iter()
            .map(|n| {
                let boxed = |c: &Computed| Boxed {
                    style: c.at(t, coarse),
                    moving: c.moving(t),
                };
                let pseudo = |c: &Computed| c.style.content.is_some().then(|| boxed(c));
                Node {
                    own: boxed(&n.own),
                    before: pseudo(&n.before),
                    after: pseudo(&n.after),
                }
            })
            .collect();
        let placed = layout(nodes.iter().map(|n| &n.own.style));
        let scene = Painter {
            nodes: &nodes,
            placed: &placed,
            view: View {
                scale,
                time: coarse,
            },
            glyphs,
        }
        .scene();
        let Rect {
            x,
            y,
            width,
            height,
        } = self.layout.picture.grow(REACH);
        let clip = Rect {
            x: x * scale,
            y: y * scale,
            width: width * scale,
            height: height * scale,
        };
        Some((scene, clip.into()))
    }

    /// The time that pictures whose pixels change are drawn at.
    fn coarse(&self, t: Ms) -> Ms {
        let every = ms(self.redraw_interval);
        if every > 0.0 {
            (t / every).floor() * every
        } else {
            t
        }
    }

    /// When the layers may next differ from those at `time`: `time` itself if
    /// they change all the time, none if they never will.
    pub fn next_change(&self, time: Duration) -> Option<Duration> {
        if self.still {
            return None;
        }
        let (t, coarse) = (ms(time), self.coarse(ms(time)));
        let every = ms(self.redraw_interval);
        let next = |c: &Computed| {
            let frame = c.next_frame(t, coarse).map(|next| match every > 0.0 {
                true => (next / every).ceil() * every,
                false => next,
            });
            [c.next_change(t), frame]
        };
        self.nodes
            .iter()
            .flat_map(|n| {
                let pseudo = |c: &Computed| c.style.content.is_some().then(|| next(c));
                [
                    next(&n.own),
                    pseudo(&n.before).unwrap_or_default(),
                    pseudo(&n.after).unwrap_or_default(),
                ]
            })
            .flatten()
            .flatten()
            .min_by(f64::total_cmp)
            .map(|next| {
                if next <= t {
                    time
                } else {
                    Duration::from_nanos((next * 1e6).ceil().min(9e18) as i64)
                }
            })
    }

    /// How many textures it has drawn, besides the parts of images that
    /// [`Textures`] keeps.
    pub fn textures_drawn(&self) -> u64 {
        self.cache.drawn()
    }

    /// The bytes of the textures it keeps.
    pub fn texture_bytes(&self) -> usize {
        self.cache.bytes()
    }
}

/// The variables the web gives an emote's elements (StyleSheet.tsx).
fn variables(first: &Image, width: f32, height: f32, sprite: Option<Sprite>) -> Vec<Decl> {
    let px = |v: f32| vec![Tok::Dim(v, "px".into())];
    let number = |v: f32| vec![Tok::Num(v)];
    let word = |v: &str| vec![Tok::Ident(v.into())];
    let frames = sprite.map_or(1, |s| s.frame_count.max(1)) as f32;
    let mut out = vec![
        custom("--width", px(width / frames)),
        custom("--height", px(height)),
        custom(
            "--background-image",
            vec![Tok::Image(ImageSet::one(first.clone()))],
        ),
    ];
    if let Some(s) = sprite {
        let turns = s.iteration_count as f32 + s.end_on_frame as f32 / frames;
        let (direction, reverse) = if s.alternate_direction {
            ("alternate", "alternate-reverse")
        } else {
            ("normal", "reverse")
        };
        out.extend([
            custom("--animation-duration-ms", number(ms(s.duration) as f32)),
            custom("--animation-iterations", number(s.iteration_count as f32)),
            custom(
                "--animation-max-iterations",
                if s.loop_forever {
                    word("infinite")
                } else {
                    number(turns)
                },
            ),
            custom("--animation-spritesheet-width", px(width)),
            custom("--animation-end-on-frame", number(s.end_on_frame as f32)),
            custom("--animation-frame-count", number(frames)),
            custom("--animation-direction", word(direction)),
            custom("--animation-reverse-direction", word(reverse)),
        ]);
    }
    out
}
