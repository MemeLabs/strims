// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sharing streams: the ingress a broadcaster sends to, and its channels.

use std::rc::Rc;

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
use strims_video::{ConfigError, MAX_ADDR_BYTES, check_hls_config, check_ingress_config};

use super::fields::{Color, NetworkPicker, Picture, TextArea, Words, entry, link, switch};
use super::form::{Actions, List, Nav, Page, delete, required};
use crate::ui::images::Takes;

/// The most a channel's logo holds: it goes out with every listing.
const MAX_LOGO: usize = 32 * 1024 - 64;

/// What is wrong with the address the ingress listens at.
fn bad_server(addr: &str) -> Option<String> {
    let config = pb::VideoIngressConfig {
        server_addr: addr.trim().to_owned(),
        ..Default::default()
    };
    match check_ingress_config(&config) {
        Ok(()) => None,
        Err(ConfigError::ServerAddrTooLong) => Some("The address is too long".into()),
        Err(_) => Some("The address is a host and a port, such as 127.0.0.1:1935".into()),
    }
}

/// What is wrong with the address broadcasters reach the ingress at: a
/// host, and a port if it isn't RTMP's.
fn bad_public(addr: &str) -> Option<String> {
    let addr = addr.trim();
    if addr.len() > MAX_ADDR_BYTES {
        return Some("The address is too long".into());
    }
    let port = addr
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()));
    let config = pb::VideoIngressConfig {
        server_addr: if port {
            addr.to_owned()
        } else {
            format!("{addr}:1935")
        },
        ..Default::default()
    };
    let ok = addr.is_empty()
        || matches!(
            check_ingress_config(&config),
            Ok(()) | Err(ConfigError::ServerAddrTooLong)
        );
    (!ok).then(|| "The address is a host, such as ingress.strims.gg".into())
}

fn bad_url(addr: &str) -> Option<String> {
    let config = pb::HlsEgressConfig {
        public_server_addr: addr.trim().to_owned(),
        ..Default::default()
    };
    match check_hls_config(&config) {
        Ok(()) => None,
        Err(ConfigError::PublicAddrTooLong) => Some("The address is too long".into()),
        Err(_) => Some("The address starts with https:// or http://".into()),
    }
}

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
    let public = entry("Public address (optional), such as ingress.strims.gg");
    let ingress = page.fields("Ingress", &[&enable, &addr, &public]);
    ingress.set_description(Some(
        "Send to it from OBS or another broadcaster with a channel's stream key.",
    ));
    page.form.check(&addr, {
        let addr = addr.clone();
        move || bad_server(&addr.text())
    });
    page.form.check(&public, {
        let public = public.clone();
        move || bad_public(&public.text())
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let (enable, addr, public) = (enable.clone(), addr.clone(), public.clone());
        let hls = hls.clone();
        move |_| {
            let (ctx, form) = (ctx.clone(), form.clone());
            let (enable, addr, public) = (enable.clone(), addr.clone(), public.clone());
            let hls_row = hls.clone();
            async move {
                let res = ctx
                    .api
                    .call::<rpc::GetConfig>(pb::VideoIngressGetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                form.fill(|| {
                    enable.set_active(c.enabled);
                    addr.set_text(&c.server_addr);
                    public.set_text(&c.public_server_addr);
                });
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
    page.save(
        move || {
            let ctx = ctx.clone();
            let enabled = enable.is_active();
            let server_addr = addr.text().trim().to_owned();
            let public_server_addr = public.text().trim().to_owned();
            async move {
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
                Ok(())
            }
        },
        page.saved(&nav.ctx),
    );
    page
}

fn hls(nav: &Nav) -> Page {
    let page = Page::new("HLS Egress");
    let enable = switch("Serve streams over HLS");
    let public = entry("Public address, such as https://cdn.strims.gg");
    page.fields("", &[&enable, &public]);
    page.form.check(&public, {
        let public = public.clone();
        move || bad_url(&public.text())
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let (enable, public) = (enable.clone(), public.clone());
        move |_| {
            let (ctx, form) = (ctx.clone(), form.clone());
            let (enable, public) = (enable.clone(), public.clone());
            async move {
                let res = ctx
                    .api
                    .call::<hls_rpc::GetConfig>(pb::HlsEgressGetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                form.fill(|| {
                    enable.set_active(c.enabled);
                    public.set_text(&c.public_server_addr);
                });
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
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
        pop(nav),
    );
    page
}

fn pop(nav: &Nav) -> impl Fn(()) + 'static {
    let nav = nav.clone();
    move |()| nav.pop()
}

/// Whether a channel is another device's or key's, or shared with one.
fn is_share(c: &VideoChannel) -> bool {
    matches!(c.owner, Some(Owner::LocalShare(_) | Owner::RemoteShare(_)))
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
            let api = &nav.ctx.api;
            let res = api
                .call::<channel_rpc::List>(pb::VideoChannelListRequest {})
                .await?;
            let mut rows = Vec::new();
            for c in res.channels {
                // Another key holder's channel has none.
                let url = api
                    .call::<rpc::GetChannelUrl>(pb::VideoIngressGetChannelUrlRequest { id: c.id })
                    .await
                    .ok();
                rows.push(channel_row(&nav, c, url, &reload));
            }
            channels.set(rows);
            Ok(())
        }
    });
    page
}

/// Where a broadcaster sends a channel's stream, without its key.
fn server(url: &pb::VideoIngressGetChannelUrlResponse) -> &str {
    url.url
        .strip_suffix(&url.stream_key)
        .unwrap_or_default()
        .trim_end_matches('/')
}

fn channel_row(
    nav: &Nav,
    c: VideoChannel,
    url: Option<pb::VideoIngressGetChannelUrlResponse>,
    reload: &Rc<dyn Fn()>,
) -> adw::ActionRow {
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
    let mut about = vec![snippet.title.as_str()];
    if let Some(url) = &url {
        about.push(server(url));
    }
    about.retain(|l| !l.is_empty());
    row.set_subtitle(&glib::markup_escape_text(&about.join("\n")));
    if let Some(url) = url {
        let copy = |what: &'static str, text: String| {
            let (ctx, row) = (nav.ctx.clone(), row.downgrade());
            move || {
                if let Some(row) = row.upgrade() {
                    row.clipboard().set_text(&text);
                    ctx.toast(&format!("{what} copied to the clipboard"));
                }
            }
        };
        let server = server(&url).to_owned();
        Actions::new(&row, &nav.ctx, reload)
            .run("Copy Stream Key", copy("Stream key", url.stream_key))
            .run("Copy Server", copy("Server", server))
            .run("Copy URL with Key", copy("URL", url.url));
    }
    delete::<channel_rpc::Delete>(
        &row,
        &nav.ctx,
        &name,
        reload,
        pb::VideoChannelDeleteRequest { id },
    );
    row
}

fn channel(nav: &Nav, old: Option<&VideoChannel>) -> Page {
    let page = Page::new(if old.is_some() {
        "Channel"
    } else {
        "Create Channel"
    });
    if old.is_some_and(is_share) {
        let note = adw::ActionRow::builder()
            .title("This channel is shared")
            .subtitle("Its listing is changed where it is shared from.")
            .build();
        note.add_prefix(&gtk::Image::from_icon_name("dialog-information-symbolic"));
        page.group("", &[&note]);
    }
    let name = entry("Channel name");
    let title = entry("Title");
    let description = TextArea::new("Description", 72, false);
    let logo = Picture::new("Logo", Takes::Any, MAX_LOGO);
    let color = Color::new("Theme color", 0xf6_854e);
    let tags = Words::new("Tags");
    let network = NetworkPicker::new(&nav.ctx);
    page.fields(
        "",
        &[&name, &title, &description, &logo, &color, &tags, &network],
    );
    let snippet = old
        .and_then(|c| c.directory_listing_snippet.clone())
        .unwrap_or_default();
    let stored_logo = snippet
        .channel_logo
        .as_ref()
        .and_then(|l| l.source_oneof.clone());
    page.form.fill(|| {
        let Some(c) = old else { return };
        name.set_text(&snippet.channel_name);
        title.set_text(&snippet.title);
        description.set_text(&snippet.description);
        tags.set(&snippet.tags);
        color.set(snippet.theme_color);
        match stored_logo.clone() {
            Some(listing_snippet_image::SourceOneof::Image(i)) => logo.store(Some(i)),
            Some(listing_snippet_image::SourceOneof::Url(url)) => {
                logo.say(&format!("Stays at {url} until you give another"));
            }
            None => {}
        }
        match &c.owner {
            Some(Owner::Local(l)) => network.store(&l.network_key),
            Some(Owner::RemoteShare(r)) => network.store(&r.network_key),
            Some(Owner::LocalShare(_)) | None => network.store(&[]),
        }
    });
    if old.is_some_and(is_share) {
        // Updating one would make it the profile's own.
        page.form.lock();
        return page;
    }
    for (row, what) in [(&name, "channel name"), (&title, "title")] {
        let text = row.clone();
        page.form.check(row, move || {
            let text = text.text();
            required(&text, &format!("Enter a {what}")).or_else(|| too_long(&text, 100))
        });
    }
    page.form.check(&description, {
        let description = description.clone();
        move || too_long(&description.text(), 500)
    });
    page.form.check(&logo, {
        let (logo, stored) = (logo.clone(), stored_logo.is_some());
        move || (logo.is_none() && !stored).then(|| "Pick a logo".into())
    });
    page.form.check(&network, {
        let network = network.clone();
        move || (!network.listed()).then(|| "Pick one of your networks".into())
    });
    let ctx = nav.ctx.clone();
    let read = move || {
        let channel_logo = match logo.picked() {
            Some(i) => Some(ListingSnippetImage {
                source_oneof: Some(listing_snippet_image::SourceOneof::Image(i)),
            }),
            None => snippet.channel_logo.clone(),
        };
        let snippet = ListingSnippet {
            channel_name: name.text().trim().to_owned(),
            title: title.text().trim().to_owned(),
            description: description.text().trim().to_owned(),
            tags: tags.get(),
            theme_color: color.get(),
            channel_logo,
            ..snippet.clone()
        };
        let network_key = network.get().unwrap_or_default();
        (ctx.clone(), Some(snippet), network_key)
    };
    let Some(id) = old.map(|c| c.id) else {
        page.submit(
            "Save",
            move || {
                let (ctx, directory_listing_snippet, network_key) = read();
                async move {
                    let req = pb::VideoChannelCreateRequest {
                        directory_listing_snippet,
                        network_key,
                    };
                    ctx.api.call::<channel_rpc::Create>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    page.save(
        move || {
            let (ctx, directory_listing_snippet, network_key) = read();
            async move {
                let req = pb::VideoChannelUpdateRequest {
                    id,
                    directory_listing_snippet,
                    network_key,
                };
                ctx.api.call::<channel_rpc::Update>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn too_long(text: &str, max: usize) -> Option<String> {
    (text.trim().chars().count() > max).then(|| format!("At most {max} characters"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ingress_takes_hostnames() {
        for ok in ["127.0.0.1:1935", "[::]:1935", "localhost:1935", " a.b:1 "] {
            assert_eq!(bad_server(ok), None, "{ok}");
        }
        for bad in ["", "localhost", "a b:1935", "host:0", "rtmp://host:1935"] {
            assert!(bad_server(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_public_address_is_a_host_with_or_without_a_port() {
        let long = "h".repeat(MAX_ADDR_BYTES);
        for ok in ["", "ingress.strims.gg", "a:1935", "[::1]", "[::1]:1", &long] {
            assert_eq!(bad_public(ok), None, "{ok}");
        }
        let longer = format!("{long}h");
        for bad in ["a b", "a:", "a:0", "a:65536", "rtmp://a", "a/live", &longer] {
            assert!(bad_public(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_listed_url_leaves_out_the_key() {
        let url = pb::VideoIngressGetChannelUrlResponse {
            url: "rtmp://host:1935/live/1-secret".into(),
            server_addr: "host:1935".into(),
            stream_key: "1-secret".into(),
        };
        assert_eq!(server(&url), "rtmp://host:1935/live");
    }
}
