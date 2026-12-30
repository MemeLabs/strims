// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use strims_linux::share;
use strims_linux::stories::fixtures::{self, World};
use strims_linux::ui::shell::Shell;
use strims_linux::ui::{Ctx, Go};
use strims_proto::network::v1::directory::listing::{Content, Embed};

use super::*;

pub const TESTS: &[Test] = &[
    (
        "tiles_show_a_count_of_0_and_no_empty_lines",
        tiles_show_a_count_of_0_and_no_empty_lines,
    ),
    (
        "search_drops_down_over_the_page",
        search_drops_down_over_the_page,
    ),
    ("search_is_worked_by_keys", search_is_worked_by_keys),
    (
        "search_offers_a_pasted_url_on_each_network",
        search_offers_a_pasted_url_on_each_network,
    ),
    ("a_pasted_url_opens_at_once", a_pasted_url_opens_at_once),
    (
        "a_search_keeps_its_choice_as_listings_come",
        a_search_keeps_its_choice_as_listings_come,
    ),
    (
        "a_search_that_is_left_stays_closed",
        a_search_that_is_left_stays_closed,
    ),
    (
        "a_result_reads_channel_then_network",
        a_result_reads_channel_then_network,
    ),
    ("a_search_decodes_a_logo_once", a_search_decodes_a_logo_once),
    ("a_line_is_one_line", a_line_is_one_line),
];

fn shows(root: &impl IsA<gtk::Widget>, text: &str) -> bool {
    find::<gtk::Label>(root, &|l| l.label() == text && l.is_mapped()).is_some()
}

/// The results that show, a row's lines each.
fn results(entry: &gtk::SearchEntry) -> Vec<String> {
    let Some(list) = find::<gtk::ListBox>(entry, &|l| l.is_mapped()) else {
        return Vec::new();
    };
    (0..)
        .map_while(|i| list.row_at_index(i))
        .map(|row| {
            let lines = RefCell::new(Vec::new());
            find::<gtk::Label>(&row, &|l| {
                let marks = ['\u{200e}', '\u{2068}', '\u{2069}'];
                lines.borrow_mut().push(l.label().replace(marks, ""));
                false
            });
            lines.take().join(" / ")
        })
        .collect()
}

fn selected(entry: &gtk::SearchEntry) -> Option<i32> {
    let list = find::<gtk::ListBox>(entry, &|l| l.is_mapped())?;
    list.selected_row().map(|r| r.index())
}

fn in_entry(entry: &gtk::SearchEntry) -> bool {
    entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
}

/// Presses a key as a keyboard does.
fn press(key: &str) {
    let done = Command::new("xdotool").args(["key", key]).status();
    assert!(done.unwrap().success(), "{key}");
}

/// Clicks the display where `widget`'s bottom is, `below` it.
fn click_below(widget: &impl IsA<gtk::Widget>, below: f64) {
    let native = widget.native().unwrap();
    let at = gtk::graphene::Point::new(
        widget.width() as f32 / 2.0,
        widget.height() as f32 + below as f32,
    );
    let at = widget.compute_point(&native, &at).unwrap();
    let (dx, dy) = native.surface_transform();
    let (x, y) = (f64::from(at.x()) + dx, f64::from(at.y()) + dy);
    let done = Command::new("xdotool")
        .args(["mousemove", &x.round().to_string(), &y.round().to_string()])
        .args(["click", "1"])
        .status();
    assert!(done.unwrap().success());
}

fn search(shell: &Shell, root: &impl IsA<gtk::Widget>, query: &str) -> gtk::SearchEntry {
    let entry = get::<gtk::SearchEntry>(root, "search", |_| true);
    shell.focus_search();
    entry.set_text(query);
    entry
}

fn a_shell(app: &adw::Application, world: World) -> (adw::ApplicationWindow, Ctx, Shell) {
    let toasts = adw::ToastOverlay::new();
    let api = fixtures::api(world);
    let prefs = strims_linux::store::Store::new(Prefs::default());
    let key = fixtures::OWN_KEY.to_vec();
    let ctx = Ctx::new(api, "slug".into(), key, prefs, &toasts);
    let shell = Shell::new(&ctx);
    toasts.set_child(Some(shell.widget()));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .content(&toasts)
        .default_width(1372)
        .default_height(900)
        .build();
    window.present();
    until("the window shows", || window.is_mapped().then_some(()));
    until("networks", || {
        (!ctx.networks.get().is_empty()).then_some(())
    });
    (window, ctx, shell)
}

fn tiles_show_a_count_of_0_and_no_empty_lines(app: &adw::Application) {
    let window = story(app, "Layout/Directory");
    let channel = get::<gtk::Label>(&window, "the untitled stream", |l| l.label() == "nothumb");
    let tile = channel.ancestor(gtk::FlowBoxChild::static_type()).unwrap();
    assert!(shows(&tile, "0"));
    assert!(!shows(&tile, ""));
    assert!(!shows(&tile, "Untitled"));
    assert!(find::<gtk::Label>(&tile, &|l| l.is_mapped() && l.label().contains("view")).is_none());
    window.destroy();
}

fn search_drops_down_over_the_page(app: &adw::Application) {
    let (window, ctx, shell) = a_shell(app, World::Full);
    until("streams", || shows(&window, "Ferret cam").then_some(()));
    let entry = search(&shell, &window, "SPEED");
    until("another network's stream", || {
        (results(&entry) == ["Any% practice, then races / speedy_g · Speedrun Club"]).then_some(())
    });
    entry.set_text("ferretlol");
    until("a channel's stream", || {
        (results(&entry) == ["Ferret cam / ferretlol · Test Network"]).then_some(())
    });
    // The page behind stays as it is.
    assert!(shows(&window, "Cooking dumplings"));
    entry.set_text("e");
    until("many", || (results(&entry).len() > 5).then_some(()));
    entry.set_text("no such stream");
    until("none", || results(&entry).is_empty().then_some(()));

    ctx.go(Go::Directory(Some(fixtures::network_key(2))));
    until("a network with nothing on", || {
        shows(&window, "Nothing On").then_some(())
    });
    entry.set_text("ferret");
    until("every network is searched", || {
        (results(&entry).len() == 1).then_some(())
    });
    assert!(shows(&window, "Nothing On"));

    click_below(&entry, 600.0);
    until("a click elsewhere closes it", || {
        (results(&entry).is_empty() && !in_entry(&entry)).then_some(())
    });
    shell.focus_search();
    until("it opens again", || {
        (results(&entry).len() == 1).then_some(())
    });
    settle(300);
    // On the row under the entry, which it leaves clear.
    click_below(&entry, 30.0);
    until("a clicked result plays", || {
        shell.player().is_open().then_some(())
    });
    assert!(results(&entry).is_empty());
    window.destroy();
}

fn search_is_worked_by_keys(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Full);
    let entry = search(&shell, &window, "a");
    let count = until("results", || {
        i32::try_from(results(&entry).len()).ok().filter(|n| *n > 2)
    });
    assert_eq!(selected(&entry), None);
    for (key, at) in [
        ("Down", 0),
        ("Down", 1),
        ("Tab", 2),
        ("Up", 1),
        ("shift+Tab", 0),
        ("Up", count - 1),
        ("Down", 0),
    ] {
        press(key);
        until(key, || (selected(&entry) == Some(at)).then_some(()));
        assert!(in_entry(&entry), "{key} moved the focus");
    }

    press("Escape");
    until("it closes", || results(&entry).is_empty().then_some(()));
    assert!(!in_entry(&entry));
    assert_eq!(entry.text(), "a");
    shell.focus_search();
    until("it opens again", || {
        (!results(&entry).is_empty()).then_some(())
    });

    entry.set_text("ferret");
    until("one", || (results(&entry).len() == 1).then_some(()));
    press("Return");
    until("it plays", || shell.player().is_open().then_some(()));
    assert_eq!(entry.text(), "");
    assert!(results(&entry).is_empty());
    window.destroy();
}

/// What the results open, which the window is then not told of.
fn opened(ctx: &Ctx) -> Rc<RefCell<Vec<(Vec<u8>, Embed)>>> {
    let opened = Rc::<RefCell<Vec<_>>>::default();
    ctx.on_go({
        let opened = opened.clone();
        move |to| {
            if let Go::Watch {
                network_key,
                listing,
            } = to
            {
                let Some(Content::Embed(embed)) = listing.content else {
                    panic!("not an embed")
                };
                opened.borrow_mut().push((network_key, embed));
            }
        }
    });
    opened
}

fn search_offers_a_pasted_url_on_each_network(app: &adw::Application) {
    let (window, ctx, shell) = a_shell(app, World::Full);
    ctx.go(Go::Directory(Some(fixtures::network_key(2))));
    let opened = opened(&ctx);
    let entry = search(&shell, &window, "https://www.twitch.tv/videos/123?t=1h");
    let found = until("the networks", || {
        Some(results(&entry)).filter(|r| r.len() == 6)
    });
    // The directory's network first, then the user's order.
    assert_eq!(found[0], "Add Twitch video / to Strims");
    assert_eq!(found[1], "Add Twitch video / to Test Network");
    press("Return");
    until("it opens", || (opened.borrow().len() == 1).then_some(()));
    assert_eq!(entry.text(), "");

    shell.focus_search();
    entry.set_text("https://youtu.be/DDTGlyJVNVI");
    until("the networks", || {
        (results(&entry).len() == 6).then_some(())
    });
    let list = get::<gtk::ListBox>(&entry, "the results", |_| true);
    list.emit_by_name::<()>("row-activated", &[&list.row_at_index(1).unwrap()]);

    let twitch = share::embed("twitch.tv/videos/123?t=1h").unwrap();
    let youtube = share::embed("youtu.be/DDTGlyJVNVI").unwrap();
    assert_eq!(
        *opened.borrow(),
        [
            (fixtures::network_key(2), twitch),
            (fixtures::network_key(1), youtube),
        ]
    );
    window.destroy();
}

fn a_pasted_url_opens_at_once(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Broken);
    let entry = search(&shell, &window, "twitch.tv/psrngafk");
    // Before the main loop runs again, and whatever the directory says.
    entry.emit_activate();
    assert!(shell.player().is_open());
    assert_eq!(entry.text(), "");
    settle(300);
    assert!(results(&entry).is_empty());
    window.destroy();
}

fn a_result_reads_channel_then_network(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Full);
    let entry = search(&shell, &window, "marathon");
    // One's channel is written from right to left.
    for channel in ["marathon", "סבתא"] {
        let line = get::<gtk::Label>(&entry, channel, |l| {
            l.label().contains(channel) && l.label().contains("Test Network")
        });
        let (layout, text) = (line.layout(), line.label());
        let x = |part| {
            let at = i32::try_from(text.find(part).unwrap()).unwrap();
            layout.index_to_pos(at).x()
        };
        assert!(x(channel) < x("Test Network"), "{channel}");
    }
    window.destroy();
}

fn a_search_decodes_a_logo_once(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Full);
    let entry = search(&shell, &window, "cooking");
    let logo = || {
        until("one stream", || {
            (results(&entry) == ["Cooking dumplings / nonna · Test Network"]).then_some(())
        });
        let list = get::<gtk::ListBox>(&entry, "the results", |_| true);
        get::<gtk::Image>(&list, "its logo", |_| true).paintable()
    };
    let first = logo();
    assert!(first.is_some());
    entry.set_text("dumplings");
    assert_eq!(logo(), first);
    window.destroy();
}

fn a_search_keeps_its_choice_as_listings_come(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Full);
    let entry = search(&shell, &window, "youtu.be/DDTGlyJVNVI");
    until("the networks", || {
        (results(&entry).len() == 6).then_some(())
    });
    settle(300);
    press("Escape");
    until("it closes", || results(&entry).is_empty().then_some(()));
    let list = find::<gtk::ListBox>(&entry, &|_| true).unwrap();
    shell.focus_search();
    // Before the listings it asks for on focus are here.
    list.select_row(list.row_at_index(2).as_ref());
    settle(300);
    until("the third is still selected", || {
        (selected(&entry) == Some(2)).then_some(())
    });
    entry.set_text("youtu.be/DDTGlyJVNVI?t=1");
    until("another query starts over", || {
        (results(&entry).len() == 6 && selected(&entry).is_none()).then_some(())
    });
    window.destroy();
}

fn a_search_that_is_left_stays_closed(app: &adw::Application) {
    let (window, _ctx, shell) = a_shell(app, World::Full);
    let entry = search(&shell, &window, "ferret");
    until("a result", || (results(&entry).len() == 1).then_some(()));
    press("Escape");
    until("it closes", || results(&entry).is_empty().then_some(()));
    // As its clear button does, which takes no focus.
    entry.set_text("e");
    settle(300);
    assert!(results(&entry).is_empty());
    shell.focus_search();
    until("it opens again", || {
        (results(&entry).len() > 1).then_some(())
    });
    window.destroy();
}

fn a_line_is_one_line(_: &adw::Application) {
    let height = |text| {
        ui::line(text, &[])
            .measure(gtk::Orientation::Vertical, -1)
            .1
    };
    assert_eq!(height("a\nb\r\nc\u{2029}d"), height("a"));
}
