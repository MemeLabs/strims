// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The emotes on an app's screen.
//!
//! An app gives its [`Stage`] each room's asset bundles, and each line of a
//! chat with emotes as it comes on the screen. Their sizes are known at once.
//! Every frame, [`Worker::frame`] gives the layers of the emotes that show,
//! for the platform's GPU to put together. Images are read and pictures drawn
//! on the worker's thread, so an emote may show nothing for its first frames,
//! and one that's slow to draw changes less often; what only moves never
//! waits.
//!
//! ```no_run
//! # use strims_base::time::Duration;
//! # use strims_emote::NoGlyphs;
//! # use strims_emote_stage::{Limits, Piece, Show, Stage, Worker};
//! # fn main() -> std::io::Result<()> {
//! # let (now, bundle) = (Duration::ZERO, Default::default());
//! let mut stage = Stage::new(Limits::default());
//! let mut worker = Worker::spawn(None, || { /* ask the UI for a frame */ })?;
//! let room = stage.open_room();
//! stage.apply(room, bundle);
//! let line = stage.show(now, room, &[Piece::emote("PeepoRun", &["spin"])], Show::default());
//! let views: Vec<_> = line.views.into_iter().flatten().collect();
//! let size = stage.layout(views[0]);
//! // At each frame:
//! let frames = worker.frame(&mut stage, now, 3.0, &views, &mut NoGlyphs);
//! let gone = stage.take_freed();
//! let again_at = stage.next_change(now);
//! # Ok(())
//! # }
//! ```

#[cfg(feature = "decoders")]
mod decoders;
mod room;
mod stage;
#[cfg(feature = "decoders")]
mod svg_cost;
#[cfg(test)]
mod testing;
mod worker;

#[cfg(feature = "decoders")]
pub use decoders::Decoders;
pub use room::{MAX_ROOM_BYTES, Problem, Room};
pub use stage::{Frame, Limits, Line, LineId, Piece, RoomId, Show, Stage, ViewId};
pub use worker::Worker;
