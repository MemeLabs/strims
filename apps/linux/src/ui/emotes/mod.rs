// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The emotes on the screen, with their modifiers: one stage for all the
//! places that show some, drawn at the pace of what moves.

pub mod draw;
mod picture;
mod read;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_base::time::Duration;
use strims_emote::Layer;
use strims_emote_stage::{Limits, Line, Piece, RoomId, Show, Stage, ViewId, Worker};
use strims_proto::chat::v1::AssetBundle;

pub use picture::EmotePicture;
pub use read::{Emoji, Files};

use super::still;
use crate::chat::Settings;
use crate::store::Store;

/// What changes sooner than this is waited for frame by frame.
const SOON: Duration = Duration::from_millis(20);

type Views = Rc<dyn Fn() -> Vec<ViewId>>;

/// A widget that shows emotes, while it's mapped.
struct Surface {
    widget: gtk::Widget,
    /// Asked before each frame.
    views: Views,
    /// Hears of the window's scale.
    scale: Option<(gdk::Surface, glib::SignalHandlerId)>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some((surface, id)) = self.scale.take() {
            surface.disconnect(id);
        }
    }
}

/// What calls for the next frame.
#[derive(Default)]
enum Next {
    /// Nothing: nothing moves.
    #[default]
    Rest,
    Timer(glib::SourceId),
    Tick(gtk::Widget, gtk::TickCallbackId),
}

struct Inner {
    settings: Store<Settings>,
    stage: RefCell<Stage>,
    /// Started for the first emote. None in it if it didn't start.
    worker: RefCell<Option<Option<Worker>>>,
    glyphs: RefCell<Emoji>,
    surfaces: RefCell<Vec<Surface>>,
    layers: RefCell<BTreeMap<ViewId, Vec<Layer>>>,
    textures: RefCell<BTreeMap<u64, gdk::Texture>>,
    /// Device pixels to a pixel, in `layers`.
    scale: Cell<f32>,
    next: RefCell<Next>,
    now: Cell<i64>,
    late: Cell<bool>,
    frames: Cell<u64>,
    lines: Cell<usize>,
}

/// The emotes of a window. Clones share them.
#[derive(Clone)]
pub struct Theater(Rc<Inner>);

impl Theater {
    pub fn new(settings: &Store<Settings>) -> Theater {
        Theater(Rc::new(Inner {
            settings: settings.clone(),
            stage: RefCell::new(Stage::new(Limits::default())),
            worker: RefCell::default(),
            glyphs: RefCell::default(),
            surfaces: RefCell::default(),
            layers: RefCell::default(),
            textures: RefCell::default(),
            scale: Cell::new(1.0),
            next: RefCell::default(),
            now: Cell::new(0),
            late: Cell::new(false),
            frames: Cell::new(0),
            lines: Cell::new(0),
        }))
    }

    /// How emotes show: `forever` or as often as their room says, and moving
    /// if the chat settings have them move.
    pub fn show(&self, forever: bool) -> Show {
        let setting = self.0.settings.get().config.animate_emotes();
        Show {
            animate_forever: forever,
            modifiers: true,
            motion: still::is_moving(setting),
        }
    }

    pub fn open_room(&self) -> Room {
        let id = self.0.stage.borrow_mut().open_room();
        Room(Rc::new(RoomInner {
            theater: self.clone(),
            id,
        }))
    }

    /// Frames made so far.
    pub fn frames(&self) -> u64 {
        self.0.frames.get()
    }

    /// Lines on the stage.
    pub fn lines(&self) -> usize {
        self.0.lines.get()
    }

    /// Whether some of what shows is still to be drawn.
    pub fn is_late(&self) -> bool {
        self.0.late.get()
    }

    /// Draws `widget` again whenever what `views` gives changes, while it's
    /// mapped.
    pub fn add(&self, widget: &impl IsA<gtk::Widget>, views: impl Fn() -> Vec<ViewId> + 'static) {
        let views: Views = Rc::new(views);
        let weak = Rc::downgrade(&self.0);
        let enter = move |widget: &gtk::Widget| {
            if let Some(theater) = weak.upgrade().map(Theater) {
                let surface = widget.native().and_then(|n| n.surface());
                let scale = surface.map(|surface| {
                    let request = theater.requests();
                    let id = surface.connect_scale_notify(move |_| request());
                    (surface, id)
                });
                theater.0.surfaces.borrow_mut().push(Surface {
                    widget: widget.clone(),
                    views: views.clone(),
                    scale,
                });
                theater.request();
            }
        };
        let widget = widget.upcast_ref::<gtk::Widget>();
        if widget.is_mapped() {
            enter(widget);
        }
        widget.connect_map(enter);
        let weak = Rc::downgrade(&self.0);
        widget.connect_unmap(move |widget| {
            if let Some(theater) = weak.upgrade().map(Theater) {
                theater.leave(widget);
            }
        });
    }

    /// Asks for a frame while there is a theater.
    fn requests(&self) -> impl Fn() + 'static {
        let weak = Rc::downgrade(&self.0);
        move || {
            if let Some(theater) = weak.upgrade().map(Theater) {
                theater.request();
            }
        }
    }

    /// Asks for a frame when whether emotes move may have changed, until
    /// `widget` is destroyed.
    fn watch_motion(&self, widget: &impl IsA<gtk::Widget>) {
        still::watch(widget, self.requests());
        let request = self.requests();
        self.0.settings.watch(widget, move |_| request());
    }

    fn leave(&self, widget: &gtk::Widget) {
        let gone: Vec<Surface> = {
            let mut surfaces = self.0.surfaces.borrow_mut();
            surfaces.extract_if(.., |s| s.widget == *widget).collect()
        };
        drop(gone);
        let next = self.0.next.take();
        match next {
            Next::Tick(ticking, id) if ticking == *widget => {
                id.remove();
                self.request();
            }
            next => {
                self.0.next.replace(next);
            }
        }
    }

    /// Asks for a frame: what's on the screen changed.
    pub fn request(&self) {
        if matches!(*self.0.next.borrow(), Next::Tick(..)) {
            return;
        }
        if let Next::Timer(timer) = self.0.next.take() {
            timer.remove();
        }
        let widget = self.0.surfaces.borrow().first().map(|s| s.widget.clone());
        let Some(widget) = widget else {
            return self.set_late(false);
        };
        self.set_late(true);
        let weak = Rc::downgrade(&self.0);
        let id = widget.add_tick_callback(move |_, clock| match weak.upgrade().map(Theater) {
            Some(theater) => theater.tick(clock.frame_time()),
            None => glib::ControlFlow::Break,
        });
        self.0.next.replace(Next::Tick(widget, id));
    }

    fn set_late(&self, late: bool) {
        self.0.late.set(late);
        still::set_busy(late);
    }

    fn tick(&self, now: i64) -> glib::ControlFlow {
        let now = now.max(self.0.now.get());
        self.0.now.set(now);
        let now = Duration::from_micros(now);
        self.frame(now);
        let change = self.0.stage.borrow().next_change(now);
        let wait = match change {
            Some(at) if at - now < SOON => return glib::ControlFlow::Continue,
            Some(at) => (at - now).to_std(),
            None => None,
        };
        let next = wait.map_or(Next::Rest, |wait| {
            let weak = Rc::downgrade(&self.0);
            Next::Timer(glib::timeout_add_local_once(wait, move || {
                if let Some(theater) = weak.upgrade().map(Theater) {
                    // It has run: there's nothing to remove.
                    theater.0.next.take();
                    theater.request();
                }
            }))
        });
        self.0.next.replace(next);
        glib::ControlFlow::Break
    }

    fn frame(&self, now: Duration) {
        let inner = &self.0;
        inner.frames.set(inner.frames.get() + 1);
        let surfaces: Vec<(gtk::Widget, Views)> = {
            let surfaces = inner.surfaces.borrow();
            let each = surfaces.iter().map(|s| (s.widget.clone(), s.views.clone()));
            each.collect()
        };
        let shown: Vec<(gtk::Widget, Vec<ViewId>)> = surfaces
            .into_iter()
            .map(|(w, views)| (w, views()))
            .collect();
        let views: Vec<ViewId> = shown.iter().flat_map(|(_, v)| v.iter().copied()).collect();
        if views.is_empty() && inner.layers.borrow().is_empty() {
            return self.set_late(false);
        }
        let scale = shown
            .iter()
            .filter_map(|(w, _)| Some(w.native()?.surface()?.scale()))
            .fold(1.0, f64::max);
        #[allow(clippy::cast_possible_truncation)]
        let scale = scale as f32;
        let rescaled = inner.scale.replace(scale).to_bits() != scale.to_bits();

        let mut worker = inner.worker.borrow_mut();
        let Some(worker) = worker.get_or_insert_with(|| self.spawn()) else {
            return self.set_late(false);
        };
        let frames = worker.frame(
            &mut inner.stage.borrow_mut(),
            now,
            scale,
            &views,
            &mut *inner.glyphs.borrow_mut(),
        );
        self.set_late(frames.iter().any(|f| f.is_late));
        let layers: BTreeMap<ViewId, Vec<Layer>> =
            frames.into_iter().map(|f| (f.view, f.layers)).collect();
        let mut textures = inner.textures.borrow_mut();
        for layer in layers.values().flatten() {
            let texture = &layer.texture;
            textures
                .entry(texture.id())
                .or_insert_with(|| draw::upload(texture));
        }
        let old = inner.layers.replace(layers);
        let layers = inner.layers.borrow();
        for (widget, views) in &shown {
            let same = |view: &ViewId| match (old.get(view), layers.get(view)) {
                (Some(a), Some(b)) => draw::is_same(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
            if rescaled || !views.iter().all(same) {
                widget.queue_draw();
            }
        }
        // Only then are they let go of.
        drop(old);
        for id in inner.stage.borrow_mut().take_freed() {
            textures.remove(&id);
        }
    }

    fn spawn(&self) -> Option<Worker> {
        let (wake, woken) = async_channel::bounded::<()>(1);
        let worker = Worker::spawn(Some(Box::new(Files)), move || {
            // One that's full has yet to be heard.
            let _ = wake.try_send(());
        });
        let worker = worker
            .inspect_err(|e| tracing::error!("emotes don't show: {e}"))
            .ok()?;
        let weak: Weak<Inner> = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            while woken.recv().await.is_ok() {
                let Some(theater) = weak.upgrade().map(Theater) else {
                    return;
                };
                theater.request();
            }
        });
        Some(worker)
    }

    /// Draws a view with its layout's top left corner at the origin,
    /// `shrink` times its size.
    pub fn draw(&self, view: ViewId, shrink: f64, snapshot: &gtk::Snapshot) {
        if let Some(layers) = self.0.layers.borrow().get(&view) {
            let textures = self.0.textures.borrow();
            draw::layers(layers, &textures, self.0.scale.get(), shrink, snapshot);
        }
    }

    /// Whether a view showed something in the last frame.
    pub fn is_drawn(&self, view: ViewId) -> bool {
        let layers = self.0.layers.borrow();
        layers.get(&view).is_some_and(|l| !l.is_empty())
    }

    /// Whether the pointer is over a view, which plays it.
    pub fn set_hover(&self, view: ViewId, on: bool) {
        self.0.stage.borrow_mut().set_hover(view, on);
        self.request();
    }
}

struct RoomInner {
    theater: Theater,
    id: RoomId,
}

impl Drop for RoomInner {
    fn drop(&mut self) {
        self.theater.0.stage.borrow_mut().close_room(self.id);
    }
}

/// A chat room's emotes. Clones share it, and it closes with the last.
#[derive(Clone)]
pub struct Room(Rc<RoomInner>);

impl Room {
    pub fn theater(&self) -> &Theater {
        &self.0.theater
    }

    /// Takes the room's next bundle, a delta or a whole one. What shows may
    /// change its size.
    pub fn apply(&self, bundle: AssetBundle) {
        let theater = &self.0.theater;
        theater.0.stage.borrow_mut().apply(self.0.id, bundle);
        theater.request();
    }

    /// Puts a line's emotes on the stage, whose animations start now.
    pub fn show(&self, pieces: &[Piece], show: Show) -> Shown {
        let inner = &self.0.theater.0;
        let now = inner.now.get().max(glib::monotonic_time());
        let mut stage = inner.stage.borrow_mut();
        let line = stage.show(Duration::from_micros(now), self.0.id, pieces, show);
        inner.lines.set(inner.lines.get() + 1);
        Shown {
            room: self.clone(),
            line,
        }
    }

    /// The size in pixels of each piece that is an emote the room has.
    pub fn measure(&self, pieces: &[Piece], show: Show) -> Vec<Option<(f32, f32)>> {
        let shown = self.show(pieces, show);
        let stage = self.0.theater.0.stage.borrow();
        let size = |view: &Option<ViewId>| stage.layout((*view)?).map(|l| (l.width, l.height));
        shown.line.views.iter().map(size).collect()
    }
}

/// A line of emotes on the stage, which it leaves when this is dropped.
pub struct Shown {
    room: Room,
    line: Line,
}

impl Shown {
    /// For each piece, if it's an emote.
    pub fn views(&self) -> &[Option<ViewId>] {
        &self.line.views
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        let inner = &self.room.0.theater.0;
        inner.stage.borrow_mut().hide(self.line.id);
        inner.lines.set(inner.lines.get().saturating_sub(1));
    }
}
