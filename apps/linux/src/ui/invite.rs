// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Joining a network by an invite.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use prost::Message;
use strims_proto::network::v1::bootstrap::{BootstrapClient, bootstrap_client::ClientOptions};
use strims_proto::network::v1::create_network_from_invitation_request::Invitation as Sent;
use strims_proto::network::v1::network_frontend_methods::{
    CreateNetworkFromInvitation, List as ListNetworks,
};
use strims_proto::network::v1::{
    CreateNetworkFromInvitationRequest, Invitation, InvitationV0, ListNetworksRequest,
};
use strims_proto::r#type::{Certificate, CertificateBody};

use super::add_network::{
    body, close, dialog, error_label, list, own, primary, report, show_error,
};
use super::landing::{Field, NAME_RULE, from_base64, valid_name};
use super::{Ctx, Go, still};
use crate::networks::{one_line, root};

/// The most bootstraps an invite holds.
const MAX_BOOTSTRAPS: usize = 32;

/// An invitation read, though its signatures are the node's to check.
struct Invite {
    invitation: InvitationV0,
    network: String,
    network_key: Vec<u8>,
    inviter: String,
}

/// The bodies of a chain's certificates, root first.
fn chain(cert: &Certificate) -> Option<Vec<CertificateBody>> {
    let mut chain = Vec::new();
    let mut next = Some(cert);
    while let Some(cert) = next {
        chain.push(CertificateBody::decode(cert.body.as_slice()).ok()?);
        next = cert.parent.as_deref();
    }
    chain.reverse();
    Some(chain)
}

impl Invite {
    /// Reads an invite code, or the link that ends in one.
    fn read(code: &str, now: i64) -> Result<Invite, &'static str> {
        const NOT_ONE: &str = "That isn't an invite code";
        let code = code.trim();
        let code = code.rsplit_once("/invite/").map_or(code, |(_, code)| code);
        let wrapper = from_base64(code)
            .and_then(|b| Invitation::decode(b.as_slice()).ok())
            .filter(|i| !i.data.is_empty())
            .ok_or(NOT_ONE)?;
        if wrapper.version != 0 {
            return Err("This invite is of a newer version of Strims");
        }
        let invitation = InvitationV0::decode(wrapper.data.as_slice()).map_err(|_| NOT_ONE)?;
        let chain = invitation.certificate.as_ref().and_then(chain);
        let chain = chain.unwrap_or_default();
        let [network, inviter, ..] = chain.as_slice() else {
            return Err(NOT_ONE);
        };
        if invitation.bootstrap_clients.len() > MAX_BOOTSTRAPS {
            return Err(NOT_ONE);
        }
        let now = u64::try_from(now).unwrap_or(0);
        if chain.last().is_some_and(|c| c.not_after < now) {
            return Err("This invite has expired");
        }
        Ok(Invite {
            network: one_line(&network.subject),
            network_key: network.key.clone(),
            inviter: one_line(&inviter.subject),
            invitation,
        })
    }

    /// The code of this invitation with only the bootstraps `keep` picks.
    fn with_bootstraps(&self, keep: &[bool]) -> Vec<u8> {
        let mut invitation = self.invitation.clone();
        let mut keep = keep.iter();
        invitation
            .bootstrap_clients
            .retain(|_| keep.next().copied().unwrap_or(true));
        Invitation {
            version: 0,
            data: invitation.encode_to_vec(),
        }
        .encode_to_vec()
    }
}

/// The host a bootstrap is at.
fn host(client: &BootstrapClient) -> String {
    let Some(ClientOptions::WebsocketOptions(o)) = &client.client_options else {
        return "Unknown".into();
    };
    let uri = glib::Uri::parse(&o.url, glib::UriFlags::NONE).ok();
    let host = uri.and_then(|u| {
        let host = u.host().filter(|h| !h.is_empty())?;
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        Some(match u.port() {
            -1 => host,
            port => format!("{host}:{port}"),
        })
    });
    one_line(&host.unwrap_or_else(|| o.url.clone()))
}

struct Dialog {
    ctx: Ctx,
    dialog: glib::WeakRef<adw::Dialog>,
    pages: gtk::Box,
}

/// Asks whether to join the network `code` invites to, or for a code if it
/// is empty. A network the profile is on opens at once.
pub fn show(ctx: &Ctx, code: &str) {
    let Some(parent) = ctx.toasts.upgrade() else {
        return;
    };
    let pages = body();
    let shown = dialog("Join a Network", &pages);
    let this = Rc::new(Dialog {
        ctx: ctx.clone(),
        dialog: shown.downgrade(),
        pages,
    });
    if code.trim().is_empty() {
        this.ask();
    } else {
        this.open(code);
    }
    shown.present(Some(&parent));
    own(&shown, this);
}

/// Calls `f` when the button is clicked or Enter is pressed in the row.
fn on_submit(button: &gtk::Button, row: &adw::EntryRow, f: impl Fn() + Clone + 'static) {
    button.connect_clicked({
        let f = f.clone();
        move |_| f()
    });
    row.connect_entry_activated(move |_| f());
}

impl Dialog {
    fn clear(&self) {
        super::clear(&self.pages);
    }

    /// Asks for the code.
    fn ask(self: &Rc<Self>) {
        self.clear();
        let entry = adw::EntryRow::builder().title("Invite code").build();
        let field = Field::new(&entry);
        let list = list();
        field.add_to(&list);
        let next = primary("Continue");
        self.pages.append(
            &gtk::Label::builder()
                .label("Paste the invite someone on the network gave you.")
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build(),
        );
        self.pages.append(&list);
        self.pages.append(&next);
        let weak = Rc::downgrade(self);
        let row = entry.downgrade();
        on_submit(&next, &entry, move || {
            if let (Some(this), Some(row)) = (weak.upgrade(), row.upgrade()) {
                let code = row.text();
                match Invite::read(&code, still::now()) {
                    Ok(_) => this.open(&code),
                    Err(e) => {
                        field.set_error(Some(e));
                        row.grab_focus();
                    }
                }
            }
        });
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_focus(Some(&entry));
        }
    }

    fn open(self: &Rc<Self>, code: &str) {
        self.clear();
        let invite = match Invite::read(code, still::now()) {
            Ok(invite) => invite,
            Err(e) => return self.fail(e),
        };
        let spinner = still::spinner();
        spinner.update_property(&[gtk::accessible::Property::Label("Loading the invite")]);
        self.pages.append(&spinner);
        let weak = Rc::downgrade(self);
        let api = self.ctx.api.clone();
        glib::spawn_future_local(async move {
            let res = api.call::<ListNetworks>(ListNetworksRequest {}).await;
            let Some(this) = weak.upgrade() else { return };
            match res {
                Err(e) => this.fail(&e.to_string()),
                Ok(res) => {
                    let member = res.networks.iter().any(|n| {
                        let root = n.certificate.as_ref().and_then(root);
                        root.is_some_and(|r| r.key == invite.network_key)
                    });
                    if member {
                        this.enter(invite.network_key);
                    } else {
                        this.preview(invite);
                    }
                }
            }
        });
    }

    fn enter(&self, network_key: Vec<u8>) {
        if close(&self.dialog) {
            self.ctx.go(Go::Directory(Some(network_key)));
        }
    }

    fn fail(&self, why: &str) {
        self.clear();
        let page = adw::StatusPage::builder()
            .icon_name("dialog-error-symbolic")
            .title("Couldn't Open the Invite")
            .description(glib::markup_escape_text(why))
            .css_classes(["compact"])
            .build();
        self.pages.append(&page);
        let button = primary("Close");
        let dialog = self.dialog.clone();
        button.connect_clicked(move |_| {
            close(&dialog);
        });
        self.pages.append(&button);
    }

    fn preview(self: &Rc<Self>, invite: Invite) {
        self.clear();
        let text = |text: &str, classes: &[&str]| {
            gtk::Label::builder()
                .label(text)
                .css_classes(classes.to_vec())
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .justify(gtk::Justification::Center)
                .lines(3)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build()
        };
        let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
        header.append(&text(
            &format!("{} invited you to join", invite.inviter),
            &[],
        ));
        header.append(&text(&invite.network, &["title-1"]));
        self.pages.append(&header);
        let error = error_label();
        self.pages.append(&error);

        let alias = adw::EntryRow::builder()
            .title("Alias")
            .text(&self.ctx.name)
            .build();
        let field = Field::new(&alias);
        let names = list();
        field.add_to(&names);
        let group = gtk::Box::new(gtk::Orientation::Vertical, 6);
        group.append(&names);
        group.append(&text(
            "Your name in chat and private messages.",
            &["muted", "caption"],
        ));
        self.pages.append(&group);

        let clients = &invite.invitation.bootstrap_clients;
        let switches: Vec<adw::SwitchRow> = clients
            .iter()
            .map(|c| {
                adw::SwitchRow::builder()
                    .use_markup(false)
                    .title(host(c))
                    .title_lines(2)
                    .active(true)
                    .build()
            })
            .collect();
        if !switches.is_empty() {
            let many = switches.len() > 1;
            let group = adw::PreferencesGroup::builder()
                .title(if many {
                    "Bootstrap servers"
                } else {
                    "Bootstrap server"
                })
                .build();
            for row in &switches {
                group.add(row);
            }
            self.pages.append(&group);
        }

        let join = primary("Continue");
        let reject = gtk::Button::builder()
            .label("Reject invitation")
            .halign(gtk::Align::Center)
            .css_classes(["flat", "pill"])
            .build();
        let dialog = self.dialog.clone();
        reject.connect_clicked(move |_| {
            close(&dialog);
        });
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 6);
        buttons.append(&join);
        buttons.append(&reject);
        self.pages.append(&buttons);
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_focus(Some(&join));
        }

        let form = Rc::new((invite, field, switches, error));
        let weak = Rc::downgrade(self);
        let (row, button) = (alias.downgrade(), join.downgrade());
        on_submit(&join, &alias, move || {
            let (Some(this), Some(row), Some(button)) =
                (weak.upgrade(), row.upgrade(), button.upgrade())
            else {
                return;
            };
            let (invite, field, switches, error) = &*form;
            let alias = row.text().trim().to_owned();
            if !alias.is_empty() && !valid_name(&alias) {
                field.set_error(Some(NAME_RULE));
                row.grab_focus();
                return;
            }
            if !button.is_sensitive() {
                return;
            }
            button.set_sensitive(false);
            show_error(error, "");
            let keep: Vec<bool> = switches.iter().map(|s| s.is_active()).collect();
            let req = CreateNetworkFromInvitationRequest {
                alias,
                invitation: Some(Sent::InvitationBytes(invite.with_bootstraps(&keep))),
            };
            let (error, key) = (error.clone(), invite.network_key.clone());
            glib::spawn_future_local(async move {
                let res = this.ctx.api.call::<CreateNetworkFromInvitation>(req).await;
                button.set_sensitive(true);
                match res {
                    Ok(_) => this.enter(key),
                    Err(e) => report(
                        &this.ctx,
                        &this.dialog,
                        &error,
                        "Couldn't join the network",
                        &e,
                    ),
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use data_encoding::{BASE64_NOPAD, BASE64URL_NOPAD};

    use super::*;
    use crate::stories::fixtures::invite_code;

    #[test]
    fn an_invite_names_who_invites_and_the_network() {
        let now = still::now();
        let code = invite_code(9, "Night Market");
        let bytes = BASE64_NOPAD.decode(code.as_bytes()).unwrap();
        let link = format!(
            "https://strims.gg/invite/{}",
            BASE64URL_NOPAD.encode(&bytes)
        );
        for code in [&code, &format!(" {code}\n"), &link] {
            let invite = Invite::read(code, now).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert_eq!(
                (invite.network.as_str(), invite.inviter.as_str()),
                ("Night Market", "jbpratt")
            );
        }
        for bad in ["", "hello", "AAAA", "https://strims.gg/invite/abc123"] {
            assert_eq!(
                Invite::read(bad, now).err(),
                Some("That isn't an invite code"),
                "{bad}"
            );
        }
        let late = now + 100 * 86_400;
        assert_eq!(
            Invite::read(&code, late).err(),
            Some("This invite has expired")
        );
    }

    #[test]
    fn an_invites_text_stays_in_its_place() {
        let code = invite_code(9, "Night\n\n\u{2029}\tMarket\n");
        let mut invite = Invite::read(&code, still::now()).unwrap();
        assert_eq!(invite.network, "Night Market");
        let mut named = |url: &str| {
            let client = invite.invitation.bootstrap_clients.first_mut().unwrap();
            if let Some(ClientOptions::WebsocketOptions(o)) = &mut client.client_options {
                o.url = url.into();
            }
            host(client)
        };
        assert_eq!(named("wss://strims.gg@evil.example/x"), "evil.example");
        assert_eq!(named("ws://[::1]:8083/link"), "[::1]:8083");
        assert_eq!(named("not\n\na url"), "not a url");

        let client = invite.invitation.bootstrap_clients.first().cloned();
        let many = client.into_iter().cycle().take(MAX_BOOTSTRAPS + 1);
        invite.invitation.bootstrap_clients = many.collect();
        let code = BASE64_NOPAD.encode(&invite.with_bootstraps(&[]));
        assert!(Invite::read(&code, still::now()).is_err());
    }

    #[test]
    fn an_invite_keeps_the_bootstraps_chosen() {
        let invite = Invite::read(&invite_code(9, "Night Market"), still::now()).unwrap();
        let hosts = |i: &Invite| {
            let clients = &i.invitation.bootstrap_clients;
            clients.iter().map(host).collect::<Vec<_>>()
        };
        assert_eq!(hosts(&invite), ["bootstrap.example.com", "127.0.0.1:8083"]);
        let code = BASE64_NOPAD.encode(&invite.with_bootstraps(&[false, true]));
        let chosen = Invite::read(&code, still::now()).unwrap();
        assert_eq!(hosts(&chosen), ["127.0.0.1:8083"]);
        assert_eq!(chosen.invitation.certificate, invite.invitation.certificate);
    }
}
