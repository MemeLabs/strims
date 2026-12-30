// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use gtk::gdk;
use prost::Message as _;
use strims_linux::api::{ApiError, Reply};
use strims_linux::store::Store;
use strims_linux::stories::fixtures;
use strims_linux::ui::shell::Shell;
use strims_linux::ui::{Ctx, Go, add_network, invite, notifications, scan};
use strims_proto::network::v1::create_network_from_invitation_request::Invitation as Sent;
use strims_proto::network::v1::network_event::{Body, NetworkStop};
use strims_proto::network::v1::{
    CreateNetworkFromInvitationRequest, CreateServerRequest, CreateServerResponse, Invitation,
    InvitationV0, UiConfig, UpdateDisplayOrderRequest,
};
use strims_proto::notification::v1::notification::Status;
use strims_proto::notification::v1::{DismissRequest, Event, Notification, WatchResponse, event};

use super::*;

pub const TESTS: &[Test] = &[
    ("closed_dialogs_are_freed", closed_dialogs_are_freed),
    (
        "landing_asks_for_what_was_typed",
        landing_asks_for_what_was_typed,
    ),
    (
        "landing_marks_every_bad_field",
        landing_marks_every_bad_field,
    ),
    (
        "landing_names_the_tokens_profile",
        landing_names_the_tokens_profile,
    ),
    (
        "a_qr_code_is_scanned_until_its_token_reads",
        a_qr_code_is_scanned_until_its_token_reads,
    ),
    (
        "a_scan_without_a_camera_says_so",
        a_scan_without_a_camera_says_so,
    ),
    (
        "notifications_time_out_and_only_a_click_dismisses",
        notifications_time_out_and_only_a_click_dismisses,
    ),
    (
        "a_notification_dismissed_elsewhere_goes",
        a_notification_dismissed_elsewhere_goes,
    ),
    (
        "a_desktop_notification_presents_the_window",
        a_desktop_notification_presents_the_window,
    ),
    (
        "the_rail_is_reordered_by_keyboard",
        the_rail_is_reordered_by_keyboard,
    ),
    (
        "a_row_in_hand_follows_the_networks",
        a_row_in_hand_follows_the_networks,
    ),
    (
        "a_camera_is_off_once_it_fails_or_its_window_closes",
        a_camera_is_off_once_it_fails_or_its_window_closes,
    ),
    ("scan_finds_no_camera_here", scan_finds_no_camera_here),
    ("a_network_is_made_and_opened", a_network_is_made_and_opened),
    (
        "an_invite_is_joined_and_opened",
        an_invite_is_joined_and_opened,
    ),
    (
        "an_invite_to_a_joined_network_opens_it",
        an_invite_to_a_joined_network_opens_it,
    ),
];

type Calls = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A window over a mock, where `f` answers first; the calls it got.
fn session(
    app: &adw::Application,
    f: impl Fn(&str) -> Option<Reply> + 'static,
) -> (adw::ApplicationWindow, adw::ToastOverlay, Ctx, Calls) {
    let calls = Calls::default();
    let api = fixtures::api_over({
        let calls = calls.clone();
        move |method, req| {
            let name = method.rsplit('.').next().unwrap_or_default();
            calls.borrow_mut().push((name.to_owned(), req.to_vec()));
            f(method)
        }
    });
    let root = adw::ToastOverlay::new();
    let ctx = Ctx::new(
        api,
        "slug".into(),
        fixtures::OWN_KEY.to_vec(),
        Store::default(),
        &root,
    );
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1000)
        .default_height(800)
        .content(&root)
        .build();
    (window, root, ctx, calls)
}

fn sent<T: prost::Message + Default>(calls: &Calls, method: &str) -> Vec<T> {
    calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == method)
        .map(|(_, req)| T::decode(req.as_slice()).unwrap())
        .collect()
}

fn login(app: &adw::Application) -> (adw::ApplicationWindow, Rc<RefCell<Vec<Request>>>) {
    let window = adw::ApplicationWindow::builder().application(app).build();
    let landing = Landing::new();
    window.set_content(Some(landing.widget()));
    let asked = Rc::new(RefCell::new(Vec::new()));
    landing.on_request({
        let asked = asked.clone();
        move |r| asked.borrow_mut().push(r)
    });
    landing.show_page("login");
    window.present();
    let landing = Cell::new(Some(landing));
    window.connect_destroy(move |_| drop(landing.take()));
    (window, asked)
}

fn landing_asks_for_what_was_typed(app: &adw::Application) {
    let (window, asked) = login(app);
    entry(&window, "Profile name").set_text("slug");
    get::<adw::PasswordEntryRow>(&window, "password", |_| true).set_text("hunter22");
    click(&window, "Log In");
    pump();
    let asked = asked.borrow();
    let [Request::SignIn { address, request }] = asked.as_slice() else {
        panic!("{} requests", asked.len());
    };
    assert!(address.is_empty());
    assert!(matches!(
        &request.credentials,
        Some(Credentials::Password(Password { name, password, .. }))
            if name == "slug" && password == "hunter22"
    ));
    window.destroy();
}

fn says(root: &impl IsA<gtk::Widget>, text: &str) -> bool {
    find::<gtk::Label>(root, &|l| l.is_mapped() && l.label() == text).is_some()
}

fn hears(root: &impl IsA<gtk::Widget>, text: &str) {
    until(text, || says(root, text).then_some(()));
}

fn advanced(window: &adw::ApplicationWindow) -> adw::PasswordEntryRow {
    get::<adw::ExpanderRow>(window, "advanced", |_| true).set_expanded(true);
    get(window, "the pairing token", |r: &adw::PasswordEntryRow| {
        r.title() == "Pairing token"
    })
}

fn landing_marks_every_bad_field(app: &adw::Application) {
    let (window, asked) = login(app);
    advanced(&window);
    entry(&window, "Server address").set_text("strims.gg");
    click(&window, "Log In");
    let errors = [
        "Name is required",
        "Password is required",
        "A server address starts with wss:// or ws://",
    ];
    for e in errors {
        hears(&window, e);
    }
    assert!(asked.borrow().is_empty());
    entry(&window, "Profile name").set_text("slug");
    until("its error goes", || {
        (!says(&window, errors[0])).then_some(())
    });
    assert!(says(&window, errors[1]) && says(&window, errors[2]));
    window.destroy();
}

fn landing_names_the_tokens_profile(app: &adw::Application) {
    let (window, asked) = login(app);
    let token = advanced(&window);
    token.set_text("nonsense");
    hears(&window, "That isn't a pairing token");
    token.set_text(&fixtures::pairing_token("night_owl"));
    hears(&window, "night_owl");
    assert!(!says(&window, "That isn't a pairing token"));
    entry(&window, "Profile name").set_text("slug");
    get::<adw::PasswordEntryRow>(&window, "password", |r| r.title() == "Password")
        .set_text("hunter22");
    click(&window, "Log In");
    pump();
    let asked = asked.borrow();
    let [Request::SignIn { request, .. }] = asked.as_slice() else {
        panic!("{} requests", asked.len());
    };
    let Some(Credentials::Password(p)) = &request.credentials else {
        panic!("no password");
    };
    let profile = p.pairing_token.as_ref().unwrap().profile.as_ref().unwrap();
    assert_eq!(profile.name, "night_owl");
    window.destroy();
}

/// A camera that sees a QR code of `text`.
fn camera(text: &str) -> scan::Camera {
    let code = qrcode::QrCode::new(text).unwrap();
    let modules = code.to_colors();
    let side = code.width();
    let size = (side + 8) * 4;
    let luma: Vec<u8> = (0..size * size)
        .map(|i| {
            let at = |v: usize| (v / 4).checked_sub(4).filter(|v| *v < side);
            match (at(i % size), at(i / size)) {
                (Some(x), Some(y)) if modules[y * side + x] == qrcode::Color::Dark => 16,
                _ => 240,
            }
        })
        .collect();
    scan::Camera {
        name: "Fake".into(),
        open: Box::new(move || {
            let size = i32::try_from(size).unwrap();
            let caps = gst::Caps::builder("video/x-raw")
                .field("format", "GRAY8")
                .field("width", size)
                .field("height", size)
                .field("framerate", gst::Fraction::new(5, 1))
                .build();
            let src = gst_app::AppSrc::builder()
                .caps(&caps)
                .format(gst::Format::Time)
                .is_live(true)
                .do_timestamp(true)
                .build();
            let frame = luma.clone();
            src.set_callbacks(
                gst_app::AppSrcCallbacks::builder()
                    .need_data(move |src, _| {
                        std::thread::sleep(Duration::from_millis(50));
                        let _ = src.push_buffer(gst::Buffer::from_slice(frame.clone()));
                    })
                    .build(),
            );
            Ok(src.upcast())
        }),
    }
}

fn a_qr_code_is_scanned_until_its_token_reads(app: &adw::Application) {
    let (window, _) = login(app);
    settle(100);
    let token = fixtures::pairing_token("night_owl");
    let found = Rc::new(RefCell::new(None));
    let cameras = vec![camera("hello"), camera(&token)];
    let opened = Rc::new(RefCell::new(Vec::<glib::WeakRef<gst::Element>>::new()));
    let cameras = cameras
        .into_iter()
        .map(|c| scan::Camera {
            name: c.name,
            open: {
                let opened = opened.clone();
                Box::new(move || {
                    let element = (c.open)()?;
                    opened.borrow_mut().push(element.downgrade());
                    Ok(element)
                })
            },
        })
        .collect();
    scan::show(&window, cameras, {
        let found = found.clone();
        move |text| {
            if text == "hello" {
                return Err("Not that one");
            }
            found.replace(Some(text.to_owned()));
            Ok(())
        }
    });
    hears(&window, "Not that one");
    shot("scan");
    get::<gtk::DropDown>(&window, "the cameras", |_| true).set_selected(1);
    let text = until("the token", || found.take());
    assert_eq!(text, token);
    until("the dialog closes", || {
        find::<adw::Dialog>(&window, &|d| d.is_mapped())
            .is_none()
            .then_some(())
    });
    settle(100);
    let on = opened
        .borrow()
        .iter()
        .filter(|e| e.upgrade().is_some())
        .count();
    assert_eq!(on, 0, "cameras left open");
    window.destroy();
}

fn a_camera_is_off_once_it_fails_or_its_window_closes(app: &adw::Application) {
    let scan = || {
        let (window, _) = login(app);
        settle(100);
        let opened = Rc::new(RefCell::new(glib::WeakRef::<gst::Element>::new()));
        let camera = camera("hello");
        let watched = scan::Camera {
            name: camera.name,
            open: {
                let opened = opened.clone();
                Box::new(move || {
                    let element = (camera.open)()?;
                    opened.replace(element.downgrade());
                    Ok(element)
                })
            },
        };
        scan::show(&window, vec![watched], |_| Err("Not that one"));
        hears(&window, "Not that one");
        (window, opened)
    };
    let off = |camera: &RefCell<glib::WeakRef<gst::Element>>| {
        until("the camera is off", || {
            camera.borrow().upgrade().is_none().then_some(())
        });
    };

    let (window, camera) = scan();
    let element = camera.borrow().upgrade().unwrap();
    gst::element_error!(element, gst::ResourceError::Read, ["gone"]);
    drop(element);
    get::<gtk::Label>(&window, "what failed", |l| {
        l.label().starts_with("The camera doesn't work")
    });
    off(&camera);
    window.destroy();

    let (window, camera) = scan();
    window.destroy();
    drop(window);
    off(&camera);
}

fn scan_finds_no_camera_here(app: &adw::Application) {
    let (window, _) = login(app);
    advanced(&window);
    get::<gtk::Button>(&window, "scan", |b| {
        b.tooltip_text().as_deref() == Some("Scan a QR code")
    })
    .emit_clicked();
    hears(&window, "No Camera");
    window.destroy();
}

fn a_scan_without_a_camera_says_so(app: &adw::Application) {
    let (window, _) = login(app);
    settle(100);
    scan::show(&window, Vec::new(), |_| Ok(()));
    hears(&window, "No Camera");
    window.destroy();
}

const WATCH: &str = "strims.notification.v1.NotificationFrontend.Watch";

fn note(id: u64, age_ms: i64, status: Status, title: &str) -> Vec<u8> {
    fixtures::raised(Notification {
        id,
        created_at: glib::real_time() / 1000 - age_ms,
        status: status.into(),
        title: title.into(),
        ..Default::default()
    })
}

/// Shows what `events` tell over a plain page.
fn notified(app: &adw::Application, events: Vec<Vec<u8>>) -> (adw::ApplicationWindow, Calls) {
    let (window, root, ctx, calls) = session(app, move |method| {
        (method == WATCH).then(|| Reply::Values(events.clone()))
    });
    let bin = adw::BreakpointBin::builder()
        .width_request(300)
        .height_request(300)
        .child(&gtk::Label::new(Some("the page")))
        .build();
    root.set_child(Some(&bin));
    notifications::watch(&ctx, &bin);
    window.present();
    hears(&window, "the page");
    (window, calls)
}

fn notifications_time_out_and_only_a_click_dismisses(app: &adw::Application) {
    let (window, calls) = notified(
        app,
        vec![
            note(1, 60_000, Status::Info, "old"),
            note(2, 0, Status::Error, "failed"),
            note(3, 3_000, Status::Info, "half gone"),
            note(4, 0, Status::Success, "saved"),
        ],
    );
    for title in ["failed", "half gone", "saved"] {
        hears(&window, title);
    }
    assert!(!says(&window, "old"));
    until("the older one times out", || {
        (!says(&window, "half gone")).then_some(())
    });
    assert!(says(&window, "failed") && says(&window, "saved"));
    let title = get::<gtk::Label>(&window, "saved", |l| l.label() == "saved");
    let card = title.ancestor(gtk::Button::static_type()).unwrap();
    card.downcast::<gtk::Button>().unwrap().emit_clicked();
    until("the others time out", || {
        (!says(&window, "failed") && !says(&window, "saved")).then_some(())
    });
    let dismissed: Vec<DismissRequest> = sent(&calls, "Dismiss");
    assert_eq!(dismissed, [DismissRequest { ids: vec![4] }]);
    window.destroy();
}

fn a_notification_dismissed_elsewhere_goes(app: &adw::Application) {
    let gone = WatchResponse {
        event: Some(Event {
            body: Some(event::Body::Dismiss(1)),
        }),
    };
    let (window, _) = notified(
        app,
        vec![
            note(1, 0, Status::Info, "seen elsewhere"),
            note(2, 0, Status::Info, "new"),
            gone.encode_to_vec(),
        ],
    );
    hears(&window, "new");
    assert!(!says(&window, "seen elsewhere"));
    window.destroy();
}

fn a_desktop_notification_presents_the_window(app: &adw::Application) {
    let (window, _) = notified(app, vec![note(1, 0, Status::Info, "new")]);
    hears(&window, "new");
    // The display has no window manager to make a window the active one.
    assert!(!window.is_active());
    window.set_visible(false);
    app.activate_action("show-window", None);
    until("the window shows", || window.is_visible().then_some(()));
    window.destroy();
}

fn press(widget: &impl IsA<gtk::Widget>, key: gdk::Key, state: gdk::ModifierType) -> bool {
    let controllers = widget.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i))
        .find_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .unwrap();
    keys.emit_by_name::<bool>("key-pressed", &[&key, &0_u32, &state])
}

fn the_rail_is_reordered_by_keyboard(app: &adw::Application) {
    let (window, root, ctx, calls) = session(app, |_| None);
    let shell = Shell::new(&ctx);
    root.set_child(Some(shell.widget()));
    window.present();
    let row = get::<gtk::Button>(&window, "the network", |b| {
        b.tooltip_text()
            .is_some_and(|t| t.starts_with("Test Network"))
    });
    let orders = || -> Vec<Vec<u64>> {
        sent::<UpdateDisplayOrderRequest>(&calls, "UpdateDisplayOrder")
            .into_iter()
            .map(|r| r.network_ids)
            .collect()
    };
    let none = gdk::ModifierType::empty();
    row.grab_focus();
    assert!(press(&row, gdk::Key::Down, gdk::ModifierType::ALT_MASK));
    pump();
    assert_eq!(orders(), [[2, 1, 3, 4, 5, 6]]);
    assert!(
        !press(&row, gdk::Key::Down, none),
        "plain arrows move the focus"
    );

    assert!(press(&row, gdk::Key::space, none));
    assert!(row.has_css_class("lifted"));
    press(&row, gdk::Key::Down, none);
    press(&row, gdk::Key::Down, none);
    pump();
    assert_eq!(ctx.networks.get().ids(), [2, 3, 4, 1, 5, 6]);
    assert_eq!(orders().len(), 1, "saved before it's dropped");
    press(&row, gdk::Key::Escape, none);
    pump();
    assert_eq!(ctx.networks.get().ids(), [2, 1, 3, 4, 5, 6]);

    press(&row, gdk::Key::space, none);
    press(&row, gdk::Key::Up, none);
    press(&row, gdk::Key::space, none);
    pump();
    assert_eq!(orders().last().unwrap(), &[1, 2, 3, 4, 5, 6]);
    assert_eq!(orders().len(), 2);
    assert!(row.is_mapped() && !row.has_css_class("lifted"));
    assert!(
        gtk::prelude::RootExt::focus(&window).is_some_and(|w| w == row),
        "the row moved keeps the focus"
    );
    let _ = shell;
    window.destroy();
}

fn a_row_in_hand_follows_the_networks(app: &adw::Application) {
    let (window, root, ctx, calls) = session(app, |_| None);
    let shell = Shell::new(&ctx);
    root.set_child(Some(shell.widget()));
    window.present();
    let row = |name: &'static str| {
        get::<gtk::Button>(&window, name, move |b| {
            b.tooltip_text().is_some_and(|t| t.starts_with(name))
        })
    };
    let none = gdk::ModifierType::empty();
    let test = row("Test Network");
    test.grab_focus();
    press(&test, gdk::Key::space, none);
    press(&test, gdk::Key::Down, none);
    // Another device orders them meanwhile.
    let elsewhere = vec![6, 5, 4, 3, 2, 1];
    ctx.networks.update(|n| {
        n.apply(Body::UiConfigUpdate(UiConfig {
            network_display_order: elsewhere.clone(),
        }));
    });
    press(&test, gdk::Key::Up, none);
    assert_eq!(ctx.networks.get().ids(), [6, 5, 4, 3, 1, 2]);
    press(&test, gdk::Key::Escape, none);
    pump();
    assert_eq!(ctx.networks.get().ids(), elsewhere);

    // The one in hand goes.
    press(&test, gdk::Key::space, none);
    press(&test, gdk::Key::Up, none);
    ctx.networks
        .update(|n| n.apply(Body::NetworkStop(NetworkStop { network_id: 1 })));
    settle(100);
    let other = row("Strims");
    assert!(!press(&other, gdk::Key::Down, none), "one is still in hand");
    assert_eq!(ctx.networks.get().ids(), [6, 5, 4, 3, 2]);
    assert!(sent::<UpdateDisplayOrderRequest>(&calls, "UpdateDisplayOrder").is_empty());
    let _ = shell;
    window.destroy();
}

/// Where the session was asked to go.
fn went(ctx: &Ctx) -> Rc<RefCell<Vec<Option<Vec<u8>>>>> {
    let went = Rc::new(RefCell::new(Vec::new()));
    ctx.on_go({
        let went = went.clone();
        move |to| {
            if let Go::Directory(key) = to {
                went.borrow_mut().push(key);
            }
        }
    });
    went
}

fn a_network_is_made_and_opened(app: &adw::Application) {
    let refused = Rc::new(Cell::new(true));
    let (window, _root, ctx, calls) = session(app, {
        let refused = refused.clone();
        move |method| {
            (method == "strims.network.v1.NetworkFrontend.CreateServer").then(|| {
                if refused.take() {
                    return Reply::Error(ApiError::new("no room for another"));
                }
                Reply::value(&CreateServerResponse {
                    network: Some(fixtures::network_named(9, "Night Market")),
                })
            })
        }
    });
    let went = went(&ctx);
    window.present();
    add_network::show(&ctx);
    let name = entry(&window, "Network name");
    assert_eq!(name.text(), "slug's Network");
    name.set_text(" ");
    click(&window, "Create");
    hears(&window, "Name is required");
    name.set_text("Café Night Market!");
    click(&window, "Create");
    hears(&window, "No room for another");
    click(&window, "Create");
    until("the network opens", || went.borrow().first().cloned());
    assert_eq!(*went.borrow(), [Some(fixtures::network_key(9))]);
    let names: Vec<String> = sent::<CreateServerRequest>(&calls, "CreateServer")
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["Café Night Market!", "Café Night Market!"]);
    window.destroy();
}

fn an_invite_is_joined_and_opened(app: &adw::Application) {
    let (window, _root, ctx, calls) = session(app, |_| None);
    let went = went(&ctx);
    window.present();
    invite::show(&ctx, "");
    let code = entry(&window, "Invite code");
    code.set_text("abc123");
    click(&window, "Continue");
    hears(&window, "That isn't an invite code");
    code.set_text(&fixtures::invite_code(9, "Night Market"));
    click(&window, "Continue");
    hears(&window, "jbpratt invited you to join");
    hears(&window, "Night Market");
    let alias = entry(&window, "Alias");
    assert_eq!(alias.text(), "slug");
    alias.set_text("not ok");
    click(&window, "Continue");
    hears(
        &window,
        "A name is 3 to 20 letters, numbers and underscores",
    );
    alias.set_text("slug_2");
    get::<adw::SwitchRow>(&window, "a bootstrap", |r| r.title() == "127.0.0.1:8083")
        .set_active(false);
    click(&window, "Continue");
    until("the network opens", || went.borrow().first().cloned());
    assert_eq!(*went.borrow(), [Some(fixtures::network_key(9))]);
    let joined: Vec<CreateNetworkFromInvitationRequest> =
        sent(&calls, "CreateNetworkFromInvitation");
    let [req] = joined.as_slice() else {
        panic!("{} joins", joined.len());
    };
    assert_eq!(req.alias, "slug_2");
    let Some(Sent::InvitationBytes(bytes)) = &req.invitation else {
        panic!("no invitation");
    };
    let invitation = Invitation::decode(bytes.as_slice()).unwrap();
    let invitation = InvitationV0::decode(invitation.data.as_slice()).unwrap();
    assert_eq!(invitation.bootstrap_clients.len(), 1);
    window.destroy();
}

fn an_invite_to_a_joined_network_opens_it(app: &adw::Application) {
    let (window, _root, ctx, calls) = session(app, |_| None);
    let went = went(&ctx);
    window.present();
    invite::show(&ctx, &fixtures::invite_code(2, "Strims"));
    until("the network opens", || went.borrow().first().cloned());
    assert_eq!(*went.borrow(), [Some(fixtures::network_key(2))]);
    assert!(
        sent::<CreateNetworkFromInvitationRequest>(&calls, "CreateNetworkFromInvitation")
            .is_empty()
    );
    window.destroy();
}

fn closed_dialogs_are_freed(app: &adw::Application) {
    let open: [(&str, fn(&Ctx)); 3] = [
        ("add network", add_network::show),
        ("invite code", |ctx| invite::show(ctx, "")),
        ("invite", |ctx| {
            invite::show(ctx, &fixtures::invite_code(9, "Night Market"));
        }),
    ];
    let mut leaks = Vec::new();
    for (name, open) in open {
        let (window, root, ctx, _) = session(app, |_| None);
        window.present();
        open(&ctx);
        let dialog = get::<adw::Dialog>(&window, "the dialog", |_| true).downgrade();
        settle(300);
        window.destroy();
        drop((window, root, ctx));
        settle(500);
        if dialog.upgrade().is_some() {
            leaks.push(name);
        }
    }
    assert!(leaks.is_empty(), "leaked: {leaks:?}");
}
