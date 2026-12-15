// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Stream:viewer profiles: the streams a run publishes and how its viewers
//! split across them.
//!
//! A spec is comma-separated items; a profile file holds one item a line,
//! `#` starting a comment and a word after an item naming its stream:
//!
//! ```text
//! RATE[xN]:W         N streams (1 by default) of weight W each
//! RATE[xN]=V         N streams of V fixed viewers each
//! zipf:N:S@RATE      N streams weighted by Zipf(S): 1000/k^S for the kth
//! ```
//!
//! A rate is bits per second with an optional `k`, `M` or `G`, decimals
//! allowed where the product is whole (`500k`, `1.5M`, `6M`).

use std::fmt::Write as _;
use std::path::Path;

/// The most streams a profile has: a relay carries at most this many
/// swarms (infra/pkg/fleet's `MaxSwarms`, autoseed's `max_seeds`).
pub const MAX_STREAMS: usize = 8;

/// A run's streams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub streams: Vec<Stream>,
}

/// One stream of a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub name: Option<String>,
    /// The stream's rate in bits per second.
    pub bitrate_bps: u64,
    pub share: Share,
}

/// How a stream takes viewers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// Its weight among the weighted streams: its share of the ramping
    /// viewers.
    Weight(u32),
    /// A fixed count of viewers, joined in the first step and held.
    Fixed(u32),
}

/// Why a profile was refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProfileError {
    #[error("profile item {0:?}: {1}")]
    Item(String, &'static str),
    #[error(
        "a profile of {0} streams: a relay carries at most {MAX_STREAMS} swarms (infra/pkg/fleet's MaxSwarms)"
    )]
    TooMany(usize),
    #[error("a profile without streams")]
    Empty,
    #[error("a profile without a weighted stream: the ramp has nothing to grow")]
    NoWeighted,
    #[error("reading profile {0}: {1}")]
    Read(String, String),
}

impl Profile {
    /// A profile from `streams`, refused past [`MAX_STREAMS`] or without a
    /// weighted stream.
    pub fn new(streams: Vec<Stream>) -> Result<Profile, ProfileError> {
        if streams.is_empty() {
            return Err(ProfileError::Empty);
        }
        if streams.len() > MAX_STREAMS {
            return Err(ProfileError::TooMany(streams.len()));
        }
        if !streams.iter().any(|s| matches!(s.share, Share::Weight(_))) {
            return Err(ProfileError::NoWeighted);
        }
        Ok(Profile { streams })
    }

    /// `arg` as a profile: the file at that path where one exists, else a
    /// spec.
    pub fn parse_arg(arg: &str) -> Result<Profile, ProfileError> {
        let path = Path::new(arg);
        if path.is_file() {
            let text = std::fs::read_to_string(path)
                .map_err(|e| ProfileError::Read(arg.to_owned(), e.to_string()))?;
            Profile::parse_file(&text)
        } else {
            Profile::parse(arg)
        }
    }

    /// A spec: comma-separated items, unnamed.
    pub fn parse(spec: &str) -> Result<Profile, ProfileError> {
        let mut streams = Vec::new();
        for item in spec.split(',') {
            streams.extend(item_streams(item.trim(), None)?);
        }
        Profile::new(streams)
    }

    /// A profile file's text: one item a line, a word after it naming its
    /// streams, `#` starting a comment.
    pub fn parse_file(text: &str) -> Result<Profile, ProfileError> {
        let mut streams = Vec::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let mut words = line.split_whitespace();
            let item = words.next().unwrap_or_default();
            let name = words.next().map(str::to_owned);
            if words.next().is_some() {
                return Err(ProfileError::Item(
                    line.to_owned(),
                    "more than an item and its name",
                ));
            }
            streams.extend(item_streams(item, name)?);
        }
        Profile::new(streams)
    }

    /// The spec naming this profile's load: every stream in order, runs of
    /// alike streams as `RATExN`, weights over their greatest common
    /// divisor, names left out. Profiles of one load have one spec.
    pub fn canonical(&self) -> String {
        let g = self
            .streams
            .iter()
            .filter_map(|s| match s.share {
                Share::Weight(w) => Some(w),
                Share::Fixed(_) => None,
            })
            .fold(0, gcd)
            .max(1);
        let mut out = String::new();
        let mut i = 0;
        while let Some(s) = self.streams.get(i) {
            let n = self
                .streams
                .iter()
                .skip(i)
                .take_while(|t| t.bitrate_bps == s.bitrate_bps && t.share == s.share)
                .count();
            if !out.is_empty() {
                out.push(',');
            }
            out.push_str(&rate_text(s.bitrate_bps));
            if n > 1 {
                let _ = write!(out, "x{n}");
            }
            let _ = match s.share {
                Share::Weight(w) => write!(out, ":{}", w / g),
                Share::Fixed(v) => write!(out, "={v}"),
            };
            i += n;
        }
        out
    }

    /// The viewers of the fixed streams, in all.
    pub fn fixed_viewers(&self) -> u32 {
        self.streams
            .iter()
            .map(|s| match s.share {
                Share::Fixed(v) => v,
                Share::Weight(_) => 0,
            })
            .sum()
    }

    /// The streams' rates summed, in bits per second.
    pub fn total_bps(&self) -> u64 {
        self.streams.iter().map(|s| s.bitrate_bps).sum()
    }

    /// An allocator of this profile's weighted viewers, none allocated.
    pub fn allocator(&self) -> Allocator {
        Allocator {
            weights: self
                .streams
                .iter()
                .map(|s| match s.share {
                    Share::Weight(w) => u64::from(w),
                    Share::Fixed(_) => 0,
                })
                .collect(),
            counts: vec![0; self.streams.len()],
            total: 0,
        }
    }
}

/// Gives a profile's weighted viewers their streams one at a time, each
/// stream's count within one of its share at every total (Balinski and
/// Young's quota method): among the streams below their share of the next
/// total, the one of the most weight per viewer it would then have, ties
/// to the lower stream.
#[derive(Clone, Debug)]
pub struct Allocator {
    weights: Vec<u64>,
    counts: Vec<u64>,
    total: u64,
}

impl Allocator {
    /// The stream of the next weighted viewer, by its place in the profile.
    pub fn assign(&mut self) -> usize {
        let sum: u64 = self.weights.iter().sum();
        let next = self.total + 1;
        let mut best: Option<usize> = None;
        for (i, (&w, &c)) in self.weights.iter().zip(&self.counts).enumerate() {
            // Below its share of the next total: c < next * w / sum.
            if w == 0 || u128::from(c) * u128::from(sum) >= u128::from(next) * u128::from(w) {
                continue;
            }
            best = match best {
                // w / (c + 1) against the best's, cross-multiplied.
                Some(b)
                    if u128::from(w) * u128::from(self.counts.get(b).copied().unwrap_or(0) + 1)
                        <= u128::from(self.weights.get(b).copied().unwrap_or(0))
                            * u128::from(c + 1) =>
                {
                    Some(b)
                }
                _ => Some(i),
            };
        }
        // Some weighted stream is always below its share of the next total.
        let i = best.unwrap_or(0);
        if let Some(c) = self.counts.get_mut(i) {
            *c += 1;
        }
        self.total = next;
        i
    }

    /// The weighted viewers given each stream so far, by its place in the
    /// profile; 0 for a fixed stream.
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The streams one item makes.
fn item_streams(item: &str, name: Option<String>) -> Result<Vec<Stream>, ProfileError> {
    let bad = |why| ProfileError::Item(item.to_owned(), why);
    if let Some(rest) = item.strip_prefix("zipf:") {
        let (shape, rate) = rest.split_once('@').ok_or(bad("zipf takes N:S@RATE"))?;
        let (n, s) = shape.split_once(':').ok_or(bad("zipf takes N:S@RATE"))?;
        let n: usize = n.parse().map_err(|_| bad("zipf's N is a count"))?;
        if n > MAX_STREAMS {
            return Err(ProfileError::TooMany(n));
        }
        let s: f64 = s.parse().map_err(|_| bad("zipf's S is a number"))?;
        if n == 0 || !(0.0..=8.0).contains(&s) {
            return Err(bad("zipf takes 1 or more streams and S from 0 to 8"));
        }
        let bitrate_bps = parse_rate(rate).ok_or(bad("not a rate"))?;
        return Ok((1..=n)
            .map(|k| Stream {
                name: name.clone(),
                bitrate_bps,
                share: Share::Weight(zipf_weight(k, s)),
            })
            .collect());
    }
    let (head, share) = if let Some((head, w)) = item.split_once(':') {
        let w: u32 = w.parse().map_err(|_| bad("a weight is a count"))?;
        if w == 0 {
            return Err(bad(
                "a weight is at least 1; fix a stream's viewers with =V",
            ));
        }
        (head, Share::Weight(w))
    } else if let Some((head, v)) = item.split_once('=') {
        (
            head,
            Share::Fixed(v.parse().map_err(|_| bad("fixed viewers are a count"))?),
        )
    } else {
        return Err(bad("an item is RATE[xN]:W, RATE[xN]=V or zipf:N:S@RATE"));
    };
    let (rate, n) = match head.split_once('x') {
        Some((rate, n)) => (
            rate,
            n.parse::<usize>().map_err(|_| bad("xN takes a count"))?,
        ),
        None => (head, 1),
    };
    if n == 0 {
        return Err(bad("xN takes 1 or more"));
    }
    if n > MAX_STREAMS {
        return Err(ProfileError::TooMany(n));
    }
    let bitrate_bps = parse_rate(rate).ok_or(bad("not a rate"))?;
    Ok(vec![
        Stream {
            name,
            bitrate_bps,
            share
        };
        n
    ])
}

/// The kth of Zipf(s)'s weights, the first 1000.
// Weights are whole: a stream's share is its weight's, and 1000 keeps the
// rounding under 0.1 % of the first's.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn zipf_weight(k: usize, s: f64) -> u32 {
    let k = u32::try_from(k).unwrap_or(u32::MAX);
    ((1000.0 / f64::from(k).powf(s)).round() as u32).max(1)
}

/// `text` as bits per second: digits, an optional fraction, and an
/// optional k, M or G; None where it isn't, or isn't whole.
fn parse_rate(text: &str) -> Option<u64> {
    let (num, scale) = if let Some(num) = text.strip_suffix(['k', 'K']) {
        (num, 1_000u128)
    } else if let Some(num) = text.strip_suffix('M') {
        (num, 1_000_000)
    } else if let Some(num) = text.strip_suffix('G') {
        (num, 1_000_000_000)
    } else {
        (text, 1)
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits: u128 = format!("{whole}{frac}").parse().ok()?;
    let div = 10u128.checked_pow(u32::try_from(frac.len()).ok()?)?;
    let bps = digits.checked_mul(scale)?;
    if bps % div != 0 || bps == 0 {
        return None;
    }
    u64::try_from(bps / div).ok()
}

/// `bps` in its largest unit that keeps it whole.
fn rate_text(bps: u64) -> String {
    for (div, unit) in [(1_000_000_000, "G"), (1_000_000, "M"), (1_000, "k")] {
        if bps.is_multiple_of(div) {
            return format!("{}{unit}", bps / div);
        }
    }
    bps.to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn weighted(bitrate_bps: u64, w: u32) -> Stream {
        Stream {
            name: None,
            bitrate_bps,
            share: Share::Weight(w),
        }
    }

    #[test]
    fn spec_and_file_forms_parse_alike() {
        let spec = Profile::parse("6M:50,3Mx2:10,1M=20").unwrap();
        let file =
            Profile::parse_file("# skewed\n6M:50\n3Mx2:10\n\n1M=20  # background\n").unwrap();
        assert_eq!(spec, file);
        assert_eq!(
            spec.streams,
            vec![
                weighted(6_000_000, 50),
                weighted(3_000_000, 10),
                weighted(3_000_000, 10),
                Stream {
                    name: None,
                    bitrate_bps: 1_000_000,
                    share: Share::Fixed(20)
                },
            ]
        );
        let named = Profile::parse_file("6M:1 main\n500k=3 side\n").unwrap();
        assert_eq!(named.streams[0].name.as_deref(), Some("main"));
        assert_eq!(named.streams[1].name.as_deref(), Some("side"));
    }

    #[test]
    fn canonical_specs_round_trip_and_name_one_load() {
        for spec in [
            "6M:1",
            "6Mx4:1",
            "6M:5,3M:2,3M:1,1M=20",
            "1500k:3,250k=0",
            "zipf:8:1.0@6M",
            "zipf:3:0@500k,2M=4",
            "123456:7",
        ] {
            let p = Profile::parse(spec).unwrap();
            let c = p.canonical();
            assert_eq!(Profile::parse(&c).unwrap(), Profile::parse(&c).unwrap());
            assert_eq!(Profile::parse(&c).unwrap().canonical(), c, "{spec}");
            assert_eq!(
                Profile::parse(&c).unwrap().total_bps(),
                p.total_bps(),
                "{spec}"
            );
        }
        assert_eq!(
            Profile::parse("6M:50,3M:10,3M:5").unwrap().canonical(),
            "6M:10,3M:2,3M:1"
        );
        assert_eq!(
            Profile::parse("6000k:2,6M:2").unwrap().canonical(),
            "6Mx2:1"
        );
        assert_eq!(
            Profile::parse("zipf:3:1@1.5M").unwrap().canonical(),
            "1500k:1000,1500k:500,1500k:333"
        );
        assert_eq!(
            Profile::parse("6M:1").unwrap().canonical(),
            Profile::parse_file("6M:3 x").unwrap().canonical()
        );
    }

    #[test]
    fn every_weighted_stream_stays_within_one_of_its_share() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut rand = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..400 {
            let k = 1 + rand(MAX_STREAMS as u64) as usize;
            let mut streams: Vec<Stream> = (0..k)
                .map(|_| {
                    let cap = [3, 60, 1000][rand(3) as usize];
                    weighted(1_000_000, 1 + rand(cap) as u32)
                })
                .collect();
            if k > 1 && rand(2) == 0 {
                streams[0].share = Share::Fixed(rand(30) as u32);
            }
            let fixed: Vec<bool> = streams
                .iter()
                .map(|s| matches!(s.share, Share::Fixed(_)))
                .collect();
            let p = Profile::new(streams).unwrap();
            let weights: Vec<u64> = p
                .streams
                .iter()
                .map(|s| {
                    if let Share::Weight(w) = s.share {
                        u64::from(w)
                    } else {
                        0
                    }
                })
                .collect();
            let sum: u64 = weights.iter().sum();
            let mut a = p.allocator();
            for n in 1..=500u64 {
                let i = a.assign();
                assert!(!fixed[i], "a fixed stream took a weighted viewer");
                for (c, w) in a.counts().iter().zip(&weights) {
                    // floor(n w / sum) <= c <= ceil(n w / sum)
                    assert!(c * sum + sum > n * w, "{c} of {n} at weight {w}/{sum}");
                    assert!(c * sum < n * w + sum, "{c} of {n} at weight {w}/{sum}");
                }
            }
        }
    }

    #[test]
    fn fixed_streams_hold_their_count() {
        let p = Profile::parse("6M:1,1M=20,500k=3").unwrap();
        assert_eq!(p.fixed_viewers(), 23);
        let mut a = p.allocator();
        for _ in 0..100 {
            assert_eq!(a.assign(), 0);
        }
        assert_eq!(a.counts(), &[100, 0, 0]);
    }

    #[test]
    fn profiles_past_the_relays_swarms_or_without_weight_are_refused() {
        assert_eq!(Profile::parse("6Mx9:1"), Err(ProfileError::TooMany(9)));
        assert_eq!(Profile::parse("zipf:9:1@6M"), Err(ProfileError::TooMany(9)));
        assert_eq!(
            Profile::parse("6Mx4:1,6Mx5=1"),
            Err(ProfileError::TooMany(9))
        );
        assert!(
            Profile::parse("zipf:9:1@6M")
                .unwrap_err()
                .to_string()
                .contains("MaxSwarms")
        );
        assert_eq!(Profile::parse("6M=10"), Err(ProfileError::NoWeighted));
        assert_eq!(Profile::parse_file("# nothing\n"), Err(ProfileError::Empty));
        for bad in [
            "6M",
            "6M:0",
            "6m:1",
            "x:1",
            "6Mx0:1",
            "1.5:1",
            "0:1",
            "zipf:2@6M",
            "6M:1 main",
        ] {
            assert!(
                matches!(Profile::parse(bad), Err(ProfileError::Item(..))),
                "{bad}"
            );
        }
    }

    #[test]
    fn rates_read_their_units() {
        assert_eq!(parse_rate("500k"), Some(500_000));
        assert_eq!(parse_rate("6M"), Some(6_000_000));
        assert_eq!(parse_rate("6000k"), Some(6_000_000));
        assert_eq!(parse_rate("1.5M"), Some(1_500_000));
        assert_eq!(parse_rate("2G"), Some(2_000_000_000));
        assert_eq!(parse_rate("1.5"), None);
        assert_eq!(rate_text(1_500_000), "1500k");
        assert_eq!(rate_text(123_456), "123456");
    }
}
