// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Pictures from the network. Peers choose them, so what one decodes to is
//! bounded.

use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf, PixbufLoader};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::network::v1::directory::{
    ListingSnippetImage, listing_snippet_image::SourceOneof,
};
use strims_proto::r#type::{Image, ImageType};

use crate::api::ApiError;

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

/// A picture's size and its pixels, RGBA with the colours apart from alpha:
/// `width` by `height` for an SVG, which has no size of its own.
pub fn rgba(data: &[u8], width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
    let picture = if image_kind(data) == Some(ImageType::Svg) {
        let side = |v: u32| i32::try_from(v).ok();
        let (w, h) = (side(width)?, side(height)?);
        if i64::from(w) * i64::from(h) > MAX_PIXELS {
            return None;
        }
        let loader = PixbufLoader::new();
        loader.connect_size_prepared(move |loader, _, _| loader.set_size(w, h));
        let written = loader.write(data);
        let closed = loader.close();
        written.ok()?;
        closed.ok()?;
        loader.pixbuf()?
    } else {
        pixbuf(data)?
    };
    let picture = if picture.has_alpha() {
        picture
    } else {
        picture.add_alpha(false, 0, 0, 0).ok()?
    };
    let side = |v: i32| usize::try_from(v).ok();
    let (row, stride) = (side(picture.width())? * 4, side(picture.rowstride())?);
    let bytes = picture.read_pixel_bytes();
    let rows = bytes.chunks(stride).take(side(picture.height())?);
    let pixels = rows.filter_map(|r| r.get(..row)).flatten().copied();
    let pixels = pixels.collect();
    let side = |v: i32| v.unsigned_abs();
    Some((side(picture.width()), side(picture.height()), pixels))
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

/// The kinds of pictures a place takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    /// Any kind a browser shows.
    Any,
    /// PNG and GIF.
    Emote,
}

/// A picture file of at most `max` bytes.
pub async fn read_image(file: &gio::File, takes: Takes, max: usize) -> Result<Image, ApiError> {
    let failed = |e: glib::Error| ApiError::new(e.message());
    let info = file
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_SIZE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(failed)?;
    if usize::try_from(info.size()).map_or(true, |size| size > max) {
        let max = glib::format_size(max as u64);
        return Err(ApiError::new(format!("the picture is larger than {max}")));
    }
    let (data, _) = file.load_contents_future().await.map_err(failed)?;
    let kind = image_kind(&data).ok_or_else(|| ApiError::new("that file isn't a picture"))?;
    if takes == Takes::Emote && !matches!(kind, ImageType::Png | ImageType::Gif) {
        return Err(ApiError::new("an emote's picture is a PNG or a GIF"));
    }
    let texture = texture(&data).ok_or_else(|| ApiError::new("that picture can't be read here"))?;
    Ok(Image {
        r#type: kind.into(),
        width: texture.width().unsigned_abs(),
        height: texture.height().unsigned_abs(),
        data: data.to_vec(),
    })
}

/// The kind of picture a file is, of those every client shows.
fn image_kind(data: &[u8]) -> Option<ImageType> {
    let kind = match data {
        [0x89, b'P', b'N', b'G', ..] => ImageType::Png,
        [0xff, 0xd8, 0xff, ..] => ImageType::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageType::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageType::Webp,
        [_, _, _, size, b'f', b't', b'y', b'p', ..]
            if data
                .get(8..usize::from(*size).min(data.len()))
                .unwrap_or_default()
                .chunks(4)
                .any(|brand| brand == b"avif" || brand == b"avis") =>
        {
            ImageType::Avif
        }
        _ => {
            let start = String::from_utf8_lossy(data.get(..4096).unwrap_or(data));
            let start = start.trim_start_matches('\u{feff}').trim_start();
            if !(start.starts_with('<') && start.contains("<svg")) {
                return None;
            }
            ImageType::Svg
        }
    };
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_kinds_are_told_by_their_bytes() {
        for (data, kind) in [
            (&b"\x89PNG\r\n"[..], Some(ImageType::Png)),
            (b"GIF89a", Some(ImageType::Gif)),
            (b"\0\0\0\x1cftypavif\0\0\0\0mif1miaf", Some(ImageType::Avif)),
            (b"\0\0\0\x18ftypmif1\0\0\0\0avif", Some(ImageType::Avif)),
            (b"\0\0\0\x14ftypisom\0\0\0\0mp41", None),
            (b"<svg xmlns='x'/>", Some(ImageType::Svg)),
            (
                b"\xef\xbb\xbf<?xml version='1.0'?>\n<!-- a -->\n<svg/>",
                Some(ImageType::Svg),
            ),
            (b"<html></html>", None),
            (b"the <svg> element", None),
            (b"", None),
        ] {
            assert_eq!(image_kind(data), kind, "{data:?}");
        }
    }
}
