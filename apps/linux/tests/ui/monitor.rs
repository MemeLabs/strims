// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use strims_linux::api::{ApiError, Reply};
use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, World};
use strims_linux::ui::Ctx;
use strims_linux::ui::monitor::{self, Monitor};
use strims_linux::ui::shell::Shell;
use strims_proto::auth::v1::SignUpRequest;
use strims_proto::auth::v1::auth_frontend_methods::SignUp;
use strims_proto::metrics::v1::{LinkInfo, Metrics, NodeMetrics, WatchMetricsResponse};

pub const TESTS: &[Test] = &[
    ("monitor_tabs_say_their_values", tabs_say_their_values),
    ("monitor_is_one_window_a_session", is_one_window_a_session),
    ("monitor_polls_what_shows", polls_what_shows),
    ("monitor_failures_can_be_retried", failures_can_be_retried),
    ("monitor_snapshot_stays_open", snapshot_stays_open),
    ("monitor_snapshot_follows_samples", snapshot_follows_samples),
    ("monitor_follows_a_node", follows_a_node),
    ("monitor_lets_go_when_closed", lets_go_when_closed),
    ("monitor_ends_with_the_session", ends_with_the_session),
];

const WATCH: &str = "strims.metrics.v1.MetricsFrontend.WatchMetrics";

/// The text of the mapped labels under `root`.
fn texts(root: &impl IsA<gtk::Widget>) -> Vec<String> {
    let found = RefCell::new(Vec::new());
    find::<gtk::Label>(root, &|l| {
        if l.is_mapped() {
            found.borrow_mut().push(l.label().to_string());
        }
        false
    });
    found.into_inner()
}

fn says(root: &impl IsA<gtk::Widget>, text: &str) {
    until(text, || texts(root).iter().any(|t| t == text).then_some(()));
}

fn monitors() -> Vec<gtk::Window> {
    let windows = gtk::Window::list_toplevels();
    let windows = windows.into_iter().filter_map(|w| w.downcast().ok());
    windows
        .filter(|w: &gtk::Window| w.title().as_deref() == Some("Activity Monitor"))
        .collect()
}

fn bare(app: &adw::Application, child: &impl IsA<gtk::Widget>) -> adw::ApplicationWindow {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(760)
        .default_height(720)
        .content(child)
        .build();
    window.present();
    until("the window shows", || window.is_mapped().then_some(()));
    window
}

fn copied(root: &impl IsA<gtk::Widget>) -> String {
    let text = root.clipboard().read_text_future();
    wait("the clipboard", text).unwrap().unwrap().into()
}

fn tabs_say_their_values(app: &adw::Application) {
    for (name, texts) in [
        (
            "Monitor/Activity",
            &["Heap", "Live", "65.2 MB", "Link Read", "4a4a4a4a WebRTC"][..],
        ),
        (
            "Monitor/Swarms",
            &["comfy stream 1080p", "77777777", "In", "Out"],
        ),
        ("Monitor/No Swarms", &["This node is in no swarm."]),
        ("Monitor/Player", &["Resolution", "1920×1080"]),
        ("Monitor/No Player", &["Nothing is playing."]),
        (
            "Monitor/Mock Streams",
            &["Reader Latency", "Listing 42", "4500 kbps", "33 MB"],
        ),
        ("Monitor/RTC", &["Open links", "2", "Connections closed"]),
        ("Monitor/Snapshot", &["debug", "chat", "unset"]),
        ("Monitor/Waiting", &["Waiting for Metrics"]),
        (
            "Monitor/Error",
            &["No Metrics", "The node is out of coffee"],
        ),
    ] {
        let window = story(app, name);
        for text in texts {
            says(&window, text);
        }
        window.destroy();
    }
    let window = story(app, "Monitor/Activity No Heap");
    says(&window, "Loop Iterations");
    assert!(
        !texts(&window)
            .iter()
            .any(|t| t == "Heap" || t == "Allocated")
    );
    window.destroy();
}

fn is_one_window_a_session(app: &adw::Application) {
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
    let window = bare(app, &toasts);
    assert!(monitors().is_empty());

    shell.show_monitor();
    shell.show_monitor();
    let [first] = monitors().try_into().unwrap();
    assert!(first.transient_for().is_none() && !first.is_modal());
    says(&first, "Link Read");
    first.close();
    until("it closes", || monitors().is_empty().then_some(()));
    shell.show_monitor();
    let [second] = monitors().try_into().unwrap();
    assert_ne!(first, second);
    drop((first, second));

    // The session ends as the window's log out ends it.
    shell.close();
    toasts.set_child(gtk::Widget::NONE);
    drop((shell, ctx));
    until("it closes with the session", || {
        monitors().is_empty().then_some(())
    });
    window.destroy();
}

fn polls_what_shows(app: &adw::Application) {
    let watches = Rc::new(Cell::new(0));
    let api = Api::mock({
        let watches = watches.clone();
        move |method, _| {
            assert_eq!(method, WATCH);
            watches.set(watches.get() + 1);
            strims_linux::stories::metrics(World::Full)
        }
    });
    let polls = Rc::new(Cell::new(0));
    let stats: monitor::Stats = Rc::new({
        let polls = polls.clone();
        move || {
            polls.set(polls.get() + 1);
            vec![("Polls".into(), polls.get().to_string())]
        }
    });
    let held = Rc::downgrade(&stats);
    let monitor = Monitor::new(&api, stats);
    let window = bare(app, monitor.widget());
    says(&window, "Heap");
    monitor.select("rtc");
    says(&window, "Open links");
    assert_eq!((watches.get(), polls.get()), (1, 0));

    monitor.select("player");
    until("the player is polled", || (polls.get() >= 3).then_some(()));
    says(&window, &polls.get().to_string());
    monitor.select("swarms");
    let polled = polls.get();
    settle(1500);
    assert_eq!((watches.get(), polls.get()), (2, polled));

    monitor.select("player");
    window.destroy();
    drop(monitor);
    until("it lets go", || held.upgrade().is_none().then_some(()));
    let polled = polls.get();
    settle(1500);
    assert_eq!(polls.get(), polled);
}

fn failures_can_be_retried(app: &adw::Application) {
    let fails = Rc::new(Cell::new(true));
    let api = Api::mock({
        let fails = fails.clone();
        move |_, _| match fails.get() {
            true => Reply::Error(ApiError::new("the node is <b>stopping</b>")),
            false => strims_linux::stories::metrics(World::Full),
        }
    });
    let monitor = Monitor::new(&api, Rc::new(Vec::new));
    let window = bare(app, monitor.widget());
    says(&window, "No Metrics");
    until("why", || {
        let page = find::<adw::StatusPage>(&window, &|p| p.is_mapped())?;
        (page.description()? == "The node is &lt;b&gt;stopping&lt;/b&gt;").then_some(())
    });
    fails.set(false);
    click(&window, "Try Again");
    says(&window, "Heap");

    // With a history, it stays under the reason.
    fails.set(true);
    monitor.select("player");
    monitor.select("activity");
    let banner = get::<adw::Banner>(&window, "the banner", |b| b.is_revealed());
    assert_eq!(banner.title(), "The node is <b>stopping</b>");
    says(&window, "Heap");
    fails.set(false);
    banner.emit_by_name::<()>("button-clicked", &[]);
    until("the banner goes", || (!banner.is_revealed()).then_some(()));
    window.destroy();
}

fn snapshot_stays_open(app: &adw::Application) {
    let window = story(app, "Monitor/Snapshot");
    says(&window, "node");
    let tree = get::<gtk::ListView>(&window, "the tree", |_| true);
    let rows = || tree.model().unwrap().n_items();
    let row = |at| {
        let row = tree.model().unwrap().item(at).unwrap();
        row.downcast::<gtk::TreeListRow>().unwrap()
    };
    // The fields of the message, `node` the third.
    let closed = rows();
    tree.emit_by_name::<()>("activate", &[&2u32]);
    until("it opens", || (rows() > closed).then_some(()));
    let open = rows();
    says(&window, "driver");

    // Back from another tab, there is a minute more of samples.
    let stack = find::<adw::ViewStack>(&window, &|_| true).unwrap();
    stack.set_visible_child_name("player");
    stack.set_visible_child_name("snapshot");
    settle(300);
    assert!(row(2).is_expanded());
    assert_eq!(rows(), open);

    click(&window, "Copy JSON");
    let json = copied(&window);
    assert!(json.starts_with("{\n  \"time\": \""), "{json}");
    assert!(json.contains("\"kind\": \"LINK_KIND_WEBRTC\""));
    window.destroy();
}

/// Each watch has one sample, whose links are of the next MTUs.
fn snapshot_follows_samples(app: &adw::Application) {
    let samples = [
        (1000, vec![1001, 1002, 1003]),
        (2000, vec![2001, 2002]),
        (3000, vec![3001]),
        (4000, vec![]),
    ];
    let samples = RefCell::new(samples.into_iter());
    let api = Api::mock(move |_, _| {
        let (time, links) = samples.borrow_mut().next().unwrap();
        Reply::value(&WatchMetricsResponse {
            metrics: Some(Metrics {
                time,
                node: Some(NodeMetrics {
                    links: links
                        .into_iter()
                        .map(|mtu| LinkInfo {
                            mtu,
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        })
    });
    let monitor = Monitor::new(&api, Rc::new(Vec::new));
    let window = bare(app, monitor.widget());
    monitor.select("snapshot");
    says(&window, "node");
    let tree = get::<gtk::ListView>(&window, "the tree", |_| true);
    let toggle = |name: &str| {
        let row = get::<gtk::Label>(&tree, name, |l| l.is_mapped() && l.label() == name);
        let row = row.ancestor(gtk::TreeExpander::static_type());
        let row = row.and_downcast::<gtk::TreeExpander>().unwrap();
        let row = row.list_row().unwrap();
        tree.emit_by_name::<()>("activate", &[&row.position()]);
    };
    let next = |time: &str| {
        monitor.select("player");
        monitor.select("snapshot");
        says(&tree, time);
    };
    let gone = |text: &str| assert!(!texts(&tree).iter().any(|t| t == text), "{text}");
    toggle("node");
    says(&tree, "links");
    toggle("links");
    says(&tree, "[3]");
    toggle("1");
    says(&tree, "1002");

    // What is open has the new values, and the third link's row is gone.
    next("2000");
    says(&tree, "2002");
    says(&tree, "[2]");
    gone("2");
    // What was closed while a sample came does too.
    toggle("links");
    next("3000");
    says(&tree, "[1]");
    toggle("links");
    toggle("0");
    says(&tree, "3001");
    gone("1");
    next("4000");
    gone("0");
    gone("3001");
    window.destroy();
}

/// A node in this process: it has metrics, and counts no heap.
fn follows_a_node(app: &adw::Application) {
    let node = Rc::new(Node::start(Db::Memory, [8; 32]).unwrap());
    let api = wait("the profile", {
        let node = node.clone();
        async move {
            let api = node.connect(Server::Local).await.unwrap();
            api.call::<SignUp>(SignUpRequest {
                name: "tester".into(),
                password: "correct horse".into(),
                ..Default::default()
            })
            .await
            .unwrap();
            api
        }
    });
    let monitor = Monitor::new(&api, Rc::new(Vec::new));
    let window = bare(app, monitor.widget());
    says(&window, "Loop Iterations");
    until("a rate", || {
        let texts = texts(&window);
        let at = texts.iter().position(|t| t == "Loop Iterations")?;
        texts.get(at + 1)?.ends_with("/s").then_some(())
    });
    assert!(!texts(&window).iter().any(|t| t == "Heap"));
    shot("monitor-node");
    window.destroy();
    drop((monitor, api));
    drop(node);
}

fn lets_go_when_closed(app: &adw::Application) {
    let toasts = adw::ToastOverlay::new();
    let ctx = Ctx::new(
        fixtures::api(World::Full),
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        Store::new(Prefs::default()),
        &toasts,
    );
    let window = bare(app, &toasts);
    for tab in ["activity", "swarms", "player", "mock", "rtc", "snapshot"] {
        let stats: monitor::Stats = Rc::new(|| vec![("Stalls".into(), "0".into())]);
        let held = Rc::downgrade(&stats);
        monitor::show(&ctx, &toasts, stats);
        let [monitor] = monitors().try_into().unwrap();
        let tabs = get::<adw::ViewStack>(&monitor, "the tabs", |_| true);
        tabs.set_visible_child_name(tab);
        settle(1200);
        let left = [
            monitor.clone().upcast::<gtk::Widget>().downgrade(),
            tabs.clone().upcast::<gtk::Widget>().downgrade(),
        ];
        monitor.close();
        drop((monitor, tabs));
        settle(500);
        assert!(held.upgrade().is_none(), "{tab} is polled still");
        for left in left {
            assert!(left.upgrade().is_none(), "{tab} leaves {left:?}");
        }
    }
    window.destroy();
}

fn ends_with_the_session(app: &adw::Application) {
    let dir = std::env::temp_dir().join(format!("strims-monitor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let node = Rc::new(Node::start(Db::Memory, [9; 32]).unwrap());
    let prefs = Prefs::load(dir.join("prefs.ini"));
    let window = Window::new(app, node.clone(), Logins::open(&dir).unwrap(), prefs)
        .window()
        .clone();
    window.present();
    entry(&window, "Profile name").set_text("tester");
    get::<adw::PasswordEntryRow>(&window, "password", |_| true).set_text("correct horse");
    click(&window, "Create Profile");
    get::<gtk::Button>(&window, "the session", |b| {
        b.label().as_deref() == Some("Create Network")
    });

    WidgetExt::activate_action(&window, "win.monitor", None).unwrap();
    let [monitor] = monitors().try_into().unwrap();
    says(&monitor, "Loop Iterations");
    drop(monitor);
    WidgetExt::activate_action(&window, "win.log-out", None).unwrap();
    until("it closes", || monitors().is_empty().then_some(()));

    window.destroy();
    pump();
    drop(node);
    let _ = std::fs::remove_dir_all(&dir);
}
