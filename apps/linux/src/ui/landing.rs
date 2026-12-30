// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Signing in: the profiles this device knows, and the forms to log in to
//! another or make one.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use data_encoding::{BASE64, BASE64_NOPAD};
use gtk::glib;
use prost::Message;
use strims_proto::auth::v1::sign_in_request::{self, Credentials};
use strims_proto::auth::v1::{
    LinkedProfile, PairingToken, SignInRequest, SignUpRequest, linked_profile,
};

use super::{confirm, icon_button, logo};
use crate::api::ApiError;

/// What the user asked for.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // one lives at a time
pub enum Request {
    SignIn {
        address: String,
        request: SignInRequest,
    },
    SignUp {
        address: String,
        request: SignUpRequest,
    },
    /// Forget the linked profile with this id on this device.
    Forget(u64),
}

/// The landing page. Clones share it.
#[derive(Clone)]
pub struct Landing(Rc<Inner>);

struct Inner {
    root: gtk::Box,
    stack: gtk::Stack,
    profiles: gtk::ListBox,
    login: Form,
    sign_up: Form,
    listener: RefCell<Option<Rc<dyn Fn(Request)>>>,
}

#[derive(Clone)]
struct Form {
    root: gtk::Box,
    error: gtk::Label,
    name: adw::EntryRow,
    password: adw::PasswordEntryRow,
    address: adw::EntryRow,
    persist: adw::SwitchRow,
    pairing: Option<adw::EntryRow>,
    submit: gtk::Button,
    other: gtk::Button,
}

/// Whether `name` can name a profile, or a user on a network.
pub fn valid_name(name: &str) -> bool {
    (3..=20).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Bytes from the base64 people paste: padded or not, spaced or not.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let text: String = text.split_whitespace().collect();
    BASE64
        .decode(text.as_bytes())
        .or_else(|_| BASE64_NOPAD.decode(text.trim_end_matches('=').as_bytes()))
        .ok()
        .filter(|b| !b.is_empty())
}

impl Form {
    fn new(submit: &str, other: &str, pairing: bool) -> Form {
        let error = gtk::Label::builder()
            .css_classes(["error"])
            .wrap(true)
            .visible(false)
            .build();
        let main = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let name = adw::EntryRow::builder().title("Profile name").build();
        let password = adw::PasswordEntryRow::builder().title("Password").build();
        main.append(&name);
        main.append(&password);
        let advanced = adw::ExpanderRow::builder().title("Advanced").build();
        let address = adw::EntryRow::builder()
            .title("Server address, such as wss://next.strims.gg")
            .build();
        // A new profile is this device's own, most likely.
        let persist = adw::SwitchRow::builder()
            .title("Stay logged in")
            .active(!pairing)
            .build();
        advanced.add_row(&address);
        advanced.add_row(&persist);
        let pairing = pairing.then(|| adw::EntryRow::builder().title("Pairing token").build());
        if let Some(row) = &pairing {
            advanced.add_row(row);
        }
        main.append(&advanced);
        let submit = gtk::Button::builder()
            .label(submit)
            .css_classes(["suggested-action", "pill"])
            .build();
        let other = gtk::Button::builder()
            .label(other)
            .css_classes(["flat", "pill"])
            .build();
        let buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        buttons.append(&other);
        buttons.append(&submit);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
        root.append(&error);
        root.append(&main);
        root.append(&buttons);
        for row in [name.upcast_ref::<gtk::Editable>(), password.upcast_ref()] {
            row.connect_changed({
                let error = error.clone();
                move |_| error.set_visible(false)
            });
        }
        Form {
            root,
            error,
            name,
            password,
            address,
            persist,
            pairing,
            submit,
            other,
        }
    }

    fn connect_submit(&self, f: impl Fn() + 'static) {
        let f = Rc::new(f);
        self.submit.connect_clicked({
            let f = f.clone();
            move |_| f()
        });
        self.name.connect_entry_activated({
            let f = f.clone();
            move |_| f()
        });
        self.password.connect_entry_activated(move |_| f());
    }

    fn show_error(&self, text: &str) {
        self.error.set_label(text);
        self.error.set_visible(!text.is_empty());
    }

    /// The address, once the fields every form has are right.
    fn check(&self) -> Result<String, &'static str> {
        if !valid_name(&self.name.text()) {
            return Err("A name is 3 to 20 letters, numbers and underscores");
        }
        if self.password.text().is_empty() {
            return Err("Enter a password");
        }
        let address = self.address.text().trim().to_owned();
        let known = ["", "ws://", "wss://"].iter().any(|p| {
            if p.is_empty() {
                address.is_empty()
            } else {
                address.starts_with(p)
            }
        });
        if !known {
            return Err("A server address starts with wss:// or ws://");
        }
        Ok(address)
    }

    fn sign_in(&self) -> Result<Request, &'static str> {
        let address = self.check()?;
        let token = self.pairing.as_ref().map(|r| r.text()).unwrap_or_default();
        let pairing_token = if token.trim().is_empty() {
            None
        } else {
            let token = from_base64(&token).and_then(|b| PairingToken::decode(b.as_slice()).ok());
            Some(token.ok_or("That isn't a pairing token")?)
        };
        Ok(Request::SignIn {
            address,
            request: SignInRequest {
                credentials: Some(Credentials::Password(sign_in_request::Password {
                    name: self.name.text().into(),
                    password: self.password.text().into(),
                    persist_login: self.persist.is_active(),
                    pairing_token,
                    ..Default::default()
                })),
                ..Default::default()
            },
        })
    }

    fn sign_up(&self) -> Result<Request, &'static str> {
        Ok(Request::SignUp {
            address: self.check()?,
            request: SignUpRequest {
                name: self.name.text().into(),
                password: self.password.text().into(),
                persist_login: self.persist.is_active(),
                ..Default::default()
            },
        })
    }
}

impl Default for Landing {
    fn default() -> Self {
        Landing::new()
    }
}

impl Landing {
    pub fn new() -> Landing {
        let profiles = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let create = gtk::Button::builder()
            .label("Create Profile")
            .css_classes(["pill"])
            .build();
        let new_login = gtk::Button::builder()
            .label("New Login")
            .css_classes(["pill"])
            .build();
        let buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        buttons.append(&create);
        buttons.append(&new_login);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 18);
        list.append(&profiles);
        list.append(&buttons);

        let login = Form::new("Log In", "Create Profile", true);
        let sign_up = Form::new("Create Profile", "Log In", false);
        let loading = adw::Spinner::builder()
            .width_request(48)
            .height_request(48)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .vhomogeneous(false)
            .build();
        stack.add_named(&list, Some("profiles"));
        stack.add_named(&login.root, Some("login"));
        stack.add_named(&sign_up.root, Some("signup"));
        stack.add_named(&loading, Some("loading"));

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(24)
            .margin_bottom(36)
            .margin_start(18)
            .margin_end(18)
            .valign(gtk::Align::Center)
            .build();
        let image = gtk::Image::builder().pixel_size(128).build();
        image.set_paintable(logo().as_ref());
        content.append(&image);
        content.append(
            &gtk::Label::builder()
                .label("Strims")
                .css_classes(["title-1"])
                .build(),
        );
        content.append(&stack);
        let clamp = adw::Clamp::builder()
            .maximum_size(420)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("landing");
        let header = adw::HeaderBar::builder().css_classes(["flat"]).build();
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        root.append(&header);
        root.append(&scroll);

        let landing = Landing(Rc::new(Inner {
            root,
            stack: stack.clone(),
            profiles,
            login: login.clone(),
            sign_up: sign_up.clone(),
            listener: RefCell::default(),
        }));
        for (button, page) in [
            (&create, "signup"),
            (&new_login, "login"),
            (&login.other, "signup"),
            (&sign_up.other, "login"),
        ] {
            let stack = stack.clone();
            button.connect_clicked(move |_| stack.set_visible_child_name(page));
        }
        let weak = Rc::downgrade(&landing.0);
        login.connect_submit(move || {
            if let Some(inner) = weak.upgrade() {
                let request = inner.login.sign_in();
                Landing(inner.clone()).submit(&inner.login, request);
            }
        });
        let weak = Rc::downgrade(&landing.0);
        sign_up.connect_submit(move || {
            if let Some(inner) = weak.upgrade() {
                let request = inner.sign_up.sign_up();
                Landing(inner.clone()).submit(&inner.sign_up, request);
            }
        });
        landing
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }

    pub fn on_request(&self, f: impl Fn(Request) + 'static) {
        self.0.listener.replace(Some(Rc::new(f)));
    }

    fn submit(&self, form: &Form, request: Result<Request, &'static str>) {
        match request {
            Ok(request) => {
                form.show_error("");
                self.ask(request);
            }
            Err(e) => form.show_error(e),
        }
    }

    fn ask(&self, request: Request) {
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(request);
        }
    }

    pub fn show_page(&self, page: &str) {
        self.0.stack.set_visible_child_name(page);
    }

    pub fn set_loading(&self) {
        self.show_page("loading");
    }

    /// Shows why a request failed on the form to try again from. A linked
    /// profile whose token no longer works logs in with its password.
    pub fn fail(&self, request: &Request, error: &ApiError) {
        let message = error.to_string();
        match request {
            Request::SignIn { address, request } => {
                if let Some(Credentials::Password(p)) = &request.credentials {
                    self.0.login.name.set_text(&p.name);
                }
                self.0.login.address.set_text(address);
                self.0.login.show_error(&message);
                self.show_page("login");
            }
            Request::SignUp { .. } => {
                self.0.sign_up.show_error(&message);
                self.show_page("signup");
            }
            Request::Forget(_) => {}
        }
    }

    /// Drops the passwords typed, once they were used.
    pub fn clear(&self) {
        for form in [&self.0.login, &self.0.sign_up] {
            form.password.set_text("");
            if let Some(row) = &form.pairing {
                row.set_text("");
            }
        }
    }

    /// Shows the profiles to pick from, or the sign-up without any.
    pub fn set_profiles(&self, profiles: &[LinkedProfile]) {
        super::clear_list(&self.0.profiles);
        for p in profiles {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&p.name))
                .activatable(true)
                .build();
            if !p.server_address.is_empty() {
                row.set_subtitle(&glib::markup_escape_text(&p.server_address));
            }
            row.add_prefix(&adw::Avatar::new(32, Some(&p.name), true));
            let forget = icon_button("user-trash-symbolic", "Forget on this device");
            forget.set_valign(gtk::Align::Center);
            row.add_suffix(&forget);
            forget.connect_clicked({
                let (weak, id, name) = (Rc::downgrade(&self.0), p.id, p.name.clone());
                move |b| {
                    let (weak, b, name) = (weak.clone(), b.clone(), name.clone());
                    glib::spawn_future_local(async move {
                        let heading = format!("Forget {name}?");
                        let body = "Logging in to it again takes its password. The profile itself isn't deleted.";
                        if confirm(&b, &heading, body, "Forget").await
                            && let Some(inner) = weak.upgrade()
                        {
                            Landing(inner).ask(Request::Forget(id));
                        }
                    });
                }
            });
            row.connect_activated({
                let (weak, p) = (Rc::downgrade(&self.0), p.clone());
                move |_| {
                    if let Some(inner) = weak.upgrade() {
                        Landing(inner).pick(&p);
                    }
                }
            });
            self.0.profiles.append(&row);
        }
        self.show_page(if profiles.is_empty() {
            "signup"
        } else {
            "profiles"
        });
    }

    fn pick(&self, p: &LinkedProfile) {
        let credentials = match &p.credentials {
            Some(linked_profile::Credentials::Token(t)) => {
                Credentials::Token(sign_in_request::Token {
                    profile_id: t.profile_id,
                    token: t.token.clone(),
                    eol: t.eol,
                })
            }
            Some(linked_profile::Credentials::Key(k)) => Credentials::Key(sign_in_request::Key {
                profile_id: k.profile_id,
                profile_key: k.profile_key.clone(),
            }),
            // It takes the password each time.
            _ => {
                let login = &self.0.login;
                login.name.set_text(&p.name);
                login.address.set_text(&p.server_address);
                login.show_error("");
                self.show_page("login");
                login.password.grab_focus();
                return;
            }
        };
        self.0.login.name.set_text(&p.name);
        self.ask(Request::SignIn {
            address: p.server_address.clone(),
            request: SignInRequest {
                credentials: Some(credentials),
                ..Default::default()
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_pasted_base64_are_checked() {
        assert!(valid_name("bob_1"));
        for bad in ["", "ab", "has space", "ünïcode", "a23456789012345678901"] {
            assert!(!valid_name(bad), "{bad}");
        }
        for text in ["AQID", " AQ\nID ", "AQI=", "AQI"] {
            assert!(from_base64(text).is_some(), "{text}");
        }
        assert_eq!(from_base64("!!"), None);
        assert_eq!(from_base64("  "), None);
    }
}
