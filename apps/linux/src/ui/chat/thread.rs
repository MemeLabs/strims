// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! An open room or whisper thread: its messages, and what is typed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use data_encoding::BASE64URL_NOPAD;
use gtk::prelude::*;
use gtk::{gdk, glib};
use strims_proto::chat::v1::chat_frontend_methods::{
    ClientMute, ClientSendMessage, ClientUnmute, Highlight, Ignore, ListWhispers, MarkWhispersRead,
    OpenClient, Tag, Unhighlight, Unignore, Untag, Whisper,
};
use strims_proto::chat::v1::{
    AssetBundle, ClientMuteRequest, ClientSendMessageRequest, ClientUnmuteRequest,
    HighlightRequest, IgnoreRequest, ListWhispersRequest, MarkWhispersReadRequest, Message,
    OpenClientRequest, TagRequest, UiConfig, UnhighlightRequest, UnignoreRequest, UntagRequest,
    WhisperRequest, open_client_response, server_event, watch_whispers_response,
};
use strims_proto::network::v1::directory::directory_frontend_methods::{
    GetUsers, Join, Part, WatchListingUsers,
};
use strims_proto::network::v1::directory::frontend_watch_listing_users_response::UserEventType;
use strims_proto::network::v1::directory::{
    FrontendGetUsersRequest, FrontendJoinRequest, FrontendPartRequest,
    FrontendWatchListingUsersRequest, Listing, ListingQuery, listing, listing_query,
};

use super::composer::Composer;
use super::prefs;
use super::view::{Action, ChatView, Who};
use crate::api::Api;
use crate::chat::{Assets, Whispers, default_config, peer_networks, whisper_network};
use crate::command::{self, COMMANDS, Command};
use crate::store::Store;
use crate::ui::{Ctx, Go, images};

/// The tallest a notice is before it scrolls.
const MAX_NOTICE: i32 = 120;

/// What a thread is with: a room's server or a peer, by key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    Room(Vec<u8>),
    Whisper(Vec<u8>),
}

impl Topic {
    pub fn id(&self) -> String {
        match self {
            Topic::Room(key) => format!("room-{}", BASE64URL_NOPAD.encode(key)),
            Topic::Whisper(key) => format!("whisper-{}", BASE64URL_NOPAD.encode(key)),
        }
    }
}

/// What the panel hears from a thread.
pub enum Event {
    /// Its label, icon or unread count changed.
    Label,
    /// A message that stands out came while the thread is off screen.
    Highlight(String),
    /// The user asked to whisper to a peer of its network.
    Whisper(Who),
    /// The user left it.
    Exit,
}

/// A bundle for all but drawing its emotes, which the stage has its own of.
fn without_pictures(bundle: &AssetBundle) -> AssetBundle {
    let mut slim = bundle.clone();
    for emote in &mut slim.emotes {
        emote.images.clear();
        emote.effects.clear();
    }
    for modifier in &mut slim.modifiers {
        modifier.style_sheet = None;
    }
    slim
}

/// An open thread. Clones share it.
#[derive(Clone)]
pub struct Thread(Rc<Inner>);

struct Inner {
    ctx: Ctx,
    topic: Topic,
    /// The network it was opened on: a room's, or where a whisper's peer was.
    network: Option<Vec<u8>>,
    /// The whispers that wait for their network.
    outbox: RefCell<Vec<String>>,
    finding: Cell<bool>,
    root: gtk::Box,
    notice: gtk::ScrolledWindow,
    notice_text: gtk::Label,
    view: ChatView,
    composer: Composer,
    assets: Store<Assets>,
    whispers: RefCell<Whispers>,
    label: RefCell<String>,
    icon: RefCell<Option<gdk::Texture>>,
    unread: Cell<u32>,
    shown: Cell<bool>,
    listener: RefCell<Option<Rc<dyn Fn(Event)>>>,
    tasks: RefCell<Vec<glib::JoinHandle<()>>>,
    /// The room's directory listing, once joined.
    joined: Cell<Option<u64>>,
    closed: Cell<bool>,
}

impl Thread {
    /// Opens a thread on a network. Whispers go over it while the peer is on
    /// it, else over one the peer is on.
    pub fn open(ctx: &Ctx, topic: Topic, network: Option<Vec<u8>>, name: &str) -> Thread {
        let assets = Store::<Assets>::default();
        let nicks = Store::<Vec<String>>::default();
        let view = ChatView::new(ctx, &assets);
        let composer = Composer::new(
            ctx,
            &assets,
            &nicks,
            matches!(topic, Topic::Room(_)).then(|| view.emotes()),
        );
        let notice_text = gtk::Label::builder()
            .css_classes(["muted"])
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(8)
            .margin_end(8)
            .label("Connecting…")
            .build();
        let notice = gtk::ScrolledWindow::builder()
            .child(&notice_text)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(MAX_NOTICE)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(view.widget());
        root.append(&notice);
        root.append(composer.widget());

        let thread = Thread(Rc::new(Inner {
            ctx: ctx.clone(),
            topic,
            network,
            outbox: RefCell::default(),
            finding: Cell::new(false),
            root,
            notice,
            notice_text,
            view,
            composer,
            assets,
            whispers: RefCell::default(),
            label: RefCell::new(name.to_owned()),
            icon: RefCell::default(),
            unread: Cell::new(0),
            shown: Cell::new(false),
            listener: RefCell::default(),
            tasks: RefCell::default(),
            joined: Cell::new(None),
            closed: Cell::new(false),
        }));
        thread.0.composer.on_send({
            let thread = Rc::downgrade(&thread.0);
            move |body| {
                if let Some(t) = thread.upgrade() {
                    Thread(t).submit(&body);
                }
            }
        });
        thread.0.view.on_action({
            let thread = Rc::downgrade(&thread.0);
            move |action| {
                if let Some(t) = thread.upgrade() {
                    Thread(t).act(action);
                }
            }
        });
        // A thread is on screen, and read, while its view is mapped.
        thread.0.root.connect_map({
            let thread = Rc::downgrade(&thread.0);
            move |_| {
                if let Some(t) = thread.upgrade() {
                    Thread(t).read();
                }
            }
        });
        match thread.0.topic.clone() {
            Topic::Room(key) => thread.open_room(key, nicks),
            Topic::Whisper(key) => thread.open_whispers(key),
        }
        thread
    }

    fn spawn(&self, f: impl Future<Output = ()> + 'static) {
        self.0.tasks.borrow_mut().push(glib::spawn_future_local(f));
    }

    fn open_room(&self, server_key: Vec<u8>, nicks: Store<Vec<String>>) {
        let query = ListingQuery {
            query: Some(listing_query::Query::Listing(Listing {
                content: Some(listing::Content::Chat(listing::Chat {
                    key: server_key.clone(),
                    ..Default::default()
                })),
            })),
        };
        let api = self.0.ctx.api.clone();
        let weak = Rc::downgrade(&self.0);
        let req = OpenClientRequest {
            network_key: self.network_key(),
            server_key,
        };
        self.spawn({
            let weak = weak.clone();
            let api = api.clone();
            async move {
                let mut events = api.stream::<OpenClient>(req);
                while let Some(event) = events.next().await {
                    let Some(t) = weak.upgrade().map(Thread) else {
                        return;
                    };
                    match event {
                        Ok(e) => t.room_event(e.body),
                        Err(e) => return t.say(&format!("The room closed: {e}")),
                    }
                }
                if let Some(t) = weak.upgrade() {
                    Thread(t).say("The room closed");
                }
            }
        });
        // It outlives the thread, to leave what it joins.
        glib::spawn_future_local({
            let api = api.clone();
            let network_key = self.network_key();
            let req = FrontendJoinRequest {
                network_key: network_key.clone(),
                query: Some(query.clone()),
            };
            async move {
                // The room works without the directory counting us in it.
                let Ok(res) = api.call::<Join>(req).await else {
                    return;
                };
                match weak.upgrade().filter(|t| !t.closed.get()) {
                    Some(t) => t.joined.set(Some(res.id)),
                    None => part(&api, network_key, res.id).await,
                }
            }
        });
        let req = FrontendWatchListingUsersRequest {
            network_key: self.network_key(),
            query: Some(query),
        };
        self.spawn(async move {
            let mut users = std::collections::BTreeMap::new();
            let mut events = api.stream::<WatchListingUsers>(req);
            while let Some(Ok(event)) = events.next().await {
                let kind = event.r#type();
                for u in event.users {
                    match kind {
                        UserEventType::Part => {
                            users.remove(&u.id);
                        }
                        UserEventType::Join | UserEventType::Rename => {
                            users.insert(u.id, u.alias);
                        }
                    }
                }
                let mut names: Vec<String> = users.values().cloned().collect();
                names.sort();
                names.dedup();
                nicks.update(|n| *n = names);
            }
        });
    }

    fn room_event(&self, body: Option<open_client_response::Body>) {
        use open_client_response::Body;
        match body {
            Some(Body::Open(_)) => self.0.notice.set_visible(false),
            Some(Body::ServerEvents(events)) => {
                for e in events.events {
                    if let Some(server_event::Body::Message(m)) = e.body {
                        self.message(m);
                    }
                }
            }
            Some(Body::AssetBundle(bundle)) => {
                let slim = without_pictures(&bundle);
                self.0.view.emotes().apply(bundle);
                self.0.assets.update(|a| a.apply(slim));
                let assets = self.0.assets.get();
                if !assets.name.is_empty() {
                    self.0.label.replace(assets.name.clone());
                }
                self.0
                    .icon
                    .replace(assets.icon.as_ref().and_then(images::image));
                drop(assets);
                self.tell(Event::Label);
            }
            None => {}
        }
    }

    fn message(&self, m: Message) {
        let hidden = self.0.ctx.chat.get().ignores(&m);
        let highlighted = !hidden && self.0.ctx.chat.get().highlights(&m, &self.0.ctx.key);
        let text = format!("{}: {}", m.nick, m.body);
        self.0.view.push(m);
        if hidden || self.on_screen() {
            return;
        }
        self.0.unread.set(self.0.unread.get().saturating_add(1));
        self.tell(Event::Label);
        if highlighted && self.0.ctx.chat.get().config.notification_highlight {
            self.tell(Event::Highlight(text));
        }
    }

    fn open_whispers(&self, peer_key: Vec<u8>) {
        let api = self.0.ctx.api.clone();
        let weak = Rc::downgrade(&self.0);
        // What was whispered before says over which network.
        self.0.finding.set(true);
        self.spawn(async move {
            let res = api
                .call::<ListWhispers>(ListWhispersRequest { peer_key })
                .await;
            let Some(t) = weak.upgrade().map(Thread) else {
                return;
            };
            // A peer never whispered with has no thread yet: an empty one.
            if let Ok(res) = res {
                if let Some(alias) = res.thread.map(|t| t.alias).filter(|a| !a.is_empty()) {
                    t.0.label.replace(alias);
                    t.tell(Event::Label);
                }
                for record in res.whispers {
                    t.0.whispers.borrow_mut().put(record);
                }
            }
            t.0.notice.set_visible(false);
            t.0.view.reset(&t.0.whispers.borrow().messages());
            t.0.finding.set(false);
            t.send_whispers();
        });
    }

    /// Sends the whispers that wait over a network their peer is on now, even
    /// if the thread closes.
    fn send_whispers(&self) {
        if self.0.outbox.borrow().is_empty() || self.0.finding.replace(true) {
            return;
        }
        let t = self.clone();
        glib::spawn_future_local(async move {
            let api = &t.0.ctx.api;
            let res = api.call::<GetUsers>(FrontendGetUsersRequest {}).await;
            t.0.finding.set(false);
            let on = match (&res, &t.0.topic) {
                (Ok(res), Topic::Whisper(key)) => peer_networks(res, key),
                _ => Vec::new(),
            };
            t.send_whispers_over(&t.whisper_network(&on));
        });
    }

    /// The network to whisper over to a peer that is `on` these.
    fn whisper_network(&self, on: &[Vec<u8>]) -> Vec<u8> {
        let networks = self.0.ctx.networks.get();
        let mine: Vec<Vec<u8>> = networks.ordered().iter().map(|n| n.key.clone()).collect();
        let last = self.0.whispers.borrow().network_key();
        let last = self.0.network.clone().or(last);
        whisper_network(on, last.as_deref(), &mine)
    }

    fn send_whispers_over(&self, network_key: &[u8]) {
        let Topic::Whisper(peer_key) = &self.0.topic else {
            return;
        };
        for body in self.0.outbox.take() {
            let req = WhisperRequest {
                network_key: network_key.to_vec(),
                peer_key: peer_key.clone(),
                body,
                ..Default::default()
            };
            self.0.ctx.send::<Whisper>(req, "Couldn't send the whisper");
        }
    }

    /// Applies an event of the whisper watch for this thread's peer.
    pub fn whisper_event(&self, event: watch_whispers_response::Body) {
        use watch_whispers_response::Body;
        match event {
            Body::ThreadUpdate(t) => {
                if !t.alias.is_empty() {
                    self.0.label.replace(t.alias);
                }
                self.0.unread.set(t.unread_count);
                if self.on_screen() && t.unread_count > 0 {
                    self.read();
                }
                self.tell(Event::Label);
                return;
            }
            Body::WhisperUpdate(record) => self.0.whispers.borrow_mut().put(record),
            Body::WhisperDelete(d) => self.0.whispers.borrow_mut().remove(d.record_id),
            Body::ThreadDelete(_) => return,
        }
        self.0.view.reset(&self.0.whispers.borrow().messages());
    }

    fn submit(&self, body: &str) {
        let ctx = &self.0.ctx;
        let network_key = self.network_key();
        let command = command::parse(body);
        let server_key = match &self.0.topic {
            Topic::Room(key) => key.clone(),
            Topic::Whisper(_) => {
                // Only a room has commands.
                if command == Command::Exit {
                    return self.tell(Event::Exit);
                }
                self.0.outbox.borrow_mut().push(body.to_owned());
                return self.send_whispers();
            }
        };
        match command {
            Command::Send(body) => {
                let req = ClientSendMessageRequest {
                    network_key,
                    server_key,
                    body,
                };
                ctx.send::<ClientSendMessage>(req, "Couldn't send the message");
            }
            Command::Help => {
                let lines: Vec<String> = COMMANDS
                    .iter()
                    .map(|(name, takes)| format!("/{name} {takes}"))
                    .collect();
                self.say(&lines.join("\n"));
            }
            Command::Ignore { alias, duration } => {
                let req = IgnoreRequest {
                    network_key,
                    alias,
                    duration,
                };
                ctx.send::<Ignore>(req, "Couldn't ignore them");
            }
            Command::Unignore(alias) => {
                let req = UnignoreRequest {
                    network_key,
                    alias,
                    ..Default::default()
                };
                ctx.send::<Unignore>(req, "Couldn't unignore them");
            }
            Command::Highlight(alias) => {
                let req = HighlightRequest { network_key, alias };
                ctx.send::<Highlight>(req, "Couldn't highlight them");
            }
            Command::Unhighlight(alias) => {
                let req = UnhighlightRequest {
                    network_key,
                    alias,
                    ..Default::default()
                };
                ctx.send::<Unhighlight>(req, "Couldn't unhighlight them");
            }
            Command::Tag { alias, color } => {
                let req = TagRequest {
                    network_key,
                    alias,
                    color,
                };
                ctx.send::<Tag>(req, "Couldn't tag them");
            }
            Command::Untag(alias) => {
                let req = UntagRequest {
                    network_key,
                    alias,
                    ..Default::default()
                };
                ctx.send::<Untag>(req, "Couldn't untag them");
            }
            Command::Mute {
                alias,
                duration,
                message,
            } => {
                let req = ClientMuteRequest {
                    network_key,
                    server_key,
                    alias,
                    duration,
                    message,
                };
                ctx.send::<ClientMute>(req, "Couldn't mute them");
            }
            Command::Unmute(alias) => {
                let req = ClientUnmuteRequest {
                    network_key,
                    server_key,
                    alias,
                };
                ctx.send::<ClientUnmute>(req, "Couldn't unmute them");
            }
            Command::Whisper { alias, body } => {
                let req = WhisperRequest {
                    network_key,
                    alias,
                    body,
                    ..Default::default()
                };
                ctx.send::<Whisper>(req, "Couldn't send the whisper");
            }
            Command::MaxLines(n) => self.configure(|c| c.max_lines = n),
            Command::TimestampFormat(f) => self.configure(|c| {
                c.timestamp_format = f;
                c.show_time = true;
            }),
            Command::HideEmote(name) => self.configure(|c| {
                if !c.hidden_emotes.contains(&name) {
                    c.hidden_emotes.push(name);
                }
            }),
            Command::UnhideEmote(name) => {
                self.configure(|c| c.hidden_emotes.retain(|e| *e != name));
            }
            Command::ResetConfig => self.configure(|c| {
                *c = UiConfig {
                    version: c.version.take(),
                    ..default_config()
                };
            }),
            Command::Exit => self.tell(Event::Exit),
            Command::Invalid(why) => self.say(&why),
        }
    }

    fn configure(&self, f: impl FnOnce(&mut UiConfig)) {
        prefs::save(&self.0.ctx, f);
    }

    fn act(&self, action: Action) {
        let ctx = &self.0.ctx;
        let network_key = self.network_key();
        match action {
            Action::Send(body) => self.submit(&body),
            Action::Mention(nick) => self.0.composer.insert(&nick),
            Action::Copy(text) => self.0.root.clipboard().set_text(&text),
            Action::Whisper(who) => self.tell(Event::Whisper(who)),
            Action::Watch(viewed) => {
                if let Some(listing) = viewed.listing {
                    ctx.go(Go::Watch {
                        network_key: viewed.network_key,
                        listing,
                    });
                }
            }
            Action::Highlight(who, true) => ctx.send::<Highlight>(
                HighlightRequest {
                    network_key,
                    alias: who.nick,
                },
                "Couldn't highlight them",
            ),
            Action::Highlight(who, false) => ctx.send::<Unhighlight>(
                UnhighlightRequest {
                    network_key,
                    peer_key: who.peer_key,
                    ..Default::default()
                },
                "Couldn't unhighlight them",
            ),
            Action::Ignore(who, true) => ctx.send::<Ignore>(
                IgnoreRequest {
                    network_key,
                    alias: who.nick,
                    ..Default::default()
                },
                "Couldn't ignore them",
            ),
            Action::Ignore(who, false) => ctx.send::<Unignore>(
                UnignoreRequest {
                    network_key,
                    peer_key: who.peer_key,
                    ..Default::default()
                },
                "Couldn't unignore them",
            ),
            Action::Tag(who, Some(color)) => ctx.send::<Tag>(
                TagRequest {
                    network_key,
                    alias: who.nick,
                    color,
                },
                "Couldn't tag them",
            ),
            Action::Tag(who, None) => ctx.send::<Untag>(
                UntagRequest {
                    network_key,
                    peer_key: who.peer_key,
                    ..Default::default()
                },
                "Couldn't untag them",
            ),
        }
    }

    /// Says something to the user alone, over the composer.
    fn say(&self, text: &str) {
        self.0.notice_text.set_label(text);
        self.0.notice.set_visible(true);
    }

    fn read(&self) {
        if self.on_screen() {
            self.mark_read();
        }
    }

    pub fn mark_read(&self) {
        if let Topic::Whisper(peer_key) = &self.0.topic {
            let api = self.0.ctx.api.clone();
            let req = MarkWhispersReadRequest {
                peer_key: peer_key.clone(),
            };
            // A thread that isn't stored yet has nothing to mark.
            glib::spawn_future_local(async move {
                let _ = api.call::<MarkWhispersRead>(req).await;
            });
        }
        if self.0.unread.replace(0) > 0 {
            self.tell(Event::Label);
        }
    }

    pub fn set_shown(&self, shown: bool) {
        self.0.shown.set(shown);
        self.read();
    }

    /// Whether the user can see the thread.
    pub fn on_screen(&self) -> bool {
        self.0.shown.get() && self.0.root.is_mapped()
    }

    fn tell(&self, event: Event) {
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            // The panel redraws or drops the thread: not under its borrows.
            glib::idle_add_local_once(move || listener(event));
        }
    }

    pub fn on_change(&self, f: impl Fn(Event) + 'static) {
        self.0.listener.replace(Some(Rc::new(f)));
    }

    pub fn topic(&self) -> &Topic {
        &self.0.topic
    }

    /// A room's network, or the likeliest of a whisper's.
    pub fn network_key(&self) -> Vec<u8> {
        match &self.0.topic {
            Topic::Room(_) => self.0.network.clone().unwrap_or_default(),
            Topic::Whisper(_) => self.whisper_network(&[]),
        }
    }

    /// Puts the caret in the composer.
    pub fn focus(&self) {
        self.0
            .composer
            .widget()
            .child_focus(gtk::DirectionType::TabForward);
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    pub fn label(&self) -> String {
        self.0.label.borrow().clone()
    }

    pub fn icon(&self) -> Option<gdk::Texture> {
        self.0.icon.borrow().clone()
    }

    pub fn unread(&self) -> u32 {
        self.0.unread.get()
    }

    /// Leaves the thread.
    pub fn close(&self) {
        self.0.closed.set(true);
        self.0.listener.take();
        for task in self.0.tasks.take() {
            task.abort();
        }
        if let Some(id) = self.0.joined.take() {
            let api = self.0.ctx.api.clone();
            let network_key = self.network_key();
            glib::spawn_future_local(async move { part(&api, network_key, id).await });
        }
        // What was whispered before isn't waited for.
        self.0.finding.set(false);
        self.send_whispers();
    }
}

async fn part(api: &Api, network_key: Vec<u8>, id: u64) {
    // It fails if the listing ended first, which leaves it too.
    let _ = api
        .call::<Part>(FrontendPartRequest { network_key, id })
        .await;
}
