// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The upload meter's corpus runs (hack/meter-corpus): one test whose
//! scenario the knobs name, a measurement that checks soundness alone, so a
//! starved or congested swarm is a run like any other.
//!
//! `STRIMS_SIM_CORPUS=<family>` picks it; every family has no upload limits,
//! send buffers and the adaptive seed over [`STRIPES`] stripes.
//!
//! - `star`: [`calibration::calibration_star`] from the `STRIMS_SIM_CAL_*`
//!   knobs.
//! - `residential`: `STRIMS_SIM_VIEWERS` (default 16) residential viewers of
//!   a Chicago seed in a random mesh.
//! - `super-peer`: `residential` plus a datacenter viewer.
//! - `cable`: [`wan_cable_seed_scenario`], by its knobs.
//! - `mobile`: North American viewers on the accesses
//!   `STRIMS_SIM_CORPUS_ACCESS=<access>:<n>,...` counts.
//! - `renditions`: a swarm per encoder of `STRIMS_SIM_CORPUS_KBIT`, all from
//!   one seed, `STRIMS_SIM_VIEWERS` viewers split among them in turn.
//! - `two-streams`: `residential` and a second swarm from the same seed to a
//!   share of the viewers.
//! - `seed-and-relay`: `residential` whose first viewers seed a swarm each,
//!   watched by a share of the other viewers.
//!
//! The settings, each applied where named:
//!
//! - `STRIMS_SIM_CORPUS_KBIT=<kbit><c|v>[,...]`: each swarm's encoder
//!   ([`Encoder::parse`]), signed early ([`SIGN`]) in [`CHUNK`]-byte chunks,
//!   its window the power of two of them that holds at least as long as
//!   [`WAN_WINDOW`] does at [`WAN_RATE`]. The first is the first swarm's; in
//!   `two-streams` and `seed-and-relay` the second is every further swarm's.
//! - `STRIMS_SIM_CORPUS_SEED_UP_MBIT`: the first swarm's seed's uplink (not
//!   `star`'s, which `STRIMS_SIM_CAL_SEED_UP_MBIT` sets).
//! - `STRIMS_SIM_CORPUS_SEED_ACCESS`: its access, `cable` by default (not
//!   `star`'s or `cable`'s).
//! - `STRIMS_SIM_CORPUS_VARY=1`: `residential` and `super-peer` with other
//!   apps' uploads that come and go ([`varying`]).
//! - `STRIMS_SIM_CORPUS_SECOND=<watch %>:<seeds>` (default `50:1`): the share
//!   of viewers that watch each further swarm, and how many viewers seed one
//!   (`seed-and-relay`; `two-streams` takes the share alone).
//! - `STRIMS_SIM_CORPUS_CROSS=1` (`seed-and-relay`, two seeds or more): each
//!   further swarm's seed also watches every other further swarm, and so
//!   takes part in three or more.
//! - `STRIMS_SIM_CORPUS_SECOND_UP_MBIT`: those seeds' uplinks.
//! - `STRIMS_SIM_CORPUS_SECOND_ACCESS`: their access, `cable` by default.
//! - `STRIMS_SIM_CORPUS_ACCESS=<access>:<n>,...`: the viewers of
//!   `renditions`, `two-streams` and `seed-and-relay` are on these accesses,
//!   as many as the counts say, in place of `STRIMS_SIM_VIEWERS` residential
//!   ones; `mobile`'s mix.
//! - `STRIMS_SIM_CORPUS_LATE=<every>:<s>`: every `every`-th host that seeds no
//!   swarm arrives late, in turn over the first `s` seconds of the first
//!   swarm's stream ([`HostSpec::arrive_at`]), the links as they are.
//!
//! - `STRIMS_SIM_CORPUS_PHASE_MS=<ms>` (default 0): the run's epoch phase.
//!   Every host's clock is off true time by whole [`EXTRACT_GRID`]s besides,
//!   so that an extracted file tells no host by its clock.
//!
//! The sweep's own `STRIMS_SIM_UP_SCALE` and `STRIMS_SIM_COMPETE` reach any
//! host of these. Its `STRIMS_SIM_CHURN` and `STRIMS_SIM_DEPART` act on the
//! first swarm's viewers alone: rendition 0's of `renditions`; every viewer
//! of `two-streams`, so of the second swarm too; and of `seed-and-relay`
//! every viewer, the further swarms' seeds among them.
//!
//! A run that ends prints `CORPUS_COMPETING <json>`: by host, the
//! `[start, stop]` ms from the first swarm's start of its competing uploads.
//!
//! With `STRIMS_SIM_CORPUS_LINK=<path>` it writes, for each of those hosts,
//! `{"<host>": [[t_ms, link_bps], ...]}` to `<path>`: at each of its rows of
//! the `meter_samples` table, in their order, what its link could carry for
//! it with the competing uploads' bytes on it too
//! ([`Report::ideal_upload_at`], one sharer), where the row's `avail_bps` is
//! what they left it; `null` where that has none. It changes nothing of the
//! run.

use strims_sim::meter_capture::EXTRACT_GRID;

use super::*;

/// The signing of every corpus stream.
const SIGN: &str = "u8,t300";
/// Its chunk size.
const CHUNK: usize = 4096;
/// A corpus stream's time.
const STREAM: (u64, u64) = (5, 65);

fn set(name: &str) -> Option<String> {
    knob::<String>(name)
}

fn bytes_per_sec(name: &str) -> Option<u64> {
    knob::<f64>(name).map(|mbit| (mbit * 125_000.0) as u64)
}

/// `STRIMS_SIM_CORPUS_KBIT`'s encoders.
fn encoders() -> Vec<Encoder> {
    let list = set("STRIMS_SIM_CORPUS_KBIT").unwrap_or_else(|| "2000c".to_owned());
    list.split(',')
        .map(|e| Encoder::parse(e.trim()).unwrap())
        .collect()
}

/// The encoder of swarm `i`: its own, else the last.
fn encoder(all: &[Encoder], i: usize) -> Encoder {
    all[i.min(all.len() - 1)]
}

/// `sw` streaming `e` (see the module docs).
fn media(sw: SwarmSpec, e: Encoder) -> SwarmSpec {
    let window = WAN_WINDOW as u64 * KIB * e.rate() / WAN_RATE / CHUNK as u64;
    let sign = Sign::parse(SIGN).unwrap().unwrap();
    sw.with_chunk_size(CHUNK)
        .with_media(e, sign)
        .with_live_window((window as usize).max(64).next_power_of_two())
}

/// `s` with its first swarm streaming `e`.
fn first_media(mut s: Scenario, e: Encoder) -> Scenario {
    let sw = s.swarms.remove(0);
    s.swarms.insert(0, media(sw, e));
    s
}

/// `STRIMS_SIM_CORPUS_SECOND`'s share of viewers (percent) and seeds.
fn second() -> (usize, usize) {
    let v = set("STRIMS_SIM_CORPUS_SECOND").unwrap_or_else(|| "50:1".to_owned());
    let (share, seeds) = v.split_once(':').unwrap_or((&v, "1"));
    (share.parse().unwrap(), seeds.parse().unwrap())
}

/// `share` percent of `of`, spread over it, one at least.
fn watchers(of: &[HostIx], share: usize) -> Vec<HostIx> {
    let n = (of.len() * share).div_ceil(100).clamp(1, of.len());
    (0..n).map(|i| of[i * of.len() / n]).collect()
}

fn access(name: &str) -> Access {
    match name {
        "cable" => Access::Cable,
        "fiber" => Access::Fiber,
        "dsl" => Access::Dsl,
        "lte" => Access::Lte,
        "starlink" => Access::Starlink,
        "datacenter" => Access::Datacenter,
        a => panic!("{a} is no access"),
    }
}

fn corpus_seed_site() -> Site {
    let kind = set("STRIMS_SIM_CORPUS_SEED_ACCESS");
    Site::new(City::Chicago, access(kind.as_deref().unwrap_or("cable")))
}

fn viewer_count(default: usize) -> usize {
    knob("STRIMS_SIM_VIEWERS").unwrap_or(default)
}

/// `STRIMS_SIM_CORPUS_ACCESS`'s viewers in `cities`, if set.
fn mixed_sites(seed: u64, cities: &[(City, u32)]) -> Option<Vec<Site>> {
    set("STRIMS_SIM_CORPUS_ACCESS").map(|mix| mix_sites(&mix, seed, cities))
}

/// The viewers of `<access>:<n>,...` in `cities`.
fn mix_sites(mix: &str, seed: u64, cities: &[(City, u32)]) -> Vec<Site> {
    let mut sites = Vec::new();
    for (i, part) in mix.split(',').enumerate() {
        let (kind, n) = part.split_once(':').unwrap();
        let n = n.parse().unwrap();
        sites.extend(viewer_sites(
            seed + i as u64,
            n,
            cities,
            &[(access(kind), 1)],
        ));
    }
    sites
}

/// A multi-swarm family's viewers: `STRIMS_SIM_CORPUS_ACCESS`'s, else
/// `default` residential ones.
fn audience(seed: u64, default: usize) -> Vec<Site> {
    mixed_sites(seed, &atlantic())
        .unwrap_or_else(|| viewer_sites(seed, viewer_count(default), &atlantic(), RESIDENTIAL))
}

/// `STRIMS_SIM_CORPUS_LATE`'s arrivals.
fn late(s: &mut Scenario) {
    let Some(v) = set("STRIMS_SIM_CORPUS_LATE") else {
        return;
    };
    let (every, over) = v.split_once(':').unwrap();
    arrive_late(s, every.parse().unwrap(), over.parse().unwrap());
}

/// Every `every`-th host of `s` that seeds no swarm arrives late, in turn
/// over the first `over` seconds of the first swarm's stream.
fn arrive_late(s: &mut Scenario, every: usize, over: u64) {
    let seeds: Vec<HostIx> = s.swarms.iter().map(|w| w.seed).collect();
    let viewers: Vec<HostIx> = (0..s.hosts.len())
        .filter(|h| s.in_swarms(*h) && !seeds.contains(h))
        .collect();
    let late: Vec<HostIx> = viewers
        .iter()
        .copied()
        .skip(every - 1)
        .step_by(every)
        .collect();
    let start = s.swarms[0].start;
    let n = late.len() as u32;
    for (k, h) in late.into_iter().enumerate() {
        s.hosts[h].arrive_at = Some(start + secs(over) * (k as u32 + 1) / n);
    }
}

/// A corpus seed and viewers at `sites` in a random mesh.
fn meshed(name: &str, seed: u64, sites: &[Site]) -> Streaming {
    let site = corpus_seed_site();
    wan(name, seed, site, sites, PushMode::Hybrid, STREAM)
}

fn residential(name: &str, seed: u64) -> Streaming {
    let sites = viewer_sites(seed, viewer_count(16), &atlantic(), RESIDENTIAL);
    meshed(name, seed, &sites)
}

fn mobile(seed: u64) -> Streaming {
    let na = north_america();
    let sites = mixed_sites(seed, &na).unwrap_or_else(|| {
        [(Access::Lte, 6), (Access::Cable, 6)]
            .iter()
            .enumerate()
            .flat_map(|(i, &(a, n))| viewer_sites(seed + i as u64, n, &na, &[(a, 1)]))
            .collect()
    });
    meshed("meter_mobile", seed, &sites)
}

/// A swarm per encoder from one seed, `n` viewers split among them.
fn meter_renditions(seed: u64, all: &[Encoder]) -> Scenario {
    let mut s = Scenario::new("meter_renditions");
    let mut rng = det_rng(seed);
    let seed_host = s.host_at("seed", corpus_seed_site());
    let vs = s.hosts_at("v", &audience(seed, 12));
    assert!(vs.len() >= all.len(), "a viewer a rendition at least");
    for (i, &e) in all.iter().enumerate() {
        let own: Vec<HostIx> = vs.iter().copied().skip(i).step_by(all.len()).collect();
        let hosts = [&[seed_host], &own[..]].concat();
        random_mesh(&mut s, &mut rng, &hosts, 3, 0.4);
        let sw = SwarmSpec::live(seed_host, own, WAN_RATE, secs(STREAM.0), secs(STREAM.1))
            .with_push_mode(PushMode::Hybrid);
        s.swarm(media(sw, e));
    }
    s.duration = secs(STREAM.1 + 10);
    s
}

/// A further swarm from `from` to `to`, each linked to it.
fn add_swarm(s: &mut Scenario, from: HostIx, to: Vec<HostIx>, e: Encoder) {
    for &w in &to {
        let linked =
            |l: &strims_sim::LinkSpec| (l.from, l.to) == (w, from) || (l.from, l.to) == (from, w);
        if !s.links.iter().any(linked) {
            s.link(w, from, Transport::Tcp);
        }
    }
    let sw = SwarmSpec::live(from, to, WAN_RATE, secs(STREAM.0), secs(STREAM.1))
        .with_push_mode(PushMode::Hybrid);
    s.swarm(media(sw, e));
}

fn seed_and_relays(seed: u64, all: &[Encoder]) -> Scenario {
    let m = meshed("meter_seed_and_relay", seed, &audience(seed, 16));
    let (share, seeds) = second();
    assert!(
        seeds >= 1 && seeds < m.viewers.len(),
        "STRIMS_SIM_CORPUS_SECOND: {seeds} seeds of {} viewers",
        m.viewers.len()
    );
    let cross = knob::<u32>("STRIMS_SIM_CORPUS_CROSS") == Some(1);
    assert!(
        !cross || seeds >= 2,
        "STRIMS_SIM_CORPUS_CROSS: one further seed"
    );
    let (second_seeds, others) = m.viewers.split_at(seeds);
    let mut s = first_media(m.s, encoder(all, 0));
    let up = bytes_per_sec("STRIMS_SIM_CORPUS_SECOND_UP_MBIT");
    for (i, &from) in second_seeds.iter().enumerate() {
        let kind = set("STRIMS_SIM_CORPUS_SECOND_ACCESS");
        let site = Site::new(City::NewYork, access(kind.as_deref().unwrap_or("cable")));
        s.hosts[from].site = Some(up.map_or(site, |up| site.with_up(up)));
        // Each starts its watchers elsewhere, so a share leaves some others.
        let mut of = others.to_vec();
        of.rotate_left(i * others.len() / seeds);
        let mut to = watchers(&of, share);
        if cross {
            to.extend(second_seeds.iter().copied().filter(|&h| h != from));
        }
        add_swarm(&mut s, from, to, encoder(all, 1));
    }
    s
}

fn meter_corpus_scenario(seed: u64) -> Scenario {
    let family = set("STRIMS_SIM_CORPUS").expect("STRIMS_SIM_CORPUS names a family");
    let all = encoders();
    let vary = knob::<u32>("STRIMS_SIM_CORPUS_VARY") == Some(1);
    assert!(
        !vary || matches!(family.as_str(), "residential" | "super-peer"),
        "STRIMS_SIM_CORPUS_VARY takes residential or super-peer"
    );
    let first = |s| first_media(s, encoder(&all, 0));
    let ends = |m: Streaming| if vary { varying(m) } else { m.s };
    let mut s = match family.as_str() {
        "star" => first(calibration::calibration_star(&calibration_settings())),
        "residential" => first(ends(residential("meter_residential", seed))),
        "super-peer" => {
            let mut sites = viewer_sites(seed, viewer_count(16), &atlantic(), RESIDENTIAL);
            sites.push(Site::new(City::NewYork, Access::Datacenter));
            first(ends(meshed("meter_super_peer", seed, &sites)))
        }
        "cable" => first(wan_cable_seed_scenario(seed)),
        "mobile" => first(mobile(seed).s),
        "renditions" => meter_renditions(seed, &all),
        "two-streams" => {
            let m = meshed("meter_two_streams", seed, &audience(seed, 16));
            let (from, to) = (m.seed, watchers(&m.viewers, second().0));
            let mut s = first(m.s);
            add_swarm(&mut s, from, to, encoder(&all, 1));
            s
        }
        "seed-and-relay" => seed_and_relays(seed, &all),
        f => panic!("STRIMS_SIM_CORPUS={f}: no family"),
    };
    // `calibration_star` takes its uplinks from its own knobs and has no
    // limits.
    if family != "star" {
        if let Some(up) = bytes_per_sec("STRIMS_SIM_CORPUS_SEED_UP_MBIT") {
            let h = s.swarms[0].seed;
            s.hosts[h].site = s.hosts[h].site.map(|site| site.with_up(up));
        }
        s = uncapped(striped(s, STRIPES, ADAPTIVE));
        if vary {
            s = windowed(s);
        }
    }
    late(&mut s);
    let phase = knob::<u64>("STRIMS_SIM_CORPUS_PHASE_MS").unwrap_or(0);
    s.epoch_phase = Some(Duration::from_millis(phase));
    s.clock_grid = Some(EXTRACT_GRID);
    let window = s.swarms.iter().map(|w| w.options.live_window).max();
    s.invariants = Invariants {
        // Starved swarms fill their queues to ppspp's own cap.
        max_data_queue: Some(strims_ppspp::DATA_QUEUE_CAP),
        ..Invariants::for_window(window.unwrap_or(WAN_WINDOW))
    };
    s
}

fn check_meter_corpus(r: &Report) -> Result<(), String> {
    let start = r
        .scenario
        .swarms
        .first()
        .map_or(Duration::ZERO, |s| s.start);
    let from_start = |t: Duration| t.as_millis() as i64 - start.as_millis() as i64;
    let competing: BTreeMap<String, Vec<(i64, i64)>> = r
        .scenario
        .hosts
        .iter()
        .enumerate()
        .filter(|(_, h)| !h.competing.is_empty())
        .map(|(i, h)| {
            let uploads = h
                .competing
                .iter()
                .map(|c| (from_start(c.start), from_start(c.stop)))
                .collect();
            (i.to_string(), uploads)
        })
        .collect();
    println!("CORPUS_COMPETING {}", serde_json::json!(competing));
    if let Some(path) = set("STRIMS_SIM_CORPUS_LINK") {
        let link = link_figures(r, start);
        std::fs::write(&path, serde_json::json!(link).to_string())
            .map_err(|e| format!("{path}: {e}"))?;
    }
    sound(r)
}

/// `STRIMS_SIM_CORPUS_LINK`'s figures (see the module docs), the
/// `meter_samples` table's times counted from `start`.
fn link_figures(r: &Report, start: Duration) -> BTreeMap<String, Vec<(i64, Option<u64>)>> {
    r.scenario
        .hosts
        .iter()
        .zip(&r.hosts)
        .enumerate()
        .filter(|(_, (spec, _))| !spec.competing.is_empty())
        .map(|(h, (_, host))| {
            let rows = host
                .runner
                .meter
                .iter()
                .filter(|m| m.t >= start)
                .map(|m| {
                    let t_ms = (m.t - start).as_millis() as i64;
                    (t_ms, r.ideal_upload_at(h, 1, m.asked))
                })
                .collect();
            (h.to_string(), rows)
        })
        .collect()
}

#[test]
#[ignore = "the upload meter's corpus (hack/meter-corpus), by STRIMS_SIM_CORPUS"]
fn meter_corpus() {
    sweep_n("meter_corpus", 1, meter_corpus_scenario, check_meter_corpus);
}

#[test]
fn the_corpus_s_audiences_mix_accesses_and_arrive_late_but_for_the_seeds() {
    let sites = mix_sites("lte:3,fiber:2", 7, &atlantic());
    let kinds: Vec<Access> = sites.iter().map(|s| s.access).collect();
    assert_eq!(
        kinds,
        [
            Access::Lte,
            Access::Lte,
            Access::Lte,
            Access::Fiber,
            Access::Fiber
        ]
    );
    let e = Encoder::parse("1000c").unwrap();
    let mut s = Scenario::new("t");
    let hosts = s.hosts_at("v", &sites);
    let (seed, second) = (hosts[0], hosts[1]);
    for (from, to) in [(seed, &hosts[1..]), (second, &hosts[2..])] {
        add_swarm(&mut s, from, to.to_vec(), e);
    }
    arrive_late(&mut s, 2, 30);
    let at: Vec<Option<Duration>> = hosts.iter().map(|&h| s.hosts[h].arrive_at).collect();
    let start = s.swarms[0].start;
    // Of the three that seed nothing, the second; it views both swarms.
    assert_eq!(at, [None, None, None, Some(start + secs(30)), None]);
}
