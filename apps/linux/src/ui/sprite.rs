// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A paintable that plays a sprite sheet: an animated emote.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib};
use strims_proto::chat::v1::emote_effect::SpriteAnimation;

/// The most frames a sheet has, whatever its server says.
const MAX_FRAMES: u32 = 1024;
/// The shortest a frame shows.
const MIN_FRAME: Duration = Duration::from_millis(16);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sprite {
        pub frames: RefCell<Vec<gdk::Texture>>,
        pub size: Cell<(i32, i32)>,
        pub frame: Cell<usize>,
        /// Frames shown since it last started.
        pub shown: Cell<u32>,
        /// Frames to show before it rests; `None` plays on.
        pub total: Cell<Option<u32>>,
        pub alternate: Cell<bool>,
        pub interval: Cell<Duration>,
        pub timer: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sprite {
        const NAME: &'static str = "StrimsSprite";
        type Type = super::Sprite;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Sprite {
        fn dispose(&self) {
            if let Some(timer) = self.timer.take() {
                timer.remove();
            }
        }
    }

    impl PaintableImpl for Sprite {
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::STATIC_SIZE
        }

        fn intrinsic_width(&self) -> i32 {
            self.size.get().0
        }

        fn intrinsic_height(&self) -> i32 {
            self.size.get().1
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if let Some(frame) = self.frames.borrow().get(self.frame.get()) {
                frame.snapshot(snapshot, width, height);
            }
        }
    }
}

glib::wrapper! {
    pub struct Sprite(ObjectSubclass<imp::Sprite>) @implements gdk::Paintable;
}

impl Sprite {
    /// `sheet`'s frames, left to right, `scale` of its pixels to one. An
    /// `animation` of `None` is a still picture.
    pub fn new(
        sheet: &Pixbuf,
        scale: i32,
        animation: Option<&SpriteAnimation>,
        forever: bool,
    ) -> Sprite {
        let count = animation.map_or(1, |a| a.frame_count.clamp(1, MAX_FRAMES));
        let columns = i32::try_from(count).unwrap_or(1).min(sheet.width().max(1));
        let (width, height) = (sheet.width() / columns, sheet.height());
        let frames: Vec<gdk::Texture> = (0..columns)
            .map(|i| gdk::Texture::for_pixbuf(&sheet.new_subpixbuf(i * width, 0, width, height)))
            .collect();
        let sprite: Sprite = glib::Object::new();
        let imp = sprite.imp();
        let scale = scale.max(1);
        imp.size
            .set(((width / scale).max(1), (height / scale).max(1)));
        if let Some(a) = animation {
            let count = u32::try_from(frames.len()).unwrap_or(1).max(1);
            let interval = Duration::from_millis(u64::from(a.duration_ms / count));
            imp.interval.set(interval.max(MIN_FRAME));
            imp.alternate.set(a.alternate_direction);
            imp.total.set((!(forever || a.loop_forever)).then(|| {
                a.iteration_count
                    .max(1)
                    .saturating_mul(count)
                    .saturating_add(a.end_on_frame)
            }));
        }
        imp.frames.replace(frames);
        sprite
    }

    /// Plays from the first frame, if it is animated and the desktop's
    /// animations are on.
    pub fn play(&self) {
        let imp = self.imp();
        let animations = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        if imp.frames.borrow().len() < 2 || !animations {
            return;
        }
        imp.shown.set(0);
        if imp.timer.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let timer = glib::timeout_add_local(imp.interval.get(), move || {
            let Some(sprite) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            sprite.advance()
        });
        imp.timer.replace(Some(timer));
    }

    fn advance(&self) -> glib::ControlFlow {
        let imp = self.imp();
        let shown = imp.shown.get().wrapping_add(1);
        imp.shown.set(shown);
        let count = imp.frames.borrow().len().max(1);
        let (round, at) = (shown as usize / count, shown as usize % count);
        let back = imp.alternate.get() && round % 2 == 1;
        imp.frame.set(if back { count - 1 - at } else { at });
        self.invalidate_contents();
        if imp.total.get().is_some_and(|t| shown >= t) {
            imp.timer.take();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    }
}
