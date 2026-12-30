// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The activity monitor: what the node and the player are doing.

mod chart;
mod table;
mod tree;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use strims_proto::metrics::v1::WatchMetricsRequest;
use strims_proto::metrics::v1::metrics_frontend_methods::WatchMetrics;

use self::chart::ChartView;
use self::table::TableView;
use self::tree::Tree;
use super::{Ctx, still};
use crate::api::{Api, ApiError};
use crate::metrics::{History, INTERVAL_MS, Schema, Tab};

/// What the player tab shows: names and values, none with nothing playing.
pub type Stats = Rc<dyn Fn() -> Vec<(String, String)>>;

const PLAYER: &str = "player";
const SNAPSHOT: &str = "snapshot";
/// Each tab's name, title, icon, and what it says with nothing to show.
const TABS: [(&str, &str, &str, &str); 6] = [
    (
        "activity",
        "Activity",
        "power-profile-performance-symbolic",
        "",
    ),
    (
        "swarms",
        "Swarms",
        "network-workgroup-symbolic",
        "This node is in no swarm.",
    ),
    (
        PLAYER,
        "Player",
        "media-playback-start-symbolic",
        "Nothing is playing.",
    ),
    (
        "mock",
        "Mock Streams",
        "camera-video-symbolic",
        "This node writes and reads no mock streams.",
    ),
    ("rtc", "RTC", "network-transmit-receive-symbolic", ""),
    (SNAPSHOT, "Snapshot", "document-properties-symbolic", ""),
];

thread_local! {
    /// The open monitors, by the widget of the session each is of.
    static OPEN: RefCell<Vec<(glib::WeakRef<gtk::Widget>, glib::WeakRef<adw::Window>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Opens the monitor of the session whose views are in `parent`, or presents
/// it if it is open. It closes when `parent` is destroyed.
pub fn show(ctx: &Ctx, parent: &impl IsA<gtk::Widget>, stats: Stats) {
    let parent = parent.upcast_ref::<gtk::Widget>();
    let open = OPEN.with_borrow_mut(|open| {
        // A closed window is hidden, though something may hold it still.
        open.retain(|(p, w)| p.upgrade().is_some() && w.upgrade().is_some_and(|w| w.is_visible()));
        let mut open = open.iter();
        open.find_map(|(p, w)| w.upgrade().filter(|_| p.upgrade().as_ref() == Some(parent)))
    });
    if let Some(window) = open {
        window.present();
        return;
    }
    let monitor = Monitor::new(&ctx.api, stats);
    let window = adw::Window::builder()
        .title("Activity Monitor")
        .default_width(760)
        .default_height(720)
        .width_request(360)
        .height_request(300)
        .content(monitor.widget())
        .build();
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>w"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(keys);
    let monitor = Cell::new(Some(monitor));
    window.connect_destroy(move |_| drop(monitor.take()));
    let weak = window.downgrade();
    parent.connect_destroy(move |_| {
        if let Some(window) = weak.upgrade() {
            window.destroy();
        }
    });
    OPEN.with_borrow_mut(|open| open.push((parent.downgrade(), window.downgrade())));
    window.present();
}

/// The monitor's views. They poll until the last clone is dropped.
#[derive(Clone)]
pub struct Monitor(Rc<Inner>);

struct Inner {
    api: Api,
    stats: Stats,
    root: adw::ToastOverlay,
    /// The tabs, or why there are none.
    states: gtk::Stack,
    failure: adw::StatusPage,
    banner: adw::Banner,
    tabs: adw::ViewStack,
    bodies: BTreeMap<&'static str, Body>,
    tree: Tree,
    schema: Schema,
    history: RefCell<History>,
    error: RefCell<Option<ApiError>>,
    /// What polls, and whether it's the player.
    task: RefCell<Option<(bool, glib::JoinHandle<()>)>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some((_, task)) = self.task.take() {
            task.abort();
        }
    }
}

impl Monitor {
    pub fn new(api: &Api, stats: Stats) -> Monitor {
        let tabs = adw::ViewStack::new();
        let mut bodies = BTreeMap::new();
        let tree = Tree::new();
        let copy = gtk::Button::builder()
            .label("Copy JSON")
            .halign(gtk::Align::Start)
            .margin_top(12)
            .margin_start(12)
            .margin_bottom(6)
            .build();
        for (name, title, icon, empty) in TABS {
            let page: gtk::Widget = if name == SNAPSHOT {
                let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
                page.append(&copy);
                page.append(
                    &gtk::ScrolledWindow::builder()
                        .child(tree.widget())
                        .vexpand(true)
                        .build(),
                );
                page.upcast()
            } else {
                let body = Body::new(empty);
                let page = body.root.clone().upcast();
                bodies.insert(name, body);
                page
            };
            tabs.add_titled_with_icon(&page, Some(name), title, icon);
        }

        let waiting = adw::StatusPage::builder()
            .title("Waiting for Metrics")
            .child(&still::spinner())
            .build();
        let retry = gtk::Button::builder()
            .label("Try Again")
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        let failure = adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .title("No Metrics")
            .child(&retry)
            .build();
        let states = gtk::Stack::builder().vexpand(true).build();
        states.add_named(&waiting, Some("waiting"));
        states.add_named(&failure, Some("failed"));
        states.add_named(&tabs, Some("tabs"));

        let banner = adw::Banner::builder()
            .use_markup(false)
            .button_label("Try Again")
            .build();
        let switcher = adw::ViewSwitcher::builder()
            .stack(&tabs)
            .policy(adw::ViewSwitcherPolicy::Narrow)
            .width_request(560)
            .build();
        let title = adw::WindowTitle::new("Activity Monitor", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        // Under the title, and scrolled where the window is narrower.
        let switchers = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&switcher)
            .css_classes(["monitor-tabs"])
            .build();
        let toolbar = adw::ToolbarView::builder()
            .content(&states)
            .top_bar_style(adw::ToolbarStyle::Raised)
            .build();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&switchers);
        toolbar.add_top_bar(&banner);
        let root = adw::ToastOverlay::new();
        root.set_child(Some(&toolbar));

        let monitor = Monitor(Rc::new(Inner {
            api: api.clone(),
            stats,
            root,
            states,
            failure,
            banner,
            tabs,
            bodies,
            tree,
            schema: Schema::default(),
            history: RefCell::default(),
            error: RefCell::default(),
            task: RefCell::default(),
        }));
        let with = monitor.with();
        let inner = &monitor.0;
        inner.tabs.connect_visible_child_notify({
            let with = with.clone();
            move |_| with(&Monitor::poll)
        });
        inner.banner.connect_button_clicked({
            let with = with.clone();
            move |_| with(&Monitor::retry)
        });
        retry.connect_clicked({
            let with = with.clone();
            move |_| with(&Monitor::retry)
        });
        copy.connect_clicked(move |_| with(&Monitor::copy));
        monitor.poll();
        monitor
    }

    pub fn widget(&self) -> &adw::ToastOverlay {
        &self.0.root
    }

    /// Selects a tab by its name.
    pub fn select(&self, tab: &str) {
        self.0.tabs.set_visible_child_name(tab);
    }

    fn with(&self) -> impl Fn(&dyn Fn(&Monitor)) + Clone + 'static {
        let weak = Rc::downgrade(&self.0);
        move |f| {
            if let Some(inner) = weak.upgrade() {
                f(&Monitor(inner));
            }
        }
    }

    fn tab(&self) -> glib::GString {
        self.0.tabs.visible_child_name().unwrap_or_default()
    }

    /// Polls what the tab shows, and nothing else.
    fn poll(&self) {
        let inner = &self.0;
        let player = self.tab() == PLAYER;
        let polled = inner.task.borrow().as_ref().map(|(player, _)| *player);
        if polled != Some(player) {
            if let Some((_, task)) = inner.task.take() {
                task.abort();
            }
            let with = self.with();
            let task = if player {
                glib::spawn_future_local(async move {
                    loop {
                        glib::timeout_future_seconds(1).await;
                        with(&Monitor::refresh);
                    }
                })
            } else {
                inner.error.take();
                glib::spawn_future_local(watch(inner.api.clone(), with))
            };
            inner.task.replace(Some((player, task)));
        }
        self.refresh();
    }

    fn retry(&self) {
        if let Some((_, task)) = self.0.task.take() {
            task.abort();
        }
        self.poll();
    }

    /// Shows the tab's content as of now.
    fn refresh(&self) {
        let inner = &self.0;
        let tab = self.tab();
        if tab == PLAYER {
            let rows = (inner.stats)();
            if let Some(body) = inner.bodies.get(PLAYER) {
                body.show(Tab::player(rows), 0.0);
            }
            inner.banner.set_revealed(false);
            inner.states.set_visible_child_name("tabs");
            return;
        }
        let history = inner.history.borrow();
        let error = inner.error.borrow().as_ref().map(ApiError::to_string);
        let Some(latest) = history.latest() else {
            inner.banner.set_revealed(false);
            inner.states.set_visible_child_name(match error {
                Some(e) => {
                    let e = glib::markup_escape_text(&e);
                    inner.failure.set_description(Some(&e));
                    "failed"
                }
                None => "waiting",
            });
            return;
        };
        inner.states.set_visible_child_name("tabs");
        if let Some(e) = &error {
            inner.banner.set_title(e);
        }
        inner.banner.set_revealed(error.is_some());
        let shown = match tab.as_str() {
            SNAPSHOT => {
                inner.tree.show(&inner.schema.tree(latest));
                return;
            }
            "activity" => history.activity(),
            "swarms" => history.swarms(),
            "mock" => history.mock_streams(),
            _ => history.rtc(),
        };
        if let Some(body) = inner.bodies.get(tab.as_str()) {
            body.show(shown, history.end());
        }
    }

    fn copy(&self) {
        let inner = &self.0;
        let history = inner.history.borrow();
        if let Some(latest) = history.latest() {
            let json = inner.schema.tree(latest).json();
            inner.root.clipboard().set_text(&json);
            inner
                .root
                .add_toast(adw::Toast::builder().title("Copied").timeout(2).build());
        }
    }
}

/// Follows the node's metrics until they end.
async fn watch(api: Api, with: impl Fn(&dyn Fn(&Monitor))) {
    let mut events = api.stream::<WatchMetrics>(WatchMetricsRequest {
        interval_ms: INTERVAL_MS,
        ..Default::default()
    });
    loop {
        let next = events
            .next()
            .await
            .unwrap_or_else(|| Err(ApiError::new("the node's metrics ended")));
        let next = Cell::new(Some(next));
        let failed = Cell::new(false);
        with(&|m| {
            match next.take() {
                Some(Ok(res)) => {
                    if let Some(metrics) = res.metrics {
                        m.0.history.borrow_mut().push(metrics);
                    }
                }
                Some(Err(e)) => {
                    failed.set(true);
                    m.0.error.replace(Some(e));
                }
                None => {}
            }
            m.refresh();
        });
        if failed.get() {
            return;
        }
    }
}

/// A tab of charts and tables.
struct Body {
    root: gtk::ScrolledWindow,
    empty: adw::StatusPage,
    states: gtk::Stack,
    chart_box: gtk::Box,
    table_box: gtk::Box,
    note: gtk::Label,
    charts: RefCell<BTreeMap<String, ChartView>>,
    tables: RefCell<Vec<TableView>>,
}

impl Body {
    fn new(empty: &str) -> Body {
        let chart_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        let note = gtk::Label::builder()
            .label("The last four minutes, now at the right.")
            .css_classes(["caption", "muted"])
            .xalign(0.0)
            .build();
        let table_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&note);
        content.append(&chart_box);
        content.append(&table_box);
        let states = gtk::Stack::builder()
            .vhomogeneous(false)
            .hhomogeneous(false)
            .build();
        let empty = adw::StatusPage::builder()
            .description(empty)
            .css_classes(["compact"])
            .build();
        states.add_child(&content);
        states.add_child(&empty);
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&states)
            .build();
        Body {
            root,
            empty,
            states,
            chart_box,
            table_box,
            note,
            charts: RefCell::default(),
            tables: RefCell::default(),
        }
    }

    fn show(&self, tab: Tab, end: f64) {
        self.note.set_visible(!tab.charts.is_empty());
        self.table_box.set_visible(!tab.tables.is_empty());
        if tab.charts.is_empty() && tab.tables.is_empty() {
            self.states.set_visible_child(&self.empty);
        } else if let Some(content) = self.states.first_child() {
            self.states.set_visible_child(&content);
        }

        let mut charts = self.charts.borrow_mut();
        charts.retain(|key, view| {
            let kept = tab.charts.iter().any(|c| c.key == *key);
            if !kept {
                self.chart_box.remove(view.widget());
            }
            kept
        });
        let mut before: Option<gtk::Box> = None;
        for chart in tab.charts {
            let view = charts.entry(chart.key.clone()).or_insert_with(|| {
                let view = ChartView::new();
                self.chart_box.append(view.widget());
                view
            });
            view.show(chart, end);
            if view.widget().prev_sibling() != before.clone().map(Cast::upcast) {
                self.chart_box
                    .reorder_child_after(view.widget(), before.as_ref());
            }
            before = Some(view.widget().clone());
        }

        let mut tables = self.tables.borrow_mut();
        let kept = tab.tables.len().min(tables.len());
        for gone in tables.drain(kept..) {
            self.table_box.remove(gone.widget());
        }
        for (i, table) in tab.tables.iter().enumerate() {
            if i == tables.len() {
                let view = TableView::new();
                self.table_box.append(view.widget());
                tables.push(view);
            }
            if let Some(view) = tables.get(i) {
                view.show(table);
            }
        }
    }
}
