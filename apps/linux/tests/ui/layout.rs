// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, World};
use strims_linux::ui::Ctx;
use strims_linux::ui::chat::Topic;
use strims_linux::ui::shell::Shell;
use strims_proto::profile::v1::Profile;

use super::*;

pub const TESTS: &[Test] = &[
    (
        "a_closed_window_frees_its_views",
        a_closed_window_frees_its_views,
    ),
    (
        "fullscreen_ends_whole_and_keeps_the_chat",
        fullscreen_ends_whole_and_keeps_the_chat,
    ),
    (
        "full_chat_stops_the_stream_and_ends",
        full_chat_stops_the_stream_and_ends,
    ),
    (
        "theater_ends_with_the_stream_page",
        theater_ends_with_the_stream_page,
    ),
    ("pages_go_back_and_forward", pages_go_back_and_forward),
    (
        "links_wait_for_a_session_and_open",
        links_wait_for_a_session_and_open,
    ),
    (
        "a_tall_window_stacks_the_stream_over_the_chat",
        a_tall_window_stacks_the_stream_over_the_chat,
    ),
    (
        "the_mini_player_docks_over_an_open_chat",
        the_mini_player_docks_over_an_open_chat,
    ),
    (
        "the_picture_stays_put_as_preferences_change",
        the_picture_stays_put_as_preferences_change,
    ),
    ("modes_end_with_the_session", modes_end_with_the_session),
    (
        "mini_chats_line_up_from_the_far_end",
        mini_chats_line_up_from_the_far_end,
    ),
    (
        "a_window_full_by_itself_keeps_escape_for_its_views",
        a_window_full_by_itself_keeps_escape_for_its_views,
    ),
    (
        "a_whisper_shows_in_full_screen",
        a_whisper_shows_in_full_screen,
    ),
    (
        "a_small_window_holds_its_header",
        a_small_window_holds_its_header,
    ),
    (
        "a_narrow_window_covers_the_directory_with_the_chat",
        a_narrow_window_covers_the_directory_with_the_chat,
    ),
];

/// The app's window over the stories' API, and its preferences' file.
struct App {
    app: Window,
    window: adw::ApplicationWindow,
    dir: std::path::PathBuf,
    _node: Rc<Node>,
}

impl App {
    fn new(app: &adw::Application, name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("strims-ui-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let node = Rc::new(Node::start(Db::Memory, [7; 32]).unwrap());
        let prefs = Prefs::load(dir.join("prefs"));
        let app = Window::new(app, node.clone(), Logins::open(&dir).unwrap(), prefs);
        let window = app.window().clone();
        window.present();
        until("the window shows", || window.is_mapped().then_some(()));
        App {
            app,
            window,
            dir,
            _node: node,
        }
    }

    fn signed_in(app: &adw::Application, name: &str) -> App {
        let app = App::new(app, name);
        app.sign_in();
        app
    }

    fn sign_in(&self) {
        let profile = Profile {
            name: "slug".into(),
            ..Default::default()
        };
        self.app.enter(fixtures::api(World::Full), profile);
        self.tile(0);
        settle(300);
    }

    /// Activates a window action as its keys do.
    fn act(&self, name: &str) {
        gio::prelude::ActionGroupExt::activate_action(&self.window, name, None);
        settle(50);
    }

    fn enabled(&self, name: &str) -> bool {
        self.window.is_action_enabled(name)
    }

    fn saved(&self) -> Prefs {
        Prefs::load(self.dir.join("prefs"))
    }

    fn title(&self, title: &str) {
        until(title, || {
            (self.window.title().as_deref() == Some(title)).then_some(())
        });
    }

    fn tile(&self, item: usize) -> gtk::Button {
        let title = fixtures::items()[item].snippet.clone().unwrap().title;
        let label = get::<gtk::Label>(&self.window, &title, |l| {
            l.label() == title && l.ancestor(gtk::FlowBox::static_type()).is_some()
        });
        let tile = label.ancestor(gtk::Button::static_type()).unwrap();
        tile.downcast().unwrap()
    }

    fn watch(&self, item: usize) {
        self.tile(item).emit_clicked();
        settle(50);
    }

    fn classed(&self, class: &str) -> Option<gtk::Widget> {
        find::<gtk::Widget>(&self.window, &|w| w.has_css_class(class) && w.is_mapped())
    }

    /// Where a widget of this class is in the window, if it shows: x, y,
    /// width, height.
    fn bounds(&self, class: &str) -> Option<(f32, f32, f32, f32)> {
        let r = self.classed(class)?.compute_bounds(&self.window)?;
        Some((r.x(), r.y(), r.width(), r.height()))
    }

    fn at(&self, class: &str) -> (f32, f32, f32, f32) {
        self.bounds(class).unwrap_or_else(|| panic!("no {class}"))
    }

    /// Whether the header, the rail and the stream's details show.
    fn bars(&self) -> [bool; 3] {
        let search = find::<gtk::SearchEntry>(&self.window, &|e| e.is_mapped());
        let page = self.classed("player-page");
        [
            search.is_some_and(|s| s.compute_bounds(&self.window).is_some_and(|b| b.y() >= 0.0)),
            self.classed("network-nav").is_some(),
            page.is_some_and(|p| p.last_child().is_some_and(|m| m.is_mapped())),
        ]
    }

    fn button(&self, tip: &str) -> Option<gtk::Button> {
        find::<gtk::Button>(&self.window, &|b| {
            b.is_mapped() && b.tooltip_text().is_some_and(|t| t.starts_with(tip))
        })
    }

    fn chat(&self) -> bool {
        self.classed("chat").is_some()
    }

    /// Waits for the window to show what `f` says, once it stops moving.
    #[track_caller]
    fn sees(&self, f: impl Fn(&App) -> bool) {
        let at = std::panic::Location::caller();
        until(&format!("line {}", at.line()), || f(self).then_some(()));
    }

    fn close_dialog(&self) {
        let dialog = find::<adw::Dialog>(&self.window, &|_| true).unwrap();
        dialog.force_close();
    }

    fn press(&self, tip: &str) {
        until(tip, || self.button(tip)).emit_clicked();
        settle(50);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.window.destroy();
        settle(200);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The display has no window manager to make the window full screen, or to
/// say it no longer is.
fn fullscreen_ends_whole_and_keeps_the_chat(app: &adw::Application) {
    let app = App::signed_in(app, "fullscreen");
    app.watch(0);
    app.sees(|a| (a.bars(), a.chat()) == ([true; 3], true));
    let enter = || {
        app.act("fullscreen");
        app.sees(|a| (a.bars(), a.chat()) == ([false; 3], false));
        assert!(app.saved().show_chat, "full screen hid the chat for good");
    };
    enter();
    // The window manager ended it.
    app.window.notify("fullscreened");
    app.sees(|a| (a.bars(), a.chat()) == ([true; 3], true));

    // Or never began it: the same keys still leave.
    enter();
    app.act("fullscreen");
    app.sees(|a| (a.bars(), a.chat()) == ([true; 3], true));
    enter();
    assert!(app.enabled("leave-fullscreen"));
    app.act("preferences");
    assert!(!app.enabled("leave-fullscreen"), "Escape is the dialog's");
    app.close_dialog();
    until("Escape", || app.enabled("leave-fullscreen").then_some(()));
    app.act("leave-fullscreen");
    assert!(!app.enabled("leave-fullscreen"));
    app.sees(|a| (a.bars(), a.chat()) == ([true; 3], true));

    enter();
    find::<gtk::Button>(&app.window, &|b| {
        b.tooltip_text().as_deref() == Some("Stop watching")
    })
    .unwrap()
    .emit_clicked();
    app.sees(|a| (a.bars(), a.chat()) == ([true, true, false], true));
    app.title("Directory - Strims");

    // With nothing playing it is the window's alone.
    app.act("fullscreen");
    app.sees(|a| (a.bars(), a.chat()) == ([true, true, false], true));
}

fn full_chat_stops_the_stream_and_ends(app: &adw::Application) {
    let app = App::signed_in(app, "full-chat");
    let full = |a: &App| a.bounds("chat").is_some_and(|c| c.2 >= 1360.0) && a.bars() == [false; 3];
    app.watch(0);
    app.act("full-chat");
    app.sees(|a| full(a) && a.classed("player").is_none());
    app.press("Leave full-window chat");
    app.sees(|a| a.bars() == [true; 3]);
    app.sees(|a| a.classed("player").is_some());

    app.act("full-chat");
    app.act("toggle-chat");
    app.sees(|a| !a.chat() && a.bars() == [true; 3]);
    app.act("full-chat");
    app.sees(full);
    app.act("back");
    app.sees(|a| a.bars() == [true, true, false]);
    app.title("Directory - Strims");
    app.sees(|a| a.classed("mini-player").is_some());
}

fn theater_ends_with_the_stream_page(app: &adw::Application) {
    let app = App::signed_in(app, "theater");
    let on = || {
        let state = app.window.action_state("theater").unwrap();
        state.get::<bool>().unwrap()
    };
    assert!(!app.enabled("theater"));
    app.watch(0);
    assert!(app.enabled("theater") && !on());
    app.act("theater");
    assert!(on());
    app.sees(|a| a.bars() == [false; 3] && a.chat() && a.classed("player").is_some());
    app.act("theater");
    assert!(!on());
    app.sees(|a| a.bars() == [true; 3]);
    app.act("theater");
    app.act("back");
    assert!(!on() && !app.enabled("theater"));
    app.sees(|a| a.bars() == [true, true, false]);
}

fn pages_go_back_and_forward(app: &adw::Application) {
    let app = App::signed_in(app, "history");
    app.title("Directory - Strims");
    assert!(!app.enabled("back") && !app.enabled("forward"));
    app.press("Test Network");
    app.title("Directory - Test Network - Strims");
    app.watch(0);
    app.title("Stroll through Kyoto at night - Alphamaxnova1 - Strims");
    app.act("back");
    app.title("Directory - Test Network - Strims");
    app.press("Forward");
    app.title("Stroll through Kyoto at night - Alphamaxnova1 - Strims");
    app.press("Back");
    // The mouse's back button.
    let status = Command::new("xdotool")
        .args(["mousemove", "400", "400", "click", "8"])
        .status();
    assert!(status.unwrap().success());
    app.title("Directory - Strims");
    assert!(!app.enabled("back") && app.enabled("forward"));

    // A dialog's own pages go back by the same keys.
    app.act("preferences");
    assert!(!app.enabled("forward"));
    app.close_dialog();
    until("the dialog closes", || app.enabled("forward").then_some(()));
}

fn links_wait_for_a_session_and_open(app: &adw::Application) {
    let app = App::new(app, "links");
    let item = fixtures::items().remove(1);
    let page = strims_linux::links::Page::Stream {
        network_key: fixtures::network_key(1),
        listing: item.listing.unwrap(),
    };
    let link = page.link().unwrap();
    app.app.open_link(&link);
    settle(200);
    assert_eq!(app.window.title().as_deref(), Some("Strims"));
    let profile = Profile::default();
    app.app.enter(fixtures::api(World::Full), profile);
    app.title("Any% practice, then races - speedy_g - Strims");

    app.act("copy-link");
    let copied = wait("the clipboard", app.window.clipboard().read_text_future());
    assert_eq!(copied.unwrap().unwrap(), link);
    app.app.open_link("strims://nowhere");
    app.title("Any% practice, then races - speedy_g - Strims");
    app.app.open_link("strims://directory");
    app.title("Directory - Strims");
    app.act("log-out");
    app.title("Strims");
}

fn a_tall_window_stacks_the_stream_over_the_chat(app: &adw::Application) {
    let app = App::signed_in(app, "tall");
    app.watch(0);
    app.sees(|a| a.at("chat").0 >= a.at("player").0 + a.at("player").2 - 2.0);
    app.window.set_default_size(700, 1000);
    until("the chat is under the picture", || {
        let (player, chat) = (app.bounds("player")?, app.bounds("chat")?);
        let shape = player.2 / player.3;
        ((shape - 16.0 / 9.0).abs() < 0.02
            && (player.1 + player.3 - chat.1).abs() < 2.0
            && (player.2 - chat.2).abs() < 2.0
            && chat.2 > 600.0)
            .then_some(())
    });
    app.press("Hide chat");
    app.sees(|a| !a.chat() && a.bounds("player").is_some_and(|p| p.3 > 800.0));
    app.press("Show chat");
    app.sees(|a| a.chat() && a.bounds("player").is_some_and(|p| p.3 < 450.0));
    app.window.set_default_size(1372, 900);
    until("side by side", || {
        (app.bounds("chat")?.0 > 900.0).then_some(())
    });
    app.sees(|a| a.bars() == [true; 3]);
}

fn the_mini_player_docks_over_an_open_chat(app: &adw::Application) {
    let app = App::signed_in(app, "mini");
    app.watch(0);
    app.act("back");
    app.sees(|a| {
        let (player, chat) = (a.at("player"), a.at("chat"));
        (player.0 - chat.0).abs() < 2.0 && player.1 + player.3 <= chat.1 + 2.0
    });
    app.press("Hide chat");
    assert!(!app.saved().show_chat);
    app.sees(|a| {
        a.bounds("mini-player")
            .is_some_and(|p| (p.2, p.3) == (320.0, 180.0))
    });
    let player = app.at("mini-player");
    // The grid's end scrolls clear of it.
    let grid = app
        .tile(0)
        .ancestor(gtk::ScrolledWindow::static_type())
        .unwrap();
    let scroll = grid
        .downcast::<gtk::ScrolledWindow>()
        .unwrap()
        .vadjustment();
    scroll.set_value(scroll.upper());
    settle(300);
    let items = fixtures::items();
    let last = app
        .tile(items.len() - 2)
        .compute_bounds(&app.window)
        .unwrap();
    assert!(last.y() + last.height() <= player.1, "{last:?} {player:?}");
    app.press("Show chat");
    app.sees(|a| a.saved().show_chat && a.classed("mini-player").is_none());

    app.act("swap-chat");
    app.sees(|a| a.at("chat").0 < 100.0);
    let collapse = app.button("Hide chat").unwrap();
    assert!(collapse.next_sibling().is_none(), "beside the content");
}

fn the_picture_stays_put_as_preferences_change(app: &adw::Application) {
    let app = App::signed_in(app, "stays");
    app.watch(0);
    app.sees(|a| a.classed("player").is_some());
    let unmapped = Rc::new(Cell::new(0));
    app.classed("player").unwrap().connect_unmap({
        let unmapped = unmapped.clone();
        move |_| unmapped.set(unmapped.get() + 1)
    });
    app.act("swap-chat");
    app.act("toggle-chat");
    app.act("theater");
    app.act("fullscreen");
    settle(300);
    assert_eq!(unmapped.get(), 0, "a drag on its controls would end");
    app.act("back");
    app.sees(|a| a.classed("mini-player").is_some());
    assert!(unmapped.get() > 0);
}

fn modes_end_with_the_session(app: &adw::Application) {
    let app = App::signed_in(app, "log-out");
    for modes in [
        &["theater", "fullscreen"][..],
        &["theater", "full-chat"],
        &["full-chat", "fullscreen"],
    ] {
        app.watch(0);
        for mode in modes {
            app.act(mode);
        }
        app.act("log-out");
        app.title("Strims");
        for action in ["theater", "back", "leave-fullscreen", "full-chat"] {
            assert!(!app.enabled(action), "{action} after {modes:?}");
        }
        app.sign_in();
        app.title("Directory - Strims");
        app.sees(|a| (a.bars(), a.chat()) == ([true, true, false], true));
        assert!(app.classed("player").is_none(), "after {modes:?}");
        assert!(!app.enabled("back") && !app.enabled("theater"));
        let theater = app.window.action_state("theater").unwrap();
        assert_eq!(theater.get::<bool>(), Some(false));
    }
}

fn mini_chats_line_up_from_the_far_end(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1372)
        .default_height(900)
        .build();
    let toasts = adw::ToastOverlay::new();
    let prefs = Store::new(Prefs::default());
    let ctx = Ctx::new(
        fixtures::api(World::Full),
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        prefs,
        &toasts,
    );
    let shell = Shell::new(&ctx);
    toasts.set_child(Some(shell.widget()));
    window.set_content(Some(&toasts));
    let bar = shell.chat().mini_bar();
    window.present();
    until("the bar has room", || (bar.width() > 700).then_some(()));
    settle(200);
    for n in [101, 102] {
        let room = vec![n; 32];
        shell
            .chat()
            .open_room(fixtures::network_key(1), room, "test");
    }
    settle(200);
    for n in [101, 102] {
        shell.chat().pop_out(&Topic::Room(vec![n; 32]));
    }
    settle(200);
    let minis = || -> Vec<gtk::Widget> {
        std::iter::successors(bar.first_child(), WidgetExt::next_sibling).collect()
    };
    let chats: [gtk::Widget; 2] = minis().try_into().expect("two mini chats");
    // Left, top, right and bottom.
    let edges = |w: &gtk::Widget| {
        let b = w.compute_bounds(&window).filter(|_| w.is_mapped())?;
        Some([b.x(), b.y(), b.x() + b.width(), b.y() + b.height()])
    };
    let [newest, oldest] = &chats;
    let placed = |left: bool| {
        let [near, _, far, floor] = edges(shell.chat().widget().upcast_ref())?;
        let [start, _, end, bottom] = edges(bar.upcast_ref())?;
        let (newest, oldest) = (edges(newest.upcast_ref())?, edges(oldest.upcast_ref())?);
        let pane = if left { far - start } else { near - end };
        let ordered = if left {
            newest[0] >= oldest[2]
        } else {
            newest[2] <= oldest[0]
        };
        (ordered && pane.abs() < 2.0 && bottom == floor).then_some(())
    };
    until("beside a chat on the right", || placed(false));
    ctx.set_prefs(|p| p.chat_left = true);
    until("beside a chat on the left", || placed(true));

    // Over the page, which keeps its height.
    let item = fixtures::items().remove(0);
    ctx.go(ui::Go::Watch {
        network_key: fixtures::network_key(1),
        listing: item.listing.unwrap(),
    });
    let page = shell.player().page().clone();
    until("over the player", || {
        (edges(page.upcast_ref())?[3] == edges(bar.upcast_ref())?[3]).then_some(())
    });
    ctx.go(ui::Go::Directory(None));
    for left in [true, false] {
        ctx.set_prefs(|p| (p.show_chat, p.chat_left) = (false, left));
        until("clear of the floating player", || {
            let mini = find::<gtk::Frame>(&window, &|f| f.has_css_class("mini-player"))?;
            let gap = edges(mini.upcast_ref())?[0] - edges(bar.upcast_ref())?[2];
            (0.0..=32.0).contains(&gap).then_some(())
        });
    }

    // They outlast the picture's full screen.
    shell.set_fullscreen(true);
    until("only the picture", || (!bar.is_visible()).then_some(()));
    settle(200);
    shell.set_fullscreen(false);
    until("the bar is back", || bar.is_mapped().then_some(()));
    settle(200);
    assert_eq!(minis(), chats);
    shell.close();
    window.destroy();
}

fn a_narrow_window_covers_the_directory_with_the_chat(app: &adw::Application) {
    let app = App::signed_in(app, "narrow");
    app.window.set_default_size(480, 800);
    until("the directory alone", || (!app.chat()).then_some(()));
    app.act("toggle-chat");
    app.sees(App::chat);
    app.act("toggle-chat");
    app.sees(|a| !a.chat() && a.saved().show_chat);
    app.window.set_default_size(1372, 900);
    until("the chat is beside it", || app.chat().then_some(()));
}

/// Tells the window it is full screen, as a window manager does.
fn state_fullscreen(window: &adw::ApplicationWindow) {
    let title = window.title().unwrap();
    let id = Command::new("xdotool")
        .args(["search", "--name", &format!("^{title}$")])
        .output()
        .unwrap();
    let id = String::from_utf8(id.stdout).unwrap();
    let set = "-f _NET_WM_STATE 32a -set _NET_WM_STATE _NET_WM_STATE_FULLSCREEN";
    let status = Command::new("xprop")
        .args(["-id", id.lines().last().unwrap()])
        .args(set.split(' '))
        .status();
    assert!(status.unwrap().success());
    until("the window is full screen", || {
        window.is_fullscreen().then_some(())
    });
}

fn a_window_full_by_itself_keeps_escape_for_its_views(app: &adw::Application) {
    let app = App::signed_in(app, "window-full");
    state_fullscreen(&app.window);
    settle(50);
    assert!(!app.enabled("leave-fullscreen"));
    app.watch(0);
    app.sees(|a| (a.bars(), a.chat()) == ([true; 3], true));
    assert!(!app.enabled("leave-fullscreen"));
}

fn a_whisper_shows_in_full_screen(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1372)
        .default_height(900)
        .build();
    let toasts = adw::ToastOverlay::new();
    let ctx = Ctx::new(
        fixtures::api(World::Full),
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        Store::new(Prefs::default()),
        &toasts,
    );
    let shell = Shell::new(&ctx);
    toasts.set_child(Some(shell.widget()));
    window.set_content(Some(&toasts));
    window.present();
    let item = fixtures::items().remove(0);
    ctx.go(ui::Go::Watch {
        network_key: fixtures::network_key(1),
        listing: item.listing.unwrap(),
    });
    shell.toggle_theater();
    let chat = shell.chat().widget().clone();
    until("the chat", || chat.is_mapped().then_some(()));
    shell.set_fullscreen(true);
    until("the picture alone", || (!chat.is_mapped()).then_some(()));
    ctx.go(ui::Go::Whisper {
        peer_key: vec![9; 32],
        alias: "widdlez".into(),
    });
    until("the whisper", || chat.is_mapped().then_some(()));
    let status = shell.status().get().clone();
    assert!(status.theater && !status.picture);
    shell.close();
    window.destroy();
}

fn a_small_window_holds_its_header(app: &adw::Application) {
    let app = App::signed_in(app, "small");
    app.window.set_default_size(360, 700);
    until("small", || (app.window.width() <= 360).then_some(()));
    settle(300);
    let least = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
    let header = find::<adw::HeaderBar>(&app.window, &|_| true).unwrap();
    assert!(least(header.upcast_ref()) <= 360);
    app.watch(0);
    let page = find::<adw::ToolbarView>(&app.window, &|_| true).unwrap();
    assert!(least(page.upcast_ref()) <= 360);
}

/// Reference cycles would keep a session's streams after it.
fn a_closed_window_frees_its_views(app: &adw::Application) {
    let mut leaks = Vec::new();
    // How many pages of the settings each story opens, one on another.
    for (name, pages) in [
        ("Chat/Room", 0),
        ("Chat/Emotes", 0),
        ("Layout/Playing", 0),
        ("Settings/Network", 2),
        ("Settings/Networks", 1),
        ("Settings/Network Peers", 3),
        ("Settings/Channel", 3),
        ("Settings/Emote", 4),
        ("Settings/Autoseed", 1),
    ] {
        let window = story(app, name);
        until("the settings' pages open", || {
            let view = find::<adw::NavigationView>(&window, &|v| v.is_mapped());
            (view.map_or(0, |v| v.navigation_stack().n_items()) == pages).then_some(())
        });
        settle(500);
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
        watch(find::<gtk::SearchEntry>(&window, &|e| e.is_mapped()).map(Cast::upcast));
        watch(find::<adw::ComboRow>(&window, &|_| true).map(Cast::upcast));
        watch(find::<adw::Dialog>(&window, &|_| true).map(Cast::upcast));
        watch(find::<adw::NavigationView>(&window, &|_| true).map(Cast::upcast));
        window.destroy();
        drop(window);
        settle(1000);
        pump();
        if !left.borrow().is_empty() {
            leaks.push(format!("{name}: {:?}", left.borrow()));
        }
    }
    assert!(leaks.is_empty(), "leaked: {leaks:#?}");
}
