// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The header's search.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use super::Ctx;
use super::directory::Filter;
use crate::store::Store;

type OnQuery = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// The search. Clones share it.
#[derive(Clone)]
pub struct Search {
    entry: gtk::SearchEntry,
    on_query: OnQuery,
}

impl Search {
    pub fn new(_ctx: &Ctx, filter: &Store<Filter>) -> Search {
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Search…")
            .width_request(200)
            .hexpand(true)
            .build();
        let on_query = OnQuery::default();
        entry.connect_search_changed({
            let (filter, on_query) = (filter.clone(), on_query.clone());
            move |entry| {
                let query = entry.text().to_string();
                let f = on_query.borrow().clone();
                if let Some(f) = f.filter(|_| !query.is_empty()) {
                    f();
                }
                filter.update(|f| f.query.clone_from(&query));
            }
        });
        Search { entry, on_query }
    }

    pub fn widget(&self) -> &gtk::SearchEntry {
        &self.entry
    }

    /// Runs `f` as a query that shows in the directory is typed.
    pub fn on_query(&self, f: impl Fn() + 'static) {
        self.on_query.replace(Some(Rc::new(f)));
    }

    pub fn focus(&self) {
        self.entry.grab_focus();
    }
}
