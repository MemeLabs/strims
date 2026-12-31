// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The thread that draws.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{Builder, JoinHandle};

use strims_base::time::Duration;
use strims_emote::{Decoder, Drawn, Glyphs, Job, Painter, Textures};

use crate::stage::{Frame, Stage, ViewId};

/// Draws one [`Stage`]'s pictures on a thread of its own, which dropping this
/// ends.
pub struct Worker {
    /// Bound: what a stage gives out at a time.
    jobs: Option<Sender<Job>>,
    done: Receiver<Drawn>,
    /// Whether the app knows there are pictures to take.
    told: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `decoder` reads the images that aren't PNGs, on the worker's thread.
    /// It must not panic: an image it gives up on isn't shown. `wake` is
    /// called there too, when there are pictures that the next
    /// [`Worker::frame`] will show; it should only ask the UI for one.
    pub fn spawn(
        decoder: Option<Box<dyn Decoder>>,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Worker> {
        let (jobs, inbox) = channel::<Job>();
        let (outbox, done) = channel();
        let (told, stop) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (tell, stopped) = (told.clone(), stop.clone());
        let thread = Builder::new()
            .name("strims-emotes".to_owned())
            .spawn(move || {
                let textures = decoder.map(Textures::with_decoder).unwrap_or_default();
                let mut painter = Painter::new(textures);
                for job in inbox {
                    if stopped.load(Ordering::Relaxed) || outbox.send(painter.draw(job)).is_err() {
                        return;
                    }
                    if !tell.swap(true, Ordering::AcqRel) {
                        wake();
                    }
                }
            })?;
        Ok(Worker {
            jobs: Some(jobs),
            done,
            told,
            stop,
            thread: Some(thread),
        })
    }

    /// [`Stage::frame`] with all that's been drawn, after which the worker
    /// goes on with what's missing.
    pub fn frame(
        &mut self,
        stage: &mut Stage,
        now: Duration,
        scale: f32,
        views: &[ViewId],
        glyphs: &mut dyn Glyphs,
    ) -> Vec<Frame> {
        // Before taking them: one that's done from here on is told of again.
        self.told.store(false, Ordering::Release);
        while let Ok(drawn) = self.done.try_recv() {
            stage.done(&drawn);
        }
        let frames = stage.frame(now, scale, views, glyphs);
        while let Some(job) = stage.next_job() {
            if self
                .jobs
                .as_ref()
                .is_none_or(|jobs| jobs.send(job).is_err())
            {
                break;
            }
        }
        frames
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            // It only fails if the thread panicked, which has been reported.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "worker_test.rs"]
mod tests;
