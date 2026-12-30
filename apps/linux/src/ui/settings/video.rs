// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sharing streams: the ingress a broadcaster sends to, and its channels.

use adw::prelude::*;
use gtk::glib;
use strims_proto::network::v1::directory::{
    ListingSnippet, ListingSnippetImage, listing_snippet_image,
};
use strims_proto::video::v1::hls_egress_methods as hls_rpc;
use strims_proto::video::v1::video_channel::Owner;
use strims_proto::video::v1::video_channel_frontend_methods as channel_rpc;
use strims_proto::video::v1::video_ingress_methods as rpc;
use strims_proto::video::v1::{self as pb, VideoChannel};

use super::form::{
    Color, List, Nav, Page, Picture, Row, delete, entry, invalid, link, network, switch,
};
use crate::ui::icon_button;

/// The most a channel's logo holds: it goes out with every listing.
const MAX_LOGO: usize = 32 * 1024 - 64;

pub fn video(nav: &Nav) -> Page {
    let page = Page::new("Video");
    let channels = link("Channels", {
        let nav = nav.clone();
        move || nav.push(&self::channels(&nav))
    });
    let hls = link("HLS Egress", {
        let nav = nav.clone();
        move || nav.push(&self::hls(&nav))
    });
    hls.set_visible(false);
    page.group("", &[&channels, &hls]);
    let enable = switch("Take streams over RTMP");
    let addr = entry("Server address, such as 127.0.0.1:1935");
    let public = entry("Public address (optional)");
    let ingress = page.group("Ingress", &[&enable, &addr, &public]);
    ingress.set_description(Some(
        "Send to it from OBS or another broadcaster with a channel's stream key.",
    ));
    let ctx = nav.ctx.clone();
    page.on_show({
        let (enable, addr, public) = (enable.clone(), addr.clone(), public.clone());
        let hls = hls.clone();
        move |_| {
            let ctx = ctx.clone();
            let (enable, addr, public) = (enable.clone(), addr.clone(), public.clone());
            let hls_row = hls.clone();
            async move {
                let res = ctx
                    .api
                    .call::<rpc::GetConfig>(pb::VideoIngressGetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                enable.set_active(c.enabled);
                addr.set_text(&c.server_addr);
                public.set_text(&c.public_server_addr);
                // Only a server's node has HLS to configure.
                let hls = ctx
                    .api
                    .call::<hls_rpc::IsSupported>(pb::HlsEgressIsSupportedRequest {})
                    .await;
                hls_row.set_visible(hls.is_ok_and(|r| r.supported));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let (enabled, server_addr) = (enable.is_active(), addr.text().trim().to_owned());
            let public_server_addr = public.text().trim().to_owned();
            async move {
                if enabled && server_addr.parse::<std::net::SocketAddr>().is_err() {
                    return invalid(
                        "the server address is an IP address and a port, such as 127.0.0.1:1935",
                    );
                }
                let old = ctx
                    .api
                    .call::<rpc::GetConfig>(pb::VideoIngressGetConfigRequest {})
                    .await?;
                let config = Some(pb::VideoIngressConfig {
                    enabled,
                    server_addr,
                    public_server_addr,
                    ..old.config.unwrap_or_default()
                });
                ctx.api
                    .call::<rpc::SetConfig>(pb::VideoIngressSetConfigRequest { config })
                    .await?;
                ctx.toast("Saved");
                Ok(())
            }
        },
        || (),
    );
    page
}

fn hls(nav: &Nav) -> Page {
    let page = Page::new("HLS Egress");
    let enable = switch("Serve streams over HLS");
    let public = entry("Public address, such as https://cdn.strims.gg");
    page.group("", &[&enable, &public]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let (enable, public) = (enable.clone(), public.clone());
        move |_| {
            let (ctx, enable, public) = (ctx.clone(), enable.clone(), public.clone());
            async move {
                let res = ctx
                    .api
                    .call::<hls_rpc::GetConfig>(pb::HlsEgressGetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                enable.set_active(c.enabled);
                public.set_text(&c.public_server_addr);
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    let nav = nav.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let config = Some(pb::HlsEgressConfig {
                enabled: enable.is_active(),
                public_server_addr: public.text().trim().to_owned(),
            });
            async move {
                ctx.api
                    .call::<hls_rpc::SetConfig>(pb::HlsEgressSetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        move || nav.pop(),
    );
    page
}

fn channels(nav: &Nav) -> Page {
    let page = Page::new("Channels");
    let channels = List::new(&page, "", "No channels yet");
    let new = link("Create Channel", {
        let nav = nav.clone();
        move || nav.push(&channel(&nav, None))
    });
    page.group("", &[&new]);
    let nav = nav.clone();
    page.on_show(move |reload| {
        let (nav, channels) = (nav.clone(), channels.clone());
        async move {
            let res = nav
                .ctx
                .api
                .call::<channel_rpc::List>(pb::VideoChannelListRequest {})
                .await?;
            let rows = res.channels.into_iter().map(|c| {
                let snippet = c.directory_listing_snippet.clone().unwrap_or_default();
                let name = match snippet.channel_name.as_str() {
                    "" => snippet.title.clone(),
                    name => name.to_owned(),
                };
                let id = c.id;
                let row = link(&name, {
                    let nav = nav.clone();
                    move || nav.push(&channel(&nav, Some(&c)))
                });
                row.set_subtitle(&glib::markup_escape_text(&snippet.title));
                let copy = icon_button("edit-copy-symbolic", "Copy stream key");
                copy.set_valign(gtk::Align::Center);
                let ctx = nav.ctx.clone();
                copy.connect_clicked(move |b| {
                    let (ctx, clipboard) = (ctx.clone(), b.clipboard());
                    glib::spawn_future_local(async move {
                        let req = pb::VideoIngressGetChannelUrlRequest { id };
                        if let Some(res) = ctx
                            .call_or_toast::<rpc::GetChannelUrl>(req, "Couldn't get the key")
                            .await
                        {
                            clipboard.set_text(&res.stream_key);
                            ctx.toast(&format!(
                                "Stream key copied. The server is {}",
                                res.server_addr
                            ));
                        }
                    });
                });
                row.add_suffix(&copy);
                delete::<channel_rpc::Delete>(
                    &row,
                    &nav.ctx,
                    &name,
                    &reload,
                    pb::VideoChannelDeleteRequest { id },
                );
                row
            });
            channels.set(rows.collect());
            Ok(())
        }
    });
    page
}

fn channel(nav: &Nav, old: Option<&VideoChannel>) -> Page {
    let page = Page::new(if old.is_some() {
        "Channel"
    } else {
        "Create Channel"
    });
    let name = entry("Channel name");
    let title = entry("Title");
    let description = entry("Description");
    let logo = Picture::new(&nav.ctx, "Logo", MAX_LOGO);
    let color = Color::new("Theme color", 0xf6_854e);
    let tags = entry("Tags, separated by commas");
    let network = network(&nav.ctx);
    let rows: [&dyn Row; 7] = [&name, &title, &description, &logo, &color, &tags, &network];
    page.group("", &rows);
    let snippet = old
        .and_then(|c| c.directory_listing_snippet.clone())
        .unwrap_or_default();
    if let Some(c) = old {
        name.set_text(&snippet.channel_name);
        title.set_text(&snippet.title);
        description.set_text(&snippet.description);
        tags.set_text(&snippet.tags.join(", "));
        color.set(snippet.theme_color);
        if let Some(listing_snippet_image::SourceOneof::Image(i)) =
            snippet.channel_logo.clone().and_then(|l| l.source_oneof)
        {
            logo.set(Some(i));
        }
        if let Some(Owner::Local(l)) = &c.owner {
            network.select(&l.network_key);
        }
    }
    let id = old.map(|c| c.id);
    let ctx = nav.ctx.clone();
    let nav = nav.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let network_key = network.get();
            let logo = logo.get();
            let snippet = ListingSnippet {
                channel_name: name.text().trim().to_owned(),
                title: title.text().trim().to_owned(),
                description: description.text().trim().to_owned(),
                tags: tags
                    .text()
                    .split(',')
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .collect(),
                theme_color: color.get(),
                channel_logo: logo.clone().map(|i| ListingSnippetImage {
                    source_oneof: Some(listing_snippet_image::SourceOneof::Image(i)),
                }),
                ..snippet.clone()
            };
            async move {
                for (what, text, max) in [
                    ("channel name", &snippet.channel_name, 100),
                    ("title", &snippet.title, 100),
                ] {
                    if text.is_empty() {
                        return invalid(&format!("enter a {what}"));
                    }
                    if text.chars().count() > max {
                        return invalid(&format!("the {what} is longer than {max} characters"));
                    }
                }
                if snippet.description.chars().count() > 500 {
                    return invalid("the description is longer than 500 characters");
                }
                if logo.is_none() {
                    return invalid("pick a logo");
                }
                let Some(network_key) = network_key else {
                    return invalid("a channel needs a network");
                };
                let directory_listing_snippet = Some(snippet);
                match id {
                    Some(id) => {
                        let req = pb::VideoChannelUpdateRequest {
                            id,
                            directory_listing_snippet,
                            network_key,
                        };
                        ctx.api.call::<channel_rpc::Update>(req).await?;
                    }
                    None => {
                        let req = pb::VideoChannelCreateRequest {
                            directory_listing_snippet,
                            network_key,
                        };
                        ctx.api.call::<channel_rpc::Create>(req).await?;
                    }
                }
                Ok(())
            }
        },
        move || nav.pop(),
    );
    page
}
