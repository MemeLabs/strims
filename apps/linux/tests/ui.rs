// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The views under a virtual display, on GTK's one thread: `ui [FILTER]`
//! runs the tests whose names hold FILTER.
//!
//! - The stories' views: what they say, and what their controls do.
//! - `node_*`: the app's window over a real node in memory, used as a person
//!   would, up to a stream ffmpeg publishes playing in it.
//!
//! `STRIMS_UI_SHOTS=<dir>` saves pictures of the `node_*` steps.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

use std::cell::{Cell, RefCell};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_linux::api::Api;
use strims_linux::logins::Logins;
use strims_linux::node::{Node, Server};
use strims_linux::prefs::{Prefs, Scheme};
use strims_linux::stories::{STORIES, find};
use strims_linux::ui;
use strims_linux::ui::landing::{Landing, Request};
use strims_linux::ui::window::Window;
use strims_proto::auth::v1::SignInRequest;
use strims_proto::auth::v1::auth_frontend_methods::SignIn;
use strims_proto::auth::v1::sign_in_request::{Credentials, Password};
use strims_proto::network::v1::ListNetworksRequest;
use strims_proto::network::v1::directory::ListingSnippet;
use strims_proto::network::v1::network_frontend_methods::List as ListNetworks;
use strims_proto::video::v1::video_channel_frontend_methods::Create as CreateChannel;
use strims_proto::video::v1::video_ingress_methods::GetChannelUrl;
use strims_proto::video::v1::{VideoChannelCreateRequest, VideoIngressGetChannelUrlRequest};
use strims_svc::Db;

const STEP: Duration = Duration::from_secs(20);

type Test = (&'static str, fn(&adw::Application));

const TESTS: &[Test] = &[
    ("chat_draws_messages", chat_draws_messages),
    ("completions_follow_the_word", completions_follow_the_word),
    ("whispers_show", whispers_show),
    ("search_filters_the_directory", search_filters_the_directory),
    (
        "landing_asks_for_what_was_typed",
        landing_asks_for_what_was_typed,
    ),
    (
        "a_closed_window_frees_its_views",
        a_closed_window_frees_its_views,
    ),
    (
        "node_signs_up_chats_and_plays",
        node_signs_up_chats_and_plays,
    ),
];

fn main() {
    let filter = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    gst::init().unwrap();
    let app = adw::Application::builder()
        .application_id("gg.strims.Test")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    ui::load_style();
    for (name, test) in TESTS {
        if filter.as_ref().is_none_or(|f| name.contains(f.as_str())) {
            test(&app);
            println!("ok {name}");
        }
    }
}

fn pump() {
    let context = glib::MainContext::default();
    while context.pending() {
        context.iteration(false);
    }
}

/// Runs the main loop until `f` is something.
fn until<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
    let deadline = glib::monotonic_time() + i64::try_from(STEP.as_micros()).unwrap();
    loop {
        // One turn at a time: an animation always has more to do.
        glib::MainContext::default().iteration(false);
        if let Some(value) = f() {
            return value;
        }
        if glib::monotonic_time() > deadline {
            shot("timed-out");
            panic!("timed out: {what}");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn settle(ms: i64) {
    let end = glib::monotonic_time() + ms * 1000;
    until("time passes", || {
        (glib::monotonic_time() > end).then_some(())
    });
}

fn wait<T: 'static>(what: &str, future: impl Future<Output = T> + 'static) -> T {
    let done = Rc::new(RefCell::new(None));
    glib::spawn_future_local({
        let done = done.clone();
        async move {
            let value = future.await;
            done.replace(Some(value));
        }
    });
    until(what, || done.take())
}

fn story(app: &adw::Application, name: &str) -> adw::ApplicationWindow {
    let story = STORIES.iter().find(|s| s.name == name).unwrap();
    let window = adw::ApplicationWindow::builder().application(app).build();
    let after = story.show(&window, Scheme::Dark);
    window.present();
    until("the window shows", || window.is_mapped().then_some(()));
    settle(200);
    after();
    window
}

/// The mapped widget of this type that `f` picks, once there is one.
fn get<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Widget>, what: &str, f: impl Fn(&T) -> bool) -> T {
    until(what, || find::<T>(root, &|w| w.is_mapped() && f(w)))
}

fn entry(root: &impl IsA<gtk::Widget>, title: &str) -> adw::EntryRow {
    get::<adw::EntryRow>(root, title, |r| r.title().starts_with(title))
}

fn click(root: &impl IsA<gtk::Widget>, label: &str) {
    get::<gtk::Button>(root, label, |b| {
        b.is_sensitive() && b.label().as_deref() == Some(label)
    })
    .emit_clicked();
}

fn follow(root: &impl IsA<gtk::Widget>, title: &str) {
    let row = get::<adw::ActionRow>(root, title, |r| r.title() == title && r.is_activatable());
    adw::prelude::ActionRowExt::activate(&row);
}

/// The settings page of this title, once it is the one shown.
fn page(root: &impl IsA<gtk::Widget>, title: &str) -> adw::NavigationPage {
    until(title, || {
        let view = find::<adw::NavigationView>(root, &|v| v.is_mapped())?;
        view.visible_page().filter(|p| p.title() == title)
    })
}

fn chat_text(root: &impl IsA<gtk::Widget>) -> String {
    find::<gtk::TextView>(root, &|t| t.is_mapped()).map_or_else(String::new, |t| {
        let b = t.buffer();
        b.text(&b.start_iter(), &b.end_iter(), true).into()
    })
}

fn chat_draws_messages(app: &adw::Application) {
    let window = story(app, "Chat/Room");
    let text = until("the combo", || {
        let text = chat_text(&window);
        text.contains("7× combo").then_some(text)
    });
    assert!(
        !text.contains("6×"),
        "a combo replaces the one it continues: {text}"
    );
    assert!(text.contains("héllo wörld 🎉 ünïcode is fine"), "{text}");
    assert!(text.contains("tahley waves"), "{text}");
    assert_eq!(
        text.matches("soadsoap:").count(),
        3,
        "a run names its author once: {text}"
    );
    assert!(!text.contains('`'), "{text}");

    // The text is drawn where the scrollbar says, however it was measured
    // before it had a size.
    let view = get::<gtk::TextView>(&window, "the text", |_| true);
    settle(300);
    let drawn = f64::from(view.visible_rect().y() + view.top_margin());
    let value = view.vadjustment().unwrap().value();
    assert!(
        (drawn - value).abs() < 2.0,
        "drawn at {drawn}, scrolled to {value}"
    );

    // A pane shorter than the text shows its end.
    window.set_default_size(420, 320);
    until("the newest message stays in view", || {
        let a = view.vadjustment()?;
        let drawn = f64::from(view.visible_rect().y() + view.top_margin());
        let end = a.upper() - a.page_size();
        (end > 50.0 && (a.value() - end).abs() < 2.0 && (drawn - end).abs() < 2.0).then_some(())
    });
    window.destroy();
}

fn completions_follow_the_word(app: &adw::Application) {
    let window = story(app, "Chat/Completions");
    let shown =
        |name: &str| find::<gtk::Label>(&window, &|l| l.label() == name && l.is_mapped()).is_some();
    until("completions", || {
        ["ComfyApe", "ComfyFerret"]
            .iter()
            .all(|n| shown(n))
            .then_some(())
    });
    let input = get::<gtk::Entry>(&window, "the message", |_| true);
    input.set_text("hi ComfyF");
    input.set_position(-1);
    until("one is left", || {
        (shown("ComfyFerret") && !shown("ComfyApe")).then_some(())
    });
    input.set_text("hi there");
    input.set_position(-1);
    until("none is left", || (!shown("ComfyFerret")).then_some(()));
    window.destroy();
}

fn whispers_show(app: &adw::Application) {
    let window = story(app, "Chat/Whispers");
    until("the whispers", || {
        let text = chat_text(&window);
        (text.contains("are you around later?") && text.contains("bringing snacks")).then_some(())
    });
    window.destroy();
}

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

/// Saves the display's picture where STRIMS_UI_SHOTS says.
fn shot(name: &str) {
    if let Ok(dir) = std::env::var("STRIMS_UI_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = Command::new("import")
            .args(["-window", "root", &format!("{dir}/{name}.png")])
            .status();
    }
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 640x360 of test pattern and tone, a keyframe a second.
fn publish(url: &str) -> Killed {
    let args = "-hide_banner -loglevel error -nostdin -re \
        -f lavfi -i testsrc2=size=640x360:rate=30 \
        -f lavfi -i sine=frequency=440:sample_rate=48000 \
        -c:v libx264 -preset veryfast -pix_fmt yuv420p \
        -g 30 -keyint_min 30 -sc_threshold 0 -b:v 1M \
        -c:a aac -b:a 128k -ac 2 -t 60 -f flv";
    let child = Command::new("ffmpeg")
        .args(args.split_whitespace())
        .arg(url)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Killed(child)
}

/// Makes a channel over a second connection to the node, as its form's file
/// dialog is the desktop's; its RTMP URL.
async fn channel(node: Rc<Node>, name: String, password: String) -> String {
    let api: Api = node.connect(Server::Local).await.unwrap();
    let password = Password {
        name,
        password,
        ..Default::default()
    };
    api.call::<SignIn>(SignInRequest {
        credentials: Some(Credentials::Password(password)),
        ..Default::default()
    })
    .await
    .unwrap();
    let networks = api
        .call::<ListNetworks>(ListNetworksRequest::default())
        .await
        .unwrap()
        .networks;
    let cert = networks[0].certificate.as_ref().unwrap();
    let network_key = strims_linux::networks::root(cert).unwrap().key;
    let id = api
        .call::<CreateChannel>(VideoChannelCreateRequest {
            directory_listing_snippet: Some(ListingSnippet {
                channel_name: "tester".into(),
                title: "Test pattern".into(),
                ..Default::default()
            }),
            network_key,
        })
        .await
        .unwrap()
        .channel
        .unwrap()
        .id;
    let req = VideoIngressGetChannelUrlRequest { id };
    api.call::<GetChannelUrl>(req).await.unwrap().url
}

fn node_signs_up_chats_and_plays(app: &adw::Application) {
    let dir = std::env::temp_dir().join(format!("strims-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let node = Rc::new(Node::start(Db::Memory, [7; 32]).unwrap());
    let prefs = Prefs::load(dir.join("prefs.ini"));
    let window = Window::new(app, node.clone(), Logins::open(&dir).unwrap(), prefs)
        .window()
        .clone();
    window.present();

    entry(&window, "Profile name").set_text("tester");
    get::<adw::PasswordEntryRow>(&window, "password", |_| true).set_text("correct horse");
    click(&window, "Create Profile");
    click(&window, "Create Network");

    let new = page(&window, "Create Network");
    entry(&new, "Name").set_text("Home");
    click(&new, "Create Network");
    let networks = page(&window, "Networks");
    get::<adw::ActionRow>(&networks, "the network", |r| r.title() == "Home");
    settle(500);
    shot("1-network");

    let section = |name: &str| {
        let label = get::<gtk::Label>(&window, name, |l| {
            l.label() == name && l.ancestor(gtk::ListBoxRow::static_type()).is_some()
        });
        let row = label.ancestor(gtk::ListBoxRow::static_type()).unwrap();
        let row = row.downcast::<gtk::ListBoxRow>().unwrap();
        let list = row.parent().and_downcast::<gtk::ListBox>().unwrap();
        list.select_row(Some(&row));
        list.emit_by_name::<()>("row-activated", &[&row]);
        page(&window, name)
    };
    follow(&section("Chat Servers"), "Create Chat Server");
    let new = page(&window, "Create Chat Server");
    entry(&new, "Name").set_text("lounge");
    settle(300);
    click(&new, "Save");
    get::<adw::ActionRow>(&page(&window, "Chat Servers"), "the server", |r| {
        r.title() == "lounge" && r.subtitle().as_deref() == Some("Home")
    });

    let video = section("Video");
    settle(300);
    get::<adw::SwitchRow>(&video, "ingress", |r| r.title().starts_with("Take streams"))
        .set_active(true);
    entry(&video, "Server address").set_text("127.0.0.1:19350");
    click(&video, "Save");
    follow(&video, "Channels");
    follow(&page(&window, "Channels"), "Create Channel");
    let new = page(&window, "Create Channel");
    entry(&new, "Channel name").set_text("tester");
    entry(&new, "Title").set_text("Test pattern");
    settle(300);
    click(&new, "Save");
    get::<gtk::Label>(&new, "it asks for a logo", |l| l.label() == "Pick a logo");
    shot("2-channel");
    find::<adw::Dialog>(&window, &|_| true)
        .unwrap()
        .force_close();

    follow(&window, "lounge");
    let input = get::<gtk::Entry>(&window, "the composer", |e| e.is_sensitive());
    settle(1000);
    input.set_text("hello from gtk");
    input.emit_activate();
    until("the message comes back", || {
        chat_text(&window)
            .contains("tester: hello from gtk")
            .then_some(())
    });
    shot("3-chat");

    let url = wait(
        "the channel",
        channel(node.clone(), "tester".into(), "correct horse".into()),
    );
    let ffmpeg = publish(&url);
    let title = get::<gtk::Label>(&window, "the stream's tile", |l| {
        l.label() == "Test pattern"
    });
    let tile = title.ancestor(gtk::Button::static_type()).unwrap();
    tile.downcast::<gtk::Button>().unwrap().emit_clicked();
    // The picture is of the stream's size, and moves.
    let picture = get::<gtk::Picture>(&window, "the picture", |p| {
        p.paintable()
            .is_some_and(|p| (p.intrinsic_width(), p.intrinsic_height()) == (640, 360))
    });
    let frames = Rc::new(Cell::new(0));
    picture.paintable().unwrap().connect_invalidate_contents({
        let frames = frames.clone();
        move |_| frames.set(frames.get() + 1)
    });
    until("three seconds of frames", || {
        (frames.get() >= 90).then_some(())
    });
    shot("4-playing");
    drop(ffmpeg);

    window.destroy();
    pump();
    drop(node);
    let _ = std::fs::remove_dir_all(&dir);
}
