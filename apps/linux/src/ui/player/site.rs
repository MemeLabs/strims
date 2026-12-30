// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Another site's player, in a web view of its own: nothing it stores
//! outlives it, it gets no permission, window or file, and what leads out
//! of it opens in the browser.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use webkit::prelude::*;

use super::super::{open_uri, still};
use crate::embed::PARENT;
use crate::media::soon;

/// The scheme of the page that stands in for a site.
const STAND_IN: &str = "strims-stand-in";

thread_local! {
    static STOOD_IN: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Shows `page` in place of every site's player opened from here on, an
/// empty one as a site that fails: stories and tests have no network.
pub fn stand_in(page: &'static str) {
    STOOD_IN.set(Some(page));
}

/// A site's player. Dropping it ends the page.
pub struct Site(Rc<Inner>);

struct Inner {
    root: gtk::Overlay,
    spinner: gtk::Widget,
    failed: adw::StatusPage,
    /// The player's address, and its page on the site.
    player: String,
    page: String,
    view: RefCell<Option<webkit::WebView>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Site {
    /// Plays `player`, which a browser shows as `page`.
    pub fn new(player: &str, page: &str) -> Site {
        let spinner = still::spinner();
        let failed = adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .title("The Player Didn't Load")
            .visible(false)
            .build();
        let root = gtk::Overlay::builder()
            .child(&gtk::Box::new(gtk::Orientation::Vertical, 0))
            .hexpand(true)
            .vexpand(true)
            .css_classes(["site"])
            .build();
        root.add_overlay(&failed);
        root.add_overlay(&spinner);
        let site = Rc::new(Inner {
            root,
            spinner,
            failed,
            player: player.to_owned(),
            page: page.to_owned(),
            view: RefCell::default(),
        });
        let retry = gtk::Button::builder()
            .label("Try Again")
            .css_classes(["pill", "suggested-action"])
            .build();
        let weak = Rc::downgrade(&site);
        retry.connect_clicked(move |_| {
            if let Some(site) = weak.upgrade() {
                site.load();
            }
        });
        let browser = gtk::Button::builder()
            .label("Open in Browser")
            .css_classes(["pill"])
            .build();
        let to = site.page.clone();
        browser.connect_clicked(move |b| open_uri(b, &to));
        let buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        buttons.append(&retry);
        buttons.append(&browser);
        site.failed.set_child(Some(&buttons));
        site.load();
        Site(site)
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }
}

impl Inner {
    fn stop(&self) {
        if let Some(view) = self.view.take() {
            self.root.set_child(gtk::Widget::NONE);
            view.terminate_web_process();
        }
    }

    fn fail(&self, why: &str) {
        self.stop();
        self.spinner.set_visible(false);
        self.failed
            .set_description(Some(&glib::markup_escape_text(why)));
        self.failed.set_visible(true);
    }

    fn load(self: &Rc<Self>) {
        self.stop();
        self.failed.set_visible(false);
        self.spinner.set_visible(true);
        let context = webkit::WebContext::new();
        let player = match STOOD_IN.get() {
            Some(page) => {
                context.register_uri_scheme(STAND_IN, move |request| {
                    if page.is_empty() {
                        let mut e = glib::Error::new(gio::IOErrorEnum::Failed, "no <site> here");
                        request.finish_error(&mut e);
                        return;
                    }
                    let page = glib::Bytes::from_static(page.as_bytes());
                    let stream = gio::MemoryInputStream::from_bytes(&page);
                    request.finish(&stream, -1, Some("text/html"));
                });
                if let Some(security) = context.security_manager() {
                    security.register_uri_scheme_as_secure(STAND_IN);
                }
                format!("{STAND_IN}://player/")
            }
            None => self.player.clone(),
        };
        let view = view(&context);
        self.connect(&view, &player);
        self.root.set_child(Some(&view));
        view.load_html(&frame(&player), Some(&format!("https://{PARENT}/")));
        self.view.replace(Some(view));
    }

    fn connect(self: &Rc<Self>, view: &webkit::WebView, player: &str) {
        let weak = Rc::downgrade(self);
        // The view goes with its failure: out of its own signal.
        let fail = move |why: String| {
            let weak = weak.clone();
            soon(move || {
                if let Some(site) = weak.upgrade() {
                    site.fail(&why);
                }
            });
        };
        let weak = Rc::downgrade(self);
        let player = player.to_owned();
        let seen = Cell::new(false);
        view.connect_resource_load_started({
            let fail = fail.clone();
            move |_, resource, request| {
                if request.uri().as_deref() != Some(&player) || seen.replace(true) {
                    return;
                }
                resource.connect_failed({
                    let fail = fail.clone();
                    move |_, e| fail(e.message().to_owned())
                });
                let (weak, fail) = (weak.clone(), fail.clone());
                resource.connect_finished(move |resource| {
                    let status = resource.response().map_or(0, |r| r.status_code());
                    if status >= 400 {
                        fail(format!("The site answered with error {status}"));
                    } else if let Some(site) = weak.upgrade() {
                        site.spinner.set_visible(false);
                    }
                });
            }
        });
        view.connect_web_process_terminated(move |_, why| {
            if why != webkit::WebProcessTerminationReason::TerminatedByApi {
                fail("The page stopped working".to_owned());
            }
        });
        view.connect_decide_policy(|view, decision, kind| {
            match &decide(decision, kind) {
                Choice::Stay => decision.use_(),
                Choice::Refuse => decision.ignore(),
                Choice::Browser(uri) => {
                    decision.ignore();
                    open_uri(view, uri);
                }
            }
            true
        });
        view.connect_enter_fullscreen(|view| {
            if !fullscreen(view) {
                let _ = view.activate_action("win.fullscreen", None);
            }
            false
        });
        view.connect_leave_fullscreen(|view| {
            if fullscreen(view) {
                let _ = view.activate_action("win.leave-fullscreen", None);
            }
            false
        });
    }
}

fn fullscreen(view: &webkit::WebView) -> bool {
    view.root()
        .and_downcast::<gtk::Window>()
        .is_some_and(|w| w.is_fullscreen())
}

/// A view that gives its page nothing of the app's or the user's.
fn view(context: &webkit::WebContext) -> webkit::WebView {
    let session = webkit::NetworkSession::new_ephemeral();
    session.connect_download_started(|_, download| download.cancel());
    let settings = webkit::Settings::builder()
        .enable_developer_extras(false)
        .enable_webrtc(false)
        .enable_media_stream(false)
        .enable_page_cache(false)
        .allow_modal_dialogs(false)
        .javascript_can_open_windows_automatically(false)
        .javascript_can_access_clipboard(false)
        .media_playback_requires_user_gesture(false)
        .build();
    let policies = webkit::WebsitePolicies::builder()
        .autoplay(webkit::AutoplayPolicy::Allow)
        .build();
    let view = webkit::WebView::builder()
        .web_context(context)
        .network_session(&session)
        .settings(&settings)
        .website_policies(&policies)
        .hexpand(true)
        .vexpand(true)
        .build();
    view.set_background_color(&gtk::gdk::RGBA::BLACK);
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
    view.connect_context_menu(|_, _, _| true);
    view.connect_script_dialog(|_, _| true);
    view.connect_print(|_, _| true);
    view.connect_show_notification(|_, _| true);
    view.connect_run_file_chooser(|_, request| {
        request.cancel();
        true
    });
    view.connect_authenticate(|_, request| {
        request.cancel();
        true
    });
    view
}

/// The page around a site's player, which its sandbox keeps in its frame.
fn frame(player: &str) -> String {
    let src = glib::markup_escape_text(player);
    format!(
        r#"<!doctype html><meta charset="utf-8">
<style>html,body{{margin:0;height:100%;overflow:hidden;background:#000}}iframe{{display:block;border:0;width:100%;height:100%}}</style>
<iframe src="{src}" allow="autoplay; fullscreen; encrypted-media" allowfullscreen sandbox="allow-scripts allow-same-origin allow-forms allow-presentation allow-popups allow-popups-to-escape-sandbox"></iframe>"#
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Stay,
    Refuse,
    Browser(String),
}

fn decide(decision: &webkit::PolicyDecision, kind: webkit::PolicyDecisionType) -> Choice {
    if let Some(response) = decision.downcast_ref::<webkit::ResponsePolicyDecision>() {
        // The page around the player is the app's, and comes from no server.
        return if response.is_main_frame_main_resource() || !response.is_mime_type_supported() {
            Choice::Refuse
        } else {
            Choice::Stay
        };
    }
    let Some(action) = decision
        .downcast_ref::<webkit::NavigationPolicyDecision>()
        .and_then(webkit::NavigationPolicyDecision::navigation_action)
    else {
        return Choice::Refuse;
    };
    navigation(
        &action.request().and_then(|r| r.uri()).unwrap_or_default(),
        action.navigation_type() == webkit::NavigationType::LinkClicked,
        action.is_user_gesture(),
        kind == webkit::PolicyDecisionType::NewWindowAction,
    )
}

/// Where a navigation goes: a link's and a new window's out to the browser,
/// if the user asked for them, and the player's own anywhere on the web.
fn navigation(uri: &str, link: bool, gesture: bool, window: bool) -> Choice {
    if link || window {
        return if gesture {
            Choice::Browser(uri.to_owned())
        } else {
            Choice::Refuse
        };
    }
    let scheme = uri.split(':').next().unwrap_or_default();
    match scheme {
        "https" | "about" | "blob" | "data" => Choice::Stay,
        STAND_IN if STOOD_IN.get().is_some() => Choice::Stay,
        _ => Choice::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_leads_out_opens_in_the_browser_if_the_user_asked() {
        const OUT: &str = "https://out.example/";
        let browser = || Choice::Browser(OUT.to_owned());
        // The player's own requests, a link, and a new window.
        assert_eq!(navigation(OUT, false, false, false), Choice::Stay);
        assert_eq!(navigation(OUT, true, true, false), browser());
        assert_eq!(navigation(OUT, false, true, true), browser());
        assert_eq!(navigation(OUT, true, false, false), Choice::Refuse);
        assert_eq!(navigation(OUT, false, false, true), Choice::Refuse);
        for uri in [
            "file:///etc/passwd",
            "http://plain.example/",
            "mailto:x",
            "",
        ] {
            assert_eq!(navigation(uri, false, true, false), Choice::Refuse, "{uri}");
        }
    }

    #[test]
    fn a_players_address_cant_leave_its_attribute() {
        let page = frame("https://a.example/?a=1&b=\"><script>");
        assert!(page.contains("?a=1&amp;b=&quot;&gt;&lt;script&gt;\""));
    }
}
