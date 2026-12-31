// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Draws hack/emote-compare/compare.py's cells and reports how far they are
//! from Chromium's pictures of them, in DIR/index.html:
//!
//!     cargo run --release -p strims-emote-stage --example compare -- DIR [--still] [MODIFIER...]
//!     cargo run --release -p strims-emote-stage --example compare -- --bench DIR [CELL...]
//!     cargo run --release -p strims-emote-stage --example compare -- --cases DIR
//!     cargo run --release -p strims-emote-stage --example compare -- --fixture DIR
//!
//! Without modifiers named, every cell is drawn. `--bench` times each
//! cell's last emote, and then a chat of many: what the app's UI thread does,
//! and what the worker does. `--cases` reports on the tests' reference cases, in DIR/cases.html. `--fixture`
//! rewrites the tests' copy of the storybook's modifiers, after they change.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::disallowed_methods
)]
#![allow(clippy::disallowed_types)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use prost::Message;
use strims_base::time::Duration;
use strims_emote::{
    Decoder, Emote, Glyph, Glyphs, Image, LineMetrics, Modifier, ModifierSource, Neighbors,
    NoGlyphs, Options, Painter, Source, Textures, flatten,
};
use strims_emote_stage::{Frame, Limits, LineId, Piece, RoomId, Show, Stage, ViewId};
use strims_proto::chat::v1 as chat;
use strims_proto::chat::v1::emote_effect::Effect;

const BACKGROUND: [u8; 3] = [0x1b; 3];
const CELL: (u32, u32) = (200, 120);
const EMOJI: &str = "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf";
/// Liberation Sans', Chromium's sans-serif on the dev VM, to an em.
const ASCENT: f32 = 0.905;
const DESCENT: f32 = 0.212;

fn decode(data: &[u8]) -> Option<Image> {
    Image::from_png(data).ok()
}

fn encode(path: &Path, width: u32, height: u32, rgb: &[u8]) {
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
        width,
        height,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(rgb)
        .unwrap();
}

struct Emoji {
    font: Vec<u8>,
    drawn: BTreeMap<String, Option<(Image, [f32; 5])>>,
}

impl Glyphs for Emoji {
    fn text(&mut self, text: &str, size: f32) -> Option<Glyph> {
        let font = &self.font;
        let drawn = self.drawn.entry(text.to_owned()).or_insert_with(|| {
            let face = ttf_parser::Face::parse(font, 0).ok()?;
            let id = face.glyph_index(text.chars().next()?)?;
            let raster = face.glyph_raster_image(id, 109)?;
            let em = f32::from(raster.pixels_per_em);
            let image = decode(raster.data)?;
            let (w, h) = (image.width() as f32, image.height() as f32);
            let advance = f32::from(face.glyph_hor_advance(id)?) / f32::from(face.units_per_em());
            let place = [
                f32::from(raster.x) / em,
                (f32::from(raster.y) + h) / em,
                w / em,
                h / em,
                advance,
            ];
            Some((image, place))
        });
        let (image, place) = drawn.clone()?;
        let [left, top, width, height, advance] = place.map(|v| v * size);
        Some(Glyph {
            image,
            left,
            top,
            width,
            height,
            advance,
        })
    }

    fn line(&mut self, size: f32) -> LineMetrics {
        LineMetrics {
            ascent: (ASCENT * size).round(),
            descent: (DESCENT * size).round(),
        }
    }
}

/// The storybook's room on a stage, whose pictures are drawn as soon as
/// they're missing.
struct Theater {
    stage: Stage,
    painter: Painter,
    room: RoomId,
    motion: bool,
}

/// SVGs as the script had Chromium draw them.
struct Svgs(Vec<(Vec<u8>, Vec<u8>)>);

impl Decoder for Svgs {
    fn decode(&mut self, file: &[u8], width: u32, height: u32) -> Option<Image> {
        let (_, png) = self.0.iter().find(|(svg, _)| svg == file)?;
        let image = decode(png)?;
        assert_eq!((image.width(), image.height()), (width, height));
        Some(image)
    }
}

/// Of a frame, in ms.
#[derive(Default)]
struct Work {
    place: f64,
    draw: f64,
    jobs: usize,
    cost: u64,
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

fn read_bundle(web: &Path) -> chat::AssetBundle {
    let bundle = std::fs::read(web.join("bundle.binpb")).unwrap();
    chat::AssetBundle::decode(&*bundle).unwrap()
}

impl Theater {
    fn new(web: &Path, bundle: chat::AssetBundle, limits: Limits) -> Theater {
        let own = bundle.emotes.iter().flat_map(|e| &e.effects);
        let own = own.filter_map(|e| match e.effect.as_ref()? {
            Effect::CustomCss(own) => own.style_sheet.as_ref(),
            _ => None,
        });
        let sheets = bundle
            .modifiers
            .iter()
            .filter_map(|m| m.style_sheet.as_ref());
        let svgs = sheets.chain(own).flat_map(|s| &s.assets).filter_map(|a| {
            let png = std::fs::read(web.join(format!("{}.png", a.name))).ok()?;
            Some((a.image.as_ref()?.data.clone(), png))
        });
        let textures = Textures::with_decoder(Box::new(Svgs(svgs.collect())));
        let mut stage = Stage::new(limits);
        let room = stage.open_room();
        stage.apply(room, bundle);
        Theater {
            stage,
            painter: Painter::new(textures),
            room,
            motion: true,
        }
    }

    /// Shows a cell: emotes beside each other, as "emote:modifier:modifier",
    /// or "@author" for a message's.
    fn show(&mut self, code: &str) -> (LineId, Vec<ViewId>) {
        let piece = |part: &str| match part.strip_prefix('@') {
            Some(class) => Piece::Element {
                classes: vec![format!("chat__message__{class}")],
            },
            None => {
                let (name, modifiers) = part.split_once(':').unwrap_or((part, ""));
                Piece::emote(name, &modifiers.split_terminator(':').collect::<Vec<_>>())
            }
        };
        let pieces: Vec<Piece> = code.split(' ').map(piece).collect();
        let show = Show {
            animate_forever: true,
            motion: self.motion,
            ..Show::default()
        };
        let line = self.stage.show(Duration::ZERO, self.room, &pieces, show);
        (line.id, line.views.into_iter().flatten().collect())
    }

    fn frame(
        &mut self,
        time: Duration,
        scale: f32,
        views: &[ViewId],
        glyphs: &mut Emoji,
    ) -> (Vec<Frame>, Work) {
        let start = Instant::now();
        let frames = self.stage.frame(time, scale, views, glyphs);
        let mut work = Work::default();
        let mut drawing = 0.0;
        while let Some(job) = self.stage.next_job() {
            let start = Instant::now();
            let drawn = self.painter.draw(job);
            drawing += ms(start);
            work.jobs += 1;
            work.cost += drawn.cost();
            self.stage.done(&drawn);
        }
        work.draw = drawing;
        work.place = ms(start) - drawing;
        (frames, work)
    }

    /// A frame with nothing missing.
    fn settled(
        &mut self,
        time: Duration,
        scale: f32,
        views: &[ViewId],
        glyphs: &mut Emoji,
    ) -> Vec<Frame> {
        self.frame(time, scale, views, glyphs);
        let (frames, _) = self.frame(time, scale, views, glyphs);
        assert!(frames.iter().all(|f| !f.is_late));
        frames
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let font = std::fs::read(EMOJI).unwrap_or_default();
    let mut glyphs = Emoji {
        font,
        drawn: BTreeMap::new(),
    };
    match args.as_slice() {
        [flag, dir, only @ ..] if flag == "--bench" => {
            bench(&Path::new(dir).join("web"), only, &mut glyphs)
        }
        [flag, dir] if flag == "--cases" => cases(Path::new(dir)),
        [flag, dir] if flag == "--fixture" => fixture(&Path::new(dir).join("web")),
        [dir, flag, only @ ..] if flag == "--still" => {
            compare(Path::new(dir), only, false, &mut glyphs)
        }
        [dir, only @ ..] => compare(Path::new(dir), only, true, &mut glyphs),
        [] => panic!("usage: compare [--bench | --cases | --fixture] DIR [MODIFIER...]"),
    }
}

fn fixture(web: &Path) {
    let bundle = read_bundle(web);
    let modifiers: Vec<_> = bundle
        .modifiers
        .iter()
        .map(|m| {
            let sheet = m.style_sheet.clone().unwrap_or_default();
            let assets: BTreeMap<_, _> = sheet
                .assets
                .iter()
                .map(|a| (&a.name, a.image.as_ref().map(|i| (i.width, i.height))))
                .collect();
            serde_json::json!({
                "name": m.name, "priority": m.priority, "extra_wraps": m.extra_wrap_count,
                "css": sheet.css.lines().collect::<Vec<_>>(), "assets": assets,
            })
        })
        .collect();
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../strims-emote/tests/data/modifiers.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&modifiers).unwrap() + "\n",
    )
    .unwrap();
    println!("{}", path.display());
}

fn number(cell: &serde_json::Value, key: &str) -> f32 {
    cell[key].as_f64().unwrap() as f32
}

fn compare(dir: &Path, only: &[String], motion: bool, glyphs: &mut Emoji) {
    let web = dir.join("web");
    let limits = Limits {
        draw_rate: 1 << 60,
        ..Limits::default()
    };
    let mut theater = Theater::new(&web, read_bundle(&web), limits);
    theater.motion = motion;
    let cells: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(web.join("cells.json")).unwrap()).unwrap();
    let mut shots: Vec<(u32, u32, Vec<u8>, u32)> = Vec::new();
    for entry in std::fs::read_dir(&web).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let Some((scale, time)) = stem
            .split_once("x-")
            .and_then(|(s, t)| Some((s.parse().ok()?, t.strip_suffix("ms")?)))
        else {
            continue;
        };
        let shot = decode_rgb(&std::fs::read(&path).unwrap());
        shots.push((scale, time.parse().unwrap(), shot.0, shot.1));
    }
    shots.sort_by_key(|(s, t, ..)| (*s, *t));
    let cells_dir = dir.join("cells");
    let _ = std::fs::remove_dir_all(&cells_dir);
    std::fs::create_dir_all(&cells_dir).unwrap();

    let mut html = String::from(
        "<!doctype html><meta charset=utf8><title>Emote modifiers, web and native</title><style>\
         body{font:13px sans-serif;background:#111;color:#ddd}img{height:240px;image-rendering:pixelated}\
         td{padding:4px;vertical-align:top}.bad{color:#f66}</style>\
         <p>Web, native, difference times 4. The mean is over the px either paints, of 255; far is the share of \
         those px off by more than 32.<table>",
    );
    println!(
        "{:32} {:>5} {:>7} {:>7} {:>7}",
        "cell", "scale", "time", "mean", "far %"
    );
    for (n, cell) in cells.iter().enumerate() {
        let code = cell["emote"].as_str().unwrap();
        if !only.is_empty()
            && !code
                .split(' ')
                .flat_map(|c| c.split(':').skip(1))
                .all(|m| only.iter().any(|o| o == m))
        {
            continue;
        }
        let (line, views) = theater.show(code);
        let places = cell["parts"].as_array().unwrap();
        assert_eq!(views.len(), places.len(), "{code}");
        let layouts: Vec<_> = views
            .iter()
            .map(|v| theater.stage.layout(*v).expect(code))
            .collect();
        for (layout, place) in layouts.iter().zip(places) {
            let (width, web) = (layout.width, number(place, "advance"));
            if (width - web).abs() > 0.02 {
                println!("{code}: {width} px wide, {web} on the web");
            }
        }
        let _ = write!(html, "<tr><th colspan=9 align=left>{code}");
        for (scale, time, shot, stride) in &shots {
            let (w, h) = (CELL.0 * scale, CELL.1 * scale);
            // Cells are laid in rows of six.
            let (left, top) = ((n as u32 % 6) * w, (n as u32 / 6) * h);
            let s = *scale as f32;
            let mut picture = vec![0; (w * h * 4) as usize];
            let time = Duration::from_millis((*time).into());
            let frames = theater.settled(time, s, &views, glyphs);
            for ((frame, layout), place) in frames.iter().zip(&layouts).zip(places) {
                let at = layout.picture;
                let x = at.x * s - (number(place, "x") * s - left as f32);
                let y = at.y * s - (number(place, "y") * s - top as f32);
                let own = flatten(&frame.layers, x, y, w, h).unwrap();
                picture = over(own.data(), &picture);
            }
            let (mut theirs, mut ours, mut off) = (Vec::new(), Vec::new(), Vec::new());
            let (mut total, mut far, mut painted) = (0.0f64, 0u32, 0u32);
            for (i, p) in picture.as_chunks::<4>().0.iter().enumerate() {
                let (px, py) = (left + i as u32 % w, top + i as u32 / w);
                let at = ((py * stride + px) * 3) as usize;
                let web: [u8; 3] = shot[at..at + 3].try_into().unwrap();
                let own: [u8; 3] = std::array::from_fn(|c| {
                    let under = u32::from(BACKGROUND[c]) * (255 - u32::from(p[3])) + 127;
                    (u32::from(p[c]) + under / 255).min(255) as u8
                });
                let diff: [u8; 3] = std::array::from_fn(|c| web[c].abs_diff(own[c]));
                if web != BACKGROUND || own != BACKGROUND {
                    painted += 1;
                    total += diff.iter().map(|d| f64::from(*d)).sum::<f64>() / 3.0;
                    far += u32::from(diff.iter().any(|d| *d > 32));
                }
                theirs.extend(web);
                ours.extend(own);
                off.extend(diff.map(|d| d.saturating_mul(4)));
            }
            let (mean, far) = (
                total / f64::from(painted.max(1)),
                100.0 * f64::from(far) / f64::from(painted.max(1)),
            );
            let time = time.as_millis();
            println!("{code:32} {scale:>5} {time:>7} {mean:>7.2} {far:>7.2}");
            let class = if mean > 2.0 { " class=bad" } else { "" };
            let _ = write!(
                html,
                "<tr><td{class}>{scale}x<br>{time} ms<br>mean {mean:.2}<br>far {far:.2}%"
            );
            for (kind, rgb) in [("web", &theirs), ("native", &ours), ("diff", &off)] {
                let name = format!("{n}-{scale}x-{time}-{kind}.png");
                encode(&cells_dir.join(&name), w, h, rgb);
                let _ = write!(html, "<td><img loading=lazy src=cells/{name}>");
            }
        }
        theater.stage.hide(line);
    }
    for problem in theater.stage.problems(theater.room) {
        println!("{}: {}", problem.name, problem.what);
    }
    std::fs::write(dir.join("index.html"), html).unwrap();
    println!("{}", dir.join("index.html").display());
}

/// Premultiplied pixels over others.
fn over(top: &[u8], under: &[u8]) -> Vec<u8> {
    let pairs = top.as_chunks::<4>().0.iter().zip(under.as_chunks::<4>().0);
    pairs
        .flat_map(|(t, u)| {
            let left = 255 - u32::from(t[3]);
            std::array::from_fn::<u8, 4, _>(|c| t[c] + ((u32::from(u[c]) * left + 127) / 255) as u8)
        })
        .collect()
}

/// How two pictures on one background differ, of 255, over the px either
/// paints.
fn apart(a: &[u8], b: &[u8], background: [u8; 3]) -> f64 {
    let (mut sum, mut painted) = (0.0, 0.0f64);
    for (p, q) in a.as_chunks::<3>().0.iter().zip(b.as_chunks::<3>().0) {
        if *p != background || *q != background {
            painted += 1.0;
            sum += p
                .iter()
                .zip(q)
                .map(|(p, q)| f64::from(p.abs_diff(*q)) / 3.0)
                .sum::<f64>();
        }
    }
    sum / painted.max(1.0)
}

/// The tests' pairs of style sheets, on the web and here.
fn cases(dir: &Path) {
    const SIDE: u32 = 180;
    const PAGE: [u8; 3] = [0x2b, 0x34, 0x40];
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../strims-emote/tests/data");
    let read = |name: &str| decode(&std::fs::read(data.join("same").join(name)).unwrap()).unwrap();
    let assets = [("a.png".to_owned(), read("a.png"))].into();
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(data.join("same.json")).unwrap()).unwrap();
    let pictures = dir.join("cases");
    std::fs::create_dir_all(&pictures).unwrap();
    let mut rows = Vec::new();
    for scale in [1, 3] {
        let (shot, stride) =
            decode_rgb(&std::fs::read(dir.join(format!("web-cases/{scale}x.png"))).unwrap());
        let side = SIDE * scale;
        for (n, case) in cases.iter().enumerate() {
            let pair = ["a", "b"].map(|which| {
                let i = n as u32 * 2 + u32::from(which == "b");
                let (left, top) = (i % 8 * side, i / 8 * side);
                let web: Vec<u8> = (top..top + side)
                    .flat_map(|y| {
                        let at = ((y * stride + left) * 3) as usize;
                        shot[at..at + side as usize * 3].iter().copied()
                    })
                    .collect();
                let modifier = Modifier::parse(ModifierSource {
                    name: "case",
                    css: case[which].as_str().unwrap(),
                    assets: &assets,
                    priority: 0,
                    extra_wraps: 0,
                    order: 0,
                })
                .unwrap();
                let source = Source {
                    name: "a",
                    images: vec![(read("emote.png"), 1.0)],
                    sprite: None,
                };
                let mut emote = Emote::new(
                    source,
                    &[Arc::new(modifier)],
                    Options::default(),
                    Neighbors::default(),
                )
                .unwrap();
                let s = scale as f32;
                let layers = emote.layers(Duration::ZERO, s, &mut Textures::new(), &mut NoGlyphs);
                let own = flatten(&layers, -60.0 * s, -60.0 * s, side, side).unwrap();
                let own: Vec<u8> = own
                    .data()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| {
                        std::array::from_fn::<u8, 3, _>(|c| {
                            let under = u32::from(PAGE[c]) * (255 - u32::from(p[3])) + 127;
                            (u32::from(p[c]) + under / 255).min(255) as u8
                        })
                    })
                    .collect();
                for (kind, rgb) in [("web", &web), ("native", &own)] {
                    let name = format!("{n}{which}-{scale}x-{kind}.png");
                    encode(&pictures.join(name), side, side, rgb);
                }
                (web, own)
            });
            let [(web_a, own_a), (web_b, own_b)] = &pair;
            let web = apart(web_a, web_b, PAGE);
            let native = apart(web_a, own_a, PAGE).max(apart(web_b, own_b, PAGE));
            rows.push((web, native, n, scale, case["name"].as_str().unwrap()));
        }
    }
    rows.sort_by(|a, b| (b.0.max(b.1)).total_cmp(&a.0.max(a.1)));
    let mut html = String::from(
        "<!doctype html><meta charset=utf8><title>Reference cases</title><style>body{font:13px sans-serif;\
         background:#111;color:#ddd}img{height:240px;image-rendering:pixelated}td{padding:4px}</style>\
         <p>Each case said two ways, drawn by the web and natively. The numbers are of 255.<table>\
         <tr><th><th>web, a<th>web, b<th>native, a<th>native, b",
    );
    println!(
        "{:44} {:>5} {:>9} {:>13}",
        "case", "scale", "web a-b", "native-web"
    );
    for (web, native, n, scale, name) in rows {
        println!("{name:44} {scale:>5} {web:>9.2} {native:>13.2}");
        let _ = write!(
            html,
            "<tr><td>{name}<br>{scale}x<br>web a to b {web:.2}<br>native to web {native:.2}"
        );
        for picture in ["a-W-web", "b-W-web", "a-W-native", "b-W-native"] {
            let picture = picture.replace('W', &format!("{scale}x"));
            let _ = write!(html, "<td><img loading=lazy src=cases/{n}{picture}.png>");
        }
    }
    std::fs::write(dir.join("cases.html"), html).unwrap();
    println!("{}", dir.join("cases.html").display());
}

fn decode_rgb(data: &[u8]) -> (Vec<u8>, u32) {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    data.truncate(info.buffer_size());
    match info.color_type {
        png::ColorType::Rgb => {}
        png::ColorType::Rgba => {
            data = data
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect()
        }
        other => panic!("screenshot in {other:?}"),
    }
    (data, info.width)
}

/// Twelve seconds at 60 Hz: past the first turn of nearly everything here.
const FRAMES: i64 = 720;

/// How long a cell's last emote takes, in ms.
struct Timing {
    code: String,
    show: f64,
    first: Work,
    /// What the later frames took, each the shortest first.
    place: Vec<f64>,
    draw: Vec<f64>,
    drawn: usize,
    cost: u64,
    bytes: usize,
}

fn mean(all: &[f64]) -> f64 {
    all.iter().sum::<f64>() / all.len() as f64
}

/// What all but a hundredth are under.
fn most(all: &[f64]) -> f64 {
    all[all.len() * 99 / 100]
}

fn time(
    web: &Path,
    bundle: &chat::AssetBundle,
    codes: &[&str],
    scale: f32,
    limits: Limits,
    glyphs: &mut Emoji,
) -> Timing {
    /// The shortest time of each frame counts.
    const ROUNDS: usize = 3;
    let mut out = Timing {
        code: codes[0].to_owned(),
        show: f64::INFINITY,
        first: Work {
            place: f64::INFINITY,
            draw: f64::INFINITY,
            ..Work::default()
        },
        place: vec![f64::INFINITY; FRAMES as usize - 1],
        draw: vec![f64::INFINITY; FRAMES as usize - 1],
        drawn: 0,
        cost: 0,
        bytes: 0,
    };
    for _ in 0..ROUNDS {
        let mut theater = Theater::new(web, bundle.clone(), limits);
        let start = Instant::now();
        let lines: Vec<_> = codes.iter().map(|code| theater.show(code)).collect();
        out.show = out.show.min(ms(start));
        // The others in the cell style it.
        let views: Vec<ViewId> = lines
            .iter()
            .filter_map(|(_, v)| v.last().copied())
            .collect();
        let (_, first) = theater.frame(Duration::ZERO, scale, &views, glyphs);
        out.first.place = out.first.place.min(first.place);
        out.first.draw = out.first.draw.min(first.draw);
        (out.drawn, out.cost) = (0, 0);
        for (n, (place, draw)) in (1..).zip(out.place.iter_mut().zip(&mut out.draw)) {
            let at = Duration::from_nanos(n * 16_666_667);
            let (_, work) = theater.frame(at, scale, &views, glyphs);
            *place = place.min(work.place);
            *draw = draw.min(work.draw);
            out.drawn += usize::from(work.jobs > 0);
            out.cost += work.cost;
        }
        out.bytes = theater.stage.picture_bytes();
    }
    out.place.sort_by(f64::total_cmp);
    out.draw.sort_by(f64::total_cmp);
    out
}

fn bench(web: &Path, only: &[String], glyphs: &mut Emoji) {
    /// The emotes on a full screen.
    const CHAT: usize = 40;
    let bundle = read_bundle(web);
    let cells: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(web.join("cells.json")).unwrap()).unwrap();
    let mut codes: Vec<&str> = cells.iter().map(|c| c["emote"].as_str().unwrap()).collect();
    if !only.is_empty() {
        codes = only.iter().map(String::as_str).collect();
    }
    let free = Limits {
        draw_rate: 1 << 60,
        ..Limits::default()
    };
    let mut stage = Stage::new(free);
    let room = stage.open_room();
    let (size, own) = (bundle.encoded_len() >> 10, bundle.clone());
    let start = Instant::now();
    stage.apply(room, own);
    println!("a bundle of {size} KiB applied in {:.3} ms\n", ms(start));
    for scale in [1.0, 3.0] {
        let mut all: Vec<Timing> = codes
            .iter()
            .map(|code| time(web, &bundle, &[code], scale, free, glyphs))
            .collect();
        all.sort_by(|a, b| mean(&b.draw).total_cmp(&mean(&a.draw)));
        let chat: Vec<&str> = codes.iter().copied().cycle().take(CHAT).collect();
        for (name, limits) in [
            ("a chat of 40, no limit", free),
            ("a chat of 40", Limits::default()),
        ] {
            let mut timing = time(web, &bundle, &chat, scale, limits, glyphs);
            timing.code = name.to_owned();
            all.push(timing);
        }
        println!(
            "{:36} {:>21} {:>17} {:>41}",
            format!("ms at {scale}x"),
            "UI thread: show first",
            "mean       p99",
            "worker: first     mean      p99  frames %",
        );
        for t in &all {
            println!(
                "{:36} {:>14.3} {:>6.3} {:>8.4} {:>8.4} {:>14.3} {:>8.4} {:>8.3} {:>8.1} {:>6} KiB {:>6} M/s",
                t.code,
                t.show,
                t.first.place,
                mean(&t.place),
                most(&t.place),
                t.first.draw,
                mean(&t.draw),
                most(&t.draw),
                100.0 * t.drawn as f64 / t.draw.len() as f64,
                t.bytes >> 10,
                (t.cost as f64 / 12.0 / f64::from(1 << 20)).round(),
            );
        }
        println!();
    }
}
