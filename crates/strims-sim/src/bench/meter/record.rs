// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node under test's observations as lines (`meter_bench sim
//! --record`), and their replay into meters (`meter_bench replay`).
//!
//! # Format
//!
//! JSON lines, in the order the meters took them, `t` µs in the run's time
//! (a [`time_of`] time's), among lines of other `ev`s, which a replay
//! skips:
//!
//! - `{"ev":"o","t","o":"links","present":[..]}`, first: the node's links,
//!   each present at the start or not;
//! - `{"ev":"o","t","o":"queued"|"taken"|"dropped"|"wrote"|"probe"|"echo"|"report"|"unsent"|"present","link",..}`,
//!   an [`Obs`]: its fields by name, `unit` -1 for none, a `wrote`'s
//!   `began` µs as `t`, a report's `from` and `to` (its `from_us` and
//!   `to_us`) and `units`, each `[unit, first_us, last_us, bytes,
//!   [[t_us, bytes] of each frame, ..]]`;
//! - `{"ev":"o","t","o":"ctx","role","cut","copies","rate","elapsed"}`, a
//!   reading under the [`Ctx`]: its copy rate as Rust prints the f64
//!   (parsed to the same bits), its elapsed time µs.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::str::FromStr;

use serde_json::Value;
use strims_base::time::Duration;
use strims_ppspp::looped_meter::Schedule;

use super::dump::{Dumped, TokenDump};
use super::meters::{
    ALLOC_UTILIZATION, Class, Ctx, Meter, Obs, Report, UnitReport, distinct_names, of_links,
};
use super::node::time_of;
use super::plan::Role;

/// The line of the links and whether each is present at the start.
pub fn links_line(present: &[bool]) -> String {
    let present: Vec<String> = present.iter().map(bool::to_string).collect();
    format!(
        r#"{{"ev":"o","t":0,"o":"links","present":[{}]}}"#,
        present.join(",")
    )
}

/// The line of a reading at `now` µs under `ctx`.
pub fn ctx_line(now: i64, ctx: &Ctx) -> String {
    format!(
        r#"{{"ev":"o","t":{now},"o":"ctx","role":"{}","cut":{},"copies":{},"rate":{},"elapsed":{}}}"#,
        match ctx.role {
            Role::Seed => "seed",
            Role::Relay => "relay",
        },
        ctx.cut,
        ctx.copies,
        ctx.copy_rate,
        ctx.elapsed.as_micros(),
    )
}

/// The line of an observation at `now` µs.
pub fn obs_line(now: i64, obs: &Obs<'_>) -> String {
    match *obs {
        Obs::Queued {
            link,
            bytes,
            class,
            unit,
        } => format!(
            r#"{{"ev":"o","t":{now},"o":"queued","link":{link},"bytes":{bytes},"class":"{}","unit":{}}}"#,
            class.name(),
            unit.map_or(-1, i64::from)
        ),
        Obs::Taken {
            link,
            bytes,
            class,
            unit,
        } => format!(
            r#"{{"ev":"o","t":{now},"o":"taken","link":{link},"bytes":{bytes},"class":"{}","unit":{}}}"#,
            class.name(),
            unit.map_or(-1, i64::from)
        ),
        Obs::Dropped { link, bytes } => {
            format!(r#"{{"ev":"o","t":{now},"o":"dropped","link":{link},"bytes":{bytes}}}"#)
        }
        Obs::Wrote { link, bytes, began } => format!(
            r#"{{"ev":"o","t":{now},"o":"wrote","link":{link},"bytes":{bytes},"began":{}}}"#,
            (began - time_of(0)).as_micros()
        ),
        Obs::Probe { link, nonce } => {
            format!(r#"{{"ev":"o","t":{now},"o":"probe","link":{link},"nonce":{nonce}}}"#)
        }
        Obs::Echo { link, nonce } => {
            format!(r#"{{"ev":"o","t":{now},"o":"echo","link":{link},"nonce":{nonce}}}"#)
        }
        Obs::Report { link, report } => {
            let units: Vec<String> = report
                .units
                .iter()
                .map(|u| {
                    let f: Vec<String> =
                        u.frames.iter().map(|(t, b)| format!("[{t},{b}]")).collect();
                    format!(
                        "[{},{},{},{},[{}]]",
                        u.unit,
                        u.first_us,
                        u.last_us,
                        u.bytes,
                        f.join(",")
                    )
                })
                .collect();
            format!(
                r#"{{"ev":"o","t":{now},"o":"report","link":{link},"bytes":{},"from":{},"to":{},"units":[{}]}}"#,
                report.bytes,
                report.from_us,
                report.to_us,
                units.join(",")
            )
        }
        Obs::Unsent { link, bytes } => {
            format!(r#"{{"ev":"o","t":{now},"o":"unsent","link":{link},"bytes":{bytes}}}"#)
        }
        Obs::Present { link, present } => {
            format!(r#"{{"ev":"o","t":{now},"o":"present","link":{link},"present":{present}}}"#)
        }
    }
}

/// A line's event.
#[derive(Clone, Debug)]
pub enum Event {
    Links(Vec<bool>),
    /// Any observation but a report.
    Obs(Obs<'static>),
    Report(usize, Report),
    Ctx(Ctx),
}

fn whole<T: TryFrom<i64>>(v: &Value) -> Option<T> {
    T::try_from(v.as_i64()?).ok()
}

/// The number at `key` as the line writes it: its nearest f64, which
/// `serde_json` doesn't promise.
fn exact(line: &str, key: &str) -> Option<f64> {
    let (_, rest) = line.split_once(&format!("\"{key}\":"))?;
    f64::from_str(rest.split([',', '}']).next()?.trim()).ok()
}

/// An observation line's time (µs) and event; `None` for a line of another
/// `ev`, an error for an observation line it can't read.
pub fn parse(line: &str) -> Result<Option<(i64, Event)>, String> {
    if !line.contains(r#""ev":"o""#) {
        return Ok(None);
    }
    let v: Value = serde_json::from_str(line).map_err(|e| format!("{line}: {e}"))?;
    if v.get("ev").and_then(Value::as_str) != Some("o") {
        return Ok(None);
    }
    event(line, &v)
        .map(Some)
        .ok_or_else(|| format!("not an observation: {line}"))
}

fn event(line: &str, v: &Value) -> Option<(i64, Event)> {
    let t = v.get("t")?.as_i64()?;
    let bytes = || v.get("bytes")?.as_u64();
    let link = || whole::<usize>(v.get("link")?);
    let nonce = || whole::<u32>(v.get("nonce")?);
    let unit = || match v.get("unit")?.as_i64()? {
        -1 => Some(None),
        u => u32::try_from(u).ok().map(Some),
    };
    let class = || {
        let name = v.get("class")?.as_str()?;
        Class::ALL.into_iter().find(|c| c.name() == name)
    };
    let obs = match v.get("o")?.as_str()? {
        "links" => {
            let p = v.get("present")?.as_array()?;
            let p = p.iter().map(Value::as_bool).collect::<Option<_>>()?;
            return Some((t, Event::Links(p)));
        }
        "ctx" => {
            let ctx = Ctx {
                role: match v.get("role")?.as_str()? {
                    "seed" => Role::Seed,
                    "relay" => Role::Relay,
                    _ => return None,
                },
                cut: v.get("cut")?.as_bool()?,
                copies: whole(v.get("copies")?)?,
                copy_rate: exact(line, "rate")?,
                alloc: ALLOC_UTILIZATION,
                elapsed: Duration::from_micros(v.get("elapsed")?.as_i64()?),
            };
            return Some((t, Event::Ctx(ctx)));
        }
        "report" => {
            let report = Report {
                units: v
                    .get("units")?
                    .as_array()?
                    .iter()
                    .map(unit_report)
                    .collect::<Option<_>>()?,
                bytes: bytes()?,
                from_us: v.get("from")?.as_i64()?,
                to_us: v.get("to")?.as_i64()?,
            };
            return Some((t, Event::Report(link()?, report)));
        }
        "queued" => Obs::Queued {
            link: link()?,
            bytes: bytes()?,
            class: class()?,
            unit: unit()?,
        },
        "taken" => Obs::Taken {
            link: link()?,
            bytes: bytes()?,
            class: class()?,
            unit: unit()?,
        },
        "dropped" => Obs::Dropped {
            link: link()?,
            bytes: bytes()?,
        },
        "wrote" => Obs::Wrote {
            link: link()?,
            bytes: bytes()?,
            began: time_of(v.get("began")?.as_i64()?),
        },
        "probe" => Obs::Probe {
            link: link()?,
            nonce: nonce()?,
        },
        "echo" => Obs::Echo {
            link: link()?,
            nonce: nonce()?,
        },
        "unsent" => Obs::Unsent {
            link: link()?,
            bytes: bytes()?,
        },
        "present" => Obs::Present {
            link: link()?,
            present: v.get("present")?.as_bool()?,
        },
        _ => return None,
    };
    Some((t, Event::Obs(obs)))
}

fn unit_report(v: &Value) -> Option<UnitReport> {
    Some(UnitReport {
        unit: whole(v.get(0)?)?,
        first_us: v.get(1)?.as_i64()?,
        last_us: v.get(2)?.as_i64()?,
        bytes: whole(v.get(3)?)?,
        frames: v
            .get(4)?
            .as_array()?
            .iter()
            .map(|f| Some((f.get(0)?.as_i64()?, whole(f.get(1)?)?)))
            .collect::<Option<_>>()?,
    })
}

/// The truth lines' `cap` (whole bytes per second) by their `t` (µs), of
/// `{"ev":"truth","t","cap",..}` lines among others'. A `null` `cap` is a
/// time without a truth; a line whose `t` or `cap` is anything else is an
/// error.
pub fn truths(lines: impl BufRead) -> Result<BTreeMap<i64, u64>, String> {
    let mut out = BTreeMap::new();
    for line in lines.lines() {
        let line = line.map_err(|e| e.to_string())?;
        if !line.contains(r#""ev":"truth""#) {
            continue;
        }
        let v: Value = serde_json::from_str(&line).map_err(|e| format!("{line}: {e}"))?;
        let bad = || format!("not a truth: {line}");
        let t = v.get("t").and_then(Value::as_i64).ok_or_else(bad)?;
        let cap = v.get("cap").ok_or_else(bad)?;
        if !cap.is_null() {
            out.insert(t, cap.as_u64().ok_or_else(bad)?);
        }
    }
    Ok(out)
}

/// Which of a replay's readings it prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Print {
    /// Those a [`Schedule`] runs a looped meter's net at.
    Scheduled,
    /// Every one.
    All,
}

/// Replays the observation lines of `lines` into `meters` ([`of_links`])
/// over the links its `links` line names, and writes each meter's reading
/// at the `ctx` lines `print` says to `out`:
/// `{"ev":"m","t","meter","cap",..}`, its capacity (bytes per second) and
/// then its diagnostics, each as Rust prints the f64, `null` for none or
/// one that isn't finite. With `tokens`, returns the dump of the readings'
/// tokens, each paired with the truth at its tick
/// ([`TokenDump::finish`]).
pub fn replay(
    lines: impl BufRead,
    meters: &[String],
    print: Print,
    tokens: bool,
    truth: impl Fn(i64) -> Option<u64>,
    out: &mut impl Write,
) -> Result<Option<Dumped>, String> {
    let io_error = |e: io::Error| e.to_string();
    distinct_names(meters.iter().map(String::as_str))?;
    let mut state: Option<(Vec<Box<dyn Meter>>, TokenDump)> = None;
    let mut schedule = Schedule::default();
    for line in lines.lines() {
        let Some((now, event)) = parse(&line.map_err(io_error)?)? else {
            continue;
        };
        let t = time_of(now);
        let Some((meters, dump)) = &mut state else {
            let Event::Links(present) = event else {
                return Err("an observation before the links line".to_owned());
            };
            let built: Result<Vec<_>, _> = meters.iter().map(|m| of_links(m, &present)).collect();
            state = Some((built?, TokenDump::new(&present)));
            continue;
        };
        let report;
        let obs = match event {
            Event::Links(_) => return Err("a second links line".to_owned()),
            Event::Ctx(ctx) => {
                let due = schedule.due(t);
                if tokens {
                    dump.reading(t, now, &ctx);
                }
                for m in meters {
                    let r = m.reading(t, &ctx);
                    if !due && print == Print::Scheduled {
                        continue;
                    }
                    let diag: Vec<String> = r
                        .diag
                        .iter()
                        .map(|(k, v)| format!(r#","{k}":{}"#, num(*v)))
                        .collect();
                    writeln!(
                        out,
                        r#"{{"ev":"m","t":{now},"meter":"{}","cap":{}{}}}"#,
                        m.name(),
                        r.capacity.map_or("null".to_owned(), num),
                        diag.concat(),
                    )
                    .map_err(io_error)?;
                }
                continue;
            }
            Event::Obs(obs) => obs,
            Event::Report(link, r) => {
                report = r;
                Obs::Report {
                    link,
                    report: &report,
                }
            }
        };
        for m in meters {
            m.observe(t, &obs);
        }
        if tokens {
            dump.observe(t, &obs);
        }
    }
    let (_, dump) = state.ok_or("no links line")?;
    Ok(tokens.then(|| dump.finish(truth)))
}

fn num(x: f64) -> String {
    if x.is_finite() {
        x.to_string()
    } else {
        "null".to_owned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

    use super::super::plan::{Class as Kind, Condition, Shaper, Transport};
    use super::super::{Keep, simulate_with};
    use super::*;

    fn looped() -> String {
        format!(
            "looped:{}/../strims-ppspp/meter/looped.json",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// A field's text in a log line.
    fn text<'a>(line: &'a str, key: &str) -> &'a str {
        let (_, rest) = line.split_once(&format!("\"{key}\":")).unwrap();
        rest.split([',', '}']).next().unwrap()
    }

    #[test]
    fn a_replayed_record_gives_the_runs_tokens_and_readings() {
        let meters = [looped(), "main".into(), "train".into(), "uplink".into()];
        for class in [Kind::Steady, Kind::Churn] {
            let mut c = Condition::draw(class, 301, Transport::Tcp, false, Shaper::Off);
            c.secs = 15;
            let keep = Keep {
                observations: true,
                tokens: true,
                ..Keep::default()
            };
            let run = simulate_with(&c, &meters, keep).unwrap();
            let truths = truths(run.logs[0].join("\n").as_bytes()).unwrap();
            let logged = run.logs[0]
                .iter()
                .find(|l| l.starts_with(r#"{"ev":"truth","t":10000000,"#))
                .unwrap();
            assert_eq!(truths[&10_000_000].to_string(), text(logged, "cap"));
            let mut out = Vec::new();
            let dumped = replay(
                run.logs[0].join("\n").as_bytes(),
                &meters,
                Print::All,
                true,
                |t| truths.get(&t).copied(),
                &mut out,
            )
            .unwrap();
            assert_eq!(dumped, run.tokens);
            let got = String::from_utf8(out).unwrap();
            let want: Vec<&String> = run.logs[0]
                .iter()
                .filter(|l| l.starts_with(r#"{"ev":"m""#))
                .collect();
            assert!(want.len() > 400, "{}", want.len());
            assert_eq!(got.lines().count(), want.len());
            for (g, w) in got.lines().zip(want) {
                let cap = text(g, "cap");
                let cap = cap
                    .parse::<f64>()
                    .map_or_else(|_| cap.to_owned(), |c| format!("{c:.1}"));
                assert_eq!(text(g, "meter"), text(w, "meter"));
                assert_eq!(text(g, "t"), text(w, "t"));
                assert_eq!(cap, text(w, "cap"), "{g}");
            }
        }
    }

    #[test]
    fn a_line_out_of_place_or_shape_is_refused() {
        let all = |lines: &str| {
            replay(
                lines.as_bytes(),
                &["main".to_owned()],
                Print::All,
                false,
                |_| None,
                &mut Vec::new(),
            )
            .map(|_| ())
        };
        let links = links_line(&[true]);
        let unsent = r#"{"ev":"o","t":1,"o":"unsent","link":0,"bytes":5}"#;
        assert!(all(&format!("{links}\n{unsent}")).is_ok());
        assert!(all(unsent).is_err());
        assert!(all(&format!("{links}\n{links}")).is_err());
        assert!(all(r#"{"ev":"k","t":1}"#).is_err());
        assert!(all(&format!("{links}\n{{\"ev\":\"o\",\"t\":1,\"o\":\"nope\"}}")).is_err());
        assert!(all(&format!("{links}\n{}", unsent.replace("unsent", "taken"))).is_err());
    }

    /// Lines `hack/looped-meter/sim_obs.py` writes, of its tests' fixture.
    const SIM_OBS: &str =
        include_str!("../../../../../hack/looped-meter/tests/testdata/sim_obs/obs.jsonl");
    const SIM_TRUTH: &str =
        include_str!("../../../../../hack/looped-meter/tests/testdata/sim_obs/truth.jsonl");

    #[test]
    fn the_lines_sim_obs_writes_are_read_as_written() {
        // A copy rate prints as f64 here, an integer's as one.
        let value = |line: &str| {
            let mut v: Value = serde_json::from_str(line).unwrap();
            let rate = v.get("rate").and_then(Value::as_f64);
            if let Some(o) = v.as_object_mut() {
                o.remove("rate");
            }
            (v, rate)
        };
        let mut kinds = BTreeMap::new();
        for line in SIM_OBS.lines() {
            let (t, event) = parse(line).unwrap().unwrap();
            let back = match &event {
                Event::Links(p) => links_line(p),
                Event::Obs(o) => obs_line(t, o),
                Event::Report(link, r) => obs_line(
                    t,
                    &Obs::Report {
                        link: *link,
                        report: r,
                    },
                ),
                Event::Ctx(c) => ctx_line(t, c),
            };
            assert_eq!(value(&back), value(line));
            *kinds.entry(text(line, "o").to_owned()).or_insert(0) += 1;
        }
        let want = [
            ("\"ctx\"", 11),
            ("\"dropped\"", 1),
            ("\"echo\"", 3),
            ("\"links\"", 1),
            ("\"present\"", 2),
            ("\"probe\"", 4),
            ("\"queued\"", 10),
            ("\"report\"", 6),
            ("\"taken\"", 15),
            ("\"unsent\"", 4),
            ("\"wrote\"", 11),
        ];
        assert_eq!(kinds, want.map(|(k, n)| (k.to_owned(), n)).into());
    }

    #[test]
    fn the_lines_sim_obs_writes_replay() {
        let truth = truths(SIM_TRUTH.as_bytes()).unwrap();
        assert_eq!(truth.len(), 11);
        let mut out = Vec::new();
        let dumped = replay(
            SIM_OBS.as_bytes(),
            &[looped(), "main".to_owned()],
            Print::All,
            true,
            |t| truth.get(&t).copied(),
            &mut out,
        )
        .unwrap()
        .unwrap();
        let got = String::from_utf8(out).unwrap();
        let main: Vec<&str> = got
            .lines()
            .filter(|l| text(l, "meter") == "\"main\"")
            .collect();
        assert_eq!((got.lines().count(), main.len()), (22, 11));
        // The runner's bytes over the last 2 s, the announcement, the exchange
        // and the handshakes not among them.
        let last = main.last().unwrap();
        assert_eq!(text(last, "t"), "1000000");
        let runner = 30 + 15 + 11 + 4292 + 4113 + 4148 + 4113 + 4292 + 4292;
        assert_eq!(text(last, "rate"), (runner / 2).to_string());
        let truths: Vec<&str> = dumped.index.lines().map(|l| text(l, "truth")).collect();
        let (high, low) = ("1250000", "1000000");
        assert_eq!(truths, ["null", high, high, high, low, low]);
    }

    #[test]
    fn a_truth_is_whole_or_null() {
        let of = |line: &str| truths(line.as_bytes());
        let one = |line: &str| of(line).unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(one(r#"{"ev":"truth","t":5,"cap":9,"avail":1}"#), [(5, 9)]);
        assert_eq!(one(r#"{"ev":"truth","t":5,"cap":null}"#), []);
        assert_eq!(one(r#"{"ev":"k","t":5,"cap":1.5}"#), []);
        for bad in [
            r#"{"ev":"truth","t":5,"cap":9.0}"#,
            r#"{"ev":"truth","t":5,"cap":-9}"#,
            r#"{"ev":"truth","t":5,"cap":"9"}"#,
            r#"{"ev":"truth","t":5}"#,
            r#"{"ev":"truth","t":5.5,"cap":9}"#,
            r#"{"ev":"truth","cap":9}"#,
            r#"{"ev":"truth","t":5,"cap":9"#,
        ] {
            assert!(of(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_contexts_copy_rate_comes_back_to_its_bits() {
        for rate in [0.1, 1.0 / 3.0, 262_144.7, 1e-300, 123_456_789.123_456_78] {
            let ctx = Ctx {
                role: Role::Seed,
                cut: true,
                copies: 3,
                copy_rate: rate,
                alloc: ALLOC_UTILIZATION,
                elapsed: Duration::from_millis(1_234),
            };
            let Some((77, Event::Ctx(got))) = parse(&ctx_line(77, &ctx)).unwrap() else {
                panic!("not a ctx line");
            };
            assert_eq!(got.copy_rate.to_bits(), rate.to_bits());
            assert_eq!((got.cut, got.copies, got.elapsed), (true, 3, ctx.elapsed));
        }
    }
}
