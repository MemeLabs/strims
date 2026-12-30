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
    AliasReservation, CreateInvitationRequest, CreateNetworkFromInvitationRequest,
    CreateServerRequest, DeleteNetworkRequest, DeletePeerRequest, GetNetworkRequest,
    GrantPeerInvitationRequest, ListAliasReservationsRequest, ListNetworksRequest,
    ListPeersRequest, Network, ResetAliasReservationCooldownRequest,
    ResetPeerRenameCooldownRequest, ServerConfig, TogglePeerBanRequest, UpdateAliasRequest,
    UpdateServerConfigRequest,
};
use strims_proto::r#type::CertificateBody;

use super::super::still;
use super::fields::{Choice, MAX_IMAGE, Picture, entry, link, password, switch};
use super::form::{Actions, List, Nav, Page, date, delete, required};
use crate::api::ApiError;
use crate::networks::root;
use crate::ui::Ctx;
use crate::ui::images::Takes;
use crate::ui::landing::{from_base64, valid_name};

fn name_of(n: &Network) -> String {
    n.certificate
        .as_ref()
        .and_then(root)
        .map(|r| r.subject)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".into())
}

/// What is wrong with the name the user goes by on a network. None is the
/// profile's.
fn bad_alias(alias: &str) -> Option<String> {
    let alias = alias.trim();
    (!alias.is_empty() && !valid_name(alias))
        .then(|| "A name is 3 to 20 letters, numbers and underscores".into())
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
                    let open = |build: fn(&Nav, u64) -> Page| {
                        let (nav, id) = (nav.clone(), n.id);
                        move || nav.push(&build(&nav, id))
                    };
                    Actions::new(&row, &nav.ctx, &reload)
                        .run("Create Invite", open(invite))
                        .run("Publish to a Bootstrap", open(publish));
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
    let alias = entry("Your name on it (optional)");
    let icon = Picture::new("Icon (optional)", Takes::Any, MAX_IMAGE);
    page.fields("", &[&name, &alias, &icon]);
    page.form.check(&name, {
        let name = name.clone();
        move || required(&name.text(), "Enter a name")
    });
    page.form.check(&alias, {
        let alias = alias.clone();
        move || bad_alias(&alias.text())
    });
    let ctx = nav.ctx.clone();
    let nav = nav.clone();
    page.submit(
        "Create Network",
        move || {
            let ctx = ctx.clone();
            let req = CreateServerRequest {
                name: name.text().trim().to_owned(),
                icon: icon.get(),
                alias: alias.text().trim().to_owned(),
            };
            async move {
                let res = ctx.api.call::<CreateServer>(req).await?;
                ctx.toast("Network created");
                Ok(res.network.unwrap_or_default().id)
            }
        },
        move |id| nav.replace(&edit(&nav, id)),
    );
    page
}

fn pop(nav: &Nav) -> impl Fn(()) + 'static {
    let nav = nav.clone();
    move |()| nav.pop()
}

pub fn join(nav: &Nav) -> Page {
    let page = Page::new("Join Network");
    let invite = entry("Invite code");
    let alias = entry("Your name on it (optional)");
    page.fields("", &[&invite, &alias]);
    page.form.check(&invite, {
        let invite = invite.clone();
        move || {
            from_base64(&invite.text())
                .is_none()
                .then(|| "That isn't an invite code".into())
        }
    });
    page.form.check(&alias, {
        let alias = alias.clone();
        move || bad_alias(&alias.text())
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Join Network",
        move || {
            let ctx = ctx.clone();
            let req = CreateNetworkFromInvitationRequest {
                alias: alias.text().trim().to_owned(),
                invitation: from_base64(&invite.text()).map(Invitation::InvitationBytes),
            };
            async move {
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
    let alias = entry("Your name on it");
    alias.set_show_apply_button(true);
    page.fields("", &[&alias]);
    page.form.check(&alias, {
        let alias = alias.clone();
        move || bad_alias(&alias.text())
    });
    let open = |title: &str, build: fn(&Nav, u64) -> Page| {
        let nav = nav.clone();
        link(title, move || nav.push(&build(&nav, id)))
    };
    page.group(
        "",
        &[
            &open("Create Invite", invite),
            &open("Publish to a Bootstrap", publish),
        ],
    );
    let server = page.group(
        "Server",
        &[
            &open("Icon", icon),
            &open("Directory", directory),
            &open("Peers", peers),
            &open("Reserved Names", reservations),
        ],
    );
    server.set_visible(false);
    let (ctx, form) = (nav.ctx.clone(), page.form.downgrade());
    alias.connect_apply(move |row| {
        let Some(form) = form.upgrade() else { return };
        let bad = bad_alias(&row.text());
        form.mark(row, bad.as_deref());
        if bad.is_some() {
            return;
        }
        let (ctx, alias) = (ctx.clone(), row.text().trim().to_owned());
        let edits = form.edits();
        glib::spawn_future_local(async move {
            let req = UpdateAliasRequest { id, alias };
            let failed = "Couldn't change the name";
            if ctx
                .call_or_toast::<UpdateAlias>(req, failed)
                .await
                .is_some()
            {
                form.clean(edits);
            }
        });
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    let title = page.page.downgrade();
    page.on_show(move |_| {
        let (ctx, form, title) = (ctx.clone(), form.clone(), title.clone());
        let (alias, server) = (alias.clone(), server.clone());
        async move {
            let network = get(&ctx, id).await?;
            if let Some(title) = title.upgrade() {
                title.set_title(&name_of(&network));
            }
            form.fill(|| alias.set_text(&network.alias));
            server.set_visible(network.server_config.is_some());
            Ok(())
        }
    });
    page
}

async fn get(ctx: &Ctx, id: u64) -> Result<Network, ApiError> {
    ctx.api
        .call::<Get>(GetNetworkRequest { id })
        .await?
        .network
        .ok_or_else(|| ApiError::new("the network is gone"))
}

/// The config of a network this profile runs.
async fn config(ctx: &Ctx, id: u64) -> Result<ServerConfig, ApiError> {
    let config = get(ctx, id).await?.server_config;
    config.ok_or_else(|| ApiError::new("someone else runs this network"))
}

fn invite(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Create Invite");
    let bootstrap = Choice::<u64>::searchable("Bootstrap");
    bootstrap.set(vec![("None".into(), 0)]);
    let group = page.fields("", &[&bootstrap]);
    group.set_description(Some(
        "An invite with a bootstrap also tells its holder where to find the network.",
    ));
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let bootstrap = bootstrap.clone();
        move |_| {
            let (ctx, form, bootstrap) = (ctx.clone(), form.clone(), bootstrap.clone());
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
                form.fill(|| {
                    bootstrap.set(options);
                    if let Some(first) = first {
                        bootstrap.select(&first);
                    }
                });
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
    let peer = Choice::<u64>::searchable("Bootstrap peer");
    page.fields("", &[&peer]);
    page.form.check(&peer, {
        let peer = peer.clone();
        move || {
            peer.get()
                .is_none()
                .then(|| "No connected bootstrap takes networks".into())
        }
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let peer = peer.clone();
        move |_| {
            let (ctx, form, peer) = (ctx.clone(), form.clone(), peer.clone());
            async move {
                let res = ctx
                    .api
                    .call::<ListBootstrapPeers>(ListBootstrapPeersRequest {})
                    .await?;
                let peers = res.peers.into_iter().map(|p| (p.label, p.peer_id));
                form.fill(|| peer.set(peers.collect()));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Publish",
        move || {
            let ctx = ctx.clone();
            let req = PublishNetworkToBootstrapPeerRequest {
                peer_id: peer.get().unwrap_or_default(),
                network_id,
            };
            async move {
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
            let (ctx, form, icon) = (ctx.clone(), form.clone(), icon.clone());
            async move {
                let config = config(&ctx, id).await?;
                form.fill(|| icon.store(config.icon));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
        move || {
            let (ctx, icon) = (ctx.clone(), icon.get());
            async move {
                let mut config = config(&ctx, id).await?;
                config.icon = icon;
                update(&ctx, id, config).await
            }
        },
        pop(nav),
    );
    page
}

async fn update(ctx: &Ctx, network_id: u64, config: ServerConfig) -> Result<(), ApiError> {
    let req = UpdateServerConfigRequest {
        network_id,
        server_config: Some(config),
    };
    ctx.api.call::<UpdateServerConfig>(req).await?;
    Ok(())
}

/// The fields of what a network's directory takes.
#[derive(Clone)]
struct DirectoryFields {
    swarm: adw::SwitchRow,
    angelthump: adw::SwitchRow,
    twitch: adw::SwitchRow,
    twitch_id: adw::EntryRow,
    twitch_secret: adw::PasswordEntryRow,
    youtube: adw::SwitchRow,
    youtube_key: adw::PasswordEntryRow,
}

impl DirectoryFields {
    fn new(page: &Page) -> DirectoryFields {
        let fields = DirectoryFields {
            swarm: switch("Allow streams shared on the network"),
            angelthump: switch("Allow AngelThump"),
            twitch: switch("Allow Twitch"),
            twitch_id: entry("Twitch client ID"),
            twitch_secret: password("Twitch client secret"),
            youtube: switch("Allow YouTube"),
            youtube_key: password("YouTube public API key"),
        };
        page.fields("", &[&fields.swarm, &fields.angelthump]);
        page.fields(
            "Twitch",
            &[&fields.twitch, &fields.twitch_id, &fields.twitch_secret],
        );
        page.fields("YouTube", &[&fields.youtube, &fields.youtube_key]);
        let secret: &adw::EntryRow = fields.twitch_secret.upcast_ref();
        let key: &adw::EntryRow = fields.youtube_key.upcast_ref();
        for (on, row, why) in [
            (
                &fields.twitch,
                &fields.twitch_id,
                "Twitch needs a client ID",
            ),
            (&fields.twitch, secret, "Twitch needs a client secret"),
            (&fields.youtube, key, "YouTube needs an API key"),
        ] {
            // One that is off isn't checked.
            on.bind_property("active", row, "sensitive")
                .sync_create()
                .build();
            let (text, form) = (row.clone(), page.form.downgrade());
            page.form.check(row, move || required(&text.text(), why));
            let row = row.downgrade();
            on.connect_active_notify(move |_| {
                if let (Some(form), Some(row)) = (form.upgrade(), row.upgrade()) {
                    form.mark(&row, None);
                }
            });
        }
        fields
    }

    fn store(&self, i: Integrations) {
        self.swarm.set_active(i.swarm.is_some_and(|s| s.enable));
        self.angelthump
            .set_active(i.angelthump.is_some_and(|s| s.enable));
        let t = i.twitch.unwrap_or_default();
        self.twitch.set_active(t.enable);
        self.twitch_id.set_text(&t.client_id);
        self.twitch_secret.set_text(&t.client_secret);
        let y = i.youtube.unwrap_or_default();
        self.youtube.set_active(y.enable);
        self.youtube_key.set_text(&y.public_api_key);
    }

    fn get(&self) -> Integrations {
        Integrations {
            angelthump: Some(integrations::AngelThump {
                enable: self.angelthump.is_active(),
            }),
            twitch: Some(integrations::Twitch {
                enable: self.twitch.is_active(),
                client_id: self.twitch_id.text().into(),
                client_secret: self.twitch_secret.text().into(),
            }),
            youtube: Some(integrations::YouTube {
                enable: self.youtube.is_active(),
                public_api_key: self.youtube_key.text().into(),
            }),
            swarm: Some(integrations::Swarm {
                enable: self.swarm.is_active(),
            }),
        }
    }
}

fn directory(nav: &Nav, id: u64) -> Page {
    let page = Page::new("Directory");
    let fields = DirectoryFields::new(&page);
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let fields = fields.clone();
        move |_| {
            let (ctx, form, fields) = (ctx.clone(), form.clone(), fields.clone());
            async move {
                let directory = config(&ctx, id).await?.directory;
                let integrations = directory.and_then(|d| d.integrations);
                form.fill(|| fields.store(integrations.unwrap_or_default()));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
        move || {
            let (ctx, integrations) = (ctx.clone(), fields.get());
            async move {
                let mut config = config(&ctx, id).await?;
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

/// Whether a reserved name is in use, and until when it is kept otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reserved {
    Active,
    Cooldown(i64),
    Free,
}

fn reserved(r: &AliasReservation, now: i64) -> Reserved {
    if !r.peer_key.is_empty() {
        Reserved::Active
    } else if r.reserved_until > now {
        Reserved::Cooldown(r.reserved_until)
    } else {
        Reserved::Free
    }
}

fn reservations(nav: &Nav, network_id: u64) -> Page {
    let page = Page::new("Reserved Names");
    let names = List::new(&page, "", "No names are reserved");
    let ctx = nav.ctx.clone();
    page.on_show(move |reload| {
        let (ctx, names) = (ctx.clone(), names.clone());
        async move {
            let mut res = ctx
                .api
                .call::<ListAliasReservations>(ListAliasReservationsRequest { network_id })
                .await?;
            res.alias_reservations
                .sort_by_cached_key(|r| r.alias.to_lowercase());
            let now = still::now();
            let rows = res.alias_reservations.into_iter().map(|r| {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&r.alias))
                    .build();
                match reserved(&r, now) {
                    Reserved::Active => row.set_subtitle("Active"),
                    Reserved::Free => row.set_subtitle("Free"),
                    Reserved::Cooldown(until) => {
                        // One kept for good is past what a date holds.
                        let until = match date(until).as_str() {
                            "" => String::new(),
                            date => format!(" until {date}"),
                        };
                        row.set_subtitle(&format!("On cooldown{until}"));
                        Actions::new(&row, &ctx, &reload).call::<ResetAliasReservationCooldown>(
                            "Release",
                            ResetAliasReservationCooldownRequest { id: r.id },
                        );
                    }
                }
                row
            });
            names.set(rows.collect());
            Ok(())
        }
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserved_name_a_peer_holds_is_active() {
        let name = |peer_key: &[u8], reserved_until| AliasReservation {
            peer_key: peer_key.to_vec(),
            reserved_until,
            ..Default::default()
        };
        // What the CA stores for a held name.
        let forever = i64::MAX / 1_000_000_000;
        assert_eq!(reserved(&name(&[1], forever), 100), Reserved::Active);
        assert_eq!(reserved(&name(&[], 200), 100), Reserved::Cooldown(200));
        assert_eq!(reserved(&name(&[], 100), 100), Reserved::Free);
        assert_eq!(reserved(&name(&[], 0), 100), Reserved::Free);
    }
}
