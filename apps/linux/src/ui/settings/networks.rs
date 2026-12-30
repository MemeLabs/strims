// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The profile's networks: making, joining and managing them.

use adw::prelude::*;
use data_encoding::BASE64_NOPAD;
use gtk::glib;
use prost::Message;
use strims_proto::network::v1::bootstrap::bootstrap_frontend_methods::{
    ListClients, ListPeers as ListBootstrapPeers, PublishNetworkToPeer,
};
use strims_proto::network::v1::bootstrap::{
    ListBootstrapClientsRequest, ListBootstrapPeersRequest, PublishNetworkToBootstrapPeerRequest,
    bootstrap_client,
};
use strims_proto::network::v1::create_network_from_invitation_request::Invitation;
use strims_proto::network::v1::directory::server_config::{Integrations, integrations};
use strims_proto::network::v1::network_frontend_methods::{
    CreateInvitation, CreateNetworkFromInvitation, CreateServer, Delete, DeletePeer, Get,
    GrantPeerInvitation, List as ListNetworks, ListAliasReservations, ListPeers,
    ResetAliasReservationCooldown, ResetPeerRenameCooldown, TogglePeerBan, UpdateAlias,
    UpdateServerConfig,
};
use strims_proto::network::v1::{
    CreateInvitationRequest, CreateNetworkFromInvitationRequest, CreateServerRequest,
    DeleteNetworkRequest, DeletePeerRequest, GetNetworkRequest, GrantPeerInvitationRequest,
    ListAliasReservationsRequest, ListNetworksRequest, ListPeersRequest, Network,
    ResetAliasReservationCooldownRequest, ResetPeerRenameCooldownRequest, TogglePeerBanRequest,
    UpdateAliasRequest, UpdateServerConfigRequest,
};
use strims_proto::r#type::CertificateBody;

use super::form::{
    Actions, Choice, List, MAX_IMAGE, Nav, Page, Picture, date, delete, entry, invalid, link,
    switch,
};
use crate::api::ApiError;
use crate::networks::root;
use crate::ui::landing::{from_base64, valid_name};

fn name_of(n: &Network) -> String {
    n.certificate
        .as_ref()
        .and_then(root)
        .map(|r| r.subject)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".into())
}

/// The name the user goes by on a network, or none for the profile's.
fn alias(row: &adw::EntryRow) -> Result<String, ApiError> {
    let alias = row.text().trim().to_owned();
    if !alias.is_empty() && !valid_name(&alias) {
        return invalid("a name is 3 to 20 letters, numbers and underscores");
    }
    Ok(alias)
}

pub fn list(nav: &Nav) -> Page {
    let page = Page::new("Networks");
    let networks = List::new(&page, "", "No networks yet");
    page.on_show({
        let nav = nav.clone();
        move |reload| {
            let (nav, networks) = (nav.clone(), networks.clone());
            async move {
                let api = &nav.ctx.api;
                let res = api.call::<ListNetworks>(ListNetworksRequest {}).await?;
                let rows = res.networks.iter().map(|n| {
                    let expires = n
                        .certificate
                        .as_ref()
                        .and_then(|c| CertificateBody::decode(c.body.as_slice()).ok())
                        .map(|b| {
                            format!("Membership renews by {}", date(b.not_after.cast_signed()))
                        });
                    let row = link(&name_of(n), {
                        let (nav, id) = (nav.clone(), n.id);
                        move || nav.push(&edit(&nav, id))
                    });
                    row.set_subtitle(&expires.unwrap_or_default());
                    delete::<Delete>(
                        &row,
                        &nav.ctx,
                        &name_of(n),
                        &reload,
                        DeleteNetworkRequest { id: n.id },
                    );
                    row
                });
                networks.set(rows.collect());
                Ok(())
            }
        }
    });
    let new = link("Create Network", {
        let nav = nav.clone();
        move || nav.push(&create(&nav))
    });
    let join = link("Join with Invite", {
        let nav = nav.clone();
        move || nav.push(&self::join(&nav))
    });
    page.group("Add a Network", &[&new, &join]);
    page
}

pub fn create(nav: &Nav) -> Page {
    let page = Page::new("Create Network");
    let name = entry("Name");
    let alias_row = entry("Your name on it (optional)");
    let icon = Picture::new(&nav.ctx, "Icon (optional)", MAX_IMAGE);
    page.group("", &[&name, &alias_row, &icon]);
    let ctx = nav.ctx.clone();
    page.submit(
        "Create Network",
        move || {
            let ctx = ctx.clone();
            let (name, alias, icon) = (name.text().trim().to_owned(), alias(&alias_row), icon.get());
            async move {
                let ok = (3..=20).contains(&name.len())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
                if !ok {
                    return invalid("a network's name is 3 to 20 letters, numbers, dots, dashes and underscores");
                }
                let req = CreateServerRequest {
                    name,
                    icon,
                    alias: alias?,
                };
                ctx.api.call::<CreateServer>(req).await?;
                ctx.toast("Network created");
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn pop(nav: &Nav) -> impl Fn() + 'static {
    let nav = nav.clone();
    move || nav.pop()
}

pub fn join(nav: &Nav) -> Page {
    let page = Page::new("Join Network");
    let invite = entry("Invite code");
    let alias_row = entry("Your name on it (optional)");
    page.group("", &[&invite, &alias_row]);
    let ctx = nav.ctx.clone();
    page.submit(
        "Join Network",
        move || {
            let ctx = ctx.clone();
            let (invite, alias) = (from_base64(&invite.text()), alias(&alias_row));
            async move {
                let Some(invite) = invite else {
                    return invalid("that isn't an invite code");
                };
                let req = CreateNetworkFromInvitationRequest {
                    alias: alias?,
                    invitation: Some(Invitation::InvitationBytes(invite)),
                };
                ctx.api.call::<CreateNetworkFromInvitation>(req).await?;
                ctx.toast("Network joined");
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn edit(nav: &Nav, id: u64) -> Page {
    let page = Page::new("Network");
    let alias_row = entry("Your name on it");
    alias_row.set_show_apply_button(true);
    page.group("", &[&alias_row]);
    let invite = link("Create Invite", {
        let nav = nav.clone();
        move || nav.push(&self::invite(&nav, id))
    });
    let publish = link("Publish to a Bootstrap", {
        let nav = nav.clone();
        move || nav.push(&self::publish(&nav, id))
    });
    page.group("", &[&invite, &publish]);
    let icon = link("Icon", {
        let nav = nav.clone();
        move || nav.push(&self::icon(&nav, id))
    });
    let directory = link("Directory", {
        let nav = nav.clone();
        move || nav.push(&self::directory(&nav, id))
    });
    let peers = link("Peers", {
        let nav = nav.clone();
        move || nav.push(&self::peers(&nav, id))
    });
    let reservations = link("Reserved Names", {
        let nav = nav.clone();
        move || nav.push(&self::reservations(&nav, id))
    });
    let server = page.group("Server", &[&icon, &directory, &peers, &reservations]);
    server.set_visible(false);
    let ctx = nav.ctx.clone();
    alias_row.connect_apply(move |row| match alias(row) {
        Ok(alias) => {
            ctx.send::<UpdateAlias>(UpdateAliasRequest { id, alias }, "Couldn't change the name");
        }
        Err(e) => ctx.toast(&e.to_string()),
    });
    let ctx = nav.ctx.clone();
    let title = page.page.downgrade();
    page.on_show(move |_| {
        let (ctx, alias, server, title) = (
            ctx.clone(),
            alias_row.clone(),
            server.clone(),
            title.clone(),
        );
        async move {
            let network = get(&ctx, id).await?;
            if let Some(title) = title.upgrade() {
                title.set_title(&name_of(&network));
            }
            alias.set_text(&network.alias);
            server.set_visible(network.server_config.is_some());
            Ok(())
        }
    });
    page
}

async fn get(ctx: &crate::ui::Ctx, id: u64) -> Result<Network, ApiError> {
    ctx.api
        .call::<Get>(GetNetworkRequest { id })
        .await?
        .network
        .ok_or_else(|| ApiError::new("the network is gone"))
}

fn invite(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Create Invite");
    let bootstrap = Choice::<u64>::new("Bootstrap");
    bootstrap.set(vec![("None".into(), 0)]);
    let group = page.group("", &[&bootstrap]);
    group.set_description(Some(
        "An invite with a bootstrap also tells its holder where to find the network.",
    ));
    let ctx = nav.ctx.clone();
    page.on_show({
        let bootstrap = bootstrap.clone();
        move |_| {
            let (ctx, bootstrap) = (ctx.clone(), bootstrap.clone());
            async move {
                let res = ctx
                    .api
                    .call::<ListClients>(ListBootstrapClientsRequest {})
                    .await?;
                let mut options = vec![("None".to_owned(), 0)];
                options.extend(res.bootstrap_clients.into_iter().filter_map(|c| {
                    let bootstrap_client::ClientOptions::WebsocketOptions(o) = c.client_options?;
                    Some((o.url, c.id))
                }));
                let first = options.get(1).map(|(_, id)| *id);
                bootstrap.set(options);
                if let Some(first) = first {
                    bootstrap.select(&first);
                }
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    let clipboard = page.page.clipboard();
    page.submit(
        "Copy Invite",
        move || {
            let (ctx, clipboard) = (ctx.clone(), clipboard.clone());
            let bootstrap_client_id = bootstrap.get().unwrap_or(0);
            async move {
                let res = ctx
                    .api
                    .call::<CreateInvitation>(CreateInvitationRequest {
                        network_id,
                        bootstrap_client_id,
                    })
                    .await?;
                let invitation = res.invitation.unwrap_or_default().encode_to_vec();
                clipboard.set_text(&BASE64_NOPAD.encode(&invitation));
                ctx.toast("Invite copied to the clipboard");
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn publish(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Publish Network");
    let peer = Choice::<u64>::new("Bootstrap peer");
    page.group("", &[&peer]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let peer = peer.clone();
        move |_| {
            let (ctx, peer) = (ctx.clone(), peer.clone());
            async move {
                let res = ctx
                    .api
                    .call::<ListBootstrapPeers>(ListBootstrapPeersRequest {})
                    .await?;
                peer.set(
                    res.peers
                        .into_iter()
                        .map(|p| (p.label, p.peer_id))
                        .collect(),
                );
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Publish",
        move || {
            let (ctx, peer) = (ctx.clone(), peer.get());
            async move {
                let Some(peer_id) = peer else {
                    return invalid("no connected bootstrap takes networks");
                };
                let req = PublishNetworkToBootstrapPeerRequest {
                    peer_id,
                    network_id,
                };
                ctx.api.call::<PublishNetworkToPeer>(req).await?;
                ctx.toast("Network published");
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

fn icon(nav: &Nav, id: u64) -> Page {
    let page = Page::new("Network Icon");
    let icon = Picture::new(&nav.ctx, "Icon", MAX_IMAGE);
    page.group("", &[&icon]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let icon = icon.clone();
        move |_| {
            let (ctx, icon) = (ctx.clone(), icon.clone());
            async move {
                // Not over a picture the user just picked.
                if icon.get().is_none() {
                    icon.set(get(&ctx, id).await?.server_config.and_then(|c| c.icon));
                }
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, icon) = (ctx.clone(), icon.get());
            async move {
                let Some(icon) = icon else {
                    return invalid("pick a picture");
                };
                let mut config = get(&ctx, id).await?.server_config.unwrap_or_default();
                config.icon = Some(icon);
                update(&ctx, id, config).await
            }
        },
        pop(nav),
    );
    page
}

async fn update(
    ctx: &crate::ui::Ctx,
    network_id: u64,
    config: strims_proto::network::v1::ServerConfig,
) -> Result<(), ApiError> {
    let req = UpdateServerConfigRequest {
        network_id,
        server_config: Some(config),
    };
    ctx.api.call::<UpdateServerConfig>(req).await?;
    Ok(())
}

fn directory(nav: &Nav, id: u64) -> Page {
    let page = Page::new("Directory");
    let swarm = switch("Allow streams shared on the network");
    let angelthump = switch("Allow AngelThump");
    let twitch = switch("Allow Twitch");
    let twitch_id = entry("Twitch client ID");
    let twitch_secret = adw::PasswordEntryRow::builder()
        .title("Twitch client secret")
        .build();
    let youtube = switch("Allow YouTube");
    let youtube_key = adw::PasswordEntryRow::builder()
        .title("YouTube public API key")
        .build();
    page.group("", &[&swarm, &angelthump]);
    page.group("Twitch", &[&twitch, &twitch_id, &twitch_secret]);
    page.group("YouTube", &[&youtube, &youtube_key]);
    for (on, rows) in [
        (
            &twitch,
            vec![
                twitch_id.clone().upcast::<gtk::Widget>(),
                twitch_secret.clone().upcast(),
            ],
        ),
        (&youtube, vec![youtube_key.clone().upcast()]),
    ] {
        for row in rows {
            on.bind_property("active", &row, "sensitive")
                .sync_create()
                .build();
        }
    }
    let ctx = nav.ctx.clone();
    page.on_show({
        let (swarm, angelthump) = (swarm.clone(), angelthump.clone());
        let (twitch, twitch_id, twitch_secret) =
            (twitch.clone(), twitch_id.clone(), twitch_secret.clone());
        let (youtube, youtube_key) = (youtube.clone(), youtube_key.clone());
        move |_| {
            let ctx = ctx.clone();
            let (swarm, angelthump) = (swarm.clone(), angelthump.clone());
            let (twitch, twitch_id, twitch_secret) =
                (twitch.clone(), twitch_id.clone(), twitch_secret.clone());
            let (youtube, youtube_key) = (youtube.clone(), youtube_key.clone());
            async move {
                let config = get(&ctx, id).await?.server_config.unwrap_or_default();
                let i = config
                    .directory
                    .and_then(|d| d.integrations)
                    .unwrap_or_default();
                swarm.set_active(i.swarm.is_some_and(|s| s.enable));
                angelthump.set_active(i.angelthump.is_some_and(|s| s.enable));
                let t = i.twitch.unwrap_or_default();
                twitch.set_active(t.enable);
                twitch_id.set_text(&t.client_id);
                twitch_secret.set_text(&t.client_secret);
                let y = i.youtube.unwrap_or_default();
                youtube.set_active(y.enable);
                youtube_key.set_text(&y.public_api_key);
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let integrations = Integrations {
                angelthump: Some(integrations::AngelThump {
                    enable: angelthump.is_active(),
                }),
                twitch: Some(integrations::Twitch {
                    enable: twitch.is_active(),
                    client_id: twitch_id.text().into(),
                    client_secret: twitch_secret.text().into(),
                }),
                youtube: Some(integrations::YouTube {
                    enable: youtube.is_active(),
                    public_api_key: youtube_key.text().into(),
                }),
                swarm: Some(integrations::Swarm {
                    enable: swarm.is_active(),
                }),
            };
            async move {
                let (t, y) = (&integrations.twitch, &integrations.youtube);
                if t.as_ref().is_some_and(|t| {
                    t.enable && (t.client_id.is_empty() || t.client_secret.is_empty())
                }) {
                    return invalid("Twitch needs a client ID and secret");
                }
                if y.as_ref()
                    .is_some_and(|y| y.enable && y.public_api_key.is_empty())
                {
                    return invalid("YouTube needs an API key");
                }
                let mut config = get(&ctx, id).await?.server_config.unwrap_or_default();
                config
                    .directory
                    .get_or_insert_with(Default::default)
                    .integrations = Some(integrations);
                update(&ctx, id, config).await
            }
        },
        pop(nav),
    );
    page
}

fn peers(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Peers");
    let peers = List::new(&page, "", "Nobody has joined yet");
    let ctx = nav.ctx.clone();
    page.on_show(move |reload| {
        let (ctx, peers) = (ctx.clone(), peers.clone());
        async move {
            let mut res = ctx
                .api
                .call::<ListPeers>(ListPeersRequest { network_id })
                .await?;
            res.peers.sort_by_cached_key(|p| p.alias.to_lowercase());
            let rows = res.peers.into_iter().map(|p| {
                let joined = format!("Joined {}", date(p.created_at));
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&p.alias))
                    .subtitle(if p.is_banned {
                        format!("Banned · {joined}")
                    } else {
                        joined
                    })
                    .build();
                let id = p.id;
                Actions::new(&row, &ctx, &reload)
                    .call::<TogglePeerBan>(
                        if p.is_banned { "Unban" } else { "Ban" },
                        TogglePeerBanRequest {
                            id,
                            value: !p.is_banned,
                        },
                    )
                    .call::<GrantPeerInvitation>(
                        "Grant an Invite",
                        GrantPeerInvitationRequest { id, count: 1 },
                    )
                    .call::<ResetPeerRenameCooldown>(
                        "Let Them Rename Now",
                        ResetPeerRenameCooldownRequest { id },
                    );
                delete::<DeletePeer>(&row, &ctx, &p.alias, &reload, DeletePeerRequest { id });
                row
            });
            peers.set(rows.collect());
            Ok(())
        }
    });
    page
}

fn reservations(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Reserved Names");
    let names = List::new(&page, "", "No names are reserved");
    let ctx = nav.ctx.clone();
    page.on_show(move |reload| {
        let (ctx, names) = (ctx.clone(), names.clone());
        async move {
            let res = ctx
                .api
                .call::<ListAliasReservations>(ListAliasReservationsRequest { network_id })
                .await?;
            let now = glib::DateTime::now_utc().map_or(0, |t| t.to_unix());
            let rows = res.alias_reservations.into_iter().map(|r| {
                let held = r.reserved_until > now;
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&r.alias))
                    .build();
                if held {
                    row.set_subtitle(&format!("Until {}", date(r.reserved_until)));
                    Actions::new(&row, &ctx, &reload).call::<ResetAliasReservationCooldown>(
                        "Release",
                        ResetAliasReservationCooldownRequest { id: r.id },
                    );
                }
                row
            });
            names.set(rows.collect());
            Ok(())
        }
    });
    page
}
