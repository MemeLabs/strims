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
use crate::links::Link;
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
    /// Where a link that came before there was a session leads.
    pending: RefCell<Option<Go>>,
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
            pending: RefCell::default(),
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

    /// Goes where a link leads, once someone is signed in.
    pub fn open_link(&self, uri: &str) {
        let Some(link) = Link::parse(uri) else {
            let toast = adw::Toast::new("That link doesn't lead anywhere in Strims");
            self.0.toasts.add_toast(toast);
            return;
        };
        let shell = self.0.shell.borrow().clone();
        match shell {
            Some(shell) => shell.go(link.into()),
            None => drop(self.0.pending.replace(Some(link.into()))),
        }
    }

    /// Shows a session.
    pub fn enter(&self, api: Api, profile: Profile) {
        let inner = &self.0;
        inner.landing.clear();
        let key = profile.key.map(|k| k.public).unwrap_or_default();
        let ctx = Ctx::new(api, profile.name, key, inner.prefs.clone(), &inner.toasts);
        let shell = Shell::new(&ctx);
        inner.toasts.set_child(Some(shell.widget()));
        inner.shell.replace(Some(shell.clone()));
        self.enable(true);
        let weak = Rc::downgrade(inner);
        shell.status().watch(shell.widget(), move |_| {
            if let Some(inner) = weak.upgrade() {
                Window(inner).show_status();
            }
        });
        let pending = inner.pending.take();
        if let Some(to) = pending {
            shell.go(to);
        }
    }

    fn leave(&self) {
        let inner = &self.0;
        let shell = inner.shell.take();
        if let Some(shell) = shell {
            shell.close();
        }
        inner.window.unfullscreen();
        inner.window.set_title(Some("Strims"));
        inner.landing.set_profiles(inner.logins.borrow().profiles());
        inner.toasts.set_child(Some(inner.landing.widget()));
        self.enable(false);
    }

    /// The session's actions work while there is one.
    fn enable(&self, on: bool) {
        for name in self.0.window.list_actions() {
            if let Some(action) = self.action(&name) {
                action.set_enabled(on);
            }
        }
        self.enable_escape();
    }

    fn action(&self, name: &str) -> Option<gio::SimpleAction> {
        self.0.window.lookup_action(name).and_downcast()
    }

    /// Follows the session's page in the title and the actions.
    fn show_status(&self) {
        let inner = &self.0;
        let shell = inner.shell.borrow().clone();
        let Some(shell) = shell else { return };
        let status = shell.status().get();
        inner.window.set_title(Some(&status.title));
        // A dialog's pages go back with the same keys.
        let page = inner.window.visible_dialog().is_none();
        for (name, on) in [
            ("back", status.back && page),
            ("forward", status.forward && page),
            ("theater", status.stream),
        ] {
            if let Some(action) = self.action(name) {
                action.set_enabled(on);
            }
        }
        if let Some(action) = self.action("theater") {
            action.set_state(&status.theater.to_variant());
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
            glib::spawn_future_local(async move { w.leave() });
        });
        add("fullscreen", &["F11"], |w, shell| {
            // The window manager may be yet to do it, or refuse to.
            let on = !w.0.window.is_fullscreen() && !shell.status().get().picture;
            shell.set_fullscreen(on);
            w.0.window.set_fullscreened(on);
        });
        add("leave-fullscreen", &["Escape"], |w, shell| {
            shell.set_fullscreen(false);
            w.0.window.set_fullscreened(false);
        });
        add("toggle-chat", &["<Alt>r"], |_, s| s.toggle_chat());
        add("swap-chat", &["<Alt>y"], |_, s| s.swap_chat());
        add("full-chat", &["<Alt>c"], |_, s| s.toggle_full_chat());
        add("back", &["<Alt>Left"], |_, s| s.back());
        add("forward", &["<Alt>Right"], |_, s| s.forward());
        add("copy-link", &[], |_, s| s.copy_link());
        add("monitor", &[], |_, s| s.show_monitor());
        add("search", &["<Control>f"], |_, s| s.focus_search());
        add("preferences", &["<Control>comma"], |_, s| {
            s.open_settings("profile");
        });
        let theater = gio::SimpleAction::new_stateful("theater", None, &false.to_variant());
        let weak = Rc::downgrade(inner);
        theater.connect_activate(move |_, _| {
            let shell = weak.upgrade().and_then(|i| i.shell.borrow().clone());
            if let Some(shell) = shell {
                shell.toggle_theater();
            }
        });
        inner.window.add_action(&theater);
        app.set_accels_for_action("win.theater", &["<Alt>t"]);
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
        inner.window.connect_fullscreened_notify(move |window| {
            let Some(inner) = weak.upgrade() else { return };
            let shell = inner.shell.borrow().clone();
            if let Some(shell) = shell.filter(|_| !window.is_fullscreen()) {
                shell.set_fullscreen(false);
            }
            Window(inner).enable_escape();
        });
        let weak = Rc::downgrade(inner);
        inner.window.connect_visible_dialog_notify(move |_| {
            if let Some(inner) = weak.upgrade() {
                Window(inner).show_status();
            }
        });
    }

    /// Escape leaves full screen, once no dialog is there to close.
    fn enable_escape(&self) {
        let inner = &self.0;
        let shell = inner.shell.borrow().clone();
        let on = shell.is_some_and(|s| {
            let full = inner.window.is_fullscreen() || s.status().get().picture;
            full && inner.window.visible_dialog().is_none()
        });
        if let Some(action) = self.action("leave-fullscreen") {
            action.set_enabled(on);
        }
    }
}
