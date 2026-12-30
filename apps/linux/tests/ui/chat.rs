// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, ROOM_KEY, World, network_key, peer_key};
use strims_linux::stories::{open_user_menu, press, type_key};
use strims_linux::ui::Ctx;
use strims_linux::ui::chat::Topic;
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
    (
        "whispers_are_deleted_from_a_menu",
        whispers_are_deleted_from_a_menu,
    ),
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
    let calls = Calls::default();
    let api = Api::mock({
        let calls = calls.clone();
        move |method, req| {
            calls.borrow_mut().push((method.to_owned(), req.to_vec()));
            fixtures::answer(World::Full, method)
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
    let (window, shell, _) = session(app, 1600, 900);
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
    window.set_default_size(1000, 900);
    until("one is left", || (minis(&window).len() == 1).then_some(()));
    assert_eq!(minis(&window)[0], newest);
    assert_eq!(gems(&window).len(), 3);
    assert!(gems(&window)[0].has_css_class("current"));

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
    let tones = find::<gtk::MenuButton>(&menu, &|_| true).unwrap();
    tones.popup();
    let tones = tones.popover().unwrap();
    get::<gtk::Button>(&tones, "a tone", |b| {
        b.tooltip_text().as_deref() == Some("Dark")
    })
    .emit_clicked();
    let saved = until("it is saved", || {
        called::<strims_proto::chat::v1::SetUiConfigRequest>(&calls, "SetUIConfig").pop()
    });
    let config = saved.ui_config.unwrap();
    assert_eq!(config.emoji_skin_tone, "\u{1f3ff}");
    assert_eq!(config.max_lines, 1024, "the rest stays");
    window.destroy();
}

fn a_name_has_a_menu(app: &adw::Application) {
    let (window, shell, calls) = session(app, 1372, 900);
    let chat = shell.chat();
    chat.open_room(network_key(3), ROOM_KEY.to_vec(), "test");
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
    assert_eq!(tag.network_key, network_key(3));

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
    assert_eq!(whisper.network_key, network_key(3));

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
