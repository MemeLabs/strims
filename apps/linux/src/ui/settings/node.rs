// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's settings: where it finds networks, what it seeds, its links.

use adw::prelude::*;
use data_encoding::BASE32_NOPAD;
use gtk::glib;
use strims_proto::autoseed::v1 as autoseed_pb;
use strims_proto::autoseed::v1::autoseed_frontend_methods as autoseed_rpc;
use strims_proto::debug::v1 as debug_pb;
use strims_proto::debug::v1::debug_methods as debug_rpc;
use strims_proto::network::v1::bootstrap as pb;
use strims_proto::network::v1::bootstrap::bootstrap_frontend_methods as rpc;
use strims_proto::network::v1::bootstrap::{
    bootstrap_client, create_bootstrap_client_request, update_bootstrap_client_request,
};
use strims_proto::vnic::v1 as vnic_pb;
use strims_proto::vnic::v1::vnic_frontend_methods as vnic_rpc;

use super::form::{
    Actions, Choice, List, Nav, Page, date, delete, entry, invalid, link, network, number, switch,
    value,
};
use crate::rate;

fn saved(nav: &Nav) -> impl Fn() + 'static {
    let ctx = nav.ctx.clone();
    move || ctx.toast("Saved")
}

fn pop(nav: &Nav) -> impl Fn() + 'static {
    let nav = nav.clone();
    move || nav.pop()
}

pub fn bootstraps(nav: &Nav) -> Page {
    let page = Page::new("Bootstraps");
    let clients = List::new(&page, "", "No bootstraps yet");
    let new = link("Add Bootstrap", {
        let nav = nav.clone();
        move || nav.push(&bootstrap(&nav, None))
    });
    page.group("", &[&new]);
    let publishing = switch("Let peers publish networks here");
    page.group("This Node", &[&publishing]);
    page.on_show({
        let (nav, publishing) = (nav.clone(), publishing.clone());
        move |reload| {
            let (nav, clients, publishing) = (nav.clone(), clients.clone(), publishing.clone());
            async move {
                let api = &nav.ctx.api;
                let res = api
                    .call::<rpc::ListClients>(pb::ListBootstrapClientsRequest {})
                    .await?;
                let rows = res.bootstrap_clients.into_iter().map(|c| {
                    let options = match c.client_options {
                        Some(bootstrap_client::ClientOptions::WebsocketOptions(o)) => o,
                        None => Default::default(),
                    };
                    let row = link(&options.url, {
                        let (nav, id, options) = (nav.clone(), c.id, options.clone());
                        move || nav.push(&bootstrap(&nav, Some((id, options.clone()))))
                    });
                    delete::<rpc::DeleteClient>(
                        &row,
                        &nav.ctx,
                        "this bootstrap",
                        &reload,
                        pb::DeleteBootstrapClientRequest { id: c.id },
                    );
                    row
                });
                clients.set(rows.collect());
                let res = api.call::<rpc::GetConfig>(pb::GetConfigRequest {}).await?;
                publishing.set_active(res.config.is_some_and(|c| c.enable_publishing));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let enable_publishing = publishing.is_active();
            async move {
                let config = Some(pb::Config { enable_publishing });
                ctx.api
                    .call::<rpc::SetConfig>(pb::SetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        saved(nav),
    );
    page
}

fn bootstrap(nav: &Nav, client: Option<(u64, pb::BootstrapClientWebSocketOptions)>) -> Page {
    let page = Page::new(if client.is_some() {
        "Bootstrap"
    } else {
        "Add Bootstrap"
    });
    let url = entry("URL, such as wss://bootstrap.strims.gg");
    let insecure = switch("Skip TLS verification");
    insecure.set_subtitle("Anyone on the way can read and change what is sent");
    page.group("", &[&url, &insecure]);
    let id = client.map(|(id, o)| {
        url.set_text(&o.url);
        insecure.set_active(o.insecure_skip_verify_tls);
        id
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let options = pb::BootstrapClientWebSocketOptions {
                url: url.text().trim().to_owned(),
                insecure_skip_verify_tls: insecure.is_active(),
            };
            async move {
                if !["ws://", "wss://"]
                    .iter()
                    .any(|p| options.url.starts_with(p))
                {
                    return invalid("a bootstrap's URL starts with wss:// or ws://");
                }
                match id {
                    Some(id) => {
                        use update_bootstrap_client_request::ClientOptions;
                        ctx.api
                            .call::<rpc::UpdateClient>(pb::UpdateBootstrapClientRequest {
                                id,
                                client_options: Some(ClientOptions::WebsocketOptions(options)),
                            })
                            .await?;
                    }
                    None => {
                        use create_bootstrap_client_request::ClientOptions;
                        ctx.api
                            .call::<rpc::CreateClient>(pb::CreateBootstrapClientRequest {
                                client_options: Some(ClientOptions::WebsocketOptions(options)),
                            })
                            .await?;
                    }
                }
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

pub fn autoseed(nav: &Nav) -> Page {
    let page = Page::new("Autoseed");
    let enable = switch("Seed the swarms below");
    page.group("", &[&enable]);
    let rules = List::new(&page, "Rules", "No rules yet");
    let new = link("Add Rule", {
        let nav = nav.clone();
        move || nav.push(&rule(&nav, None))
    });
    page.group("", &[&new]);
    page.on_show({
        let (nav, enable) = (nav.clone(), enable.clone());
        move |reload| {
            let (nav, enable, rules) = (nav.clone(), enable.clone(), rules.clone());
            async move {
                let api = &nav.ctx.api;
                let res = api
                    .call::<autoseed_rpc::GetConfig>(autoseed_pb::GetConfigRequest {})
                    .await?;
                enable.set_active(res.config.is_some_and(|c| c.enable));
                let res = api
                    .call::<autoseed_rpc::ListRules>(autoseed_pb::ListRulesRequest {})
                    .await?;
                let rows = res.rules.into_iter().map(|r| {
                    let row = link(&r.label, {
                        let (nav, r) = (nav.clone(), r.clone());
                        move || nav.push(&rule(&nav, Some(r.clone())))
                    });
                    delete::<autoseed_rpc::DeleteRule>(
                        &row,
                        &nav.ctx,
                        &r.label,
                        &reload,
                        autoseed_pb::DeleteRuleRequest { id: r.id },
                    );
                    row
                });
                rules.set(rows.collect());
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, enable) = (ctx.clone(), enable.is_active());
            async move {
                let config = Some(autoseed_pb::Config { enable });
                ctx.api
                    .call::<autoseed_rpc::SetConfig>(autoseed_pb::SetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        saved(nav),
    );
    page
}

fn rule(nav: &Nav, old: Option<autoseed_pb::Rule>) -> Page {
    let page = Page::new(if old.is_some() { "Rule" } else { "Add Rule" });
    let label = entry("Label");
    let network = network(&nav.ctx);
    let swarm = entry("Swarm ID");
    let salt = entry("Salt");
    page.group("", &[&label, &network, &swarm, &salt]);
    let id = old.map(|r| {
        label.set_text(&r.label);
        network.select(&r.network_key);
        swarm.set_text(&BASE32_NOPAD.encode(&r.swarm_id));
        salt.set_text(&String::from_utf8_lossy(&r.salt));
        r.id
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let (label, network_key) = (label.text().trim().to_owned(), network.get());
            let swarm_id =
                BASE32_NOPAD.decode(swarm.text().trim().trim_end_matches('=').as_bytes());
            let salt = salt.text().as_bytes().to_vec();
            async move {
                if label.is_empty() {
                    return invalid("enter a label");
                }
                let Some(network_key) = network_key else {
                    return invalid("a rule needs a network");
                };
                let Some(swarm_id) = swarm_id.ok().filter(|s| !s.is_empty()) else {
                    return invalid("a swarm's ID is base32: A to Z and 2 to 7");
                };
                let rule = Some(autoseed_pb::Rule {
                    id: id.unwrap_or(0),
                    network_key,
                    swarm_id,
                    salt,
                    label,
                });
                match id {
                    Some(id) => {
                        let req = autoseed_pb::UpdateRuleRequest { id, rule };
                        ctx.api.call::<autoseed_rpc::UpdateRule>(req).await?;
                    }
                    None => {
                        let req = autoseed_pb::CreateRuleRequest { rule };
                        ctx.api.call::<autoseed_rpc::CreateRule>(req).await?;
                    }
                }
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

pub fn vnic(nav: &Nav) -> Page {
    let page = Page::new("Connections");
    let upload = entry("Most to upload, such as 50 Mbps; 0 Bps is no limit");
    let peers = number("Most peers", 0, u32::MAX, 0);
    peers.set_subtitle("0 for no limit");
    page.group("", &[&upload, &peers]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let (upload, peers) = (upload.clone(), peers.clone());
        move |_| {
            let (ctx, upload, peers) = (ctx.clone(), upload.clone(), peers.clone());
            async move {
                let res = ctx
                    .api
                    .call::<vnic_rpc::GetConfig>(vnic_pb::GetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                upload.set_text(&rate::format(c.max_upload_bytes_per_second));
                peers.set_value(f64::from(c.max_peers));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let (ctx, upload) = (ctx.clone(), rate::parse(&upload.text()));
            let max_peers = value(&peers);
            async move {
                let Some(max_upload_bytes_per_second) = upload else {
                    return invalid("a rate is a number and a unit, such as 50 Mbps or 1.5 MiBps");
                };
                let config = Some(vnic_pb::Config {
                    max_upload_bytes_per_second,
                    max_peers,
                });
                ctx.api
                    .call::<vnic_rpc::SetConfig>(vnic_pb::SetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        saved(nav),
    );
    page
}

pub fn debug(nav: &Nav) -> Page {
    let page = Page::new("Debug");
    let enable = switch("Mock streams");
    let on = network(&nav.ctx);
    page.group("", &[&enable, &on]);
    let streams = List::new(&page, "Running Mock Streams", "None");
    let start = link("Start Mock Stream", {
        let nav = nav.clone();
        move || nav.push(&mock_stream(&nav))
    });
    page.group("", &[&start]);
    let ctx = nav.ctx.clone();
    page.on_show({
        let (enable, on) = (enable.clone(), on.clone());
        move |reload| {
            let (ctx, enable) = (ctx.clone(), enable.clone());
            let (on, streams) = (on.clone(), streams.clone());
            async move {
                let api = &ctx.api;
                let res = api
                    .call::<debug_rpc::GetConfig>(debug_pb::GetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                enable.set_active(c.enable_mock_streams);
                on.select(&c.mock_stream_network_key);
                let res = api
                    .call::<debug_rpc::ListMockStreams>(debug_pb::ListMockStreamsRequest {})
                    .await?;
                let rows = res.mock_streams.into_iter().map(|s| {
                    let row = adw::ActionRow::builder()
                        .title(format!("{} kbps", s.bitrate_kbps))
                        .subtitle(format!(
                            "Since {} · {}",
                            date(s.started_at / 1_000_000_000),
                            glib::format_size(s.bytes_written)
                        ))
                        .build();
                    Actions::new(&row, &ctx, &reload).call::<debug_rpc::StopMockStream>(
                        "Stop",
                        debug_pb::StopMockStreamRequest { id: s.id },
                    );
                    row
                });
                streams.set(rows.collect());
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.submit(
        "Save",
        move || {
            let ctx = ctx.clone();
            let config = Some(debug_pb::Config {
                enable_mock_streams: enable.is_active(),
                mock_stream_network_key: on.get().unwrap_or_default(),
            });
            async move {
                ctx.api
                    .call::<debug_rpc::SetConfig>(debug_pb::SetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        saved(nav),
    );
    page
}

fn mock_stream(nav: &Nav) -> Page {
    let page = Page::new("Start Mock Stream");
    let bitrate = number("Bitrate (kbps)", 0, 50_000, 6_000);
    let interval = number("Segment interval (ms)", 100, 10_000, 1_000);
    let duration = Choice::<u32>::new("Duration");
    duration.set(
        [
            ("1 minute", 1),
            ("5 minutes", 5),
            ("10 minutes", 10),
            ("30 minutes", 30),
            ("1 hour", 60),
        ]
        .into_iter()
        .map(|(label, minutes)| (label.to_owned(), minutes * 60_000))
        .collect(),
    );
    let network = network(&nav.ctx);
    page.group("", &[&bitrate, &interval, &duration, &network]);
    let ctx = nav.ctx.clone();
    page.submit(
        "Start",
        move || {
            let ctx = ctx.clone();
            let req = debug_pb::StartMockStreamRequest {
                bitrate_kbps: value(&bitrate),
                segment_interval_ms: value(&interval),
                timeout_ms: duration.get().unwrap_or(60_000),
                network_key: network.get().unwrap_or_default(),
            };
            async move {
                if req.network_key.is_empty() {
                    return invalid("a mock stream needs a network");
                }
                ctx.api.call::<debug_rpc::StartMockStream>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}
