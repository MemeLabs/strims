// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The app's window: the landing page, or a signed-in session.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::auth::v1::auth_frontend_methods::{SignIn, SignUp};
use strims_proto::auth::v1::{LinkedProfile, SignInResponse, SignUpResponse};
use strims_proto::profile::v1::Profile;

use super::landing::{Landing, Request};
use super::shell::Shell;
use super::{Ctx, Go};
use crate::api::{Api, ApiError};
use crate::logins::Logins;
use crate::node::{Node, Server};
use crate::prefs::{Prefs, Scheme};
use crate::store::Store;

/// The window. Clones share it.
#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    landing: Landing,
    node: Rc<Node>,
    logins: RefCell<Logins>,
    prefs: Store<Prefs>,
    shell: RefCell<Option<Shell>>,
}

/// The settings pages a menu opens.
const SETTINGS: [&str; 3] = ["profile", "network-create", "network-join"];

impl Window {
    pub fn new(app: &adw::Application, node: Rc<Node>, logins: Logins, prefs: Prefs) -> Window {
        let landing = Landing::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(landing.widget()));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Strims")
            .default_width(1372)
            .default_height(900)
            .width_request(360)
            .height_request(300)
            .content(&toasts)
            .build();
        landing.set_profiles(logins.profiles());
        let window = Window(Rc::new(Inner {
            window,
            toasts,
            landing,
            node,
            logins: RefCell::new(logins),
            prefs: Store::new(prefs),
            shell: RefCell::default(),
        }));
        let inner = &window.0;
        inner.prefs.watch(&inner.window, |p| {
            adw::StyleManager::default().set_color_scheme(match p.scheme {
                Scheme::System => adw::ColorScheme::Default,
                Scheme::Light => adw::ColorScheme::ForceLight,
                Scheme::Dark => adw::ColorScheme::ForceDark,
            });
        });
        let weak = Rc::downgrade(inner);
        inner.landing.on_request(move |request| {
            if let Some(inner) = weak.upgrade() {
                Window(inner).request(request);
            }
        });
        window.add_actions(app);
        // Its callbacks hold it weakly; it lasts as long as what they are on.
        let own = Cell::new(Some(window.clone()));
        window.0.window.connect_destroy(move |_| drop(own.take()));
        window
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.0.window
    }

    fn request(&self, request: Request) {
        if let Request::Forget(id) = request {
            let mut logins = self.0.logins.borrow_mut();
            if let Err(e) = logins.remove(id) {
                tracing::warn!(error = %e, "couldn't forget the profile");
            }
            self.0.landing.set_profiles(logins.profiles());
            return;
        }
        self.0.landing.set_loading();
        let window = self.clone();
        glib::spawn_future_local(async move {
            match window.sign_in(request.clone()).await {
                Ok((api, profile)) => window.enter(api, profile),
                Err(e) => window.0.landing.fail(&request, &e),
            }
        });
    }

    async fn sign_in(&self, request: Request) -> Result<(Api, Profile), ApiError> {
        let (Request::SignIn { address, .. } | Request::SignUp { address, .. }) = &request else {
            return Err(ApiError::new("nothing to sign in to"));
        };
        let address = address.clone();
        let api = self.0.node.connect(Server::from_address(&address)).await?;
        let (linked, profile) = match request {
            Request::SignIn { request, .. } => {
                let SignInResponse {
                    linked_profile,
                    profile,
                } = api.call::<SignIn>(request).await?;
                (linked_profile, profile)
            }
            Request::SignUp { request, .. } => {
                let SignUpResponse {
                    linked_profile,
                    profile,
                } = api.call::<SignUp>(request).await?;
                (linked_profile, profile)
            }
            Request::Forget(_) => (None, None),
        };
        self.remember(linked, &address);
        let profile = profile.ok_or_else(|| ApiError::new("the service named no profile"))?;
        Ok((api, profile))
    }

    fn remember(&self, linked: Option<LinkedProfile>, address: &str) {
        let Some(linked) = linked else { return };
        if let Err(e) = self.0.logins.borrow_mut().put(linked, address) {
            tracing::warn!(error = %e, "couldn't keep the login");
        }
    }

    fn enter(&self, api: Api, profile: Profile) {
        let inner = &self.0;
        inner.landing.clear();
        let key = profile.key.map(|k| k.public).unwrap_or_default();
        let ctx = Ctx::new(api, profile.name, key, inner.prefs.clone(), &inner.toasts);
        let shell = Shell::new(&ctx);
        inner.toasts.set_child(Some(shell.widget()));
        inner.shell.replace(Some(shell));
        self.enable(true);
    }

    fn leave(&self) {
        let inner = &self.0;
        let shell = inner.shell.take();
        if let Some(shell) = shell {
            shell.close();
        }
        inner.window.unfullscreen();
        inner.landing.set_profiles(inner.logins.borrow().profiles());
        inner.toasts.set_child(Some(inner.landing.widget()));
        self.enable(false);
    }

    /// The session's actions work while there is one.
    fn enable(&self, on: bool) {
        for name in self.0.window.list_actions() {
            if let Some(action) = self
                .0
                .window
                .lookup_action(&name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(on);
            }
        }
        self.enable_escape();
    }

    fn add_actions(&self, app: &adw::Application) {
        let inner = &self.0;
        let add = |name: &str, keys: &[&str], f: fn(&Window, &Shell)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(inner);
            action.connect_activate(move |_, _| {
                if let Some(window) = weak.upgrade().map(Window) {
                    let shell = window.0.shell.borrow().clone();
                    if let Some(shell) = shell {
                        f(&window, &shell);
                    }
                }
            });
            inner.window.add_action(&action);
            app.set_accels_for_action(&format!("win.{name}"), keys);
        };
        add("log-out", &[], |w, _| {
            // The menu that asked is the session's.
            let w = w.clone();
            glib::idle_add_local_once(move || w.leave());
        });
        add("fullscreen", &["F11"], |w, shell| {
            let on = !w.0.window.is_fullscreen();
            shell.set_fullscreen(on && shell.player().is_open());
            w.0.window.set_fullscreened(on);
        });
        add("leave-fullscreen", &["Escape"], |w, shell| {
            if w.0.window.is_fullscreen() {
                shell.set_fullscreen(false);
                w.0.window.set_fullscreened(false);
            }
        });
        add("toggle-chat", &["<Alt>r"], |_, s| s.toggle_chat());
        add("swap-chat", &["<Alt>y"], |_, s| s.swap_chat());
        add("full-chat", &["<Alt>c"], |_, s| s.toggle_full_chat());
        add("monitor", &[], |_, s| s.show_monitor());
        add("search", &["<Control>f"], |_, s| s.focus_search());
        add("preferences", &["<Control>comma"], |_, s| {
            s.open_settings("profile");
        });
        let settings = gio::SimpleAction::new("settings", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(inner);
        settings.connect_activate(move |_, page| {
            let page = page.and_then(|p| p.str());
            let page = SETTINGS.iter().find(|p| Some(**p) == page);
            if let (Some(inner), Some(page)) = (weak.upgrade(), page) {
                let shell = inner.shell.borrow().clone();
                if let Some(shell) = shell {
                    shell.go(Go::Settings(page));
                }
            }
        });
        inner.window.add_action(&settings);
        self.enable(false);
        // Escape is every other view's while there is nothing to leave.
        let weak = Rc::downgrade(inner);
        inner.window.connect_fullscreened_notify(move |_| {
            if let Some(inner) = weak.upgrade() {
                Window(inner).enable_escape();
            }
        });
    }

    fn enable_escape(&self) {
        let window = &self.0.window;
        if let Some(action) = window
            .lookup_action("leave-fullscreen")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(window.is_fullscreen());
        }
    }
}
