// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! How the player's page shares its height between the picture and what is
//! playing: the picture at its own shape with the text under it, or the
//! picture over the whole page with the text scrolled in from below.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    pub struct PageLayout {
        pub full: Cell<bool>,
        /// The picture's width over its height.
        pub aspect: Cell<f64>,
        /// How far the text is scrolled in.
        pub offset: Cell<i32>,
        /// How far it can be.
        pub most: Cell<i32>,
        pub meta: glib::WeakRef<gtk::Widget>,
    }

    impl Default for PageLayout {
        fn default() -> Self {
            PageLayout {
                full: Cell::new(false),
                aspect: Cell::new(16.0 / 9.0),
                offset: Cell::new(0),
                most: Cell::new(0),
                meta: glib::WeakRef::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PageLayout {
        const NAME: &'static str = "StrimsPlayerPageLayout";
        type Type = super::PageLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for PageLayout {}

    fn children(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> {
        std::iter::successors(widget.first_child(), WidgetExt::next_sibling)
            .filter(WidgetExt::should_layout)
    }

    impl LayoutManagerImpl for PageLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let sizes = children(widget).map(|c| c.measure(orientation, for_size));
            let (min, natural) = sizes.fold((0, 0), |(min, natural), (m, n, ..)| {
                if orientation == gtk::Orientation::Horizontal {
                    (min.max(m), natural.max(n))
                } else {
                    (min + m, natural + n)
                }
            });
            (min, natural, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let meta = self.meta.upgrade().filter(WidgetExt::should_layout);
            let below = meta
                .as_ref()
                .map_or(0, |m| m.measure(gtk::Orientation::Vertical, width).1);
            self.most.set(if self.full.get() { below } else { 0 });
            self.offset.set(self.offset.get().clamp(0, self.most.get()));
            #[allow(clippy::cast_possible_truncation)]
            let shaped = (f64::from(width) / self.aspect.get()).ceil() as i32;
            let (picture, top) = if meta.is_none() || self.full.get() {
                (height, -self.offset.get())
            } else {
                (shaped.min(height - below).max(0), 0)
            };
            for child in children(widget) {
                let is_meta = Some(&child) == meta.as_ref();
                let (y, h) = if is_meta {
                    (top + picture, below)
                } else {
                    (top, picture)
                };
                let h = h.max(child.measure(gtk::Orientation::Vertical, width).0);
                child.size_allocate(&gtk::Allocation::new(0, y, width, h), -1);
            }
        }
    }
}

glib::wrapper! {
    pub struct PageLayout(ObjectSubclass<imp::PageLayout>)
        @extends gtk::LayoutManager;
}

impl PageLayout {
    /// The layout of a page whose text is `meta`.
    pub fn new(meta: &impl IsA<gtk::Widget>) -> PageLayout {
        let layout: PageLayout = glib::Object::new();
        layout.imp().meta.set(Some(meta.upcast_ref()));
        layout
    }

    pub fn is_full(&self) -> bool {
        self.imp().full.get()
    }

    /// Gives the picture the whole page, or its own shape.
    pub fn set_full(&self, full: bool) {
        self.imp().full.set(full);
        self.imp().offset.set(0);
        self.layout_changed();
    }

    pub fn set_aspect(&self, aspect: f64) {
        if aspect.is_finite() && aspect > 0.0 && self.imp().aspect.replace(aspect) != aspect {
            self.layout_changed();
        }
    }

    /// Scrolls the text in by `by` pixels more; false once it can't.
    pub fn scroll(&self, by: i32) -> bool {
        let imp = self.imp();
        let to = imp.offset.get().saturating_add(by).clamp(0, imp.most.get());
        let moved = imp.offset.replace(to) != to;
        if moved {
            self.layout_changed();
        }
        moved
    }
}
