// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The storybook's pictures, compared pixel by pixel.

use std::path::Path;

use gtk::{gdk, glib, prelude::*};

const DIFFERS: [u8; 4] = [255, 0, 170, 255];

/// Rows of RGBA pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pixels: Vec<[u8; 4]>,
}

/// How two pictures differ.
#[derive(Debug, PartialEq, Eq)]
pub struct Diff {
    pub changed: usize,
    /// The changed pixels' bounds: x, y, width and height.
    pub bounds: [usize; 4],
    /// The most a channel changed.
    pub delta: u8,
    /// The head, faded, with what changed marked.
    pub marked: Picture,
}

impl Picture {
    /// `None` unless there are `width` times `height` pixels.
    pub fn new(width: usize, height: usize, pixels: Vec<[u8; 4]>) -> Option<Picture> {
        (pixels.len() == width * height).then_some(Picture {
            width,
            height,
            pixels,
        })
    }

    pub fn load(path: &Path) -> Result<Picture, glib::Error> {
        let texture = gdk::Texture::from_filename(path)?;
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        let width = usize::try_from(texture.width()).unwrap_or(0);
        let pixels: Vec<[u8; 4]> = bytes
            .chunks(stride.max(1))
            .flat_map(|row| row.as_chunks().0.iter().take(width).copied())
            .collect();
        Ok(Picture {
            width,
            height: pixels.len() / width.max(1),
            pixels,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), glib::BoolError> {
        let side = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
        gdk::MemoryTexture::new(
            side(self.width),
            side(self.height),
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from(self.pixels.as_flattened()),
            self.width * 4,
        )
        .save_to_png(path)
    }

    fn at(&self, x: usize, y: usize) -> Option<[u8; 4]> {
        (x < self.width)
            .then(|| self.pixels.get(y * self.width + x).copied())
            .flatten()
    }

    /// `None` if `head` is the same picture. A pixel only one has differs.
    pub fn diff(&self, head: &Picture) -> Option<Diff> {
        if self == head {
            return None;
        }
        let (width, height) = (self.width.max(head.width), self.height.max(head.height));
        let (mut changed, mut delta) = (0, 0);
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (a, b) = (self.at(x, y), head.at(x, y));
                if a == b {
                    pixels.push(b.map_or(DIFFERS, faded));
                    continue;
                }
                pixels.push(DIFFERS);
                changed += 1;
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
                if let (Some(a), Some(b)) = (a, b) {
                    let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
                    delta = delta.max(most.unwrap_or(0));
                }
            }
        }
        Some(Diff {
            changed,
            bounds: [
                left,
                top,
                right.saturating_sub(left),
                bottom.saturating_sub(top),
            ],
            delta,
            marked: Picture {
                width,
                height,
                pixels,
            },
        })
    }
}

/// A pixel's grey, most of the way to white.
fn faded([r, g, b, _]: [u8; 4]) -> [u8; 4] {
    let grey = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
    let v = u8::try_from(255 - (255 - grey) * 3 / 10).unwrap_or(255);
    [v, v, v, 255]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const GREY: [u8; 4] = [100, 100, 100, 255];

    fn grey(width: usize, height: usize) -> Picture {
        Picture::new(width, height, vec![GREY; width * height]).unwrap()
    }

    #[test]
    fn the_same_picture_has_no_diff() {
        assert_eq!(grey(4, 3).diff(&grey(4, 3)), None);
    }

    #[test]
    fn changed_pixels_are_counted_bounded_and_marked() {
        let mut head = grey(5, 4);
        head.pixels[5 + 1] = [100, 90, 100, 255];
        head.pixels[2 * 5 + 3] = [130, 100, 100, 255];
        let diff = grey(5, 4).diff(&head).unwrap();
        assert_eq!((diff.changed, diff.delta), (2, 30));
        assert_eq!(diff.bounds, [1, 1, 3, 2]);
        assert_eq!(diff.marked.at(1, 1), Some(DIFFERS));
        assert_eq!(diff.marked.at(0, 0), Some(faded(GREY)));
    }

    #[test]
    fn a_resized_picture_differs_where_only_one_has_pixels() {
        let diff = grey(4, 4).diff(&grey(6, 3)).unwrap();
        // Two columns of three rows gained, and a row of four lost; the
        // corner neither has isn't counted.
        assert_eq!((diff.changed, diff.delta), (2 * 3 + 4, 0));
        assert_eq!((diff.marked.width, diff.marked.height), (6, 4));
    }

    #[test]
    fn a_saved_picture_loads_the_same() {
        let path = std::env::temp_dir().join(format!("strims-picture-{}.png", std::process::id()));
        let mut picture = grey(7, 3);
        picture.pixels[4] = [1, 2, 3, 255];
        picture.save(&path).unwrap();
        let loaded = Picture::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(loaded.unwrap(), picture);
    }
}
