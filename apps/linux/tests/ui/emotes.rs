// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use gtk::{gdk, gsk};
use strims_base::time::Duration as Span;
use strims_emote::{Painter, Textures, flatten};
use strims_emote_stage::{Limits, Piece, Show, Stage};
use strims_linux::chat::Assets;
use strims_linux::store::Store;
use strims_linux::stories::fixtures::{self, World, message};
use strims_linux::stories::styled;
use strims_linux::ui::chat::view::ChatView;
use strims_linux::ui::emotes::draw;
use strims_linux::ui::{Ctx, emotes::Theater};
use strims_proto::chat::v1::emote_effect::{CustomCss, Effect};
use strims_proto::chat::v1::ui_config::AnimateEmotes;
use strims_proto::chat::v1::{AssetBundle, EmoteEffect, EmoteScale, StyleSheet};

use super::chat::click_at;
use super::*;

pub const TESTS: &[Test] = &[
    ("gtk_draws_emotes_like_cpu", gtk_draws_emotes_like_cpu),
    ("modifiers_show_or_not", modifiers_show_or_not),
    (
        "emotes_stand_in_right_to_left_text",
        emotes_stand_in_right_to_left_text,
    ),
    ("emotes_copy_as_typed", emotes_copy_as_typed),
    ("spoilers_cover_emotes", spoilers_cover_emotes),
    (
        "emotes_out_of_view_leave_the_stage",
        emotes_out_of_view_leave_the_stage,
    ),
    ("still_emotes_take_no_frames", still_emotes_take_no_frames),
    ("a_bundle_resizes_emotes", a_bundle_resizes_emotes),
    ("a_redraw_keeps_animations", a_redraw_keeps_animations),
    ("the_pointer_plays_an_emote", the_pointer_plays_an_emote),
    (
        "emotes_move_as_the_user_chose",
        emotes_move_as_the_user_chose,
    ),
];

/// Not a test: `cargo test --release --test ui -- bench_emotes` says what 40
/// emotes in motion take.
pub const BENCH: Test = ("bench_emotes", bench_emotes);

fn bench_emotes(app: &adw::Application) {
    let line =
        "PEPE:spin PEPE:pride PeepoRun PEPE:hyper PEPE:rain PEPE:jam:wide PEPE:slide PEPE:love";
    let cpu = || -> u64 {
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let after = stat.rsplit(')').next().unwrap();
        let ticks = after.split_whitespace().skip(11).take(2);
        ticks.map(|t| t.parse::<u64>().unwrap()).sum()
    };
    for (what, bodies) in [("still", vec!["PEPE"; 5]), ("moving", vec![line; 5])] {
        let chat = Chat::new(app, styled::assets(), &bodies);
        settle(1000);
        let (frames, before, at) = (chat.theater().frames(), cpu(), glib::monotonic_time());
        settle(4000);
        let secs = (glib::monotonic_time() - at) as f64 / 1e6;
        println!(
            "{what}: {} emotes, {:.0} frames/s, {:.0}% of a core",
            chat.view.emotes_in_view().len(),
            (chat.theater().frames() - frames) as f64 / secs,
            (cpu() - before) as f64 / secs,
        );
        chat.window.destroy();
    }
}

/// RGBA, multiplied by alpha.
struct Pixels {
    width: usize,
    data: Vec<u8>,
}

impl Pixels {
    fn of(texture: &gdk::Texture) -> Pixels {
        let mut loader = gdk::TextureDownloader::new(texture);
        loader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = loader.download_bytes();
        let width = usize::try_from(texture.width()).unwrap();
        let rows = bytes.chunks(stride).flat_map(|r| &r[..width * 4]);
        Pixels {
            width,
            data: rows.copied().collect(),
        }
    }

    /// How many pixels in an area `f` picks.
    fn count(&self, area: gdk::Rectangle, f: impl Fn(&[u8]) -> bool) -> usize {
        let side = |v: i32| usize::try_from(v.max(0)).unwrap();
        let (left, top) = (side(area.x()), side(area.y()));
        let rows = self.data.chunks(self.width * 4).skip(top);
        rows.take(side(area.height()))
            .flat_map(|r| r.chunks(4).skip(left).take(side(area.width())))
            .filter(|p| f(p))
            .count()
    }
}

/// A chat of its own, on a window at the display's corner.
struct Chat {
    window: adw::ApplicationWindow,
    ctx: Ctx,
    view: ChatView,
    text: gtk::TextView,
}

impl Chat {
    fn new(app: &adw::Application, bundle: AssetBundle, bodies: &[&str]) -> Chat {
        let toasts = adw::ToastOverlay::new();
        let ctx = Ctx::new(
            fixtures::api(World::Full),
            "slug".into(),
            fixtures::OWN_KEY.to_vec(),
            Store::new(Prefs::default()),
            &toasts,
        );
        let view = ChatView::new(&ctx, &Store::<Assets>::default());
        view.emotes().apply(bundle);
        toasts.set_child(Some(view.widget()));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(500)
            .default_height(400)
            .content(&toasts)
            .build();
        window.present();
        until("the window shows", || window.is_mapped().then_some(()));
        for (body, i) in bodies.iter().zip(0..) {
            view.push(message("soadsoap", i, body));
        }
        let text = find::<gtk::TextView>(&window, &|_| true).unwrap();
        let chat = Chat {
            window,
            ctx,
            view,
            text,
        };
        chat.settled();
        chat
    }

    fn theater(&self) -> &Theater {
        &self.ctx.emotes
    }

    /// Waits until the emotes in view are drawn.
    fn settled(&self) {
        settle(200);
        until("the emotes are drawn", || {
            (!self.theater().is_late()).then_some(())
        });
        settle(50);
    }

    /// The places of the emotes, in the text view.
    fn places(&self) -> Vec<gdk::Rectangle> {
        let mut at = self.text.buffer().start_iter();
        let mut out = Vec::new();
        loop {
            if at.paintable().is_some() {
                let area = self.text.iter_location(&at);
                let (x, y) = self.text.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    area.x() + area.width().min(0),
                    area.y(),
                );
                let width = area.width().abs();
                out.push(gdk::Rectangle::new(x, y, width, area.height()));
            }
            if !at.forward_char() {
                return out;
            }
        }
    }

    fn pixels(&self) -> Pixels {
        let paintable = gtk::WidgetPaintable::new(Some(&self.text));
        let snapshot = gtk::Snapshot::new();
        let (w, h) = (f64::from(self.text.width()), f64::from(self.text.height()));
        paintable.snapshot(&snapshot, w, h);
        let area = gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
        let node = snapshot.to_node().unwrap();
        let renderer = self.window.renderer().unwrap();
        Pixels::of(&renderer.render_texture(node, Some(&area)))
    }

    /// Where a point of the text view is on the display.
    fn on_display(&self, x: i32, y: i32) -> (f32, f32) {
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let at = self.text.compute_point(&self.window, &at).unwrap();
        (at.x(), at.y())
    }
}

/// One of PEPE's greens.
fn is_green(p: &[u8]) -> bool {
    p[1] > p[0].saturating_add(30) && p[1] > p[2].saturating_add(30)
}

/// The renderer's own way to flatten layers is the one compared with
/// Chromium.
const LOOPING: Show = Show {
    animate_forever: true,
    modifiers: true,
    motion: true,
};

fn gtk_draws_emotes_like_cpu(_: &adw::Application) {
    let bundle = styled::assets();
    let mut looks: Vec<(String, Piece)> = bundle
        .modifiers
        .iter()
        .flat_map(|m| ["PEPE", "PeepoRun"].map(|e| (e, m.name.clone())))
        .map(|(e, m)| (format!("{e}:{m}"), Piece::emote(e, &[&m])))
        .collect();
    looks.push((
        "stack".into(),
        Piece::emote("PEPE", &["spin", "wide", "love"]),
    ));
    for name in styled::EMOTES {
        looks.push((name.into(), Piece::emote(name, &[])));
    }
    let renderer = gsk::CairoRenderer::new();
    renderer
        .realize_for_display(&gdk::Display::default().unwrap())
        .unwrap();
    let mut off = Vec::new();
    let mut moving = 0;
    for scale in [1.0f32, 2.0] {
        let mut stage = Stage::new(Limits {
            draw_rate: u64::MAX,
            ..Limits::default()
        });
        let mut painter = Painter::new(Textures::with_decoder(Box::new(
            strims_linux::ui::emotes::Files,
        )));
        let mut glyphs = strims_linux::ui::emotes::Emoji::default();
        let room = stage.open_room();
        stage.apply(room, bundle.clone());
        for (name, piece) in &looks {
            let line = stage.show(Span::ZERO, room, std::slice::from_ref(piece), LOOPING);
            let view = line.views[0].unwrap();
            for ms in [0, 1330, 2710] {
                let now = Span::from_millis(ms);
                let mut frames = Vec::new();
                for _ in 0..20 {
                    frames = stage.frame(now, scale, &[view], &mut glyphs);
                    while let Some(job) = stage.next_job() {
                        stage.done(&painter.draw(job));
                    }
                    if !frames[0].is_late {
                        break;
                    }
                }
                assert!(!frames[0].is_late, "{name}");
                let layers = &frames[0].layers;
                moving += usize::from(layers.iter().any(|l| !l.matrix.moves()));
                const SIDE: u32 = 320;
                let cpu = flatten(layers, -100.0, -100.0, SIDE, SIDE).unwrap();
                let textures: BTreeMap<u64, gdk::Texture> = layers
                    .iter()
                    .map(|l| (l.texture.id(), draw::upload(&l.texture)))
                    .collect();
                let snapshot = gtk::Snapshot::new();
                snapshot.scale(scale, scale);
                snapshot.translate(&gtk::graphene::Point::new(100.0 / scale, 100.0 / scale));
                draw::layers(layers, &textures, scale, 1.0, &snapshot);
                let Some(node) = snapshot.to_node() else {
                    assert!(cpu.data().iter().all(|v| *v < 8), "{name} at {ms} is gone");
                    continue;
                };
                let area = gtk::graphene::Rect::new(0.0, 0.0, SIDE as f32, SIDE as f32);
                let gtk = Pixels::of(&renderer.render_texture(node, Some(&area)));
                let seen: Vec<_> = gtk
                    .data
                    .chunks(4)
                    .zip(cpu.data().chunks(4))
                    .filter(|(a, b)| a[3] > 0 || b[3] > 0)
                    .flat_map(|(a, b)| a.iter().zip(b))
                    .map(|(a, b)| f64::from(a.abs_diff(*b)))
                    .collect();
                let mean = seen.iter().sum::<f64>() / seen.len().max(1) as f64;
                off.push((mean, format!("{name} at {ms} ms, {scale}x")));
            }
            stage.hide(line.id);
        }
    }
    renderer.unrealize();
    off.sort_by(|a, b| b.0.total_cmp(&a.0));
    assert!(moving > 50, "{moving}");
    // Cairo scales more softly.
    assert!(off[0].0 < 12.0, "{:?}", &off[..10]);
}

fn modifiers_show_or_not(app: &adw::Application) {
    let chat = Chat::new(app, styled::assets(), &["PEPE and PEPE:wide"]);
    let widths = || -> Vec<i32> { chat.places().iter().map(|p| p.width()).collect() };
    let [plain, wide] = widths()[..] else {
        panic!("{:?}", widths());
    };
    assert!(wide > plain + 5, "{plain} {wide}");
    let pixels = chat.pixels();
    let green: Vec<usize> = chat
        .places()
        .iter()
        .map(|p| pixels.count(*p, is_green))
        .collect();
    assert!(green[0] > 200 && green[1] > 200, "{green:?}");
    let all = gdk::Rectangle::new(0, 0, chat.text.width(), chat.text.height());
    let inside: usize = green.iter().sum();
    assert_eq!(pixels.count(all, is_green), inside, "each is in its place");

    chat.ctx.chat.update(|s| s.config.emote_modifiers = false);
    until("both are plain", || {
        (widths() == [plain, plain]).then_some(())
    });
    chat.window.destroy();
}

fn emotes_stand_in_right_to_left_text(app: &adw::Application) {
    let chat = Chat::new(
        app,
        styled::assets(),
        &["שלום PEPE עולם", "مرحبا PEPE عالم"],
    );
    let pixels = chat.pixels();
    let places = chat.places();
    assert_eq!(places.len(), 2);
    let inside = places.iter().map(|p| pixels.count(*p, is_green));
    let inside: Vec<usize> = inside.collect();
    assert!(inside.iter().all(|n| *n > 200), "{inside:?}");
    let all = gdk::Rectangle::new(0, 0, chat.text.width(), chat.text.height());
    assert_eq!(pixels.count(all, is_green), inside.iter().sum::<usize>());
    chat.window.destroy();
}

fn emotes_copy_as_typed(app: &adw::Application) {
    let chat = Chat::new(app, styled::assets(), &["a PEPE:wide:spin b PEPE:nope"]);
    assert_eq!(chat.places().len(), 2);
    let (start, end) = chat.text.buffer().bounds();
    chat.text.buffer().select_range(&start, &end);
    chat.text.emit_copy_clipboard();
    let copied = wait("the text", chat.text.clipboard().read_text_future());
    let copied = copied.unwrap().unwrap();
    assert!(copied.contains("a PEPE:wide:spin b PEPE:nope"), "{copied}");
    chat.window.destroy();
}

fn spoilers_cover_emotes(app: &adw::Application) {
    let chat = Chat::new(app, styled::assets(), &["|| the PEPE || end"]);
    let [place] = chat.places()[..] else { panic!() };
    let green = || chat.pixels().count(place, is_green);
    assert_eq!(green(), 0);
    let (x, y) = chat.on_display(place.x() + 5, place.y() + place.height() / 2);
    click_at(x, y);
    until("it shows", || (green() > 200).then_some(()));
    // Not a double click.
    settle(600);
    click_at(x, y);
    until("it hides", || (green() == 0).then_some(()));
    chat.window.destroy();
}

fn emotes_out_of_view_leave_the_stage(app: &adw::Application) {
    let bodies: Vec<String> = (0..300).map(|i| format!("{i} PEPE:love")).collect();
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let chat = Chat::new(app, styled::assets(), &bodies);
    let few = || (5..60).contains(&chat.theater().lines()).then_some(());
    until("the newest are shown", few);
    let newest = chat.view.emotes_in_view();
    let scroll = chat.text.vadjustment().unwrap();
    scroll.set_value(0.0);
    chat.settled();
    until("the oldest are shown", few);
    let oldest = chat.view.emotes_in_view();
    assert!(!oldest.is_empty() && oldest.iter().all(|v| !newest.contains(v)));
    chat.view.widget().set_visible(false);
    until("none are", || (chat.theater().lines() == 0).then_some(()));
    chat.window.destroy();
}

fn still_emotes_take_no_frames(app: &adw::Application) {
    let chat = Chat::new(app, styled::assets(), &["PEPE:mirror PEPE:gold hello"]);
    settle(300);
    let frames = chat.theater().frames();
    settle(500);
    assert_eq!(chat.theater().frames(), frames);
    // Something that moves takes them, until it's gone.
    chat.view.push(message("widdlez", 9, "PEPE:spin"));
    settle(500);
    let moving = chat.theater().frames() - frames;
    assert!(moving > 10, "{moving}");
    chat.view.widget().set_visible(false);
    settle(100);
    let frames = chat.theater().frames();
    settle(300);
    assert_eq!(chat.theater().frames(), frames);
    chat.window.destroy();
}

fn a_bundle_resizes_emotes(app: &adw::Application) {
    let chat = Chat::new(app, styled::assets(), &["PEPE"]);
    let before = chat.places()[0].width();
    let mut pepe = styled::assets().emotes;
    pepe.retain(|e| e.name == "PEPE");
    pepe[0].images[0].scale = EmoteScale::EmoteScale2x.into();
    chat.view.emotes().apply(AssetBundle {
        is_delta: true,
        emotes: pepe,
        ..Default::default()
    });
    // As its thread's assets do.
    chat.ctx.chat.update(|_| ());
    until("it's larger", || {
        (chat.places()[0].width() > before * 3 / 2).then_some(())
    });
    chat.settled();
    assert!(chat.pixels().count(chat.places()[0], is_green) > 800);
    chat.window.destroy();
}

fn a_redraw_keeps_animations(app: &adw::Application) {
    let bodies = ["PEPE:spin", "PEPE:spin PEPE", "PEPE:spin"];
    let chat = Chat::new(app, styled::assets(), &bodies);
    let before = chat.view.emotes_in_view();
    assert_eq!(before.len(), 4);
    chat.ctx.chat.update(|s| s.config.show_time = true);
    until("it's drawn again", || {
        chat.view.text().contains(':').then_some(())
    });
    settle(200);
    assert_eq!(chat.view.emotes_in_view(), before);
    // Those that show otherwise start over.
    chat.ctx.chat.update(|s| s.config.emote_modifiers = false);
    settle(200);
    let after = chat.view.emotes_in_view();
    assert!(after.len() == 4 && after.iter().all(|v| !before.contains(v)));
    assert_eq!(chat.theater().lines(), 3);
    chat.window.destroy();
}

fn the_pointer_plays_an_emote(app: &adw::Application) {
    let mut bundle = styled::assets();
    let css = ".this { animation: a 0.2s 1; } .this:hover { animation-iteration-count: infinite; }
        @keyframes a { 50% { transform: scale(0.5); } }";
    for e in bundle.emotes.iter_mut().filter(|e| e.name == "PEPE") {
        e.effects = vec![EmoteEffect {
            effect: Some(Effect::CustomCss(CustomCss {
                style_sheet: Some(StyleSheet {
                    css: css.into(),
                    ..Default::default()
                }),
                ..Default::default()
            })),
        }];
    }
    let chat = Chat::new(app, bundle, &["PEPE"]);
    settle(400);
    let moves = || {
        let frames = chat.theater().frames();
        settle(400);
        chat.theater().frames() - frames > 8
    };
    assert!(!moves(), "it has played");
    let place = chat.places()[0];
    let (x, y) = chat.on_display(place.x() + 10, place.y() + 10);
    xdo(&["mousemove", &x.to_string(), &y.to_string()]);
    assert!(moves(), "the pointer is over it");
    xdo(&["mousemove", &(x + 200.0).to_string(), &y.to_string()]);
    settle(300);
    assert!(!moves(), "the pointer left it");
    chat.window.destroy();
}

/// GNOME reports animations off on a desktop without a GPU. What's changed
/// shows in a chat that's open.
fn emotes_move_as_the_user_chose(app: &adw::Application) {
    let reported = gtk::Settings::default().unwrap();
    let on = gtk::gio::Settings::new("org.gnome.desktop.interface");
    let reduced = gtk::gio::Settings::new("org.gnome.desktop.a11y.interface");
    let chat = Chat::new(app, styled::assets(), &["PEPE:jam PEPE:spin PEPE:slide"]);
    let moves = || {
        chat.settled();
        let frames = chat.theater().frames();
        // The machine itself can stop for a moment.
        [300, 700].into_iter().any(|ms| {
            settle(ms);
            chat.theater().frames() - frames > 8
        })
    };
    let all = || {
        [
            AnimateEmotes::System,
            AnimateEmotes::Always,
            AnimateEmotes::Never,
        ]
        .map(|setting| {
            let set = |s: &mut strims_linux::chat::Settings| s.config.set_animate_emotes(setting);
            chat.ctx.chat.update(set);
            moves()
        })
    };
    reported.set_gtk_enable_animations(false);
    assert_eq!(all(), [true, true, false], "only the report is off");
    on.set_boolean("enable-animations", false).unwrap();
    assert_eq!(all(), [false, true, false], "the user has them off");
    strims_linux::ui::still::set_desktop(Some("KDE"));
    assert_eq!(all(), [false, true, false], "it's not GNOME's to say");
    reported.set_gtk_enable_animations(true);
    assert_eq!(all(), [true, true, false], "nor to hold them still");
    reported.set_gtk_enable_animations(false);
    strims_linux::ui::still::set_desktop(None);
    on.reset("enable-animations");
    reduced.set_string("reduced-motion", "reduce").unwrap();
    assert_eq!(all(), [false, true, false], "the user wants less motion");

    chat.ctx
        .chat
        .update(|s| s.config.set_animate_emotes(AnimateEmotes::System));
    assert!(!moves());
    reduced.reset("reduced-motion");
    assert!(moves(), "the desktop's setting is followed as it changes");
    reduced.set_string("reduced-motion", "reduce").unwrap();
    assert!(!moves());
    let pixels = chat.pixels();
    for place in chat.places() {
        assert!(
            pixels.count(place, is_green) > 200,
            "a still shows the emote"
        );
    }
    reduced.reset("reduced-motion");
    reported.set_gtk_enable_animations(true);
    chat.window.destroy();
}
