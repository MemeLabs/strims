// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Signing in.

use super::*;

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
    story("Landing/Error", (800, 700), |w, _| {
        let request = Request::SignIn {
            address: String::new(),
            request: Default::default(),
        };
        landing(w).fail(&request, &ApiError::new("the password is wrong"));
        nothing()
    }),
];
