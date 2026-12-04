// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The upload meter bench ([`strims_sim::bench::meter`]) in the sim.
//!
//! ```text
//! meter_bench sim --out <dir> [--classes a,b|all] [--seeds 1-8]
//!                 [--transports tcp,chromium,firefox,str0m] [--have off,on]
//!                 [--buckets off,cable,dsl,powerboost]
//!                 [--drivers main,oracle] [--meters main,oracle,...]
//!                 [--threads n] [--record] [--dump-tokens] [--force]
//! meter_bench plan --class <c> --seed <s> [--transport t] [--have]
//!                  [--bucket b]
//! meter_bench schema
//! meter_bench replay [--obs <file>] --meters looped:<path>,main,...
//!                 [--all] [--dump-tokens <dir> --truth <file>]
//! meter_bench capture <dir>...
//! meter_bench extract <run dir> <out dir>
//! meter_bench inputs [--blind] <candidate>|--reference [<file>]
//! ```
//!
//! `sim` runs every class, seed, transport, traffic mix, bucket on the
//! node's uplink ([`Shaper`]; default `off`) and driving meter into
//! `<out>/<class>-<transport>-<have>[-<bucket>]/s<seed>/<driver>/`, the
//! bucket's suffix left out for `off` and the driver named as it logs
//! ([`logged_name`]: `looped:<path>` as `looped:<stem>`): each node's log
//! as `node-<i>.jsonl` and the condition as `condition.json`. Every run's
//! meters are its driver and then `--meters` (shadows, read on the same
//! observations; `looped:<path>` the looped meter of the weights at the
//! path). Two drivers, or two of a run's meters, that log under one name
//! (weights files of one stem) are refused before any run. `--dump-tokens`
//! adds the node's looped-meter tokens (`tokens.bin`, `tokens.jsonl`,
//! `schema.json`: [`dump`]), whichever meters run. A run whose directory
//! holds its condition and node 0's log through its truth lines (and with
//! `--dump-tokens` its tokens) is kept unless `--force`; one without them
//! is run again. `plan` prints a condition, its bucket with it; `schema`
//! the looped meter's token schema ([`schema`]).
//!
//! `replay` reads observation lines ([`record`]: a recorded run's
//! `node-0.jsonl`, or lines in its format) from the file, else stdin,
//! builds the tokenizer and the meters over their links, and prints each
//! meter's reading at the `ctx` lines a looped meter's net runs at, every
//! 200 ms of a node's 100 ms readings, or with `--all` at every one. The
//! meters are those that read their links alone ([`of_links`]).
//! `--dump-tokens` writes the readings' tokens into the directory ([`dump`]),
//! each paired with the truth at its tick from the truth lines
//! (`{"ev":"truth","t","cap"}`, [`truths`]) of the `--truth` file, which a
//! run's `node-0.jsonl` is too.
//!
//! `capture` replays meter captures ([`strims_sim::meter_capture`]), of every
//! run at and below each directory, through main's meter, the uplink meter and
//! the carried meter as the node picked them, and compares every reading with
//! the live one. It
//! prints a line of JSON a file ([`Replayed`]) and one of the totals, and fails
//! on any run [`replay_run`] refuses and any file it finds a problem with.
//!
//! `extract` writes the inputs alone of every file of a run that passed into
//! `<out dir>/<file>.zst` ([`meter_capture::extract`](strims_sim::meter_capture::extract)),
//! and prints a line of JSON a file.
//!
//! `inputs` replays one node's extracted inputs, unpacked on stdin or from the
//! file (unpacked by its `.zst` name), through the candidate meter of that name,
//! or writes its references; with `--blind`, as a driver that reads no unsent
//! levels would have logged them ([`inputs`]).
//!
//! [`inputs`]: strims_sim::bench::meter::inputs
//! [`Replayed`]: strims_sim::meter_capture::Replayed
//! [`replay_run`]: strims_sim::meter_capture::replay_run
//! [`dump`]: strims_sim::bench::meter::dump
//! [`of_links`]: strims_sim::bench::meter::meters::of_links
//! [`record`]: strims_sim::bench::meter::record
//! [`truths`]: strims_sim::bench::meter::record::truths

#![allow(clippy::print_stdout, clippy::print_stderr)]
// One run a thread: each sim is its own, on its thread.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use strims_ppspp::looped_meter::schema;
use strims_sim::bench::meter::meters::{distinct_names, logged_name};
use strims_sim::bench::meter::plan::{Class, Condition, Shaper, Transport};
use strims_sim::bench::meter::record::{self, Print};
use strims_sim::bench::meter::{Keep, inputs, simulate_with};
use strims_sim::meter_capture;

struct Job {
    class: Class,
    seed: u64,
    transport: Transport,
    have: bool,
    shaper: Shaper,
    driver: String,
    dir: PathBuf,
}

fn list(s: &str) -> Vec<String> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}

fn seeds(s: &str) -> Result<Vec<u64>, String> {
    let mut out = Vec::new();
    for part in s.split(',') {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b): (u64, u64) = (
                    a.parse().map_err(|e| format!("{part}: {e}"))?,
                    b.parse().map_err(|e| format!("{part}: {e}"))?,
                );
                out.extend(a..=b);
            }
            None => out.push(part.parse().map_err(|e| format!("{part}: {e}"))?),
        }
    }
    Ok(out)
}

/// A run's meters: its driver, then `meters` but the driver.
fn run_meters(driver: &str, meters: &[String]) -> Vec<String> {
    let mut all = vec![driver.to_owned()];
    all.extend(meters.iter().filter(|m| *m != driver).cloned());
    all
}

fn run(job: &Job, meters: &[String], keep: Keep) -> Result<(), String> {
    let cond = Condition::draw(job.class, job.seed, job.transport, job.have, job.shaper);
    let out = simulate_with(&cond, &run_meters(&job.driver, meters), keep)?;
    std::fs::create_dir_all(&job.dir).map_err(|e| e.to_string())?;
    std::fs::write(job.dir.join("condition.json"), cond.json()).map_err(|e| e.to_string())?;
    if let Some(tokens) = &out.tokens {
        tokens.write(&job.dir).map_err(|e| e.to_string())?;
    }
    for (i, l) in out.logs.iter().enumerate() {
        let mut text = l.join("\n");
        text.push('\n');
        std::fs::write(job.dir.join(format!("node-{i}.jsonl")), text).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A run's cell directory: `<class>-<transport>-<have|state>`, and
/// `-<bucket>` past it unless the bucket is `off`.
fn cell(class: Class, transport: Transport, have: bool, shaper: Shaper) -> String {
    let mut c = format!(
        "{}-{}-{}",
        class,
        transport.name(),
        if have { "have" } else { "state" }
    );
    if shaper != Shaper::Off {
        c.push('-');
        c.push_str(shaper.name());
    }
    c
}

/// Whether `dir` holds a whole run: its condition, node 0's log through
/// the truth lines that close it ([`simulate_with`]), and with `tokens` its
/// tokens.
fn done(dir: &Path, tokens: bool) -> bool {
    dir.join("condition.json").exists()
        && closed_by_truth(&dir.join("node-0.jsonl"))
        && (!tokens || dir.join("tokens.jsonl").exists())
}

/// Whether the log at `path` ends in a truth line.
fn closed_by_truth(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let mut tail = Vec::new();
    if f.seek(SeekFrom::Start(len.saturating_sub(4096))).is_err()
        || f.read_to_end(&mut tail).is_err()
    {
        return false;
    }
    String::from_utf8_lossy(&tail)
        .trim_end()
        .rsplit('\n')
        .next()
        .is_some_and(|l| l.starts_with(r#"{"ev":"truth","#))
}

fn replay(
    obs: Option<&str>,
    meters: &[String],
    print: Print,
    dump: Option<(&str, &str)>,
) -> Result<(), String> {
    let lines: Box<dyn BufRead> = match obs {
        Some(p) => Box::new(BufReader::new(
            File::open(p).map_err(|e| format!("{p}: {e}"))?,
        )),
        None => Box::new(std::io::stdin().lock()),
    };
    let truth = match dump {
        Some((_, path)) => {
            let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
            record::truths(BufReader::new(file)).map_err(|e| format!("{path}: {e}"))?
        }
        None => BTreeMap::new(),
    };
    let mut out = BufWriter::new(std::io::stdout().lock());
    let tokens = record::replay(
        lines,
        meters,
        print,
        dump.is_some(),
        |t| truth.get(&t).copied(),
        &mut out,
    )?;
    out.flush().map_err(|e| e.to_string())?;
    if let (Some(tokens), Some((dir, _))) = (tokens, dump) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
        tokens
            .write(Path::new(dir))
            .map_err(|e| format!("{dir}: {e}"))?;
    }
    Ok(())
}

/// Writes the inputs of each file of the passed run in `run` into `out`
/// ([`meter_capture::extract`]), and a line of JSON a file: what the
/// manifest says of it and what was written.
fn extract_run(run: &Path, out: &Path) -> Result<(), String> {
    let manifest = meter_capture::manifest(run)?;
    if let Some(f) = manifest.failure {
        return Err(format!("{}: the run failed: {f}", run.display()));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for f in manifest.files {
        let to = out.join(format!("{}.zst", f.file));
        let x = meter_capture::extract(&run.join(&f.file), &to)
            .map_err(|e| format!("{}: {e}", f.file))?;
        if (x.records, x.readings) != (f.records, f.readings) {
            return Err(format!("{}: not the records the manifest lists", f.file));
        }
        println!(
            "{}",
            serde_json::json!({
                "file": f.file,
                "host": f.host,
                "incarnation": f.incarnation,
                "t0_ns": f.t0_ns,
                "crashed": f.crashed,
                "records": x.records,
                "readings": x.readings,
                "first_ns": x.first_ns,
                "last_ns": x.last_ns,
                "shift_ns": x.shift_ns,
            })
        );
    }
    Ok(())
}

/// Replays a node's extracted inputs, from `file` or else stdin, through the
/// candidate meter `name`, or writes their references (`--reference`), `blind`
/// or not.
fn replay_inputs(name: &str, file: Option<&str>, blind: bool) -> Result<(), String> {
    let source: Box<dyn Read> = match file {
        Some(p) => {
            let f = File::open(p).map_err(|e| format!("{p}: {e}"))?;
            if Path::new(p).extension().is_some_and(|x| x == "zst") {
                let unpacked = zstd::stream::read::Decoder::new(f).map_err(|e| e.to_string())?;
                Box::new(BufReader::new(unpacked))
            } else {
                Box::new(BufReader::new(f))
            }
        }
        None => Box::new(BufReader::new(std::io::stdin().lock())),
    };
    let mut out = std::io::stdout().lock();
    if name == "--reference" {
        inputs::reference(source, blind, &mut BufWriter::new(out))
    } else {
        let mut meter = inputs::candidate(name)?;
        inputs::replay(source, blind, &mut meter, &mut out)
    }
}

/// Replays every run's captures at and below `paths` and prints what each file
/// gave.
fn replay_captures(paths: &[String]) -> Result<(), String> {
    let mut runs = Vec::new();
    for p in paths {
        let before = runs.len();
        meter_capture::runs(Path::new(p), &mut runs)?;
        if runs.len() == before {
            return Err(format!("{p}: no captures"));
        }
    }
    if runs.is_empty() {
        return Err("no captures".to_owned());
    }
    let (mut files, mut records, mut main, mut uplink, mut carried, mut mismatches, mut failed) =
        (0, 0, 0, 0, 0, 0, 0);
    for run in &runs {
        let replayed = match meter_capture::replay_run(run) {
            Ok(r) => r,
            Err(e) => {
                failed += 1;
                println!("{}", serde_json::json!({"run": run, "error": e}));
                continue;
            }
        };
        for f in replayed {
            files += 1;
            failed += u64::from(f.problem.is_some());
            let r = f.replayed.unwrap_or_default();
            records += r.records;
            main += r.main;
            uplink += r.uplink;
            carried += r.carried;
            mismatches += r.mismatches;
            println!(
                "{}",
                serde_json::json!({
                    "file": run.join(&f.listed.file),
                    "error": f.problem,
                    "role": r.role(),
                    "records": r.records,
                    "main": r.main,
                    "uplink": r.uplink,
                    "carried": r.carried,
                    "uplink_capacity": r.uplink_capacity,
                    "mismatches": r.mismatches,
                    "first_mismatch": r.first_mismatch,
                    "truncated": r.truncated,
                    "crashed": f.listed.crashed,
                    "swarms": r.swarms,
                    "tcp_links": r.tcp_links,
                    "channel_links": r.channel_links,
                })
            );
        }
    }
    println!(
        "{}",
        serde_json::json!({
            "runs": runs.len(),
            "files": files,
            "failed": failed,
            "records": records,
            "main": main,
            "uplink": uplink,
            "carried": carried,
            "mismatches": mismatches,
        })
    );
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} runs or files don't pass"))
    }
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let has = |name: &str| args.iter().any(|a| a == name);
    match args.first().map(String::as_str) {
        Some("plan") => {
            let class = Class::parse(&flag("--class").ok_or("--class")?)?;
            let seed: u64 = flag("--seed")
                .ok_or("--seed")?
                .parse()
                .map_err(|e| format!("{e}"))?;
            let t = Transport::parse(&flag("--transport").unwrap_or_else(|| "tcp".to_owned()))?;
            let b = Shaper::parse(&flag("--bucket").unwrap_or_else(|| "off".to_owned()))?;
            println!(
                "{}",
                Condition::draw(class, seed, t, has("--have"), b).json()
            );
            Ok(())
        }
        Some("schema") => {
            println!("{}", schema());
            Ok(())
        }
        Some("capture") => replay_captures(args.get(1..).unwrap_or_default()),
        Some("extract") => match args.get(1..) {
            Some([run, out]) => extract_run(Path::new(run), Path::new(out)),
            _ => Err("extract <run dir> <out dir>".to_owned()),
        },
        Some("inputs") => {
            let blind = args.get(1).is_some_and(|x| x == "--blind");
            match args.get(1 + usize::from(blind)..) {
                Some([name]) => replay_inputs(name, None, blind),
                Some([name, file]) => replay_inputs(name, Some(file), blind),
                _ => Err("inputs [--blind] <candidate>|--reference [<file>]".to_owned()),
            }
        }
        Some("replay") => {
            let meters = list(&flag("--meters").ok_or("--meters")?);
            let dir = flag("--dump-tokens");
            let truth = flag("--truth");
            let dump = match (&dir, &truth) {
                (Some(d), Some(t)) => Some((d.as_str(), t.as_str())),
                (None, None) => None,
                _ => return Err("--dump-tokens and --truth go together".to_owned()),
            };
            let print = if has("--all") {
                Print::All
            } else {
                Print::Scheduled
            };
            replay(flag("--obs").as_deref(), &meters, print, dump)
        }
        Some("sim") => {
            let out = PathBuf::from(flag("--out").ok_or("--out")?);
            let classes: Vec<Class> = match flag("--classes").as_deref() {
                None | Some("all") => Class::ALL.to_vec(),
                Some(s) => list(s)
                    .iter()
                    .map(|c| Class::parse(c))
                    .collect::<Result<_, _>>()?,
            };
            let seed_list = seeds(&flag("--seeds").unwrap_or_else(|| "1-8".to_owned()))?;
            let transports: Vec<Transport> =
                list(&flag("--transports").unwrap_or_else(|| "tcp".to_owned()))
                    .iter()
                    .map(|t| Transport::parse(t))
                    .collect::<Result<_, _>>()?;
            let haves: Vec<bool> = list(&flag("--have").unwrap_or_else(|| "off".to_owned()))
                .iter()
                .map(|h| match h.as_str() {
                    "on" => Ok(true),
                    "off" => Ok(false),
                    _ => Err(format!("--have {h}")),
                })
                .collect::<Result<_, _>>()?;
            let shapers: Vec<Shaper> = list(&flag("--buckets").unwrap_or_else(|| "off".to_owned()))
                .iter()
                .map(|b| Shaper::parse(b))
                .collect::<Result<_, _>>()?;
            let drivers = list(&flag("--drivers").unwrap_or_else(|| "main".to_owned()));
            let meters = list(&flag("--meters").unwrap_or_else(|| "main,oracle".to_owned()));
            distinct_names(drivers.iter().map(String::as_str))
                .map_err(|e| format!("--drivers: {e}"))?;
            for driver in &drivers {
                let all = run_meters(driver, &meters);
                distinct_names(all.iter().map(String::as_str))
                    .map_err(|e| format!("--meters with driver {driver}: {e}"))?;
            }
            let threads: usize = flag("--threads")
                .map(|t| t.parse().unwrap_or(1))
                .unwrap_or_else(|| {
                    std::thread::available_parallelism()
                        .map_or(4, |n| n.get().saturating_sub(2).max(1))
                });
            let keep = Keep {
                observations: has("--record"),
                tokens: has("--dump-tokens"),
                sctp: false,
            };
            let force = has("--force");
            let mut jobs = Vec::new();
            for &class in &classes {
                for &transport in &transports {
                    for &have in &haves {
                        for &shaper in &shapers {
                            for &seed in &seed_list {
                                for driver in &drivers {
                                    let dir = out
                                        .join(cell(class, transport, have, shaper))
                                        .join(format!("s{seed}"))
                                        .join(logged_name(driver).as_ref());
                                    if !force && done(&dir, keep.tokens) {
                                        continue;
                                    }
                                    jobs.push(Job {
                                        class,
                                        seed,
                                        transport,
                                        have,
                                        shaper,
                                        driver: driver.clone(),
                                        dir,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            let total = jobs.len();
            eprintln!("{total} runs on {threads} threads");
            let queue = Mutex::new(jobs);
            let failed = Mutex::new(Vec::new());
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| {
                        loop {
                            let job = queue.lock().ok().and_then(|mut q| q.pop());
                            let Some(job) = job else {
                                break;
                            };
                            if let Err(e) = run(&job, &meters, keep)
                                && let Ok(mut f) = failed.lock()
                            {
                                f.push(format!("{}: {e}", job.dir.display()));
                            }
                        }
                    });
                }
            });
            let failed = failed.into_inner().unwrap_or_default();
            for f in &failed {
                eprintln!("failed {f}");
            }
            eprintln!("{} of {total} runs done", total - failed.len());
            if failed.is_empty() {
                Ok(())
            } else {
                Err(format!("{} runs failed", failed.len()))
            }
        }
        _ => Err("usage: meter_bench sim|plan|schema|replay|capture|extract|inputs ...".to_owned()),
    }
}
