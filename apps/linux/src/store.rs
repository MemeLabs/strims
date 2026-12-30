// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! State the views watch.

use std::cell::{Cell, Ref, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

type Watcher = Rc<dyn Fn()>;

struct Inner<T> {
    value: RefCell<T>,
    watchers: RefCell<Vec<(u64, Watcher)>>,
    next: Cell<u64>,
}

/// A value on the main thread, and callbacks for when it changes. Clones
/// share it.
pub struct Store<T>(Rc<Inner<T>>);

impl<T> Clone for Store<T> {
    fn clone(&self) -> Self {
        Store(self.0.clone())
    }
}

impl<T: Default + 'static> Default for Store<T> {
    fn default() -> Self {
        Store::new(T::default())
    }
}

impl<T: 'static> Store<T> {
    pub fn new(value: T) -> Store<T> {
        Store(Rc::new(Inner {
            value: RefCell::new(value),
            watchers: RefCell::default(),
            next: Cell::new(0),
        }))
    }

    pub fn get(&self) -> Ref<'_, T> {
        self.0.value.borrow()
    }

    /// Changes the value, then calls the watchers.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let res = f(&mut self.0.value.borrow_mut());
        let watchers: Vec<Watcher> = self
            .0
            .watchers
            .borrow()
            .iter()
            .map(|(_, w)| w.clone())
            .collect();
        for w in watchers {
            w();
        }
        res
    }

    /// Calls `f` now, and after each change until `widget` is destroyed.
    pub fn watch(&self, widget: &impl IsA<gtk::Widget>, f: impl Fn(&T) + 'static) {
        f(&self.get());
        let id = self.0.next.replace(self.0.next.get() + 1);
        let inner = Rc::downgrade(&self.0);
        let watcher: Watcher = Rc::new(move || {
            if let Some(inner) = inner.upgrade() {
                f(&inner.value.borrow());
            }
        });
        self.0.watchers.borrow_mut().push((id, watcher));
        let inner = Rc::downgrade(&self.0);
        widget.connect_destroy(move |_| {
            if let Some(inner) = inner.upgrade() {
                // Dropped after the borrow: what it holds may be the last of
                // a widget with a watch of its own.
                let gone = {
                    let mut watchers = inner.watchers.borrow_mut();
                    let at = watchers.iter().position(|(i, _)| *i == id);
                    at.map(|at| watchers.remove(at))
                };
                drop(gone);
            }
        });
    }
}
