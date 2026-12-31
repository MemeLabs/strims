// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};

use gtk::gdk;
use prost::Message;
use strims_linux::api::{ApiError, Reply};
use strims_linux::stories::fixtures::{self, World, network_key};
use strims_linux::ui::Ctx;
use strims_linux::ui::emotes::EmotePicture;
use strims_linux::ui::shell::Shell;
use strims_proto::chat::v1 as chat;
use strims_proto::chat::v1::chat_server_frontend_methods as chat_rpc;
use strims_proto::chat::v1::emote_effect::{CustomCss, Effect, SpriteAnimation};
use strims_proto::debug::v1 as debug;
use strims_proto::network::v1 as network;
use strims_proto::network::v1::directory::server_config::{Integrations, integrations};
use strims_proto::network::v1::directory::{
    ListingSnippetImage, ServerConfig as DirectoryConfig, listing_snippet_image::SourceOneof,
};
use strims_proto::network::v1::network_frontend_methods as network_rpc;
use strims_proto::service::Method;
use strims_proto::r#type::{Image, ImageType};
use strims_proto::video::v1 as video;
use strims_proto::video::v1::video_channel::{Local, Owner, RemoteShare};
use strims_proto::video::v1::video_channel_frontend_methods as channel_rpc;

use super::*;

pub const TESTS: &[Test] = &[
    (
        "settings_that_fail_to_load_cannot_be_saved",
        settings_that_fail_to_load_cannot_be_saved,
    ),
    (
        "settings_keep_unsaved_changes",
        settings_keep_unsaved_changes,
    ),
    (
        "settings_mark_every_bad_field",
        settings_mark_every_bad_field,
    ),
    ("settings_submit_on_enter", settings_submit_on_enter),
    ("settings_pick_networks", settings_pick_networks),
    (
        "settings_open_a_network_they_make",
        settings_open_a_network_they_make,
    ),
    ("settings_leave_shares_alone", settings_leave_shares_alone),
    (
        "settings_keep_a_channels_logo",
        settings_keep_a_channels_logo,
    ),
    ("settings_keep_an_emotes_rest", settings_keep_an_emotes_rest),
    ("settings_keep_a_tags_color", settings_keep_a_tags_color),
    ("settings_style_modifiers", settings_style_modifiers),
    (
        "settings_find_and_pick_emotes",
        settings_find_and_pick_emotes,
    ),
    ("settings_play_emotes_in_view", settings_play_emotes_in_view),
    (
        "settings_show_a_renamed_emote",
        settings_show_a_renamed_emote,
    ),
    ("settings_make_several_emotes", settings_make_several_emotes),
    ("settings_suggest_labels", settings_suggest_labels),
    (
        "settings_take_dropped_pictures",
        settings_take_dropped_pictures,
    ),
    ("settings_release_free_names", settings_release_free_names),
    (
        "settings_show_a_pairing_token",
        settings_show_a_pairing_token,
    ),
    (
        "settings_refresh_mock_streams",
        settings_refresh_mock_streams,
    ),
    ("settings_list_what_rows_do", settings_list_what_rows_do),
    ("settings_let_their_pages_go", settings_let_their_pages_go),
    ("settings_keep_a_rooms_css", settings_keep_a_rooms_css),
    (
        "settings_keep_css_without_scss",
        settings_keep_css_without_scss,
    ),
    (
        "settings_stay_where_the_user_went",
        settings_stay_where_the_user_went,
    ),
    (
        "settings_keep_a_name_typed_while_saving",
        settings_keep_a_name_typed_while_saving,
    ),
    (
        "settings_skip_emotes_removed_while_making",
        settings_skip_emotes_removed_while_making,
    ),
    (
        "settings_keep_the_place_in_a_list",
        settings_keep_the_place_in_a_list,
    ),
    ("settings_give_the_focus_back", settings_give_the_focus_back),
    (
        "settings_say_a_save_failed_after_they_close",
        settings_say_a_save_failed_after_they_close,
    ),
    (
        "settings_drop_what_still_loads",
        settings_drop_what_still_loads,
    ),
];

type Calls = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

struct Opened {
    window: adw::ApplicationWindow,
    calls: Calls,
    _shell: Shell,
}

impl Opened {
    /// The requests `M` was called with.
    fn sent<M: Method>(&self) -> Vec<M::Request>
    where
        M::Request: Message + Default,
    {
        self.calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == M::NAME)
            .map(|(_, req)| M::Request::decode(req.as_slice()).unwrap())
            .collect()
    }

    /// The one request `M` is called with.
    fn once<M: Method>(&self) -> M::Request
    where
        M::Request: Message + Default,
    {
        until(M::NAME, || self.sent::<M>().pop())
    }
}

/// The settings on `page`, over an API that asks `answer` first.
fn open(
    app: &adw::Application,
    page: &str,
    answer: impl Fn(&str, &[u8]) -> Option<Reply> + 'static,
) -> Opened {
    let calls = Calls::default();
    let api = Api::mock({
        let calls = calls.clone();
        move |method, req| {
            calls.borrow_mut().push((method.to_owned(), req.to_vec()));
            answer(method, req).unwrap_or_else(|| fixtures::reply(World::Full, method, req))
        }
    });
    let root = adw::ToastOverlay::new();
    let prefs = strims_linux::store::Store::new(Prefs::default());
    let ctx = Ctx::new(api, "slug".into(), fixtures::OWN_KEY.to_vec(), prefs, &root);
    let shell = Shell::new(&ctx);
    root.set_child(Some(shell.widget()));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .content(&root)
        .default_width(1372)
        .default_height(900)
        .build();
    window.present();
    until("the networks load", || {
        (!ctx.networks.get().is_empty()).then_some(())
    });
    settle(100);
    shell.open_settings(page);
    Opened {
        window,
        calls,
        _shell: shell,
    }
}

fn is<M: Method>(method: &str) -> bool {
    method == M::NAME
}

/// Whether a line under a field, or a label, says this.
fn says(root: &impl IsA<gtk::Widget>, text: &str) -> bool {
    find::<gtk::Label>(root, &|l| l.is_mapped() && l.label() == text).is_some()
}

fn wait_for(root: &impl IsA<gtk::Widget>, text: &str) {
    until(text, || says(root, text).then_some(()));
}

fn button(root: &impl IsA<gtk::Widget>, label: &str) -> gtk::Button {
    get::<gtk::Button>(root, label, |b| b.label().as_deref() == Some(label))
}

fn switch(root: &impl IsA<gtk::Widget>, title: &str) -> adw::SwitchRow {
    get::<adw::SwitchRow>(root, title, |r| r.title().starts_with(title))
}

fn spin(root: &impl IsA<gtk::Widget>, title: &str) -> adw::SpinRow {
    get::<adw::SpinRow>(root, title, |r| r.title().starts_with(title))
}

fn picker(root: &impl IsA<gtk::Widget>, title: &str) -> adw::ComboRow {
    get::<adw::ComboRow>(root, title, |r| r.title() == title)
}

fn row(root: &impl IsA<gtk::Widget>, title: &str) -> adw::ActionRow {
    get::<adw::ActionRow>(root, title, |r| r.title() == title)
}

fn picked(row: &adw::ComboRow) -> Option<String> {
    row.selected_item()
        .and_downcast::<gtk::StringObject>()
        .map(|s| s.string().into())
}

fn text_area(root: &impl IsA<gtk::Widget>) -> gtk::TextBuffer {
    get::<gtk::TextView>(root, "the text", |t| t.is_editable()).buffer()
}

/// Waits for the page to come to rest, and gives it.
fn at(opened: &Opened, title: &str) -> adw::NavigationPage {
    let page = page(&opened.window, title);
    settle(300);
    page
}

fn go(opened: &Opened, titles: &[&str]) {
    let dialog = get::<adw::Dialog>(&opened.window, "the settings", |_| true);
    for title in titles {
        settle(300);
        follow(&dialog, title);
    }
    settle(300);
}

fn temp(name: &str, data: &[u8]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("settings");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    path
}

fn emote_file(name: &str) -> PathBuf {
    let mocks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/devtools/mocks");
    mocks.join(format!("chat/emotes/static/{name}.png"))
}

/// A red AVIF of 16 by 12.
const AVIF: &str = "AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAAD5bWV0YQAAAAAAAAAvaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAFBpY3R1cmVIYW5kbGVyAAAAAA5waXRtAAAAAAABAAAAHmlsb2MAAAAARAAAAQABAAAAAQAAASEAAAAiAAAAKGlpbmYAAAAAAAEAAAAaaW5mZQIAAAAAAQAAYXYwMUNvbG9yAAAAAGppcHJwAAAAS2lwY28AAAAUaXNwZQAAAAAAAAAQAAAADAAAABBwaXhpAAAAAAMICAgAAAAMYXYxQ4EADAAAAAATY29scm5jbHgAAgACAAIAAAAAF2lwbWEAAAAAAAAAAQABBAECgwQAAAAqbWRhdAoKAAAAAZ/Z//MAgDIUEADAAAACgAAAAKmObLaqsca2hUA=";

/// Drops files on a row.
fn drop_on(row: &adw::ActionRow, files: &[PathBuf]) {
    let files: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
    let target = row
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|c| c.downcast::<gtk::DropTarget>().ok())
        .unwrap();
    let files = gdk::FileList::from_array(&files);
    assert!(
        target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &1.0, &1.0])
    );
}

fn own_network(config: network::ServerConfig) -> Reply {
    Reply::value(&network::GetNetworkResponse {
        network: Some(network::Network {
            id: 1,
            server_config: Some(config),
            ..Default::default()
        }),
    })
}

fn settings_that_fail_to_load_cannot_be_saved(app: &adw::Application) {
    let twitch = integrations::Twitch {
        enable: true,
        client_id: "id".into(),
        client_secret: "secret".into(),
    };
    let config = network::ServerConfig {
        name: "Test Network".into(),
        directory: Some(DirectoryConfig {
            integrations: Some(Integrations {
                twitch: Some(twitch.clone()),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let broken = Rc::new(Cell::new(false));
    let opened = open(app, "networks", {
        let broken = broken.clone();
        move |method, _| {
            is::<network_rpc::Get>(method).then(|| {
                if broken.get() {
                    Reply::Error(ApiError::new("no coffee"))
                } else {
                    own_network(config.clone())
                }
            })
        }
    });
    go(&opened, &["Test Network"]);
    broken.set(true);
    go(&opened, &["Directory"]);
    let page = at(&opened, "Directory");
    wait_for(&page, "No coffee");
    let secret =
        get::<adw::PasswordEntryRow>(&page, "the secret", |r| r.title() == "Twitch client secret");
    assert!(!switch(&page, "Allow AngelThump").is_sensitive());
    // Even a change can't be saved.
    secret.set_text("oops");
    assert!(!button(&page, "Save").is_sensitive());
    secret.set_text("");
    broken.set(false);
    let opened = {
        opened.window.destroy();
        let config = network::ServerConfig {
            directory: Some(DirectoryConfig {
                integrations: Some(Integrations {
                    twitch: Some(twitch.clone()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let tries = Rc::new(Cell::new(0));
        open(app, "networks", move |method, _| {
            is::<network_rpc::Get>(method).then(|| {
                tries.set(tries.get() + 1);
                if tries.get() == 2 {
                    Reply::Error(ApiError::new("no coffee"))
                } else {
                    own_network(config.clone())
                }
            })
        })
    };
    go(&opened, &["Test Network", "Directory"]);
    let page = at(&opened, "Directory");
    wait_for(&page, "No coffee");
    click(&page, "Try Again");
    until("it loads", || (!says(&page, "No coffee")).then_some(()));
    assert!(!button(&page, "Save").is_sensitive(), "nothing changed");
    switch(&page, "Allow AngelThump").set_active(true);
    click(&page, "Save");
    let saved = opened.once::<network_rpc::UpdateServerConfig>();
    let directory = saved.server_config.unwrap().directory.unwrap();
    let integrations = directory.integrations.unwrap();
    assert_eq!(integrations.twitch, Some(twitch));
    assert!(integrations.angelthump.unwrap().enable);
    opened.window.destroy();
}

fn settings_keep_unsaved_changes(app: &adw::Application) {
    let opened = open(app, "video", |_, _| None);
    let page = at(&opened, "Video");
    let addr = entry(&page, "Server address");
    until("it loads", || {
        (addr.text() == "127.0.0.1:1935").then_some(())
    });
    assert!(!button(&page, "Save").is_sensitive());
    addr.set_text("ingress.local:1936");
    assert!(button(&page, "Save").is_sensitive());
    go(&opened, &["Channels"]);
    let view = find::<adw::NavigationView>(&opened.window, &|v| v.is_mapped()).unwrap();
    view.pop();
    let page = at(&opened, "Video");
    assert_eq!(addr.text(), "ingress.local:1936");
    // What was saved is what is loaded next.
    click(&page, "Save");
    until("it loads again", || {
        (addr.text() == "127.0.0.1:1935").then_some(())
    });
    assert!(!button(&page, "Save").is_sensitive());
    opened.window.destroy();
}

fn settings_mark_every_bad_field(app: &adw::Application) {
    let opened = open(app, "video", |_, _| None);
    go(&opened, &["Channels", "Create Channel"]);
    let page = at(&opened, "Create Channel");
    let bad = [
        "Enter a channel name",
        "At most 500 characters",
        "Pick a logo",
        "Pick one of your networks",
    ];
    entry(&page, "Title").set_text("Fine");
    text_area(&page).set_text(&"a".repeat(501));
    for text in bad {
        assert!(!says(&page, text), "{text}");
    }
    click(&page, "Save");
    for text in bad {
        wait_for(&page, text);
    }
    let name = entry(&page, "Channel name");
    assert!(name.has_css_class("error"));
    name.set_text("tester");
    assert!(!says(&page, "Enter a channel name"));
    assert!(says(&page, "Pick a logo"));
    assert!(opened.sent::<channel_rpc::Create>().is_empty());
    opened.window.destroy();
}

fn settings_submit_on_enter(app: &adw::Application) {
    let opened = open(app, "vnic", |_, _| None);
    let page = at(&opened, "Connections");
    let peers = spin(&page, "Most peers");
    until("it loads", || (peers.value() == 25.0).then_some(()));
    let text = find::<gtk::Text>(&peers, &|_| true).unwrap();
    text.emit_activate();
    settle(100);
    let sent = || opened.sent::<strims_proto::vnic::v1::vnic_frontend_methods::SetConfig>();
    assert!(sent().is_empty(), "nothing changed");
    // Typed, but not left yet.
    text.set_text("30");
    text.emit_activate();
    let config = until("it is sent", || sent().pop()).config.unwrap();
    assert_eq!(config.max_peers, 30);
    assert_eq!(config.max_upload_bytes_per_second, 6_250_000);
    opened.window.destroy();
}

fn settings_pick_networks(app: &adw::Application) {
    let opened = open(app, "chat", |method, _| {
        is::<chat_rpc::CreateServer>(method).then(|| {
            Reply::value(&chat::CreateServerResponse {
                server: Some(chat::Server {
                    id: 7,
                    room: Some(chat::Room {
                        name: "lounge".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            })
        })
    });
    go(&opened, &["Create Chat Server"]);
    let page = at(&opened, "Create Chat Server");
    let networks = picker(&page, "Network");
    assert_eq!(picked(&networks).as_deref(), Some("Not set"));
    assert!(networks.enables_search());
    entry(&page, "Name").set_text("lounge");
    click(&page, "Save");
    wait_for(&page, "Pick one of your networks");
    assert!(opened.sent::<chat_rpc::CreateServer>().is_empty());
    networks.set_selected(2);
    assert_eq!(picked(&networks).as_deref(), Some("Strims"));
    click(&page, "Save");
    let made = opened.once::<chat_rpc::CreateServer>();
    assert_eq!(made.network_key, network_key(2));
    // It opens the server made, over the list.
    at(&opened, "lounge");
    find::<adw::NavigationView>(&opened.window, &|v| v.is_mapped())
        .unwrap()
        .pop();
    at(&opened, "Chat Servers");
    opened.window.destroy();

    // One the profile isn't on shows as that, and stays.
    let opened = open(app, "autoseed", |_, _| None);
    go(&opened, &["Old network"]);
    let page = at(&opened, "Rule");
    assert_eq!(
        picked(&picker(&page, "Network")).as_deref(),
        Some("Unlisted (63636363)")
    );
    entry(&page, "Label").set_text("Older network");
    click(&page, "Save");
    let saved = opened
        .once::<strims_proto::autoseed::v1::autoseed_frontend_methods::UpdateRule>()
        .rule
        .unwrap();
    assert_eq!(saved.network_key, network_key(99));
    assert_eq!(saved.swarm_id, vec![74; 32]);
    opened.window.destroy();

    // Mock streams can have none.
    let opened = open(app, "debug", |_, _| None);
    let page = at(&opened, "Debug");
    assert_eq!(picked(&picker(&page, "Network")).as_deref(), Some("None"));
    switch(&page, "Mock streams").set_active(true);
    click(&page, "Save");
    let saved = opened
        .once::<debug::debug_methods::SetConfig>()
        .config
        .unwrap();
    assert!(saved.enable_mock_streams && saved.mock_stream_network_key.is_empty());
    opened.window.destroy();
}

fn settings_open_a_network_they_make(app: &adw::Application) {
    let opened = open(app, "network-create", |method, _| {
        is::<network_rpc::CreateServer>(method).then(|| {
            Reply::value(&network::CreateServerResponse {
                network: Some(network::Network {
                    id: 1,
                    ..Default::default()
                }),
            })
        })
    });
    let page = at(&opened, "Create Network");
    entry(&page, "Name").set_text("Ferrets & Friends, est. 2026!");
    click(&page, "Create Network");
    let made = opened.once::<network_rpc::CreateServer>();
    assert_eq!(made.name, "Ferrets & Friends, est. 2026!");
    at(&opened, "Test Network");
    opened.window.destroy();
}

fn settings_leave_shares_alone(app: &adw::Application) {
    let opened = open(app, "video", |method, _| {
        is::<channel_rpc::List>(method).then(|| {
            Reply::value(&video::VideoChannelListResponse {
                channels: vec![video::VideoChannel {
                    id: 5,
                    owner: Some(Owner::RemoteShare(RemoteShare {
                        network_key: network_key(2),
                        ..Default::default()
                    })),
                    directory_listing_snippet: Some(ListingSnippet {
                        channel_name: "borrowed".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
            })
        })
    });
    go(&opened, &["Channels", "borrowed"]);
    let page = at(&opened, "Channel");
    row(&page, "This channel is shared");
    assert!(!entry(&page, "Title").is_sensitive());
    assert!(find::<gtk::Button>(&page, &|b| b.label().as_deref() == Some("Save")).is_none());
    opened.window.destroy();
}

fn settings_keep_a_channels_logo(app: &adw::Application) {
    let logo = ListingSnippetImage {
        source_oneof: Some(SourceOneof::Url("https://example.com/logo.png".into())),
    };
    let stored = ListingSnippet {
        channel_name: "tester".into(),
        title: "Old".into(),
        description: "one\ntwo".into(),
        tags: vec!["a, b".into(), "c".into()],
        channel_logo: Some(logo),
        user_count: 3,
        ..Default::default()
    };
    let opened = open(app, "video", {
        let stored = stored.clone();
        move |method, _| {
            is::<channel_rpc::List>(method).then(|| {
                Reply::value(&video::VideoChannelListResponse {
                    channels: vec![video::VideoChannel {
                        id: 5,
                        owner: Some(Owner::Local(Local {
                            network_key: network_key(1),
                            ..Default::default()
                        })),
                        directory_listing_snippet: Some(stored.clone()),
                        ..Default::default()
                    }],
                })
            })
        }
    });
    go(&opened, &["Channels"]);
    let page = at(&opened, "Channels");
    // The key is copied, not shown.
    assert_eq!(
        row(&page, "tester").subtitle().as_deref(),
        Some("Old\nrtmp://127.0.0.1:1935/live")
    );
    go(&opened, &["tester"]);
    let page = at(&opened, "Channel");
    entry(&page, "Title").set_text("New");
    let description = text_area(&page);
    description.insert(&mut description.end_iter(), "\nthree");
    click(&page, "Save");
    let saved = opened.once::<channel_rpc::Update>();
    assert_eq!(saved.network_key, network_key(1));
    assert_eq!(
        saved.directory_listing_snippet.unwrap(),
        ListingSnippet {
            title: "New".into(),
            description: "one\ntwo\nthree".into(),
            ..stored
        }
    );
    opened.window.destroy();
}

fn settings_keep_an_emotes_rest(app: &adw::Application) {
    let image = |scale: chat::EmoteScale| chat::EmoteImage {
        data: std::fs::read(emote_file("PEPE")).unwrap(),
        file_type: chat::EmoteFileType::FileTypePng.into(),
        height: 64,
        width: 64,
        scale: scale.into(),
    };
    let effect = |e| chat::EmoteEffect { effect: Some(e) };
    let stored = chat::Emote {
        id: 1,
        server_id: 1,
        name: "PEPE".into(),
        images: vec![
            image(chat::EmoteScale::EmoteScale4x),
            image(chat::EmoteScale::EmoteScale1x),
        ],
        effects: vec![
            effect(Effect::SpriteAnimation(SpriteAnimation {
                frame_count: 2_000,
                duration_ms: 900_000,
                iteration_count: 0,
                ..Default::default()
            })),
            effect(Effect::CustomCss(CustomCss {
                style_sheet: Some(chat::StyleSheet {
                    scss: ".e { user-select: none }".into(),
                    css: ".e{-webkit-user-select:none;user-select:none}".into(),
                    assets: Vec::new(),
                }),
                extra_wrap_count: 12,
                wrap_adjacent: true,
            })),
        ],
        labels: vec!["a, b".into()],
        enable: true,
        ..Default::default()
    };
    let opened = open(app, "chat", {
        let stored = stored.clone();
        move |method, _| {
            is::<chat_rpc::GetEmote>(method).then(|| {
                Reply::value(&chat::GetEmoteResponse {
                    emote: Some(stored.clone()),
                })
            })
        }
    });
    go(&opened, &["test", "Emotes", "PEPE"]);
    let page = at(&opened, "Emote");
    let name = entry(&page, "Name");
    until("it loads", || (name.text() == "PEPE").then_some(()));
    name.set_text("Pepe");
    click(&page, "Save");
    let saved = opened.once::<chat_rpc::UpdateEmote>();
    let saved = chat::Emote {
        id: saved.id,
        server_id: saved.server_id,
        name: saved.name,
        images: saved.images,
        effects: saved.effects,
        contributor: saved.contributor,
        labels: saved.labels,
        enable: saved.enable,
    };
    assert_eq!(
        saved,
        chat::Emote {
            name: "Pepe".into(),
            ..stored
        }
    );
    opened.window.destroy();
}

fn settings_keep_a_tags_color(app: &adw::Application) {
    let opened = open(app, "chat", |method, _| {
        is::<chat_rpc::ListTags>(method).then(|| {
            Reply::value(&chat::ListTagsResponse {
                tags: vec![chat::Tag {
                    id: 4,
                    name: "nsfl".into(),
                    color: "oklch(60% 0.2 30)".into(),
                    ..Default::default()
                }],
            })
        })
    });
    go(&opened, &["test", "Tags", "nsfl"]);
    let page = at(&opened, "Tag");
    switch(&page, "Sensitive").set_active(true);
    click(&page, "Save");
    let saved = opened.once::<chat_rpc::UpdateTag>();
    assert_eq!(saved.color, "oklch(60% 0.2 30)");
    assert!(saved.sensitive);
    opened.window.destroy();
}

fn settings_style_modifiers(app: &adw::Application) {
    let opened = open(app, "chat", |_, _| None);
    go(&opened, &["test", "Modifiers"]);
    let page = at(&opened, "Modifiers");
    get::<gtk::Button>(&page, "create", |b| {
        b.tooltip_text().as_deref() == Some("Create modifier")
    })
    .emit_clicked();
    let page = at(&opened, "Create Modifier");
    entry(&page, "Name").set_text("tiny");
    spin(&page, "Extra wrappers").set_value(11.0);
    let scss = text_area(&page);
    scss.set_text(".this { width: $nope; }");
    follow(&page, "Add Asset");
    click(&page, "Save");
    wait_for(&page, "Line 1: Undefined variable.");
    for text in [
        "More than 10 slow the chat down",
        "Enter the asset's name",
        "Pick a picture",
    ] {
        assert!(says(&page, text), "{text}");
    }
    spin(&page, "Extra wrappers").set_value(2.0);
    scss.set_text("$w: 4px;\n.this { &::after { width: $w * 2; } }");
    entry(&page, "Asset name").set_text("spark");
    let picture = row(&page, "Picture");
    drop_on(&picture, &[emote_file("PEPE")]);
    until("the picture is taken", || {
        (!says(&page, "Pick a picture")).then_some(())
    });
    click(&page, "Save");
    let made = opened.once::<chat_rpc::CreateModifier>();
    assert_eq!(made.extra_wrap_count, 2);
    let style = made.style_sheet.unwrap();
    assert!(style.scss.starts_with("$w: 4px;"));
    assert!(style.css.contains(".this::after"), "{}", style.css);
    assert!(style.css.contains("width: 8px"), "{}", style.css);
    assert_eq!(style.assets.len(), 1);
    assert_eq!(style.assets[0].name, "spark");
    let image = style.assets[0].image.as_ref().unwrap();
    assert_eq!(image.r#type(), ImageType::Png);
    assert!(image.width > 0 && image.height > 0);
    opened.window.destroy();
}

/// The titles of the rows of emotes that show.
fn listed(page: &adw::NavigationPage) -> Vec<String> {
    let mut found = Vec::new();
    for e in fixtures::assets().emotes {
        if find::<adw::ActionRow>(page, &|r| r.is_mapped() && r.title() == e.name).is_some() {
            found.push(e.name);
        }
    }
    found
}

fn settings_find_and_pick_emotes(app: &adw::Application) {
    let gone = Rc::new(Cell::new(0));
    let opened = open(app, "chat", {
        let gone = gone.clone();
        move |method, req| {
            if is::<chat_rpc::DeleteEmote>(method) {
                gone.set(chat::DeleteEmoteRequest::decode(req).unwrap().id);
            }
            is::<chat_rpc::ListEmotes>(method).then(|| {
                let mut emotes = fixtures::assets().emotes;
                emotes.retain(|e| e.id != gone.get());
                Reply::value(&chat::ListEmotesResponse { emotes })
            })
        }
    });
    go(&opened, &["test", "Emotes"]);
    let page = at(&opened, "Emotes");
    row(&page, "PEPE");
    // Pictures come one at a time.
    until("the pictures", || {
        (opened.sent::<chat_rpc::GetEmote>().len() == 16).then_some(())
    });
    assert!(!button(&page, "Disable").is_sensitive());
    // By label.
    let search = get::<gtk::SearchEntry>(&page, "search", |_| true);
    search.set_text("anim");
    let animated = ["NODDERS", "PeepoRun", "TANTIES"];
    until("it filters", || (listed(&page) == animated).then_some(()));
    get::<gtk::CheckButton>(&page, "all", |c| c.label().as_deref() == Some("Select all"))
        .set_active(true);
    until("three", || find_check(&page, "3 selected"));
    let row = row(&page, "TANTIES");
    get::<gtk::Button>(&row, "delete", |b| {
        b.tooltip_text().as_deref() == Some("Delete TANTIES")
    })
    .emit_clicked();
    let ask = get::<adw::AlertDialog>(&opened.window, "asks", |_| true);
    get::<gtk::Button>(&ask, "Delete", |b| b.label().as_deref() == Some("Delete")).emit_clicked();
    until("it goes", || (listed(&page) == animated[..2]).then_some(()));
    assert_eq!(search.text(), "anim");
    until("two", || find_check(&page, "2 selected"));
    click(&page, "Disable");
    let sent = opened.once::<chat_rpc::UpdateEmotes>();
    assert_eq!((sent.ids, sent.enable), (vec![14, 15], Some(false)));
    opened.window.destroy();
}

fn picture_of(page: &adw::NavigationPage, title: &str) -> Option<EmotePicture> {
    let row = find::<adw::ActionRow>(page, &|r| r.title() == title)?;
    find::<EmotePicture>(&row, &|_| true)
}

fn settings_play_emotes_in_view(app: &adw::Application) {
    let of = fixtures::assets().emotes;
    let of: Vec<_> = of.into_iter().filter(|e| !e.effects.is_empty()).collect();
    let emotes = (0..120).zip(of.into_iter().cycle());
    let emotes: Vec<chat::Emote> = emotes
        .map(|(id, e)| chat::Emote {
            id,
            name: format!("Emote{id:03}"),
            ..e
        })
        .collect();
    let opened = open(app, "chat", move |method, req| {
        if is::<chat_rpc::GetEmote>(method) {
            let id = chat::GetEmoteRequest::decode(req).unwrap().id;
            let emote = emotes.iter().find(|e| e.id == id).cloned();
            return Some(Reply::value(&chat::GetEmoteResponse { emote }));
        }
        is::<chat_rpc::ListEmotes>(method).then(|| {
            Reply::value(&chat::ListEmotesResponse {
                emotes: emotes.clone(),
            })
        })
    });
    go(&opened, &["test", "Emotes"]);
    let page = at(&opened, "Emotes");
    let last = until("the pictures", || picture_of(&page, "Emote119"));
    let first = picture_of(&page, "Emote000").unwrap();
    until("the first is drawn", || first.is_drawn().then_some(()));
    let theater = first.theater().unwrap();
    let lines = theater.lines();
    assert!((5..40).contains(&lines), "{lines} on the stage");
    assert!(!last.is_drawn());

    let scroll = find::<gtk::ScrolledWindow>(&page, &|s| s.is_mapped()).unwrap();
    let at = scroll.vadjustment();
    at.set_value(at.upper());
    until("the last is drawn", || last.is_drawn().then_some(()));
    assert!(!first.is_drawn());

    let moves = || {
        settle(300);
        let frames = theater.frames();
        [300, 700].into_iter().any(|ms| {
            settle(ms);
            theater.frames() - frames > 2
        })
    };
    assert!(moves());
    let reduced = gio::Settings::new("org.gnome.desktop.a11y.interface");
    reduced.set_string("reduced-motion", "reduce").unwrap();
    let stopped = !moves();
    reduced.reset("reduced-motion");
    assert!(stopped, "it follows the desktop while it shows");
    assert!(moves());
    opened.window.destroy();
}

fn settings_show_a_renamed_emote(app: &adw::Application) {
    let of = |id, name: &str, file: &str| chat::Emote {
        id,
        name: name.into(),
        images: vec![chat::EmoteImage {
            data: std::fs::read(emote_file(file)).unwrap(),
            file_type: chat::EmoteFileType::FileTypePng.into(),
            scale: chat::EmoteScale::EmoteScale4x.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let emotes = Rc::new(RefCell::new(vec![
        of(1, "Early", "PEPE"),
        of(2, "New", "RedCard"),
        of(3, "Other", "PEPE"),
    ]));
    let opened = open(app, "chat", {
        let emotes = emotes.clone();
        move |method, req| {
            let emotes = emotes.borrow();
            if is::<chat_rpc::GetEmote>(method) {
                let id = chat::GetEmoteRequest::decode(req).unwrap().id;
                let emote = emotes.iter().find(|e| e.id == id).cloned();
                return Some(Reply::value(&chat::GetEmoteResponse { emote }));
            }
            is::<chat_rpc::ListEmotes>(method).then(|| {
                Reply::value(&chat::ListEmotesResponse {
                    emotes: emotes.clone(),
                })
            })
        }
    });
    go(&opened, &["test", "Emotes"]);
    let page = at(&opened, "Emotes");
    let width = |title: &str| {
        let picture = until("its picture", || picture_of(&page, title));
        picture.measure(gtk::Orientation::Horizontal, -1).1
    };
    let (old, new) = (width("Early"), width("New"));
    assert_ne!(old, new);
    // The second goes and the first takes its name, on another device.
    emotes.replace(vec![of(1, "New", "PEPE"), of(3, "Other", "PEPE")]);
    follow(&page, "Other");
    at(&opened, "Emote");
    view(&opened).pop();
    until("the list loads again", || {
        find::<adw::ActionRow>(&page, &|r| r.title() == "Early")
            .is_none()
            .then_some(())
    });
    settle(500);
    assert_eq!(width("New"), old);
    opened.window.destroy();
}

fn find_check(page: &adw::NavigationPage, label: &str) -> Option<gtk::CheckButton> {
    find::<gtk::CheckButton>(page, &|c| c.label().as_deref() == Some(label))
}

fn settings_make_several_emotes(app: &adw::Application) {
    let opened = open(app, "chat", |method, req| {
        let fails = is::<chat_rpc::CreateEmote>(method)
            && chat::CreateEmoteRequest::decode(req).unwrap().name == "Bad";
        fails.then(|| Reply::Error(ApiError::new("too many emotes")))
    });
    go(&opened, &["test", "Emotes", "Create Several Emotes"]);
    let page = at(&opened, "Create Several Emotes");
    click(&page, "Create Emotes");
    wait_for(&page, "Add a picture first");
    entry(&page, "Labels").set_text("new, cats");
    drop_on(
        &row(&page, "Add Pictures"),
        &[emote_file("PEPE"), emote_file("ComfyCat")],
    );
    let second = until("both are staged", || {
        find::<adw::EntryRow>(&page, &|r| r.text() == "ComfyCat")
    });
    second.set_text("Bad");
    click(&page, "Create Emotes");
    wait_for(&page, "Too many emotes");
    // The one that was made isn't made again.
    assert!(find::<adw::EntryRow>(&page, &|r| r.text() == "PEPE").is_none());
    second.set_text("Good");
    click(&page, "Create Emotes");
    at(&opened, "Emotes");
    let made = opened.sent::<chat_rpc::CreateEmote>();
    let names: Vec<_> = made.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["PEPE", "Bad", "Good"]);
    for e in &made {
        assert_eq!(e.labels, ["new", "cats"]);
        assert!(e.enable);
        assert_eq!(e.images[0].file_type(), chat::EmoteFileType::FileTypePng);
        assert!(e.images[0].height > 0);
    }
    opened.window.destroy();
}

fn settings_suggest_labels(app: &adw::Application) {
    let opened = open(app, "chat", |method, _| {
        is::<chat_rpc::ListEmoteLabels>(method).then(|| {
            let mut labels: Vec<_> = (0..4).map(|i| format!("a long label {i}")).collect();
            labels.extend(["animated", "cute", "static"].map(Into::into));
            Reply::value(&chat::ListEmoteLabelsResponse { labels })
        })
    });
    opened.window.set_default_size(480, 900);
    go(&opened, &["test", "Emotes", "Create Emote"]);
    // Narrow settings are a navigation of their own around the pages.
    let page = opened.window.clone();
    let long = get::<gtk::Label>(&page, "a label", |l| l.label() == "a long label 3");
    assert!(long.width() > 60, "it can be read: {}", long.width());
    let labels = entry(&page, "Labels");
    labels.set_text("mine, cu");
    let add = |word: &str| {
        let tip = format!("Add {word}");
        find::<gtk::Button>(&page, &|b| {
            b.is_visible() && b.tooltip_text().as_deref() == Some(tip.as_str())
        })
    };
    assert!(add("animated").is_none());
    add("cute").unwrap().emit_clicked();
    assert_eq!(labels.text(), "mine, cute, ");
    assert!(add("cute").is_none());
    add("static").unwrap();
    // The modifiers' names.
    add("spin").unwrap().emit_clicked();
    assert_eq!(entry(&page, "Default modifiers").text(), "spin, ");
    opened.window.destroy();
}

fn settings_take_dropped_pictures(app: &adw::Application) {
    let config = network::ServerConfig::default();
    let opened = open(app, "networks", move |method, _| {
        is::<network_rpc::Get>(method).then(|| own_network(config.clone()))
    });
    go(&opened, &["Test Network", "Icon"]);
    let page = at(&opened, "Network Icon");
    let icon = row(&page, "Icon");
    drop_on(&icon, &[temp("notes.png", b"not a picture")]);
    wait_for(&page, "That file isn't a picture");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="red"/></svg>"#;
    let avif = strims_linux::ui::landing::from_base64(AVIF).unwrap();
    drop_on(&icon, &[temp("icon.avif", &avif)]);
    until("the AVIF is taken", || {
        button(&page, "Save").is_sensitive().then_some(())
    });
    let preview = find::<gtk::Image>(&icon, &|i| i.is_mapped()).unwrap();
    let wide = || preview.paintable().map(|p| p.intrinsic_width());
    assert_eq!(wide(), Some(16));
    drop_on(&icon, &[temp("icon.svg", svg)]);
    until("the SVG is taken", || (wide() == Some(40)).then_some(()));
    assert!(!says(&page, "That file isn't a picture"));
    click(&page, "Save");
    let saved = opened.once::<network_rpc::UpdateServerConfig>();
    assert_eq!(
        saved.server_config.unwrap().icon,
        Some(Image {
            r#type: ImageType::Svg.into(),
            width: 40,
            height: 30,
            data: svg.to_vec(),
        })
    );
    opened.window.destroy();
}

fn settings_release_free_names(app: &adw::Application) {
    let opened = open(app, "networks", |method, _| {
        let name = |id, alias: &str, peer_key: &[u8], reserved_until| network::AliasReservation {
            id,
            alias: alias.into(),
            peer_key: peer_key.to_vec(),
            reserved_until,
            ..Default::default()
        };
        is::<network_rpc::ListAliasReservations>(method).then(|| {
            Reply::value(&network::ListAliasReservationsResponse {
                alias_reservations: vec![
                    name(1, "widdlez", &[1; 32], i64::MAX / 1_000_000_000),
                    // In 2100.
                    name(2, "old_name", &[], 4_102_444_800),
                    name(3, "nobody", &[], 0),
                ],
            })
        })
    });
    go(&opened, &["Test Network", "Reserved Names"]);
    let page = at(&opened, "Reserved Names");
    let state = |name: &str| {
        let row = row(&page, name);
        let menu = find::<gtk::MenuButton>(&row, &|_| true);
        (row.subtitle().unwrap().to_string(), menu)
    };
    let (active, menu) = state("widdlez");
    assert_eq!((active.as_str(), menu.is_some()), ("Active", false));
    let (kept, menu) = state("old_name");
    assert!(kept.starts_with("On cooldown until"), "{kept}");
    menu.unwrap().activate_action("row.a0", None).unwrap();
    let sent = opened.once::<network_rpc::ResetAliasReservationCooldown>();
    assert_eq!(sent.id, 2);
    let (free, menu) = state("nobody");
    assert_eq!((free.as_str(), menu.is_some()), ("Free", false));
    opened.window.destroy();
}

fn settings_show_a_pairing_token(app: &adw::Application) {
    let opened = open(app, "profile", |_, _| None);
    go(&opened, &["Pairing Token"]);
    let page = at(&opened, "Pairing Token");
    let code = get::<gtk::Picture>(&page, "the code", |_| true);
    let side = code.paintable().unwrap().intrinsic_width();
    assert!(side > 100, "{side}");
    let text = get::<gtk::TextView>(&page, "the token", |_| true).buffer();
    let token = text.text(&text.start_iter(), &text.end_iter(), true);
    let token = strims_linux::ui::landing::from_base64(&token).unwrap();
    let token = strims_proto::auth::v1::PairingToken::decode(token.as_slice()).unwrap();
    assert_eq!(token.networks[0].alias, "slug");
    opened.window.destroy();
}

fn settings_refresh_mock_streams(app: &adw::Application) {
    let segments = Rc::new(Cell::new(0));
    let opened = open(app, "debug", {
        let segments = segments.clone();
        move |method, _| {
            is::<debug::debug_methods::ListMockStreams>(method).then(|| {
                segments.set(segments.get() + 1);
                Reply::value(&debug::ListMockStreamsResponse {
                    mock_streams: vec![debug::MockStream {
                        id: 1,
                        network_key: network_key(1),
                        bitrate_kbps: 6_000,
                        segments: segments.get(),
                        ..Default::default()
                    }],
                })
            })
        }
    });
    let page = at(&opened, "Debug");
    let row = row(&page, "Test Network · 6000 kbps");
    until("it reads the list again", || {
        row.subtitle()
            .unwrap()
            .contains("· 3 segments")
            .then_some(())
    });
    assert!(row.is_mapped(), "the row stays");
    opened.window.destroy();
}

fn settings_list_what_rows_do(app: &adw::Application) {
    let opened = open(app, "networks", |_, _| None);
    let page = at(&opened, "Networks");
    let network = row(&page, "Strims");
    let menu = find::<gtk::MenuButton>(&network, &|_| true).unwrap();
    menu.activate_action("row.a0", None).unwrap();
    at(&opened, "Create Invite");
    let view = find::<adw::NavigationView>(&opened.window, &|v| v.is_mapped()).unwrap();
    view.pop();
    let page = at(&opened, "Networks");
    let menu = find::<gtk::MenuButton>(&row(&page, "Strims"), &|_| true).unwrap();
    menu.activate_action("row.a1", None).unwrap();
    at(&opened, "Publish Network");
    opened.window.destroy();

    let opened = open(app, "autoseed", |_, _| None);
    let page = at(&opened, "Autoseed");
    let id = row(&page, "Kyoto").subtitle().unwrap();
    assert_eq!(id.len(), 52, "a swarm's ID in base32: {id}");
    opened.window.destroy();
}

fn settings_let_their_pages_go(app: &adw::Application) {
    let ways: &[(&str, &[&str])] = &[
        ("profile", &["Pairing Token"]),
        ("networks", &["Test Network", "Directory"]),
        ("networks", &["Test Network", "Icon"]),
        ("networks", &["Create Network"]),
        ("bootstraps", &["Add Bootstrap"]),
        ("chat", &["test", "Name and Network"]),
        ("chat", &["test", "Emotes", "NODDERS"]),
        ("chat", &["test", "Emotes", "Create Several Emotes"]),
        ("chat", &["test", "Modifiers", "spin"]),
        ("chat", &["test", "Tags", "nsfw"]),
        ("video", &["Channels", "Create Channel"]),
        ("autoseed", &["Kyoto"]),
        ("vnic", &[]),
        ("debug", &["Start Mock Stream"]),
    ];
    for (section, rows) in ways {
        let opened = open(app, section, |_, _| None);
        go(&opened, rows);
        let view = find::<adw::NavigationView>(&opened.window, &|v| v.is_mapped()).unwrap();
        let pages: Vec<_> = view
            .navigation_stack()
            .iter::<glib::Object>()
            .flatten()
            .filter_map(|p| p.downcast::<adw::NavigationPage>().ok())
            .map(|p| (p.title(), p.downgrade()))
            .collect();
        assert_eq!(pages.len(), rows.len() + 1, "{rows:?}");
        drop(view);
        find::<adw::Dialog>(&opened.window, &|_| true)
            .unwrap()
            .force_close();
        settle(600);
        for (title, page) in pages {
            assert!(page.upgrade().is_none(), "{title} of {section} is held");
        }
        opened.window.destroy();
    }
}

/// The navigation that shows.
fn view(opened: &Opened) -> adw::NavigationView {
    find::<adw::NavigationView>(&opened.window, &|v| v.is_mapped()).unwrap()
}

/// What runs once, inside a call.
type During = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

fn run(during: &During) {
    let f = during.borrow_mut().take();
    if let Some(f) = f {
        f();
    }
}

fn settings_keep_a_rooms_css(app: &adw::Application) {
    let css = Rc::new(RefCell::new(String::from("old")));
    let opened = open(app, "chat", {
        let css = css.clone();
        move |method, _| {
            is::<chat_rpc::GetServer>(method).then(|| {
                Reply::value(&chat::GetServerResponse {
                    server: Some(chat::Server {
                        id: 1,
                        network_key: network_key(2),
                        room: Some(chat::Room {
                            name: "renamed".into(),
                            css: css.borrow().clone(),
                        }),
                        ..Default::default()
                    }),
                })
            })
        }
    });
    // The list has the name it had before.
    go(&opened, &["test", "Name and Network"]);
    let page = at(&opened, "Chat Server");
    let name = entry(&page, "Name");
    until("it loads", || (name.text() == "renamed").then_some(()));
    name.set_text("lounge");
    css.replace("new".into());
    click(&page, "Save");
    let saved = opened.once::<chat_rpc::UpdateServer>();
    assert_eq!(saved.network_key, network_key(2));
    let room = saved.room.unwrap();
    assert_eq!((room.name.as_str(), room.css.as_str()), ("lounge", "new"));
    opened.window.destroy();
}

fn settings_keep_css_without_scss(app: &adw::Application) {
    let effects = vec![chat::EmoteEffect {
        effect: Some(Effect::CustomCss(CustomCss {
            style_sheet: Some(chat::StyleSheet {
                css: ".this { color: red; }".into(),
                ..Default::default()
            }),
            ..Default::default()
        })),
    }];
    let opened = open(app, "chat", {
        let effects = effects.clone();
        move |method, req| {
            is::<chat_rpc::GetEmote>(method).then(|| {
                let Reply::Values(values) = fixtures::reply(World::Full, method, req) else {
                    panic!("the fixture has the emote");
                };
                let mut res = chat::GetEmoteResponse::decode(values[0].as_slice()).unwrap();
                res.emote.as_mut().unwrap().effects = effects.clone();
                Reply::value(&res)
            })
        }
    });
    go(&opened, &["test", "Emotes", "PEPE"]);
    let page = at(&opened, "Emote");
    let name = entry(&page, "Name");
    until("it loads", || (name.text() == "PEPE").then_some(()));
    name.set_text("Pepe");
    click(&page, "Save");
    assert_eq!(opened.once::<chat_rpc::UpdateEmote>().effects, effects);
    opened.window.destroy();
}

fn settings_stay_where_the_user_went(app: &adw::Application) {
    let during = During::default();
    let opened = open(app, "chat", {
        let during = during.clone();
        move |method, _| {
            if is::<chat_rpc::UpdateTag>(method) {
                run(&during);
            }
            None
        }
    });
    go(&opened, &["test", "Tags", "nsfw"]);
    let page = at(&opened, "Tag");
    entry(&page, "Name").set_text("nsfl");
    let view = view(&opened);
    during.replace(Some(Box::new({
        let view = view.clone();
        move || {
            view.pop();
        }
    })));
    click(&page, "Save");
    opened.once::<chat_rpc::UpdateTag>();
    settle(600);
    assert_eq!(view.visible_page().unwrap().title(), "Tags");
    opened.window.destroy();
}

fn settings_keep_a_name_typed_while_saving(app: &adw::Application) {
    let during = During::default();
    let opened = open(app, "networks", {
        let during = during.clone();
        move |method, _| {
            if is::<network_rpc::UpdateAlias>(method) {
                run(&during);
            }
            is::<network_rpc::Get>(method).then(|| own_network(network::ServerConfig::default()))
        }
    });
    go(&opened, &["Test Network"]);
    let page = at(&opened, "Unknown");
    let alias = entry(&page, "Your name on it");
    alias.set_text("first");
    during.replace(Some(Box::new({
        let alias = alias.clone();
        move || alias.set_text("second")
    })));
    alias.emit_by_name::<()>("apply", &[]);
    assert_eq!(opened.once::<network_rpc::UpdateAlias>().alias, "first");
    // Coming back loads what is stored.
    go(&opened, &["Icon"]);
    view(&opened).pop();
    settle(600);
    assert_eq!(alias.text(), "second");
    opened.window.destroy();
}

fn settings_skip_emotes_removed_while_making(app: &adw::Application) {
    let during = During::default();
    let opened = open(app, "chat", {
        let during = during.clone();
        move |method, _| {
            if is::<chat_rpc::CreateEmote>(method) {
                run(&during);
            }
            None
        }
    });
    go(&opened, &["test", "Emotes", "Create Several Emotes"]);
    let page = at(&opened, "Create Several Emotes");
    drop_on(
        &row(&page, "Add Pictures"),
        &[emote_file("PEPE"), emote_file("ComfyCat")],
    );
    let second = until("both are staged", || {
        find::<adw::EntryRow>(&page, &|r| r.text() == "ComfyCat")
    });
    let remove = get::<gtk::Button>(&second, "remove", |b| {
        b.tooltip_text().as_deref() == Some("Remove emote")
    });
    during.replace(Some(Box::new(move || remove.emit_clicked())));
    click(&page, "Create Emotes");
    at(&opened, "Emotes");
    let made = opened.sent::<chat_rpc::CreateEmote>();
    let names: Vec<_> = made.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["PEPE"]);
    opened.window.destroy();
}

fn focus(opened: &Opened) -> Option<gtk::Widget> {
    gtk::prelude::GtkWindowExt::focus(&opened.window)
}

fn settings_keep_the_place_in_a_list(app: &adw::Application) {
    let opened = open(app, "chat", |method, _| {
        is::<chat_rpc::ListEmotes>(method).then(|| {
            let emotes = (0..200).map(|id| chat::Emote {
                id,
                name: format!("Emote{id:03}"),
                ..Default::default()
            });
            Reply::value(&chat::ListEmotesResponse {
                emotes: emotes.collect(),
            })
        })
    });
    go(&opened, &["test", "Emotes"]);
    let page = at(&opened, "Emotes");
    let title = "Emote150";
    let old = row(&page, title);
    old.grab_focus();
    settle(300);
    let scroll = find::<gtk::ScrolledWindow>(&page, &|s| s.is_mapped()).unwrap();
    let top = scroll.vadjustment().value();
    assert!(top > 1000.0, "{top}");
    follow(&page, title);
    at(&opened, "Emote");
    view(&opened).pop();
    let new = until("the list loads again", || {
        find::<adw::ActionRow>(&page, &|r| r.title() == title && *r != old)
    });
    settle(600);
    assert_eq!(scroll.vadjustment().value(), top);
    assert_eq!(focus(&opened), Some(new.upcast()));
    opened.window.destroy();
}

fn settings_give_the_focus_back(app: &adw::Application) {
    let broken = Rc::new(Cell::new(true));
    let opened = open(app, "vnic", {
        let broken = broken.clone();
        move |method, _| {
            (broken.get() && method.ends_with("SetConfig"))
                .then(|| Reply::Error(ApiError::new("no coffee")))
        }
    });
    let page = at(&opened, "Connections");
    let peers = spin(&page, "Most peers");
    peers.set_value(3.0);
    let save = button(&page, "Save");
    save.grab_focus();
    save.emit_clicked();
    wait_for(&page, "No coffee");
    settle(100);
    assert_eq!(focus(&opened), Some(save.clone().upcast()));
    // Once it is saved there is nothing to press.
    broken.set(false);
    save.emit_clicked();
    until("it is saved", || (!save.is_sensitive()).then_some(()));
    settle(300);
    assert!(!says(&page, "No coffee"));
    assert!(focus(&opened).unwrap().is_ancestor(&peers));
    opened.window.destroy();
}

fn settings_say_a_save_failed_after_they_close(app: &adw::Application) {
    let during = During::default();
    let opened = open(app, "vnic", {
        let during = during.clone();
        move |method, _| {
            method.ends_with("SetConfig").then(|| {
                run(&during);
                Reply::Error(ApiError::new("no coffee"))
            })
        }
    });
    let page = at(&opened, "Connections");
    spin(&page, "Most peers").set_value(3.0);
    let dialog = find::<adw::Dialog>(&opened.window, &|_| true).unwrap();
    during.replace(Some(Box::new(move || dialog.force_close())));
    click(&page, "Save");
    until("a toast", || {
        find::<gtk::Label>(&opened.window, &|l| {
            l.is_mapped() && l.label().starts_with("Couldn't save your changes: ")
        })
    });
    opened.window.destroy();
}

fn settings_drop_what_still_loads(app: &adw::Application) {
    let opened = open(app, "chat", |method, _| {
        is::<chat_rpc::GetEmote>(method).then_some(Reply::Pending)
    });
    go(&opened, &["test", "Emotes", "PEPE"]);
    let page = at(&opened, "Emote");
    let text = find::<gtk::TextView>(&page, &|t| t.is_mapped())
        .unwrap()
        .downgrade();
    drop(page);
    find::<adw::Dialog>(&opened.window, &|_| true)
        .unwrap()
        .force_close();
    settle(600);
    assert!(text.upgrade().is_none(), "its rows are held");
    opened.window.destroy();
}
