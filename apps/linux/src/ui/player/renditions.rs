// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Which of a stream's renditions plays: the one that fits the player best
//! of those this computer decodes, or the viewer's pick, until it fails.
//! The listing's own is H.264 that everyone plays, and the last resort.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use strims_proto::network::v1::directory::{ListingSnippet, listing};

pub const UNITS: &str = "video/x.strims-units";

/// The most renditions a snippet gives to choose from.
const MAX_CANDIDATES: usize = 16;
const MAX_CODEC: usize = 64;
const MAX_SIDE: u32 = 16_384;
const MAX_RATE: f64 = 1000.0;
/// A rendition covers the player when showing it enlarges it by at most
/// this fraction.
const SLACK: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    H264,
    Hevc,
    Av1,
}

impl Family {
    /// A video codec's, by its RFC 6381 name.
    fn of(codec: &str) -> Option<Family> {
        let codec = codec.to_ascii_lowercase();
        match codec.split('.').next()? {
            "avc1" | "avc3" => Some(Family::H264),
            "hvc1" | "hev1" => Some(Family::Hevc),
            "av01" => Some(Family::Av1),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Family::H264 => "H.264",
            Family::Hevc => "HEVC",
            Family::Av1 => "AV1",
        }
    }

    pub fn caps(self) -> &'static str {
        match self {
            Family::H264 => "video/x-h264",
            Family::Hevc => "video/x-h265",
            Family::Av1 => "video/x-av1",
        }
    }
}

/// How this computer decodes a codec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decoder {
    pub supported: bool,
    pub hardware: bool,
}

/// One encoding of a listing's stream, in a swarm of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendition {
    pub uri: String,
    /// Its swarm's, which names it among the stream's.
    pub id: String,
    family: Option<Family>,
    width: u32,
    height: u32,
    /// Frames a second; 0 when unknown.
    rate: f64,
    bitrate: u64,
    /// The listing's own.
    main: bool,
}

impl Rendition {
    fn short(&self) -> u32 {
        self.width.min(self.height)
    }

    /// Its shorter side, its frame rate above 30, and its codec.
    pub fn label(&self) -> String {
        let side = match self.short() {
            0 => "?".to_owned(),
            side => side.to_string(),
        };
        let rate = match self.rate.round() {
            rate if rate > 30.0 => format!("{rate:.0}"),
            _ => String::new(),
        };
        let codec = self.family.map_or("", Family::name);
        format!("{side}p{rate} {codec}").trim_end().to_owned()
    }
}

/// A swarm URI's swarm: its magnet link's `xt`, or itself without one.
fn swarm(uri: &str) -> &str {
    let query = uri.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .find_map(|p| p.strip_prefix("xt="))
        .filter(|xt| !xt.is_empty())
        .unwrap_or(uri)
}

/// Whether the player takes streams of this type.
pub fn plays(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    essence.eq_ignore_ascii_case(UNITS)
}

/// A unit stream's video codec; none for a type with a codec that isn't
/// known, or several videos.
fn video(mime: &str) -> Option<Family> {
    if !plays(mime) {
        return None;
    }
    let codecs = mime.split_once("codecs=")?.1.trim_matches('"');
    let mut video = None;
    for codec in codecs.split(',').map(str::trim) {
        let family = Family::of(codec);
        let lower = codec.to_ascii_lowercase();
        let audio = lower == "opus" || lower.starts_with("mp4a.");
        let twice = family.is_some() && video.is_some();
        if codec.len() > MAX_CODEC || twice || (family.is_none() && !audio) {
            return None;
        }
        video = video.or(family);
    }
    video
}

fn candidates(main: &listing::Media, snippet: Option<&ListingSnippet>) -> Vec<Rendition> {
    let side = |n: u32| if n <= MAX_SIDE { n } else { 0 };
    let own = |r: Rendition| Rendition {
        uri: main.swarm_uri.clone(),
        id: swarm(&main.swarm_uri).to_owned(),
        family: video(&main.mime_type),
        main: true,
        ..r
    };
    let mut out: Vec<Rendition> = Vec::new();
    for r in snippet.iter().flat_map(|s| &s.renditions) {
        let room = MAX_CANDIDATES - usize::from(!out.iter().any(|r| r.main));
        if out.len() >= room {
            break;
        }
        let id = swarm(&r.swarm_uri);
        if r.swarm_uri.is_empty() || out.iter().any(|o| o.id == id) {
            continue;
        }
        let rendition = Rendition {
            uri: r.swarm_uri.clone(),
            id: id.to_owned(),
            family: video(&r.mime_type),
            width: side(r.width),
            height: side(r.height),
            rate: Some(r.frame_rate)
                .filter(|f| *f > 0.0 && *f <= MAX_RATE)
                .unwrap_or(0.0),
            bitrate: r.bitrate,
            main: false,
        };
        if id == swarm(&main.swarm_uri) {
            out.push(own(rendition));
        } else if rendition.family.is_some() && rendition.short() > 0 {
            out.push(rendition);
        }
    }
    if !out.iter().any(|r| r.main) {
        out.push(own(Rendition {
            uri: String::new(),
            id: String::new(),
            family: None,
            width: side(snippet.map_or(0, |s| s.video_width)),
            height: side(snippet.map_or(0, |s| s.video_height)),
            rate: 0.0,
            bitrate: 0,
            main: true,
        }));
    }
    out
}

/// The first to play of `pool` in a picture of `size`: what the hardware
/// decodes, then the smallest that covers the picture or else the largest,
/// then what decodes best.
fn best<'a>(pool: &[(&'a Rendition, Decoder)], size: (f64, f64)) -> Option<&'a Rendition> {
    let largest = pool
        .iter()
        .map(|(r, _)| *r)
        .filter(|r| r.short() > 0)
        .max_by_key(|r| r.short())
        .map_or((0, 0), |r| (r.width, r.height));
    let key = |(r, decoder): &(&Rendition, Decoder)| {
        let (width, height) = match r.short() {
            0 => largest,
            _ => (r.width, r.height),
        };
        let short = i64::from(width.min(height));
        let covers = short > 0
            && size.0 > 0.0
            && size.1 > 0.0
            && (size.0 / f64::from(width)).min(size.1 / f64::from(height)) <= 1.0 + SLACK;
        // Newer codecs say more with a bit; older ones take less to decode.
        let family = r.family.map_or(3, |f| f as i64);
        // Thousandths, to compare whole.
        #[allow(clippy::cast_possible_truncation)]
        let rate = -((r.rate * 1000.0) as i64);
        let quality = if decoder.hardware {
            (rate, if family == 3 { 3 } else { 2 - family })
        } else {
            (family, rate)
        };
        (
            !decoder.hardware,
            !covers,
            if covers { short } else { -short },
            quality,
            Reverse(r.bitrate),
            r.main,
        )
    };
    pool.iter().min_by_key(|p| key(p)).map(|(r, _)| *r)
}

/// The codecs that failed since the app started.
pub type Broken = Rc<RefCell<BTreeSet<Family>>>;

/// The choice for one stream.
pub struct Choice {
    main: listing::Media,
    /// The renditions its last snippet named.
    candidates: Vec<Rendition>,
    decoder: Rc<dyn Fn(Family) -> Decoder>,
    broken: Broken,
    /// The largest the picture was, in device pixels.
    size: (f64, f64),
    failed: Vec<String>,
    picked: Option<String>,
    /// Why the listing's own can't play.
    failure: Option<String>,
}

impl Choice {
    pub fn new(
        main: listing::Media,
        decoder: Rc<dyn Fn(Family) -> Decoder>,
        broken: Broken,
    ) -> Choice {
        Choice {
            candidates: candidates(&main, None),
            main,
            decoder,
            broken,
            size: (0.0, 0.0),
            failed: Vec::new(),
            picked: None,
            failure: None,
        }
    }

    /// Takes the renditions a snippet names.
    pub fn list(&mut self, snippet: &ListingSnippet) {
        self.candidates = candidates(&self.main, Some(snippet));
    }

    /// The picture's size: a player that shrinks keeps its rendition.
    pub fn grow(&mut self, size: (f64, f64)) {
        self.size = (self.size.0.max(size.0), self.size.1.max(size.1));
    }

    fn pool(&self) -> Vec<(&Rendition, Decoder)> {
        self.candidates
            .iter()
            .filter(|r| !self.failed.contains(&r.id))
            .filter_map(|r| {
                let mut decoder = r.family.map(|f| (self.decoder)(f)).unwrap_or_default();
                let broken = r.family.is_some_and(|f| self.broken.borrow().contains(&f));
                decoder.supported &= !broken;
                (decoder.supported || r.main).then_some((r, decoder))
            })
            .collect()
    }

    /// What plays. The listing's own once nothing else is left, whether or
    /// not it failed.
    pub fn current(&self) -> Option<&Rendition> {
        let pool = self.pool();
        let picked = pool
            .iter()
            .find(|(r, _)| Some(&r.id) == self.picked.as_ref())
            .map(|(r, _)| *r);
        picked
            .or_else(|| best(&pool, self.size))
            .or_else(|| self.candidates.iter().find(|r| r.main))
    }

    /// Whether what plays has yet to show that it can: the listing's own has
    /// nothing to prove.
    pub fn on_trial(&self) -> bool {
        self.current().is_some_and(|r| !r.main)
    }

    /// Why nothing can play.
    pub fn failure(&self) -> Option<&str> {
        self.current()
            .filter(|r| self.failed.contains(&r.id))
            .and(self.failure.as_deref())
    }

    /// Plays this one, or the choice's own again.
    pub fn pick(&mut self, id: Option<String>) {
        self.picked = id;
    }

    /// Leaves out the one with this id; `codec` when it can't be decoded.
    pub fn fail(&mut self, id: &str, why: &str, codec: bool) {
        let Some(r) = self.candidates.iter().find(|r| r.id == id) else {
            return;
        };
        if self.failed.contains(&r.id) {
            return;
        }
        if r.main {
            self.failure = Some(why.to_owned());
        } else if let Some(family) = r.family.filter(|f| codec && *f != Family::H264) {
            self.broken.borrow_mut().insert(family);
        }
        self.failed.push(r.id.clone());
        if self.picked.as_deref() == Some(id) {
            self.picked = None;
        }
    }

    /// What the menu shows; empty when there is nothing to choose.
    pub fn menu(&self) -> Menu {
        let mut options: Vec<&Rendition> = self.pool().into_iter().map(|(r, _)| r).collect();
        if options.len() < 2 {
            return Menu::default();
        }
        options.sort_by(|a, b| {
            (b.short().cmp(&a.short()))
                .then(b.rate.total_cmp(&a.rate))
                .then(b.main.cmp(&a.main))
        });
        let has = |id: &&String| options.iter().any(|r| r.id == **id);
        let picked = self.picked.as_ref().filter(has).cloned();
        let playing = self.current().map(Rendition::label);
        Menu {
            auto: match playing {
                Some(label) if picked.is_none() => format!("Auto ({label})"),
                _ => "Auto".to_owned(),
            },
            picked,
            options: options
                .into_iter()
                .map(|r| (r.id.clone(), r.label()))
                .collect(),
        }
    }
}

/// The quality menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub auto: String,
    pub picked: Option<String>,
    /// Ids and labels, the largest first.
    pub options: Vec<(String, String)>,
}

/// The media a rendition has while no picture comes of it.
const TRIAL_GIVEN: Duration = Duration::from_secs(1);
const TRIAL_PICTURE: Duration = Duration::from_secs(5);
const TRIAL_MEDIA: Duration = Duration::from_secs(10);

/// Waits for a rendition's first picture.
#[derive(Debug, Default)]
pub struct Trial {
    /// Without media, and with it.
    waiting: Duration,
    holding: Duration,
}

impl Trial {
    /// Counts `elapsed`, with `given` of the stream: why it failed, and
    /// whether for its codec.
    pub fn look(&mut self, elapsed: Duration, given: Duration) -> Option<(&'static str, bool)> {
        if given < TRIAL_GIVEN {
            self.waiting += elapsed;
            (self.waiting >= TRIAL_MEDIA).then_some(("Nothing came of it", false))
        } else {
            self.holding += elapsed;
            (self.holding >= TRIAL_PICTURE).then_some(("It shows no picture", true))
        }
    }
}

#[cfg(test)]
mod tests {
    use strims_proto::network::v1::directory::ListingRendition;

    use super::*;

    const H264: &str = "video/x.strims-units;codecs=\"avc1.64002a,mp4a.40.2\"";
    const HEVC: &str = "video/x.strims-units;codecs=\"hvc1.1.6.L123.B0,mp4a.40.2\"";
    const AV1: &str = "video/x.strims-units;codecs=\"av01.0.08M.08,opus\"";

    fn rendition(name: &str, mime: &str, height: u32, rate: f64) -> ListingRendition {
        ListingRendition {
            swarm_uri: format!("magnet:?xt=urn:{name}&x=1"),
            mime_type: mime.into(),
            width: height * 16 / 9,
            height,
            frame_rate: rate,
            ..Default::default()
        }
    }

    fn choice(hardware: &'static [Family], renditions: Vec<ListingRendition>) -> Choice {
        let main = listing::Media {
            swarm_uri: "magnet:?xt=urn:main".into(),
            mime_type: H264.into(),
        };
        let decoder = move |f| Decoder {
            supported: true,
            hardware: hardware.contains(&f),
        };
        let mut choice = Choice::new(main, Rc::new(decoder), Broken::default());
        choice.list(&ListingSnippet {
            renditions,
            ..Default::default()
        });
        choice
    }

    fn ladder() -> Vec<ListingRendition> {
        vec![
            rendition("hevc", HEVC, 1080, 60.0),
            rendition("main", H264, 1080, 60.0),
            rendition("720", H264, 720, 30.0),
            rendition("480", H264, 480, 30.0),
        ]
    }

    fn id(choice: &Choice) -> &str {
        choice.current().map_or("", |r| r.id.as_str())
    }

    #[test]
    fn only_renditions_that_can_play_are_candidates() {
        let mut renditions = vec![
            rendition("a", "video/mp4", 720, 30.0),
            rendition("b", "video/x.strims-units", 720, 30.0),
            rendition("c", "video/x.strims-units;codecs=\"vp09.00\"", 720, 30.0),
            rendition("d", H264, 0, 30.0),
            rendition("e", H264, 720, 30.0),
            rendition("e", H264, 480, 30.0),
        ];
        let c = choice(&[], renditions.clone());
        let ids: Vec<_> = c.candidates.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["urn:e", "urn:main"]);
        renditions.extend((0..99).map(|i| rendition(&i.to_string(), H264, 720, 30.0)));
        let c = choice(&[], renditions);
        assert_eq!(c.candidates.len(), MAX_CANDIDATES);
        assert!(c.candidates.iter().any(|r| r.main));
    }

    #[test]
    fn the_smallest_that_covers_the_picture_plays_and_stays() {
        let mut c = choice(&[], ladder());
        c.grow((640.0, 360.0));
        assert_eq!(id(&c), "urn:480");
        c.grow((1280.0, 720.0));
        assert_eq!(id(&c), "urn:720");
        c.grow((3840.0, 2160.0));
        assert_eq!(id(&c), "urn:main");
        c.grow((640.0, 360.0));
        assert_eq!(id(&c), "urn:main");
    }

    #[test]
    fn what_the_hardware_decodes_comes_first() {
        let mut c = choice(&[Family::Hevc, Family::Av1], ladder());
        c.grow((640.0, 360.0));
        assert_eq!(id(&c), "urn:hevc");
        let mut all = ladder();
        all.push(rendition("av1", AV1, 1080, 60.0));
        assert_eq!(
            id(&choice(&[Family::H264, Family::Hevc, Family::Av1], all)),
            "urn:av1"
        );
    }

    #[test]
    fn a_rendition_that_fails_gives_way_to_the_next() {
        let mut c = choice(&[Family::Hevc], ladder());
        c.grow((1920.0, 1080.0));
        c.pick(Some("urn:hevc".into()));
        assert!(c.on_trial());
        c.fail("urn:hevc", "no", true);
        assert!(!c.on_trial());
        assert_eq!((id(&c), c.menu().picked), ("urn:main", None));
        assert!(c.broken.borrow().contains(&Family::Hevc));
        c.fail("urn:main", "broken", true);
        assert_eq!((id(&c), c.failure()), ("urn:720", None));
        c.fail("urn:720", "no", true);
        c.fail("urn:480", "no", true);
        assert_eq!((id(&c), c.failure()), ("urn:main", Some("broken")));
    }

    #[test]
    fn the_menu_names_what_plays() {
        let mut c = choice(&[], ladder());
        c.grow((1280.0, 720.0));
        let menu = c.menu();
        assert_eq!(menu.auto, "Auto (720p H.264)");
        let labels: Vec<_> = menu.options.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(
            labels,
            ["1080p60 H.264", "1080p60 HEVC", "720p H.264", "480p H.264"]
        );
        c.pick(Some("urn:480".into()));
        assert_eq!(id(&c), "urn:480");
        assert_eq!(c.menu().auto, "Auto");
        assert_eq!(choice(&[], Vec::new()).menu(), Menu::default());
    }

    #[test]
    fn a_trial_waits_for_media_then_for_a_picture() {
        let second = Duration::from_secs(1);
        let mut none = Trial::default();
        assert!((0..9).all(|_| none.look(second, Duration::ZERO).is_none()));
        assert_eq!(none.look(second, Duration::ZERO).map(|f| f.1), Some(false));
        let mut dark = Trial::default();
        assert!((0..4).all(|_| dark.look(second, second).is_none()));
        assert_eq!(dark.look(second, second).map(|f| f.1), Some(true));
    }
}
