// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

pub const TESTS: &[Test] = &[(
    "a_closed_window_frees_its_views",
    a_closed_window_frees_its_views,
)];

/// Reference cycles would keep a session's streams after it.
fn a_closed_window_frees_its_views(app: &adw::Application) {
    let mut leaks = Vec::new();
    for name in [
        "Chat/Room",
        "Chat/Emotes",
        "Layout/Playing",
        "Settings/Network",
        "Settings/Networks",
        "Settings/Network Peers",
        "Settings/Channel",
        "Settings/Emote",
        "Settings/Autoseed",
    ] {
        let window = story(app, name);
        settle(1000);
        let left = Rc::new(RefCell::new(Vec::new()));
        let watch = |w: Option<gtk::Widget>| {
            if let Some(w) = w {
                let kind = w.type_().name();
                left.borrow_mut().push(kind);
                let left = left.clone();
                w.add_weak_ref_notify_local(move || {
                    let mut left = left.borrow_mut();
                    let at = left.iter().position(|k| *k == kind).unwrap();
                    left.remove(at);
                });
            }
        };
        watch(find::<adw::ToastOverlay>(&window, &|_| true).map(Cast::upcast));
        watch(find::<gtk::TextView>(&window, &|_| true).map(Cast::upcast));
        watch(find::<gtk::SearchEntry>(&window, &|_| true).map(Cast::upcast));
        watch(find::<adw::Dialog>(&window, &|_| true).map(Cast::upcast));
        watch(find::<adw::NavigationView>(&window, &|_| true).map(Cast::upcast));
        window.destroy();
        drop(window);
        settle(1000);
        if !left.borrow().is_empty() {
            leaks.push(format!("{name}: {:?}", left.borrow()));
        }
    }
    assert!(leaks.is_empty(), "leaked: {leaks:#?}");
}
