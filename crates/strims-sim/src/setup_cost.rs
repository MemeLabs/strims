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
//! waits for their sum on the host's CPU before the pass's writes go
//! (`strims_node::Net::setup_wait`); each dial takes its time there before
//! its SYN goes.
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
//! host's scheduler gives it ([`HostCpus`]): a slice at a time, the
//! kernel's base slice, behind the other runnable threads, so a long pass
//! stops mid-way while three others a vCPU run theirs. The stops come from
//! how many nodes are setting links up at once, not from a fit of one
//! node's: a node with the host to itself waits its work's time alone,
//! though every wait of some time ends on one of the sim's ticks, so even
//! an uncontended dial's 0.06 ms holds its SYN to the next tick (up to
//! 1 ms).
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
/// c7a.2xlarge's 8 vCPUs), on [`HostCpus`]' 3 ms slices: a dial 0.06 ms
/// (the viewers' links' SYN-ACKs come back over 6 ms, all 32 nodes' 31
/// dials each out by then), a dialed connection to its first write 0.25 ms
/// (the viewers' passes over their links' SYN-ACKs, which hold their seed
/// link's first write: its tail), the seed's accepted connection with the
/// AES link init it brings 0.25 ms (its read pace while it runs), a
/// viewer's read of the seed's AES init and `PeerInit` 0.5 ms and the
/// seed's of the viewer's `PeerInit` 0.15 ms (the viewers' replies and the
/// seed's next). They are the fit's weights under the sim's tick, not a
/// node's measured times: every wait of some time ends on a tick, so a
/// step's time moves a thread's turns on the vCPUs and its place among the
/// others, and a lone 0.06 ms dial waits up to 1 ms. Of the 8-seed twins
/// tried, this one's setup timing, seed
/// and viewers together, is the testbed's closest; a dialed connection of
/// 0.12 ms leaves the viewers' dials no tail, a dial of 0.12 ms spreads
/// their SYN-ACKs over 10 ms.
pub(crate) const SETUP_BY_CPU: &[(&str, StepCosts)] = &[(
    "EPYC 9R14",
    StepCosts {
        dial: 60,
        connect: [250, 250],
        read: [500, 150],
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

/// A testbed host's vCPUs, which every native node's dials and link setups
/// take their time on, as its scheduler shares them: a node's thread with
/// work is runnable, in one queue; a free vCPU runs the queue's first for
/// a slice ([`base_slice`]), and at the slice's end, while others wait, the
/// thread goes behind them with what work it has left. A thread's work
/// runs in the order it asked. Threads that become runnable at one instant
/// (the sim's tick) join the queue in turn, from a host one further along
/// at each such instant, so no host's place among them is fixed.
#[derive(Debug)]
pub(crate) struct HostCpus {
    costs: &'static StepCosts,
    sched: Mutex<Sched>,
}

/// [`HostCpus`]' state, simulated up to `now`, in true time since the
/// run's start.
#[derive(Debug)]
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
    /// The instants threads woke at so far, which turn their order.
    instants: usize,
    threads: Vec<Thread>,
}

/// A node thread's work: what each piece it asked for has left, in turn,
/// and how many it asked for and finished.
#[derive(Debug, Default)]
struct Thread {
    work: VecDeque<Duration>,
    asked: u64,
    done: u64,
}

impl HostCpus {
    /// The vCPUs of a testbed host of CPU model `cpu` and `nodes` native
    /// nodes ([`host_cpus`]), for a run of `hosts` hosts, if the model has a
    /// fit.
    pub(crate) fn new(cpu: &str, nodes: usize, hosts: usize) -> Option<HostCpus> {
        let vcpus = host_cpus(nodes);
        Some(HostCpus {
            costs: costs(cpu)?,
            sched: Mutex::new(Sched {
                slice: base_slice(vcpus),
                now: Duration::ZERO,
                vcpus: vec![None; vcpus],
                queue: VecDeque::new(),
                woken: Vec::new(),
                instants: 0,
                threads: (0..hosts).map(|_| Thread::default()).collect(),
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
    /// (turmoil's true time), on the vCPUs; at once for no work, which
    /// leaves the thread's turns as they were.
    pub(crate) async fn run(&self, host: usize, cpu: Duration) {
        if cpu <= Duration::ZERO {
            return;
        }
        let now = || Duration::from(turmoil::sim_elapsed().unwrap_or_default());
        let ticket = self.ask(host, now(), cpu);
        while let Some(left) = self.left(host, ticket, now()) {
            tokio::time::sleep(left.to_std().unwrap_or_default()).await;
        }
    }

    /// Host `host`'s thread asks for work of `cpu` at `now`: its ticket for
    /// [`HostCpus::left`].
    fn ask(&self, host: usize, now: Duration, cpu: Duration) -> u64 {
        let mut s = self.sched.lock().unwrap_or_else(PoisonError::into_inner);
        s.advance(now);
        let Some(t) = s.threads.get_mut(host) else {
            return 0;
        };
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
    /// least it has left: its own and its thread's before it.
    fn left(&self, host: usize, ticket: u64, now: Duration) -> Option<Duration> {
        let mut s = self.sched.lock().unwrap_or_else(PoisonError::into_inner);
        s.advance(now);
        let t = s.threads.get(host)?;
        let ahead = usize::try_from(ticket.checked_sub(t.done)?).ok()?;
        (ahead > 0).then(|| {
            t.work
                .iter()
                .take(ahead)
                .fold(Duration::ZERO, |sum, &w| sum + w)
        })
    }
}

impl Sched {
    /// Runs the vCPUs from `now` to `to`. The threads that woke at `now`
    /// join the queue first, in turn from a host one further along at
    /// each instant.
    fn advance(&mut self, to: Duration) {
        if to <= self.now {
            return;
        }
        if !self.woken.is_empty() {
            let hosts = self.threads.len().max(1);
            let first = self.instants % hosts;
            self.instants += 1;
            let mut woken = std::mem::take(&mut self.woken);
            woken.sort_by_key(|&h| (h + hosts - first) % hosts);
            self.queue.extend(woken);
        }
        loop {
            for v in self.vcpus.iter_mut().filter(|v| v.is_none()) {
                let Some(h) = self.queue.pop_front() else {
                    break;
                };
                *v = Some((h, self.now + self.slice));
            }
            let next = self
                .vcpus
                .iter()
                .flatten()
                .filter_map(|&(h, end)| {
                    let w = self.threads.get(h)?.work.front()?;
                    Some(end.min(self.now + *w))
                })
                .min();
            let step_to = next.map_or(to, |n| n.min(to));
            let dt = step_to - self.now;
            for &(h, _) in self.vcpus.iter().flatten() {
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
                let Some(t) = self.threads.get_mut(h) else {
                    *v = None;
                    continue;
                };
                while t.work.front().is_some_and(|w| *w <= Duration::ZERO) {
                    t.work.pop_front();
                    t.done += 1;
                }
                if t.work.is_empty() {
                    *v = None;
                } else if end <= self.now {
                    if self.queue.is_empty() {
                        *v = Some((h, self.now + self.slice));
                    } else {
                        self.queue.push_back(h);
                        *v = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    const US: fn(i64) -> Duration = Duration::from_micros;

    #[test]
    fn a_cpu_model_names_its_part_and_others_have_none() {
        assert!(costs("AMD EPYC 9R14 Processor").is_some());
        assert!(costs("AMD EPYC 9R45").is_none());
        assert!(HostCpus::new("AMD Ryzen Threadripper PRO 5955WX 16-Cores", 32, 32).is_none());
    }

    #[test]
    fn each_step_takes_its_role_s_time() {
        let c = costs("AMD EPYC 9R14").unwrap();
        assert_eq!(c.time(SetupStep::Connect { dialed: true }), US(250));
        assert_eq!(c.time(SetupStep::Connect { dialed: false }), US(250));
        assert_eq!(c.time(SetupStep::Read { dialed: true }), US(500));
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
        let cpus = HostCpus::new("AMD EPYC 9R14", 8, 8).unwrap();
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
        let cpus = HostCpus::new("AMD EPYC 9R14", 8, 8).unwrap();
        let t: Vec<_> = (0..5).map(|h| (h, cpus.ask(h, US(0), US(3_000)))).collect();
        // Hosts 0-3 run first; at 2.25 ms host 4 takes a vCPU and host 3,
        // last of those whose slices ended, waits until 0-2 finish at 3 ms.
        // Host 4 runs on alone past its slice: no one waits.
        assert_eq!(
            finish(&cpus, &t, US(0)),
            [US(3_000), US(3_000), US(3_000), US(3_750), US(5_250)]
        );
    }

    /// Threads woken at one instant join the queue from a host one further
    /// along at each instant.
    #[test]
    fn each_instant_s_woken_join_from_the_next_host() {
        let cpus = HostCpus::new("AMD EPYC 9R14", 8, 8).unwrap();
        let first: Vec<_> = (0..5).map(|h| (h, cpus.ask(h, US(0), US(1_000)))).collect();
        assert_eq!(
            finish(&cpus, &first, US(0)),
            [US(1_000), US(1_000), US(1_000), US(1_000), US(2_000)]
        );
        let next: Vec<_> = (0..5)
            .map(|h| (h, cpus.ask(h, US(10_000), US(1_000))))
            .collect();
        assert_eq!(
            finish(&cpus, &next, US(10_000)),
            [US(12_000), US(11_000), US(11_000), US(11_000), US(11_000)]
        );
    }
}
