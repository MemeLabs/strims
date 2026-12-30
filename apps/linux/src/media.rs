// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Plays a swarm's stream: the Egress RPC's unit records, remuxed into
//! fMP4 as the web UI's baseline player has them, through GStreamer into a
//! paintable.

use std::cell::{Cell, Ref, RefCell};
use std::collections::VecDeque;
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
use crate::cues::Cues;
use crate::store::Store;

/// How far behind the units' arrival they play. Swarms deliver in bursts,
/// and playback has one speed: a stream that falls further behind starts
/// over at its next keyframe.
const LATENCY: gst::ClockTime = gst::ClockTime::from_mseconds(1_500);

/// The part of [`LATENCY`] that is added to the units' times. A track may
/// start before the first unit that came, and a time below zero makes a sink
/// drop what follows; the rest is no more than the queues hold.
const LEAD: gst::ClockTime = gst::ClockTime::from_mseconds(500);
/// A unit that arrives with less than this left until it plays is late.
const LATE: gst::ClockTime = gst::ClockTime::from_mseconds(100);
/// The encoded bytes a pipeline holds unplayed.
const MAX_QUEUED: u64 = 64 << 20;

/// What the caps of a decoded picture start with.
const VIDEO: &str = "video/";

/// How often playback is looked at.
const LOOK: Duration = Duration::from_millis(100);
/// How far playback passes the last unit before it has stalled: at least
/// this, and more than the units are apart.
const DRY: Duration = Duration::from_millis(250);
/// The looks the bit rate is taken over: 5 s.
const RATE_LOOKS: usize = 50;
/// A stream that played starts over after an error, up to this often in
/// [`RETRY_WINDOW`].
const RETRIES: usize = 3;
const RETRY_WINDOW: Duration = Duration::from_secs(60);

/// What the player shows over the picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Connecting,
    Playing,
    /// It played all that came.
    Stalled,
    Ended,
    Failed(String),
}

/// How a stream plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Of its tracks, the picture's first.
    pub codecs: Vec<String>,
    /// The picture's, in pixels.
    pub size: Option<(i32, i32)>,
    /// Bits a second, over the last seconds.
    pub bitrate: Option<u64>,
    /// What came and hasn't played.
    pub buffer: Option<Duration>,
    /// From a unit's publishing to its playing, by the two hosts' clocks.
    pub lag: Option<Duration>,
    pub stalls: u64,
    pub stalled: Duration,
    /// Frames, of those the current pipeline decoded.
    pub dropped: Option<u64>,
    pub rendered: Option<u64>,
}

/// A stream being played. Dropping it stops it.
pub struct Player {
    pub status: Store<Status>,
    inner: Rc<Inner>,
    task: glib::JoinHandle<()>,
    look: Option<glib::SourceId>,
}

/// The last unit that came.
#[derive(Clone, Copy)]
struct Last {
    pts: Duration,
    /// How far from the one before it.
    apart: Duration,
    /// In Unix ms.
    published: i64,
}

struct Inner {
    picture: gtk::Picture,
    pipeline: RefCell<Option<Pipeline>>,
    /// An init waiting for the media after it, which dates the pipeline.
    init: RefCell<Option<Init>>,
    /// The pipeline is gone, and a new remuxer's init starts the next.
    restart: Cell<bool>,
    volume: Cell<f64>,
    muted: Cell<bool>,
    paused: Cell<bool>,
    status: Store<Status>,
    cues: RefCell<Cues>,
    codecs: RefCell<Vec<String>>,
    last: Cell<Option<Last>>,
    /// Nothing comes any more.
    finished: Cell<bool>,
    /// It has shown a picture, or played sound alone.
    played: Cell<bool>,
    /// It failed at what the stream holds, not at getting it.
    undecodable: Cell<bool>,
    received: Cell<u64>,
    /// What was received by each of the last looks, and when.
    rates: RefCell<VecDeque<(Duration, u64)>>,
    stalls: Cell<u64>,
    stalled: Cell<Duration>,
    stalled_since: Cell<Option<Duration>>,
    retries: RefCell<VecDeque<Duration>>,
}

struct Init {
    data: Vec<u8>,
    video: bool,
    audio: bool,
}

struct Pipeline {
    pipeline: gst::Pipeline,
    src: gst_app::AppSrc,
    volume: gst::Element,
    sink: gst::Element,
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
            cues: RefCell::default(),
            codecs: RefCell::default(),
            last: Cell::default(),
            finished: Cell::default(),
            played: Cell::default(),
            undecodable: Cell::default(),
            received: Cell::default(),
            rates: RefCell::default(),
            stalls: Cell::default(),
            stalled: Cell::default(),
            stalled_since: Cell::default(),
            retries: RefCell::default(),
        });
        let events = api.stream::<OpenStream>(request);
        let task = glib::spawn_future_local(run(inner.clone(), events));
        let weak = Rc::downgrade(&inner);
        let look = glib::timeout_add_local(LOOK, move || match weak.upgrade() {
            Some(inner) => {
                inner.look();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        Player {
            status,
            inner,
            task,
            look: Some(look),
        }
    }

    /// The cues that came.
    pub fn cues(&self) -> Ref<'_, Cues> {
        self.inner.cues.borrow()
    }

    /// Where it plays, on the cues' timeline.
    pub fn position(&self) -> Option<Duration> {
        self.inner.pipeline.borrow().as_ref()?.position()
    }

    /// Whether it ever showed a picture, or played sound alone.
    pub fn has_played(&self) -> bool {
        self.inner.played.get()
    }

    /// Whether it failed because this computer can't decode it.
    pub fn is_undecodable(&self) -> bool {
        self.inner.undecodable.get()
    }

    /// How much of the stream the pipeline has been given.
    pub fn given(&self) -> Duration {
        let first = self.inner.pipeline.borrow().as_ref().map(|p| p.first);
        match (first, self.inner.last.get()) {
            (Some(first), Some(last)) => last.pts.saturating_sub(first),
            _ => Duration::ZERO,
        }
    }

    pub fn stats(&self) -> Stats {
        let inner = &self.inner;
        let pipeline = inner.pipeline.borrow();
        let paintable = inner.picture.paintable();
        let frames = pipeline
            .as_ref()
            .filter(|p| p.sink.parent().is_some())
            .map(|p| p.sink.property::<gst::Structure>("stats"));
        let frames = |name| frames.as_ref().and_then(|s| s.get::<u64>(name).ok());
        let rates = inner.rates.borrow();
        let bitrate = rates.front().zip(rates.back()).and_then(|(a, b)| {
            let ms = b.0.saturating_sub(a.0).as_millis();
            let bits = u128::from(b.1.saturating_sub(a.1)) * 8;
            u64::try_from((bits * 1000).checked_div(ms)?).ok()
        });
        let at = pipeline.as_ref().and_then(Pipeline::position);
        let last = inner.last.get();
        let ahead = at.zip(last).map(|(at, l)| (l.pts.saturating_sub(at), l));
        Stats {
            codecs: inner.codecs.borrow().clone(),
            size: paintable
                .map(|p| (p.intrinsic_width(), p.intrinsic_height()))
                .filter(|(w, h)| *w > 0 && *h > 0),
            bitrate,
            buffer: ahead.map(|(ahead, _)| ahead),
            lag: ahead.and_then(|(ahead, l)| {
                let since = glib::real_time() / 1000 - l.published;
                Some(ahead + Duration::from_millis(u64::try_from(since).ok()?))
            }),
            stalls: inner.stalls.get(),
            stalled: inner.stalled.get()
                + inner
                    .stalled_since
                    .get()
                    .map_or(Duration::ZERO, |s| now().saturating_sub(s)),
            dropped: frames("dropped"),
            rendered: frames("rendered"),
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

    /// Pauses, or resumes at the live edge: with what is left, once nothing
    /// comes any more.
    pub fn set_paused(&self, paused: bool) {
        self.inner.paused.set(paused);
        self.inner.end_stall();
        if !paused && !self.inner.finished.get() {
            return self.inner.restart();
        }
        if let Some(p) = &*self.inner.pipeline.borrow() {
            let _ = p.pipeline.set_state(if paused {
                gst::State::Paused
            } else {
                gst::State::Playing
            });
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(look) = self.look.take() {
            look.remove();
        }
        self.inner.pipeline.take();
        self.inner.picture.set_paintable(gdk::Paintable::NONE);
    }
}

/// Runs `f` once the caller is done. An idle callback would wait for as
/// long as drawing keeps the main loop busy.
pub fn soon(f: impl FnOnce() + 'static) {
    glib::spawn_future_local(async move { f() });
}

/// The time on a clock that only goes forward.
fn now() -> Duration {
    Duration::from_micros(u64::try_from(glib::monotonic_time()).unwrap_or(0))
}

async fn run(inner: Rc<Inner>, mut events: Events<EgressOpenStreamResponse>) {
    let mut remuxer = Remuxer::new();
    while let Some(event) = events.next().await {
        if matches!(*inner.status.get(), Status::Failed(_)) {
            return;
        }
        match event.map(|e| e.body) {
            Ok(Some(Body::Data(d))) => {
                let len = u64::try_from(d.data.len()).unwrap_or(0);
                inner.received.set(inner.received.get() + len);
                if inner.paused.get() {
                    continue;
                }
                let restart = inner.restart.take();
                if restart {
                    remuxer = Remuxer::new();
                    inner.cues.borrow_mut().clear();
                    inner.last.set(None);
                }
                remuxer.message(&d.data, d.segment_end, d.discontinuity || restart);
                inner.push(&mut remuxer);
            }
            Ok(Some(Body::Error(e))) => return inner.fail(e.message),
            Ok(Some(Body::Open(_)) | None) => {}
            Err(e) => return inner.fail(e.to_string()),
        }
    }
    inner.finished.set(true);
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
        if status == Status::Playing {
            self.played.set(true);
        }
        if matches!(status, Status::Playing | Status::Ended) {
            self.end_stall();
        }
        if !same {
            self.status.update(|s| *s = status);
        }
    }

    fn fail(&self, message: String) {
        tracing::warn!(message, "the stream failed");
        self.pipeline.take();
        self.finished.set(true);
        self.end_stall();
        self.set_status(Status::Failed(message));
    }

    /// Starts over after an error in a stream that played, unless it keeps
    /// failing.
    fn retry(&self, message: String, undecodable: bool) {
        let now = now();
        let mut retries = self.retries.borrow_mut();
        retries.retain(|at| now.saturating_sub(*at) < RETRY_WINDOW);
        if !self.played.get() || retries.len() >= RETRIES || self.finished.get() {
            drop(retries);
            self.undecodable.set(undecodable);
            return self.fail(message);
        }
        retries.push_back(now);
        drop(retries);
        tracing::warn!(message, "playback failed; starting over");
        self.stall();
        self.restart();
    }

    /// Whether `pipeline` is the one that plays: one failure can come as
    /// several errors.
    fn plays(&self, pipeline: &glib::WeakRef<gst::Pipeline>) -> bool {
        let plays = self.pipeline.borrow();
        plays
            .as_ref()
            .is_some_and(|p| pipeline.upgrade().as_ref() == Some(&p.pipeline))
    }

    fn stall(&self) {
        if self.stalled_since.get().is_none() {
            self.stalls.set(self.stalls.get() + 1);
            self.stalled_since.set(Some(now()));
        }
    }

    fn end_stall(&self) {
        if let Some(since) = self.stalled_since.take() {
            self.stalled
                .set(self.stalled.get() + now().saturating_sub(since));
        }
    }

    fn look(&self) {
        let mut rates = self.rates.borrow_mut();
        rates.push_back((now(), self.received.get()));
        if rates.len() > RATE_LOOKS {
            rates.pop_front();
        }
        drop(rates);
        let at = self.pipeline.borrow().as_ref().and_then(Pipeline::position);
        let (Some(at), Some(last)) = (at, self.last.get()) else {
            return;
        };
        self.cues.borrow_mut().evict(at);
        let dry = at > last.pts + DRY.max(last.apart * 2);
        let playing = *self.status.get() == Status::Playing;
        if playing && dry && !self.finished.get() && !self.paused.get() {
            self.stall();
            self.set_status(Status::Stalled);
        }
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
                    let codecs = tracks.iter().map(|t| t.codec.clone()).collect();
                    self.codecs.replace(codecs);
                    let has = |kind| tracks.iter().any(|t| t.kind == kind);
                    self.init.replace(Some(Init {
                        data: data.to_vec(),
                        video: has(TrackKind::Video),
                        audio: has(TrackKind::Audio),
                    }));
                }
                Output::Media { data, units } => {
                    let Some(pts) = units.iter().map(|u| u.pts).min() else {
                        continue;
                    };
                    let pts = millis(pts.as_millis());
                    if let Some(unit) = units.iter().max_by_key(|u| u.pts) {
                        let to = millis(unit.pts.as_millis());
                        let last = self.last.get();
                        self.last.set(Some(Last {
                            pts: last.map_or(to, |l| l.pts.max(to)),
                            apart: last.map_or(Duration::ZERO, |l| to.saturating_sub(l.pts)),
                            published: unit.published.unix_millis(),
                        }));
                    }
                    if let Some(init) = self.init.take() {
                        match self.start(init, pts) {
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
                        self.stall();
                        return self.restart();
                    }
                    if *self.status.get() == Status::Stalled {
                        self.set_status(Status::Playing);
                    }
                }
                Output::Cue {
                    id,
                    kind,
                    start,
                    end,
                    text,
                } => {
                    let (start, end) = (millis(start.as_millis()), millis(end.as_millis()));
                    self.cues.borrow_mut().add(id, kind, start..end, text);
                }
                Output::CueEnd { id, end } => {
                    self.cues.borrow_mut().end(id, millis(end.as_millis()));
                }
                _ => {}
            }
        }
    }

    /// A pipeline that plays from `first`, given the stream's init.
    fn start(self: &Rc<Self>, init: Init, first: Duration) -> Result<Pipeline, String> {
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
        if init.video {
            let paintable = sink.property::<gdk::Paintable>("paintable");
            let inner = Rc::downgrade(self);
            paintable.connect_invalidate_contents(move |_| {
                if let Some(inner) = inner.upgrade()
                    && *inner.status.get() == Status::Connecting
                {
                    // Out of the paintable's own update.
                    let inner = inner.clone();
                    soon(move || {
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
        let video = [make("queue")?, make("videoconvert")?, sink.clone()];

        pipeline
            .add_many([src.upcast_ref(), &decode])
            .and_then(|()| src.link(&decode))
            .map_err(|e| e.to_string())?;
        // In place before the pipeline starts: a sink added later would play
        // its first units by a clock and a latency it doesn't have yet.
        let branches: Vec<(&str, Vec<gst::Element>)> = [
            (init.video, VIDEO, video.to_vec()),
            (init.audio, "audio/", audio.to_vec()),
        ]
        .into_iter()
        .filter_map(|(has, kind, branch)| has.then_some((kind, branch)))
        .collect();
        for (_, branch) in &branches {
            pipeline
                .add_many(branch)
                .and_then(|()| gst::Element::link_many(branch))
                .map_err(|e| e.to_string())?;
        }
        let head = |branch: &[gst::Element]| branch.first()?.static_pad("sink");
        let lead = i64::try_from(LEAD.nseconds()).unwrap_or(0);
        let offset = lead - i64::try_from(first.as_nanos()).unwrap_or(0);
        decode.connect_pad_added({
            let branches = branches.clone();
            move |_, pad| {
                let caps = pad.current_caps().unwrap_or_else(|| pad.query_caps(None));
                let kind = caps.structure(0).map(|s| s.name().to_string());
                let kind = kind.unwrap_or_default();
                let branch = branches.iter().find(|(k, _)| kind.starts_with(k));
                // Plays the first of several tracks of a kind.
                let Some(sink) = branch.and_then(|(_, b)| head(b)).filter(|s| !s.is_linked())
                else {
                    return;
                };
                pad.set_offset(offset);
                if pad.link(&sink).is_err() {
                    tracing::warn!(kind, "a track can't play");
                }
            }
        });
        let weak = pipeline.downgrade();
        decode.connect_no_more_pads(move |decode| {
            // A track that can't be decoded would hold the end back.
            let Some(pipeline) = weak.upgrade() else {
                return;
            };
            for (kind, branch) in &branches {
                if head(branch).is_some_and(|s| !s.is_linked()) {
                    if *kind == VIDEO {
                        gst::element_error!(
                            decode,
                            gst::StreamError::CodecNotFound,
                            ("Nothing here decodes its picture")
                        );
                    }
                    let _ = pipeline.remove_many(branch);
                    for element in branch {
                        let _ = element.set_state(gst::State::Null);
                    }
                }
            }
        });

        let bus = pipeline.bus().ok_or("the pipeline has no bus")?;
        let inner = Rc::downgrade(self);
        let failed = pipeline.downgrade();
        let watch = bus
            .add_watch_local(move |_, message| {
                let Some(inner) = inner.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                match message.view() {
                    gst::MessageView::Eos(_) => inner.set_status(Status::Ended),
                    gst::MessageView::Error(e) => {
                        tracing::warn!(debug = ?e.debug(), "GStreamer failed");
                        let error = e.error();
                        let undecodable = is_undecodable(&error);
                        let (weak, why) = (Rc::downgrade(&inner), error.to_string());
                        // It takes this pipeline and its watch apart.
                        let failed = failed.clone();
                        soon(move || {
                            if let Some(inner) = weak.upgrade()
                                && inner.plays(&failed)
                            {
                                inner.retry(why, undecodable);
                            }
                        });
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .map_err(|e| e.to_string())?;
        pipeline.set_latency(LATENCY.saturating_sub(LEAD));
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| e.to_string())?;
        let _ = src.push_buffer(gst::Buffer::from_slice(init.data));
        Ok(Pipeline {
            pipeline,
            src,
            volume,
            sink,
            first,
            _watch: watch,
        })
    }
}

/// Whether an error says that this computer can't decode the stream. Sinks
/// that fail and streams that break off fail their sources in general terms.
fn is_undecodable(error: &glib::Error) -> bool {
    use gst::StreamError;
    let codec = error.kind::<StreamError>().is_some_and(|kind| {
        matches!(
            kind,
            StreamError::CodecNotFound | StreamError::Decode | StreamError::NotImplemented
        )
    });
    codec || error.matches(gst::CoreError::MissingPlugin)
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(ms.max(0).cast_unsigned())
}

impl Pipeline {
    fn position(&self) -> Option<Duration> {
        let now = Duration::from(self.pipeline.current_running_time()?);
        Some((self.first + now).saturating_sub(LATENCY.into()))
    }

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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::api::Reply;

    #[test]
    fn only_a_decoders_failure_says_a_stream_is_undecodable() {
        use gst::{CoreError, ResourceError, StreamError};
        let says = |e: glib::Error| is_undecodable(&e);
        assert!(says(glib::Error::new(StreamError::CodecNotFound, "")));
        assert!(says(glib::Error::new(StreamError::Decode, "")));
        assert!(says(glib::Error::new(CoreError::MissingPlugin, "")));
        // What a source or decodebin says of a sink that failed, or of a
        // stream that ended before its first picture.
        assert!(!says(glib::Error::new(StreamError::Failed, "")));
        assert!(!says(glib::Error::new(StreamError::Demux, "")));
        assert!(!says(glib::Error::new(ResourceError::OpenWrite, "")));
    }

    #[test]
    fn what_ended_stays_so_when_resumed() {
        gtk::init().unwrap();
        gst::init().unwrap();
        let api = Api::mock(|_, _| Reply::Pending);
        let request = EgressOpenStreamRequest::default();
        let player = Player::open(&api, request, &gtk::Picture::new());
        for status in [Status::Ended, Status::Failed("why".into())] {
            player.inner.finished.set(true);
            player.inner.set_status(status.clone());
            player.set_paused(true);
            player.set_paused(false);
            assert_eq!(*player.status.get(), status);
        }
        player.inner.finished.set(false);
        player.set_paused(false);
        assert_eq!(*player.status.get(), Status::Connecting);

        player.inner.stall();
        player.inner.set_status(Status::Ended);
        assert!(player.inner.stalled_since.get().is_none());
    }
}
