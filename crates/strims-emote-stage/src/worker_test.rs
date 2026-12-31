// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration as Wait;

use strims_emote::{Image, NoGlyphs};
use strims_proto::chat::v1::EmoteFileType;

use super::*;
use crate::stage::{Limits, Piece, Show};
use crate::testing::{bundle, emote, modifier};

const SOON: Wait = Wait::from_secs(20);

/// Reads "ok" and gives up on the rest.
struct Reader;

impl Decoder for Reader {
    fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image> {
        let data = vec![200; (width * height * 4) as usize];
        let still = Image::from_rgba(width, height, data).ok();
        still.filter(|_| file == b"ok")
    }
}

/// Emotes "a", a PNG, "gif", which Reader reads, and "bad".
fn stage() -> (Stage, Vec<ViewId>) {
    let file = |id, name: &str, data: &[u8]| {
        let mut e = emote(id, name, vec![]);
        e.images[0].set_file_type(EmoteFileType::FileTypeGif);
        (e.images[0].width, e.images[0].height) = (20, 20);
        e.images[0].data = data.to_vec();
        e
    };
    let emotes = vec![
        emote(1, "a", vec![]),
        file(2, "gif", b"ok"),
        file(3, "bad", b"no"),
    ];
    let blur = modifier(4, "blur", ".this { filter: blur(3px) }");
    let mut stage = Stage::new(Limits::default());
    let room = stage.open_room();
    stage.apply(room, bundle(emotes, vec![blur]));
    let line = ["a", "gif", "bad"].map(|name| Piece::emote(name, &["blur"]));
    let line = stage.show(Duration::ZERO, room, &line, Show::default());
    (stage, line.views.into_iter().flatten().collect())
}

fn settle(
    worker: &mut Worker,
    stage: &mut Stage,
    views: &[ViewId],
    woken: &Receiver<()>,
) -> Vec<Frame> {
    loop {
        let frames = worker.frame(stage, Duration::ZERO, 1.0, views, &mut NoGlyphs);
        if frames.iter().all(|f| !f.is_late) {
            return frames;
        }
        // A frame is late only while a wake is to come.
        woken.recv_timeout(SOON).unwrap();
    }
}

#[test]
fn it_wakes_the_app_for_what_it_draws() {
    let (mut stage, views) = stage();
    let (wake, woken) = channel();
    let mut worker = Worker::spawn(Some(Box::new(Reader)), move || wake.send(()).unwrap()).unwrap();
    let frames = settle(&mut worker, &mut stage, &views, &woken);
    let shown: Vec<bool> = frames
        .iter()
        .map(|f| {
            f.layers
                .iter()
                .any(|l| l.texture.data().iter().any(|v| *v > 0))
        })
        .collect();
    assert_eq!(shown, [true, true, false]);
}

/// Doesn't finish a file until its worker is told to stop.
struct Stuck {
    begun: Sender<()>,
    stop: Receiver<Arc<AtomicBool>>,
}

impl Decoder for Stuck {
    fn decode(&mut self, _: &[u8], _: u32, _: u32) -> Option<Image> {
        self.begun.send(()).unwrap();
        let stop = self.stop.recv_timeout(SOON).unwrap();
        while !stop.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        None
    }
}

#[test]
fn dropped_in_the_middle_it_leaves_the_rest() {
    let (mut stage, views) = stage();
    let (begun, began) = channel();
    let (give, stop) = channel();
    let mut worker = Worker::spawn(Some(Box::new(Stuck { begun, stop })), || {}).unwrap();
    worker.frame(&mut stage, Duration::ZERO, 1.0, &views, &mut NoGlyphs);
    began.recv_timeout(SOON).unwrap();
    give.send(worker.stop.clone()).unwrap();
    give.send(worker.stop.clone()).unwrap();
    drop(worker);
    // Of two files to decode.
    assert!(began.try_recv().is_err());
}

#[test]
fn it_ends_when_dropped() {
    let (mut stage, views) = stage();
    let (wake, woken) = channel();
    let mut worker = Worker::spawn(Some(Box::new(Reader)), move || {
        // The app may have gone.
        let _ = wake.send(());
    })
    .unwrap();
    worker.frame(&mut stage, Duration::ZERO, 1.0, &views, &mut NoGlyphs);
    drop(worker);
    // Its end of the channel has gone with the thread.
    while woken.recv_timeout(SOON).is_ok() {}
    assert!(woken.try_recv().is_err());

    // Another can go on.
    let (wake, woken) = channel();
    let mut stage = self::stage().0;
    let mut worker = Worker::spawn(None, move || wake.send(()).unwrap()).unwrap();
    settle(&mut worker, &mut stage, &views, &woken);
}
