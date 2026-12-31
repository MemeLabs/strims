// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile's chat servers, and their emotes, modifiers and tags.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use strims_proto::chat::v1::chat_server_frontend_methods as rpc;
use strims_proto::chat::v1::emote_effect::{CustomCss, DefaultModifiers, Effect, SpriteAnimation};
use strims_proto::chat::v1::{
    self as pb, Emote, EmoteContributor, EmoteEffect, EmoteFileType, EmoteImage, EmoteScale,
    Modifier, Room, Server, Tag,
};
use strims_proto::r#type::{Image, ImageType};

use super::bulk::bulk;
use super::fields::{
    Choice, Field, MAX_IMAGE, NetworkPicker, Picture, Words, css_color, entry, link, number,
    switch, value,
};
use super::form::{List, Nav, Page, delete, required};
use super::style::{self, Style};
use crate::api::ApiError;
use crate::ui::Ctx;
use crate::ui::emotes::{self, EmotePicture};
use crate::ui::images::Takes;

/// The largest extra wrapper count new here: each is an element drawn.
const MAX_WRAPS: u32 = 10;

fn pop(nav: &Nav) -> impl Fn(()) + 'static {
    let nav = nav.clone();
    move |()| nav.pop()
}

pub fn servers(nav: &Nav) -> Page {
    let page = Page::new("Chat Servers");
    let servers = List::new(&page, "", "No chat servers yet");
    let new = link("Create Chat Server", {
        let nav = nav.clone();
        move || nav.push(&room(&nav, None))
    });
    page.group("", &[&new]);
    let nav = nav.clone();
    page.on_show(move |reload| {
        let (nav, servers) = (nav.clone(), servers.clone());
        async move {
            let res = nav
                .ctx
                .api
                .call::<rpc::ListServers>(pb::ListServersRequest {})
                .await?;
            let rows = res.servers.into_iter().map(|s| {
                let name = s.room.clone().unwrap_or_default().name;
                let network = nav
                    .ctx
                    .networks
                    .get()
                    .by_key(&s.network_key)
                    .map(|n| n.name.clone());
                let id = s.id;
                let row = link(&name, {
                    let nav = nav.clone();
                    move || nav.push(&server(&nav, &s))
                });
                row.set_subtitle(&glib::markup_escape_text(&network.unwrap_or_default()));
                delete::<rpc::DeleteServer>(
                    &row,
                    &nav.ctx,
                    &name,
                    &reload,
                    pb::DeleteServerRequest { id },
                );
                row
            });
            servers.set(rows.collect());
            Ok(())
        }
    });
    page
}

fn server(nav: &Nav, s: &Server) -> Page {
    let id = s.id;
    let page = Page::new(&s.room.clone().unwrap_or_default().name);
    let open = |title: &str, build: fn(&Nav, u64) -> Page| {
        let nav = nav.clone();
        link(title, move || nav.push(&build(&nav, id)))
    };
    let edit = link("Name and Network", {
        let nav = nav.clone();
        move || nav.push(&room(&nav, Some(id)))
    });
    page.group(
        "",
        &[
            &edit,
            &open("Icon", icon),
            &open("Emotes", emotes),
            &open("Modifiers", modifiers),
            &open("Tags", tags),
        ],
    );
    let sync = adw::ActionRow::builder()
        .title("Send Assets Again")
        .subtitle("Gives everyone in the room its emotes, modifiers and tags anew")
        .activatable(true)
        .build();
    let ctx = nav.ctx.clone();
    sync.connect_activated(move |_| {
        let ctx = ctx.clone();
        glib::spawn_future_local(async move {
            let req = pb::SyncAssetsRequest {
                server_id: id,
                force_unified_update: true,
            };
            if ctx
                .call_or_toast::<rpc::SyncAssets>(req, "Couldn't send the assets")
                .await
                .is_some()
            {
                ctx.toast("Assets sent");
            }
        });
    });
    page.group("", &[&sync]);
    page
}

async fn get_server(ctx: &Ctx, id: u64) -> Result<Server, ApiError> {
    ctx.api
        .call::<rpc::GetServer>(pb::GetServerRequest { id })
        .await?
        .server
        .ok_or_else(|| ApiError::new("the chat server is gone"))
}

fn room(nav: &Nav, old: Option<u64>) -> Page {
    let page = Page::new(if old.is_some() {
        "Chat Server"
    } else {
        "Create Chat Server"
    });
    let name = entry("Name");
    let network = NetworkPicker::new(&nav.ctx);
    page.fields("", &[&name, &network]);
    page.form.check(&name, {
        let name = name.clone();
        move || required(&name.text(), "Enter a name")
    });
    page.form.check(&network, {
        let network = network.clone();
        move || (!network.listed()).then(|| "Pick one of your networks".into())
    });
    let ctx = nav.ctx.clone();
    let read = {
        let (name, network) = (name.clone(), network.clone());
        move || {
            let room = Room {
                name: name.text().trim().to_owned(),
                ..Default::default()
            };
            (ctx.clone(), network.get().unwrap_or_default(), room)
        }
    };
    let nav = nav.clone();
    let Some(id) = old else {
        page.submit(
            "Save",
            move || {
                let (ctx, network_key, room) = read();
                async move {
                    let req = pb::CreateServerRequest {
                        network_key,
                        room: Some(room),
                    };
                    let res = ctx.api.call::<rpc::CreateServer>(req).await?;
                    Ok(res.server.unwrap_or_default())
                }
            },
            move |created| nav.replace(&server(&nav, &created)),
        );
        return page;
    };
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show(move |_| {
        let (ctx, form) = (ctx.clone(), form.clone());
        let (name, network) = (name.clone(), network.clone());
        async move {
            let server = get_server(&ctx, id).await?;
            form.fill(|| {
                name.set_text(&server.room.unwrap_or_default().name);
                network.store(&server.network_key);
            });
            Ok(())
        }
    });
    page.save(
        move || {
            let (ctx, network_key, room) = read();
            async move {
                // The room holds more than its name.
                let old = get_server(&ctx, id).await?.room;
                let room = Room {
                    name: room.name,
                    ..old.unwrap_or_default()
                };
                let req = pb::UpdateServerRequest {
                    id,
                    network_key,
                    room: Some(room),
                };
                ctx.api.call::<rpc::UpdateServer>(req).await?;
                Ok(())
            }
        },
        // The page under this one shows the old name.
        move |()| nav.pop_to_root(),
    );
    page
}

fn icon(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Room Icon");
    let icon = Picture::new("Icon", Takes::Any, MAX_IMAGE);
    page.fields("", &[&icon]);
    page.form.check(&icon, {
        let icon = icon.clone();
        move || icon.is_none().then(|| "Pick a picture".into())
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let icon = icon.clone();
        move |_| {
            let (ctx, icon, form) = (ctx.clone(), icon.clone(), form.clone());
            async move {
                let res = ctx
                    .api
                    .call::<rpc::GetServerIcon>(pb::GetServerIconRequest { server_id })
                    .await?;
                form.fill(|| icon.store(res.server_icon.and_then(|i| i.image)));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
        move || {
            let (ctx, image) = (ctx.clone(), icon.get());
            async move {
                let req = pb::UpdateServerIconRequest { server_id, image };
                ctx.api.call::<rpc::UpdateServerIcon>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

/// An emote in the list.
struct EmoteRow {
    id: u64,
    /// Its name and labels, in lower case.
    text: Vec<String>,
    row: adw::ActionRow,
    check: gtk::CheckButton,
    picture: adw::Bin,
}

/// The listed emotes' pictures' sides.
const PICTURE: i32 = 32;

impl EmoteRow {
    fn show(&self, room: &emotes::Room, name: &str) {
        let picture = EmotePicture::new(room, name, (PICTURE, PICTURE));
        self.picture.set_child(picture.as_ref());
    }
}

/// The emotes listed, which of them the search finds, and those picked.
struct EmoteList {
    list: List,
    search: gtk::SearchEntry,
    all: gtk::CheckButton,
    actions: gtk::Box,
    rows: RefCell<Vec<EmoteRow>>,
    picked: RefCell<BTreeSet<u64>>,
    /// Has those whose pictures are here.
    room: emotes::Room,
    /// Counts the loads, as a later one ends the pictures' of the one before.
    loads: Cell<u64>,
    /// The checks are set by the list, not the user.
    setting: Cell<bool>,
}

impl EmoteList {
    /// Shows the rows the search finds.
    fn filter(&self) {
        let query = self.search.text().trim().to_lowercase();
        for r in self.rows.borrow().iter() {
            r.row.set_visible(r.text.iter().any(|t| t.contains(&query)));
        }
        self.refresh();
    }

    /// Forgets the pictures of emotes that aren't among `emotes`, whose names
    /// others can have now.
    fn forget_others(&self, emotes: &[Emote]) {
        let kept: BTreeSet<u64> = emotes.iter().map(|e| e.id).collect();
        let rows = self.rows.borrow();
        let ids = rows.iter().map(|r| r.id);
        self.room.apply(pb::AssetBundle {
            is_delta: true,
            removed_ids: ids.filter(|id| !kept.contains(id)).collect(),
            ..Default::default()
        });
    }

    /// The picked emotes that show.
    fn chosen(&self) -> Vec<u64> {
        let picked = self.picked.borrow();
        self.rows
            .borrow()
            .iter()
            .filter(|r| r.row.get_visible() && picked.contains(&r.id))
            .map(|r| r.id)
            .collect()
    }

    fn refresh(&self) {
        let chosen = self.chosen().len();
        let shown = self
            .rows
            .borrow()
            .iter()
            .filter(|r| r.row.get_visible())
            .count();
        self.setting.set(true);
        self.all.set_sensitive(shown > 0);
        self.all.set_active(shown > 0 && chosen == shown);
        self.all.set_inconsistent(chosen > 0 && chosen < shown);
        self.all.set_label(Some(&match chosen {
            0 => "Select all".to_owned(),
            n => format!("{n} selected"),
        }));
        self.setting.set(false);
        self.actions.set_sensitive(chosen > 0);
    }

    fn pick(&self, id: u64, on: bool) {
        if on {
            self.picked.borrow_mut().insert(id);
        } else {
            self.picked.borrow_mut().remove(&id);
        }
        if !self.setting.get() {
            self.refresh();
        }
    }

    /// Picks all that show, or none of them.
    fn pick_all(&self, on: bool) {
        if self.setting.replace(true) {
            return;
        }
        for r in self.rows.borrow().iter() {
            if r.row.get_visible() {
                r.check.set_active(on);
            }
        }
        self.setting.set(false);
        self.refresh();
    }

    fn set(&self, rows: Vec<EmoteRow>) {
        self.list.set(rows.iter().map(|r| r.row.clone()).collect());
        self.picked
            .borrow_mut()
            .retain(|id| rows.iter().any(|r| r.id == *id));
        self.rows.replace(rows);
        self.filter();
    }
}

/// Fetches the listed emotes' pictures one after the other: together they
/// don't fit a response.
async fn load_pictures(ctx: Ctx, emotes: Rc<EmoteList>, load: u64) {
    let ids: Vec<u64> = emotes.rows.borrow().iter().map(|r| r.id).collect();
    for id in ids {
        let res = ctx
            .api
            .call::<rpc::GetEmote>(pb::GetEmoteRequest { id })
            .await;
        // The page went, or loaded again.
        if emotes.loads.get() != load || emotes.search.root().is_none() {
            return;
        }
        let Some(emote) = res.ok().and_then(|r| r.emote) else {
            continue;
        };
        let name = emote.name.clone();
        emotes.room.apply(pb::AssetBundle {
            is_delta: true,
            emotes: vec![emote],
            ..Default::default()
        });
        if let Some(row) = emotes.rows.borrow().iter().find(|r| r.id == id) {
            row.show(&emotes.room, &name);
        }
    }
}

fn emotes(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Emotes");
    let one = link("Create Emote", {
        let nav = nav.clone();
        move || nav.push(&emote(&nav, server_id, None))
    });
    let several = link("Create Several Emotes", {
        let nav = nav.clone();
        move || nav.push(&bulk(&nav, server_id))
    });
    page.group("", &[&one, &several]);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Find an emote by name or label")
        .build();
    page.add(&search);
    let all = gtk::CheckButton::builder()
        .label("Select all")
        .hexpand(true)
        .build();
    let actions = gtk::Box::builder().spacing(6).build();
    let bar = gtk::Box::builder().spacing(12).build();
    bar.append(&all);
    bar.append(&actions);
    page.add(&bar);
    let emotes = Rc::new(EmoteList {
        list: List::new(&page, "", "No emotes"),
        search: search.clone(),
        all: all.clone(),
        actions: actions.clone(),
        rows: RefCell::default(),
        picked: RefCell::default(),
        room: nav.ctx.emotes.open_room(),
        loads: Cell::new(0),
        setting: Cell::new(false),
    });
    emotes.refresh();
    let weak = Rc::downgrade(&emotes);
    search.connect_search_changed(move |_| {
        if let Some(emotes) = weak.upgrade() {
            emotes.filter();
        }
    });
    let weak = Rc::downgrade(&emotes);
    all.connect_toggled(move |all| {
        if let Some(emotes) = weak.upgrade() {
            emotes.pick_all(all.is_active());
        }
    });
    let reload = Rc::new(RefCell::new(None::<Rc<dyn Fn()>>));
    for (label, enable) in [("Enable", true), ("Disable", false)] {
        let button = gtk::Button::with_label(label);
        actions.append(&button);
        let (ctx, weak, reload) = (nav.ctx.clone(), Rc::downgrade(&emotes), reload.clone());
        button.connect_clicked(move |_| {
            let Some(emotes) = weak.upgrade() else { return };
            let (ctx, reload) = (ctx.clone(), reload.borrow().clone());
            let req = pb::UpdateEmotesRequest {
                server_id,
                ids: emotes.chosen(),
                enable: Some(enable),
                ..Default::default()
            };
            glib::spawn_future_local(async move {
                let failed = "Couldn't change the emotes";
                ctx.call_or_toast::<rpc::UpdateEmotes>(req, failed).await;
                // If it failed, one of them may be gone.
                if let Some(reload) = reload {
                    reload();
                }
            });
        });
    }
    let nav = nav.clone();
    page.on_show(move |again| {
        reload.replace(Some(again.clone()));
        let (nav, emotes) = (nav.clone(), emotes.clone());
        async move {
            let req = pb::ListEmotesRequest {
                server_id,
                parts: vec![pb::list_emotes_request::Part::Meta.into()],
            };
            let mut res = nav.ctx.api.call::<rpc::ListEmotes>(req).await?;
            res.emotes.sort_by_cached_key(|e| e.name.to_lowercase());
            emotes.forget_others(&res.emotes);
            let rows = res
                .emotes
                .iter()
                .map(|e| emote_row(&nav, &emotes, server_id, e, &again));
            emotes.set(rows.collect());
            emotes.loads.set(emotes.loads.get() + 1);
            glib::spawn_future_local(load_pictures(
                nav.ctx.clone(),
                emotes.clone(),
                emotes.loads.get(),
            ));
            Ok(())
        }
    });
    page
}

fn emote_row(
    nav: &Nav,
    emotes: &Rc<EmoteList>,
    server_id: u64,
    e: &Emote,
    reload: &Rc<dyn Fn()>,
) -> EmoteRow {
    let id = e.id;
    let row = link(&e.name, {
        let nav = nav.clone();
        move || nav.push(&emote(&nav, server_id, Some(id)))
    });
    let picture = adw::Bin::builder().width_request(PICTURE).build();
    row.add_prefix(&picture);
    let check = gtk::CheckButton::builder()
        .active(emotes.picked.borrow().contains(&id))
        .valign(gtk::Align::Center)
        .build();
    let label = format!("Select {}", e.name);
    check.update_property(&[gtk::accessible::Property::Label(&label)]);
    let weak = Rc::downgrade(emotes);
    check.connect_toggled(move |check| {
        if let Some(emotes) = weak.upgrade() {
            emotes.pick(id, check.is_active());
        }
    });
    row.add_prefix(&check);
    let labels = e.labels.join(", ");
    let about = if e.enable {
        labels
    } else {
        format!("Disabled · {labels}")
    };
    row.set_subtitle(&glib::markup_escape_text(about.trim_end_matches(" · ")));
    delete::<rpc::DeleteEmote>(
        &row,
        &nav.ctx,
        &e.name,
        reload,
        pb::DeleteEmoteRequest { server_id, id },
    );
    let row = EmoteRow {
        id,
        text: std::iter::once(&e.name)
            .chain(&e.labels)
            .map(|t| t.to_lowercase())
            .collect(),
        row,
        check,
        picture,
    };
    // From an earlier load.
    row.show(&emotes.room, &e.name);
    row
}

/// Suggests the labels the server's emotes have.
pub fn suggest_labels(nav: &Nav, server_id: u64, labels: &Words) {
    let (ctx, labels) = (nav.ctx.clone(), labels.clone());
    glib::spawn_future_local(async move {
        let req = pb::ListEmoteLabelsRequest { server_id };
        if let Ok(res) = ctx.api.call::<rpc::ListEmoteLabels>(req).await {
            labels.suggest(res.labels);
        }
    });
}

fn wraps() -> adw::SpinRow {
    let row = number("Extra wrappers", 0, u32::MAX, 0);
    row.set_subtitle("Elements around it, for its style to use");
    row
}

fn check_wraps(page: &Page, wraps: &adw::SpinRow, stored: &Rc<Cell<u32>>) {
    let (row, stored) = (wraps.clone(), stored.clone());
    page.form.check(wraps, move || {
        let n = value(&row);
        (n > MAX_WRAPS && n != stored.get())
            .then(|| format!("More than {MAX_WRAPS} slow the chat down"))
    });
}

/// The fields of an emote.
#[derive(Clone)]
struct EmoteFields {
    name: adw::EntryRow,
    picture: Picture,
    scale: Choice<EmoteScale>,
    enable: adw::SwitchRow,
    animated: adw::SwitchRow,
    frames: adw::SpinRow,
    duration: adw::SpinRow,
    loops: adw::SpinRow,
    end: adw::SpinRow,
    forever: adw::SwitchRow,
    alternate: adw::SwitchRow,
    modifiers: Words,
    labels: Words,
    contributor: adw::EntryRow,
    contributor_link: adw::EntryRow,
    wraps: adw::SpinRow,
    adjacent: adw::SwitchRow,
    style: Style,
    stored_wraps: Rc<Cell<u32>>,
    /// The emote as it is stored, if it is.
    old: Rc<RefCell<Option<Emote>>>,
}

impl EmoteFields {
    fn new(page: &Page) -> EmoteFields {
        let name = entry("Name");
        let picture = Picture::new("Picture", Takes::Emote, MAX_IMAGE);
        let scale = Choice::new("Scale");
        scale.set(vec![
            ("1x".into(), EmoteScale::EmoteScale1x),
            ("2x".into(), EmoteScale::EmoteScale2x),
            ("4x".into(), EmoteScale::EmoteScale4x),
        ]);
        let enable = switch("Enabled");
        enable.set_active(true);
        page.fields("", &[&name, &picture, &scale, &enable]);

        let modifiers = Words::new("Default modifiers");
        let labels = Words::new("Labels");
        let contributor = entry("Contributor");
        let contributor_link = entry("Contributor's link");
        page.fields(
            "Details",
            &[&modifiers, &labels, &contributor, &contributor_link],
        );

        let animated = switch("Animated");
        let frames = number("Frames in the picture, left to right", 0, u32::MAX, 1);
        let duration = number("Duration of a loop (ms)", 0, u32::MAX, 1_000);
        let loops = number("Loops", 0, u32::MAX, 1);
        let end = number("Frame to end on", 0, u32::MAX, 0);
        let forever = switch("Loop forever");
        let alternate = switch("Alternate directions");
        let rows: [&dyn Field; 7] = [
            &animated, &frames, &duration, &loops, &end, &forever, &alternate,
        ];
        page.fields("Animation", &rows);
        for row in rows.iter().skip(1) {
            animated
                .bind_property("active", &row.widget(), "sensitive")
                .sync_create()
                .build();
        }

        let wraps = wraps();
        let adjacent = switch("Wrap adjacent emotes");
        let style = Style::new(page);
        page.fields("", &[&wraps, &adjacent]);
        let stored_wraps = Rc::<Cell<u32>>::default();
        check_wraps(page, &wraps, &stored_wraps);

        page.form.check(&name, {
            let name = name.clone();
            move || required(&name.text(), "Enter a name")
        });
        page.form.check(&picture, {
            let picture = picture.clone();
            move || picture.is_none().then(|| "Pick a picture".into())
        });
        EmoteFields {
            name,
            picture,
            scale,
            enable,
            animated,
            frames,
            duration,
            loops,
            end,
            forever,
            alternate,
            modifiers,
            labels,
            contributor,
            contributor_link,
            wraps,
            adjacent,
            style,
            stored_wraps,
            old: Rc::default(),
        }
    }

    fn store(&self, e: Emote) {
        self.name.set_text(&e.name);
        self.enable.set_active(e.enable);
        self.labels.set(&e.labels);
        if let Some(c) = &e.contributor {
            self.contributor.set_text(&c.name);
            self.contributor_link.set_text(&c.link);
        }
        if let Some(i) = e.images.first() {
            self.scale.select(&i.scale());
            self.picture.store(Some(Image {
                r#type: match i.file_type() {
                    EmoteFileType::FileTypeGif => ImageType::Gif,
                    _ => ImageType::Png,
                }
                .into(),
                width: i.width,
                height: i.height,
                data: i.data.clone(),
            }));
        }
        for effect in &e.effects {
            match &effect.effect {
                Some(Effect::SpriteAnimation(a)) => {
                    self.animated.set_active(true);
                    self.frames.set_value(f64::from(a.frame_count));
                    self.duration.set_value(f64::from(a.duration_ms));
                    self.loops.set_value(f64::from(a.iteration_count));
                    self.end.set_value(f64::from(a.end_on_frame));
                    self.forever.set_active(a.loop_forever);
                    self.alternate.set_active(a.alternate_direction);
                }
                Some(Effect::DefaultModifiers(m)) => self.modifiers.set(&m.modifiers),
                Some(Effect::CustomCss(c)) => {
                    self.stored_wraps.set(c.extra_wrap_count);
                    self.wraps.set_value(f64::from(c.extra_wrap_count));
                    self.adjacent.set_active(c.wrap_adjacent);
                    self.style.store(c.style_sheet.clone());
                }
                None => {}
            }
        }
        self.old.replace(Some(e));
    }

    /// Its images: a picture the user gave takes the place of all of them.
    fn images(&self) -> Vec<EmoteImage> {
        let scale = self.scale.get().unwrap_or(EmoteScale::EmoteScale1x);
        let picked = self.picture.picked().map(|i| {
            vec![EmoteImage {
                file_type: match i.r#type() {
                    ImageType::Gif => EmoteFileType::FileTypeGif,
                    _ => EmoteFileType::FileTypePng,
                }
                .into(),
                data: i.data,
                height: i.height,
                width: i.width,
                ..Default::default()
            }]
        });
        let old = || self.old.borrow().as_ref().map(|e| e.images.clone());
        let mut images = picked.or_else(old).unwrap_or_default();
        if let Some(first) = images.first_mut() {
            first.scale = scale.into();
        }
        images
    }

    async fn get(&self) -> Result<Emote, ApiError> {
        let mut effects = Vec::new();
        let mut effect = |e| effects.push(EmoteEffect { effect: Some(e) });
        if self.animated.is_active() {
            effect(Effect::SpriteAnimation(SpriteAnimation {
                frame_count: value(&self.frames),
                duration_ms: value(&self.duration),
                iteration_count: value(&self.loops),
                end_on_frame: value(&self.end),
                loop_forever: self.forever.is_active(),
                alternate_direction: self.alternate.is_active(),
            }));
        }
        let sheet = self.style.get().await?;
        let (extra_wrap_count, wrap_adjacent) = (value(&self.wraps), self.adjacent.is_active());
        if !style::is_empty(&sheet) || extra_wrap_count > 0 || wrap_adjacent {
            effect(Effect::CustomCss(CustomCss {
                style_sheet: Some(sheet),
                extra_wrap_count,
                wrap_adjacent,
            }));
        }
        let modifiers = self.modifiers.get();
        if !modifiers.is_empty() {
            effect(Effect::DefaultModifiers(DefaultModifiers { modifiers }));
        }
        let contributor = EmoteContributor {
            name: self.contributor.text().trim().to_owned(),
            link: self.contributor_link.text().trim().to_owned(),
        };
        Ok(Emote {
            name: self.name.text().trim().to_owned(),
            images: self.images(),
            effects,
            contributor: Some(contributor).filter(|c| *c != EmoteContributor::default()),
            labels: self.labels.get(),
            enable: self.enable.is_active(),
            ..Default::default()
        })
    }
}

fn emote(nav: &Nav, server_id: u64, id: Option<u64>) -> Page {
    let page = Page::new(if id.is_some() {
        "Emote"
    } else {
        "Create Emote"
    });
    let fields = EmoteFields::new(&page);
    suggest_labels(nav, server_id, &fields.labels);
    let (ctx, modifiers) = (nav.ctx.clone(), fields.modifiers.clone());
    glib::spawn_future_local(async move {
        let req = pb::ListModifiersRequest { server_id };
        if let Ok(res) = ctx.api.call::<rpc::ListModifiers>(req).await {
            modifiers.suggest(res.modifiers.into_iter().map(|m| m.name).collect());
        }
    });
    let ctx = nav.ctx.clone();
    let Some(id) = id else {
        page.submit(
            "Save",
            move || {
                let (ctx, fields) = (ctx.clone(), fields.clone());
                async move {
                    let e = fields.get().await?;
                    let req = pb::CreateEmoteRequest {
                        server_id,
                        name: e.name,
                        images: e.images,
                        effects: e.effects,
                        contributor: e.contributor,
                        labels: e.labels,
                        enable: e.enable,
                        ..Default::default()
                    };
                    ctx.api.call::<rpc::CreateEmote>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    page.on_show({
        let (ctx, fields, form) = (ctx.clone(), fields.clone(), page.form.clone());
        move |_| {
            let (ctx, fields, form) = (ctx.clone(), fields.clone(), form.clone());
            async move {
                let res = ctx
                    .api
                    .call::<rpc::GetEmote>(pb::GetEmoteRequest { id })
                    .await?;
                let emote = res
                    .emote
                    .ok_or_else(|| ApiError::new("the emote is gone"))?;
                form.fill(|| fields.store(emote));
                Ok(())
            }
        }
    });
    page.save(
        move || {
            let (ctx, fields) = (ctx.clone(), fields.clone());
            async move {
                let e = fields.get().await?;
                let req = pb::UpdateEmoteRequest {
                    server_id,
                    id,
                    name: e.name,
                    images: e.images,
                    effects: e.effects,
                    contributor: e.contributor,
                    labels: e.labels,
                    enable: e.enable,
                    ..Default::default()
                };
                ctx.api.call::<rpc::UpdateEmote>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn modifiers(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Modifiers");
    let list = List::new(&page, "", "No modifiers");
    page.header_button("list-add-symbolic", "Create modifier", {
        let nav = nav.clone();
        move || nav.push(&modifier(&nav, server_id, None))
    });
    let nav = nav.clone();
    page.on_show(move |reload| {
        let (nav, list) = (nav.clone(), list.clone());
        async move {
            let res = nav
                .ctx
                .api
                .call::<rpc::ListModifiers>(pb::ListModifiersRequest { server_id })
                .await?;
            let rows = res.modifiers.into_iter().map(|m| {
                let (name, id) = (m.name.clone(), m.id);
                let row = link(&name, {
                    let nav = nav.clone();
                    move || nav.push(&modifier(&nav, server_id, Some(&m)))
                });
                delete::<rpc::DeleteModifier>(
                    &row,
                    &nav.ctx,
                    &name,
                    &reload,
                    pb::DeleteModifierRequest { server_id, id },
                );
                row
            });
            list.set(rows.collect());
            Ok(())
        }
    });
    page
}

fn modifier(nav: &Nav, server_id: u64, old: Option<&Modifier>) -> Page {
    let page = Page::new(if old.is_some() {
        "Modifier"
    } else {
        "Create Modifier"
    });
    let name = entry("Name");
    let priority = number("Priority", 0, u32::MAX, 0);
    let wraps = wraps();
    let internal = switch("Internal");
    internal.set_subtitle("Messages can't name it");
    let chance = adw::SpinRow::with_range(0.0, 1.0, 0.001);
    chance.set_digits(4);
    chance.set_title("Chance to happen on its own");
    page.fields("", &[&name, &priority, &internal, &chance]);
    internal
        .bind_property("active", &chance, "sensitive")
        .sync_create()
        .build();
    let style = Style::new(&page);
    page.fields("", &[&wraps]);
    page.form.check(&name, {
        let name = name.clone();
        move || required(&name.text(), "Enter a name")
    });
    let stored = Rc::new(Cell::new(old.map_or(0, |m| m.extra_wrap_count)));
    check_wraps(&page, &wraps, &stored);
    let old = old.cloned();
    if let Some(m) = &old {
        page.form.fill(|| {
            name.set_text(&m.name);
            priority.set_value(f64::from(m.priority));
            wraps.set_value(f64::from(m.extra_wrap_count));
            internal.set_active(m.internal);
            chance.set_value(m.proc_chance);
            style.store(m.style_sheet.clone());
        });
    }
    let read = {
        let old = old.clone();
        move || {
            chance.update();
            // The row rounds what it shows.
            let proc_chance = match &old {
                Some(m) if (m.proc_chance - chance.value()).abs() < 1e-4 => m.proc_chance,
                _ => chance.value(),
            };
            let had = old.as_ref().is_some_and(|m| m.style_sheet.is_some());
            let modifier = Modifier {
                name: name.text().trim().to_owned(),
                priority: value(&priority),
                internal: internal.is_active(),
                extra_wrap_count: value(&wraps),
                proc_chance,
                ..Default::default()
            };
            let style = style.clone();
            async move {
                let sheet = style.get().await?;
                Ok::<_, ApiError>(Modifier {
                    style_sheet: Some(sheet).filter(|s| had || !style::is_empty(s)),
                    ..modifier
                })
            }
        }
    };
    let ctx = nav.ctx.clone();
    let Some(old) = old else {
        page.submit(
            "Save",
            move || {
                let (ctx, modifier) = (ctx.clone(), read());
                async move {
                    let m = modifier.await?;
                    let req = pb::CreateModifierRequest {
                        server_id,
                        name: m.name,
                        priority: m.priority,
                        internal: m.internal,
                        extra_wrap_count: m.extra_wrap_count,
                        proc_chance: m.proc_chance,
                        style_sheet: m.style_sheet,
                    };
                    ctx.api.call::<rpc::CreateModifier>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    let id = old.id;
    page.save(
        move || {
            let (ctx, modifier) = (ctx.clone(), read());
            async move {
                let m = modifier.await?;
                let req = pb::UpdateModifierRequest {
                    server_id,
                    id,
                    name: m.name,
                    priority: m.priority,
                    internal: m.internal,
                    extra_wrap_count: m.extra_wrap_count,
                    proc_chance: m.proc_chance,
                    style_sheet: m.style_sheet,
                };
                ctx.api.call::<rpc::UpdateModifier>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn tags(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Tags");
    let list = List::new(&page, "", "No tags");
    page.header_button("list-add-symbolic", "Create tag", {
        let nav = nav.clone();
        move || nav.push(&tag(&nav, server_id, None))
    });
    let nav = nav.clone();
    page.on_show(move |reload| {
        let (nav, list) = (nav.clone(), list.clone());
        async move {
            let res = nav
                .ctx
                .api
                .call::<rpc::ListTags>(pb::ListTagsRequest { server_id })
                .await?;
            let rows = res.tags.into_iter().map(|t| {
                let (name, id, sensitive) = (t.name.clone(), t.id, t.sensitive);
                let row = link(&name, {
                    let nav = nav.clone();
                    move || nav.push(&tag(&nav, server_id, Some(&t)))
                });
                if sensitive {
                    row.set_subtitle("Sensitive");
                }
                delete::<rpc::DeleteTag>(
                    &row,
                    &nav.ctx,
                    &name,
                    &reload,
                    pb::DeleteTagRequest { server_id, id },
                );
                row
            });
            list.set(rows.collect());
            Ok(())
        }
    });
    page
}

fn tag(nav: &Nav, server_id: u64, old: Option<&Tag>) -> Page {
    let page = Page::new(if old.is_some() { "Tag" } else { "Create Tag" });
    let name = entry("Name");
    let color = css_color("Color");
    let sensitive = switch("Sensitive");
    sensitive.set_subtitle("People can hide messages with it");
    page.fields("", &[&name, &color, &sensitive]);
    for (row, why) in [(&name, "Enter a name"), (&color, "Pick a color")] {
        let text = row.clone();
        page.form.check(row, move || required(&text.text(), why));
    }
    page.form.fill(|| match old {
        Some(t) => {
            name.set_text(&t.name);
            color.set_text(&t.color);
            sensitive.set_active(t.sensitive);
        }
        None => color.set_text("#ff9158"),
    });
    let ctx = nav.ctx.clone();
    let read = move || {
        let text = |row: &adw::EntryRow| row.text().trim().to_owned();
        (
            ctx.clone(),
            text(&name),
            text(&color),
            sensitive.is_active(),
        )
    };
    let Some(id) = old.map(|t| t.id) else {
        page.submit(
            "Save",
            move || {
                let (ctx, name, color, sensitive) = read();
                async move {
                    let req = pb::CreateTagRequest {
                        server_id,
                        name,
                        color,
                        sensitive,
                    };
                    ctx.api.call::<rpc::CreateTag>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    page.save(
        move || {
            let (ctx, name, color, sensitive) = read();
            async move {
                let req = pb::UpdateTagRequest {
                    server_id,
                    id,
                    name,
                    color,
                    sensitive,
                };
                ctx.api.call::<rpc::UpdateTag>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}
