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

/// Random numbers from 0 to 1.
fn random() -> impl FnMut() -> f32 {
    let mut state = 0x9e37_79b9_u32;
    move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 8) as f32 / (1 << 24) as f32
    }
}

#[test]
fn direct_copies_are_tiny_skias() {
    let mut next = random();
    let mut noise = |width: u32, height: u32| {
        let mut out = Pixmap::new(width, height).unwrap();
        for p in out.data_mut().as_chunks_mut::<4>().0 {
            let a = (next() * 1.5).min(1.0) * 255.0;
            *p = [next() * a, next() * a, next() * a, a].map(|v| v as u8);
        }
        out
    };
    let pictures: Vec<Pixmap> = (0..8).map(|i| noise(20 + 3 * i, 41 - 2 * i)).collect();
    let page = noise(48, 48);
    let mut next = random();
    for round in 0..4000 {
        let pixels = &pictures[round % pictures.len()];
        let mut to = |low: f32, high: f32| low + (high - low) * next();
        let (mut m, mut blend) = (Matrix::IDENTITY, BlendMode::SourceOver);
        (m.e, m.f) = (to(-15.0, 40.0), to(-15.0, 40.0));
        let side = |v: f32| if v < 0.0 { v - 0.3 } else { v + 0.3 };
        let (x, y) = (side(to(-2.0, 2.0)), side(to(-2.0, 2.0)));
        match round % 4 {
            0 => (m.e, m.f) = (m.e.round(), m.f.round()),
            1 => {}
            2 => (m.a, m.d) = (x, y),
            _ => (m.a, m.b, m.c, m.d) = (0.0, x, y, 0.0),
        }
        if round % 8 > 3 {
            blend = BlendMode::Screen;
        }
        let clip = Rect {
            x: to(-5.0, 20.0),
            y: to(-5.0, 20.0),
            width: to(1.0, 50.0),
            height: to(1.0, 50.0),
        };
        let clip = Polygon::from(clip);
        let look = Look {
            opacity: 1.0,
            blend,
        };
        let (mut ours, mut theirs) = (page.clone(), page.clone());
        draw(&mut ours, pixels.as_ref(), m, &clip, look);
        let quad = Rect::sized(pixels.width() as f32, pixels.height() as f32);
        let shape = Polygon::from(quad).map(m).meet(&clip);
        sample(&mut theirs, pixels.as_ref(), m, &shape, blend);
        // Interpolating noise, a last digit of the place makes a step or two.
        let off = ours.data().iter().zip(theirs.data());
        let off = off.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(off <= 2, "off by {off}: {m:?} {blend:?} {shape:?}");
    }
}

#[test]
fn colours_past_their_alpha_stay_bright() {
    let (white, odd) = ([255; 4], [201, 200, 200, 200]);
    let mut line = [white];
    over(&mut line, &[odd]);
    assert_eq!(line, [white]);
    screen(&mut line, &[odd]);
    assert_eq!(line, [white]);
    assert_eq!(
        [0.0, 0.49, 0.51, 254.51, 255.0].map(byte),
        [0, 0, 1, 255, 255]
    );
}

#[test]
fn a_gradient_goes_on_past_its_stops() {
    let color = |v: f32| Rgba {
        r: v,
        g: v,
        b: v,
        a: 1.0,
    };
    let steps = Steps::new(&[(0.2, color(0.0)), (0.7, color(1.0))]);
    for (t, v) in [
        (f32::NEG_INFINITY, 0.0),
        (0.2, 0.0),
        (0.45, 0.5),
        (0.7, 1.0),
        (f32::INFINITY, 1.0),
    ] {
        assert!((steps.at(t)[0] - v).abs() < 1e-6, "{t}");
    }
}
