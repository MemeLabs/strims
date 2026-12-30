// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

pub const TESTS: &[Test] = &[(
    "landing_asks_for_what_was_typed",
    landing_asks_for_what_was_typed,
)];

fn landing_asks_for_what_was_typed(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder().application(app).build();
    let landing = Landing::new();
    window.set_content(Some(landing.widget()));
    let asked = Rc::new(RefCell::new(Vec::new()));
    landing.on_request({
        let asked = asked.clone();
        move |r| asked.borrow_mut().push(r)
    });
    landing.show_page("login");
    window.present();
    entry(&window, "Profile name").set_text("slug");
    get::<adw::PasswordEntryRow>(&window, "password", |_| true).set_text("hunter22");
    click(&window, "Log In");
    pump();
    let asked = asked.borrow();
    let [Request::SignIn { address, request }] = asked.as_slice() else {
        panic!("{} requests", asked.len());
    };
    assert!(address.is_empty());
    assert!(matches!(
        &request.credentials,
        Some(Credentials::Password(Password { name, password, .. }))
            if name == "slug" && password == "hunter22"
    ));
    window.destroy();
}
