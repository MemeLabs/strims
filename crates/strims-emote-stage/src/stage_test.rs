// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use proptest::prelude::*;
use strims_emote::{NoGlyphs, Painter, flatten};
use strims_proto::chat::v1::{Emote as Told, Modifier as Rules};

use super::*;
use crate::testing::{bundle, defaults, delta, emote, modifier, own, sprite};

const HUE: &str = ".this { animation: h 1s linear infinite }
    @keyframes h { 0% { filter: hue-rotate(0deg) } 100% { filter: hue-rotate(360deg) } }";
const GO: &str = ".this { animation: g 1s linear infinite; filter: grayscale(1) }
    @keyframes g { 0% { transform: translate(0, 0) } 100% { transform: translate(90px, 0) } }";

fn ms(ms: i64) -> Duration {
    Duration::from_millis(ms)
}

/// A large picture blurred over and over, which is never twice the same.
fn heavy() -> String {
    ".this::before { content: ''; position: absolute; left: 0; top: 0; width: 110px; height: 110px;
        background: linear-gradient(red, blue); animation: h 10s linear infinite }
     @keyframes h { 0% { filter: hue-rotate(0deg) BLURS } 100% { filter: hue-rotate(360deg) BLURS } }"
        .replace("BLURS", &"blur(2px) ".repeat(5))
}

struct Theater {
    stage: Stage,
    painter: Painter,
    room: RoomId,
}

impl Theater {
    fn new(emotes: Vec<Told>, modifiers: Vec<Rules>) -> Theater {
        Theater::with(Limits::default(), emotes, modifiers)
    }

    fn with(limits: Limits, emotes: Vec<Told>, modifiers: Vec<Rules>) -> Theater {
        let mut stage = Stage::new(limits);
        let room = stage.open_room();
        stage.apply(room, bundle(emotes, modifiers));
        Theater {
            stage,
            painter: Painter::default(),
            room,
        }
    }

    fn show(&mut self, now: i64, pieces: &[Piece]) -> (LineId, Vec<ViewId>) {
        let line = self.stage.show(ms(now), self.room, pieces, Show::default());
        (line.id, line.views.into_iter().flatten().collect())
    }

    fn frame(&mut self, now: i64, views: &[ViewId]) -> Vec<Frame> {
        self.stage.frame(ms(now), 1.0, views, &mut NoGlyphs)
    }

    /// Draws all there is to.
    fn draw(&mut self) -> usize {
        let mut count = 0;
        while let Some(job) = self.stage.next_job() {
            self.stage.done(&self.painter.draw(job));
            count += 1;
        }
        count
    }

    fn settled(&mut self, now: i64, views: &[ViewId]) -> Vec<Frame> {
        self.frame(now, views);
        self.draw();
        let frames = self.frame(now, views);
        assert!(frames.iter().all(|f| !f.is_late));
        frames
    }
}

fn pixels(frame: &Frame) -> Vec<u8> {
    flatten(&frame.layers, -20.0, -20.0, 160, 80)
        .unwrap()
        .data()
        .to_vec()
}

#[test]
fn a_size_is_known_before_anything_is_drawn() {
    let wide = modifier(1, "wide", ".this { padding: 0 10px }");
    let mut t = Theater::new(vec![emote(2, "a", vec![sprite(4, 400)])], vec![wide]);
    let line = [
        Piece::emote("a", &["wide"]),
        Piece::Element { classes: vec![] },
        Piece::emote("none", &[]),
    ];
    let line = t.stage.show(ms(0), t.room, &line, Show::default());
    let size = |view: Option<ViewId>| t.stage.layout(view?).map(|l| (l.width, l.height));
    let sizes: Vec<_> = line.views.iter().map(|v| size(*v)).collect();
    assert_eq!(sizes, [Some((46.0, 20.0)), None, None]);
    assert_eq!(line.views.iter().flatten().count(), 2);
    let mut alone = |name| t.stage.measure(t.room, name).map(|l| (l.width, l.height));
    assert_eq!([alone("a"), alone("none")], [Some((26.0, 20.0)), None]);

    let views: Vec<ViewId> = line.views.into_iter().flatten().collect();
    let frames = t.frame(0, &views);
    assert_eq!((frames.len(), frames[0].layers.len()), (1, 0));
    assert!(frames[0].is_late);
    assert_eq!(t.settled(0, &views)[0].layers.len(), 1);
}

#[test]
fn alike_views_share_their_pictures() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![modifier(2, "hue", HUE)]);
    let hue = Piece::emote("a", &["hue"]);
    let (_, views) = t.show(0, &[hue.clone(), hue.clone(), Piece::emote("a", &[])]);
    let frames = t.settled(0, &views);
    let id = |i: usize| frames[i].layers[0].texture.id();
    assert_eq!(id(0), id(1));
    assert_ne!(id(0), id(2));
    // Another line's, at the same time of its own.
    let (_, later) = t.show(500, &[hue]);
    let frame = t.frame(500, &later);
    assert_eq!(frame[0].layers[0].texture.id(), id(0));
    assert_eq!(t.stage.emotes.len(), 2);
}

#[test]
fn an_emote_beside_one_that_minds_is_its_own() {
    let next = modifier(
        2,
        "next",
        ".this + .chat__emote { opacity: 0.5 } .this { opacity: 1 }",
    );
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![next]);
    let (plain, minded) = (Piece::emote("a", &[]), Piece::emote("a", &["next"]));
    let (_, views) = t.show(0, &[plain.clone(), minded, plain]);
    let frames = t.settled(0, &views);
    let opacity: Vec<f32> = frames.iter().map(|f| f.layers[0].opacity).collect();
    assert_eq!(opacity, [1.0, 1.0, 0.5]);
}

#[test]
fn views_not_named_cost_nothing() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![modifier(2, "hue", HUE)]);
    let (_, views) = t.show(0, &[Piece::emote("a", &["hue"]), Piece::emote("a", &[])]);
    assert_eq!(t.frame(0, &views[1..]).len(), 1);
    assert_eq!(t.draw(), 1);
    t.frame(10, &views[1..]);
    assert_eq!((t.draw(), t.stage.next_change(ms(10))), (0, None));
    t.frame(20, &[]);
    assert_eq!((t.draw(), t.stage.next_change(ms(20))), (0, None));
}

#[test]
fn what_moves_goes_on_while_nothing_is_drawn() {
    let go = modifier(2, "go", GO);
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![go]);
    let (_, views) = t.show(0, &[Piece::emote("a", &["go"])]);
    let start = t.settled(0, &views)[0].layers[0].bounds().x;
    for at in [100, 500, 900] {
        let frame = t.frame(at, &views).remove(0);
        let moved = frame.layers[0].bounds().x - start;
        assert!((moved - at as f32 * 0.09).abs() < 1.0, "{moved} at {at}");
    }
}

#[test]
fn hovering_keeps_the_time() {
    let css = format!("{GO} .this:hover {{ opacity: 0.5 }}");
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![modifier(2, "go", &css)]);
    let (_, views) = t.show(0, &[Piece::emote("a", &["go"]), Piece::emote("a", &["go"])]);
    let place = |f: &Frame| (f.layers[0].bounds().x, f.layers[0].opacity);
    let before = place(&t.settled(500, &views)[0]);
    t.stage.set_hover(views[0], true);
    let over = t.settled(500, &views);
    assert_eq!(place(&over[0]), (before.0, 0.5));
    assert_eq!(place(&over[1]), before);
    t.stage.set_hover(views[1], false);
    assert_eq!(place(&t.settled(500, &views)[0]).1, 0.5);
    t.stage.set_hover(views[0], false);
    assert_eq!(place(&t.settled(500, &views)[0]), before);
}

#[test]
fn a_picture_that_comes_late_shows() {
    let sprite = emote(3, "s", vec![sprite(50, 1000)]);
    let mut t = Theater::new(
        vec![emote(1, "a", vec![]), sprite],
        vec![modifier(2, "hue", HUE)],
    );
    // Two alike, whose pictures are drawn once for both.
    let line = ["a", "a", "s"].map(|name| Piece::emote(name, &["hue"]));
    let (_, views) = t.show(0, &[line.as_slice(), &[Piece::emote("s", &[])]].concat());
    let mut late = Vec::new();
    for n in 0..20 {
        let frames = t.frame(n * 20, &views);
        if n > 2 {
            assert!(frames.iter().all(|f| f.layers.len() == 1), "{n}");
            assert!(frames.iter().all(|f| f.is_late), "{n}");
        }
        std::mem::take(&mut late)
            .iter()
            .for_each(|drawn| t.stage.done(drawn));
        while let Some(job) = t.stage.next_job() {
            late.push(t.painter.draw(job));
        }
    }
}

#[test]
fn without_motion_nothing_changes() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![modifier(2, "hue", HUE)]);
    let show = Show {
        motion: false,
        ..Show::default()
    };
    let line = t
        .stage
        .show(ms(0), t.room, &[Piece::emote("a", &["hue"])], show);
    let views: Vec<ViewId> = line.views.into_iter().flatten().collect();
    let first = pixels(&t.settled(0, &views)[0]);
    assert_eq!(pixels(&t.frame(400, &views)[0]), first);
    assert_eq!((t.draw(), t.stage.next_change(ms(400))), (0, None));
}

#[test]
fn a_change_to_a_room_redraws_only_what_it_changes() {
    let mut t = Theater::new(
        vec![emote(1, "a", vec![]), emote(2, "b", vec![])],
        vec![modifier(3, "m", "")],
    );
    let (_, views) = t.show(0, &[Piece::emote("a", &[]), Piece::emote("b", &["m"])]);
    let kept = t.settled(0, &views)[0].layers[0].texture.id();
    let wide = modifier(3, "m", ".this { padding-left: 5px }");
    let changed = t.stage.apply(t.room, delta(bundle(vec![], vec![wide])));
    assert_eq!(changed, [views[1]]);
    let frames = t.frame(0, &views);
    assert_eq!(frames[0].layers[0].texture.id(), kept);

    let mut gone = delta(bundle(vec![], vec![]));
    gone.removed_ids = vec![1];
    assert_eq!(t.stage.apply(t.room, gone), [views[0]]);
    assert_eq!(t.stage.layout(views[0]), None);
    assert_eq!(t.frame(0, &views).len(), 1);
    // It shows again once it's back.
    let back = delta(bundle(vec![emote(1, "a", vec![])], vec![]));
    assert_eq!(t.stage.apply(t.room, back), [views[0]]);
    assert_eq!(t.settled(0, &views).len(), 2);
}

#[test]
fn freed_textures_are_told_of_once() {
    let limits = Limits {
        picture_bytes: 40 * 20 * 20 * 4,
        ..Limits::default()
    };
    let hue = vec![modifier(2, "hue", HUE)];
    let mut t = Theater::with(limits, vec![emote(1, "a", vec![])], hue);
    let (line, views) = t.show(0, &[Piece::emote("a", &["hue"])]);
    let mut given = std::collections::BTreeSet::new();
    let mut freed = Vec::new();
    for at in 0..100 {
        let frames = t.settled(at * 7, &views);
        given.extend(frames[0].layers.iter().map(|l| l.texture.id()));
        freed.extend(t.stage.take_freed());
    }
    assert!(freed.len() > 50);
    t.stage.hide(line);
    t.stage.close_room(t.room);
    freed.extend(t.stage.take_freed());
    assert_eq!(t.stage.picture_bytes(), 0);
    freed.sort_unstable();
    assert_eq!(freed, given.into_iter().collect::<Vec<_>>());
    assert_eq!(t.stage.take_freed(), [0; 0]);
}

/// Draws as much as the stage lets a worker, for some seconds at 60 Hz.
fn run(
    t: &mut Theater,
    views: &[ViewId],
    seconds: std::ops::Range<i64>,
) -> (u64, BTreeMap<ViewId, usize>) {
    let (mut cost, mut drawn) = (0, BTreeMap::new());
    for n in seconds.start * 60..seconds.end * 60 {
        t.frame(n * 1000 / 60, views);
        while let Some(job) = t.stage.next_job() {
            let view = t.stage.sent.last().unwrap().view;
            let done = t.painter.draw(job);
            cost += done.cost();
            *drawn.entry(view).or_default() += 1;
            t.stage.done(&done);
        }
    }
    (cost, drawn)
}

/// Some emotes that are heavy to draw, and after them one that isn't, whose
/// pictures don't come round for 10 s.
fn hostile(rate: u64, count: usize) -> (Theater, Vec<ViewId>) {
    let hue = HUE.replace("1s", "10s");
    let modifiers = vec![modifier(998, "hue", &hue), modifier(999, "heavy", &heavy())];
    let emotes = (0..=count).map(|id| emote(id as u64, &format!("e{id}"), vec![]));
    let limits = Limits {
        draw_rate: rate,
        ..Limits::default()
    };
    let mut t = Theater::with(limits, emotes.collect(), modifiers);
    let modified = |id| if id < count { "heavy" } else { "hue" };
    let line = (0..=count).map(|id| Piece::emote(&format!("e{id}"), &[modified(id)]));
    let (_, views) = t.show(0, &line.collect::<Vec<_>>());
    (t, views)
}

#[test]
fn hostile_emotes_neither_use_up_nor_starve() {
    let (rate, seconds) = (4 << 20, 3);
    let (mut t, views) = hostile(rate, 4);
    let (cost, drawn) = run(&mut t, &views, 0..seconds);
    let most = rate * (seconds as u64 + 2);
    assert!(cost < most, "{cost} of {most}");
    assert!(cost > most / 4, "{cost} of {most}");
    // Nearly every frame.
    let light = drawn[&views[4]];
    assert!(light > 150, "{light}");
    let heavy: Vec<usize> = views[..4].iter().map(|v| drawn[v]).collect();
    let (least, most) = (heavy.iter().min().unwrap(), heavy.iter().max().unwrap());
    assert!(*least > 2 && most - least < 3, "{heavy:?}");
    // What waits for the budget asks to be shown again when it's there.
    assert!(t.stage.next_change(ms(3000)).is_some());
}

#[test]
fn a_view_that_was_away_takes_turns() {
    let (mut t, views) = hostile(2 << 20, 2);
    run(&mut t, &views[..2], 0..1);
    run(&mut t, &views[..1], 1..4);
    let (_, drawn) = run(&mut t, &views[..2], 4..6);
    let (stayed, back) = (drawn[&views[0]], drawn[&views[1]]);
    assert!(stayed > 2 && back.abs_diff(stayed) < 3, "{stayed} {back}");
}

#[test]
fn the_budget_has_a_top_and_a_floor() {
    let (mut t, _) = hostile(1 << 20, 1);
    let still = Show {
        motion: false,
        ..Show::default()
    };
    let line = t
        .stage
        .show(ms(0), t.room, &[Piece::emote("e0", &["heavy"])], still);
    let views: Vec<ViewId> = line.views.into_iter().flatten().collect();
    t.frame(0, &[]);
    t.frame(3_600_000, &[]);
    assert_eq!(t.stage.budget.left, t.stage.budget.full());
    // Even for what shows nothing yet.
    t.stage.budget.left = -(3 << 19);
    assert!(t.frame(3_600_000, &views)[0].is_late);
    assert_eq!(t.draw(), 0);
    let next = t.stage.next_change(ms(3_600_000)).unwrap();
    t.frame(next.as_millis() + 1, &views);
    assert!(next > ms(3_600_400) && t.stage.next_job().is_some());
}

#[test]
fn a_job_awaited_for_long_is_for_each_spot_once() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![]);
    let (_, views) = t.show(0, &[Piece::emote("a", &[]), Piece::emote("a", &[])]);
    t.frame(0, &views);
    let job = t.stage.next_job().unwrap();
    for at in 0..50 {
        assert!(t.stage.next_job().is_none());
        t.frame(at, &views);
    }
    assert_eq!(t.stage.sent[0].spots.len(), 2);
    t.stage.done(&t.painter.draw(job));
    assert!(t.frame(50, &views).iter().all(|f| !f.is_late));
}

#[test]
fn only_so_many_modifiers_count() {
    let pad = |id: u64| modifier(id, &format!("m{id}"), ".this { padding-left: 1px }");
    let mut t = Theater::new(vec![emote(99, "a", vec![])], (0..40).map(pad).collect());
    let named = |range: std::ops::Range<usize>| Piece::Emote {
        name: "a".to_owned(),
        modifiers: range.map(|id| format!("m{id}")).collect(),
    };
    let mut unknown = named(100..100 + MAX_TYPED);
    let Piece::Emote { modifiers, .. } = &mut unknown else {
        panic!()
    };
    modifiers.push("m0".to_owned());
    let (_, views) = t.show(0, &[named(0..40), unknown]);
    let widths = [0, 1].map(|i| t.stage.layout(views[i]).unwrap().width);
    let one = {
        let (_, views) = t.show(0, &[named(0..0)]);
        t.stage.layout(views[0]).unwrap().width
    };
    assert!(widths[0] > one);
    assert_eq!(widths[1], one);
}

#[test]
fn a_waiting_picture_is_announced() {
    let limits = Limits {
        draw_rate: 100_000,
        ..Limits::default()
    };
    let css = ".this { filter: blur(3px) } .this:hover { filter: blur(4px) }";
    let mut t = Theater::with(
        limits,
        vec![emote(1, "a", vec![])],
        vec![modifier(2, "m", css)],
    );
    let (_, views) = t.show(0, &[Piece::emote("a", &["m"])]);
    t.settled(0, &views);
    t.stage.budget.left = -50_000;
    t.stage.set_hover(views[0], true);
    assert!(t.frame(0, &views)[0].is_late);
    assert_eq!(t.draw(), 0);
    let next = t.stage.next_change(ms(0)).unwrap();
    assert!((ms(500)..ms(750)).contains(&next), "{next:?}");
    t.frame(next.as_millis() - 2, &views);
    assert_eq!(t.draw(), 0);
    let next = next.as_millis() + 1;
    t.frame(next, &views);
    assert_eq!(t.draw(), 1);
    assert!(!t.frame(next, &views)[0].is_late);
}

#[test]
fn few_jobs_go_out_at_a_time() {
    let plain = (0..MAX_SENT as u64 + 9).map(|id| emote(id, &format!("e{id}"), vec![]));
    let mut t = Theater::new(plain.collect(), vec![modifier(999, "heavy", &heavy())]);
    let go_out = |t: &mut Theater, line: Vec<Piece>| {
        let (line, views) = t.show(0, &line);
        t.frame(0, &views);
        let jobs: Vec<Job> = std::iter::from_fn(|| t.stage.next_job()).collect();
        for job in &jobs {
            t.stage.done(&t.painter.draw(job.clone()));
        }
        t.stage.hide(line);
        jobs
    };
    let names = (0..MAX_SENT + 9).map(|id| format!("e{id}"));
    let line: Vec<Piece> = names.map(|name| Piece::emote(&name, &[])).collect();
    assert_eq!(go_out(&mut t, line).len(), MAX_SENT);

    let names = (0..20).map(|id| format!("e{id}"));
    let line: Vec<Piece> = names.map(|name| Piece::emote(&name, &["heavy"])).collect();
    t.stage.budget.left = i64::MAX;
    let jobs = go_out(&mut t, line);
    let largest = jobs.iter().map(Job::cost).max().unwrap();
    let cost: u64 = jobs.iter().map(Job::cost).sum();
    assert!(
        (MAX_SENT_COST..MAX_SENT_COST + largest).contains(&cost),
        "{cost}"
    );
}

#[test]
fn closing_a_room_ends_its_lines() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![]);
    let (_, views) = t.show(0, &[Piece::emote("a", &[])]);
    t.frame(0, &views);
    let job = t.stage.next_job().unwrap();
    t.stage.close_room(t.room);
    t.stage.done(&t.painter.draw(job));
    assert_eq!(t.frame(0, &views).len(), 0);
    assert_eq!((t.stage.views.len(), t.stage.emotes.len()), (0, 0));
    assert_eq!(t.stage.picture_bytes(), 0);
    let line = t
        .stage
        .show(ms(0), t.room, &[Piece::emote("a", &[])], Show::default());
    assert_eq!(line.views, [None]);
}

#[test]
fn a_stage_is_bounded() {
    let mut t = Theater::new(vec![emote(1, "a", vec![])], vec![]);
    let long = vec![Piece::emote("a", &[]); MAX_PIECES + 5];
    let line = t.stage.show(ms(0), t.room, &long, Show::default());
    assert_eq!(line.views.len(), long.len());
    assert_eq!(line.views.iter().flatten().count(), MAX_PIECES);
    for _ in 0..MAX_LINES + 5 {
        t.stage.show(ms(0), t.room, &[], Show::default());
    }
    assert_eq!(t.stage.lines.len(), MAX_LINES);
    for _ in 0..MAX_ROOMS + 5 {
        t.stage.open_room();
    }
    assert_eq!(t.stage.rooms.len(), MAX_ROOMS);
    // Emotes no longer shown don't pile up either.
    let mut t = Theater::new(vec![], vec![]);
    for id in 0..200 {
        let name = format!("e{id}");
        let next = delta(bundle(vec![emote(id, &name, vec![])], vec![]));
        t.stage.apply(t.room, next);
        let (line, _) = t.show(0, &[Piece::emote(&name, &[])]);
        t.stage.hide(line);
    }
    assert_eq!(t.stage.emotes.len(), MAX_IDLE);
}

fn css() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(HUE.to_owned()),
        Just(GO.to_owned()),
        Just(".this { mask-image: url(a.svg); filter: blur(2px) }".to_owned()),
        Just(".this + .this { opacity: 0.4 } .this:has(+ .this) { padding: 4px }".to_owned()),
        Just(".this:hover { transform: rotate(9deg) }".to_owned()),
        "[.{}:a-z +()0-9;]{0,40}",
    ]
}

/// A room of three emotes and four modifiers, by ids that may be the same.
fn assets() -> impl Strategy<Value = AssetBundle> {
    let effects = (css(), 0u32..6, any::<bool>(), any::<bool>());
    (
        prop::collection::vec((0u64..5, "[a-c]", effects), 0..4),
        prop::collection::vec((0u64..5, "[m-p]", css()), 0..5),
        prop::collection::vec(0u64..5, 0..2),
        any::<bool>(),
        any::<u8>(),
    )
        .prop_map(|(emotes, modifiers, removed_ids, is_delta, damage)| {
            let emotes = emotes
                .into_iter()
                .map(|(id, name, (css, frames, styled, plain))| {
                    let mut effects = Vec::new();
                    if styled {
                        effects.extend([own(&css), defaults(&["m", "o"])]);
                    }
                    if !plain {
                        effects.push(sprite(frames.max(1), frames * 100));
                    }
                    let mut emote = emote(id, &name, effects);
                    let data = &mut emote.images[0].data;
                    let at = usize::from(damage) % data.len();
                    // One in a few is damaged.
                    if damage % 4 == 0 {
                        data[at] ^= damage | 1;
                    }
                    if frames == 5 {
                        emote.effects.push(strims_proto::chat::v1::EmoteEffect {
                            effect: Some(sprite(0, 0)),
                        });
                    }
                    emote
                });
            let modifiers = modifiers
                .into_iter()
                .map(|(id, name, css)| modifier(id, &name, &css));
            AssetBundle {
                is_delta,
                removed_ids,
                ..bundle(emotes.collect(), modifiers.collect())
            }
        })
}

#[derive(Clone, Debug)]
enum Act {
    Apply(AssetBundle),
    Show(Vec<Piece>, bool),
    Hide(usize),
    Hover(usize, bool),
    Frame(i64, u32),
}

fn act() -> impl Strategy<Value = Act> {
    let piece = prop_oneof![
        4 => ("[a-d]", prop::collection::vec("[m-p]".prop_map(String::from), 0..3))
            .prop_map(|(name, modifiers)| Piece::Emote { name, modifiers }),
        1 => Just(Piece::Element { classes: vec!["chat__message__author".to_owned()] }),
    ];
    prop_oneof![
        1 => assets().prop_map(Act::Apply),
        2 => (prop::collection::vec(piece, 0..4), any::<bool>()).prop_map(|(p, f)| Act::Show(p, f)),
        1 => (0usize..8).prop_map(Act::Hide),
        1 => (0usize..8, any::<bool>()).prop_map(|(v, on)| Act::Hover(v, on)),
        6 => (0i64..300, any::<u32>()).prop_map(|(dt, luck)| Act::Frame(dt, luck)),
    ]
}

/// What's shown over `acts`, doing jobs late and in another order as each
/// frame's luck has it, and then what it ends up as.
fn play(first: &AssetBundle, acts: &[Act], lucky: bool) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut t = Theater::new(first.emotes.clone(), first.modifiers.clone());
    let (mut now, mut lines, mut views) = (0, Vec::new(), Vec::new());
    let mut late = Vec::new();
    let mut seen = Vec::new();
    for act in acts {
        match act {
            Act::Apply(bundle) => {
                t.stage.apply(t.room, bundle.clone());
            }
            Act::Show(pieces, animate_forever) => {
                let show = Show {
                    animate_forever: *animate_forever,
                    ..Show::default()
                };
                let line = t.stage.show(ms(now), t.room, pieces, show);
                lines.push(line.id);
                views.extend(line.views.into_iter().flatten());
            }
            Act::Hide(i) => lines.get(*i).into_iter().for_each(|l| t.stage.hide(*l)),
            Act::Hover(i, on) => views
                .get(*i)
                .into_iter()
                .for_each(|v| t.stage.set_hover(*v, *on)),
            Act::Frame(dt, luck) => {
                now += dt;
                seen.extend(t.frame(now, &views).iter().map(pixels));
                while let Some(job) = t.stage.next_job() {
                    late.push(t.painter.draw(job));
                }
                let keep = if lucky { 0 } else { *luck as usize % 4 };
                while late.len() > keep {
                    let at = *luck as usize % late.len();
                    let drawn = late.swap_remove(at);
                    t.stage.done(&drawn);
                }
            }
        }
    }
    late.iter().for_each(|drawn| t.stage.done(drawn));
    // Whatever has been spent.
    now += 10_000;
    let end = t.settled(now, &views).iter().map(pixels).collect();
    (seen, end)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 150, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn late_drawings_end_up_the_same(first in assets(), acts in prop::collection::vec(act(), 1..25)) {
        let (seen, end) = play(&first, &acts, false);
        prop_assert_eq!(&play(&first, &acts, true).1, &end);
        // And the same again.
        prop_assert_eq!(play(&first, &acts, false), (seen, end));
    }

    #[test]
    fn no_change_is_missed(first in assets(), pieces in prop::collection::vec("[a-c]:[m-p]", 1..3), start in 0i64..900) {
        let line: Vec<Piece> = pieces.iter().map(|p| Piece::emote(&p[..1], &[&p[2..]])).collect();
        let mut t = Theater::new(first.emotes, first.modifiers);
        let (_, views) = t.show(0, &line);
        let mut last: Vec<_> = t.settled(start, &views).iter().map(pixels).collect();
        let mut next = t.stage.next_change(ms(start));
        for at in (start..start + 400).step_by(9) {
            let now: Vec<_> = t.settled(at, &views).iter().map(pixels).collect();
            if next.is_none_or(|next| next > ms(at) + Duration::MICROSECOND) {
                prop_assert!(now == last, "at {}, told {:?}", at, next);
            } else {
                next = t.stage.next_change(ms(at));
                last = now;
            }
        }
    }
}
