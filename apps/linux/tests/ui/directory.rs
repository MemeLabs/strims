// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

pub const TESTS: &[Test] = &[("search_filters_the_directory", search_filters_the_directory)];

fn search_filters_the_directory(app: &adw::Application) {
    let window = story(app, "Layout/Directory");
    let shown = |title: &str| {
        find::<gtk::Label>(&window, &|l| l.label() == title && l.is_mapped()).is_some()
    };
    until("streams", || {
        (shown("Ferret cam") && shown("Cooking dumplings")).then_some(())
    });
    let search = get::<gtk::SearchEntry>(&window, "search", |_| true);
    search.set_text("ferret");
    until("one is left", || {
        (shown("Ferret cam") && !shown("Cooking dumplings")).then_some(())
    });
    search.set_text("");
    until("all are back", || shown("Cooking dumplings").then_some(()));
    window.destroy();
}
