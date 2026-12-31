// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What holds for every emote, whatever its modifiers say.

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use proptest::prelude::*;
use strims_base::time::Duration;
use strims_emote::{
    Emote, Image, Modifier, ModifierSource, Neighbors, NoGlyphs, Options, Painter, Pictures,
    Source, Spots, Sprite, Textures, flatten,
};

const SIDE: u32 = 24;

/// The storybook's modifiers that hold still, or under the pointer go on forever, with
/// their periods in ms.
const NAMED: [(&str, u64); 8] = [
    ("wide", 1),
    ("smol", 1),
    ("flip", 1),
    ("mirror", 1),
    ("spin", 800),
    ("gold", 5000),
    ("hyper", 200),
    ("pride", 1),
];

fn image(width: u32, height: u32) -> Image {
    let data = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (i % width, i / width);
            [
                (x * 9) as u8,
                (y * 9) as u8,
                ((x / 6 + y / 6) % 2 * 200) as u8,
                255,
            ]
        })
        .collect();
    Image::from_rgba(width, height, data).unwrap()
}

static ASSET: LazyLock<Image> = LazyLock::new(|| image(6, 6));
/// Three frames of 100 ms.
static FILM: LazyLock<Image> =
    LazyLock::new(|| Image::from_png(include_bytes!("data/apng/split.png")).unwrap());

fn modifier(name: &str, css: &str, order: u64) -> Arc<Modifier> {
    let assets = [
        ("a.png".to_owned(), ASSET.clone()),
        ("film.png".to_owned(), FILM.clone()),
    ]
    .into();
    let source = ModifierSource {
        name,
        css,
        assets: &assets,
        priority: 0,
        extra_wraps: 0,
        order,
    };
    let m = Modifier::parse(source).unwrap_or_else(|e| panic!("{e}: {css}"));
    assert_eq!(m.unsupported(), [] as [String; 0], "{css}");
    Arc::new(m)
}

static STOCK: LazyLock<BTreeMap<String, Arc<Modifier>>> = LazyLock::new(|| {
    let all: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("data/modifiers.json")).unwrap();
    let mut out = BTreeMap::new();
    for (m, order) in all.iter().zip(100..) {
        let name = m["name"].as_str().unwrap();
        if !NAMED.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let css: Vec<_> = m["css"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        out.insert(name.to_owned(), modifier(name, &css.join("\n"), order));
    }
    out
});

/// An emote's modifiers in typing order, and a time in which all their
/// animations come round.
#[derive(Clone, Debug)]
struct Stack {
    sheets: Vec<(String, u64)>,
    named: Vec<usize>,
    sprite: bool,
}

impl Stack {
    fn modifiers(&self) -> Vec<Arc<Modifier>> {
        let own = self.sheets.iter().zip(0..);
        own.map(|((css, _), i)| modifier(&format!("own{i}"), css, i))
            .chain(self.named.iter().map(|i| STOCK[NAMED[*i].0].clone()))
            .collect()
    }

    fn period(&self) -> u64 {
        let gcd = |mut a: u64, mut b: u64| {
            while b > 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let named = self.named.iter().map(|i| NAMED[*i].1);
        // Alternating animations and sprites come round in two turns.
        let sprite = if self.sprite { 800 } else { 1 };
        self.sheets
            .iter()
            .map(|(_, ms)| *ms)
            .chain(named)
            .fold(sprite, |a, b| a / gcd(a, b) * b)
    }

    fn emote(&self, more: Option<Arc<Modifier>>) -> Emote {
        let mut modifiers = self.modifiers();
        modifiers.extend(more);
        self.with(&modifiers)
    }

    fn with(&self, modifiers: &[Arc<Modifier>]) -> Emote {
        let sprite = Sprite {
            frame_count: 4,
            duration: Duration::from_millis(400),
            iteration_count: 1,
            end_on_frame: 1,
            loop_forever: true,
            alternate_direction: false,
        };
        let frames = if self.sprite { 4 } else { 1 };
        let source = Source {
            name: "a",
            images: vec![(image(SIDE * frames, SIDE), 1.0)],
            sprite: self.sprite.then_some(sprite),
        };
        let options = Options {
            animate_forever: true,
            hover: true,
            ..Options::default()
        };
        Emote::new(source, modifiers, options, Neighbors::default()).unwrap()
    }
}

/// The emote at `ms`, with as much room around it as it is wide.
fn draw(emote: &mut Emote, ms: u64, scale: u32) -> Vec<u8> {
    let time = Duration::from_millis(ms as i64);
    let layers = emote.layers(time, scale as f32, &mut Textures::new(), &mut NoGlyphs);
    let edge = -((SIDE * scale) as f32);
    let side = SIDE * scale * 3;
    let texture = flatten(&layers, edge, edge, side, side).unwrap();
    texture.data().to_vec()
}

fn mean(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.len() as f64
}

fn most(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// One declaration that shows.
fn decl() -> impl Strategy<Value = String> {
    let color = prop::sample::select(vec!["red", "#48f8", "rgb(10 200 90 / 60%)", "white"]);
    prop_oneof![
        (-40i32..40).prop_map(|v| format!("transform: rotate({}deg)", v * 9)),
        (3i32..20, 3i32..20).prop_map(|(x, y)| format!(
            "transform: scale({}, {})",
            x as f32 / 10.0,
            y as f32 / 10.0
        )),
        (-9i32..9, -50i32..50)
            .prop_map(|(x, y)| format!("transform: translate({x}px, {y}%) rotateY(30deg)")),
        (1u32..10).prop_map(|v| format!("opacity: 0.{v}")),
        (0i32..360).prop_map(|v| format!("filter: hue-rotate({v}deg)")),
        (1u32..4).prop_map(|v| format!("filter: blur({v}px)")),
        (3u32..20).prop_map(|v| format!("filter: brightness({}) contrast(0.8)", v as f32 / 10.0)),
        (-5i32..5, 0u32..3, color.clone())
            .prop_map(|(x, b, c)| format!("filter: drop-shadow({x}px 2px {b}px {c})")),
        (0u32..360)
            .prop_map(|v| format!("mask-image: linear-gradient({v}deg, black 20%, transparent)")),
        (5u32..95).prop_map(|v| format!("clip-path: polygon({v}% 0, 100% 100%, 0 80%)")),
        (0u32..50, 0u32..9)
            .prop_map(|(v, r)| format!("clip-path: inset({r}px {v}% 0 round {v}% {r}px)")),
        (0u32..80).prop_map(|v| format!("border-radius: {v}% 4px")),
        (-5i32..5, 0u32..9, -2i32..4, color.clone())
            .prop_map(|(x, b, s, c)| format!("box-shadow: {x}px 1px {b}px {s}px {c}, 0 0 1px red")),
        (-9i32..30).prop_map(|v| format!("background-position-x: {v}px")),
        (3u32..15).prop_map(|v| format!("background-size: {v}px; background-repeat: space")),
        prop::sample::select(vec!["transform", "background", "animation", "clip-path"])
            .prop_map(|p| format!("{p}: initial")),
        (color, 0u32..20)
            .prop_map(|(c, p)| format!("background: linear-gradient({c}, blue {p}px)")),
        Just("overflow: hidden".to_owned()),
        Just("padding: 3px 5px".to_owned()),
    ]
}

/// A style sheet this crate reads whole, with its animations' common period.
fn sheet() -> impl Strategy<Value = (String, u64)> {
    let place = prop::sample::select(vec![
        ".this",
        ".this .chat__emote",
        ".this::before",
        ".this::after",
    ]);
    let rule = (place, prop::collection::vec(decl(), 1..4));
    let blend = prop::sample::select(vec!["normal", "multiply", "screen", "color-dodge"]);
    let picture = prop::sample::select(vec![("a.png", 1), ("film.png", 300)]);
    let frames = (decl(), decl(), 1u64..5, any::<bool>(), 0i32..900);
    (
        prop::collection::vec(rule, 1..4),
        blend,
        picture,
        prop::option::of(frames),
    )
        .prop_map(|(rules, blend, (picture, mut period), frames)| {
            let mut css = format!(
                ".this::before, .this::after {{ content: ''; position: absolute; left: 20%; top: 10%;
                   width: 60%; height: 70%; background: url({picture}); mix-blend-mode: {blend} }}\n"
            );
            for (place, decls) in rules {
                css += &format!("{place} {{ {} }}\n", decls.join("; "));
            }
            if let Some((from, to, turns, alternate, delay)) = frames {
                let ms = turns * 200;
                let direction = if alternate { "alternate" } else { "normal" };
                css += &format!(
                    ".this {{ animation: k {ms}ms ease-in-out -{delay}ms infinite {direction} }}
                     @keyframes k {{ 0%, 90% {{ {from} }} 60% {{ {to} }} }}\n"
                );
                period = if period == 1 { ms * 2 } else { ms * 6 };
            }
            (css, period)
        })
}

fn stack() -> impl Strategy<Value = Stack> {
    let named = prop::sample::subsequence((0..NAMED.len()).collect::<Vec<_>>(), 0..3);
    (
        prop::collection::vec(sheet(), 0..3),
        named.prop_shuffle(),
        any::<bool>(),
    )
        .prop_map(|(sheets, named, sprite)| Stack {
            sheets,
            named,
            sprite,
        })
}

/// Sheets that say what already is.
const IDLE: [&str; 5] = [
    "",
    ".this { opacity: 1; transform: none; filter: none; padding: 0 }",
    ".this { transform: rotate(0deg) scale(1) translate(0, 0) skewX(0deg) }",
    ".this { animation: i 700ms infinite } @keyframes i { 0%, 100% { opacity: 1; transform: rotate(360deg) } }",
    ".this::before { opacity: 0.5; background: red } .this { mix-blend-mode: normal; clip-path: none; mask-image: none }",
];

const TURNING: &str =
    ".this { animation: t 1s infinite } @keyframes t { 0%, 100% { transform: none } }";

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn an_idle_modifier_changes_nothing(stack in stack(), idle in 0..IDLE.len(), ms in 0u64..4000) {
        // What may move isn't lined up with the output's pixels, so one that
        // turns is compared with another that does.
        let turning = IDLE[idle].contains("animation").then(|| modifier("turning", TURNING, 49));
        let plain = draw(&mut stack.emote(turning), ms, 1);
        let with = draw(&mut stack.emote(Some(modifier("idle", IDLE[idle], 50))), ms, 1);
        // A hard edge may round the other way.
        prop_assert!(mean(&plain, &with) < 0.1, "{}", mean(&plain, &with));
    }

    #[test]
    fn a_loop_comes_round(stack in stack(), ms in 1000u64..4000, turns in 1u64..2000) {
        // Past every delay.
        let mut emote = stack.emote(None);
        let (now, later) = (draw(&mut emote, ms, 1), draw(&mut emote, ms + turns * stack.period(), 1));
        prop_assert!(mean(&now, &later) < 0.1, "{}", mean(&now, &later));
    }

    #[test]
    fn what_is_kept_is_what_would_be_drawn(stack in stack(), times in prop::collection::vec(0u64..6000, 2..6)) {
        let mut kept = stack.emote(None);
        for ms in times {
            let fresh = draw(&mut stack.emote(None), ms, 1);
            prop_assert_eq!(most(&draw(&mut kept, ms, 1), &fresh), 0, "at {}", ms);
        }
    }

    #[test]
    fn late_and_lost_drawings_end_up_the_same(
        stack in stack(),
        times in prop::collection::vec((0u64..6000, any::<u32>()), 1..6),
        last in 0u64..6000,
    ) {
        let emote = stack.emote(None);
        let (mut pictures, mut spots) = (Pictures::new(8 << 20), Spots::default());
        let mut painter = Painter::default();
        let mut place = |ms: u64, pictures: &mut Pictures| {
            let time = Duration::from_millis(ms as i64);
            emote.place(time, 1.0, pictures, &mut spots, &mut NoGlyphs)
        };
        let mut late = Vec::new();
        for (ms, luck) in times {
            let (_, jobs) = place(ms, &mut pictures);
            for (i, job) in jobs.into_iter().enumerate() {
                match luck >> (2 * (i % 16)) & 3 {
                    0 => {}
                    1 => late.push(painter.draw(job)),
                    _ => pictures.keep(&painter.draw(job)),
                }
            }
        }
        late.iter().rev().for_each(|drawn| pictures.keep(drawn));
        for job in place(last, &mut pictures).1 {
            pictures.keep(&painter.draw(job));
        }
        let (layers, jobs) = place(last, &mut pictures);
        prop_assert_eq!(jobs.len(), 0);
        let side = SIDE * 3;
        let edge = -(SIDE as f32);
        let ours = flatten(&layers, edge, edge, side, side).unwrap();
        prop_assert_eq!(most(ours.data(), &draw(&mut stack.emote(None), last, 1)), 0);
    }

    #[test]
    fn nothing_changes_unannounced(stack in stack(), ms in 0u64..4000, part in 0.0f64..1.0) {
        let mut emote = stack.emote(None);
        let next = emote.next_change(Duration::from_millis(ms as i64));
        let until = next.map_or(ms + 5000, |n| n.as_millis() as u64);
        if until > ms + 1 {
            let between = ms + ((until - ms - 1) as f64 * part) as u64;
            let (now, then) = (draw(&mut emote, ms, 1), draw(&mut emote, between, 1));
            prop_assert_eq!(most(&now, &then), 0, "{} to {}", ms, between);
        }
    }

    #[test]
    fn size_changes_detail_only(stack in stack(), ms in 0u64..4000) {
        let small = draw(&mut stack.emote(None), ms, 1);
        let large = draw(&mut stack.emote(None), ms, 2);
        let side = (SIDE * 3) as usize;
        let halved: Vec<u8> = (0..side * side * 4)
            .map(|i| {
                let (x, y, c) = (i / 4 % side, i / 4 / side, i % 4);
                let at = |dx: usize, dy: usize| u32::from(large[((2 * y + dy) * 2 * side + 2 * x + dx) * 4 + c]);
                ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8
            })
            .collect();
        prop_assert!(mean(&small, &halved) < 4.0, "{}", mean(&small, &halved));
    }

    #[test]
    fn typing_order_only_nests(stack in stack(), ms in 0u64..4000) {
        // Both set one property of the emote itself, where nesting has no say.
        let a = modifier("a", ".this .chat__emote { opacity: 0.2 }", 60);
        let b = modifier("b", ".this .chat__emote { opacity: 0.9 }", 61);
        let both = |first: &Arc<Modifier>, second: &Arc<Modifier>| {
            let mut all = vec![first.clone(), second.clone()];
            all.extend(stack.modifiers());
            draw(&mut stack.with(&all), ms, 1)
        };
        prop_assert!(most(&both(&a, &b), &both(&b, &a)) <= 1);
    }
}
