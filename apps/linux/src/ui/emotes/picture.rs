// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A widget that shows one emote.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::{Cell, OnceCell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use strims_emote_stage::Piece;

use super::{Room, Shown};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EmotePicture {
        pub of: OnceCell<(Room, Piece)>,
        pub size: Cell<(i32, i32)>,
        pub shrink: Cell<f64>,
        /// While it's mapped.
        pub shown: RefCell<Option<Shown>>,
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
            if let Some((room, piece)) = self.of.get() {
                let show = room.theater().show(true);
                let shown = room.show(std::slice::from_ref(piece), show);
                self.shown.replace(Some(shown));
            }
            self.parent_map();
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.shown.take();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let shown = self.shown.borrow();
            let view = shown.as_ref().and_then(|s| *s.views().first()?);
            if let (Some((room, _)), Some(view)) = (self.of.get(), view) {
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
            let shown = picture.as_ref().map(|p| p.imp().shown.borrow());
            let views = shown.iter().filter_map(|s| s.as_ref());
            views.flat_map(|s| s.views()).flatten().copied().collect()
        });
        Some(picture)
    }

    /// Whether it shows something.
    pub fn is_drawn(&self) -> bool {
        let shown = self.imp().shown.borrow();
        let view = shown.as_ref().and_then(|s| *s.views().first()?);
        let room = self.imp().of.get();
        room.zip(view)
            .is_some_and(|((room, _), view)| room.theater().is_drawn(view))
    }
}
