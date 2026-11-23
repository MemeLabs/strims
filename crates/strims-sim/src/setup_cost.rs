// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Native nodes' link setups on a testbed host: each setup message's CPU
//! time by the host's CPU model ([`SETUP_BY_CPU`]), on the host's vCPUs,
//! which every node's setups share ([`HostCpus`]), with
//! [`Scenario::setup_by_cpu`].
//!
//! A native node runs its node task and its links' reader and writer tasks
//! on one thread (the testbed node's current-thread runtime). A pass handles
//! every input that came, then hands its writes off at its end; what comes
//! meanwhile waits for the next pass. strims-node-core's loop asks the
//! driver for each link-setup message's time
//! ([`strims_node::SetupStep`]: a byte stream link's connection, and its
//! reads before its peer is up, the AES link and `PeerInit` handshakes) and
//! waits for it on the host's CPU before it handles the message
//! (`strims_node::Net::setup_wait`), so the node's clock runs on through
//! the pass, its later messages handled later and a stop of its thread
//! falling between two of them; the pass's writes go after its last. Each
//! dial takes its time there before its SYN goes.
//!
//! The testbed runs every node of a cell in a container of one host, more
//! nodes than vCPUs (simlab's `testbed.HOST_CORES`, [`host_cpus`]). In a
//! full mesh every node sets its links up at once, its thread runnable
//! with more threads than vCPUs, so a node's messages wait for the host's
//! CPU more than they take of it: the seed of the farm's
//! `ramp-spec-native-halve-31-20` (32 nodes on a c7a.2xlarge's 8 vCPUs)
//! reads its links' first messages 0.25 ms apart while it runs, and stands
//! still 2 to 15 ms after about every tenth, mid-pass, as the host's
//! scheduler runs the other nodes' threads; its viewers wait as long. A
//! node's thread then does its passes' and dials' work in the turns the
//! host's scheduler gives it ([`HostCpus`]): a slice at a time, about the
//! kernel's base slice, behind the other runnable threads, so a long pass
//! stops mid-way while three others a vCPU run theirs; the run's order of
//! the threads that become runnable together, and its slices' lengths, are
//! drawn, so its nodes' setups end apart, as a real host's do. The stops come from
//! how many nodes are setting links up at once, not from a fit of one
//! node's: a node with the host to itself waits its work's time alone. A
//! wait ends on one of the sim's ticks, the first at or after the work's
//! end less a tick: work done within the tick it waits in goes on in that
//! tick, as everything the sim does within a tick happens at its start, so
//! a thread that runs on does several messages a tick, as the testbed's
//! seed reads its links 0.25 ms apart, and a message that ends a tick later
//! goes on then. A thread that becomes runnable at a tick goes on in it
//! only by taking its place among the threads that become runnable then,
//! ahead of those still to come ([`HostCpus::wait`]).
//!
//! The model is fitted to a testbed host of native seed and viewer nodes
//! alone ([`charged`]): a signalling relay (a browsers cell's), a browser
//! (whose page sets its links up its own way: `strims_node::model_rtc`)
//! and a host of no swarm take no time. Nor does a node's dial other than
//! a link's (`strims_node::Net::dial_cost`: a browser's checks, an HTTP
//! fetch). A host of no testbed CPU, or of one without a fit, or without
//! [`Scenario::setup_by_cpu`], takes no time, as every sim did
//! before: no measure of users' machines says what a deployed node's is,
//! and a deployed node doesn't share its CPU with its swarm.
//!
//! [`Scenario::setup_by_cpu`]: crate::Scenario::setup_by_cpu

// The vCPUs are shared by every host's net, which `strims_node::Net` needs
// `Send + Sync`, as `crate::late`'s streams are.
#![allow(clippy::disallowed_types)]

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use strims_base::time::Duration;
use strims_node::SetupStep;

/// A native node's thread's CPU time for a dial and for each link-setup
/// message, in µs, by step: a connection's (dialed, accepted) and a read's
/// (on a dialed link, on an accepted one).
#[derive(Debug)]
pub(crate) struct StepCosts {
    dial: u32,
    connect: [u32; 2],
    read: [u32; 2],
}

/// Native nodes' link-setup CPU times on a testbed host, by a part of the
/// host's `/proc/cpuinfo` model name (run.sh's `cpu`, a twin's
/// [`Scenario::testbed_cpu`](crate::Scenario::testbed_cpu)), as
/// [`CPU_COSTS`](crate::testbed::thread_cost::CPU_COSTS) keys a packet's
/// cost.
///
/// c7a's (EPYC 9R14) is fitted to the farm's `ramp-spec-native-halve-31-20`
/// (8 runs; a full mesh of a native seed and 31 native viewers on a
/// c7a.2xlarge's 8 vCPUs), on [`HostCpus`]' 3 ms slices, each message's
/// time spent before the node handles it: a dial 0.06 ms, a dialed
/// connection to its first write 0.1 ms (the viewers' first handshake data
/// 31/33/37 ms past their join at p10/50/90, the testbed's 31.3/32.9/36.1;
/// 0.125 ms holds their p90 to 39), the seed's accepted connection with
/// the AES link init it brings 0.25 ms (its read pace while it runs;
/// 0.3 ms holds the viewers' first peers, which set their runners' tick
/// phases, past the testbed's, their median 52.5 ms, not 50, and the
/// seed's own to 70), a viewer's read of the seed's AES init and
/// `PeerInit` 0.75 ms (its reply to the seed's first data 6.1/11.0 ms at
/// p50/90, the testbed's 5.4/14.4) and the seed's of the viewer's
/// `PeerInit` 0.15 ms (its next). With [`HostCpus`]' drawn orders and
/// slices, at 8 seeds, the twin's viewers' tick phases are near the
/// testbed's (46/51/58 ms at p10/50/90, the testbed's 45/50/60; 12.6
/// distinct a run, the testbed's 16.3), its seed reads its links over 34 ms
/// (37) with 4.5 stops of 25 ms in all (3.1, 26) and replies to their first
/// data 24/43 ms after it at p50/90 (27/36), but its viewers' first data
/// reach it within 5 ms, the testbed's over 27. They are the fit's weights
/// under the sim's 1 ms tick, not a node's measured times.
pub(crate) const SETUP_BY_CPU: &[(&str, StepCosts)] = &[(
    "EPYC 9R14",
    StepCosts {
        dial: 60,
        connect: [100, 250],
        read: [750, 150],
    },
)];

/// The step costs of CPU model `cpu` ([`SETUP_BY_CPU`]), if it has a fit.
pub(crate) fn costs(cpu: &str) -> Option<&'static StepCosts> {
    SETUP_BY_CPU
        .iter()
        .find(|&&(part, _)| cpu.contains(part))
        .map(|(_, c)| c)
}

impl StepCosts {
    /// Step `step`'s CPU time.
    pub(crate) fn time(&self, step: SetupStep) -> Duration {
        let (costs, dialed) = match step {
            SetupStep::Connect { dialed } => (self.connect, dialed),
            SetupStep::Read { dialed } => (self.read, dialed),
        };
        let [on_dialed, on_accepted] = costs;
        Duration::from_micros(i64::from(if dialed { on_dialed } else { on_accepted }))
    }
}

/// Whether host `h`'s dials and link setups take its time on the testbed
/// host's vCPUs ([`HostCpus`]), as the nodes the model is fitted to: a
/// native host that is a swarm's seed or viewer.
pub(crate) fn charged(spec: &crate::Scenario, h: crate::HostIx) -> bool {
    crate::late::HostKind::of_host(spec, h) == crate::late::HostKind::Native
        && spec
            .swarms
            .iter()
            .any(|s| s.seed == h || s.viewers.contains(&h))
}

/// The vCPUs of the testbed host of `nodes` native nodes: the testbed
/// tier's hosts (simlab's `testbed.HOST_CORES`), 4 for up to 16 nodes,
/// else 8.
pub(crate) fn host_cpus(nodes: usize) -> usize {
    if nodes <= 16 { 4 } else { 8 }
}

/// The scheduler's slice on a host of `vcpus` vCPUs: Linux's EEVDF base
/// slice, 0.75 ms scaled by 1 + log2 of the vCPUs up to 8
/// (`sysctl_sched_base_slice` with the default logarithmic tunable
/// scaling), 3 ms on 8 vCPUs, 2.25 ms on 4.
pub(crate) fn base_slice(vcpus: usize) -> Duration {
    let scale = 1 + i64::from(vcpus.clamp(1, 8).ilog2());
    Duration::from_micros(750 * scale)
}

/// How far a slice's length falls either side of the base slice, uniform:
/// it ends at the host's scheduler tick after its base slice (1 ms on the
/// testbed's Ubuntu kernel, `CONFIG_HZ=1000`), or sooner, as a thread
/// woken meanwhile preempts it. The spread is fitted to the farm's
/// `ramp-spec-native-halve-31-20` (8 runs): the tick alone, the base slice
/// to 1 ms more, left the twin's setups as bunched as even slices (its
/// viewers' burst asks to the seed 247/250/257 ms at p10/50/90 over 4
/// seeds, even slices' 247/250/255, the testbed's 245/250/260); 1 ms
/// either side gives 246/250/258, and the seed's first reads span 34 ms
/// (even slices' 23, the testbed's 37). 2 ms either side or more holds the
/// seed's reply to a viewer's first data past the testbed's (its p90 51 to
/// 53 ms, the testbed's 36).
pub(crate) const SLICE_SPREAD: Duration = Duration::from_micros(1_000);

/// A testbed host's vCPUs, which every native node's dials and link setups
/// take their time on, as its scheduler shares them: a node's thread with
/// work is runnable, in one queue; a free vCPU runs the queue's first for
/// a slice, and at the slice's end, while others wait, the thread goes
/// behind them with what work it has left. A thread's work runs in the
/// order it asked. Threads that become runnable at one instant (the sim's
/// tick) join the queue in an order of the instant's own; but one that
/// goes on within the instant has taken its place first, ahead of every
/// other that becomes runnable then ([`HostCpus::wait`]). Each slice's
/// length is the base slice ([`base_slice`]) give or take
/// [`SLICE_SPREAD`].
///
/// The orders and the lengths are the run's: keyed by one draw of its rng
/// ([`HostCpus::new`]), as a real host's scheduler gives each run an order
/// of its own, set by when each thread's wake-up lands and by the
/// scheduler's tick, which the nodes' work doesn't see. With an even slice
/// and a fixed turn, the twin's viewers, each doing alike work, finished
/// their setups together, their messages to the seed within 3 ms of one
/// another where the testbed's spread over 20. A key, not a stream: a
/// lookahead ([`HostCpus::wait`]) then draws what the vCPUs will, whatever
/// order the hosts ask in.
#[derive(Debug)]
pub(crate) struct HostCpus {
    costs: &'static StepCosts,
    /// The sim's tick, the horizon of a wait's lookahead. A wait ends on a
    /// tick, and below 1 ms on the first of tokio's whole ms at or past it
    /// ([`HostCpus::wait`]).
    tick: Duration,
    sched: Mutex<Sched>,
}

/// [`HostCpus`]' state, simulated up to `now`, in true time since the
/// run's start.
#[derive(Clone, Debug)]
struct Sched {
    slice: Duration,
    now: Duration,
    /// Each vCPU's thread and its slice's end.
    vcpus: Vec<Option<(usize, Duration)>>,
    /// The runnable threads waiting for a vCPU, in turn.
    queue: VecDeque<usize>,
    /// Threads that became runnable at `now`, which join the queue once
    /// the instant is over.
    woken: Vec<usize>,
    /// Threads of `woken` whose work went on within the instant, in turn,
    /// which join the queue before the rest: their places are taken.
    claimed: Vec<usize>,
    /// The instants threads woke at so far, which key their orders.
    instants: u64,
    threads: Vec<Thread>,
    /// In a lookahead from instant `t` ([`HostCpus::wait`]), `Some(t)`:
    /// what may yet be asked at `t` is assumed. A thread whose host has yet
    /// to run at `t` may ask on as its work ends, so it keeps its vCPU; one
    /// whose slice ends with none waiting may be put behind one that
    /// becomes runnable at `t`, so it stops. Either vCPU stays unused. One
    /// whose slice ends with others waiting goes behind them and every
    /// thread that may yet become runnable at `t`, which join the queue
    /// ahead of it, so it runs no more.
    ahead_of: Option<Duration>,
    /// The run's draw ([`HostCpus::new`]), which keys each instant's order
    /// and each slice's length ([`mix`]).
    seed: u64,
    /// How far a slice's length falls either side of `slice`
    /// ([`SLICE_SPREAD`]).
    spread: Duration,
    /// When each (host, ticket) was done.
    #[cfg(test)]
    ends: Vec<(usize, u64, Duration)>,
}

/// A node thread's work: what each piece it asked for has left, in turn,
/// and how many it asked for and finished; and the last instant its host
/// asked for work or waited for it.
#[derive(Clone, Debug, Default)]
struct Thread {
    work: VecDeque<Duration>,
    asked: u64,
    done: u64,
    polled: Option<Duration>,
    /// The slices it has begun.
    slices: u64,
}

/// The slice end of a vCPU a lookahead keeps from use ([`Sched::ahead_of`]).
const HELD: Duration = Duration::MAX;

impl HostCpus {
    /// The vCPUs of a testbed host of CPU model `cpu` and `nodes` native
    /// nodes ([`host_cpus`]), for a run of `hosts` hosts on a tick of
    /// `tick`, if the model has a fit: then with one draw of the run's
    /// `rng`, which keys its orders and slices, else with none.
    pub(crate) fn new(
        cpu: &str,
        nodes: usize,
        hosts: usize,
        tick: Duration,
        rng: &mut strims_base::rng::DetRng,
    ) -> Option<HostCpus> {
        let vcpus = host_cpus(nodes);
        let costs = costs(cpu)?;
        let seed = rand_core::Rng::next_u64(rng);
        Some(HostCpus {
            costs,
            tick,
            sched: Mutex::new(Sched {
                slice: base_slice(vcpus),
                now: Duration::ZERO,
                vcpus: vec![None; vcpus],
                queue: VecDeque::new(),
                woken: Vec::new(),
                claimed: Vec::new(),
                instants: 0,
                threads: (0..hosts).map(|_| Thread::default()).collect(),
                ahead_of: None,
                seed,
                spread: SLICE_SPREAD,
                #[cfg(test)]
                ends: Vec::new(),
            }),
        })
    }

    /// Step `step`'s CPU time ([`SETUP_BY_CPU`]).
    pub(crate) fn cost(&self, step: SetupStep) -> Duration {
        self.costs.time(step)
    }

    /// A dial's CPU time: its socket's and connect's, before its SYN goes.
    pub(crate) fn dial_cost(&self) -> Duration {
        Duration::from_micros(i64::from(self.costs.dial))
    }

    /// Resumes once host `host`'s thread has done work of `cpu`, asked now
    /// (turmoil's true time), on the vCPUs, at the tick it ends in or the
    /// next, and below a 1 ms tick at a whole ms ([`HostCpus::wait`]); at
    /// once for no work, which leaves the thread's turns as they were.
    pub(crate) async fn run(&self, host: usize, cpu: Duration) {
        if cpu <= Duration::ZERO {
            return;
        }
        let now = || Duration::from(turmoil::sim_elapsed().unwrap_or_default());
        let ticket = self.ask(host, now(), cpu);
        while let Some(wait) = self.wait(host, ticket, now()) {
            tokio::time::sleep(wait.to_std().unwrap_or_default()).await;
        }
    }

    /// At `now`, a tick of the sim, `None` once host `host`'s work `ticket`
    /// is done by the tick's end, as the vCPUs would run it with no more
    /// work asked, else how long to sleep: the least it has left less a
    /// tick, and at least a tick. So the work goes on at the tick it ends
    /// in or a tick after, never before, and a thread that runs on does a
    /// tick's worth of its work at once.
    ///
    /// Below a 1 ms tick the sleep resumes only on tokio's whole ms, so work
    /// that waits goes on at the first whole ms at or past the tick it ends
    /// in, up to a ms late: in a fuzz of the scheduler alone at 250 µs, a
    /// third of the pieces went on a tick or more after their work ended,
    /// by up to 0.99 ms. The horizon stays the tick: one of the next whole
    /// ms would trade that lateness for going on up to a ms before the work
    /// ends, a node's replies sent before the CPU time they need is spent.
    ///
    /// The hosts run one after another at each instant, so more work may
    /// be asked at `now` after this, and the judgement holds whatever is:
    /// it assumes the worst of what may be ([`Sched::ahead_of`]), so work
    /// that a later ask would put off isn't judged done. A thread that
    /// became runnable at `now` has no place yet: those that become
    /// runnable at one instant join the queue in the instant's order
    /// ([`Sched::order`]). It is judged in the first place among them,
    /// and if its work is done by the tick's end there, it takes that
    /// place: it joins the queue ahead of the instant's other threads, in
    /// the order such threads went on, so none that asks after it can take
    /// its vCPU. One whose work isn't done keeps its place in the order.
    fn wait(&self, host: usize, ticket: u64, now: Duration) -> Option<Duration> {
        let mut s = self.sched.lock().unwrap_or_else(PoisonError::into_inner);
        s.advance(now);
        if let Some(t) = s.threads.get_mut(host) {
            t.polled = Some(now);
        }
        let left = s.left(host, ticket)?;
        let mut ahead = s.clone();
        ahead.ahead_of = Some(now);
        let woke = ahead.claim(host);
        ahead.advance(now + self.tick);
        if ahead.left(host, ticket).is_some() {
            return Some((left - self.tick).max(self.tick));
        }
        if woke {
            s.claim(host);
        }
        None
    }

    /// Host `host`'s thread asks for work of `cpu` at `now`: its ticket for
    /// [`HostCpus::wait`].
    fn ask(&self, host: usize, now: Duration, cpu: Duration) -> u64 {
        let mut s = self.sched.lock().unwrap_or_else(PoisonError::into_inner);
        s.advance(now);
        let Some(t) = s.threads.get_mut(host) else {
            return 0;
        };
        t.polled = Some(now);
        let woke = t.work.is_empty();
        t.work.push_back(cpu);
        t.asked += 1;
        let ticket = t.asked;
        if woke {
            s.woken.push(host);
        }
        ticket
    }

    /// At `now`, `None` once host `host`'s work `ticket` is done, else the
    /// least it has left ([`Sched::left`]).
    #[cfg(test)]
    fn left(&self, host: usize, ticket: u64, now: Duration) -> Option<Duration> {
        let mut s = self.sched.lock().unwrap_or_else(PoisonError::into_inner);
        s.advance(now);
        s.left(host, ticket)
    }
}

impl Sched {
    /// Host `host`'s thread, if it became runnable at `now` and has no
    /// place yet, takes the next of the instant's places (`claimed`):
    /// whether it had none.
    fn claim(&mut self, host: usize) -> bool {
        let Some(i) = self.woken.iter().position(|&h| h == host) else {
            return false;
        };
        self.woken.remove(i);
        self.claimed.push(host);
        true
    }

    /// `None` once host `host`'s work `ticket` is done, else the least it
    /// has left: its own and its thread's before it.
    fn left(&self, host: usize, ticket: u64) -> Option<Duration> {
        let t = self.threads.get(host)?;
        let ahead = usize::try_from(ticket.checked_sub(t.done)?).ok()?;
        (ahead > 0).then(|| {
            t.work
                .iter()
                .take(ahead)
                .fold(Duration::ZERO, |sum, &w| sum + w)
        })
    }

    /// Puts `woken`, threads that became runnable at the instant, in the
    /// instant's order: by a key of the run's draw, the instant and the
    /// host, so each instant has an order of its own.
    fn order(&self, woken: &mut [usize]) {
        let (seed, at) = (self.seed, self.instants);
        woken.sort_by_key(|&h| mix(seed, at, key(h)));
    }

    /// Runs the vCPUs from `now` to `to`. The threads that woke at `now`
    /// join the queue first: those that took their places, in turn, then
    /// the others, in the instant's order ([`Sched::order`]).
    fn advance(&mut self, to: Duration) {
        if to <= self.now {
            return;
        }
        if !self.woken.is_empty() || !self.claimed.is_empty() {
            let mut woken = std::mem::take(&mut self.woken);
            self.order(&mut woken);
            self.instants += 1;
            self.queue.extend(self.claimed.drain(..));
            self.queue.extend(woken);
        }
        loop {
            for v in self.vcpus.iter_mut().filter(|v| v.is_none()) {
                let Some(h) = self.queue.pop_front() else {
                    break;
                };
                let len = next_slice((self.slice, self.spread, self.seed), h, &mut self.threads);
                *v = Some((h, self.now + len));
            }
            let next = self
                .vcpus
                .iter()
                .flatten()
                .filter(|&&(_, end)| end != HELD)
                .filter_map(|&(h, end)| {
                    let w = self.threads.get(h)?.work.front()?;
                    Some(end.min(self.now + *w))
                })
                .min();
            let step_to = next.map_or(to, |n| n.min(to));
            let dt = step_to - self.now;
            for &(h, _) in self.vcpus.iter().flatten().filter(|&&(_, end)| end != HELD) {
                if let Some(w) = self.threads.get_mut(h).and_then(|t| t.work.front_mut()) {
                    *w -= dt;
                }
            }
            self.now = step_to;
            if next.is_none_or(|n| n > to) {
                return;
            }
            for v in &mut self.vcpus {
                let Some((h, end)) = *v else { continue };
                if end == HELD {
                    continue;
                }
                let Some(t) = self.threads.get_mut(h) else {
                    *v = None;
                    continue;
                };
                while t.work.front().is_some_and(|w| *w <= Duration::ZERO) {
                    t.work.pop_front();
                    t.done += 1;
                    #[cfg(test)]
                    self.ends.push((h, t.done, self.now));
                }
                if t.work.is_empty() {
                    let asks_on = self.ahead_of.is_some_and(|i| t.polled < Some(i));
                    *v = asks_on.then_some((h, HELD));
                } else if end <= self.now {
                    if self.queue.is_empty() {
                        let slice = if self.ahead_of.is_some() {
                            HELD
                        } else {
                            let at = (self.slice, self.spread, self.seed);
                            self.now + next_slice(at, h, &mut self.threads)
                        };
                        *v = Some((h, slice));
                    } else {
                        if self.ahead_of.is_none() {
                            self.queue.push_back(h);
                        }
                        *v = None;
                    }
                }
            }
        }
    }
}

/// The length of the next slice host `h`'s thread begins, of `threads`:
/// `slice` give or take `spread`, uniform, by a key of the run's draw
/// `seed`, the host and its slices so far, so a lookahead draws the slice
/// the vCPUs run ([`Sched::spread`]).
fn next_slice(
    (slice, spread, seed): (Duration, Duration, u64),
    h: usize,
    threads: &mut [Thread],
) -> Duration {
    let Some(t) = threads.get_mut(h) else {
        return slice;
    };
    t.slices += 1;
    let u = i128::from(mix(seed ^ SLICE_KEY, key(h), t.slices) >> 32);
    let span = i128::from(spread.as_nanos()) * 2;
    let off = i64::try_from((span * u) >> 32).unwrap_or_default();
    slice - spread + Duration::from_nanos(off)
}

/// Host `h` as a key's part.
fn key(h: usize) -> u64 {
    u64::try_from(h).unwrap_or(u64::MAX)
}

/// Keys slices apart from instants ([`next_slice`]).
const SLICE_KEY: u64 = 0x5eed_511c;

/// A key of `seed` and `a`, `b`: splitmix64's finalizer over their mix.
fn mix(seed: u64, a: u64, b: u64) -> u64 {
    let mut z = seed
        ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.wrapping_add(1).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;
    use strims_base::rng::det_rng;

    const US: fn(i64) -> Duration = Duration::from_micros;

    /// The vCPUs of a host of `nodes` nodes for `hosts` hosts on a 1 ms
    /// tick, keyed by `draw`'s rng, their slices even (no spread).
    fn even_of(nodes: usize, hosts: usize, draw: u64) -> HostCpus {
        let cpus =
            HostCpus::new("AMD EPYC 9R14", nodes, hosts, US(1_000), &mut det_rng(draw)).unwrap();
        cpus.sched.lock().unwrap().spread = Duration::ZERO;
        cpus
    }

    fn even(nodes: usize, hosts: usize) -> HostCpus {
        even_of(nodes, hosts, 1)
    }

    /// `hosts` in the order of instant `at` ([`Sched::order`]).
    fn order_at(cpus: &HostCpus, at: u64, hosts: &[usize]) -> Vec<usize> {
        let mut s = cpus.sched.lock().unwrap().clone();
        s.instants = at;
        let mut v = hosts.to_vec();
        s.order(&mut v);
        v
    }

    #[test]
    fn a_cpu_model_names_its_part_and_others_have_none() {
        assert!(costs("AMD EPYC 9R14 Processor").is_some());
        assert!(costs("AMD EPYC 9R45").is_none());
        assert!(
            HostCpus::new(
                "AMD Ryzen Threadripper PRO 5955WX 16-Cores",
                32,
                32,
                US(1_000),
                &mut det_rng(1)
            )
            .is_none()
        );
    }

    #[test]
    fn each_step_takes_its_role_s_time() {
        let c = costs("AMD EPYC 9R14").unwrap();
        assert_eq!(c.time(SetupStep::Connect { dialed: true }), US(100));
        assert_eq!(c.time(SetupStep::Connect { dialed: false }), US(250));
        assert_eq!(c.time(SetupStep::Read { dialed: true }), US(750));
        assert_eq!(c.time(SetupStep::Read { dialed: false }), US(150));
    }

    #[test]
    fn the_testbed_tier_s_hosts_size_the_pool() {
        assert_eq!(host_cpus(8), 4);
        assert_eq!(host_cpus(16), 4);
        assert_eq!(host_cpus(32), 8);
    }

    /// When each of `tickets` (host, ticket) is done, stepping 10 µs from
    /// `from`, as hosts polling would.
    fn finish(cpus: &HostCpus, tickets: &[(usize, u64)], from: Duration) -> Vec<Duration> {
        let mut done = vec![None; tickets.len()];
        let mut t = from;
        while done.iter().any(Option::is_none) {
            for (d, &(h, k)) in done.iter_mut().zip(tickets) {
                if d.is_none() && cpus.left(h, k, t).is_none() {
                    *d = Some(t);
                }
            }
            t += US(10);
        }
        done.into_iter().flatten().collect()
    }

    #[test]
    fn the_base_slice_scales_with_the_vcpus() {
        assert_eq!(base_slice(4), US(2_250));
        assert_eq!(base_slice(8), US(3_000));
        assert_eq!(base_slice(16), US(3_000));
    }

    /// Work on a free vCPU takes its time; a host's work waits for its
    /// thread's before it, though a vCPU is free.
    #[test]
    fn work_alone_takes_its_time_after_its_thread_s() {
        let cpus = even(8, 8);
        let a = cpus.ask(0, US(10_000), US(1_000));
        let b = cpus.ask(0, US(10_000), US(300));
        assert_eq!(cpus.left(0, b, US(10_000)), Some(US(1_300)));
        assert_eq!(
            finish(&cpus, &[(0, a), (0, b)], US(10_000)),
            [US(11_000), US(11_300)]
        );
    }

    /// Past the vCPUs, a thread waits its turn, and one whose slice ends
    /// while another waits goes behind it.
    #[test]
    fn a_thread_runs_a_slice_then_goes_behind_the_waiting() {
        // 4 vCPUs, a 2.25 ms slice; five threads of 3 ms each at once.
        let cpus = even(8, 8);
        let o = order_at(&cpus, 0, &[0, 1, 2, 3, 4]);
        let t: Vec<_> = o
            .iter()
            .map(|&h| (h, cpus.ask(h, US(0), US(3_000))))
            .collect();
        // The instant's first four run first; at 2.25 ms its fifth takes a
        // vCPU and its fourth, last of those whose slices ended, waits until
        // the first three finish at 3 ms. The fifth runs on alone past its
        // slice: no one waits.
        assert_eq!(
            finish(&cpus, &t, US(0)),
            [US(3_000), US(3_000), US(3_000), US(3_750), US(5_250)]
        );
    }

    /// Threads woken at one instant join the queue in the instant's order,
    /// each instant's its own and each run's its own.
    #[test]
    fn each_instant_s_woken_join_in_an_order_of_its_own() {
        let cpus = even(8, 8);
        let hosts = [0, 1, 2, 3, 4];
        for (at, from) in [(0, US(0)), (1, US(10_000))] {
            let o = order_at(&cpus, at, &hosts);
            let t: Vec<_> = hosts
                .iter()
                .map(|&h| (h, cpus.ask(h, from, US(1_000))))
                .collect();
            let ends = finish(&cpus, &t, from);
            for (h, end) in hosts.iter().zip(ends) {
                let last = o.last() == Some(h);
                assert_eq!(
                    end - from,
                    US(if last { 2_000 } else { 1_000 }),
                    "{h} {o:?}"
                );
            }
        }
        let lasts: std::collections::BTreeSet<_> =
            (0..16).map(|at| order_at(&cpus, at, &hosts)[4]).collect();
        assert!(lasts.len() > 1, "{lasts:?}");
        let all: Vec<usize> = (0..32).collect();
        assert_ne!(
            order_at(&even_of(32, 32, 1), 0, &all),
            order_at(&even_of(32, 32, 2), 0, &all)
        );
    }

    /// A slice's length is the base slice give or take its spread, drawn
    /// apart for each slice.
    #[test]
    fn a_slice_s_length_falls_within_its_spread() {
        let cpus = HostCpus::new("AMD EPYC 9R14", 32, 32, US(1_000), &mut det_rng(1)).unwrap();
        let mut s = cpus.sched.lock().unwrap().clone();
        let at = (s.slice, s.spread, s.seed);
        let lens: Vec<_> = (0..64)
            .map(|i| next_slice(at, i % 4, &mut s.threads))
            .collect();
        let (lo, hi) = (US(3_000) - SLICE_SPREAD, US(3_000) + SLICE_SPREAD);
        assert!(lens.iter().all(|&l| lo <= l && l < hi), "{lens:?}");
        assert!(lens.iter().any(|&l| l < US(2_500)) && lens.iter().any(|&l| l > US(3_500)));
    }

    /// A thread's work done within the tick it waits in goes on at once, so
    /// a thread that runs on does several pieces a tick; a piece that ends
    /// in a later tick goes on at that tick.
    #[test]
    fn work_goes_on_at_the_tick_it_ends_in() {
        let cpus = even(8, 8);
        let mut ends = Vec::new();
        let mut t = US(10_000);
        for _ in 0..6 {
            let k = cpus.ask(0, t, US(300));
            while let Some(w) = cpus.wait(0, k, t) {
                assert!(w >= US(1_000));
                t += US(1_000);
            }
            ends.push(t);
        }
        // Its pieces end at 10.3, 10.6, 10.9, 11.2, 11.5 and 11.8 ms.
        let ms = |m: i64| US(m * 1_000);
        assert_eq!(ends, [ms(10), ms(10), ms(10), ms(11), ms(11), ms(11)]);
    }

    /// A thread waiting its turn goes on at the tick its work ends in, and
    /// its next piece runs on behind the first, in its slice.
    #[test]
    fn a_waiting_thread_goes_on_at_the_tick_its_turn_ends_its_work() {
        // 4 vCPUs, a 2.25 ms slice: hosts 0-3 run 3 ms each from 0; host 4,
        // runnable from 1 ms, waits for the first slice's end, 2.25 ms, then
        // runs two 0.5 ms pieces, the second asked as the first goes on.
        let cpus = even(8, 8);
        for h in 0..4 {
            cpus.ask(h, US(0), US(3_000));
        }
        let mut t = US(1_000);
        let mut ends = Vec::new();
        for _ in 0..2 {
            let k = cpus.ask(4, t, US(500));
            while let Some(w) = cpus.wait(4, k, t) {
                assert_eq!(w, US(1_000));
                t += w;
            }
            ends.push(t);
        }
        // Its pieces end at 2.75 and 3.25 ms.
        assert_eq!(ends, [US(2_000), US(3_000)]);
    }

    /// When each (host, ticket) was done.
    fn ends(cpus: &HostCpus) -> std::collections::BTreeMap<(usize, u64), Duration> {
        let s = cpus.sched.lock().unwrap();
        s.ends.iter().map(|&(h, k, at)| ((h, k), at)).collect()
    }

    /// Four vCPUs and five hosts, past an instant, of a draw whose next
    /// instant puts host 0 last.
    fn turned_at_host_1() -> HostCpus {
        let cpus = (1..)
            .map(|draw| even_of(8, 5, draw))
            .find(|c| order_at(c, 1, &[0, 1, 2, 3, 4])[4] == 0)
            .unwrap();
        let k = cpus.ask(2, US(0), US(10));
        assert_eq!(cpus.wait(2, k, US(0)), None);
        cpus.left(2, k, US(1_000));
        cpus
    }

    /// A thread woken first in an instant whose work is done within the
    /// tick goes on at once and keeps that place: the hosts that ask after
    /// it in the instant join the queue behind it, though the instant's
    /// order puts them first.
    #[test]
    fn a_thread_that_goes_on_at_once_keeps_its_place_in_the_instant() {
        let cpus = turned_at_host_1();
        let k = cpus.ask(0, US(5_000), US(500));
        assert_eq!(cpus.wait(0, k, US(5_000)), None);
        let others = [1, 2, 3, 4].map(|h| (h, cpus.ask(h, US(5_000), US(3_000))));
        cpus.left(0, k, US(10_000));
        let last = *order_at(&cpus, 1, &[1, 2, 3, 4]).last().unwrap();
        let ends = ends(&cpus);
        // Host 0 runs 5-5.5 ms; three of hosts 1-4 5-8 ms; the instant's
        // last of them from 5.5 ms.
        assert_eq!(ends[&(0, k)], US(5_500));
        for t in others {
            let end = if t.0 == last { 8_500 } else { 8_000 };
            assert_eq!(ends[&t], US(end), "{t:?}");
        }
    }

    /// A thread woken first in an instant whose work isn't done within the
    /// tick keeps its place in the instant's order, and those that ask
    /// after it go ahead of it; it goes on at the tick its work then ends
    /// in.
    #[test]
    fn a_later_ask_in_the_instant_displaces_a_thread_that_waits() {
        let cpus = turned_at_host_1();
        let k = cpus.ask(0, US(5_000), US(1_500));
        let mut t = US(5_000);
        assert!(cpus.wait(0, k, t).is_some());
        for h in 1..5 {
            cpus.ask(h, t, US(3_000));
        }
        while cpus.wait(0, k, t).is_some() {
            t += US(1_000);
        }
        // Hosts 1-4 run 5-7.25 ms; host 0 then runs 7.25-8.75 ms.
        assert_eq!(t, US(8_000));
        cpus.left(0, k, US(10_000));
        assert_eq!(ends(&cpus)[&(0, k)], US(8_750));
    }

    /// A thread whose slice ends within the tick, with another waiting,
    /// doesn't go on at once: a host that asks later in the instant joins
    /// the queue ahead of it, and its work ends a slice later.
    #[test]
    fn a_thread_whose_slice_ends_with_others_waiting_waits_for_later_asks() {
        // Four vCPUs of 2.25 ms slices; hosts 2 and 3 hog two, D (host 1)
        // runs from 1 ms, E (host 0) from 2 ms and H (host 4) waits.
        // A draw whose instant at 2 ms puts E ahead of H.
        let cpus = (1..)
            .map(|draw| even_of(6, 6, draw))
            .find(|c| order_at(c, 2, &[0, 4])[0] == 0)
            .unwrap();
        cpus.ask(2, US(0), US(20_000));
        cpus.ask(3, US(0), US(20_000));
        let d = cpus.ask(1, US(1_000), US(2_500));
        let e = cpus.ask(0, US(2_000), US(1_400));
        cpus.ask(4, US(2_000), US(5_000));
        let t = US(3_000);
        // At 3 ms E ends at 3.4 ms, and D's slice at 3.25 ms with hog 3
        // waiting; C (host 5) then asks in the instant, ahead of D.
        assert_eq!(cpus.wait(0, e, t), None);
        let d_went_on = cpus.wait(1, d, t).is_none();
        let c = cpus.ask(5, t, US(2_000));
        assert!(cpus.wait(5, c, t).is_some());
        cpus.left(0, 1, US(50_000));
        let ends = ends(&cpus);
        assert_eq!(ends[&(0, e)], US(3_400));
        // D runs again once H's and hog 2's slices end, at 4.5 ms.
        assert_eq!(ends[&(1, d)], US(4_750));
        assert!(!d_went_on, "D went on at 3 ms and ends at 4.75 ms");
    }

    /// At a step below a millisecond a host's clock keeps the sim's
    /// (turmoil's `fine_tick`), and work that waits resumes on tokio's
    /// whole ms: 1.3 ms of work asked at 0 goes on at 2 ms.
    #[test]
    fn below_a_1_ms_tick_work_that_waits_goes_on_at_a_whole_ms() {
        let tick = US(250);
        let cpus = std::sync::Arc::new(
            HostCpus::new("AMD EPYC 9R14", 8, 1, tick, &mut det_rng(1)).unwrap(),
        );
        let mut sim = turmoil::Builder::new()
            .tick_duration(tick.to_std().unwrap())
            .build();
        sim.client("h", async move {
            let t0 = tokio::time::Instant::now();
            let s0 = turmoil::sim_elapsed().unwrap();
            cpus.run(0, US(1_300)).await;
            let took = turmoil::sim_elapsed().unwrap() - s0;
            assert_eq!(t0.elapsed(), took);
            assert_eq!(took, std::time::Duration::from_millis(2));
            Ok(())
        });
        sim.run().unwrap();
    }

    /// A start burst, 32 hosts' 31 dials of 60 µs each asked at once on 8
    /// vCPUs, each dial waiting in turn (`HostCpus::run`): every one goes
    /// on at the tick its work ends in or the next, never before, whatever
    /// the run's draw, its slices spread.
    #[test]
    fn a_start_burst_s_dials_go_on_at_the_ticks_they_end_in() {
        let tick = US(1_000);
        for draw in [1, 2, 3] {
            let cpus = HostCpus::new("AMD EPYC 9R14", 32, 32, tick, &mut det_rng(draw)).unwrap();
            let mut went_on = Vec::new();
            let mut waiting = Vec::new();
            for h in 0..32 {
                for _ in 0..31 {
                    let k = cpus.ask(h, US(0), US(60));
                    match cpus.wait(h, k, US(0)) {
                        None => went_on.push((h, k, US(0))),
                        Some(_) => waiting.push((h, k)),
                    }
                }
            }
            let mut now = US(0);
            while !waiting.is_empty() {
                now += tick;
                waiting.retain(|&(h, k)| {
                    let wait = cpus.wait(h, k, now);
                    if wait.is_none() {
                        went_on.push((h, k, now));
                    }
                    wait.is_some()
                });
            }
            cpus.left(0, 1, now + US(10_000));
            let ends = ends(&cpus);
            assert_eq!(went_on.len(), 32 * 31);
            for (h, k, at) in went_on {
                let end = ends[&(h, k)];
                assert!(
                    at - tick < end && end <= at + tick,
                    "{h} {k} went on at {at:?}, ends at {end:?}"
                );
            }
        }
    }
}
