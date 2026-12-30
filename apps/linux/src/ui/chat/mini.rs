// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The mini chats: threads along the bottom of the window's content.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib};

use super::Thread;
use crate::ui;

const SIZE: (i32, i32) = (330, 300);
const MINIMIZED: (i32, i32) = (200, 32);
/// The most space between two.
const GAP: i32 = 6;
/// Longer than the chat takes to slide.
const SETTLED: Duration = Duration::from_millis(400);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Row {
        /// They start from the left edge, the oldest first.
        pub from_left: Cell<bool>,
        pub width: RefCell<Option<Box<dyn Fn(i32)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "StrimsMiniChatRow";
        type Type = super::Row;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Row {}

    // The chats have the size they ask for, whatever is in them.
    impl LayoutManagerImpl for Row {
        /// Any width will do: those without room leave.
        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            _for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let size = match orientation {
                gtk::Orientation::Vertical => super::children(widget)
                    .map(|c| c.preferred_size().0.height())
                    .max()
                    .unwrap_or(0),
                _ => 0,
            };
            (size.min(MINIMIZED.1), size, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            if let Some(f) = &*self.width.borrow() {
                f(width);
            }
            // The oldest are the nearest to the chat.
            let mut chats: Vec<_> = super::children(widget)
                .map(|c| (c.preferred_size().0, c))
                .collect();
            chats.reverse();
            let used: i32 = chats.iter().map(|(s, _)| s.width()).sum();
            let count = i32::try_from(chats.len()).unwrap_or(1).max(1);
            let gap = ((width - used) / count).clamp(0, GAP);
            let mut at = 0;
            for (size, chat) in chats {
                let (w, h) = (size.width(), size.height());
                at += gap;
                let x = if self.from_left.get() {
                    at
                } else {
                    width - at - w
                };
                chat.size_allocate(&gdk::Rectangle::new(x, height - h, w, h), -1);
                at += w;
            }
        }
    }
}

mod place {
    use super::*;

    #[derive(Default)]
    pub struct Place;

    #[glib::object_subclass]
    impl ObjectSubclass for Place {
        const NAME: &'static str = "StrimsMiniChatPlace";
        type Type = super::Place;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Place {}

    impl WidgetImpl for Place {
        /// Presses beside the chats go to what is under the bar.
        fn contains(&self, _x: f64, _y: f64) -> bool {
            false
        }
    }

    impl BoxImpl for Place {}
}

glib::wrapper! {
    pub struct Place(ObjectSubclass<place::Place>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>) @extends gtk::LayoutManager;
}

fn children(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(widget.first_child(), WidgetExt::next_sibling)
        .filter(WidgetExt::should_layout)
}

/// The mini chats' place, the newest the furthest from the chat.
pub struct Bar {
    root: gtk::Box,
    row: Row,
    /// Hiding the bar leaves its chats.
    kept: Rc<Cell<bool>>,
}

impl Bar {
    pub fn new() -> Bar {
        let root: gtk::Box = glib::Object::new::<Place>().upcast();
        root.set_overflow(gtk::Overflow::Hidden);
        let row: Row = glib::Object::new();
        root.set_layout_manager(Some(row.clone()));
        Bar {
            root,
            row,
            kept: Rc::default(),
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn add(&self, chat: &MiniChat) {
        self.root.prepend(&chat.0.root);
    }

    pub fn remove(&self, chat: &MiniChat) {
        self.root.remove(&chat.0.root);
    }

    pub fn set_chat_left(&self, left: bool) {
        self.row.imp().from_left.set(left);
        self.root.queue_allocate();
    }

    /// While `kept` a hidden bar has the room it had.
    pub fn set_kept(&self, kept: bool) {
        self.kept.set(kept);
        if let Some(f) = self.row.imp().width.borrow().as_ref().filter(|_| !kept)
            && !self.root.is_mapped()
        {
            f(0);
        }
    }

    /// Calls `f` as the number of mini chats there is room for changes:
    /// none while the bar is hidden, unless it is kept.
    pub fn on_capacity(&self, f: impl Fn(usize) + 'static) {
        let last = Rc::new(Cell::new(0));
        let told = Rc::new(Cell::new(0));
        let f = Rc::new(f);
        let measured = Rc::new(move |width: i32| {
            let capacity = usize::try_from(width / SIZE.0).unwrap_or(0);
            if last.replace(capacity) != capacity {
                let tell = {
                    let (f, last, told) = (f.clone(), last.clone(), told.clone());
                    move || {
                        if last.get() == capacity && told.replace(capacity) != capacity {
                            f(capacity);
                        }
                    }
                };
                if (1..told.get()).contains(&capacity) {
                    // It is narrower for a moment as the chat slides away.
                    glib::timeout_add_local_once(SETTLED, tell);
                } else {
                    // Widgets can't move while they are placed.
                    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                        tell();
                        glib::ControlFlow::Break
                    });
                }
            }
        });
        self.root.connect_map({
            let measured = measured.clone();
            move |root| {
                // Without a width it is yet to be placed, which says.
                if root.width() > 0 {
                    measured(root.width());
                }
            }
        });
        self.root.connect_unmap({
            let (measured, kept) = (measured.clone(), self.kept.clone());
            move |root| {
                // One shown again at once never went.
                let (root, measured, kept) = (root.downgrade(), measured.clone(), kept.clone());
                glib::idle_add_local_once(move || {
                    if !kept.get() && !root.upgrade().is_some_and(|r| r.is_mapped()) {
                        measured(0);
                    }
                });
            }
        });
        let width = &self.row.imp().width;
        width.replace(Some(Box::new(move |width| measured(width))));
    }
}

/// What a mini chat's buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Return,
    Close,
}

/// A thread in a frame of its own. Clones share it.
#[derive(Clone)]
pub struct MiniChat(Rc<Inner>);

struct Inner {
    root: gtk::Box,
    toggle: gtk::Button,
    title: gtk::Label,
    thread: Thread,
    minimized: Cell<bool>,
}

impl MiniChat {
    /// Takes the thread's widget, which has no parent.
    pub fn new(thread: &Thread, ask: impl Fn(Ask) + 'static) -> MiniChat {
        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .build();
        let toggle = gtk::Button::builder()
            .child(&title)
            .hexpand(true)
            .css_classes(["flat", "title"])
            .build();
        let ask = Rc::new(ask);
        let button = |icon: &str, label: &str, what: Ask| {
            let button = ui::icon_button(icon, label);
            let ask = ask.clone();
            button.connect_clicked(move |_| {
                // It takes the button's own chat apart.
                let ask = ask.clone();
                glib::idle_add_local_once(move || ask(what));
            });
            button
        };
        let header = gtk::Box::builder().css_classes(["mini-header"]).build();
        header.append(&toggle);
        header.append(&button(
            "sidebar-show-right-symbolic",
            "Return to the chat pane",
            Ask::Return,
        ));
        header.append(&button("window-close-symbolic", "Close", Ask::Close));
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["chat", "mini-chat"])
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        root.append(&header);
        root.append(thread.widget());
        let chat = MiniChat(Rc::new(Inner {
            root,
            toggle,
            title,
            thread: thread.clone(),
            minimized: Cell::new(false),
        }));
        let weak = Rc::downgrade(&chat.0);
        chat.0.toggle.connect_clicked(move |_| {
            if let Some(chat) = weak.upgrade().map(MiniChat) {
                chat.set_minimized(!chat.0.minimized.get());
            }
        });
        chat.set_minimized(false);
        chat
    }

    pub fn thread(&self) -> &Thread {
        &self.0.thread
    }

    pub fn set_minimized(&self, minimized: bool) {
        let inner = &self.0;
        inner.minimized.set(minimized);
        let (width, height) = if minimized { MINIMIZED } else { SIZE };
        inner.root.set_size_request(width, height);
        inner.thread.widget().set_visible(!minimized);
        inner.thread.set_shown(!minimized);
        inner
            .toggle
            .update_state(&[gtk::accessible::State::Expanded(Some(!minimized))]);
        self.draw_title();
    }

    pub fn draw_title(&self) {
        let label = self.0.thread.label();
        let title = match self.0.thread.unread() {
            0 => label,
            n => format!("{label} ({n})"),
        };
        self.0.title.set_label(&title);
        let named = [gtk::accessible::Property::Label(&title)];
        self.0.root.update_property(&named);
        self.0.toggle.set_tooltip_text(Some(&title));
    }

    /// Lets go of the thread's widget.
    pub fn release(&self) {
        let widget = self.0.thread.widget();
        widget.set_visible(true);
        self.0.root.remove(widget);
    }
}
