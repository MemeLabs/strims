// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Pixmap {
    let data = rgba.repeat((width * height) as usize);
    Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(width, height).unwrap()).unwrap()
}

#[test]
fn opacity_reaches_partly_covered_edges() {
    let red = solid(40, 40, [255, 0, 0, 255]);
    let mut out = Pixmap::new(50, 50).unwrap();
    let clip = Polygon::from(Rect {
        x: 0.0,
        y: 5.6,
        width: 50.0,
        height: 30.0,
    });
    let matrix = Matrix {
        a: 0.9,
        d: 0.7,
        e: 3.3,
        f: 2.2,
        ..Matrix::IDENTITY
    };
    draw(
        &mut out,
        red.as_ref(),
        matrix,
        &clip,
        Look {
            opacity: 0.05,
            blend: BlendMode::SourceOver,
        },
    );
    let alpha = |y| out.pixel(20, y).unwrap().alpha();
    assert!((4..=7).contains(&alpha(5)), "{}", alpha(5));
    assert_eq!(alpha(6), 13);
}

#[test]
fn a_fraction_of_a_pixel_is_interpolated() {
    let mut out = Pixmap::new(4, 1).unwrap();
    let pixels = Pixmap::from_vec(
        [[0, 0, 0, 255], [200, 200, 200, 255], [0, 0, 0, 255]].concat(),
        tiny_skia::IntSize::from_wh(3, 1).unwrap(),
    )
    .unwrap();
    let page = Polygon::from(Rect::sized(4.0, 1.0));
    draw(
        &mut out,
        pixels.as_ref(),
        Matrix::translate(0.5, 0.0),
        &page,
        Look {
            opacity: 1.0,
            blend: BlendMode::SourceOver,
        },
    );
    assert!((95..=105).contains(&out.pixel(1, 0).unwrap().red()));
}

#[test]
fn a_blur_spreads_evenly_and_keeps_its_weight() {
    let mut p = Pixmap::new(21, 21).unwrap();
    p.data_mut().as_chunks_mut::<4>().0[10 * 21 + 10] = [255; 4];
    blur(&mut p, 1.0, 1.0);
    let at = |x, y| p.pixel(x, y).unwrap().alpha();
    assert_eq!(at(9, 10), at(11, 10));
    assert_eq!(at(10, 9), at(9, 10));
    // A two-dimensional Gaussian's peak is 1 / 2 pi.
    assert!((39..=42).contains(&at(10, 10)));
    assert_eq!(at(10, 15), 0);
}

#[test]
fn colour_filters_match_their_definitions() {
    let grid = Grid {
        sx: 1.0,
        sy: 1.0,
        dx: 0.0,
        dy: 0.0,
        width: 1,
        height: 1,
    };
    let through = |f, rgba| filter(solid(1, 1, rgba), f, grid).unwrap().data().to_vec();
    assert_eq!(
        through(Filter::Grayscale(1.0), [255, 0, 0, 255]),
        [54, 54, 54, 255]
    );
    assert_eq!(
        through(Filter::Brightness(0.5), [200, 100, 0, 255]),
        [100, 50, 0, 255]
    );
    assert_eq!(
        through(Filter::Contrast(2.0), [128, 200, 20, 255]),
        [129, 255, 0, 255]
    );
    assert_eq!(
        through(Filter::Invert(1.0), [255, 0, 55, 255]),
        [0, 255, 200, 255]
    );
    assert_eq!(
        through(Filter::HueRotate(360.0), [10, 200, 30, 255]),
        [10, 200, 30, 255]
    );
    assert_eq!(through(Filter::Opacity(0.5), [255; 4]), [128; 4]);
}

#[test]
fn gradient_stops_without_places_are_spread() {
    let stop = |at: Option<f32>| Stop {
        color: Rgba::default(),
        at: at.map(|pct| Len { px: 0.0, pct }),
    };
    let at = |stops: &[Stop]| {
        place(stops, 100.0)
            .into_iter()
            .map(|(p, _)| p)
            .collect::<Vec<_>>()
    };
    assert_eq!(at(&[stop(None), stop(None), stop(None)]), [0.0, 0.5, 1.0]);
    // A stop never goes back behind one before it.
    assert_eq!(
        at(&[stop(Some(0.6)), stop(Some(0.2)), stop(None)]),
        [0.6, 0.6, 1.0]
    );
}

#[test]
fn a_wide_blur_is_near_a_gaussian() {
    let mut line: Vec<Rgba32> = vec![[0.0; 4]; 201];
    line[100] = [1000.0; 4];
    for sigma in [8.0, 9.3, 14.0] {
        let (mut exact, mut near) = (line.clone(), line.clone());
        gaussian(sigma)(&mut line.clone(), &mut exact);
        averages(sigma)(&mut line.clone(), &mut near);
        let peak = exact[100][0];
        for (e, n) in exact.iter().zip(&near) {
            assert!(
                (e[0] - n[0]).abs() < peak * 0.05,
                "{sigma}: {} {}",
                e[0],
                n[0]
            );
        }
    }
}
