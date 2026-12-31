// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Draws hack/emote-compare/compare.py's cells and reports how far they are
//! from Chromium's pictures of them, in DIR/index.html:
//!
//!     cargo run --release -p strims-emote --example compare -- DIR [MODIFIER...]
//!     cargo run --release -p strims-emote --example compare -- --bench DIR [CELL...]
//!     cargo run --release -p strims-emote --example compare -- --cases DIR
//!     cargo run --release -p strims-emote --example compare -- --fixture DIR
//!
//! Without modifiers named, every cell is drawn. `--bench` times the layers
//! of each cell's last emote, slowest first, and draws no report. `--cases`
//! reports on the tests' reference cases, in DIR/cases.html. `--fixture`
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
    Beside, Emote, Glyph, Glyphs, Image, LineMetrics, Modifier, ModifierSource, Neighbors,
    NoGlyphs, Options, SheetError, Source, Sprite, Textures, flatten,
};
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

struct Room {
    emotes: BTreeMap<String, chat::Emote>,
    images: BTreeMap<String, Vec<(Image, f32)>>,
    modifiers: BTreeMap<String, Arc<Modifier>>,
}

/// One of a cell's emotes: "emote:modifier:modifier".
struct Part<'a> {
    name: &'a str,
    sprite: Option<Sprite>,
    modifiers: Vec<Arc<Modifier>>,
}

const OPTIONS: Options = Options {
    animate_forever: true,
    hover: false,
    redraw_interval: Duration::from_nanos(0),
};

const AUTHOR: Beside<'static> = Beside::Element(&["chat__message__author"]);

/// A style sheet's assets, of which SVGs are drawn by the script.
fn assets(web: &Path, sheet: &chat::StyleSheet) -> BTreeMap<String, Image> {
    let read = |a: &chat::style_sheet::Asset| {
        let data = &a.image.as_ref().unwrap().data;
        let svg = || decode(&std::fs::read(web.join(format!("{}.png", a.name))).ok()?);
        (a.name.clone(), decode(data).or_else(svg).expect(&a.name))
    };
    sheet.assets.iter().map(read).collect()
}

/// A modifier read, saying what of it isn't drawn.
fn checked(name: &str, parsed: Result<Modifier, SheetError>) -> Arc<Modifier> {
    let parsed = parsed.unwrap_or_else(|e| panic!("{name}: {e}"));
    if !parsed.unsupported().is_empty() {
        println!("{name}: skips {}", parsed.unsupported().join(", "));
    }
    Arc::new(parsed)
}

impl Room {
    fn read(web: &Path) -> Room {
        let mut bundle =
            chat::AssetBundle::decode(&*std::fs::read(web.join("bundle.binpb")).unwrap()).unwrap();
        let mut room = Room {
            emotes: BTreeMap::new(),
            images: BTreeMap::new(),
            modifiers: BTreeMap::new(),
        };
        for (m, order) in bundle.modifiers.iter().zip(0..) {
            let sheet = m.style_sheet.clone().unwrap_or_default();
            let assets = assets(web, &sheet);
            let parsed = Modifier::parse(ModifierSource {
                name: &m.name,
                css: &sheet.css,
                assets: &assets,
                priority: m.priority.into(),
                extra_wraps: m.extra_wrap_count,
                order,
            });
            room.modifiers
                .insert(m.name.clone(), checked(&m.name, parsed));
        }
        bundle.emotes.sort_by(|a, b| a.name.cmp(&b.name));
        for (e, order) in bundle.emotes.into_iter().zip(1000..) {
            for effect in e.effects.iter().filter_map(|e| e.effect.as_ref()) {
                let Effect::CustomCss(own) = effect else {
                    continue;
                };
                let sheet = own.style_sheet.clone().unwrap_or_default();
                let assets = assets(web, &sheet);
                let parsed =
                    Modifier::for_emote(e.id, &sheet.css, &assets, own.extra_wrap_count, order);
                let own = checked(&e.name, parsed);
                room.modifiers.insert(own.name().to_owned(), own);
            }
            room.emotes.insert(e.name.clone(), e);
        }
        room
    }

    fn part<'a>(&self, code: &'a str) -> Part<'a> {
        let mut parts = code.split(':');
        let name = parts.next().unwrap();
        let e = &self.emotes[name];
        let mut named = Vec::new();
        let mut sprite = None;
        for effect in e.effects.iter().filter_map(|e| e.effect.as_ref()) {
            match effect {
                Effect::SpriteAnimation(s) => {
                    sprite = Some(Sprite {
                        frame_count: s.frame_count,
                        duration: Duration::from_millis(s.duration_ms.into()),
                        iteration_count: s.iteration_count,
                        end_on_frame: s.end_on_frame,
                        loop_forever: s.loop_forever,
                        alternate_direction: s.alternate_direction,
                    });
                }
                Effect::DefaultModifiers(m) => named.extend(m.modifiers.iter().cloned()),
                Effect::CustomCss(_) => named.push(format!("css_{}", e.id)),
            }
        }
        named.extend(parts.map(str::to_owned));
        Part {
            name,
            sprite,
            modifiers: named
                .iter()
                .filter_map(|m| self.modifiers.get(m))
                .cloned()
                .collect(),
        }
    }

    /// The emotes of a cell, each beside the next.
    fn emotes(&mut self, code: &str) -> Vec<Emote> {
        let parts: Vec<Option<Part<'_>>> = code
            .split(' ')
            .map(|c| (!c.starts_with('@')).then(|| self.part(c)))
            .collect();
        let beside = |i: Option<usize>| match i.and_then(|i| parts.get(i)) {
            None => Beside::Nothing,
            Some(None) => AUTHOR,
            Some(Some(p)) => Beside::Emote {
                name: p.name,
                animated: p.sprite.is_some(),
                modifiers: &p.modifiers,
                options: OPTIONS,
            },
        };
        let mut out = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let Some(part) = part else { continue };
            let e = &self.emotes[part.name];
            let images = self.images.entry(part.name.to_owned()).or_insert_with(|| {
                e.images
                    .iter()
                    .map(|i| (decode(&i.data).unwrap(), (1 << i.scale) as f32))
                    .collect()
            });
            let source = Source {
                name: part.name,
                images: images.clone(),
                sprite: part.sprite,
            };
            let neighbors = Neighbors {
                before: beside(i.checked_sub(1)),
                after: beside(Some(i + 1)),
            };
            out.push(Emote::new(source, &part.modifiers, OPTIONS, neighbors).unwrap());
        }
        out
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
        [dir, only @ ..] => compare(Path::new(dir), only, &mut glyphs),
        [] => panic!("usage: compare [--bench | --cases | --fixture] DIR [MODIFIER...]"),
    }
}

fn fixture(web: &Path) {
    let bundle =
        chat::AssetBundle::decode(&*std::fs::read(web.join("bundle.binpb")).unwrap()).unwrap();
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/modifiers.json");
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

fn compare(dir: &Path, only: &[String], glyphs: &mut Emoji) {
    let web = dir.join("web");
    let mut room = Room::read(&web);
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

    let mut textures = Textures::new();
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
        let mut emotes = room.emotes(code);
        let places = cell["parts"].as_array().unwrap();
        assert_eq!(emotes.len(), places.len(), "{code}");
        for (emote, place) in emotes.iter().zip(places) {
            let (width, web) = (emote.layout().width, number(place, "advance"));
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
            for (emote, place) in emotes.iter_mut().zip(places) {
                let at = emote.layout().picture;
                let x = at.x * s - (number(place, "x") * s - left as f32);
                let y = at.y * s - (number(place, "y") * s - top as f32);
                let time = Duration::from_millis((*time).into());
                let layers = emote.layers(time, s, &mut textures, glyphs);
                let own = flatten(&layers, x, y, w, h).unwrap();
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
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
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

/// How long the emote of a cell takes, in ms.
struct Timing {
    code: String,
    new: f64,
    first: f64,
    /// Those after the first, shortest first.
    frames: Vec<f64>,
    redrawn: usize,
    bytes: usize,
}

impl Timing {
    fn mean(&self) -> f64 {
        self.frames.iter().sum::<f64>() / self.frames.len() as f64
    }
}

fn time(room: &mut Room, code: &str, scale: f32, glyphs: &mut Emoji) -> Timing {
    /// Twelve seconds at 60 Hz: past the first turn of everything here.
    const FRAMES: usize = 720;
    /// The shortest time of each frame counts.
    const ROUNDS: usize = 3;
    let ms = |start: Instant| start.elapsed().as_secs_f64() * 1e3;
    let mut out = Timing {
        code: code.to_owned(),
        new: f64::INFINITY,
        first: f64::INFINITY,
        frames: vec![f64::INFINITY; FRAMES - 1],
        redrawn: 0,
        bytes: 0,
    };
    for _ in 0..ROUNDS {
        let start = Instant::now();
        let mut emotes = room.emotes(code);
        out.new = out.new.min(ms(start) / emotes.len() as f64);
        // The others in the cell style it.
        let mut emote = emotes.pop().unwrap();
        let mut textures = Textures::new();
        let start = Instant::now();
        emote.layers(Duration::ZERO, scale, &mut textures, glyphs);
        out.first = out.first.min(ms(start));
        out.redrawn = 0;
        for (n, frame) in (1..).zip(&mut out.frames) {
            let at = Duration::from_nanos(n * 16_666_667);
            let before = emote.textures_drawn();
            let start = Instant::now();
            std::hint::black_box(emote.layers(at, scale, &mut textures, glyphs));
            *frame = frame.min(ms(start));
            out.redrawn += usize::from(emote.textures_drawn() > before);
        }
        out.bytes = emote.texture_bytes() + textures.bytes();
    }
    out.frames.sort_by(f64::total_cmp);
    out
}

fn bench(web: &Path, only: &[String], glyphs: &mut Emoji) {
    let mut room = Room::read(web);
    let cells: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(web.join("cells.json")).unwrap()).unwrap();
    let mut codes: Vec<&str> = cells.iter().map(|c| c["emote"].as_str().unwrap()).collect();
    if !only.is_empty() {
        codes = only.iter().map(String::as_str).collect();
    }
    for scale in [1.0, 3.0] {
        let mut all: Vec<Timing> = codes
            .iter()
            .map(|code| time(&mut room, code, scale, glyphs))
            .collect();
        all.sort_by(|a, b| b.mean().total_cmp(&a.mean()));
        println!(
            "{:36} {:>7} {:>8} {:>8} {:>8} {:>8} {:>9} {:>6}",
            format!("ms at {scale}x"),
            "new",
            "first",
            "mean",
            "median",
            "p99",
            "redrawn %",
            "KiB"
        );
        for t in &all {
            let at = |part: f64| t.frames[(t.frames.len() as f64 * part) as usize];
            println!(
                "{:36} {:>7.3} {:>8.3} {:>8.4} {:>8.4} {:>8.3} {:>9.1} {:>6}",
                t.code,
                t.new,
                t.first,
                t.mean(),
                at(0.5),
                at(0.99),
                100.0 * t.redrawn as f64 / t.frames.len() as f64,
                t.bytes >> 10,
            );
        }
        let total: f64 = all.iter().map(Timing::mean).sum();
        println!("{:36} {:>25.4}\n", "one of each", total);
    }
}
