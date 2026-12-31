// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use strims_linux::api::{ApiError, Reply};
use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, ROOM_KEY, World, network_key, peer_key};
use strims_linux::stories::{open_user_menu, press, type_key};
use strims_linux::ui::Ctx;
use strims_linux::ui::chat::Topic;
use strims_linux::ui::emotes::EmotePicture;
use strims_linux::ui::shell::Shell;
use strims_proto::chat::v1::WhisperRequest;

use super::*;

pub const TESTS: &[Test] = &[
    ("chat_draws_messages", chat_draws_messages),
    ("completions_follow_the_word", completions_follow_the_word),
    ("whispers_show", whispers_show),
    (
        "whispers_go_over_the_peers_network",
        whispers_go_over_the_peers_network,
    ),
    ("mini_chats_keep_the_thread", mini_chats_keep_the_thread),
    (
        "mini_chats_count_while_minimized",
        mini_chats_count_while_minimized,
    ),
    ("mini_chats_fit_the_bar", mini_chats_fit_the_bar),
    ("gems_have_a_menu", gems_have_a_menu),
    ("the_room_menu_closes", the_room_menu_closes),
    ("a_name_has_a_menu", a_name_has_a_menu),
    (
        "the_user_menu_shows_the_stream",
        the_user_menu_shows_the_stream,
    ),
    ("emotes_are_picked", emotes_are_picked),
    ("emotes_are_picked_with_keys", emotes_are_picked_with_keys),
    ("emoji_have_skin_tones", emoji_have_skin_tones),
    ("a_long_name_is_cut", a_long_name_is_cut),
    (
        "a_press_beside_the_emotes_closes_them",
        a_press_beside_the_emotes_closes_them,
    ),
    (
        "whispers_are_deleted_from_a_menu",
        whispers_are_deleted_from_a_menu,
    ),
    ("the_mini_bar_lets_clicks_by", the_mini_bar_lets_clicks_by),
    ("mini_chats_have_one_size", mini_chats_have_one_size),
    ("a_closed_chat_is_left", a_closed_chat_is_left),
    ("whispers_follow_the_peer", whispers_follow_the_peer),
    ("emotes_can_be_held_still", emotes_can_be_held_still),
    (
        "chat_settings_keep_each_other",
        chat_settings_keep_each_other,
    ),
    ("quick_clicks_all_count", quick_clicks_all_count),
    ("the_stream_card_opens_it", the_stream_card_opens_it),
    ("chats_are_freed", chats_are_freed),
    ("emotes_draw_after_the_menu", emotes_draw_after_the_menu),
    ("gems_stay_as_they_change", gems_stay_as_they_change),
    ("the_whispers_keep_the_focus", the_whispers_keep_the_focus),
    ("refused_settings_are_undone", refused_settings_are_undone),
    ("logging_out_leaves_the_chats", logging_out_leaves_the_chats),
];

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

/// The calls the mock heard: their methods, and their requests.
type Calls = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A session on the mock, in a window of this size.
fn session(
    app: &adw::Application,
    width: i32,
    height: i32,
) -> (adw::ApplicationWindow, Shell, Calls) {
    session_with(app, width, height, |method| {
        fixtures::answer(World::Full, method)
    })
}

/// A session with these answers.
fn session_with(
    app: &adw::Application,
    width: i32,
    height: i32,
    answer: impl Fn(&str) -> Reply + 'static,
) -> (adw::ApplicationWindow, Shell, Calls) {
    let calls = Calls::default();
    let api = Api::mock({
        let calls = calls.clone();
        move |method, req| {
            calls.borrow_mut().push((method.to_owned(), req.to_vec()));
            answer(method)
        }
    });
    let toasts = adw::ToastOverlay::new();
    let prefs = Store::new(Prefs::default());
    let ctx = Ctx::new(
        api,
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        prefs,
        &toasts,
    );
    let shell = Shell::new(&ctx);
    toasts.set_child(Some(shell.widget()));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(width)
        .default_height(height)
        .content(&toasts)
        .build();
    window.present();
    until("the window shows", || window.is_mapped().then_some(()));
    until("there is room for mini chats", || {
        (shell.chat().mini_bar().width() >= 330).then_some(())
    });
    settle(200);
    (window, shell, calls)
}

fn called<T: prost::Message + Default>(calls: &Calls, method: &str) -> Vec<T> {
    let calls = calls.borrow();
    calls
        .iter()
        .filter(|(m, _)| m.ends_with(method))
        .map(|(_, req)| T::decode(req.as_slice()).unwrap())
        .collect()
}

/// Activates the item of an open menu.
fn choose(root: &impl IsA<gtk::Widget>, item: &str) {
    let label = get::<gtk::Label>(root, item, |l| {
        l.label() == item && l.ancestor(gtk::PopoverMenu::static_type()).is_some()
    });
    let button = std::iter::successors(label.parent(), |w| w.parent())
        .find(|w| w.type_().name() == "GtkModelButton")
        .unwrap();
    button.emit_by_name::<()>("clicked", &[]);
    settle(50);
}

fn gems(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Button> {
    let first = find::<gtk::Button>(root, &|b| b.has_css_class("tab"));
    std::iter::successors(first.map(|b| b.upcast()), |w: &gtk::Widget| {
        w.next_sibling()
    })
    .filter_map(|w| w.downcast().ok())
    .collect()
}

/// The mini chats, the newest first.
fn minis(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let first = find::<gtk::Widget>(root, &|b| b.has_css_class("mini-chat"));
    std::iter::successors(first, |w| w.next_sibling()).collect()
}

fn title(mini: &gtk::Widget) -> gtk::Button {
    find::<gtk::Button>(mini, &|b| b.has_css_class("title")).unwrap()
}

fn button(root: &impl IsA<gtk::Widget>, tip: &str) -> gtk::Button {
    get::<gtk::Button>(root, tip, |b| b.tooltip_text().as_deref() == Some(tip))
}

fn room(n: u8) -> Topic {
    Topic::Room(vec![n; 32])
}

fn whispers_go_over_the_peers_network(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    let sent = |n: usize| {
        let sent = until("the whisper goes", || {
            let sent = called::<WhisperRequest>(&calls, "Frontend.Whisper");
            (sent.len() == n).then_some(sent)
        });
        sent[n - 1].clone()
    };
    let say = |body: &str| {
        let input = get::<gtk::Entry>(&window, "the composer", |e| {
            e.placeholder_text().is_some_and(|t| t.starts_with("Write"))
        });
        input.set_text(body);
        input.emit_activate();
    };
    // From a room of another network.
    let chat = shell.chat();
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    chat.open_whispers(peer_key("Nept"), "Nept");
    say("one");
    say("two");
    assert_eq!(sent(2).network_key, network_key(2));
    let bodies: Vec<String> = called::<WhisperRequest>(&calls, "Frontend.Whisper")
        .into_iter()
        .map(|w| w.body)
        .collect();
    assert_eq!(bodies, ["one", "two"]);
    chat.close(&Topic::Whisper(peer_key("Nept")));

    // From the chatters.
    menu_button(&window).set_active(true);
    find::<adw::ViewStack>(&window, &|_| true)
        .unwrap()
        .set_visible_child_name("whispers");
    follow(&window, "Nept");
    settle(100);
    say("three");
    assert_eq!(sent(3).network_key, network_key(2));
    window.destroy();
}

fn menu_button(root: &impl IsA<gtk::Widget>) -> gtk::ToggleButton {
    get::<gtk::ToggleButton>(root, "the menu's button", |b| {
        b.tooltip_text().as_deref() == Some("Rooms, whispers and chat settings")
    })
}

/// The first line in view.
fn top_line(view: &gtk::TextView) -> String {
    let at = view.visible_rect();
    let start = view.iter_at_location(at.x() + 20, at.y() + 20).unwrap();
    let mut line = start;
    line.set_line_offset(0);
    let mut end = line;
    end.forward_to_line_end();
    view.buffer().text(&line, &end, false).into()
}

fn mini_chats_keep_the_thread(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 520);
    let chat = shell.chat();
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    until("the messages", || {
        chat_text(&window).contains("7×").then_some(())
    });
    settle(300);
    let view = get::<gtk::TextView>(&window, "the messages", |_| true);
    let input = get::<gtk::Entry>(&window, "the composer", |e| {
        e.placeholder_text().is_some_and(|t| t.starts_with("Write"))
    });
    input.set_text("half a thou");
    let a = view.vadjustment().unwrap();
    until("it scrolls", || {
        (a.upper() > a.page_size() + 60.0).then_some(())
    });
    a.set_value(60.0);
    settle(100);
    let top = top_line(&view);
    assert!(!top.contains("either that"), "it is scrolled: {top}");

    press(&gems(&window)[0], 3, 10.0, 10.0);
    choose(&window, "Open Mini Chat");
    let mini = until("it is a mini chat", || minis(&window).pop());
    until("its size", || {
        ((mini.width(), mini.height()) == (330, 300)).then_some(())
    });
    settle(300);
    assert!(gems(&window).is_empty());
    assert!(view.is_ancestor(&mini) && input.is_ancestor(&mini));
    assert_eq!(input.text(), "half a thou");
    assert_eq!(top_line(&view), top, "it scrolled");
    // The menu is all the pane has.
    get::<gtk::Button>(&window, "the menu", |b| {
        b.tooltip_text().as_deref() == Some("Close the menu")
    });

    button(&mini, "Return to the chat pane").emit_clicked();
    until("it is a gem", || (gems(&window).len() == 1).then_some(()));
    settle(300);
    assert!(minis(&window).is_empty());
    assert!(view.is_mapped() && !menu_button(&window).is_active());
    assert_eq!(input.text(), "half a thou");
    assert_eq!(top_line(&view), top, "it scrolled");

    chat.pop_out(&Topic::Room(ROOM_KEY.to_vec()));
    button(&minis(&window)[0], "Close").emit_clicked();
    until("it leaves", || {
        let parts = called::<strims_proto::network::v1::directory::FrontendPartRequest>(
            &calls,
            "Frontend.Part",
        );
        (minis(&window).is_empty() && parts.len() == 1).then_some(())
    });
    window.destroy();
}

fn mini_chats_count_while_minimized(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    let chat = shell.chat();
    // Its messages come after these.
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    chat.pop_out(&Topic::Room(ROOM_KEY.to_vec()));
    let mini = minis(&window)[0].clone();
    title(&mini).emit_clicked();
    let shown = |t: &str| (title(&mini).tooltip_text().as_deref() == Some(t)).then_some(());
    until("they are counted", || shown("test (19)"));
    until("its header alone", || {
        ((mini.width(), mini.height()) == (200, 32)).then_some(())
    });
    title(&mini).emit_clicked();
    until("they are read", || shown("test"));

    let jbpratt = Topic::Whisper(peer_key("jbpratt"));
    let read = || {
        called::<strims_proto::chat::v1::MarkWhispersReadRequest>(&calls, "MarkWhispersRead").len()
    };
    chat.open_whispers(peer_key("jbpratt"), "jbpratt");
    chat.pop_out(&jbpratt);
    let mini = minis(&window)[0].clone();
    title(&mini).emit_clicked();
    settle(100);
    let before = read();
    title(&mini).emit_clicked();
    until("the whispers are read", || (read() > before).then_some(()));
    window.destroy();
}

fn mini_chats_fit_the_bar(app: &adw::Application) {
    let (window, shell, _) = session(app, 1600, 700);
    let chat = shell.chat();
    for n in [101, 102, 103, 104] {
        chat.open_room(network_key(1), vec![n; 32], "test");
    }
    for n in [101, 102, 103] {
        chat.pop_out(&room(n));
    }
    settle(100);
    assert_eq!(minis(&window).len(), 3);
    let [newest, .., oldest] = &minis(&window)[..] else {
        panic!("three")
    };
    let x = |w: &gtk::Widget| w.compute_bounds(&window).unwrap().x();
    until("the oldest is by the chat", || {
        (x(oldest) - x(newest) >= 660.0).then_some(())
    });
    let newest = newest.clone();
    title(&newest).emit_clicked();

    // A minimized one takes a place too.
    window.set_default_size(1000, 700);
    until("one is left", || (minis(&window).len() == 1).then_some(()));
    assert_eq!(minis(&window)[0], newest);
    assert_eq!(gems(&window).len(), 3);
    assert!(gems(&window)[0].has_css_class("current"));

    // A bar hidden for a while has them still.
    chat.set_mini_kept(true);
    chat.mini_bar().set_visible(false);
    settle(200);
    assert!(!newest.is_mapped());
    chat.mini_bar().set_visible(true);
    chat.set_mini_kept(false);
    settle(200);
    assert!(newest.is_mapped() && minis(&window) == [newest.clone()]);

    // Nor does one that is back at once lose them.
    chat.mini_bar().set_visible(false);
    chat.mini_bar().set_visible(true);
    settle(200);
    assert_eq!(minis(&window), std::slice::from_ref(&newest));

    // Resized while it is hidden, it has those there is room for.
    chat.set_mini_kept(true);
    chat.mini_bar().set_visible(false);
    window.set_default_size(1600, 700);
    settle(200);
    chat.pop_out(&room(104));
    assert_eq!(minis(&window).len(), 1, "it has the room it had");
    let newest = minis(&window)[0].clone();
    chat.mini_bar().set_visible(true);
    chat.set_mini_kept(false);
    settle(200);
    chat.pop_out(&room(101));
    chat.pop_out(&room(102));
    settle(200);
    assert_eq!(minis(&window).len(), 3);
    assert_eq!(minis(&window)[2], newest);

    // Nor are there any beside a chat that fills the window.
    shell.toggle_full_chat();
    until("none is left", || minis(&window).is_empty().then_some(()));
    shell.toggle_full_chat();
    until("there is room", || {
        (chat.mini_bar().width() > 1000).then_some(())
    });
    settle(200);
    chat.pop_out(&room(104));
    assert_eq!(minis(&window).len(), 1);

    // Where there is no bar there are none.
    chat.mini_bar().set_visible(false);
    until("none is left", || minis(&window).is_empty().then_some(()));
    press(&gems(&window)[0], 3, 10.0, 10.0);
    let item = get::<gtk::Label>(&window, "the menu", |l| l.label() == "Open Mini Chat");
    assert!(!item.is_sensitive());
    window.destroy();
}

fn gems_have_a_menu(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    let chat = shell.chat();
    chat.open_room(network_key(1), vec![102; 32], "spoilers");
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    let badge = |n: usize| find::<gtk::Label>(&gems(&window)[n], &|l| l.has_css_class("badge"));
    until("a badge", || badge(0).map(|b| assert_eq!(b.label(), "19")));
    press(&gems(&window)[1], 3, 10.0, 10.0);
    let read = get::<gtk::Label>(&window, "the menu", |l| l.label() == "Mark as Read");
    assert!(!read.is_sensitive(), "nothing is unread");
    choose(&window, "Close");
    until("one is left", || (gems(&window).len() == 1).then_some(()));
    assert!(badge(0).is_none(), "the one before shows");

    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    chat.show(&room(102));
    until("a badge", || badge(1));
    press(&gems(&window)[1], 2, 10.0, 10.0);
    settle(100);
    press(&gems(&window)[1], 3, 10.0, 10.0);
    choose(&window, "Mark as Read");
    until("the badge goes", || badge(1).is_none().then_some(()));
    assert_eq!(gems(&window).len(), 2);
    window.destroy();
}

fn the_room_menu_closes(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    let shut = "Close the menu";
    // With nothing under the menu its button hides the pane.
    button(&window, shut).emit_clicked();
    settle(100);
    let chat = shell.chat();
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    settle(100);
    let toggle = menu_button(&window);
    assert!(!toggle.is_active());
    toggle.set_active(true);
    assert!(toggle.is_ancestor(chat.header()), "it stays by the gems");
    assert_eq!(
        chat.widget().first_child().as_ref(),
        Some(chat.header().upcast_ref())
    );
    let close = button(&window, shut);
    assert!(
        find::<gtk::TextView>(&window, &|t| t.is_mapped()).is_some(),
        "the chat stays under it"
    );
    close.emit_clicked();
    until("its button", || (!toggle.is_active()).then_some(()));

    toggle.set_active(true);
    settle(100);
    press(&window, 0, 1200.0, 300.0);
    assert!(toggle.is_active(), "a press in it");
    press(&window, 0, 400.0, 300.0);
    assert!(!toggle.is_active(), "a press beside it");
    window.destroy();
}

fn whispers_are_deleted_from_a_menu(app: &adw::Application) {
    let window = story(app, "Chat/Menu Whispers");
    let row = |name: &str| find::<adw::ActionRow>(&window, &|r| r.is_mapped() && r.title() == name);
    until("the people", || row("Nept"));
    let jbpratt = row("jbpratt").unwrap();
    let says = |text: &str| find::<gtk::Label>(&jbpratt, &|l| l.label() == text).is_some();
    assert!(says("2"));
    assert!(find::<gtk::Widget>(&jbpratt, &|w| w.has_css_class("online")).is_some());
    let mut names = 0;
    let mut next = row("jbpratt")
        .and_then(|r| r.parent())
        .unwrap()
        .first_child();
    while let Some(r) = next {
        names += 1;
        next = r.next_sibling();
    }
    assert_eq!(names, 2, "the threads");
    let people = row("Nept").and_then(|r| r.parent()).unwrap();
    assert!(find::<adw::ActionRow>(&people, &|r| r.title() == "jbpratt").is_none());

    press(&jbpratt, 3, 30.0, 10.0);
    choose(&window, "Delete Whispers…");
    get::<adw::AlertDialog>(&window, "it asks", |_| true).force_close();
    settle(50);
    window.destroy();
}

/// The composer, and its menu once open.
fn open_emotes(window: &adw::ApplicationWindow, tip: &str) -> (gtk::Entry, gtk::Popover) {
    let button = get::<gtk::MenuButton>(window, tip, |b| b.tooltip_text().as_deref() == Some(tip));
    button.popup();
    let popover = button.popover().unwrap();
    until("the menu", || {
        let grid = find::<gtk::Fixed>(&popover, &|_| true)?;
        (grid.height() > 1000).then_some(())
    });
    let input = find::<gtk::Entry>(&button.parent().unwrap(), &|_| true).unwrap();
    (input, popover)
}

fn cells(menu: &gtk::Popover) -> Vec<gtk::Button> {
    fn walk(w: &gtk::Widget, found: &mut Vec<gtk::Button>) {
        for w in std::iter::successors(w.first_child(), |w| w.next_sibling()) {
            match w.downcast_ref::<gtk::Button>() {
                Some(b) if b.has_css_class("cell") => found.push(b.clone()),
                _ => walk(&w, found),
            }
        }
    }
    let mut found = Vec::new();
    walk(menu.upcast_ref(), &mut found);
    found
}

/// The cell that shows this name in the footer.
fn cell(menu: &gtk::Popover, name: &str) -> Option<gtk::Button> {
    cells(menu).into_iter().find(|c| {
        for controller in c.observe_controllers().iter::<glib::Object>() {
            if let Some(m) = controller.ok().and_downcast::<gtk::EventControllerMotion>() {
                m.emit_by_name::<()>("enter", &[&1.0f64, &1.0f64]);
            }
        }
        find::<gtk::Label>(menu, &|l| l.label() == name).is_some()
    })
}

fn search_emotes(menu: &gtk::Popover, query: &str) {
    find::<gtk::SearchEntry>(menu, &|_| true)
        .unwrap()
        .set_text(query);
}

fn emotes_are_picked(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    until("the emotes", || {
        chat_text(&window).contains("7×").then_some(())
    });
    let (input, menu) = open_emotes(&window, "Emotes");
    let count = cells(&menu).len();
    assert!(count < 250, "{count} cells for what is in view");
    assert!(cell(&menu, "by memer").is_some(), "who made it");

    // Labels are searched as names are.
    search_emotes(&menu, "animated");
    until("those found", || (cells(&menu).len() < 10).then_some(()));
    assert!(cell(&menu, "NODDERS").is_some());
    search_emotes(&menu, "comfyd");
    let dog = until("the emote", || {
        (cells(&menu).len() == 1)
            .then(|| cell(&menu, "ComfyDog"))
            .flatten()
    });
    dog.emit_clicked();
    until("it is inserted", || {
        (input.text() == "ComfyDog ").then_some(())
    });
    until("it closes", || (!menu.is_visible()).then_some(()));

    let (_, menu) = open_emotes(&window, "Emotes");
    search_emotes(&menu, "outtie");
    let wave = until("the emoji", || {
        (cells(&menu).len() == 1)
            .then(|| cell(&menu, "waving hand"))
            .flatten()
    });
    wave.emit_clicked();
    wave.emit_clicked();
    let sent = until("it is sent", || {
        called::<strims_proto::chat::v1::ClientSendMessageRequest>(&calls, "ClientSendMessage")
            .pop()
    });
    assert_eq!(sent.body, "👋");
    assert_eq!(input.text(), "ComfyDog ", "what was typed stays");
    settle(300);
    assert_eq!(input.text(), "ComfyDog ");
    window.destroy();
}

fn emotes_are_picked_with_keys(app: &adw::Application) {
    use gtk::gdk::{Key, ModifierType};
    let (window, shell, calls) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    until("the emotes", || {
        chat_text(&window).contains("7×").then_some(())
    });
    let (input, menu) = open_emotes(&window, "Emotes");
    let name = || {
        let focused = gtk::prelude::GtkWindowExt::focus(&window)?;
        focused.has_css_class("cell").then_some(())?;
        // The footer's.
        let preview = find::<gtk::Box>(&menu, &|b| b.has_css_class("preview"))?;
        let text = preview.last_child()?.first_child()?;
        Some(text.downcast::<gtk::Label>().ok()?.label().to_string())
    };
    let grid = find::<gtk::Fixed>(&menu, &|_| true).unwrap();
    let key = |key: Key| type_key(&grid, key, ModifierType::empty());
    let search = find::<gtk::SearchEntry>(&menu, &|_| true).unwrap();
    type_key(&search, Key::Down, ModifierType::empty());
    assert_eq!(name().as_deref(), Some("AngelThump"));
    key(Key::Right);
    assert_eq!(name().as_deref(), Some("AYAYA"));
    key(Key::End);
    assert_eq!(name().as_deref(), Some("flag: Wales"));
    // The icons follow.
    settle(100);
    let icon = |tip: &str| {
        let tip = tip.to_owned();
        find::<gtk::Button>(&menu, &|b| b.tooltip_text().as_deref() == Some(&tip)).unwrap()
    };
    assert!(icon("Flags").has_css_class("current"));
    icon("Food & drink").emit_clicked();
    until("its section", || {
        icon("Food & drink").has_css_class("current").then_some(())
    });
    key(Key::Home);
    key(Key::Down);
    key(Key::Up);
    assert_eq!(name().as_deref(), Some("AngelThump"));

    type_key(&grid, Key::Return, ModifierType::SHIFT_MASK);
    type_key(&grid, Key::Return, ModifierType::SHIFT_MASK);
    assert_eq!(input.text(), "AngelThump AngelThump ");
    settle(50);
    assert!(menu.is_visible());
    type_key(&grid, Key::Return, ModifierType::CONTROL_MASK);
    until("it closes", || (!menu.is_visible()).then_some(()));
    until("it is sent", || {
        called::<strims_proto::chat::v1::ClientSendMessageRequest>(&calls, "ClientSendMessage")
            .pop()
    });
    window.destroy();
}

fn emoji_have_skin_tones(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    shell.chat().open_whispers(peer_key("jbpratt"), "jbpratt");
    let (_, menu) = open_emotes(&window, "Emoji");
    assert!(cell(&menu, "PEPE").is_none(), "whispers have no emotes");
    pick_tone(&menu, "Dark");
    let saved = until("it is saved", || {
        called::<strims_proto::chat::v1::SetUiConfigRequest>(&calls, "SetUIConfig").pop()
    });
    let config = saved.ui_config.unwrap();
    assert_eq!(config.emoji_skin_tone, "\u{1f3ff}");
    assert_eq!(config.max_lines, 1024, "the rest stays");
    window.destroy();
}

fn a_press_beside_the_emotes_closes_them(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    focus_window(&window);
    let button = get::<gtk::MenuButton>(&window, "Emotes", |b| {
        b.tooltip_text().as_deref() == Some("Emotes")
    });
    let popover = button.popover().unwrap();
    let away = || {
        click_at(400.0, 400.0);
        until("the menu closes", || (!popover.is_visible()).then_some(()));
    };
    let open = || {
        let at = button.compute_bounds(&window).unwrap().center();
        click_at(at.x(), at.y());
        until("the menu", || {
            let grid = find::<gtk::Fixed>(&popover, &|_| true)?;
            (grid.height() > 1000).then_some(())
        });
        settle(300);
    };
    open();
    away();

    // Its tones shown and closed again, each way they are.
    let tones = || find::<gtk::Button>(&popover, &|b| b.tooltip_text().as_deref() == Some("Dark"));
    let shown = || tones().is_some_and(|b| b.is_mapped());
    let press_on = |w: gtk::Widget| {
        let native = w.native().unwrap();
        let popup = native
            .surface()
            .unwrap()
            .downcast::<gtk::gdk::Popup>()
            .unwrap();
        let (dx, dy) = native.surface_transform();
        let at = w.compute_bounds(&native).unwrap().center();
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        click_at(
            at.x() + dx as f32 + popup.position_x() as f32,
            at.y() + dy as f32 + popup.position_y() as f32,
        );
    };
    let press = |tip: &str| {
        press_on(get(&popover, tip, |w: &gtk::Widget| {
            w.tooltip_text().as_deref() == Some(tip)
        }));
    };
    for close in ["Skin tone", "Dark", "Escape", "Beside"] {
        open();
        press("Skin tone");
        until("the tones", || shown().then_some(()));
        settle(300);
        match close {
            "Escape" => {
                xdo(&["key", close]);
            }
            "Beside" => {
                press_on(
                    find::<gtk::SearchEntry>(&popover, &|_| true)
                        .unwrap()
                        .upcast(),
                );
            }
            tip => press(tip),
        }
        until("they close", || (!shown()).then_some(()));
        settle(300);
        assert!(popover.is_visible(), "the menu stays after {close}");
        away();
    }
    window.destroy();
}

/// A real click, on a window at the display's corner.
pub fn click_at(x: f32, y: f32) {
    let (x, y) = (x.round().to_string(), y.round().to_string());
    xdo(&["mousemove", &x, &y]);
    xdo(&["click", "1"]);
}

fn a_long_name_is_cut(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    shell.chat().open_whispers(peer_key("jbpratt"), "jbpratt");
    let (_, menu) = open_emotes(&window, "Emoji");
    let width = menu.width();
    let name = "hand with index finger and thumb crossed";
    search_emotes(&menu, name);
    until("it is found", || cell(&menu, name).map(|_| ()));
    let label = get::<gtk::Label>(&menu, "its name", |l| l.label() == name);
    until("it is cut", || {
        (label.width() > 100 && label.layout().is_ellipsized()).then_some(())
    });
    assert_eq!(menu.width(), width);
    window.destroy();
}

fn a_name_has_a_menu(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    let chat = shell.chat();
    chat.open_room(network_key(2), ROOM_KEY.to_vec(), "test");
    let place = || {
        until("the messages are placed", || {
            let view = find::<gtk::TextView>(&window, &|t| t.is_mapped())?;
            let at = view.buffer().start_iter();
            let (at, _) = at.forward_search("7×", gtk::TextSearchFlags::TEXT_ONLY, None)?;
            (view.iter_location(&at).y() > 300).then_some(())
        });
    };
    place();
    open_user_menu(&window, "Nept");
    let blue = button(&window, "Tag blue");
    // One key's step from the next.
    assert!(blue.grab_focus());
    until("the menu is laid out", || (blue.width() > 0).then_some(()));
    let menu = blue.ancestor(gtk::PopoverMenu::static_type()).unwrap();
    menu.emit_by_name::<()>("move-focus", &[&gtk::DirectionType::Right]);
    assert!(button(&window, "Tag yellow").has_focus());
    blue.emit_clicked();
    let tag = until("the tag", || {
        called::<strims_proto::chat::v1::TagRequest>(&calls, "ChatFrontend.Tag").pop()
    });
    assert_eq!((tag.alias.as_str(), tag.color.as_str()), ("Nept", "blue"));
    assert_eq!(tag.network_key, network_key(2));

    // A whisper goes over the room's network.
    settle(100);
    open_user_menu(&window, "Nept");
    choose(&window, "Whisper");
    until("the whispers", || (gems(&window).len() == 2).then_some(()));
    let input = get::<gtk::Entry>(&window, "the composer", |e| {
        e.placeholder_text().is_some_and(|t| t.starts_with("Write"))
    });
    input.set_text("hi");
    input.emit_activate();
    let whisper = until("the whisper", || {
        called::<WhisperRequest>(&calls, "Frontend.Whisper").pop()
    });
    assert_eq!(whisper.network_key, network_key(2));

    // Its window can go under it.
    chat.show(&Topic::Room(ROOM_KEY.to_vec()));
    place();
    open_user_menu(&window, "Nept");
    button(&window, "Tag red");
    window.destroy();
    settle(50);
}

fn the_user_menu_shows_the_stream(app: &adw::Application) {
    let window = story(app, "Chat/User Menu");
    let card = get::<gtk::Button>(&window, "the stream", |b| b.has_css_class("stream-card"));
    for text in ["Alphamaxnova1", "Stroll through Kyoto at night", "1.2K"] {
        assert!(
            find::<gtk::Label>(&card, &|l| l.label() == text).is_some(),
            "{text}"
        );
    }
    assert!(button(&window, "Tagged purple").has_css_class("current"));
    window.destroy();

    let window = story(app, "Chat/User Menu Nothing Watched");
    let clear = button(&window, "Clear the tag");
    assert!(!clear.is_sensitive(), "there is none");
    assert!(
        find::<gtk::Button>(&window, &|b| b.has_css_class("stream-card")
            && b.is_visible())
        .is_none()
    );
    window.destroy();
}

fn composer(root: &impl IsA<gtk::Widget>) -> gtk::Entry {
    get::<gtk::Entry>(root, "the composer", |e| {
        e.placeholder_text().is_some_and(|t| t.starts_with("Write"))
    })
}

fn say(root: &impl IsA<gtk::Widget>, body: &str) {
    let input = composer(root);
    input.set_text(body);
    input.emit_activate();
}

fn the_mini_bar_lets_clicks_by(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    let chat = shell.chat();
    // As the content's overlay, over a button.
    let bar = chat.mini_bar();
    bar.unparent();
    let under = gtk::Button::with_label("under");
    let overlay = gtk::Overlay::builder().child(&under).build();
    bar.set_valign(gtk::Align::End);
    overlay.add_overlay(bar);
    let content = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1000)
        .default_height(600)
        .content(&overlay)
        .build();
    content.present();
    until("the bar has its width", || {
        (bar.is_mapped() && bar.width() >= 900).then_some(())
    });
    settle(100);
    for n in [101, 102] {
        chat.open_room(network_key(1), vec![n; 32], "test");
        chat.pop_out(&room(n));
    }
    until("the chats are placed", || {
        (bar.height() == 300 && minis(bar).len() == 2 && minis(bar)[0].width() == 330).then_some(())
    });
    settle(100);
    let bottom = f64::from(overlay.height());
    let at = |x: f64, y: f64| overlay.pick(x, y, gtk::PickFlags::DEFAULT).unwrap();
    let over = |w: gtk::Widget| w == under || w.is_ancestor(&under);
    assert!(
        over(at(100.0, bottom - 50.0)),
        "beside them: {:?}",
        at(100.0, bottom - 50.0)
    );
    let newest = &minis(bar)[0];
    let left = newest.compute_bounds(&overlay).unwrap();
    let (x, y) = (f64::from(left.x()) + 100.0, f64::from(left.y()));
    assert_eq!(f64::from(left.height()) + y, bottom, "it is at the bottom");
    assert!(at(x, y + 150.0).is_ancestor(newest));
    title(newest).emit_clicked();
    until("it is minimized", || (newest.height() == 32).then_some(()));
    settle(50);
    let left = newest.compute_bounds(&overlay).unwrap();
    let x = f64::from(left.x()) + 100.0;
    assert!(
        over(at(x, bottom - 200.0)),
        "above it: {:?}",
        at(x, bottom - 200.0)
    );
    assert!(at(x, bottom - 15.0).is_ancestor(newest));
    content.destroy();
    window.destroy();
}

fn mini_chats_have_one_size(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    let chat = shell.chat();
    let key = vec![7; 32];
    chat.open_whispers(key.clone(), &"a name far too long for its chat ".repeat(8));
    chat.pop_out(&Topic::Whisper(key));
    let mini = minis(&window)[0].clone();
    until("it is placed", || (mini.width() > 0).then_some(()));
    settle(100);
    assert_eq!((mini.width(), mini.height()), (330, 300));
    title(&mini).emit_clicked();
    settle(300);
    assert_eq!((mini.width(), mini.height()), (200, 32));

    // What a command says doesn't stretch it.
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    chat.pop_out(&Topic::Room(ROOM_KEY.to_vec()));
    let mini = minis(&window)[0].clone();
    settle(100);
    say(&mini, "/help");
    settle(300);
    assert_eq!((mini.width(), mini.height()), (330, 300));
    assert!(composer(&mini).is_mapped());
    let bounds = composer(&mini).compute_bounds(&mini).unwrap();
    assert!(bounds.y() + bounds.height() <= 300.0, "{bounds:?}");
    window.destroy();
}

fn a_closed_chat_is_left(app: &adw::Application) {
    use strims_proto::network::v1::directory::FrontendPartRequest;
    // It closes while the directory has yet to answer.
    let open = Rc::new(RefCell::new(None::<Shell>));
    let (window, shell, calls) = session_with(app, 1372, 900, {
        let open = open.clone();
        move |method| {
            if method.ends_with("Frontend.Join")
                && let Some(shell) = open.take()
            {
                shell.chat().close(&Topic::Room(ROOM_KEY.to_vec()));
            }
            fixtures::answer(World::Full, method)
        }
    });
    open.replace(Some(shell.clone()));
    let chat = shell.chat();
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    until("it is closed", || open.borrow().is_none().then_some(()));
    until("it is left", || {
        (called::<FrontendPartRequest>(&calls, "Frontend.Part").len() == 1).then_some(())
    });

    // Whispers go though their thread closes.
    chat.open_whispers(peer_key("Nept"), "Nept");
    say(&window, "bye");
    chat.close(&Topic::Whisper(peer_key("Nept")));
    until("the whisper goes", || {
        called::<WhisperRequest>(&calls, "Frontend.Whisper")
            .pop()
            .map(|w| assert_eq!((w.body.as_str(), w.network_key), ("bye", network_key(2))))
    });
    settle(100);
    assert_eq!(
        called::<WhisperRequest>(&calls, "Frontend.Whisper").len(),
        1
    );
    window.destroy();
}

fn whispers_follow_the_peer(app: &adw::Application) {
    use strims_proto::network::v1::directory::frontend_get_users_response::{Alias, User};
    use strims_proto::network::v1::directory::{FrontendGetUsersResponse, Network};
    let on = Rc::new(Cell::new(2));
    let (window, shell, calls) = session_with(app, 1372, 900, {
        let on = on.clone();
        move |method| {
            if !method.ends_with("Frontend.GetUsers") {
                return fixtures::answer(World::Full, method);
            }
            let id = on.get();
            Reply::value(&FrontendGetUsersResponse {
                users: vec![User {
                    peer_key: peer_key("Nept"),
                    aliases: vec![Alias {
                        alias: "Nept".into(),
                        network_ids: vec![id],
                    }],
                }],
                networks: [(
                    id,
                    Network {
                        id,
                        name: String::new(),
                        key: network_key(id),
                    },
                )]
                .into(),
            })
        }
    });
    shell.chat().open_whispers(peer_key("Nept"), "Nept");
    for (n, network) in [2, 3].into_iter().enumerate() {
        on.set(network);
        say(&window, "hi");
        let sent = until("the whisper", || {
            called::<WhisperRequest>(&calls, "Frontend.Whisper")
                .get(n)
                .cloned()
        });
        assert_eq!(sent.network_key, network_key(network));
    }
    window.destroy();
}

fn pick_tone(menu: &gtk::Popover, tone: &str) {
    let tones = find::<gtk::ToggleButton>(menu, &|_| true).unwrap();
    tones.set_active(true);
    get::<gtk::Button>(menu, "a tone", |b| {
        b.tooltip_text().as_deref() == Some(tone)
    })
    .emit_clicked();
}

fn emotes_can_be_held_still(app: &adw::Application) {
    use strims_proto::chat::v1::SetUiConfigRequest;
    use strims_proto::chat::v1::ui_config::AnimateEmotes;
    let (window, _shell, calls) = session(app, 1372, 900);
    let stack = get::<adw::ViewStack>(&window, "the menu's pages", |s| {
        s.child_by_name("settings").is_some()
    });
    stack.set_visible_child_name("settings");
    let row = get::<adw::ComboRow>(&window, "the setting", |r| r.title() == "Animate emotes");
    settle(100);
    assert_eq!(row.selected(), 0, "it follows the system");
    row.set_selected(2);
    let saved = until("it is saved", || {
        called::<SetUiConfigRequest>(&calls, "SetUIConfig").pop()
    });
    let config = saved.ui_config.unwrap();
    assert_eq!(config.animate_emotes(), AnimateEmotes::Never);
    assert!(config.animate_forever, "the rest stays");
    settle(100);
    assert_eq!(called::<SetUiConfigRequest>(&calls, "SetUIConfig").len(), 1);
    window.destroy();
}

fn chat_settings_keep_each_other(app: &adw::Application) {
    use strims_proto::chat::v1::SetUiConfigRequest;
    let (window, shell, calls) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    settle(200);
    let (_, menu) = open_emotes(&window, "Emotes");
    pick_tone(&menu, "Dark");
    menu.popdown();
    // Before the node says it has the tone.
    say(&window, "/maxlines 64");
    let saved = until("both are saved", || {
        let saved = called::<SetUiConfigRequest>(&calls, "SetUIConfig");
        (saved.len() == 2).then(|| saved[1].ui_config.clone().unwrap())
    });
    assert_eq!(
        (saved.emoji_skin_tone.as_str(), saved.max_lines),
        ("\u{1f3ff}", 64)
    );
    window.destroy();
}

fn quick_clicks_all_count(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    settle(300);
    let (input, menu) = open_emotes(&window, "Emotes");
    let (a, b) = (
        cell(&menu, "AngelThump").unwrap(),
        cell(&menu, "AYAYA").unwrap(),
    );
    a.emit_clicked();
    b.emit_clicked();
    until("both are in", || {
        (input.text() == "AngelThump AYAYA ").then_some(())
    });
    until("it closes", || (!menu.is_visible()).then_some(()));
    // Closed at once, a click still counts.
    let (_, menu) = open_emotes(&window, "Emotes");
    cell(&menu, "AngelThump").unwrap().emit_clicked();
    menu.popdown();
    until("it is in", || {
        (input.text() == "AngelThump AYAYA AngelThump ").then_some(())
    });
    settle(300);
    assert_eq!(input.text(), "AngelThump AYAYA AngelThump ");
    let sent = called::<strims_proto::chat::v1::ClientSendMessageRequest>(&calls, "SendMessage");
    assert!(sent.is_empty());
    window.destroy();
}

fn the_stream_card_opens_it(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    until("the messages", || {
        let view = find::<gtk::TextView>(&window, &|t| t.is_mapped())?;
        let at = view.buffer().start_iter();
        let (at, _) = at.forward_search("7×", gtk::TextSearchFlags::TEXT_ONLY, None)?;
        (view.iter_location(&at).y() > 300).then_some(())
    });
    settle(300);
    open_user_menu(&window, "soadsoap");
    let card = get::<gtk::Button>(&window, "the stream", |b| b.has_css_class("stream-card"));
    let menu = card.ancestor(gtk::PopoverMenu::static_type()).unwrap();
    card.emit_clicked();
    until("it plays", || shell.player().is_open().then_some(()));
    until("the menu closes", || (!menu.is_visible()).then_some(()));
    shell.player().close();
    window.destroy();
}

/// Its emotes are drawn as they come: decoding all in view first would hold up
/// the window.
fn emotes_draw_after_the_menu(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    shell
        .chat()
        .open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    settle(300);
    let (_, menu) = open_emotes(&window, "Emotes");
    let pictures: Vec<EmotePicture> = cells(&menu)
        .iter()
        .filter_map(|c| c.child().and_downcast())
        .collect();
    assert_eq!(pictures.len(), 16);
    until("they are drawn", || {
        pictures.iter().all(EmotePicture::is_drawn).then_some(())
    });
    // Closed, it leaves the stage.
    let weak: Vec<_> = pictures.iter().map(|p| p.downgrade()).collect();
    drop(pictures);
    menu.popdown();
    until("they are gone", || {
        weak.iter().all(|p| p.upgrade().is_none()).then_some(())
    });
    window.destroy();
}

fn chats_are_freed(app: &adw::Application) {
    let mut leaks = Vec::new();
    for name in [
        "Chat/Menu Whispers",
        "Chat/Whispers Row Menu",
        "Chat/Gem Menu",
        "Chat/User Menu",
        "Chat/Emoji",
        "Chat/Mini Chats",
    ] {
        let window = story(app, name);
        settle(500);
        let left = Rc::new(Cell::new(0));
        let mut kinds = Vec::new();
        fn walk(w: &gtk::Widget, f: &mut dyn FnMut(&gtk::Widget)) {
            f(w);
            for w in std::iter::successors(w.first_child(), |w| w.next_sibling()) {
                walk(&w, f);
            }
        }
        walk(window.upcast_ref(), &mut |w| {
            if w.is::<gtk::TextView>()
                || w.is::<gtk::Stack>()
                || w.is::<adw::ActionRow>()
                || w.is::<gtk::Popover>()
            {
                let gone = Rc::new(Cell::new(false));
                kinds.push((w.type_().name(), gone.clone()));
                left.set(left.get() + 1);
                w.add_weak_ref_notify_local(move || gone.set(true));
            }
        });
        assert!(left.get() > 0);
        window.destroy();
        drop(window);
        settle(500);
        for (kind, gone) in kinds {
            if !gone.get() {
                leaks.push(format!("{name}: {kind}"));
            }
        }
    }
    assert!(leaks.is_empty(), "leaked: {leaks:#?}");
}

fn gems_stay_as_they_change(app: &adw::Application) {
    let (window, shell, _) = session(app, 1372, 900);
    let chat = shell.chat();
    for n in [101, 102, 103] {
        chat.open_room(network_key(1), vec![n; 32], "test");
    }
    // As their messages come a press or the focus on one stays on it.
    let before = gems(&window);
    assert!(before[1].grab_focus());
    let badge = |gem: &gtk::Button| find::<gtk::Label>(gem, &|l| l.has_css_class("badge"));
    until("a badge", || badge(&before[1]));
    assert_eq!(gems(&window), before);
    assert!(before[1].has_focus());

    chat.close(&room(101));
    settle(50);
    assert_eq!(gems(&window), before[1..]);
    assert!(before[1].has_focus());
    chat.close(&room(102));
    settle(50);
    assert!(before[2].has_focus(), "the next has it");
    window.destroy();
}

fn the_whispers_keep_the_focus(app: &adw::Application) {
    let (window, _shell, _) = session(app, 1372, 900);
    let pages = get::<adw::ViewStack>(&window, "the menu", |_| true);
    pages.set_visible_child_name("whispers");
    let row = |name: &str| get::<adw::ActionRow>(&window, name, |r| r.title() == name);
    row("Nept");
    settle(300);
    let first = row("tahley");
    // It asks who is on again.
    pages.set_visible_child_name("rooms");
    pages.set_visible_child_name("whispers");
    assert!(first.grab_focus());
    until("the rows are new", || {
        first.parent().is_none().then_some(())
    });
    assert!(row("tahley").has_focus());
    window.destroy();
}

fn refused_settings_are_undone(app: &adw::Application) {
    let (window, _shell, _) = session_with(app, 1372, 900, |method| {
        if method.ends_with("SetUIConfig") {
            return Reply::Error(ApiError::new("no room"));
        }
        fixtures::answer(World::Full, method)
    });
    let pages = get::<adw::ViewStack>(&window, "the menu", |_| true);
    pages.set_visible_child_name("settings");
    let time = get::<adw::SwitchRow>(&window, "a setting", |r| r.title() == "Show time");
    let was = time.is_active();
    time.set_active(!was);
    assert_ne!(time.is_active(), was);
    until("it is undone", || (time.is_active() == was).then_some(()));
    get::<gtk::Label>(&window, "it says why", |l| {
        l.label() == "Couldn't save the chat settings: No room"
    });
    window.destroy();
}

fn logging_out_leaves_the_chats(app: &adw::Application) {
    use strims_proto::network::v1::directory::FrontendPartRequest;
    let (window, shell, calls) = session(app, 1372, 900);
    let chat = shell.chat();
    chat.open_room(network_key(1), vec![102; 32], "spoilers");
    chat.pop_out(&room(102));
    chat.open_room(network_key(1), ROOM_KEY.to_vec(), "test");
    chat.open_whispers(peer_key("Nept"), "Nept");
    settle(300);
    say(chat.widget(), "bye");
    chat.show(&Topic::Room(ROOM_KEY.to_vec()));
    let button = get::<gtk::MenuButton>(chat.widget(), "the emotes", |b| {
        b.tooltip_text().as_deref() == Some("Emotes")
    });
    button.popup();
    let gone = Rc::new(Cell::new(0));
    let views = [
        chat.widget().clone().upcast::<gtk::Widget>(),
        chat.mini_bar().clone().upcast(),
        minis(&window)[0].clone(),
        button.popover().unwrap().upcast(),
        button.clone().upcast(),
    ];
    let count = views.len();
    for view in &views {
        let gone = gone.clone();
        view.add_weak_ref_notify_local(move || gone.set(gone.get() + 1));
    }
    drop((views, button));

    shell.close();
    drop(shell);
    window
        .content()
        .and_downcast::<adw::ToastOverlay>()
        .unwrap()
        .set_child(Some(&gtk::Label::new(Some("bye"))));
    until("the views go", || (gone.get() == count).then_some(()));
    let sent = called::<WhisperRequest>(&calls, "Frontend.Whisper");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        called::<FrontendPartRequest>(&calls, "Frontend.Part").len(),
        2
    );
    window.destroy();
}
