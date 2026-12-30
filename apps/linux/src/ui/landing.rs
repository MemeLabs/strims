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

use super::{confirm, icon_button, logo, scan, still};
use crate::api::ApiError;

pub const NAME_RULE: &str = "A name is 3 to 20 letters, numbers and underscores";
/// The commit it was built from, if the build named it.
const REVISION: Option<&str> = option_env!("STRIMS_REVISION");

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
    name_field: Field,
    password: adw::PasswordEntryRow,
    password_field: Field,
    advanced: adw::ExpanderRow,
    address: adw::EntryRow,
    address_field: Field,
    persist: adw::SwitchRow,
    pairing: Option<Pairing>,
    submit: gtk::Button,
    other: gtk::Button,
}

/// An entry of a list, and what is wrong with it under it. Clones share it.
#[derive(Clone)]
pub struct Field {
    /// Weak, as the entry's own handlers hold this.
    entry: glib::WeakRef<adw::EntryRow>,
    note: gtk::ListBoxRow,
    text: gtk::Label,
}

impl Field {
    /// The error goes once the entry changes.
    pub fn new(entry: &impl IsA<adw::EntryRow>) -> Field {
        let entry = entry.upcast_ref::<adw::EntryRow>();
        let text = gtk::Label::builder()
            .css_classes(["error", "caption"])
            .wrap(true)
            .xalign(0.0)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .accessible_role(gtk::AccessibleRole::Alert)
            .build();
        let note = gtk::ListBoxRow::builder()
            .child(&text)
            .activatable(false)
            .selectable(false)
            .focusable(false)
            .visible(false)
            .build();
        let field = Field {
            entry: entry.downgrade(),
            note,
            text,
        };
        entry.connect_changed({
            let field = field.clone();
            move |_| field.set_error(None)
        });
        field
    }

    pub fn add_to(&self, list: &gtk::ListBox) {
        if let Some(entry) = self.entry.upgrade() {
            list.append(&entry);
        }
        list.append(&self.note);
    }

    fn add_to_expander(&self, row: &adw::ExpanderRow) {
        if let Some(entry) = self.entry.upgrade() {
            row.add_row(&entry);
        }
        row.add_row(&self.note);
    }

    /// Marks the entry with what is wrong with it, or as right.
    pub fn set_error(&self, error: Option<&str>) {
        let Some(entry) = self.entry.upgrade() else {
            return;
        };
        self.text.set_label(error.unwrap_or_default());
        self.note.set_visible(error.is_some());
        let invalid = if error.is_some() {
            entry.add_css_class("error");
            gtk::AccessibleInvalidState::True
        } else {
            entry.remove_css_class("error");
            gtk::AccessibleInvalidState::False
        };
        if let Some(text) = entry.delegate() {
            text.update_state(&[gtk::accessible::State::Invalid(invalid)]);
        }
    }

    /// Marks it, or clears it; whether it was right.
    fn check(&self, error: Option<&str>) -> bool {
        self.set_error(error);
        error.is_none()
    }
}

/// The token another device shows, pasted or scanned. It is a secret: the
/// row says only whose it is.
#[derive(Clone)]
struct Pairing {
    entry: adw::PasswordEntryRow,
    field: Field,
}

const NOT_A_TOKEN: &str = "That isn't a pairing token";

/// The token in text another device made.
fn pairing_token(text: &str) -> Option<PairingToken> {
    from_base64(text)
        .and_then(|b| PairingToken::decode(b.as_slice()).ok())
        .filter(|t| t.auth.is_some() && token_name(t).is_some())
}

fn token_name(token: &PairingToken) -> Option<&str> {
    token
        .profile
        .as_ref()
        .map(|p| p.name.as_str())
        .filter(|n| !n.is_empty())
}

impl Pairing {
    fn new() -> Pairing {
        let entry = adw::PasswordEntryRow::builder()
            .title("Pairing token")
            .build();
        let field = Field::new(&entry);
        let name = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(20)
            .build();
        let valid = gtk::Box::builder().spacing(6).visible(false).build();
        valid.append(&name);
        valid.append(
            &gtk::Image::builder()
                .icon_name("object-select-symbolic")
                .css_classes(["success"])
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        entry.add_suffix(&valid);
        let scan = icon_button("camera-photo-symbolic", "Scan a QR code");
        scan.set_valign(gtk::Align::Center);
        entry.add_suffix(&scan);
        entry.connect_changed({
            let field = field.clone();
            move |entry| {
                let text = entry.text();
                let token = pairing_token(&text);
                let whose = token.as_ref().and_then(token_name).unwrap_or_default();
                name.set_label(whose);
                valid.set_visible(token.is_some());
                let wrong = token.is_none() && !text.trim().is_empty();
                field.set_error(wrong.then_some(NOT_A_TOKEN));
            }
        });
        let weak = entry.downgrade();
        scan.connect_clicked(move |button| {
            let (weak, button) = (weak.clone(), button.clone());
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                let cameras = scan::cameras().await;
                button.set_sensitive(true);
                if !button.is_mapped() {
                    return;
                }
                // Where the focus returns once the dialog closes.
                button.grab_focus();
                scan::show(&button, cameras, move |text| {
                    if pairing_token(text).is_none() {
                        return Err(NOT_A_TOKEN);
                    }
                    if let Some(entry) = weak.upgrade() {
                        entry.set_text(text);
                    }
                    Ok(())
                });
            });
        });
        Pairing { entry, field }
    }
}

/// Whether `name` can name a profile, or a user on a network.
pub fn valid_name(name: &str) -> bool {
    (3..=20).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Bytes from the base64 people paste: padded or not, spaced or not, of
/// either alphabet.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let text: String = text
        .split_whitespace()
        .flat_map(str::chars)
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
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
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .visible(false)
            .accessible_role(gtk::AccessibleRole::Alert)
            .build();
        let main = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let name = adw::EntryRow::builder().title("Profile name").build();
        let password = adw::PasswordEntryRow::builder().title("Password").build();
        let (name_field, password_field) = (Field::new(&name), Field::new(&password));
        name_field.add_to(&main);
        password_field.add_to(&main);
        let advanced = adw::ExpanderRow::builder().title("Advanced").build();
        let address = adw::EntryRow::builder()
            .title("Server address, such as wss://next.strims.gg")
            .build();
        // A new profile is this device's own, most likely.
        let persist = adw::SwitchRow::builder()
            .title("Stay logged in")
            .active(!pairing)
            .build();
        let address_field = Field::new(&address);
        address_field.add_to_expander(&advanced);
        advanced.add_row(&persist);
        let pairing = pairing.then(Pairing::new);
        if let Some(pairing) = &pairing {
            pairing.field.add_to_expander(&advanced);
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
            name_field,
            password,
            password_field,
            advanced,
            address,
            address_field,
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
        let pairing = self.pairing.as_ref().map(|p| p.entry.upcast_ref());
        let entries = [&self.name, self.password.upcast_ref(), &self.address];
        for entry in entries.into_iter().chain(pairing) {
            let f = f.clone();
            entry.connect_entry_activated(move |_| f());
        }
    }

    /// Empties it but for the profile and server given.
    fn reset(&self, name: &str, address: &str) {
        for (field, text) in [(&self.name_field, name), (&self.address_field, address)] {
            if let Some(entry) = field.entry.upgrade() {
                entry.set_text(text);
            }
            field.set_error(None);
        }
        self.password.set_text("");
        self.password_field.set_error(None);
        if let Some(pairing) = &self.pairing {
            pairing.entry.set_text("");
        }
        self.persist.set_active(self.pairing.is_none());
        self.advanced.set_expanded(!address.is_empty());
        self.show_error("");
    }

    fn show_error(&self, text: &str) {
        self.error.set_label(text);
        self.error.set_visible(!text.is_empty());
    }

    /// Marks every bad field and goes to the first; the address and the
    /// pairing token once there are none.
    fn check(&self) -> Option<(String, Option<PairingToken>)> {
        let name = self.name.text();
        let name = self.name_field.check(match name.as_str() {
            "" => Some("Name is required"),
            name if !valid_name(name) => Some(NAME_RULE),
            _ => None,
        });
        let password = self.password.text().is_empty();
        let password = self
            .password_field
            .check(password.then_some("Password is required"));
        let text = self.address.text().trim().to_owned();
        let address = self.address_field.check(
            (!valid_address(&text)).then_some("A server address starts with wss:// or ws://"),
        );
        let (mut token, mut pairing) = (None, true);
        if let Some(row) = &self.pairing {
            let text = row.entry.text();
            token = pairing_token(&text);
            let wrong = token.is_none() && !text.trim().is_empty();
            pairing = row.field.check(wrong.then_some(NOT_A_TOKEN));
        }
        if !address || !pairing {
            self.advanced.set_expanded(true);
        }
        let entries = [
            (name, Some(self.name.upcast_ref::<gtk::Widget>())),
            (password, Some(self.password.upcast_ref())),
            (address, Some(self.address.upcast_ref())),
            (pairing, self.pairing.as_ref().map(|p| p.entry.upcast_ref())),
        ];
        match entries.into_iter().find(|(right, _)| !right) {
            Some((_, entry)) => {
                if let Some(entry) = entry {
                    entry.grab_focus();
                }
                None
            }
            None => Some((text, token)),
        }
    }

    fn sign_in(&self) -> Option<Request> {
        let (address, pairing_token) = self.check()?;
        Some(Request::SignIn {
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

    fn sign_up(&self) -> Option<Request> {
        let (address, _) = self.check()?;
        Some(Request::SignUp {
            address,
            request: SignUpRequest {
                name: self.name.text().into(),
                password: self.password.text().into(),
                persist_login: self.persist.is_active(),
                ..Default::default()
            },
        })
    }
}

/// Whether a service can be at `address`; an empty one is this device.
fn valid_address(address: &str) -> bool {
    address.is_empty()
        || glib::Uri::parse(address, glib::UriFlags::NONE).is_ok_and(|uri| {
            matches!(uri.scheme().as_str(), "ws" | "wss")
                && uri.host().is_some_and(|h| !h.is_empty())
        })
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
        let loading = still::spinner();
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
        let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
        header.append(
            &gtk::Label::builder()
                .label("Strims")
                .css_classes(["title-1"])
                .build(),
        );
        header.append(&gtk::Label::new(Some("Watch strims with frens.")));
        content.append(&header);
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
        let build = match REVISION {
            Some(revision) if !revision.is_empty() => {
                format!("rev. {}", revision.get(..7).unwrap_or(revision))
            }
            _ => format!("version {}", env!("CARGO_PKG_VERSION")),
        };
        root.append(
            &gtk::Label::builder()
                .label(build)
                .selectable(true)
                .focusable(false)
                .halign(gtk::Align::Start)
                .margin_start(8)
                .margin_bottom(8)
                .css_classes(["muted", "caption"])
                .build(),
        );

        let landing = Landing(Rc::new(Inner {
            root,
            stack: stack.clone(),
            profiles,
            login: login.clone(),
            sign_up: sign_up.clone(),
            listener: RefCell::default(),
        }));
        for (button, page) in [(&create, "signup"), (&login.other, "signup")] {
            let stack = stack.clone();
            button.connect_clicked(move |_| stack.set_visible_child_name(page));
        }
        new_login.connect_clicked({
            let (stack, login) = (stack.clone(), login.clone());
            move |_| {
                login.reset("", "");
                stack.set_visible_child_name("login");
            }
        });
        let weak = Rc::downgrade(&landing.0);
        sign_up.other.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                let any = inner.profiles.first_child().is_some();
                let page = if any { "profiles" } else { "login" };
                inner.stack.set_visible_child_name(page);
            }
        });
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

    fn submit(&self, form: &Form, request: Option<Request>) {
        form.show_error("");
        if let Some(request) = request {
            self.ask(request);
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
                self.0.login.advanced.set_expanded(!address.is_empty());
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

    /// Drops what was typed, once it was used.
    pub fn clear(&self) {
        for form in [&self.0.login, &self.0.sign_up] {
            form.reset("", "");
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
                login.reset(&p.name, &p.server_address);
                self.show_page("login");
                login.password.grab_focus();
                return;
            }
        };
        self.0.login.reset(&p.name, &p.server_address);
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
        for text in ["AQID", " AQ\nID ", "AQI=", "AQI", "-_-_", "+/+/"] {
            assert!(from_base64(text).is_some(), "{text}");
        }
        assert_eq!(from_base64("!!"), None);
        assert_eq!(from_base64("  "), None);
    }

    #[test]
    fn a_server_address_is_a_websocket_url() {
        for good in ["", "ws://127.0.0.1:8083/api", "wss://next.strims.gg"] {
            assert!(valid_address(good), "{good}");
        }
        for bad in ["next.strims.gg", "https://next.strims.gg", "wss://", "ws"] {
            assert!(!valid_address(bad), "{bad}");
        }
    }

    #[test]
    fn a_pairing_token_names_its_profile() {
        use crate::stories::fixtures::pairing_token as text;

        let token = pairing_token(&text("slug"));
        assert_eq!(token.as_ref().and_then(token_name), Some("slug"));
        for bad in ["", "hello", "AAAA", &text("")] {
            assert!(pairing_token(bad).is_none(), "{bad}");
        }
    }
}
