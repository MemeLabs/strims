// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Meter records: every input and reading comes back to the bit through a
//! dump, and a body is untrusted input.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use slotmap::KeyData;
use strims_base::path::PathReading;
use strims_base::time::{Duration, Stamp, Time};
use strims_binmap::Bin;
use strims_ppspp::meter_log::{
    BudgetFacts, CapacityParts, ChannelFacts, MeterInput, MeterLinkKind, MeterPick, MeterReading,
    MeterRecord, MeterTick, PickedMeter, ReadingParts, SwarmFacts,
};
use strims_ppspp::meter_obs::Class;
use strims_ppspp::{FrameRead, PeerKey, PushReadReport, ReadUnit, SeedAllocation, SwarmKey};
use strims_ppspp_capture::meter::{
    MeterEntry, VERSION, decode, encode, encode_lost, encode_version,
};
use strims_ppspp_capture::{Clock, Header, Reader, Record, Writer};

fn t0() -> Time {
    Time::from_unix_millis(1_700_000_000_000)
}

fn key(slot: u32, version: u32) -> KeyData {
    KeyData::from_ffi(u64::from(version) << 32 | u64::from(slot))
}

fn peer(slot: u32) -> PeerKey {
    key(slot, 1).into()
}

fn swarm(slot: u32) -> SwarmKey {
    key(slot, 3).into()
}

/// A NaN with a payload, which only its bits tell from another.
fn nan() -> f64 {
    f64::from_bits(0x7ff8_0000_dead_beef)
}

fn tick(full: bool) -> MeterTick {
    if !full {
        return MeterTick {
            links: Vec::new(),
            reports: Vec::new(),
            hint: None,
            reads_unsent: false,
            swarms: Vec::new(),
            channels: Vec::new(),
        };
    }
    let path = PathReading {
        samples: u64::MAX,
        at: Time::NIL,
        rtt: Duration::from_nanos(i64::MIN),
        base: Some(Duration::from_nanos(i64::MAX)),
        recent_min: None,
        in_flight: 1,
        rate: Some(u64::MAX),
        queued: None,
        written_since: 0,
    };
    let unit = ReadUnit {
        bin: Bin(u64::MAX),
        bytes: u32::MAX,
        span: Duration::SECOND,
    };
    let facts = SwarmFacts {
        swarm: swarm(2),
        seed: true,
        allocation: SeedAllocation::Adaptive,
        pinned: false,
        streams: u16::MAX,
        stream_rate: -0.0,
        early_rate: Some(nan()),
        elapsed: Duration::SECOND,
        neighbours: 64,
        budget: Some(BudgetFacts {
            measured: true,
            slots: 3,
            paid: 1,
            copies: 2,
            window: 4,
            cut: false,
            window_cut: true,
            rate: f64::MIN_POSITIVE / 2.0,
            binds: true,
        }),
        children: vec![0, usize::MAX],
        interior: Some(7),
        parents: vec![None, Some(peer(4))],
        committed: f64::INFINITY,
    };
    let bare = SwarmFacts {
        allocation: SeedAllocation::Default,
        early_rate: None,
        budget: None,
        children: Vec::new(),
        interior: None,
        parents: Vec::new(),
        ..facts.clone()
    };
    // A budget for each flag alone, so that none passes for another.
    let flagged = (0..4).map(|i| SwarmFacts {
        budget: Some(BudgetFacts {
            measured: i == 0,
            cut: i == 1,
            window_cut: i == 2,
            binds: i == 3,
            ..facts.budget.unwrap()
        }),
        ..bare.clone()
    });
    let swarms = [facts.clone(), bare.clone()]
        .into_iter()
        .chain(flagged)
        .collect();
    MeterTick {
        links: vec![(peer(1), Some(path)), (peer(2), None)],
        reports: vec![
            PushReadReport {
                peer: peer(1),
                swarm: swarm(2),
                at: t0() - Duration::MILLISECOND,
                units: [Some(unit), None],
            },
            PushReadReport {
                peer: peer(2),
                swarm: swarm(2),
                at: t0(),
                units: [Some(unit), Some(unit)],
            },
        ],
        hint: Some(0),
        reads_unsent: true,
        swarms,
        channels: vec![ChannelFacts {
            peer: peer(1),
            swarm: swarm(2),
            takes: 1,
            gives: 0,
            queued_push_bytes: u64::MAX,
            queued_answer_bytes: 0,
        }],
    }
}

fn reading(capacity: CapacityParts) -> MeterReading {
    MeterReading::from_parts(ReadingParts {
        rate: u64::MAX,
        busy: nan(),
        budget_busy: Some(-0.0),
        busy_recent: 1.0 / 3.0,
        push_busy_recent: 0.0,
        hint: None,
        others: f64::NEG_INFINITY,
        queue_delay: Some(Duration::ZERO),
        latest_delay: None,
        delivered: 5e-324,
        capacity,
    })
}

/// Every input, every value of it that takes a form of its own.
fn records() -> Vec<MeterRecord> {
    let mut inputs = vec![
        MeterInput::Hint(None),
        MeterInput::Hint(Some(u64::MAX)),
        MeterInput::Meter(MeterPick {
            meter: PickedMeter::Uplink,
            peers: vec![peer(1), peer(u32::MAX - 1)],
        }),
        MeterInput::Meter(MeterPick {
            meter: PickedMeter::Busy,
            peers: Vec::new(),
        }),
        MeterInput::Meter(MeterPick {
            meter: PickedMeter::Carried,
            peers: Vec::new(),
        }),
        MeterInput::PeerAdded(PeerKey::default()),
        MeterInput::PeerRemoved {
            peer: peer(1),
            clock: Time::NIL,
        },
        MeterInput::SwarmAdded {
            swarm: swarm(1),
            hybrid: true,
        },
        MeterInput::SwarmRemoved(swarm(1)),
        MeterInput::Control {
            peer: peer(1),
            swarm: swarm(1),
            bytes: 9,
        },
        MeterInput::Wrote {
            peer: peer(1),
            bytes: 1 << 40,
        },
        MeterInput::LinkWritten {
            peer: peer(1),
            bytes: 0,
        },
        MeterInput::Info,
        MeterInput::Unsent {
            peer: peer(1),
            bytes: None,
        },
        MeterInput::Unsent {
            peer: peer(1),
            bytes: Some(1),
        },
        MeterInput::Tick(Box::new(tick(false))),
        MeterInput::Tick(Box::new(tick(true))),
    ];
    for kind in [
        MeterLinkKind::Tcp,
        MeterLinkKind::WebSocket,
        MeterLinkKind::DataChannel,
        MeterLinkKind::Other,
    ] {
        inputs.push(MeterInput::Link {
            peer: peer(1),
            kind,
        });
    }
    for (i, class) in Class::ALL.into_iter().enumerate() {
        let data = i < 2;
        inputs.push(MeterInput::Taken {
            peer: peer(1),
            class,
            bytes: 1500,
            swarm: data.then(|| swarm(1)),
            unit: data.then_some(u32::MAX),
        });
    }
    for bits in 0..8 {
        inputs.push(MeterInput::Queued {
            backlog: bits & 1 != 0,
            budget: bits & 2 != 0,
            pushes: bits & 4 != 0,
        });
    }
    for (started, read) in [
        (None, None),
        (Some(i64::MIN), Some(i64::MAX)),
        (Some(5), None),
        (None, Some(-5)),
    ] {
        inputs.push(MeterInput::Received {
            peer: peer(1),
            read: FrameRead {
                started: started.map(Stamp::from_nanos),
                read: read.map(Stamp::from_nanos),
                len: 65_536,
            },
        });
    }
    for bits in 0..4 {
        inputs.push(MeterInput::Pushed {
            peer: peer(1),
            swarm: swarm(1),
            unit: 3,
            stream: u16::MAX,
            bytes: 1024,
            requested: bits & 1 != 0,
            parent: bits & 2 != 0,
        });
    }
    let mut records: Vec<MeterRecord> = inputs
        .into_iter()
        .enumerate()
        .map(|(i, input)| MeterRecord {
            // Times that step back and none at all.
            at: match i % 5 {
                0 => Time::NIL,
                1 => t0() - Duration::SECOND,
                _ => t0() + Duration::from_nanos(i as i64 * 1_000_001),
            },
            input,
            read: None,
        })
        .collect();
    for capacity in [
        CapacityParts::Busy {
            latest_floor: Some(Duration::MILLISECOND),
            drained: None,
            draining: true,
            written_peak: nan(),
        },
        CapacityParts::Busy {
            latest_floor: None,
            drained: Some(2.5),
            draining: false,
            written_peak: 0.0,
        },
        CapacityParts::Uplink {
            capacity: Some(nan()),
            queue: true,
            shown: false,
        },
        CapacityParts::Uplink {
            capacity: None,
            queue: false,
            shown: true,
        },
        CapacityParts::Carried {
            capacity: Some(f64::MIN_POSITIVE),
            queue: true,
        },
        CapacityParts::Carried {
            capacity: None,
            queue: false,
        },
    ] {
        records.push(MeterRecord {
            at: t0(),
            input: MeterInput::Info,
            read: Some(reading(capacity)),
        });
    }
    records
}

/// A dump of `records`, a record without a time written at the latest
/// before it.
fn dump(records: &[MeterRecord]) -> Vec<u8> {
    let header = Header {
        clock: Clock::Node,
        origin: t0(),
        file: 0,
        node: b"n",
        label: "",
    };
    let mut w = Writer::new(Vec::new(), &header).unwrap();
    let mut time = t0();
    for r in records {
        if !r.at.is_nil() {
            time = r.at;
        }
        let mut body = Vec::new();
        encode(r, time, &mut body);
        w.write(time, &Record::Meter(&body)).unwrap();
    }
    w.into_inner()
}

fn read(bytes: &[u8]) -> Vec<MeterEntry> {
    let mut reader = Reader::new(bytes).unwrap();
    let mut out = Vec::new();
    while let Some(e) = reader.next_record() {
        let e = e.unwrap();
        let Record::Meter(body) = e.record else {
            panic!("{:?}", e.record);
        };
        out.push(decode(e.time, body).unwrap());
    }
    out
}

/// A record's values, floats by their bits: equal text and equal readings are
/// equal bits, where `==` would tell no NaN from itself.
fn assert_same(a: &MeterRecord, b: &MeterRecord) {
    assert_eq!(a.at, b.at, "{a:?}");
    match (&a.read, &b.read) {
        (Some(x), Some(y)) => assert!(x.same_bits(y), "{a:?} {b:?}"),
        (x, y) => assert_eq!(x.is_some(), y.is_some(), "{a:?}"),
    }
    assert_eq!(format!("{:?}", a.input), format!("{:?}", b.input));
    // `Debug` prints one NaN for all: the encoding holds the bits.
    let bytes = |r: &MeterRecord| {
        let mut body = Vec::new();
        encode(r, t0(), &mut body);
        body
    };
    assert_eq!(bytes(a), bytes(b), "{a:?}");
}

#[test]
fn every_meter_record_comes_back_to_the_bit() {
    let records = records();
    let got = read(&dump(&records));
    assert_eq!(got.len(), records.len());
    for (r, e) in records.iter().zip(got) {
        let MeterEntry::Record(e) = e else {
            panic!("{e:?}");
        };
        assert_same(r, &e);
    }
}

/// The bits `Debug` can't show: each float of a tick and a reading.
#[test]
fn a_nan_keeps_its_payload() {
    let r = MeterRecord {
        at: t0(),
        input: MeterInput::Tick(Box::new(tick(true))),
        read: Some(reading(CapacityParts::Uplink {
            capacity: Some(nan()),
            queue: false,
            shown: false,
        })),
    };
    let mut body = Vec::new();
    encode(&r, t0(), &mut body);
    let MeterEntry::Record(got) = decode(t0(), &body).unwrap() else {
        panic!();
    };
    let MeterInput::Tick(t) = &got.input else {
        panic!();
    };
    assert_eq!(t.swarms[0].early_rate.unwrap().to_bits(), nan().to_bits());
    assert_eq!(t.swarms[0].stream_rate.to_bits(), (-0.0f64).to_bits());
    assert_eq!(got.read.unwrap().parts().busy.to_bits(), nan().to_bits());
}

/// A pick's meter is the byte the uplink meter's flag was, 0 for the busy
/// time's and 1 for the uplink meter's, and 2 for the carried meter's; a
/// reading's meter is its tag of the same values.
#[test]
fn a_picks_meter_is_the_byte_its_flag_was() {
    let body = |input: MeterInput, read: Option<MeterReading>| {
        let mut body = Vec::new();
        encode(
            &MeterRecord {
                at: t0(),
                input,
                read,
            },
            t0(),
            &mut body,
        );
        body
    };
    for (n, meter) in [PickedMeter::Busy, PickedMeter::Uplink, PickedMeter::Carried]
        .into_iter()
        .enumerate()
    {
        let pick = MeterInput::Meter(MeterPick {
            meter,
            peers: Vec::new(),
        });
        // The tag, the meter, an empty list of peers.
        assert_eq!(body(pick, None), [2, n as u8, 0], "{meter:?}");
    }
    let tag = |capacity| {
        let b = body(MeterInput::Info, Some(reading(capacity)));
        let ended = |n: usize| b[b.len() - n];
        // After the meter's byte: of the busy time's a duration's flag, a
        // capacity's, a flag and 8 bytes; of the uplink meter's a capacity's
        // flag and two flags; of the carried meter's one flag.
        ended(match capacity {
            CapacityParts::Busy { .. } => 12,
            CapacityParts::Uplink { .. } => 4,
            CapacityParts::Carried { .. } => 3,
        })
    };
    let busy = CapacityParts::Busy {
        latest_floor: None,
        drained: None,
        draining: false,
        written_peak: 0.0,
    };
    let uplink = CapacityParts::Uplink {
        capacity: None,
        queue: false,
        shown: false,
    };
    let carried = CapacityParts::Carried {
        capacity: None,
        queue: false,
    };
    assert_eq!([tag(busy), tag(uplink), tag(carried)], [0, 1, 2]);
}

#[test]
fn the_version_comes_back() {
    let mut body = Vec::new();
    encode_version(&mut body);
    assert_eq!(decode(t0(), &body), Ok(MeterEntry::Version(VERSION)));
}

#[test]
fn a_lost_count_comes_back() {
    let mut body = Vec::new();
    encode_lost(u64::MAX, &mut body);
    assert_eq!(decode(t0(), &body), Ok(MeterEntry::Lost(u64::MAX)));
}

/// A body cut anywhere, or with a byte more, is refused.
#[test]
fn a_cut_or_longer_body_is_refused() {
    for r in records() {
        let mut body = Vec::new();
        encode(&r, t0(), &mut body);
        for n in 0..body.len() {
            assert!(decode(t0(), &body[..n]).is_err(), "{r:?} cut at {n}");
        }
        body.push(0);
        assert!(decode(t0(), &body).is_err(), "{r:?} with a byte more");
    }
}

proptest! {
    #![proptest_config(Config {
        cases: Config::default().cases.max(4096),
        rng_seed: RngSeed::Fixed(0x6d_6574_6572),
        failure_persistence: None,
        ..Config::default()
    })]

    #[test]
    fn no_body_panics_the_decoder(body in proptest::collection::vec(any::<u8>(), 0..256)) {
        let _ = decode(t0(), &body);
    }

    #[test]
    fn no_flipped_byte_panics_the_decoder(i in any::<prop::sample::Index>(), j in any::<prop::sample::Index>(), v in any::<u8>()) {
        let records = records();
        let r = &records[i.index(records.len())];
        let mut body = Vec::new();
        encode(r, t0(), &mut body);
        let j = j.index(body.len());
        body[j] = v;
        let _ = decode(t0(), &body);
    }
}
