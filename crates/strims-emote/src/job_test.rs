// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use strims_base::time::Duration;

use super::*;
use crate::{
    Decoder, Emote, Layer, Modifier, ModifierSource, Neighbors, NoGlyphs, Options, Source, flatten,
};

const FILM: &[u8] = include_bytes!("../tests/data/apng/split.png");

fn still(side: u32) -> Image {
    Image::from_rgba(
        side,
        side,
        [200, 90, 10, 255].repeat((side * side) as usize),
    )
    .unwrap()
}

fn emote(image: Image, css: &str) -> Emote {
    let source = ModifierSource {
        name: "m",
        css,
        assets: &BTreeMap::new(),
        priority: 0,
        extra_wraps: 0,
        order: 0,
    };
    let source = Arc::new(Modifier::parse(source).unwrap());
    let own = Source {
        name: "a",
        images: vec![(image, 1.0)],
        sprite: None,
    };
    Emote::new(own, &[source], Options::default(), Neighbors::default()).unwrap()
}

struct Screen {
    pictures: Pictures,
    spots: Spots,
    painter: Painter,
}

impl Screen {
    fn new(textures: Textures) -> Screen {
        Screen {
            pictures: Pictures::new(32 << 20),
            spots: Spots::default(),
            painter: Painter::new(textures),
        }
    }

    fn place(&mut self, emote: &Emote, ms: i64) -> (Vec<Layer>, Vec<Job>) {
        let time = Duration::from_millis(ms);
        emote.place(
            time,
            1.0,
            &mut self.pictures,
            &mut self.spots,
            &mut NoGlyphs,
        )
    }

    fn draw(&mut self, jobs: Vec<Job>) {
        for job in jobs {
            self.pictures.keep(&self.painter.draw(job));
        }
    }

    fn settled(&mut self, emote: &Emote, ms: i64) -> Vec<Layer> {
        let (_, jobs) = self.place(emote, ms);
        self.draw(jobs);
        let (layers, jobs) = self.place(emote, ms);
        assert_eq!(jobs.len(), 0);
        layers
    }
}

fn pixels(layers: &[Layer]) -> Vec<u8> {
    flatten(layers, 0.0, 0.0, 64, 64).unwrap().data().to_vec()
}

#[test]
fn a_file_is_read_when_it_is_drawn() {
    let read = emote(Image::from_png(FILM).unwrap(), "");
    let later = emote(Image::later_png(FILM.to_vec()).unwrap(), "");
    assert_eq!(later.layout(), read.layout());
    let mut screen = Screen::new(Textures::new());

    let (layers, jobs) = screen.place(&later, 0);
    assert_eq!((layers.len(), jobs.len()), (0, 1));
    assert!(jobs[0].is_blank());
    assert_eq!(later.next_change(Duration::ZERO), None);
    screen.draw(jobs);
    // It plays once it's known to be animated.
    assert_eq!(
        later.next_change(Duration::ZERO),
        read.next_change(Duration::ZERO)
    );
    let mut other = Screen::new(Textures::new());
    for ms in [0, 150, 250] {
        let (ours, theirs) = (screen.settled(&later, ms), other.settled(&read, ms));
        assert_eq!(pixels(&ours), pixels(&theirs), "at {ms}");
    }
}

#[test]
fn a_damaged_file_is_asked_for_once() {
    let mut file = FILM.to_vec();
    file.truncate(60);
    let emote = emote(Image::later_png(file).unwrap(), "");
    let mut screen = Screen::new(Textures::new());
    assert_eq!(screen.settled(&emote, 0).len(), 0);
}

#[test]
fn the_host_reads_other_files() {
    struct Sized(u32);
    impl Decoder for Sized {
        fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image> {
            assert_eq!((file, width, height), (b"GIF".as_slice(), 20, 20));
            Some(still(self.0))
        }
    }
    let shows = |decoder: Option<u32>| {
        let emote = emote(Image::later(b"GIF".to_vec(), 20, 20).unwrap(), "");
        let textures = decoder.map(|side| Textures::with_decoder(Box::new(Sized(side))));
        Screen::new(textures.unwrap_or_default())
            .settled(&emote, 0)
            .len()
    };
    assert_eq!(shows(Some(20)), 1);
    // It isn't as large as its room says, or there is no one to read it.
    assert_eq!(shows(Some(21)), 0);
    assert_eq!(shows(None), 0);
}

#[test]
fn what_moves_goes_on_while_nothing_is_drawn() {
    let css = ".this { animation: k 1s linear infinite }
        @keyframes k { 0% { transform: translate(0, 0); filter: hue-rotate(0deg) }
                       100% { transform: translate(100px, 0); filter: hue-rotate(360deg) } }";
    let emote = emote(still(20), css);
    let mut screen = Screen::new(Textures::new());
    let first = screen.settled(&emote, 0);
    let (later, jobs) = screen.place(&emote, 500);
    assert_eq!(jobs.len(), 1);
    assert!(!jobs[0].is_blank());
    assert_eq!(later[0].texture.id(), first[0].texture.id());
    let left = |layers: &[Layer]| layers[0].bounds().x;
    assert!((left(&later) - left(&first) - 50.0).abs() < 1.0);
}

#[test]
fn a_picture_that_comes_late_shows() {
    let css = ".this { animation: k 1s linear infinite }
        @keyframes k { 0% { filter: hue-rotate(0deg) } 100% { filter: hue-rotate(360deg) } }";
    let emote = emote(still(20), css);
    let mut screen = Screen::new(Textures::new());
    let mut late: Option<Drawn> = None;
    for ms in 0..10 {
        // What was asked for at the last frame is done after this one.
        let (layers, mut jobs) = screen.place(&emote, ms * 16);
        assert_eq!(
            (layers.len(), jobs[0].is_blank()),
            ((ms > 1).into(), ms < 2)
        );
        if let Some(drawn) = late {
            screen.pictures.keep(&drawn);
            screen.spots.show(drawn.job().spot(), &drawn);
        }
        late = Some(screen.painter.draw(jobs.remove(0)));
    }
}

#[test]
fn what_costs_too_much_is_asked_for_once() {
    let blurs = "blur(32px) ".repeat(16);
    let emote = emote(
        still(20),
        &format!(".this {{ transform: scale(1e9); filter: {blurs} }}"),
    );
    let mut screen = Screen::new(Textures::new());
    assert_eq!(screen.settled(&emote, 0).len(), 0);
}

#[test]
fn pictures_are_bounded() {
    let css = ".this { animation: k 1s linear infinite }
        @keyframes k { 0% { filter: hue-rotate(0deg) } 100% { filter: hue-rotate(360deg) } }";
    let emotes: Vec<Emote> = (0..8).map(|_| emote(still(100), css)).collect();
    let mut screen = Screen::new(Textures::new());
    let most = 1 << 20;
    screen.pictures = Pictures::new(most);
    for ms in 0..100 {
        for emote in &emotes {
            screen.spots = Spots::default();
            assert_eq!(screen.settled(emote, ms * 7).len(), 1);
            assert!(screen.pictures.bytes() <= most);
        }
    }
    assert!(screen.pictures.bytes() > most / 4);
    emotes.iter().for_each(|e| screen.pictures.forget(e.id()));
    assert_eq!(screen.pictures.bytes(), 0);
}
