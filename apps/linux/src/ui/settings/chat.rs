// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile's chat servers, and their emotes, modifiers and tags.

use adw::prelude::*;
use gtk::{gdk, glib};
use strims_proto::chat::v1::chat_server_frontend_methods as rpc;
use strims_proto::chat::v1::emote_effect::{DefaultModifiers, Effect, SpriteAnimation};
use strims_proto::chat::v1::{
    self as pb, Emote, EmoteContributor, EmoteEffect, EmoteFileType, EmoteImage, EmoteScale,
    Modifier, Room, Server, Tag,
};
use strims_proto::r#type::{Image, ImageType};

use super::form::{
    Choice, Color, List, MAX_IMAGE, Nav, Page, Picture, Row, delete, entry, invalid, link, network,
    number, switch, value,
};
use crate::ui::emotes::Emotes;

fn pop(nav: &Nav) -> impl Fn() + 'static {
    let nav = nav.clone();
    move || nav.pop()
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
        let (nav, s) = (nav.clone(), s.clone());
        move || nav.push(&room(&nav, Some(&s)))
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

fn room(nav: &Nav, old: Option<&Server>) -> Page {
    let page = Page::new(if old.is_some() {
        "Chat Server"
    } else {
        "Create Chat Server"
    });
    let name = entry("Name");
    let network = network(&nav.ctx);
    page.group("", &[&name, &network]);
    let old = old.cloned();
    if let Some(s) = &old {
        name.set_text(&s.room.clone().unwrap_or_default().name);
        network.select(&s.network_key);
    }
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, old) = (ctx.clone(), old.clone());
            let (name, network_key) = (name.text().trim().to_owned(), network.get());
            async move {
                if name.is_empty() {
                    return invalid("enter a name");
                }
                let Some(network_key) = network_key else {
                    return invalid("a chat server needs a network");
                };
                match old {
                    Some(s) => {
                        let room = Room {
                            name,
                            ..s.room.unwrap_or_default()
                        };
                        let req = pb::UpdateServerRequest {
                            id: s.id,
                            network_key,
                            room: Some(room),
                        };
                        ctx.api.call::<rpc::UpdateServer>(req).await?;
                    }
                    None => {
                        let room = Room {
                            name,
                            ..Default::default()
                        };
                        let req = pb::CreateServerRequest {
                            network_key,
                            room: Some(room),
                        };
                        ctx.api.call::<rpc::CreateServer>(req).await?;
                    }
                }
                Ok(())
            }
        },
        // The page under this one shows the old name.
        {
            let nav = nav.clone();
            move || {
                nav.pop_to_root();
            }
        },
    );
    page
}

fn icon(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Room Icon");
    let icon = Picture::new(&nav.ctx, "Icon", MAX_IMAGE);
    page.group("", &[&icon]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let icon = icon.clone();
        move |_| {
            let (ctx, icon) = (ctx.clone(), icon.clone());
            async move {
                // It fails for a room without one.
                if let Ok(res) = ctx
                    .api
                    .call::<rpc::GetServerIcon>(pb::GetServerIconRequest { server_id })
                    .await
                    && icon.get().is_none()
                {
                    icon.set(res.server_icon.and_then(|i| i.image));
                }
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, image) = (ctx.clone(), icon.get());
            async move {
                if image.is_none() {
                    return invalid("pick a picture");
                }
                let req = pb::UpdateServerIconRequest { server_id, image };
                ctx.api.call::<rpc::UpdateServerIcon>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn emotes(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Emotes");
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Find an emote")
        .build();
    page.add(&search);
    let list = List::new(&page, "", "No emotes");
    page.header_button("list-add-symbolic", "Create emote", {
        let nav = nav.clone();
        move || nav.push(&emote(&nav, server_id, None))
    });
    let rows = std::rc::Rc::new(std::cell::RefCell::new(
        Vec::<(String, adw::ActionRow)>::new(),
    ));
    search.connect_search_changed({
        let rows = rows.clone();
        move |s| {
            let query = s.text().to_lowercase();
            for (name, row) in rows.borrow().iter() {
                row.set_visible(name.contains(&query));
            }
        }
    });
    let nav = nav.clone();
    page.on_show(move |reload| {
        let (nav, list, rows) = (nav.clone(), list.clone(), rows.clone());
        async move {
            let req = pb::ListEmotesRequest {
                server_id,
                ..Default::default()
            };
            let mut res = nav.ctx.api.call::<rpc::ListEmotes>(req).await?;
            res.emotes.sort_by_cached_key(|e| e.name.to_lowercase());
            let pictures = Emotes::default();
            let new: Vec<_> = res
                .emotes
                .into_iter()
                .map(|e| {
                    let key = e.name.to_lowercase();
                    let preview = gtk::Image::builder().pixel_size(32).build();
                    if let Some(sprite) = pictures.get(&e, true) {
                        preview.set_paintable(Some(&sprite));
                    }
                    let name = e.name.clone();
                    let mut about = e.labels.join(", ");
                    if !e.enable {
                        about = format!("Disabled {about}");
                    }
                    let id = e.id;
                    let row = link(&name, {
                        let nav = nav.clone();
                        move || nav.push(&emote(&nav, server_id, Some(&e)))
                    });
                    row.add_prefix(&preview);
                    row.set_subtitle(&glib::markup_escape_text(about.trim()));
                    delete::<rpc::DeleteEmote>(
                        &row,
                        &nav.ctx,
                        &name,
                        &reload,
                        pb::DeleteEmoteRequest { server_id, id },
                    );
                    (key, row)
                })
                .collect();
            list.set(new.iter().map(|(_, r)| r.clone()).collect());
            rows.replace(new);
            Ok(())
        }
    });
    page
}

fn words(text: &str) -> Vec<String> {
    text.split(',')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

fn emote(nav: &Nav, server_id: u64, old: Option<&Emote>) -> Page {
    let page = Page::new(if old.is_some() {
        "Emote"
    } else {
        "Create Emote"
    });
    let name = entry("Name");
    let picture = Picture::new(&nav.ctx, "Picture", MAX_IMAGE);
    let scale = Choice::new("Scale");
    scale.set(vec![
        ("1x".into(), EmoteScale::EmoteScale1x),
        ("2x".into(), EmoteScale::EmoteScale2x),
        ("4x".into(), EmoteScale::EmoteScale4x),
    ]);
    let enable = switch("Enabled");
    enable.set_active(true);
    page.group("", &[&name, &picture, &scale, &enable]);

    let animated = switch("Animated");
    let frames = number("Frames in the picture, left to right", 1, 1024, 1);
    let duration = number("Duration of a loop (ms)", 0, 600_000, 1_000);
    let loops = number("Loops", 1, 1_000, 1);
    let end = number("Frame to end on", 0, 1024, 0);
    let forever = switch("Loop forever");
    let alternate = switch("Alternate directions");
    page.group(
        "Animation",
        &[
            &animated, &frames, &duration, &loops, &end, &forever, &alternate,
        ],
    );
    for row in [
        frames.upcast_ref::<gtk::Widget>(),
        duration.upcast_ref(),
        loops.upcast_ref(),
        end.upcast_ref(),
        forever.upcast_ref(),
        alternate.upcast_ref(),
    ] {
        animated
            .bind_property("active", row, "sensitive")
            .sync_create()
            .build();
    }

    let modifiers = entry("Default modifiers, separated by commas");
    let labels = entry("Labels, separated by commas");
    let contributor = entry("Contributor");
    let contributor_link = entry("Contributor's link");
    page.group(
        "Details",
        &[&modifiers, &labels, &contributor, &contributor_link],
    );

    // Effects this form doesn't show, such as a style sheet, are kept.
    let mut kept: Vec<EmoteEffect> = Vec::new();
    if let Some(e) = old {
        name.set_text(&e.name);
        enable.set_active(e.enable);
        labels.set_text(&e.labels.join(", "));
        if let Some(c) = &e.contributor {
            contributor.set_text(&c.name);
            contributor_link.set_text(&c.link);
        }
        if let Some(i) = e.images.first() {
            scale.select(&i.scale());
            picture.set(Some(Image {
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
                    animated.set_active(true);
                    frames.set_value(f64::from(a.frame_count));
                    duration.set_value(f64::from(a.duration_ms));
                    loops.set_value(f64::from(a.iteration_count));
                    end.set_value(f64::from(a.end_on_frame));
                    forever.set_active(a.loop_forever);
                    alternate.set_active(a.alternate_direction);
                }
                Some(Effect::DefaultModifiers(m)) => modifiers.set_text(&m.modifiers.join(", ")),
                _ => kept.push(effect.clone()),
            }
        }
    }
    let id = old.map(|e| e.id);
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let (name, picture) = (name.text().trim().to_owned(), picture.get());
            let mut effects = kept.clone();
            if animated.is_active() {
                effects.push(EmoteEffect {
                    effect: Some(Effect::SpriteAnimation(SpriteAnimation {
                        frame_count: value(&frames),
                        duration_ms: value(&duration),
                        iteration_count: value(&loops),
                        end_on_frame: value(&end),
                        loop_forever: forever.is_active(),
                        alternate_direction: alternate.is_active(),
                    })),
                });
            }
            let modifiers = words(&modifiers.text());
            if !modifiers.is_empty() {
                effects.push(EmoteEffect {
                    effect: Some(Effect::DefaultModifiers(DefaultModifiers { modifiers })),
                });
            }
            let by = contributor.text().trim().to_owned();
            let contributor = (!by.is_empty()).then(|| EmoteContributor {
                name: by,
                link: contributor_link.text().trim().to_owned(),
            });
            let (labels, enable) = (words(&labels.text()), enable.is_active());
            let scale = scale.get().unwrap_or(EmoteScale::EmoteScale1x);
            async move {
                if name.is_empty() {
                    return invalid("enter a name");
                }
                let Some(picture) = picture else {
                    return invalid("pick a picture");
                };
                let file_type = match picture.r#type() {
                    ImageType::Png => EmoteFileType::FileTypePng,
                    ImageType::Gif => EmoteFileType::FileTypeGif,
                    _ => return invalid("an emote's picture is a PNG or a GIF"),
                };
                let images = vec![EmoteImage {
                    data: picture.data,
                    file_type: file_type.into(),
                    height: picture.height,
                    width: picture.width,
                    scale: scale.into(),
                }];
                match id {
                    Some(id) => {
                        let req = pb::UpdateEmoteRequest {
                            server_id,
                            id,
                            name,
                            images,
                            effects,
                            contributor,
                            labels,
                            enable,
                            ..Default::default()
                        };
                        ctx.api.call::<rpc::UpdateEmote>(req).await?;
                    }
                    None => {
                        let req = pb::CreateEmoteRequest {
                            server_id,
                            name,
                            images,
                            effects,
                            contributor,
                            labels,
                            enable,
                            ..Default::default()
                        };
                        ctx.api.call::<rpc::CreateEmote>(req).await?;
                    }
                }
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
    let priority = number("Priority", 0, 1_000_000, 0);
    let wraps = number("Extra wrappers", 0, 10, 0);
    let internal = switch("Internal");
    internal.set_subtitle("Messages can't name it");
    let chance = adw::SpinRow::with_range(0.0, 1.0, 0.001);
    chance.set_digits(4);
    chance.set_title("Chance to happen on its own");
    let rows: [&dyn Row; 5] = [&name, &priority, &wraps, &internal, &chance];
    page.group("", &rows).set_description(Some(
        "What a modifier looks like is a style sheet, which only the web UI edits and draws.",
    ));
    let old = old.cloned();
    if let Some(m) = &old {
        name.set_text(&m.name);
        priority.set_value(f64::from(m.priority));
        wraps.set_value(f64::from(m.extra_wrap_count));
        internal.set_active(m.internal);
        chance.set_value(m.proc_chance);
    }
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, old) = (ctx.clone(), old.clone());
            let name = name.text().trim().to_owned();
            let (priority, extra_wrap_count) = (value(&priority), value(&wraps));
            let (internal, proc_chance) = (internal.is_active(), chance.value());
            async move {
                if name.is_empty() {
                    return invalid("enter a name");
                }
                match old {
                    Some(m) => {
                        let req = pb::UpdateModifierRequest {
                            server_id,
                            id: m.id,
                            name,
                            priority,
                            internal,
                            extra_wrap_count,
                            proc_chance,
                            style_sheet: m.style_sheet,
                        };
                        ctx.api.call::<rpc::UpdateModifier>(req).await?;
                    }
                    None => {
                        let req = pb::CreateModifierRequest {
                            server_id,
                            name,
                            priority,
                            internal,
                            extra_wrap_count,
                            proc_chance,
                            style_sheet: None,
                        };
                        ctx.api.call::<rpc::CreateModifier>(req).await?;
                    }
                }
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
    let color = Color::new("Color", 0xff_9158);
    let sensitive = switch("Sensitive");
    sensitive.set_subtitle("People can hide messages with it");
    page.group("", &[&name, &color, &sensitive]);
    let id = old.map(|t| {
        name.set_text(&t.name);
        sensitive.set_active(t.sensitive);
        if let Ok(c) = gdk::RGBA::parse(&t.color) {
            color.set_rgba(&c);
        }
        t.id
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let name = name.text().trim().to_owned();
            let (color, sensitive) = (format!("#{:06x}", color.get()), sensitive.is_active());
            async move {
                if name.is_empty() {
                    return invalid("enter a name");
                }
                match id {
                    Some(id) => {
                        let req = pb::UpdateTagRequest {
                            server_id,
                            id,
                            name,
                            color,
                            sensitive,
                        };
                        ctx.api.call::<rpc::UpdateTag>(req).await?;
                    }
                    None => {
                        let req = pb::CreateTagRequest {
                            server_id,
                            name,
                            color,
                            sensitive,
                        };
                        ctx.api.call::<rpc::CreateTag>(req).await?;
                    }
                }
                Ok(())
            }
        },
        pop(nav),
    );
    page
}
