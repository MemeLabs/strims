// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Signing in.

use super::*;
use crate::ui::scan;

/// Sets the entries whose titles start so.
fn fill(root: &adw::ToastOverlay, texts: &[(&str, &str)]) {
    let login = find::<gtk::Stack>(root, &|_| true).and_then(|s| s.child_by_name("login"));
    for (title, text) in texts {
        let entry = login
            .as_ref()
            .and_then(|l| find::<adw::EntryRow>(l, &|e| e.title().starts_with(title)));
        if let Some(entry) = entry {
            entry.set_text(text);
        }
    }
}

/// Opens the login's advanced options.
fn open(root: &adw::ToastOverlay) {
    let login = find::<gtk::Stack>(root, &|_| true).and_then(|s| s.child_by_name("login"));
    if let Some(row) = login.and_then(|l| find::<adw::ExpanderRow>(&l, &|_| true)) {
        row.set_expanded(true);
    }
}

pub const STORIES: &[Story] = &[
    story("Landing/Profiles", (800, 700), |w, _| {
        landing(w).set_profiles(&profiles());
        nothing()
    }),
    story("Landing/Log In", (800, 700), |w, _| {
        landing(w).show_page("login");
        nothing()
    }),
    story("Landing/Sign Up", (800, 700), |w, _| {
        landing(w).set_profiles(&[]);
        nothing()
    }),
    story("Landing/Narrow", (360, 600), |w, _| {
        landing(w).show_page("login");
        open(w);
        nothing()
    }),
    story("Landing/Error", (800, 700), |w, _| {
        let request = Request::SignIn {
            address: String::new(),
            request: Default::default(),
        };
        landing(w).fail(&request, &ApiError::new("the password is wrong"));
        nothing()
    }),
    story("Landing/Fields", (800, 800), |w, _| {
        landing(w).show_page("login");
        fill(w, &[("Profile name", "not ok"), ("Server", "strims.gg")]);
        let w = w.clone();
        Box::new(move || {
            let button = find::<gtk::Button>(&w, &|b| b.label().as_deref() == Some("Log In"));
            if let Some(button) = button {
                button.emit_clicked();
            }
        })
    }),
    story("Landing/Pairing", (800, 800), |w, _| {
        landing(w).show_page("login");
        let token = fixtures::pairing_token("night_owl");
        fill(w, &[("Profile name", "slug"), ("Pairing token", &token)]);
        open(w);
        nothing()
    }),
    story("Landing/No Camera", (800, 800), |w, _| {
        landing(w).show_page("login");
        let w = w.clone();
        Box::new(move || scan::show(&w, Vec::new(), |_| Ok(())))
    }),
];
