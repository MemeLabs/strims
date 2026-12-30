// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's settings: where it finds networks, what it seeds, its links.

use std::cell::RefCell;
use std::rc::Rc;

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

use super::fields::{Choice, NetworkPicker, entry, link, number, switch, value};
use super::form::{Actions, List, Nav, Page, date, delete, required};
use crate::rate;

/// How often the list of mock streams is read again.
const REFRESH: u32 = 2;

fn pop(nav: &Nav) -> impl Fn(()) + 'static {
    let nav = nav.clone();
    move |()| nav.pop()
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
    page.fields("This Node", &[&publishing]);
    let form = page.form.clone();
    page.on_show({
        let (nav, publishing) = (nav.clone(), publishing.clone());
        move |reload| {
            let (nav, clients) = (nav.clone(), clients.clone());
            let (form, publishing) = (form.clone(), publishing.clone());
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
                let on = res.config.is_some_and(|c| c.enable_publishing);
                form.fill(|| publishing.set_active(on));
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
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
        page.saved(&nav.ctx),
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
    page.fields("", &[&url, &insecure]);
    page.form.check(&url, {
        let url = url.clone();
        move || {
            let url = url.text();
            let known = ["ws://", "wss://"]
                .iter()
                .any(|p| url.trim().strip_prefix(p).is_some_and(|h| !h.is_empty()));
            (!known).then(|| "A bootstrap's URL starts with wss:// or ws://".into())
        }
    });
    let ctx = nav.ctx.clone();
    let read = {
        let (url, insecure) = (url.clone(), insecure.clone());
        move || {
            let options = pb::BootstrapClientWebSocketOptions {
                url: url.text().trim().to_owned(),
                insecure_skip_verify_tls: insecure.is_active(),
            };
            (ctx.clone(), options)
        }
    };
    let Some((id, old)) = client else {
        page.submit(
            "Save",
            move || {
                let (ctx, options) = read();
                async move {
                    use create_bootstrap_client_request::ClientOptions;
                    let req = pb::CreateBootstrapClientRequest {
                        client_options: Some(ClientOptions::WebsocketOptions(options)),
                    };
                    ctx.api.call::<rpc::CreateClient>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    page.form.fill(|| {
        url.set_text(&old.url);
        insecure.set_active(old.insecure_skip_verify_tls);
    });
    page.save(
        move || {
            let (ctx, options) = read();
            async move {
                use update_bootstrap_client_request::ClientOptions;
                let req = pb::UpdateBootstrapClientRequest {
                    id,
                    client_options: Some(ClientOptions::WebsocketOptions(options)),
                };
                ctx.api.call::<rpc::UpdateClient>(req).await?;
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
    page.fields("", &[&enable]);
    let rules = List::new(&page, "Rules", "No rules yet");
    let new = link("Add Rule", {
        let nav = nav.clone();
        move || nav.push(&rule(&nav, None))
    });
    page.group("", &[&new]);
    let form = page.form.clone();
    page.on_show({
        let (nav, enable) = (nav.clone(), enable.clone());
        move |reload| {
            let (nav, rules) = (nav.clone(), rules.clone());
            let (form, enable) = (form.clone(), enable.clone());
            async move {
                let api = &nav.ctx.api;
                let res = api
                    .call::<autoseed_rpc::GetConfig>(autoseed_pb::GetConfigRequest {})
                    .await?;
                let on = res.config.is_some_and(|c| c.enable);
                form.fill(|| enable.set_active(on));
                let res = api
                    .call::<autoseed_rpc::ListRules>(autoseed_pb::ListRulesRequest {})
                    .await?;
                let rows = res.rules.into_iter().map(|r| {
                    let row = link(&r.label, {
                        let (nav, r) = (nav.clone(), r.clone());
                        move || nav.push(&rule(&nav, Some(r.clone())))
                    });
                    row.set_subtitle(&BASE32_NOPAD.encode(&r.swarm_id));
                    row.set_subtitle_lines(1);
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
    page.save(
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
        page.saved(&nav.ctx),
    );
    page
}

fn swarm_id(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().trim_end_matches('=').to_ascii_uppercase();
    let id = BASE32_NOPAD.decode(text.as_bytes()).ok()?;
    Some(id).filter(|id| !id.is_empty())
}

fn rule(nav: &Nav, old: Option<autoseed_pb::Rule>) -> Page {
    let page = Page::new(if old.is_some() { "Rule" } else { "Add Rule" });
    let label = entry("Label");
    let network = NetworkPicker::new(&nav.ctx);
    let swarm = entry("Swarm ID");
    let salt = entry("Salt");
    page.fields("", &[&label, &network, &swarm, &salt]);
    page.form.check(&label, {
        let label = label.clone();
        move || required(&label.text(), "Enter a label")
    });
    page.form.check(&network, {
        let network = network.clone();
        move || network.get().is_none().then(|| "Pick a network".into())
    });
    page.form.check(&swarm, {
        let swarm = swarm.clone();
        move || {
            swarm_id(&swarm.text())
                .is_none()
                .then(|| "A swarm's ID is base32: A to Z and 2 to 7".into())
        }
    });
    let ctx = nav.ctx.clone();
    let read = {
        let (label, network) = (label.clone(), network.clone());
        let (swarm, salt) = (swarm.clone(), salt.clone());
        let stored = old.as_ref().map(|r| r.salt.clone()).unwrap_or_default();
        move || {
            let text = salt.text();
            let rule = autoseed_pb::Rule {
                id: 0,
                network_key: network.get().unwrap_or_default(),
                swarm_id: swarm_id(&swarm.text()).unwrap_or_default(),
                // A salt is any bytes: the row can't show them all.
                salt: if text == String::from_utf8_lossy(&stored).as_ref() {
                    stored.clone()
                } else {
                    text.as_bytes().to_vec()
                },
                label: label.text().trim().to_owned(),
            };
            (ctx.clone(), rule)
        }
    };
    let Some(old) = old else {
        page.submit(
            "Save",
            move || {
                let (ctx, rule) = read();
                async move {
                    let req = autoseed_pb::CreateRuleRequest { rule: Some(rule) };
                    ctx.api.call::<autoseed_rpc::CreateRule>(req).await?;
                    Ok(())
                }
            },
            pop(nav),
        );
        return page;
    };
    page.form.fill(|| {
        label.set_text(&old.label);
        network.store(&old.network_key);
        swarm.set_text(&BASE32_NOPAD.encode(&old.swarm_id));
        salt.set_text(&String::from_utf8_lossy(&old.salt));
    });
    let id = old.id;
    page.save(
        move || {
            let (ctx, rule) = read();
            async move {
                let rule = Some(autoseed_pb::Rule { id, ..rule });
                let req = autoseed_pb::UpdateRuleRequest { id, rule };
                ctx.api.call::<autoseed_rpc::UpdateRule>(req).await?;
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
    page.fields("", &[&upload, &peers]);
    page.form.check(&upload, {
        let upload = upload.clone();
        move || {
            rate::parse(&upload.text())
                .is_none()
                .then(|| "A rate is a number and a unit, such as 50 Mbps or 1.5 MiBps".into())
        }
    });
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    page.on_show({
        let (upload, peers) = (upload.clone(), peers.clone());
        move |_| {
            let (ctx, form) = (ctx.clone(), form.clone());
            let (upload, peers) = (upload.clone(), peers.clone());
            async move {
                let res = ctx
                    .api
                    .call::<vnic_rpc::GetConfig>(vnic_pb::GetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                form.fill(|| {
                    upload.set_text(&rate::format(c.max_upload_bytes_per_second));
                    peers.set_value(f64::from(c.max_peers));
                });
                Ok(())
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
        move || {
            let ctx = ctx.clone();
            let config = Some(vnic_pb::Config {
                max_upload_bytes_per_second: rate::parse(&upload.text()).unwrap_or_default(),
                max_peers: value(&peers),
            });
            async move {
                ctx.api
                    .call::<vnic_rpc::SetConfig>(vnic_pb::SetConfigRequest { config })
                    .await?;
                Ok(())
            }
        },
        page.saved(&nav.ctx),
    );
    page
}

fn length(ms: u32) -> String {
    match ms {
        0 => "until it is stopped".into(),
        ms if ms % 3_600_000 == 0 => format!("for {} h", ms / 3_600_000),
        ms if ms % 60_000 == 0 => format!("for {} min", ms / 60_000),
        ms => format!("for {} s", f64::from(ms) / 1000.0),
    }
}

/// The running mock streams' rows, whose text changes in place: a menu
/// open on one stays.
#[derive(Clone)]
struct MockStreams {
    nav: Nav,
    list: List,
    rows: Rc<RefCell<Vec<(u64, adw::ActionRow)>>>,
}

impl MockStreams {
    fn set(&self, streams: &[debug_pb::MockStream], reload: &Rc<dyn Fn()>) {
        let ids = |rows: &[(u64, adw::ActionRow)]| rows.iter().map(|(id, _)| *id).collect();
        let shown: Vec<u64> = ids(&self.rows.borrow());
        if shown.is_empty() || shown != streams.iter().map(|s| s.id).collect::<Vec<_>>() {
            let rows: Vec<_> = streams
                .iter()
                .map(|s| {
                    let row = adw::ActionRow::new();
                    Actions::new(&row, &self.nav.ctx, reload).call::<debug_rpc::StopMockStream>(
                        "Stop",
                        debug_pb::StopMockStreamRequest { id: s.id },
                    );
                    (s.id, row)
                })
                .collect();
            self.list.set(rows.iter().map(|(_, r)| r.clone()).collect());
            self.rows.replace(rows);
        }
        for ((_, row), s) in self.rows.borrow().iter().zip(streams) {
            let networks = self.nav.ctx.networks.get();
            let network = networks
                .by_key(&s.network_key)
                .map_or("Unlisted network", |n| n.name.as_str());
            row.set_title(&glib::markup_escape_text(&format!(
                "{network} · {} kbps",
                s.bitrate_kbps
            )));
            row.set_subtitle(&format!(
                "Since {}, {} · {} segments of {} ms, {} · {}",
                date(s.started_at / 1_000_000_000),
                length(s.timeout_ms),
                s.segments,
                s.segment_interval_ms,
                glib::format_size(s.bytes_written),
                if s.listing_id.is_some() {
                    "listed"
                } else {
                    "not listed yet"
                }
            ));
        }
    }

    async fn load(&self, reload: &Rc<dyn Fn()>) -> Result<(), crate::api::ApiError> {
        let res = self
            .nav
            .ctx
            .api
            .call::<debug_rpc::ListMockStreams>(debug_pb::ListMockStreamsRequest {})
            .await?;
        self.set(&res.mock_streams, reload);
        Ok(())
    }
}

pub fn debug(nav: &Nav) -> Page {
    let page = Page::new("Debug");
    let enable = switch("Mock streams");
    let on = NetworkPicker::optional(&nav.ctx);
    page.fields("", &[&enable, &on]);
    let streams = MockStreams {
        nav: nav.clone(),
        list: List::new(&page, "Running Mock Streams", "None"),
        rows: Rc::default(),
    };
    let start = link("Start Mock Stream", {
        let nav = nav.clone();
        move || nav.push(&mock_stream(&nav))
    });
    page.group("", &[&start]);
    let (ctx, form) = (nav.ctx.clone(), page.form.clone());
    let shown = page.page.downgrade();
    let refreshing = Rc::new(std::cell::Cell::new(false));
    page.on_show({
        let (enable, on) = (enable.clone(), on.clone());
        move |reload| {
            let (ctx, form, streams) = (ctx.clone(), form.clone(), streams.clone());
            let (enable, on) = (enable.clone(), on.clone());
            if !refreshing.replace(true) {
                let (shown, streams, reload) = (shown.clone(), streams.clone(), reload.clone());
                glib::timeout_add_seconds_local(REFRESH, move || {
                    let Some(page) = shown.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if page.is_mapped() {
                        let (streams, reload) = (streams.clone(), reload.clone());
                        glib::spawn_future_local(async move {
                            // The next one may do better.
                            let _ = streams.load(&reload).await;
                        });
                    }
                    glib::ControlFlow::Continue
                });
            }
            async move {
                let res = ctx
                    .api
                    .call::<debug_rpc::GetConfig>(debug_pb::GetConfigRequest {})
                    .await?;
                let c = res.config.unwrap_or_default();
                form.fill(|| {
                    enable.set_active(c.enable_mock_streams);
                    on.store(&c.mock_stream_network_key);
                });
                streams.load(&reload).await
            }
        }
    });
    let ctx = nav.ctx.clone();
    page.save(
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
        page.saved(&nav.ctx),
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
    let network = NetworkPicker::new(&nav.ctx);
    page.fields("", &[&bitrate, &interval, &duration, &network]);
    page.form.check(&network, {
        let network = network.clone();
        move || network.get().is_none().then(|| "Pick a network".into())
    });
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
                ctx.api.call::<debug_rpc::StartMockStream>(req).await?;
                Ok(())
            }
        },
        pop(nav),
    );
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swarm_ids_are_base32() {
        assert_eq!(swarm_id(" AEBAGBA= "), Some(vec![1, 2, 3, 4]));
        assert_eq!(swarm_id("aebagba"), Some(vec![1, 2, 3, 4]));
        for bad in ["", "=", "0189", "not base32"] {
            assert_eq!(swarm_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn mock_streams_say_how_long_they_run() {
        for (ms, text) in [
            (0, "until it is stopped"),
            (60_000, "for 1 min"),
            (3_600_000, "for 1 h"),
            (1_500, "for 1.5 s"),
        ] {
            assert_eq!(length(ms), text);
        }
    }
}
