// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The legacy controller's swarm options ([`PushMode`], [`SeedPolicy`]).

/// How the scheduler mixes push into pull; see
/// [`scheduler_peer::push`](super::scheduler_peer::push). Local to this
/// node: every mode speaks the same v2 messages, so nodes in different
/// modes interoperate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PushMode {
    /// The crate's default, resolved by `SwarmOptions::default_options`
    /// (zero means default, as for every other option).
    #[default]
    Default,
    /// Pull only; HAVEs and the requests they trigger wait for the next
    /// tick.
    Off,
    /// Pull only, but HAVEs go out as soon as chunks are stored and
    /// requests as soon as HAVEs make bins requestable (coalesced per frame
    /// handled).
    EagerHave,
    /// `EagerHave` plus push subscriptions (STREAM_REQUEST/OPEN) with
    /// per-bin deadlines that release missed chunks to pull, parent
    /// selection, the Thicket one-interior-stream constraint and upload
    /// admission control.
    Hybrid,
}

impl PushMode {
    /// The mode `Default` resolves to.
    pub const DEFAULT: PushMode = PushMode::Hybrid;

    /// `Default` resolved.
    pub fn resolve(self) -> PushMode {
        match self {
            PushMode::Default => PushMode::DEFAULT,
            m => m,
        }
    }
}

/// How a seed in [`PushMode::Hybrid`] spends its upload; see
/// [`scheduler_peer::push`](super::scheduler_peer::push). Local to this
/// node, like `push_mode`; a non-seed ignores it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeedPolicy {
    pub allocation: SeedAllocation,
    pub qos: SeedQos,
}

impl SeedPolicy {
    /// The admitting seed, with equal uplink shares.
    pub const ADMISSION: SeedPolicy = SeedPolicy {
        allocation: SeedAllocation::Admission,
        qos: SeedQos::Equal,
    };
    /// The adaptive seed, with uplink shares by allocation.
    pub const ADAPTIVE: SeedPolicy = SeedPolicy {
        allocation: SeedAllocation::Adaptive,
        qos: SeedQos::ByAllocation,
    };

    /// Each `Default` field resolved.
    pub fn resolve(self) -> SeedPolicy {
        SeedPolicy {
            allocation: self.allocation.resolve(),
            qos: self.qos.resolve(),
        }
    }
}

/// Which push subscriptions a seed accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SeedAllocation {
    /// The crate's default, resolved by `SwarmOptions::default_options`.
    #[default]
    Default,
    /// First come, while the projected upload stays under the admission
    /// target.
    Admission,
    /// The whole copies its measured upload pays for, to the neighbours
    /// nearest it; see
    /// [`scheduler_peer::push::seed`](super::scheduler_peer::push::seed).
    Adaptive,
}

impl SeedAllocation {
    /// The allocation `Default` resolves to.
    pub const DEFAULT: SeedAllocation = SeedAllocation::Adaptive;

    /// `Default` resolved.
    pub fn resolve(self) -> SeedAllocation {
        match self {
            SeedAllocation::Default => SeedAllocation::DEFAULT,
            a => a,
        }
    }
}

/// How a seed weights its peers' shares of its uplink.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SeedQos {
    /// The crate's default, resolved by `SwarmOptions::default_options`.
    #[default]
    Default,
    /// By reciprocity, like any node: a seed receives no data, so every
    /// peer gets an equal share.
    Equal,
    /// Each peer at least in proportion to the streams pushed to it, and
    /// the minimum weight for peers it pushes nothing to: pushes leave at
    /// the rate each subscriber needs, and pull answers take what they
    /// leave.
    ByAllocation,
}

impl SeedQos {
    /// The shares `Default` resolves to.
    pub const DEFAULT: SeedQos = SeedQos::ByAllocation;

    /// `Default` resolved.
    pub fn resolve(self) -> SeedQos {
        match self {
            SeedQos::Default => SeedQos::DEFAULT,
            q => q,
        }
    }
}
