// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Plays a swarm's stream: the Egress RPC's unit records, remuxed into
//! fMP4 as the web UI's baseline player has them, through GStreamer into a
//! paintable.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gst::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_player::{Output, Remuxer};
use strims_proto::video::v1::egress_methods::OpenStream;
use strims_proto::video::v1::egress_open_stream_response::Body;
use strims_proto::video::v1::{EgressOpenStreamRequest, EgressOpenStreamResponse};
use strims_video::TrackKind;

use crate::api::{Api, Events};
use crate::store::Store;

/// How far behind the units' arrival they play. Swarms deliver in bursts,
/// and playback has one speed: a stream that falls further behind starts
/// over at its next keyframe.
const LATENCY: gst::ClockTime = gst::ClockTime::from_mseconds(1_500);
/// A unit that arrives with less than this left until it plays is late.
const LATE: gst::ClockTime = gst::ClockTime::from_mseconds(100);
/// The encoded bytes a pipeline holds unplayed.
const MAX_QUEUED: u64 = 64 << 20;

/// What the player shows over the picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Connecting,
    Playing,
    Ended,
    Failed(String),
}

/// A stream being played. Dropping it stops it.
pub struct Player {
    pub status: Store<Status>,
    inner: Rc<Inner>,
    task: glib::JoinHandle<()>,
}

struct Inner {
    picture: gtk::Picture,
    pipeline: RefCell<Option<Pipeline>>,
    /// An init waiting for the media after it, which dates the pipeline.
    init: RefCell<Option<(Vec<u8>, bool)>>,
    /// The pipeline is gone, and a new remuxer's init starts the next.
    restart: Cell<bool>,
    volume: Cell<f64>,
    muted: Cell<bool>,
    paused: Cell<bool>,
    status: Store<Status>,
}

struct Pipeline {
    pipeline: gst::Pipeline,
    src: gst_app::AppSrc,
    volume: gst::Element,
    /// The presentation time of its first unit, which plays [`LATENCY`]
    /// after the pipeline starts.
    first: Duration,
    _watch: gst::bus::BusWatchGuard,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl Player {
    /// Plays `request`'s stream into `picture`.
    pub fn open(api: &Api, request: EgressOpenStreamRequest, picture: &gtk::Picture) -> Player {
        let status = Store::default();
        let inner = Rc::new(Inner {
            picture: picture.clone(),
            pipeline: RefCell::default(),
            init: RefCell::default(),
            restart: Cell::new(false),
            volume: Cell::new(1.0),
            muted: Cell::new(false),
            paused: Cell::new(false),
            status: status.clone(),
        });
        let events = api.stream::<OpenStream>(request);
        let task = glib::spawn_future_local(run(inner.clone(), events));
        Player {
            status,
            inner,
            task,
        }
    }

    /// Sets the volume, from 0 to 1 as heard.
    pub fn set_volume(&self, volume: f64, muted: bool) {
        self.inner.volume.set(volume);
        self.inner.muted.set(muted);
        if let Some(p) = &*self.inner.pipeline.borrow() {
            self.inner.apply_volume(&p.volume);
        }
    }

    /// Pauses, or resumes at the live edge.
    pub fn set_paused(&self, paused: bool) {
        self.inner.paused.set(paused);
        if !paused {
            self.inner.restart();
        } else if let Some(p) = &*self.inner.pipeline.borrow() {
            let _ = p.pipeline.set_state(gst::State::Paused);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
        self.inner.pipeline.take();
        self.inner.picture.set_paintable(gdk::Paintable::NONE);
    }
}

async fn run(inner: Rc<Inner>, mut events: Events<EgressOpenStreamResponse>) {
    let mut remuxer = Remuxer::new();
    while let Some(event) = events.next().await {
        match event.map(|e| e.body) {
            Ok(Some(Body::Data(d))) => {
                if inner.paused.get() {
                    continue;
                }
                let restart = inner.restart.take();
                if restart {
                    remuxer = Remuxer::new();
                }
                remuxer.message(&d.data, d.segment_end, d.discontinuity || restart);
                inner.push(&mut remuxer);
            }
            Ok(Some(Body::Error(e))) => return inner.fail(e.message),
            Ok(Some(Body::Open(_)) | None) => {}
            Err(e) => return inner.fail(e.to_string()),
        }
    }
    remuxer.finish();
    inner.push(&mut remuxer);
    let playing = inner.pipeline.borrow().as_ref().map(|p| p.src.clone());
    match playing {
        // The end shows once what is queued has played.
        Some(src) => {
            let _ = src.end_of_stream();
        }
        None => inner.set_status(Status::Ended),
    }
}

impl Inner {
    fn set_status(&self, status: Status) {
        let same = *self.status.get() == status;
        if !same {
            self.status.update(|s| *s = status);
        }
    }

    fn fail(&self, message: String) {
        tracing::warn!(message, "the stream failed");
        self.pipeline.take();
        self.set_status(Status::Failed(message));
    }

    /// Drops the pipeline and what it holds. The next starts at the
    /// stream's next keyframe.
    fn restart(&self) {
        self.pipeline.take();
        self.init.take();
        self.restart.set(true);
        self.set_status(Status::Connecting);
    }

    fn apply_volume(&self, volume: &gst::Element) {
        // The slider is a loudness; the element takes an amplitude.
        volume.set_property("volume", self.volume.get().powi(3));
        volume.set_property("mute", self.muted.get());
    }

    fn push(self: &Rc<Self>, remuxer: &mut Remuxer) {
        while let Some(output) = remuxer.poll_output() {
            match output {
                Output::Init { data, tracks, .. } => {
                    let video = tracks.iter().any(|t| t.kind == TrackKind::Video);
                    self.init.replace(Some((data.to_vec(), video)));
                }
                Output::Media { data, units } => {
                    let Some(pts) = units.iter().map(|u| u.pts).min() else {
                        continue;
                    };
                    let pts = Duration::from_millis(pts.as_millis().max(0).cast_unsigned());
                    if let Some((init, video)) = self.init.take() {
                        match self.start(init, video, pts) {
                            Ok(p) => drop(self.pipeline.replace(Some(p))),
                            Err(message) => return self.fail(message),
                        }
                    }
                    let late = match &*self.pipeline.borrow() {
                        Some(p) if p.is_late(pts) => true,
                        Some(p) => {
                            let _ = p.src.push_buffer(gst::Buffer::from_slice(data.to_vec()));
                            false
                        }
                        None => false,
                    };
                    if late {
                        tracing::info!("playback fell behind; starting over");
                        return self.restart();
                    }
                }
                _ => {}
            }
        }
    }

    /// A pipeline that plays from `first`, given the stream's init.
    fn start(
        self: &Rc<Self>,
        init: Vec<u8>,
        video: bool,
        first: Duration,
    ) -> Result<Pipeline, String> {
        let make = |name: &str| {
            gst::ElementFactory::make(name)
                .build()
                .map_err(|_| format!("GStreamer's {name} isn't installed"))
        };
        let pipeline = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder()
            .format(gst::Format::Bytes)
            .is_live(true)
            .max_bytes(MAX_QUEUED)
            .build();
        let decode = make("decodebin")?;
        let audio = [
            make("queue")?,
            make("audioconvert")?,
            make("audioresample")?,
            make("volume")?,
            make("autoaudiosink")?,
        ];
        let [_, _, _, volume, _] = &audio;
        let volume = volume.clone();
        self.apply_volume(&volume);
        // The sink makes its paintable on this thread.
        let sink = make("gtk4paintablesink")?;
        if video {
            let paintable = sink.property::<gdk::Paintable>("paintable");
            let inner = Rc::downgrade(self);
            paintable.connect_invalidate_contents(move |_| {
                if let Some(inner) = inner.upgrade()
                    && *inner.status.get() == Status::Connecting
                {
                    // Out of the paintable's own update.
                    let inner = inner.clone();
                    glib::idle_add_local_once(move || {
                        if inner.pipeline.borrow().is_some() {
                            inner.set_status(Status::Playing);
                        }
                    });
                }
            });
            self.picture.set_paintable(Some(&paintable));
        } else {
            self.picture.set_paintable(gdk::Paintable::NONE);
            self.set_status(Status::Playing);
        }
        let video = [make("queue")?, make("videoconvert")?, sink];

        pipeline
            .add_many([src.upcast_ref(), &decode])
            .and_then(|()| src.link(&decode))
            .map_err(|e| e.to_string())?;
        let offset = -i64::try_from(first.as_nanos()).unwrap_or(0);
        let weak = pipeline.downgrade();
        decode.connect_pad_added(move |_, pad| {
            let Some(pipeline) = weak.upgrade() else {
                return;
            };
            let caps = pad.current_caps().unwrap_or_else(|| pad.query_caps(None));
            let kind = caps.structure(0).map(|s| s.name().to_string());
            let branch: &[gst::Element] = match kind.as_deref() {
                Some(k) if k.starts_with("video/") => &video,
                Some(k) if k.starts_with("audio/") => &audio,
                _ => return,
            };
            let Some(head) = branch.first() else { return };
            // Plays the first of several tracks of a kind.
            if head.parent().is_some() {
                return;
            }
            pad.set_offset(offset);
            let linked = pipeline
                .add_many(branch)
                .and_then(|()| gst::Element::link_many(branch))
                .is_ok()
                && branch.iter().all(|e| e.sync_state_with_parent().is_ok())
                && head
                    .static_pad("sink")
                    .is_some_and(|sink| pad.link(&sink).is_ok());
            if !linked {
                tracing::warn!(?kind, "a track can't play");
            }
        });

        let bus = pipeline.bus().ok_or("the pipeline has no bus")?;
        let inner = Rc::downgrade(self);
        let watch = bus
            .add_watch_local(move |_, message| {
                let Some(inner) = inner.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                match message.view() {
                    gst::MessageView::Eos(_) => inner.set_status(Status::Ended),
                    gst::MessageView::Error(e) => {
                        tracing::warn!(debug = ?e.debug(), "GStreamer failed");
                        inner.set_status(Status::Failed(e.error().to_string()));
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .map_err(|e| e.to_string())?;
        pipeline.set_latency(LATENCY);
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| e.to_string())?;
        let _ = src.push_buffer(gst::Buffer::from_slice(init));
        Ok(Pipeline {
            pipeline,
            src,
            volume,
            first,
            _watch: watch,
        })
    }
}

impl Pipeline {
    /// Whether a unit arriving now, presented at `pts`, has no time left to
    /// be decoded before it plays.
    fn is_late(&self, pts: Duration) -> bool {
        let Some(now) = self.pipeline.current_running_time() else {
            return false;
        };
        let at = Duration::from(LATENCY) + pts.saturating_sub(self.first);
        Duration::from(now) + Duration::from(LATE) > at
    }
}
