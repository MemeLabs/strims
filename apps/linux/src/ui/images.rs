// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Pictures from the network. Peers choose them, so what one decodes to is
//! bounded.

use gtk::gdk;
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf, PixbufLoader};
use gtk::prelude::*;
use strims_proto::network::v1::directory::{
    ListingSnippetImage, listing_snippet_image::SourceOneof,
};
use strims_proto::r#type::Image;

/// The most pixels an image decodes to; a larger one is dropped.
const MAX_PIXELS: i64 = 16 << 20;

pub fn pixbuf(data: &[u8]) -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    // The size comes from the header, before the pixels are decoded.
    let too_large = std::rc::Rc::new(std::cell::Cell::new(false));
    loader.connect_size_prepared({
        let too_large = too_large.clone();
        move |loader, w, h| {
            if i64::from(w) * i64::from(h) > MAX_PIXELS {
                too_large.set(true);
                loader.set_size(1, 1);
            }
        }
    });
    let written = loader.write(data);
    let closed = loader.close();
    if written.is_err() || closed.is_err() || too_large.get() {
        return None;
    }
    loader.pixbuf()
}

pub fn texture(data: &[u8]) -> Option<gdk::Texture> {
    pixbuf(data).map(|p| gdk::Texture::for_pixbuf(&p))
}

pub fn image(image: &Image) -> Option<gdk::Texture> {
    texture(&image.data)
}

/// A snippet's picture. One named by a URL isn't fetched: that would tell
/// its host who is looking.
pub fn snippet(source: Option<&ListingSnippetImage>) -> Option<gdk::Texture> {
    snippet_pixbuf(source).map(|p| gdk::Texture::for_pixbuf(&p))
}

fn snippet_pixbuf(source: Option<&ListingSnippetImage>) -> Option<Pixbuf> {
    match source?.source_oneof.as_ref()? {
        SourceOneof::Image(i) => pixbuf(&i.data),
        SourceOneof::Url(_) => None,
    }
}

/// The size a thumbnail is kept at.
const THUMBNAIL: (i32, i32) = (480, 270);

/// A snippet's thumbnail at 16:9, its sides or its top and bottom cut to
/// fit; the placeholder's, on black, without one.
pub fn thumbnail(source: Option<&ListingSnippetImage>) -> Option<gdk::Texture> {
    let (width, height) = THUMBNAIL;
    let (picture, cover) = match snippet_pixbuf(source) {
        Some(p) => (p, true),
        None => (pixbuf(super::MONKEY)?, false),
    };
    let (sx, sy) = (
        f64::from(width) / f64::from(picture.width()),
        f64::from(height) / f64::from(picture.height()),
    );
    let scale = if cover { sx.max(sy) } else { sx.min(sy) };
    let (w, h) = (
        f64::from(picture.width()) * scale,
        f64::from(picture.height()) * scale,
    );
    let (x, y) = ((f64::from(width) - w) / 2.0, (f64::from(height) - h) / 2.0);
    let out = Pixbuf::new(Colorspace::Rgb, true, 8, width, height)?;
    out.fill(0x0000_00ff);
    #[allow(clippy::cast_possible_truncation)]
    let (left, top, right, bottom) = (
        x.max(0.0).ceil() as i32,
        y.max(0.0).ceil() as i32,
        (x + w).min(f64::from(width)).floor() as i32,
        (y + h).min(f64::from(height)).floor() as i32,
    );
    picture.composite(
        &out,
        left,
        top,
        right - left,
        bottom - top,
        x,
        y,
        scale,
        scale,
        InterpType::Bilinear,
        255,
    );
    Some(gdk::Texture::for_pixbuf(&out))
}
