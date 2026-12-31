// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The views.

pub mod add_network;
pub mod chat;
pub mod directory;
pub mod emotes;
pub mod images;
pub mod invite;
pub mod landing;
pub mod monitor;
pub mod nav;
pub mod notifications;
pub mod player;
pub mod scan;
pub mod search;
pub mod settings;
pub mod shell;
pub mod still;
pub mod window;

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use strims_proto::network::v1::directory::Listing;
use strims_proto::service::UnaryMethod;

use crate::api::Api;
use crate::chat::Settings;
use crate::networks::Networks;
use crate::prefs::Prefs;
use crate::store::Store;
use emotes::Theater;

/// The placeholder for a missing thumbnail or logo.
const MONKEY: &[u8] = include_bytes!("../../../../assets/directory/monkey.png");
const LOGO: &[u8] = include_bytes!("../../../../assets/splat.png");

/// Where a view asks the window to go.
#[derive(Clone, Debug)]
pub enum Go {
    /// The directory of the network with this key, or of all of them.
    Directory(Option<Vec<u8>>),
    /// Watch a listing of the network with this key.
    Watch {
        network_key: Vec<u8>,
        listing: Listing,
    },
    /// Whisper to a peer.
    Whisper { peer_key: Vec<u8>, alias: String },
    /// A page of the settings.
    Settings(&'static str),
    /// Join the network this code invites to.
    Invite(String),
}

/// What the views of a signed-in session share.
#[derive(Clone)]
pub struct Ctx {
    pub api: Api,
    /// The profile's name and public key.
    pub name: String,
    pub key: Vec<u8>,
    pub networks: Store<Networks>,
    pub chat: Store<Settings>,
    pub prefs: Store<Prefs>,
    pub emotes: Theater,
    /// The window's and those over it, from the lowest. Weak, as the views
    /// in the overlay hold this.
    toasts: Vec<glib::WeakRef<adw::ToastOverlay>>,
    go: Rc<RefCell<Option<Rc<dyn Fn(Go)>>>>,
}

impl Ctx {
    pub fn new(
        api: Api,
        name: String,
        key: Vec<u8>,
        prefs: Store<Prefs>,
        toasts: &adw::ToastOverlay,
    ) -> Ctx {
        let chat = Store::default();
        Ctx {
            api,
            name,
            key,
            networks: Store::default(),
            emotes: Theater::new(&chat),
            chat,
            prefs,
            toasts: vec![toasts.downgrade()],
            go: Rc::default(),
        }
    }

    pub fn on_go(&self, f: impl Fn(Go) + 'static) {
        self.go.replace(Some(Rc::new(f)));
    }

    pub fn go(&self, to: Go) {
        let go = self.go.borrow().clone();
        if let Some(go) = go {
            go(to);
        }
    }

    /// Changes this device's preferences.
    pub fn set_prefs(&self, f: impl FnOnce(&mut Prefs)) {
        self.prefs.update(f);
        self.prefs.get().save();
    }

    pub fn toast(&self, message: &str) {
        self.show_toast(
            adw::Toast::builder()
                .title(message)
                .use_markup(false)
                .timeout(4)
                .build(),
        );
    }

    pub fn show_toast(&self, toast: adw::Toast) {
        let toasts: Vec<_> = self.toasts.iter().filter_map(|t| t.upgrade()).collect();
        let shown = toasts.iter().rfind(|t| t.is_mapped() && t.is_sensitive());
        if let Some(toasts) = shown.or(toasts.first()) {
            toasts.add_toast(toast);
        }
    }

    /// The window's, which its dialogs are over.
    fn window_toasts(&self) -> Option<adw::ToastOverlay> {
        self.toasts.first()?.upgrade()
    }

    /// The same session, its toasts shown on `toasts` while it shows.
    pub fn with_toasts(&self, toasts: &adw::ToastOverlay) -> Ctx {
        let mut ctx = self.clone();
        ctx.toasts.push(toasts.downgrade());
        ctx
    }

    /// Calls `M`, saying "`failed`: why" in a toast if it fails.
    pub async fn call_or_toast<M: UnaryMethod>(
        &self,
        req: M::Request,
        failed: &str,
    ) -> Option<M::Response>
    where
        M::Request: Send,
        M::Response: Send,
    {
        match self.api.call::<M>(req).await {
            Ok(res) => Some(res),
            Err(e) => {
                self.toast(&format!("{failed}: {e}"));
                None
            }
        }
    }

    /// Calls `M` without waiting for it, as [`call_or_toast`](Self::call_or_toast).
    pub fn send<M: UnaryMethod>(&self, req: M::Request, failed: &'static str)
    where
        M::Request: Send,
        M::Response: Send,
    {
        let ctx = self.clone();
        glib::spawn_future_local(async move {
            ctx.call_or_toast::<M>(req, failed).await;
        });
    }
}

/// Runs `f` on the main loop until it ends or `widget` is destroyed.
pub fn spawn_for(widget: &impl IsA<gtk::Widget>, f: impl Future<Output = ()> + 'static) {
    let task = glib::spawn_future_local(f);
    widget.connect_destroy(move |_| task.abort());
}

/// Loads the app's style for the default display, and follows the theme.
pub fn load_style() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = |css: &str| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(css);
        provider
    };
    let priority = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
    let style = provider(concat!(
        include_str!("style.css"),
        include_str!("css/chat.css"),
        include_str!("css/directory.css"),
        include_str!("css/layout.css"),
        include_str!("css/monitor.css"),
        include_str!("css/people.css"),
        include_str!("css/player.css"),
        include_str!("css/settings.css"),
    ));
    gtk::style_context_add_provider_for_display(&display, &style, priority);
    let dark = provider(include_str!("dark.css"));
    let follow = move |manager: &adw::StyleManager| {
        if manager.is_dark() {
            gtk::style_context_add_provider_for_display(&display, &dark, priority + 1);
        } else {
            gtk::style_context_remove_provider_for_display(&display, &dark);
        }
    };
    let manager = adw::StyleManager::default();
    follow(&manager);
    manager.connect_dark_notify(follow);
}

pub fn monkey() -> Option<gdk::Texture> {
    images::texture(MONKEY)
}

pub fn logo() -> Option<gdk::Texture> {
    images::texture(LOGO)
}

/// An icon button named by its tooltip.
pub fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

/// Text that is cut to one line, and whole in its tooltip.
pub fn line(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .tooltip_text(text)
        .css_classes(classes.to_vec())
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .xalign(0.0)
        .build()
}

pub fn clear(parent: &impl IsA<gtk::Widget>) {
    while let Some(child) = parent.first_child() {
        child.unparent();
    }
}

/// Asks before doing what can't be undone.
pub async fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
) -> bool {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_responses(&[("cancel", "Cancel"), ("go", action)]);
    dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.choose_future(Some(parent)).await == "go"
}

/// Opens a page in the user's browser. Only the web's: a message's link
/// can't start another program.
pub fn open_uri(widget: &impl IsA<gtk::Widget>, uri: &str) {
    let web = ["https://", "http://"].iter().any(|s| {
        uri.get(..s.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(s))
    });
    if web {
        let window = widget.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(uri).launch(window.as_ref(), gtk::gio::Cancellable::NONE, |_| {});
    }
}

pub fn clear_list(list: &gtk::ListBox) {
    while let Some(row) = list.row_at_index(0) {
        list.remove(&row);
    }
}

pub fn clear_flow(flow: &gtk::FlowBox) {
    while let Some(child) = flow.child_at_index(0) {
        flow.remove(&child);
    }
}
