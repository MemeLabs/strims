// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A widget that shows one emote, which is on the stage while it's in view.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::{Cell, OnceCell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use strims_emote_stage::{Piece, Show, ViewId};

use super::{Room, Shown, Theater};

/// How far out of view an emote is made ready, in pixels.
const MARGIN: f32 = 100.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EmotePicture {
        pub of: OnceCell<(Room, Piece)>,
        pub size: Cell<(i32, i32)>,
        pub shrink: Cell<f64>,
        /// While it's in view.
        pub shown: RefCell<Option<(Show, Shown)>>,
        /// What it scrolls with, while it's mapped.
        pub scroll: RefCell<Option<(gtk::Adjustment, [glib::SignalHandlerId; 2])>>,
    }

    impl EmotePicture {
        fn is_in_view(&self) -> bool {
            let widget = self.obj();
            if !widget.is_mapped() || widget.width() == 0 {
                return false;
            }
            let Some(scroll) = widget.ancestor(gtk::ScrolledWindow::static_type()) else {
                return true;
            };
            let bounds = widget.compute_bounds(&scroll);
            #[allow(clippy::cast_precision_loss)]
            let end = scroll.height() as f32 + MARGIN;
            bounds.is_some_and(|b| b.y() < end && b.y() + b.height() > -MARGIN)
        }

        /// Goes on the stage or leaves it, as it's in view or not.
        pub fn views(&self) -> Vec<ViewId> {
            let Some((room, piece)) = self.of.get().filter(|_| self.is_in_view()) else {
                self.shown.take();
                return Vec::new();
            };
            let show = room.theater().show(true);
            if self.shown.borrow().as_ref().is_none_or(|(s, _)| *s != show) {
                let shown = room.show(std::slice::from_ref(piece), show);
                self.shown.replace(Some((show, shown)));
            }
            self.view().into_iter().collect()
        }

        pub fn view(&self) -> Option<ViewId> {
            let shown = self.shown.borrow();
            shown.as_ref().and_then(|(_, s)| *s.views().first()?)
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EmotePicture {
        const NAME: &'static str = "StrimsEmotePicture";
        type Type = super::EmotePicture;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for EmotePicture {}

    impl WidgetImpl for EmotePicture {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let (width, height) = self.size.get();
            let side = if orientation == gtk::Orientation::Horizontal {
                width
            } else {
                height
            };
            (side, side, -1, -1)
        }

        fn map(&self) {
            self.parent_map();
            let scroll = self.obj().ancestor(gtk::ScrolledWindow::static_type());
            let scroll = scroll.and_downcast::<gtk::ScrolledWindow>();
            if let Some(((room, _), scroll)) = self.of.get().zip(scroll) {
                let at = scroll.vadjustment();
                let (moved, changed) = (room.theater().requests(), room.theater().requests());
                let ids = [
                    at.connect_value_changed(move |_| moved()),
                    at.connect_changed(move |_| changed()),
                ];
                self.scroll.replace(Some((at, ids)));
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some((room, _)) = self.of.get() {
                room.theater().request();
            }
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.shown.take();
            if let Some((at, ids)) = self.scroll.take() {
                ids.into_iter().for_each(|id| at.disconnect(id));
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(((room, _), view)) = self.of.get().zip(self.view()) {
                room.theater().draw(view, self.shrink.get(), snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct EmotePicture(ObjectSubclass<imp::EmotePicture>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl EmotePicture {
    /// The size an emote of `room`'s has within `most`, and how much smaller
    /// than it is that is. None if the room has no such emote.
    pub fn fit(room: &Room, name: &str, most: (i32, i32)) -> Option<((i32, i32), f64)> {
        let sizes = room.measure(&[Piece::emote(name, &[])], room.theater().show(true));
        let (w, h) = sizes.into_iter().next()??;
        let (w, h) = (f64::from(w), f64::from(h));
        let within = |most: i32, side: f64| f64::from(most) / side.max(1.0);
        let shrink = within(most.0, w).min(within(most.1, h)).min(1.0);
        #[allow(clippy::cast_possible_truncation)]
        let size = ((w * shrink).ceil() as i32, (h * shrink).ceil() as i32);
        Some((size, shrink))
    }

    /// An emote of `room`'s, `most` wide and high at most.
    pub fn new(room: &Room, name: &str, most: (i32, i32)) -> Option<EmotePicture> {
        let (size, shrink) = EmotePicture::fit(room, name, most)?;
        let picture: EmotePicture = glib::Object::builder()
            .property("halign", gtk::Align::Center)
            .property("valign", gtk::Align::Center)
            .build();
        let imp = picture.imp();
        // It's new: nothing set it before.
        let _ = imp.of.set((room.clone(), Piece::emote(name, &[])));
        imp.size.set(size);
        imp.shrink.set(shrink);
        let weak = picture.downgrade();
        room.theater().add(&picture, move || {
            let picture = weak.upgrade();
            picture.map(|p| p.imp().views()).unwrap_or_default()
        });
        room.theater().watch_motion(&picture);
        Some(picture)
    }

    pub fn theater(&self) -> Option<&Theater> {
        self.imp().of.get().map(|(room, _)| room.theater())
    }

    /// Whether it shows something.
    pub fn is_drawn(&self) -> bool {
        let room = self.imp().of.get();
        room.zip(self.imp().view())
            .is_some_and(|((room, _), view)| room.theater().is_drawn(view))
    }
}
