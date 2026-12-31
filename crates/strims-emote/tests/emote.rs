// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Whole emotes under the storybook's modifiers (tests/data/modifiers.json,
//! which the compare example's --fixture writes).

// Tests panic on failure by design.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use proptest::prelude::*;
use strims_base::time::Duration;
use strims_emote::{
    Beside, Emote, EmoteError, Glyph, Glyphs, Image, Layer, LineMetrics, MAX_IMAGE_SIDE,
    MAX_MODIFIERS, Modifier, ModifierSource, Neighbors, NoGlyphs, Options, Source, Sprite,
    Textures, flatten,
};

struct Sheet {
    name: String,
    css: String,
    modifier: Arc<Modifier>,
}

fn image(width: u32, height: u32) -> Image {
    let data = (0..width * height)
        .flat_map(|i| [(i % 251) as u8, 90, 200, 255])
        .collect();
    Image::from_rgba(width, height, data).unwrap()
}

static SHEETS: LazyLock<Vec<Sheet>> = LazyLock::new(|| {
    let all: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("data/modifiers.json")).unwrap();
    let number = |v: &serde_json::Value| v.as_u64().unwrap() as u32;
    all.iter()
        .zip(0..)
        .map(|(m, order)| {
            let lines = m["css"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap());
            let css = lines.collect::<Vec<_>>().join("\n");
            let assets = m["assets"].as_object().unwrap().iter();
            let assets = assets
                .map(|(name, s)| (name.clone(), image(number(&s[0]), number(&s[1]))))
                .collect();
            let name = m["name"].as_str().unwrap().to_owned();
            let modifier = Modifier::parse(ModifierSource {
                name: &name,
                css: &css,
                assets: &assets,
                priority: number(&m["priority"]).into(),
                extra_wraps: number(&m["extra_wraps"]),
                order,
            })
            .expect(&name);
            Sheet {
                name,
                css,
                modifier: Arc::new(modifier),
            }
        })
        .collect()
});

/// A modifier without assets.
fn modifier(name: &str, css: &str, order: u64) -> Arc<Modifier> {
    let source = ModifierSource {
        name,
        css,
        assets: &BTreeMap::new(),
        priority: 0,
        extra_wraps: 0,
        order,
    };
    Arc::new(Modifier::parse(source).unwrap())
}

fn named(names: &str) -> Vec<Arc<Modifier>> {
    let find = |n: &str| {
        SHEETS
            .iter()
            .find(|s| s.name == n)
            .expect(n)
            .modifier
            .clone()
    };
    names
        .split(':')
        .filter(|n| !n.is_empty())
        .map(find)
        .collect()
}

const SPRITE: Sprite = Sprite {
    frame_count: 4,
    duration: Duration::from_millis(420),
    iteration_count: 3,
    end_on_frame: 2,
    loop_forever: false,
    alternate_direction: false,
};

const FOREVER: Options = Options {
    animate_forever: true,
    hover: false,
    still: false,
    redraw_interval: Duration::from_nanos(0),
};

const STILL: Options = Options {
    still: true,
    ..FOREVER
};

fn still(modifiers: &str, options: Options) -> Emote {
    let images = vec![(image(120, 120), 4.0), (image(30, 30), 1.0)];
    Emote::new(
        Source {
            name: "Still",
            images,
            sprite: None,
        },
        &named(modifiers),
        options,
        Neighbors::default(),
    )
    .unwrap()
}

fn sprite(modifiers: &str, options: Options) -> Emote {
    static SHEET: LazyLock<Image> = LazyLock::new(|| image(120, 30));
    let images = vec![(SHEET.clone(), 1.0)];
    Emote::new(
        Source {
            name: "Moving",
            images,
            sprite: Some(SPRITE),
        },
        &named(modifiers),
        options,
        Neighbors::default(),
    )
    .unwrap()
}

/// A square of ink for any text.
struct Squares(Image);

impl Glyphs for Squares {
    fn text(&mut self, _: &str, size: f32) -> Option<Glyph> {
        Some(Glyph {
            image: self.0.clone(),
            left: 0.0,
            top: size,
            width: size,
            height: size,
            advance: size,
        })
    }

    fn line(&mut self, size: f32) -> LineMetrics {
        LineMetrics {
            ascent: size,
            descent: 0.0,
        }
    }
}

fn at(emote: &mut Emote, ms: i64) -> Vec<Layer> {
    emote.layers(
        Duration::from_millis(ms),
        1.0,
        &mut Textures::new(),
        &mut Squares(image(20, 20)),
    )
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn every_modifier_is_read_whole() {
    assert_eq!(SHEETS.len(), 28);
    for s in SHEETS.iter() {
        assert_eq!(s.modifier.unsupported(), [""; 0], "{}", s.name);
    }
}

#[test]
fn every_modifier_draws_the_emote() {
    for s in SHEETS.iter() {
        for mut emote in [still(&s.name, FOREVER), sprite(&s.name, FOREVER)] {
            let shows = (0..40).any(|n| {
                let picture = flatten(&at(&mut emote, n * 97), 0.0, 0.0, 200, 80).unwrap();
                picture.data().as_chunks::<4>().0.iter().any(|p| p[3] > 0)
            });
            assert!(shows, "{}", s.name);
        }
    }
}

#[test]
fn boxes_are_the_webs() {
    // An emote 30 px wide: Emote.scss's 3px margins, and the modifier's own.
    for (modifiers, width) in [
        ("", 36.0),
        ("wide", 66.0),
        ("angel", 120.0),
        ("smol", 16.0),
        ("dank", 78.0),
    ] {
        let layout = still(modifiers, FOREVER).layout();
        assert!(
            close(layout.width, width) && close(layout.height, 30.0),
            "{modifiers}: {layout:?}"
        );
        assert!(
            close(layout.picture.width, 30.0) && close(layout.picture.height, 30.0),
            "{modifiers}: {layout:?}"
        );
        let layout = sprite(modifiers, FOREVER).layout();
        assert!(
            close(layout.width, width) && close(layout.picture.width, 30.0),
            "{modifiers} sprite: {layout:?}"
        );
    }
}

#[test]
fn wide_stretches_about_the_line() {
    let layers = at(&mut still("wide", FOREVER), 0);
    let [layer] = layers.as_slice() else {
        panic!("{layers:?}")
    };
    let b = layer.bounds();
    // 45 by 24 px, about the box's middle and 11px above its bottom.
    assert!(
        close(b.x, 10.5) && close(b.width, 45.0) && close(b.y, 3.8) && close(b.height, 24.0),
        "{b:?}"
    );
}

#[test]
fn priority_and_order_nest_modifiers() {
    let turned = |modifiers| at(&mut still(modifiers, FOREVER), 200).remove(0).matrix;
    // A quarter turn, then stretched sideways; or the other way about.
    let (inner, outer) = (turned("spin:wide"), turned("wide:spin"));
    assert!(close(inner.b.abs(), 0.8), "{inner:?}");
    assert!(close(outer.b.abs(), 1.5), "{outer:?}");
    // Gold's priority keeps it next to the emote wherever it's typed.
    let gold = |modifiers| at(&mut still(modifiers, FOREVER), 1500).remove(0).bounds();
    let (a, b) = (gold("gold:wide"), gold("wide:gold"));
    assert!(close(a.x, b.x) && close(a.width, b.width), "{a:?} {b:?}");
}

#[test]
fn only_changed_pixels_are_drawn_again() {
    let mut textures = Textures::new();
    let mut glyphs = Squares(image(20, 20));
    // These only move and fade, whatever their phases.
    let mut emote = sprite("angel:love:spin:wide", FOREVER);
    for n in 0..500 {
        emote.layers(
            Duration::from_millis(n * 16),
            3.0,
            &mut textures,
            &mut glyphs,
        );
    }
    assert_eq!(emote.textures_drawn(), 0);

    // Gold's glimmer passes in the first of its five seconds.
    let mut emote = still("gold:wide:spin", FOREVER);
    let mut drawn = |from: i64, to: i64| {
        let before = emote.textures_drawn();
        for t in (from..to).step_by(16) {
            emote.layers(Duration::from_millis(t), 1.0, &mut textures, &mut glyphs);
        }
        emote.textures_drawn() - before
    };
    assert!(drawn(0, 900) > 40);
    // The still gold, and again where the turn comes upright.
    assert!(drawn(1100, 4900) <= 5);
}

#[test]
fn a_redraw_interval_spares_pixels_but_not_movement() {
    let options = Options {
        redraw_interval: Duration::from_millis(100),
        ..FOREVER
    };
    let mut emote = still("gold:spin", options);
    let mut turns = Vec::new();
    for t in 0..50 {
        turns.push(at(&mut emote, t * 16)[0].matrix);
    }
    turns.dedup();
    assert_eq!(turns.len(), 50);
    // Two textures for each of the glimmer's eight steps, and one that stays.
    assert!(emote.textures_drawn() <= 17, "{}", emote.textures_drawn());
}

/// An animated PNG over an emote, as rain and snow lay it.
fn filmed(png: &[u8], css: &str, redraw_interval: Duration) -> Emote {
    let source = ModifierSource {
        name: "film",
        css: &format!(
            ".this::after {{ content: ''; position: absolute; z-index: 2; left: 0; right: 0; top: 0; bottom: 0; {css} }}"
        ),
        assets: &[("film.png".to_owned(), Image::from_png(png).unwrap())].into(),
        priority: 0,
        extra_wraps: 0,
        order: 0,
    };
    let modifier = Arc::new(Modifier::parse(source).unwrap());
    let source = Source {
        name: "a",
        images: vec![(image(16, 16), 1.0)],
        sprite: None,
    };
    let options = Options {
        redraw_interval,
        ..Options::default()
    };
    Emote::new(source, &[modifier], options, Neighbors::default()).unwrap()
}

#[test]
fn an_animated_image_plays() {
    let whole = include_bytes!("data/apng/whole.png");
    for css in [
        "background: url(film.png)",
        "background: red; mask-image: url(film.png)",
    ] {
        let mut emote = filmed(whole, css, Duration::ZERO);
        let mut textures = Textures::new();
        let mut at = |ms: i64| {
            let layers = emote.layers(Duration::from_millis(ms), 1.0, &mut textures, &mut NoGlyphs);
            let picture = flatten(&layers, 0.0, 0.0, 32, 32).unwrap();
            (picture.data().to_vec(), layers.last().unwrap().texture.id())
        };
        let frames = [at(0), at(100), at(200)];
        assert!(frames[1].0 != frames[2].0, "{css}");
        assert_eq!(at(99).0, frames[0].0, "{css}");
        assert_eq!(at(7 * 300 + 150).0, frames[1].0, "{css}");
        if css.starts_with("background: url") {
            // Each frame is one texture for good.
            assert_eq!(at(9 * 300 + 299).1, frames[2].1);
            assert_eq!(emote.textures_drawn(), 0);
        }
    }
    let emote = filmed(whole, "background: url(film.png)", Duration::ZERO);
    let next = |ms| {
        emote
            .next_change(Duration::from_millis(ms))
            .unwrap()
            .as_millis()
    };
    assert_eq!(
        [next(0), next(100), next(299), next(3001)],
        [100, 200, 300, 3100]
    );
}

#[test]
fn only_an_image_that_shows_wakes_the_emote() {
    // As rain does: still, then animated for as long as its animation runs.
    let css = "background: red; animation: a 450ms 100ms } @keyframes a { 0%, 100% { background-image: url(film.png) }";
    let emote = filmed(include_bytes!("data/apng/whole.png"), css, Duration::ZERO);
    let (mut now, mut wakes) = (Duration::ZERO, vec![0]);
    while let Some(next) = emote.next_change(now) {
        // Clocks go on.
        now = next.max(now + Duration::from_micros(1));
        wakes.push((now.as_nanos() as f64 / 1e6).round() as i64);
    }
    wakes.dedup();
    assert_eq!(wakes, [0, 100, 200, 300, 400, 500, 550]);
}

#[test]
fn what_ends_between_redraws_still_ends() {
    let times = include_bytes!("data/apng/times.png");
    let fade = "background: red; animation: a 1s 1 forwards } @keyframes a { 0% { filter: blur(0px) } 100% { filter: blur(4px) }";
    for css in ["background: url(film.png)", fade] {
        let (mut fine, mut coarse) = (
            filmed(times, css, Duration::ZERO),
            filmed(times, css, Duration::from_millis(170)),
        );
        let mut now = Duration::ZERO;
        let mut shown = at(&mut coarse, 0);
        for _ in 0..2000 {
            let Some(next) = coarse.next_change(now) else {
                break;
            };
            now = next.max(now + Duration::from_millis(1));
            shown = at(&mut coarse, now.as_millis());
        }
        assert_eq!(coarse.next_change(now), None, "{css}");
        let last = at(&mut fine, now.as_millis());
        let draw = |layers: &[Layer]| flatten(layers, 0.0, 0.0, 40, 40).unwrap().data().to_vec();
        assert_eq!(draw(&shown), draw(&last), "{css}");
    }
}

#[test]
fn a_sprite_has_one_texture_a_frame() {
    let mut textures = Textures::new();
    let mut ids = Vec::new();
    for modifiers in ["", "spin", "love"] {
        let mut emote = sprite(
            modifiers,
            Options {
                hover: true,
                ..FOREVER
            },
        );
        for n in 0..200 {
            ids.push(
                emote.layers(
                    Duration::from_millis(n * 7),
                    1.0,
                    &mut textures,
                    &mut NoGlyphs,
                )[0]
                .texture
                .id(),
            );
        }
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 4);
}

#[test]
fn a_layer_holds_only_what_shows_of_the_widest_sheet() {
    let (side, frames) = (64, MAX_IMAGE_SIDE / 64);
    let source = Source {
        name: "a",
        images: vec![(image(side * frames, side), 2.0)],
        sprite: Some(Sprite {
            frame_count: frames,
            duration: Duration::from_secs(10),
            iteration_count: 1,
            end_on_frame: 1,
            loop_forever: true,
            alternate_direction: false,
        }),
    };
    for modifiers in ["", "wide", "love"] {
        let mut emote = Emote::new(
            source.clone(),
            &named(modifiers),
            FOREVER,
            Neighbors::default(),
        )
        .unwrap();
        for ms in [0, 5000, 9999] {
            for layer in at(&mut emote, ms) {
                let texture = &layer.texture;
                assert!(texture.width().max(texture.height()) <= 1024, "{modifiers}");
            }
        }
    }
    assert!(Image::from_rgba(MAX_IMAGE_SIDE + 1, 1, vec![0; 4 * 65537]).is_err());
}

/// How far an emote's first layer is from its box, under its modifiers and its neighbours'.
fn placed(modifiers: &[Arc<Modifier>], before: Beside<'_>, after: Beside<'_>) -> (f32, f32) {
    let source = Source {
        name: "Here",
        images: vec![(image(30, 30), 1.0)],
        sprite: None,
    };
    let neighbors = Neighbors { before, after };
    let mut emote = Emote::new(source, modifiers, FOREVER, neighbors).unwrap();
    let (bounds, picture) = (at(&mut emote, 0)[0].bounds(), emote.layout().picture);
    (bounds.x - picture.x, bounds.y - picture.y)
}

#[test]
fn an_emote_styles_the_one_beside_it() {
    let shove = [modifier(
        "shove",
        ".this + .chat__emote { transform: translate(5px, 0) }
         .this + .chat__emote_container > .chat__emote--Here { transform: translate(6px, 0) }
         .chat__emote:has(+ .this) { transform: translate(0, 7px) }
         .chat__emote:has(+ .this:hover) { transform: translate(0, 8px) }
         .chat__user:has(+ .this) + .this { transform: translate(9px, 9px) }",
        3,
    )];
    let beside = |modifiers, hover| Beside::Emote {
        name: "Shover",
        animated: false,
        modifiers,
        options: Options { hover, ..FOREVER },
    };
    let nothing = Beside::Nothing;
    let still = [modifier("still", "", 1)];
    assert_eq!(placed(&[], nothing, nothing), (0.0, 0.0));
    assert_eq!(placed(&[], beside(&shove, false), nothing), (5.0, 0.0));
    assert_eq!(placed(&still, beside(&shove, false), nothing), (6.0, 0.0));
    assert_eq!(placed(&[], nothing, beside(&shove, false)), (0.0, 7.0));
    assert_eq!(placed(&[], nothing, beside(&shove, true)), (0.0, 8.0));
    assert_eq!(placed(&still, nothing, beside(&shove, false)), (0.0, 0.0));
    let user = Beside::Element(&["chat__user"]);
    assert_eq!(placed(&shove, user, nothing), (9.0, 9.0));
    assert_eq!(placed(&shove, nothing, user), (0.0, 0.0));
    // Beside itself, its sheet counts once.
    assert_eq!(placed(&shove, beside(&shove, false), nothing), (6.0, 0.0));
}

#[test]
fn an_emotes_own_css_goes_around_its_modifiers() {
    let own =
        |id, css| Arc::new(Modifier::for_emote(id, css, &BTreeMap::new(), 0, 1000 + id).unwrap());
    let turn = modifier("turn", ".this { transform: translate(10px, 0) }", 0);
    let grow = own(7, ".this { transform: scale(2); transform-origin: 0 0 }");
    assert_eq!(grow.name(), "css_7");
    for modifiers in [[grow.clone(), turn.clone()], [turn, grow]] {
        let nothing = Beside::Nothing;
        assert_eq!(placed(&modifiers, nothing, nothing), (20.0, 0.0));
    }
}

#[test]
fn a_finished_emote_rests() {
    let end = |emote: &Emote| {
        let mut t = Duration::ZERO;
        for _ in 0..1000 {
            match emote.next_change(t) {
                Some(next) if next > t => t = next,
                Some(_) => t += Duration::from_millis(50),
                None => return Some(t.as_millis()),
            }
        }
        None
    };
    assert_eq!(end(&still("wide", Options::default())), Some(0));
    // Three and a half turns of 420 ms.
    assert_eq!(end(&sprite("", Options::default())), Some(1470));
    assert_eq!(end(&still("spin", Options::default())), Some(2400));
    assert_eq!(
        end(&still(
            "spin",
            Options {
                hover: true,
                ..Options::default()
            }
        )),
        None
    );
    // Resting on the frame the emote names.
    let shot = |mut emote: Emote, t| flatten(&at(&mut emote, t), 0.0, 0.0, 40, 30).unwrap();
    assert_eq!(
        shot(sprite("", Options::default()), 5000).data(),
        shot(sprite("", FOREVER), 110).data()
    );
}

#[test]
fn a_still_emote_shows_and_never_changes() {
    let shot = |emote: &mut Emote, t| flatten(&at(emote, t), 0.0, 0.0, 200, 80).unwrap();
    for name in SHEETS.iter().map(|s| s.name.as_str()).chain([""]) {
        for mut emote in [still(name, STILL), sprite(name, STILL)] {
            assert_eq!(emote.next_change(Duration::ZERO), None, "{name}");
            let first = shot(&mut emote, 0);
            let seen = first.data().as_chunks::<4>().0.iter();
            assert!(seen.filter(|p| p[3] > 0).count() > 100, "{name}");
            assert_eq!(shot(&mut emote, 1234).data(), first.data(), "{name}");
        }
    }
    // As its styles have it, a sprite resting on the frame it names.
    let plain = shot(&mut still("", STILL), 0);
    assert_eq!(shot(&mut still("spin", STILL), 0).data(), plain.data());
    assert_eq!(
        shot(&mut sprite("", STILL), 0).data(),
        shot(&mut sprite("", Options::default()), 5000).data()
    );
}

#[test]
fn an_animated_image_rests_on_its_first_frame() {
    let color = |c: u8| Image::from_rgba(1, 1, vec![c, 0, 0, 255]).unwrap();
    let frame = Duration::from_millis(100);
    let moving = Image::animated(&[(color(200), frame), (color(90), frame)], None).unwrap();
    let source = Source {
        name: "Gif",
        images: vec![(moving, 1.0)],
        sprite: None,
    };
    let mut emote = Emote::new(source, &[], STILL, Neighbors::default()).unwrap();
    assert_eq!(emote.next_change(Duration::ZERO), None);
    let shot = flatten(&at(&mut emote, 150), 0.0, 0.0, 10, 4).unwrap();
    assert!(
        shot.data()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] == 200 || p[3] == 0)
    );
    assert!(shot.data().contains(&200));
}

#[test]
fn emotes_are_bounded() {
    let new = |images, sprite, modifiers: &[Arc<Modifier>]| {
        Emote::new(
            Source {
                name: "a",
                images,
                sprite,
            },
            modifiers,
            Options::default(),
            Neighbors::default(),
        )
        .map(|_| ())
        .unwrap_err()
    };
    assert_eq!(new(vec![], None, &[]), EmoteError::Image);
    assert_eq!(new(vec![(image(1, 1), 0.0)], None, &[]), EmoteError::Image);
    assert_eq!(
        new(vec![(image(1, 1), f32::NAN)], None, &[]),
        EmoteError::Image
    );
    assert_eq!(
        new(vec![(image(600, 1), 1.0)], None, &[]),
        EmoteError::Image
    );
    let none = Some(Sprite {
        frame_count: 0,
        ..SPRITE
    });
    assert_eq!(new(vec![(image(4, 4), 1.0)], none, &[]), EmoteError::Sprite);
    let many = vec![named("wide")[0].clone(); MAX_MODIFIERS + 1];
    assert_eq!(
        new(vec![(image(4, 4), 1.0)], None, &many),
        EmoteError::TooManyModifiers
    );
    let deep = Modifier::parse(ModifierSource {
        name: "deep",
        css: "",
        assets: &BTreeMap::new(),
        priority: 0,
        extra_wraps: u32::MAX,
        order: 0,
    })
    .unwrap();
    assert_eq!(
        new(vec![(image(4, 4), 1.0)], None, &[Arc::new(deep)]),
        EmoteError::TooManyModifiers
    );
}

/// Draws an emote under `css`, if it's accepted.
fn survive(css: &str, ms: i64, scale: f32) {
    let assets: BTreeMap<String, Image> = [
        ("rain.png".to_owned(), image(64, 64)),
        ("a.png".to_owned(), image(3, 9)),
    ]
    .into();
    let source = ModifierSource {
        name: "m",
        css,
        assets: &assets,
        priority: 0,
        extra_wraps: 1,
        order: 0,
    };
    let Ok(modifier) = Modifier::parse(source) else {
        return;
    };
    let modifiers = [
        Arc::new(modifier),
        named("gold")[0].clone(),
        named("love")[0].clone(),
    ];
    for sprite in [None, Some(SPRITE)] {
        let source = Source {
            name: "a",
            images: vec![(image(24, 12), 1.0)],
            sprite,
        };
        let mut emote = Emote::new(source, &modifiers, FOREVER, Neighbors::default()).unwrap();
        let time = Duration::from_millis(ms);
        let layers = emote.layers(
            time,
            scale,
            &mut Textures::new(),
            &mut Squares(image(20, 20)),
        );
        flatten(&layers, 0.0, 0.0, 64, 64).unwrap();
        emote.next_change(time);
    }
}

#[test]
fn a_tile_far_smaller_than_its_offset_is_survived() {
    let assets = [("a.png".to_owned(), image(4, 4))].into();
    for css in [
        ".this { background: url(a.png) -16384px 0 / 0.000001px 5px }",
        ".this { background: url(a.png) 16384px 16384px / 0.000001px 0.000001px }",
    ] {
        let modifier = Modifier::parse(ModifierSource {
            name: "m",
            css,
            assets: &assets,
            priority: 0,
            extra_wraps: 0,
            order: 0,
        })
        .unwrap();
        assert!(modifier.unsupported().is_empty());
        let source = Source {
            name: "A",
            images: vec![(image(32, 32), 1.0)],
            sprite: None,
        };
        let mut emote = Emote::new(
            source,
            &[Arc::new(modifier)],
            Options::default(),
            Neighbors::default(),
        )
        .unwrap();
        at(&mut emote, 0);
    }
}

#[test]
fn the_last_rule_counts() {
    let opacity = |modifiers: &[Arc<Modifier>]| {
        let source = Source {
            name: "a",
            images: vec![(image(24, 24), 1.0)],
            sprite: None,
        };
        let mut emote = Emote::new(source, modifiers, FOREVER, Neighbors::default()).unwrap();
        emote.layers(Duration::ZERO, 1.0, &mut Textures::new(), &mut NoGlyphs)[0].opacity
    };
    let last = ".this .chat__emote { opacity: 0.25 } .this .chat__emote { opacity: 0.5 }";
    assert_eq!(opacity(&[modifier("last", last, 0)]), 0.5);
    let frames = ".this .chat__emote { animation: a 1s infinite }
        @keyframes a { 0%, 100% { opacity: 0.25 } } @keyframes a { 0%, 100% { opacity: 0.5 } }";
    assert_eq!(opacity(&[modifier("frames", frames, 0)]), 0.5);

    // Between modifiers it's the room's order, not the typed one.
    let under = modifier("under", ".this .chat__emote { opacity: 0.25 }", 3);
    let over = modifier("over", ".this .chat__emote { opacity: 0.5 }", 7);
    assert_eq!(opacity(&[under.clone(), over.clone()]), 0.5);
    assert_eq!(opacity(&[over, under]), 0.5);
}

#[test]
fn a_frame_has_a_budget() {
    // Each pseudo-element is a group of its own, magnified to the largest
    // texture and blurred over and over.
    let blurs = "blur(32px) ".repeat(16);
    let css = format!(
        ".this {{ transform: scale(1e9) }} .this::before, .this::after {{ content: ''; position: absolute; left: 0; right: 0;
           top: 0; bottom: 0; background: linear-gradient(red, blue); filter: {blurs} }}",
    );
    let modifiers = [modifier("heavy", &css, 0), named("love")[0].clone()];
    let source = Source {
        name: "a",
        images: vec![(image(24, 24), 1.0)],
        sprite: None,
    };
    let mut emote = Emote::new(source, &modifiers, FOREVER, Neighbors::default()).unwrap();
    at(&mut emote, 0);
    assert_eq!(emote.textures_drawn(), 0);

    // The largest emote an app shows is well within it.
    let source = Source {
        name: "a",
        images: vec![(image(512, 512), 4.0)],
        sprite: None,
    };
    let mut emote = Emote::new(source, &named("gold:wide"), FOREVER, Neighbors::default()).unwrap();
    let layers = emote.layers(Duration::ZERO, 3.0, &mut Textures::new(), &mut NoGlyphs);
    assert_eq!(layers.len(), 1);
}

/// Sheets built from pieces that mean something, in places they may not.
fn sheet() -> impl Strategy<Value = String> {
    let value = prop::sample::select(vec![
        "0",
        "1",
        "-1",
        "initial",
        "unset",
        "space",
        "16384px -16384px 64px 16384px red",
        "1px 1px 1e9px red",
        "0 0 1px -16384px blue",
        "1e9px 50% / 0 100%",
        "inset(100% 1e9px -50% 16384px round 1e9%)",
        "-webkit-radial-gradient(red, blue)",
        "matrix(0, 0, 0, 0, 0, 0)",
        "matrix(1e9, 1e9, -1e9, 1e9, 0, 0) skewX(90deg)",
        "1e9",
        "1e38px",
        "-1e38px",
        "16384px",
        "-3px",
        "50%",
        "-1000%",
        "1e9%",
        "calc(1px / 0)",
        "calc(1e30 * 1e30px)",
        "calc(100% - var(--width))",
        "var(--a)",
        "var(--b, 3px)",
        "max(1px, 2px)",
        "none",
        "auto",
        "inherit",
        "url(a.png)",
        "image-set('a.png' 0x, 'rain.png' 2x)",
        "linear-gradient(1e6deg, red, blue 0%)",
        "radial-gradient(farthest-corner at -100% 50%, red 1px, blue 1px)",
        "scale(0)",
        "scale(1e9)",
        "scale(1e-9)",
        "rotateY(90deg)",
        "rotate(1e6deg)",
        "skew(90deg)",
        "matrix(0,0,0,0,0,0)",
        "matrix(1,2,2,4,1e9,0)",
        "blur(32px)",
        "drop-shadow(9999px 0 32px red)",
        "contrast(0)",
        "brightness(1e4)",
        "polygon(0 0, 0 0, 0 0)",
        "screen",
        "absolute",
        "hidden",
        "isolate",
        "a 1ms infinite",
        "a 0s infinite",
        "a 1s -1e6s 1e9 steps(1e4)",
        "a 1s 0.3 reverse both",
        "a 1e-30ms infinite",
        "0 0 / 0.001px 0.001px",
        "center / cover",
        "'x'",
    ]);
    let property = prop::sample::select(vec![
        "left",
        "top",
        "right",
        "bottom",
        "width",
        "height",
        "min-width",
        "margin",
        "padding",
        "z-index",
        "opacity",
        "background",
        "background-image",
        "background-size",
        "background-position",
        "background-blend-mode",
        "mask-image",
        "mask-size",
        "clip-path",
        "border-radius",
        "box-shadow",
        "background-position-x",
        "background-repeat",
        "-webkit-mask-position-y",
        "mask-repeat",
        "filter",
        "transform",
        "transform-origin",
        "mix-blend-mode",
        "isolation",
        "position",
        "overflow",
        "animation",
        "font-size",
        "line-height",
        "content",
        "--a",
        "--b",
        "--width",
        "--height",
    ]);
    let decls = prop::collection::vec((property, value), 0..8).prop_map(|d| {
        d.iter()
            .map(|(p, v)| format!("{p}: {v};"))
            .collect::<String>()
    });
    let selector = prop::sample::select(vec![
        ".this",
        ".this::before",
        ".this::after",
        ".this .chat__emote",
        ".this .chat__emote::after",
        ".this .chat__emote_container--gold::before",
        "@keyframes a",
    ]);
    prop::collection::vec((selector, decls.clone(), decls), 1..6).prop_map(|rules| {
        let rule = |(selector, a, b): &(&str, String, String)| match selector.starts_with('@') {
            true => format!("{selector} {{ 0% {{ {a} }} 70% {{ {b} }} }}"),
            false => format!("{selector} {{ {a} }}"),
        };
        rules.iter().map(rule).collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 150, ..ProptestConfig::default() })]

    #[test]
    fn any_values_are_survived(css in sheet(), ms in -10_000i64..1_000_000_000, scale in -1.0f32..8.0) {
        survive(&css, ms, scale);
    }

    #[test]
    fn any_text_is_survived(css in "[.@{}():;,'\"a-z0-9%#/* -]{0,80}", ms in 0i64..9999) {
        survive(&css, ms, 1.0);
        survive(&format!(".this {{ {css} }}"), ms, 1.0);
    }

    #[test]
    fn any_selector_is_survived(
        parts in prop::collection::vec(prop::sample::select(vec![
            ".this", ".chat__emote", ".chat__emote_container", "*", ":hover", "::before", " ", ">", "+", "~", ",",
            ":not(", ":has(", ":is(", ":has(+ .this", ")", ")", "#a", "[a]",
        ]), 0..16),
        before in any::<bool>(),
    ) {
        let css = format!("{} {{ opacity: 0.5 }}", parts.concat());
        for css in [css.clone(), format!(".this{css}")] {
            survive(&css, 0, 1.0);
            let Ok(m) = Modifier::parse(ModifierSource {
                name: "m", css: &css, assets: &BTreeMap::new(), priority: 0, extra_wraps: 1, order: 0,
            }) else { continue };
            let m = [Arc::new(m)];
            let beside = Beside::Emote { name: "B", animated: before, modifiers: &m, options: FOREVER };
            placed(&[], beside, beside);
            placed(&m, beside, Beside::Nothing);
        }
    }

    #[test]
    fn a_damaged_sheet_is_survived(n in 0usize..28, from in 0usize..9999, len in 0usize..60, ms in 0i64..9999) {
        let mut css: Vec<char> = SHEETS[n].css.replace("url(\"", "url(\"a.png\") url(\"").chars().collect();
        let from = from % css.len();
        css.drain(from..(from + len).min(css.len()));
        survive(&css.into_iter().collect::<String>(), ms, 1.0);
    }
}
