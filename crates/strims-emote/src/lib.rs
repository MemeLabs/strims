// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Chat emotes and the CSS modifiers on them, drawn for the native apps.
//!
//! A [`Modifier`] is a room's style sheet, read once. An [`Emote`] is an
//! emote with its modifiers applied, and [`Emote::layers`] gives what to draw
//! at a time: textures, each with a matrix, an opacity and a clip, that the
//! platform's GPU puts together. Only pixels that change are drawn again.
//!
//! The host decodes images, draws text ([`Glyphs`]) and keeps the time.

mod anim;
mod apng;
mod css;
mod emote;
mod geom;
mod image;
mod job;
mod raster;
mod scene;
mod style;
mod value;

pub use css::{MAX_CSS_BYTES, MAX_RULES, SheetError};
pub use emote::{
    Beside, Emote, EmoteError, Glyph, Glyphs, Layer, Layout, LineMetrics, MAX_EMOTE_SIDE,
    MAX_MODIFIERS, MAX_WRAPS, Modifier, ModifierSource, Neighbors, NoGlyphs, Options, Source,
    Sprite, flatten,
};
pub use geom::{Matrix, Point, Polygon, Rect};
pub use image::{
    BadImage, Decoder, Image, MAX_FRAMES, MAX_IMAGE_SIDE, MAX_PNG_BYTES, PngError, Texture,
    Textures,
};
pub use job::{Drawn, Job, Painter, Pictures, Spots};
pub use style::PROPERTIES;

#[cfg(test)]
mod wpt_test;
