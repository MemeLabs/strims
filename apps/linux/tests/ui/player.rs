// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use gst::prelude::PluginFeatureExtManual as _;
use prost::Message as _;
use strims_base::time::Time;
use strims_chunkstream::chunked::{ChunkedRecordDecoder, Item};
use strims_linux::api::{ApiError, Reply};
use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, World, answer};
use strims_linux::ui::player::site::stand_in;
use strims_linux::ui::shell::Shell;
use strims_linux::ui::{Ctx, Go};
use strims_proto::network::v1::directory::{
    FrontendJoinRequest, FrontendPublishRequest, FrontendPublishResponse, FrontendUnpublishRequest,
    ListingRendition, NetworkListingsItem,
};
use strims_proto::video::v1::egress_open_stream_response::{Body, Data, Error};
use strims_proto::video::v1::{EgressOpenStreamRequest, EgressOpenStreamResponse};
use strims_video::text::CueKind;
use strims_video::units::MAX_RECORD_LEN;
use strims_video::{FlvSource, Muxer, SourceEvent, UnitWriter};
use webkit::prelude::*;

use super::*;

pub const TESTS: &[Test] = &[
    ("player_publishes_embeds", player_publishes_embeds),
    (
        "player_plays_an_embed_the_directory_refuses",
        player_plays_an_embed_the_directory_refuses,
    ),
    (
        "player_keeps_an_embed_reopened_at_once",
        player_keeps_an_embed_reopened_at_once,
    ),
    ("player_tries_again", player_tries_again),
    (
        "player_mini_buttons_take_their_clicks",
        player_mini_buttons_take_their_clicks,
    ),
    ("player_is_light_on_black", player_is_light_on_black),
    ("player_fits_a_narrow_window", player_fits_a_narrow_window),
    ("player_keeps_sites_in", player_keeps_sites_in),
    (
        "player_shows_a_site_that_fails",
        player_shows_a_site_that_fails,
    ),
    (
        "player_plays_captions_and_stalls",
        player_plays_captions_and_stalls,
    ),
    (
        "player_falls_back_to_a_rendition",
        player_falls_back_to_a_rendition,
    ),
    (
        "player_leaves_an_open_menu_alone",
        player_leaves_an_open_menu_alone,
    ),
    ("player_volume_and_height", player_volume_and_height),
    (
        "player_controls_wait_for_the_pointer",
        player_controls_wait_for_the_pointer,
    ),
    ("player_follows_the_window", player_follows_the_window),
    (
        "player_offers_less_when_small",
        player_offers_less_when_small,
    ),
    ("player_floats", player_floats),
    ("player_goes_with_its_window", player_goes_with_its_window),
    (
        "player_says_what_it_cant_decode",
        player_says_what_it_cant_decode,
    ),
    (
        "player_leaves_a_site_full_screen",
        player_leaves_a_site_full_screen,
    ),
];

const PAGE: &str = "<!doctype html><title>stand-in</title><body>playing";
const DIRECTORY: &str = "strims.network.v1.directory.DirectoryFrontend.";
const OPEN: &str = "strims.video.v1.Egress.OpenStream";

type Calls = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

struct View {
    window: adw::ApplicationWindow,
    ctx: Ctx,
    shell: Shell,
    calls: Calls,
}

impl Drop for View {
    fn drop(&mut self) {
        self.shell.close();
        self.window.destroy();
        pump();
    }
}

impl View {
    /// A session whose streams answer as `streams` says for their swarm.
    fn new(app: &adw::Application, streams: impl Fn(&str) -> Reply + 'static) -> View {
        let published = || Reply::value(&FrontendPublishResponse { id: 10 });
        View::publishing(app, streams, published)
    }

    fn publishing(
        app: &adw::Application,
        streams: impl Fn(&str) -> Reply + 'static,
        published: impl Fn() -> Reply + 'static,
    ) -> View {
        let calls = Calls::default();
        let api = Api::mock({
            let calls = calls.clone();
            move |method, req| {
                calls.borrow_mut().push((method.into(), req.to_vec()));
                match method.strip_prefix(DIRECTORY) {
                    Some("Publish") => published(),
                    _ if method == OPEN => {
                        streams(&EgressOpenStreamRequest::decode(req).unwrap().swarm_uri)
                    }
                    _ => answer(World::Full, method),
                }
            }
        });
        let toasts = adw::ToastOverlay::new();
        let prefs = Store::new(Prefs::default());
        let ctx = Ctx::new(
            api,
            "slug".into(),
            fixtures::OWN_KEY.to_vec(),
            prefs,
            &toasts,
        );
        let shell = Shell::new(&ctx);
        toasts.set_child(Some(shell.widget()));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(1200)
            .default_height(800)
            .content(&toasts)
            .build();
        window.present();
        until("the window shows", || window.is_mapped().then_some(()));
        View {
            window,
            ctx,
            shell,
            calls,
        }
    }

    fn watch(&self, item: usize) {
        self.ctx.go(Go::Watch {
            network_key: fixtures::network_key(1),
            listing: fixtures::items()[item].listing.clone().unwrap(),
        });
    }

    /// The requests of the calls to a method of the directory.
    fn calls(&self, method: &str) -> Vec<Vec<u8>> {
        let name = format!("{DIRECTORY}{method}");
        let calls = self.calls.borrow();
        let of = calls.iter().filter(|(m, _)| *m == name);
        of.map(|(_, req)| req.clone()).collect()
    }

    fn opened(&self) -> Vec<String> {
        let calls = self.calls.borrow();
        let of = calls.iter().filter(|(m, _)| m == OPEN);
        of.map(|(_, r)| EgressOpenStreamRequest::decode(&r[..]).unwrap().swarm_uri)
            .collect()
    }

    fn button(&self, tip: &str) -> gtk::Button {
        find::<gtk::Button>(&self.window, &|b| {
            b.tooltip_text().is_some_and(|t| t.starts_with(tip))
        })
        .unwrap_or_else(|| panic!("no button {tip}"))
    }

    fn has(&self, tip: &str) -> bool {
        find::<gtk::Widget>(&self.window, &|b| {
            b.is_mapped() && b.tooltip_text().is_some_and(|t| t.starts_with(tip))
        })
        .is_some()
    }

    fn controls(&self) -> gtk::Box {
        find::<gtk::Box>(&self.window, &|b| b.has_css_class("controls")).unwrap()
    }

    fn label(&self, class: &str) -> gtk::Label {
        let stage = self.controls().parent().unwrap();
        find::<gtk::Label>(&stage, &|l| l.has_css_class(class)).unwrap()
    }

    fn stat(&self, name: &str) -> String {
        let stats = self.shell.player().stats();
        let row = stats.into_iter().find(|(n, _)| n == name);
        row.unwrap_or_else(|| panic!("no {name}")).1
    }

    fn quality(&self) -> gtk::MenuButton {
        get::<gtk::MenuButton>(&self.window, "the quality menu", |m| {
            m.tooltip_text().as_deref() == Some("Quality")
        })
    }

    fn spins(&self) -> bool {
        let stage = self.controls().parent().unwrap();
        find::<adw::Spinner>(&stage, &|s| s.is_mapped()).is_some()
    }
}

fn pending(_: &str) -> Reply {
    Reply::Pending
}

fn player_publishes_embeds(app: &adw::Application) {
    stand_in(PAGE);
    let v = View::new(app, pending);
    v.watch(9);
    let published = until("it is published", || v.calls("Publish").pop());
    let published = FrontendPublishRequest::decode(&published[..]).unwrap();
    assert_eq!(published.listing, Some(fixtures::embed()));
    assert_eq!(published.network_key, fixtures::network_key(1));
    let site = get::<webkit::WebView>(&v.window, "the site's player", |_| true).downgrade();
    assert!(!v.controls().is_visible());
    assert!(v.has("Open in Browser"));
    assert_eq!(v.stat("Site"), "https://www.twitch.tv/psrngafk");
    until("its title", || {
        find::<gtk::Label>(&v.window, &|l| l.is_mapped() && l.label() == "nothumb")
    });
    assert_eq!(v.calls("Join").len(), 0);

    v.shell.player().close();
    let left = until("it is given up", || v.calls("Unpublish").pop());
    assert_eq!(FrontendUnpublishRequest::decode(&left[..]).unwrap().id, 10);
    until("its page is gone", || {
        site.upgrade().is_none().then_some(())
    });
    until("and its process", || (pages() == 0).then_some(()));
    assert_eq!(v.shell.player().stats(), []);

    // Left before the directory was asked.
    v.watch(9);
    v.shell.player().close();
    settle(100);
    assert_eq!(v.calls("Publish").len(), v.calls("Unpublish").len());

    // And for another stream.
    v.watch(9);
    until("it is published again", || {
        (v.calls("Publish").len() == 2).then_some(())
    });
    settle(100);
    v.watch(0);
    until("it is given up again", || {
        (v.calls("Unpublish").len() == 2).then_some(())
    });
    let joined = until("a swarm's is joined", || v.calls("Join").pop());
    assert!(
        FrontendJoinRequest::decode(&joined[..])
            .unwrap()
            .query
            .is_some()
    );
    v.shell.player().close();
    until("and left", || v.calls("Part").pop());
    assert_eq!(v.calls("Publish").len(), 2);
}

/// How many of WebKit's processes run a page.
fn pages() -> usize {
    let all = std::fs::read_dir("/proc").unwrap().flatten();
    all.filter_map(|p| std::fs::read_to_string(p.path().join("stat")).ok())
        // A process that ended is a zombie until it is reaped.
        .filter(|stat| stat.contains("(WebKitWebProces) ") && !stat.contains(") Z "))
        .count()
}

fn player_plays_an_embed_the_directory_refuses(app: &adw::Application) {
    stand_in(PAGE);
    let v = View::publishing(app, pending, || {
        Reply::Error(ApiError::new("not allowed here"))
    });
    v.watch(9);
    get::<gtk::Label>(&v.window, "why it isn't listed", |l| {
        l.label() == "The stream isn't listed: Not allowed here"
    });
    get::<webkit::WebView>(&v.window, "the site's player", |_| true);
    assert_eq!(v.calls("Unpublish").len(), 0);
}

fn player_keeps_an_embed_reopened_at_once(app: &adw::Application) {
    stand_in(PAGE);
    let v = View::new(app, pending);
    let titled =
        || find::<gtk::Label>(&v.window, &|l| l.is_mapped() && l.label() == "nothumb").map(|_| ());
    v.watch(9);
    until("it is published", titled);
    // The directory counts a host once: a late Unpublish would end both.
    v.shell.player().close();
    v.watch(9);
    settle(300);
    until("its listing is followed again", titled);
    assert_eq!(v.calls("Publish").len(), 1);
    assert_eq!(v.calls("Unpublish").len(), 0);
    v.shell.player().close();
    until("it is given up", || v.calls("Unpublish").pop());
    drop(v);

    let v = View::publishing(app, pending, || Reply::Pending);
    for _ in 0..3 {
        v.watch(9);
        settle(50);
        v.shell.player().close();
    }
    assert_eq!(v.calls("Publish").len(), 1);
}

fn player_tries_again(app: &adw::Application) {
    let v = View::new(app, |_| Reply::Error(ApiError::new("stream closed")));
    v.watch(0);
    let status = v.label("status");
    until("nothing plays", || status.is_mapped().then_some(()));
    settle(200);
    shot("player-failed");
    let opened = v.opened().len();
    v.watch(0);
    settle(300);
    assert_eq!(v.opened().len(), opened, "only the viewer tries it again");
    click(&v.window, "Try Again");
    until("it is tried again", || {
        (v.opened().len() == 2 * opened).then_some(())
    });
    until("nothing plays again", || status.is_mapped().then_some(()));
    assert_eq!(v.calls("Join").len(), 1);
}

fn press() {
    let click = Command::new("xdotool").args(["click", "1"]).status();
    assert!(click.unwrap().success());
}

fn player_mini_buttons_take_their_clicks(app: &adw::Application) {
    let v = View::new(app, pending);
    v.watch(0);
    until("it opens", || v.has("Pause").then_some(()));
    v.ctx.go(Go::Directory(None));
    v.shell.player().set_mini(true);
    let close = v.button("Close");
    let buttons = close.parent().unwrap();
    until("it is laid out", || (close.width() > 0).then_some(()));
    settle(200);
    point(&buttons.parent().unwrap(), 0.4, 0.6);
    settle(100);
    point(&close, 0.5, 0.5);
    settle(4_000);
    assert!(buttons.can_target(), "they stay under the pointer");
    press();
    until("it stops", || (!v.shell.player().is_open()).then_some(()));
    settle(300);
    assert!(!v.shell.player().page().is_mapped());
}

fn player_is_light_on_black(app: &adw::Application) {
    let style = adw::StyleManager::default();
    style.set_color_scheme(adw::ColorScheme::ForceLight);
    let v = View::new(app, pending);
    v.watch(0);
    let spinner = get::<adw::Spinner>(&v.window, "the spinner", |_| true);
    assert_eq!(spinner.color(), gtk::gdk::RGBA::WHITE);
    drop(v);
    style.set_color_scheme(adw::ColorScheme::Default);
}

fn player_fits_a_narrow_window(app: &adw::Application) {
    let v = View::new(app, |_| plays());
    v.watch(0);
    until("every button shows", || {
        (v.has("Captions off") && v.has("Quality")).then_some(())
    });
    let slider = get::<gtk::Scale>(&v.window, "the volume", |_| true);
    let min = || v.controls().measure(gtk::Orientation::Horizontal, -1).0;
    assert!(slider.is_visible() && min() < 480);
    v.window.set_default_size(360, 600);
    until("the slider makes room", || {
        (!slider.is_visible()).then_some(())
    });
    // Beside the rail in a window 360 wide.
    assert!(min() <= 300, "{}", min());
    settle(300);
    v.shell.player().show_controls();
    settle(200);
    shot("player-narrow");
    let page = v
        .shell
        .player()
        .page()
        .measure(gtk::Orientation::Horizontal, -1);
    assert!(page.0 <= 360, "{page:?}");
}

fn player_keeps_sites_in(app: &adw::Application) {
    stand_in(
        "<!doctype html><body><script>
        const out = 'https://out.invalid/';
        try { top.location = out } catch {}
        try { open(out) } catch {}
        try { alert('hi') } catch {}
        const a = document.createElement('a');
        a.href = out; a.target = '_top'; document.body.append(a); a.click();
        a.target = '_blank'; a.click();
        location = 'file:///etc/passwd';
        </script>",
    );
    let v = View::new(app, pending);
    let windows = gtk::Window::list_toplevels().len();
    v.watch(9);
    let site = get::<webkit::WebView>(&v.window, "the site's player", |_| true);
    settle(2_000);
    assert!(site.is_mapped());
    assert_eq!(site.uri().as_deref(), Some("https://strims.gg/"));
    assert!(site.network_session().unwrap().is_ephemeral());
    assert_eq!(gtk::Window::list_toplevels().len(), windows);
    assert!(!v.spins());
}

fn player_shows_a_site_that_fails(app: &adw::Application) {
    stand_in("");
    let v = View::new(app, pending);
    v.watch(9);
    let failed = get::<adw::StatusPage>(&v.window, "the failure", |s| {
        s.title() == "The Player Didn't Load"
    });
    get::<gtk::Label>(&failed, "why", |l| l.text() == "no <site> here");
    get::<gtk::Button>(&failed, "the way out", |b| {
        b.label().as_deref() == Some("Open in Browser")
    });
    stand_in(PAGE);
    click(&failed, "Try Again");
    get::<webkit::WebView>(&v.window, "the site's player", |_| true);
    settle(1_500);
    assert!(!failed.is_visible());
}

/// Three seconds of a picture and a tone, as the egress sends them.
fn stream() -> Vec<EgressOpenStreamResponse> {
    let file = std::env::temp_dir().join(format!("strims-player-{}.flv", std::process::id()));
    let args = "-hide_banner -loglevel error -nostdin -y \
        -f lavfi -i testsrc2=size=320x180:rate=15 \
        -f lavfi -i sine=frequency=440:sample_rate=48000 \
        -c:v libx264 -preset veryfast -pix_fmt yuv420p -bf 0 -g 15 \
        -c:a aac -ac 2 -t 3 -f flv";
    let made = Command::new("ffmpeg")
        .args(args.split_whitespace())
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let flv = std::fs::read(&file).unwrap();
    let _ = std::fs::remove_file(&file);

    let published = Time::from_unix_millis(glib::real_time() / 1000);
    let mut source = FlvSource::new();
    let mut writer = UnitWriter::new(4096).unwrap();
    let mut tags = &flv[13..];
    let mut told = false;
    while tags.len() > 11 {
        let number = |b: &[u8]| b.iter().fold(0, |n, b| n << 8 | u32::from(*b));
        let (kind, at) = (tags[0], number(&tags[4..7]));
        let len = number(&tags[1..4]) as usize;
        let body = &tags[11..11 + len];
        if at >= 500 && !told && kind == 9 {
            told = true;
            if let Some(config) = source.text_config() {
                writer.set_config(&config).unwrap();
            }
            writer
                .push(&source.text(at, "hello <b>there</b>", published))
                .unwrap();
        }
        let event = match kind {
            9 => source.video(at, body, published).unwrap(),
            8 => source.audio(at, body, published).unwrap(),
            _ => None,
        };
        match event {
            Some(SourceEvent::Config(c)) => writer.set_config(&c).unwrap(),
            Some(SourceEvent::Unit(u)) => writer.push(&u).unwrap(),
            None => {}
        }
        tags = &tags[11 + len + 4..];
    }
    let bytes = writer.take_output();
    let mut decoder = ChunkedRecordDecoder::new(4096, MAX_RECORD_LEN).unwrap();
    let (mut at, mut out) = (0, Vec::new());
    loop {
        let (n, item) = decoder.decode(&bytes[at..]);
        at += n;
        let Some(Item::Record { payload, .. }) = item else {
            return out;
        };
        out.push(EgressOpenStreamResponse {
            body: Some(Body::Data(Data {
                data: payload.to_vec(),
                segment_end: true,
                discontinuity: false,
            })),
        });
    }
}

fn plays() -> Reply {
    Reply::Values(stream().iter().map(prost::Message::encode_to_vec).collect())
}

fn player_plays_captions_and_stalls(app: &adw::Application) {
    let v = View::new(app, |_| plays());
    v.watch(0);
    until("it waits for the picture", || v.spins().then_some(()));
    until("it plays", || {
        (v.stat("Resolution") == "320×180").then_some(())
    });
    let off = until("the stream has captions", || {
        v.has("Captions off").then(|| v.button("Captions off"))
    });
    assert!(!v.label("captions").is_visible());
    off.emit_clicked();
    assert_eq!(v.ctx.prefs.get().captions, Some(CueKind::Subtitles));
    let text = v.label("captions");
    until("the caption shows, as plain text", || {
        (text.is_mapped() && text.label() == "hello <b>there</b>").then_some(())
    });
    assert!(!v.spins());
    assert!(v.has("Subtitles"));
    settle(200);
    shot("player-captions");
    let codecs = v.stat("Codecs");
    assert!(
        codecs.starts_with("avc1.") && codecs.contains("mp4a.40.2"),
        "{codecs}"
    );
    assert!(v.stat("Buffer").ends_with(" s"));
    let frames = v.stat("Dropped frames");
    let (dropped, of) = frames.split_once(" of ").unwrap();
    let count = |s: &str| s.parse::<u32>().unwrap();
    // It shows half a second in, with 15 frames a second.
    assert!(count(of) - count(dropped) >= 5, "{frames}");
    assert!(v.stat("Stalls").starts_with("0,"));

    until("it stalls", || {
        v.stat("Stalls").starts_with("1,").then_some(())
    });
    until("which shows", || v.spins().then_some(()));
    v.button("Subtitles").emit_clicked();
    assert_eq!(v.ctx.prefs.get().captions, None);
}

fn player_falls_back_to_a_rendition(app: &adw::Application) {
    let v = View::new(app, |uri| {
        if uri.ends_with("-720") {
            return plays();
        }
        Reply::value(&EgressOpenStreamResponse {
            body: Some(Body::Error(Error {
                message: "no such swarm".into(),
            })),
        })
    });
    v.watch(0);
    until("one of them plays", || {
        (v.stat("Resolution") == "320×180").then_some(())
    });
    let opened = v.opened();
    assert!(opened.last().unwrap().ends_with("-720"), "{opened:?}");
    assert!(opened.len() > 1, "{opened:?}");
    assert!(!v.label("status").is_mapped());
    drop(v);

    let v = View::new(app, |_| {
        Reply::value(&EgressOpenStreamResponse {
            body: Some(Body::Error(Error {
                message: "no such swarm".into(),
            })),
        })
    });
    v.watch(0);
    let status = v.label("status");
    until("none does", || status.is_mapped().then_some(()));
    assert_eq!(status.label(), "This stream can't play here\nno such swarm");
    assert_eq!(v.opened().len(), 3);
    assert!(!v.spins());
}

fn labels(menu: &gtk::MenuButton) -> Vec<String> {
    let Some(list) = menu.popover().and_then(|p| p.child()) else {
        return Vec::new();
    };
    let options = std::iter::successors(list.first_child(), WidgetExt::next_sibling);
    options
        .filter_map(|o| o.downcast::<gtk::CheckButton>().ok()?.label())
        .map(String::from)
        .collect()
}

fn with_480_only(mut item: NetworkListingsItem) -> NetworkListingsItem {
    let small = |r: &ListingRendition| r.height != 720;
    item.snippet.as_mut().unwrap().renditions.retain(small);
    item
}

fn player_leaves_an_open_menu_alone(app: &adw::Application) {
    let v = View::new(app, pending);
    v.watch(0);
    let quality = v.quality();
    let options = ["1080p60 H.264", "720p60 H.264", "480p60 H.264"];
    let auto = until("it chose", || {
        let labels = labels(&quality);
        (labels.get(1..) == Some(&options.map(String::from)) && labels[0] != "Auto")
            .then(|| labels[0].clone())
    });
    assert!(
        options.iter().any(|o| auto == format!("Auto ({o})")),
        "{auto}"
    );

    quality.popup();
    let menu = quality.popover().unwrap();
    until("the menu opens", || menu.is_mapped().then_some(()));
    let item = fixtures::items().remove(0);
    v.shell.player().show_item(Some(with_480_only(item)));
    settle(300);
    assert!(menu.is_mapped());
    assert_eq!(quality.popover().as_ref(), Some(&menu));
    quality.popdown();
    until("it is made anew once closed", || {
        (labels(&quality)[1..] == ["1080p60 H.264", "480p60 H.264"]).then_some(())
    });

    let list = quality.popover().unwrap().child().unwrap();
    let large = list.first_child().unwrap().next_sibling();
    let large = large.and_downcast::<gtk::CheckButton>().unwrap();
    large.set_active(true);
    until("the pick plays", || {
        v.opened().last().unwrap().ends_with("-1080").then_some(())
    });
    until("and Auto names nothing", || {
        (labels(&quality)[0] == "Auto").then_some(())
    });
}

fn player_volume_and_height(app: &adw::Application) {
    let v = View::new(app, pending);
    v.watch(0);
    let slider = get::<gtk::Scale>(&v.window, "the volume", |_| true);
    let volume = || (v.ctx.prefs.get().volume, v.ctx.prefs.get().muted);
    let icon = |tip: &str| v.button(tip).icon_name().unwrap().to_string();
    assert_eq!((volume(), slider.value()), ((1.0, false), 1.0));
    assert_eq!(icon("Mute"), "audio-volume-high-symbolic");
    let slide = |to: f64| {
        slider.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &to]);
    };
    slide(0.6);
    assert_eq!(icon("Mute"), "audio-volume-medium-symbolic");
    slide(0.3);
    assert_eq!(icon("Mute"), "audio-volume-low-symbolic");
    v.button("Mute").emit_clicked();
    assert_eq!((volume(), slider.value()), ((0.3, true), 0.0));
    assert_eq!(icon("Unmute"), "audio-volume-muted-symbolic");
    v.button("Unmute").emit_clicked();
    assert_eq!((volume(), slider.value()), ((0.3, false), 0.3));
    slide(0.0);
    assert_eq!(icon("Unmute"), "audio-volume-muted-symbolic");
    v.button("Unmute").emit_clicked();
    assert_eq!((volume(), slider.value()), ((0.5, false), 0.5));

    let page = v.shell.player().page().clone();
    let (stage, meta) = (page.first_child().unwrap(), page.last_child().unwrap());
    let shaped = |w: i32| (f64::from(w) * 9.0 / 16.0).ceil();
    until("the picture has its shape", || {
        (f64::from(stage.height()) == shaped(stage.width())).then_some(())
    });
    assert!(stage.height() + meta.height() <= page.height());
    v.button("Fill the page").emit_clicked();
    until("the picture fills the page", || {
        (stage.height() == page.height()).then_some(())
    });
    v.button("Fit the player").emit_clicked();
    until("it has its shape again", || {
        (f64::from(stage.height()) == shaped(stage.width())).then_some(())
    });
}

/// Moves the pointer to a place in `widget`, by fractions of its size.
fn point(widget: &impl IsA<gtk::Widget>, x: f32, y: f32) {
    let root = widget.root().unwrap();
    #[allow(clippy::cast_precision_loss)]
    let at = gtk::graphene::Point::new(x * widget.width() as f32, y * widget.height() as f32);
    let at = widget.compute_point(&root, &at).unwrap();
    let window = root.downcast::<gtk::Window>().unwrap();
    let (dx, dy) = window.surface_transform();
    let surface = window.surface().unwrap();
    let id = surface.downcast::<gdk_x11::X11Surface>().unwrap().xid();
    #[allow(clippy::cast_possible_truncation)]
    let (x, y) = (f64::from(at.x()) + dx, f64::from(at.y()) + dy);
    let moved = Command::new("xdotool")
        .args(["mousemove", "--window", &id.to_string()])
        .args([format!("{x:.0}"), format!("{y:.0}")])
        .status()
        .unwrap();
    assert!(moved.success());
}

fn player_controls_wait_for_the_pointer(app: &adw::Application) {
    let v = View::new(app, pending);
    v.watch(0);
    let controls = v.controls();
    until("the page is laid out", || {
        (controls.width() > 300).then_some(())
    });
    let shown = || controls.opacity() > 0.0 && controls.can_target();
    let stage = controls.parent().unwrap();
    point(&stage, 0.4, 0.4);
    settle(100);
    point(&stage, 0.5, 0.5);
    until("they show", || shown().then_some(()));
    until("they hide once it rests", || (!shown()).then_some(()));
    point(&stage, 0.4, 0.4);
    settle(100);
    point(&controls, 0.5, 0.7);
    settle(4_000);
    assert!(shown());
    point(&stage, 0.5, 0.5);
    until("they hide once it left them", || (!shown()).then_some(()));
}

/// A window manager, which full screens and floating windows take.
fn manager() -> Killed {
    let child = Command::new("openbox")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    settle(1_000);
    Killed(child)
}

fn player_follows_the_window(app: &adw::Application) {
    let _manager = manager();
    let v = View::new(app, pending);
    v.watch(0);
    settle(300);
    assert!(v.has("Theater mode"));
    assert!(v.has("Fullscreen"));
    v.window.fullscreen();
    let button = until("it is fullscreen", || {
        v.has("Exit fullscreen")
            .then(|| v.button("Exit fullscreen"))
    });
    assert_eq!(button.icon_name().unwrap(), "view-restore-symbolic");
    assert!(!v.has("Theater mode"));
    v.window.unfullscreen();
    until("it isn't any more", || v.has("Fullscreen").then_some(()));
    assert!(v.has("Theater mode"));
}

fn player_offers_less_when_small(app: &adw::Application) {
    let v = View::new(app, pending);
    v.watch(0);
    until("it opens", || v.has("Pause").then_some(()));
    v.ctx.go(Go::Directory(None));
    v.shell.player().show_controls();
    until("two ways out", || {
        (v.has("Back to the player") && v.has("Close")).then_some(())
    });
    assert!(!v.has("Pause") && !v.has("Fullscreen") && !v.has("Mute"));
    v.shell.player().set_mini(false);
    v.shell.player().set_mini(true);
    let back = v.button("Back to the player");
    let buttons = back.parent().unwrap();
    assert!(buttons.opacity() == 0.0 && !buttons.can_target());
    assert!(back.grab_focus());
    until("the keyboard reaches them", || {
        (buttons.opacity() > 0.0).then_some(())
    });
    v.button("Back to the player").emit_clicked();
    let page = v.shell.player().page().clone();
    until("its page is back", || page.is_mapped().then_some(()));
    assert!(v.has("Pause"));
    assert!(!v.has("Back to the player"));

    v.shell.show_monitor();
    let monitor = until("the monitor opens", || {
        let mut all = gtk::Window::list_toplevels().into_iter();
        let stack =
            |w: &gtk::Widget| find::<adw::ViewStack>(w, &|s| s.child_by_name("player").is_some());
        all.find_map(|w| stack(&w))
    });
    monitor.set_visible_child_name("player");
    until("it says how the stream plays", || {
        find::<gtk::Label>(&monitor, &|l| l.text() == "Stalls").map(|_| ())
    });

    v.ctx.go(Go::Directory(None));
    v.shell.player().show_controls();
    v.button("Close").emit_clicked();
    until("it stops", || (!v.shell.player().is_open()).then_some(()));
}

fn player_floats(app: &adw::Application) {
    let _manager = manager();
    let v = View::new(app, pending);
    v.watch(0);
    until("it opens", || v.has("Picture-in-picture").then_some(()));
    let floating = || {
        let all = gtk::Window::list_toplevels().into_iter();
        let mut all = all.filter_map(|w| w.downcast::<gtk::Window>().ok());
        all.find(|w| w.title().as_deref() == Some("Picture-in-Picture") && w.is_mapped())
    };
    v.button("Picture-in-picture").emit_clicked();
    let window = until("it floats", floating);
    assert!(find::<gtk::Picture>(&window, &|_| true).is_some());
    get::<adw::StatusPage>(&v.window, "its place says so", |s| {
        s.title() == "Playing in Picture-in-Picture"
    });
    let surface = window.surface().unwrap();
    let id = surface.downcast::<gdk_x11::X11Surface>().unwrap().xid();
    until("it is kept above", || {
        let state = Command::new("xprop")
            .args(["-id", &id.to_string(), "_NET_WM_STATE"])
            .output()
            .unwrap();
        let state = String::from_utf8(state.stdout).unwrap();
        state.contains("_NET_WM_STATE_ABOVE").then_some(())
    });
    shot("player-floating");
    window.close();
    until("it is back", || floating().is_none().then_some(()));
    get::<gtk::Picture>(&v.window, "the picture", |_| true);

    v.button("Picture-in-picture").emit_clicked();
    until("it floats", floating);
    v.shell.player().close();
    until("it goes with what plays", || {
        floating().is_none().then_some(())
    });
}

fn player_goes_with_its_window(app: &adw::Application) {
    stand_in(PAGE);
    let window = story(app, "Layout/Embed");
    get::<webkit::WebView>(&window, "the site's player", |_| true);
    until("its page runs", || (pages() == 1).then_some(()));
    window.destroy();
    drop(window);
    until("its page goes", || (pages() == 0).then_some(()));

    let windows = || gtk::Window::list_toplevels().len();
    let before = windows();
    let window = story(app, "Player/Picture-in-picture");
    until("it floats", || (windows() == before + 2).then_some(()));
    window.destroy();
    drop(window);
    until("both go", || (windows() == before).then_some(()));
}

fn hevc(height: u32) -> ListingRendition {
    ListingRendition {
        swarm_uri: format!("magnet:?xt=urn:hevc-{height}"),
        mime_type: "video/x.strims-units;codecs=\"hvc1.1.6.L123.B0\"".into(),
        width: height * 16 / 9,
        height,
        ..Default::default()
    }
}

/// Plays the larger of two HEVC renditions, and gives the menu once it has
/// left that one out.
fn after_hevc(app: &adw::Application, hevc_plays: fn() -> Reply, before: impl Fn()) -> Vec<String> {
    let v = View::new(app, move |uri| {
        if uri.contains("hevc") {
            hevc_plays()
        } else {
            Reply::Pending
        }
    });
    v.watch(0);
    let quality = v.quality();
    until("the directory answers", || {
        (!labels(&quality).is_empty()).then_some(())
    });
    let mut item = fixtures::items().remove(0);
    let renditions = &mut item.snippet.as_mut().unwrap().renditions;
    renditions.extend([hevc(1080), hevc(720)]);
    v.shell.player().show_item(Some(item));
    before();
    let list = quality.popover().unwrap().child().unwrap();
    let all = std::iter::successors(list.first_child(), WidgetExt::next_sibling);
    let mut all = all.filter_map(|o| o.downcast::<gtk::CheckButton>().ok());
    all.find(|o| o.label().as_deref() == Some("1080p HEVC"))
        .unwrap()
        .set_active(true);
    until("it is left out", || {
        let labels = labels(&quality);
        (!labels.contains(&"1080p HEVC".into())).then_some(())
    });
    assert!(v.opened().iter().any(|uri| uri.ends_with("hevc-1080")));
    labels(&quality)
}

/// The decoders of what [`stream`] holds.
fn decoders() -> Vec<gst::ElementFactory> {
    let caps = gst::Caps::builder("video/x-h264").build();
    let all = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER,
        gst::Rank::MARGINAL,
    );
    let all = all.into_iter();
    all.filter(|f| f.can_sink_any_caps(&caps)).collect()
}

fn player_says_what_it_cant_decode(app: &adw::Application) {
    let small = "720p HEVC".to_owned();
    let broken_off = || {
        let gone = EgressOpenStreamResponse {
            body: Some(Body::Error(Error {
                message: "gone".into(),
            })),
        };
        let all = stream().into_iter().chain([gone]);
        Reply::Values(all.map(|r| r.encode_to_vec()).collect())
    };
    let left = after_hevc(app, broken_off, || ());
    assert!(left.contains(&small), "it says nothing of its codec");

    let decoders: Vec<_> = decoders().into_iter().map(|d| (d.rank(), d)).collect();
    let forget = || {
        for (_, decoder) in &decoders {
            decoder.set_rank(gst::Rank::NONE);
        }
    };
    let left = after_hevc(app, plays, forget);
    assert!(!left.contains(&small), "its codec can't be decoded");

    let v = View::new(app, |_| plays());
    v.watch(0);
    let status = v.label("status");
    until("it says so", || status.is_mapped().then_some(()));
    assert_eq!(
        status.label(),
        "This stream can't play here\nNothing here decodes its picture"
    );
    for (rank, decoder) in decoders {
        decoder.set_rank(rank);
    }
}

fn player_leaves_a_site_full_screen(app: &adw::Application) {
    let _manager = manager();
    stand_in(
        "<!doctype html><body style='margin:0;height:100vh;background:#fff'>
        <script>onclick = () => document.body.requestFullscreen()</script>",
    );
    let v = View::new(app, pending);
    v.watch(9);
    let site = get::<webkit::WebView>(&v.window, "the site's player", |_| true);
    settle(1_500);
    point(&site, 0.5, 0.5);
    press();
    until("the site fills the screen", || {
        v.window.is_fullscreen().then_some(())
    });
    let full = |site: &webkit::WebView| {
        let site = site.clone();
        wait("the page answers", async move {
            let script = "!!document.fullscreenElement";
            let value = site.evaluate_javascript_future(script, None, None).await;
            value.unwrap().to_boolean()
        })
    };
    settle(500);
    assert!(full(&site));
    v.window.unfullscreen();
    settle(1_000);
    assert!(!v.window.is_fullscreen());
    assert!(!full(&site));
}
