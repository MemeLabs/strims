// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node's metrics over the last minutes, as the activity monitor's
//! charts, tables and tree.

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::mem;
use std::rc::Rc;

use prost::Message as _;
use prost_reflect::{
    DescriptorPool, DynamicMessage, Kind, MessageDescriptor, ReflectMessage, Value,
};
use strims_proto::metrics::v1::{DriverMetrics, LinkInfo, LinkKind, Metrics};

/// How far apart the samples are.
pub const INTERVAL_MS: i32 = 1000;
/// The time the charts span.
pub const SPAN_SECS: f64 = 240.0;
/// The most points a line keeps, however fast the samples come.
const MAX_POINTS: usize = 240;
/// A time in Unix seconds, and the value then.
pub type Point = (f64, f64);

/// One line of a chart.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub key: String,
    /// Empty for a chart's only line.
    pub label: String,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub key: String,
    pub title: String,
    pub unit: &'static str,
    pub series: Vec<Series>,
    /// The second line is drawn below the axis, and both are filled.
    pub mirror: bool,
}

/// Rows under column headings, or without headings a name and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub title: &'static str,
    pub columns: &'static [&'static str],
    pub rows: Vec<Vec<String>>,
}

/// What a tab shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    pub charts: Vec<Chart>,
    pub tables: Vec<Table>,
}

impl Tab {
    /// The player's rows.
    pub fn player(rows: Vec<(String, String)>) -> Tab {
        let mut tab = Tab::default();
        if !rows.is_empty() {
            tab.tables.push(Table {
                title: "",
                columns: &[],
                rows: rows.into_iter().map(|(k, v)| vec![k, v]).collect(),
            });
        }
        tab
    }
}

/// A value of one line in one sample.
struct Sample {
    key: String,
    label: String,
    value: f64,
}

fn sample(key: impl Into<String>, label: impl Into<String>, value: f64) -> Sample {
    Sample {
        key: key.into(),
        label: label.into(),
        value,
    }
}

struct Line {
    key: String,
    label: String,
    points: VecDeque<Point>,
}

/// A line per key, in the order they first appear, each labelled from the
/// last sample that has it. Samples of one key add up.
struct Lines {
    /// Whether the lines are the values' growth per second, between samples
    /// that follow each other and both have them. Counters only grow, so a
    /// fall is a restart or something that left the sum, and reads as 0.
    rate: bool,
    lines: Vec<Line>,
    /// The last sample's time and values.
    before: (f64, BTreeMap<String, f64>),
}

impl Lines {
    fn new(rate: bool) -> Lines {
        Lines {
            rate,
            lines: Vec::new(),
            before: Default::default(),
        }
    }

    fn push(&mut self, now: f64, samples: Vec<Sample>) {
        let mut values = BTreeMap::new();
        let mut labels = BTreeMap::new();
        let mut order = Vec::new();
        for s in samples {
            *values.entry(s.key.clone()).or_insert(0.0) += s.value;
            if labels.insert(s.key.clone(), s.label).is_none() {
                order.push(s.key);
            }
        }
        for line in &mut self.lines {
            if let Some(label) = labels.remove(&line.key) {
                line.label = label;
            }
        }
        for key in order {
            if let Some(label) = labels.remove(&key) {
                self.lines.push(Line {
                    key,
                    label,
                    points: VecDeque::new(),
                });
            }
        }
        let dt = now - self.before.0;
        let start = now - SPAN_SECS;
        self.lines.retain_mut(|line| {
            let points = &mut line.points;
            // The clock was set back.
            while points.back().is_some_and(|p| p.0 > now) {
                points.pop_back();
            }
            let value = values.get(&line.key);
            if let Some(value) = value {
                if !self.rate {
                    points.push_back((now, *value));
                } else if let Some(last) = self.before.1.get(&line.key).filter(|_| dt > 0.0) {
                    points.push_back((now, ((value - last) / dt).max(0.0)));
                }
            }
            // One before the span stays, for the line that enters it.
            while points.len() > MAX_POINTS || points.get(1).is_some_and(|p| p.0 < start) {
                points.pop_front();
            }
            value.is_some() || points.back().is_some_and(|p| p.0 >= start)
        });
        self.before = (now, values);
    }

    fn series(&self) -> Vec<Series> {
        let series = self.lines.iter().map(|l| Series {
            key: l.key.clone(),
            label: l.label.clone(),
            points: l.points.iter().copied().collect(),
        });
        series.collect()
    }
}

/// A counter's title, unit and value.
type Counter = (&'static str, &'static str, fn(&Metrics) -> Option<u64>);

const COUNTERS: [Counter; 5] = [
    ("Allocations", "/s", |m| m.memory.map(|m| m.allocations)),
    ("Allocated", "B/s", |m| m.memory.map(|m| m.allocated_bytes)),
    ("Loop Iterations", "/s", |m| {
        driver(m).map(|d| d.loop_iterations)
    }),
    ("Queries", "/s", |m| driver(m).map(|d| d.queries)),
    ("Query Wakes", "/s", |m| driver(m).map(|d| d.query_wakes)),
];

/// The latest sample, and the charts' lines up to it. A sample can be large,
/// so of those before it only the lines' points are kept.
pub struct History {
    latest: Option<Metrics>,
    heap: Lines,
    counters: [Lines; COUNTERS.len()],
    links: Ways,
    webrtc: Ways,
    swarms: Ways,
    latency: Lines,
}

impl Default for History {
    fn default() -> History {
        History {
            latest: None,
            heap: Lines::new(false),
            counters: std::array::from_fn(|_| Lines::new(true)),
            links: Ways::default(),
            webrtc: Ways::default(),
            swarms: Ways::default(),
            latency: Lines::new(false),
        }
    }
}

/// Bytes a second read, and written.
struct Ways {
    read: Lines,
    written: Lines,
}

impl Default for Ways {
    fn default() -> Ways {
        Ways {
            read: Lines::new(true),
            written: Lines::new(true),
        }
    }
}

impl Ways {
    fn push(&mut self, now: f64, samples: impl Fn(Way) -> Vec<Sample>) {
        self.read.push(now, samples(Way::In));
        self.written.push(now, samples(Way::Out));
    }
}

fn driver(m: &Metrics) -> Option<DriverMetrics> {
    m.node.as_ref().and_then(|n| n.driver)
}

fn seconds(m: &Metrics) -> f64 {
    m.time as f64 / 1e9
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn short(id: &[u8]) -> String {
    hex(id.get(..4).unwrap_or(id))
}

fn links(m: &Metrics) -> &[LinkInfo] {
    m.node.as_ref().map_or(&[], |n| &n.links)
}

fn is_webrtc(link: &LinkInfo) -> bool {
    link.kind() == LinkKind::Webrtc
}

fn link_label(link: &LinkInfo) -> String {
    let kind = match link.kind() {
        LinkKind::Tcp => "TCP",
        LinkKind::Ws => "WebSocket",
        LinkKind::Webrtc => "WebRTC",
        LinkKind::Other => "other",
    };
    let host = short(&link.host_id);
    format!("{} {kind}", if host.is_empty() { "?" } else { &host })
}

#[derive(Clone, Copy)]
enum Way {
    In,
    Out,
}

/// The bytes the links `pick` picks carried; links to one host over one
/// transport share a line.
fn link_bytes(m: &Metrics, way: Way, pick: fn(&LinkInfo) -> bool) -> Vec<Sample> {
    links(m)
        .iter()
        .filter(|l| pick(l))
        .map(|l| {
            let c = l.metrics.unwrap_or_default();
            let bytes = match way {
                Way::In => c.read_bytes,
                Way::Out => c.write_bytes,
            };
            let key = format!("{}/{}", hex(&l.host_id), l.kind);
            sample(key, link_label(l), bytes as f64)
        })
        .collect()
}

/// The data bytes each swarm's channels carried, over all peers. A swarm
/// without channels counts 0.
fn swarm_bytes(m: &Metrics, way: Way) -> Vec<Sample> {
    let Some(runner) = m.node.as_ref().and_then(|n| n.runner.as_ref()) else {
        return Vec::new();
    };
    let mut sums = BTreeMap::new();
    for c in runner.peers.iter().flat_map(|p| &p.channels) {
        let count = c.metrics.as_ref().and_then(|m| match way {
            Way::In => m.read.as_ref(),
            Way::Out => m.write.as_ref(),
        });
        *sums.entry(c.swarm).or_insert(0.0) += count.map_or(0.0, |c| c.count as f64);
    }
    let mut samples = Vec::new();
    for s in &runner.swarms {
        let label = if s.label.is_empty() {
            short(&s.id)
        } else {
            s.label.clone()
        };
        let bytes = sums.remove(&s.swarm).unwrap_or(0.0);
        samples.push(sample(s.swarm.to_string(), label, bytes));
    }
    for (swarm, bytes) in sums {
        let label = format!("Swarm {swarm}");
        samples.push(sample(swarm.to_string(), label, bytes));
    }
    samples
}

fn heap(m: &Metrics) -> Vec<Sample> {
    let Some(m) = m.memory else { return Vec::new() };
    let mut heap = vec![
        sample("live", "Live", m.live_bytes as f64),
        sample("peak", "Peak", m.peak_bytes as f64),
    ];
    if m.linear_memory_bytes > 0 {
        let bytes = m.linear_memory_bytes as f64;
        heap.push(sample("linear", "Linear memory", bytes));
    }
    heap
}

/// The mock streams' latencies, in seconds.
fn latencies(m: &Metrics) -> Vec<Sample> {
    let readers = m.debug.iter().flat_map(|d| &d.readers);
    readers
        .filter_map(|r| {
            let label = match r.id {
                Some(id) => format!("Stream {id}"),
                None => format!("Listing {}", r.listing_id),
            };
            let key = format!("{}/{}", hex(&r.network_key), r.listing_id);
            Some(sample(key, label, r.latency? as f64 / 1e9))
        })
        .collect()
}

impl History {
    pub fn push(&mut self, m: Metrics) {
        let now = seconds(&m);
        self.heap.push(now, heap(&m));
        for ((.., read), lines) in COUNTERS.iter().zip(&mut self.counters) {
            let value = read(&m).map(|v| sample("", "", v as f64));
            lines.push(now, value.into_iter().collect());
        }
        self.links.push(now, |way| link_bytes(&m, way, |_| true));
        self.webrtc.push(now, |way| link_bytes(&m, way, is_webrtc));
        self.swarms.push(now, |way| swarm_bytes(&m, way));
        self.latency.push(now, latencies(&m));
        self.latest = Some(m);
    }

    /// The last sample, whole.
    pub fn latest(&self) -> Option<&Metrics> {
        self.latest.as_ref()
    }

    /// The last sample's time in Unix seconds, where the charts end.
    pub fn end(&self) -> f64 {
        self.latest().map_or(0.0, seconds)
    }

    /// The heap, where the node counts it, the driver's work and the links.
    pub fn activity(&self) -> Tab {
        let counters = COUNTERS.iter().zip(&self.counters);
        let mut charts: Vec<_> = [chart("Heap", "B", &self.heap)]
            .into_iter()
            .chain(counters.map(|((title, unit, _), lines)| chart(title, unit, lines)))
            .filter(|c| !c.series.is_empty())
            .collect();
        charts.push(chart("Link Read", "B/s", &self.links.read));
        charts.push(chart("Link Write", "B/s", &self.links.written));
        Tab {
            charts,
            ..Tab::default()
        }
    }

    /// A chart per swarm: its data in, and out.
    pub fn swarms(&self) -> Tab {
        let written = self.swarms.written.series().into_iter();
        let mut out: BTreeMap<String, Vec<Point>> = written.map(|s| (s.key, s.points)).collect();
        let line = |key: &str, label: &str, points| Series {
            key: key.into(),
            label: label.into(),
            points,
        };
        let read = self.swarms.read.series().into_iter();
        let charts = read
            .map(|s| Chart {
                title: s.label,
                unit: "B/s",
                series: vec![
                    line("in", "In", s.points),
                    line("out", "Out", out.remove(&s.key).unwrap_or_default()),
                ],
                mirror: true,
                key: s.key,
            })
            .collect();
        Tab {
            charts,
            ..Tab::default()
        }
    }

    /// The mock streams this node writes and reads.
    pub fn mock_streams(&self) -> Tab {
        let mut tab = Tab::default();
        let latency = chart("Reader Latency", "s", &self.latency);
        if !latency.series.is_empty() {
            tab.charts.push(latency);
        }
        let Some(debug) = self.latest().and_then(|m| m.debug.as_ref()) else {
            return tab;
        };
        if !debug.mock_streams.is_empty() {
            let rows = debug.mock_streams.iter().map(|s| {
                vec![
                    s.id.to_string(),
                    format!("{} kbps", s.bitrate_kbps),
                    format!("{} ms", s.segment_interval_ms),
                    s.segments.to_string(),
                    format(s.bytes_written as f64, "B"),
                ]
            });
            tab.tables.push(Table {
                title: "Producers",
                columns: &["ID", "Bitrate", "Interval", "Segments", "Written"],
                rows: rows.collect(),
            });
        }
        if !debug.readers.is_empty() {
            let rows = debug.readers.iter().map(|r| {
                vec![
                    r.listing_id.to_string(),
                    r.id.map_or_else(|| NONE.into(), |id| id.to_string()),
                    r.segments.to_string(),
                    r.malformed.to_string(),
                    r.discontinuities.to_string(),
                    r.latency
                        .map_or_else(|| NONE.into(), |ns| format!("{:.0} ms", ns as f64 / 1e6)),
                ]
            });
            tab.tables.push(Table {
                title: "Readers",
                columns: &[
                    "Listing",
                    "Stream",
                    "Segments",
                    "Malformed",
                    "Discontinuities",
                    "Latency",
                ],
                rows: rows.collect(),
            });
        }
        tab
    }

    /// The node's WebRTC links.
    pub fn rtc(&self) -> Tab {
        let Some(m) = self.latest() else {
            return Tab::default();
        };
        let open: Vec<_> = links(m).iter().filter(|l| is_webrtc(l)).collect();
        let sum = |f: fn(&strims_proto::metrics::v1::LinkMetrics) -> u64| {
            let values = open.iter().filter_map(|l| l.metrics.as_ref()).map(f);
            values.fold(0, u64::saturating_add)
        };
        let mut rows = vec![
            ("Open links", grouped(open.len() as u64)),
            ("Bytes received", grouped(sum(|m| m.read_bytes))),
            ("Bytes sent", grouped(sum(|m| m.write_bytes))),
            ("Messages received", grouped(sum(|m| m.read_count))),
            ("Messages sent", grouped(sum(|m| m.write_count))),
        ];
        if let Some(d) = driver(m) {
            rows.extend([
                ("Connections made", grouped(d.webrtc_connections)),
                ("Connections opened", grouped(d.webrtc_opened)),
                ("Connections closed", grouped(d.webrtc_closed)),
            ]);
        }
        Tab {
            charts: vec![
                chart("Sent", "B/s", &self.webrtc.written),
                chart("Received", "B/s", &self.webrtc.read),
            ],
            tables: vec![Table {
                title: "",
                columns: &[],
                rows: rows.into_iter().map(|(k, v)| vec![k.into(), v]).collect(),
            }],
        }
    }
}

fn chart(title: &str, unit: &'static str, lines: &Lines) -> Chart {
    Chart {
        key: title.into(),
        title: title.into(),
        unit,
        series: lines.series(),
        mirror: false,
    }
}

const NONE: &str = "–";

/// A line's value at `end`; a dash once it has stopped.
pub fn last(series: &Series, end: f64, unit: &str) -> String {
    match series.points.last() {
        Some((x, y)) if *x >= end => format(*y, unit),
        _ => NONE.into(),
    }
}

/// `value` to three digits, or four places, with an SI prefix, before a unit
/// such as `B/s`, or right before a bare `/s`.
pub fn format(value: f64, unit: &str) -> String {
    let mut prefixes = ["", "k", "M", "G", "T", "P", "E"].into_iter().peekable();
    let mut v = value;
    // What rounds to 1000 takes the next prefix.
    while v.abs() >= 999.5 && prefixes.len() > 1 {
        v /= 1000.0;
        prefixes.next();
    }
    let decimals = match v.abs() {
        a if a < 0.0995 => 4,
        a if a < 9.995 => 2,
        a if a < 99.95 => 1,
        _ => 0,
    };
    let mut text = format!("{v:.decimals$}");
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if text == "-0" {
        text = "0".into();
    }
    let prefix = prefixes.next().unwrap_or_default();
    let space = if unit.starts_with(char::is_alphabetic) {
        " "
    } else {
        ""
    };
    format!("{text}{space}{prefix}{unit}")
}

/// `n` with its thousands set apart.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// Round values for an axis that holds `low` to `high` and 0, evenly spaced,
/// from its least to its greatest: two at least, five or so.
pub fn ticks(low: f64, high: f64) -> Vec<f64> {
    let (low, high) = (low.min(0.0), high.max(0.0));
    let span = high - low;
    if !span.is_finite() || span <= 0.0 {
        return vec![0.0, 1.0];
    }
    let rough = span / 3.0;
    let scale = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 5.0]
        .into_iter()
        .map(|s| s * scale)
        .find(|s| *s >= rough)
        .unwrap_or(10.0 * scale);
    let (first, last) = ((low / step).floor() as i64, (high / step).ceil() as i64);
    (first..=last).map(|i| i as f64 * step).collect()
}

/// A part of a message, for reading. A branch's entries are made when they
/// are first read, as a message can have many that nobody opens.
pub enum Node {
    Unset,
    Leaf { text: String, json: String },
    Branch(Branch),
}

pub struct Branch {
    /// How many a list has; `None` for a message.
    list: Option<usize>,
    /// What the entries are made of, until they are.
    value: Cell<Option<(Value, Kind)>>,
    entries: OnceCell<Vec<(String, Rc<Node>)>>,
}

impl Node {
    fn branch(list: Option<usize>, value: Value, kind: &Kind) -> Node {
        Node::Branch(Branch {
            list,
            value: Cell::new(Some((value, kind.clone()))),
            entries: OnceCell::new(),
        })
    }

    /// Whether there are entries.
    pub fn opens(&self) -> bool {
        matches!(self, Node::Branch(b) if b.list != Some(0))
    }

    pub fn entries(&self) -> &[(String, Rc<Node>)] {
        let Node::Branch(b) = self else { return &[] };
        b.entries.get_or_init(|| match b.value.take() {
            Some((Value::Message(m), _)) => fields(m),
            Some((Value::List(values), kind)) => {
                let nodes = values.into_iter().map(|v| Rc::new(value_node(v, &kind)));
                nodes.enumerate().map(|(i, n)| (i.to_string(), n)).collect()
            }
            _ => Vec::new(),
        })
    }

    pub fn text(&self) -> String {
        match self {
            Node::Unset => "unset".into(),
            Node::Leaf { text, .. } => text.clone(),
            Node::Branch(b) => b.list.map_or_else(|| "{…}".into(), |n| format!("[{n}]")),
        }
    }

    /// Indented JSON: 64-bit integers as strings, bytes in hex, enums by
    /// name, and unset fields left out.
    pub fn json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, 1);
        out
    }

    fn write_json(&self, out: &mut String, depth: usize) {
        let (list, entries) = match self {
            Node::Unset => return out.push_str("null"),
            Node::Leaf { json, .. } => return out.push_str(json),
            Node::Branch(b) => (b.list.is_some(), self.entries()),
        };
        let mut separator = "";
        out.push(if list { '[' } else { '{' });
        for (name, node) in entries.iter().filter(|(_, n)| !matches!(**n, Node::Unset)) {
            let _ = write!(out, "{separator}\n{:1$}", "", depth * 2);
            if !list {
                let _ = write!(out, "{}: ", quoted(name));
            }
            node.write_json(out, depth + 1);
            separator = ",";
        }
        if !separator.is_empty() {
            let _ = write!(out, "\n{:1$}", "", (depth - 1) * 2);
        }
        out.push(if list { ']' } else { '}' });
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Bytes a tree shows of a field's.
const BYTES_SHOWN: usize = 8;

/// The schema's description of the metrics, which names their fields.
pub struct Schema(Option<MessageDescriptor>);

impl Default for Schema {
    fn default() -> Schema {
        let pool = DescriptorPool::decode(strims_proto::FILE_DESCRIPTOR_SET);
        Schema(
            pool.ok()
                .and_then(|p| p.get_message_by_name("strims.metrics.v1.Metrics")),
        )
    }
}

impl Schema {
    /// Every field of `m`, in the schema's order.
    pub fn tree(&self, m: &Metrics) -> Node {
        let message = self.0.as_ref().and_then(|desc| {
            DynamicMessage::decode(desc.clone(), m.encode_to_vec().as_slice()).ok()
        });
        message.map_or(Node::Unset, message_node)
    }
}

fn message_node(m: DynamicMessage) -> Node {
    let desc = m.descriptor();
    // An optional scalar.
    if desc.full_name().starts_with("google.protobuf.")
        && let Some(field) = desc.get_field_by_name("value")
    {
        return value_node(m.get_field(&field).into_owned(), &field.kind());
    }
    Node::branch(None, Value::Message(m), &Kind::Message(desc))
}

/// Every field of `m`, in the schema's order.
fn fields(mut m: DynamicMessage) -> Vec<(String, Rc<Node>)> {
    let desc = m.descriptor();
    let fields = desc.fields().map(|f| {
        let node = if f.supports_presence() && !m.has_field(&f) {
            Node::Unset
        } else {
            let value = mem::replace(m.get_field_mut(&f), Value::Bool(false));
            value_node(value, &f.kind())
        };
        (f.json_name().to_owned(), Rc::new(node))
    });
    fields.collect()
}

fn value_node(value: Value, kind: &Kind) -> Node {
    let number = |text: String| Node::Leaf {
        json: text.clone(),
        text,
    };
    let string = |text: String| Node::Leaf {
        json: quoted(&text),
        text,
    };
    match value {
        Value::Bool(v) => number(v.to_string()),
        Value::I32(v) => number(v.to_string()),
        Value::U32(v) => number(v.to_string()),
        Value::I64(v) => string(v.to_string()),
        Value::U64(v) => string(v.to_string()),
        Value::F32(v) => float(f64::from(v)),
        Value::F64(v) => float(v),
        Value::String(v) => number(quoted(&v)),
        Value::EnumNumber(v) => {
            let name = match kind {
                Kind::Enum(e) => e.get_value(v).map(|v| v.name().to_owned()),
                _ => None,
            };
            name.map_or_else(|| number(v.to_string()), string)
        }
        Value::Bytes(v) => Node::Leaf {
            text: match v.get(..BYTES_SHOWN).filter(|_| v.len() > BYTES_SHOWN) {
                Some(start) => format!("{}… ({} B)", hex(start), v.len()),
                None if v.is_empty() => "empty".into(),
                None => hex(&v),
            },
            json: quoted(&hex(&v)),
        },
        Value::Message(m) => message_node(m),
        Value::List(ref values) => Node::branch(Some(values.len()), value, kind),
        // The metrics have none.
        Value::Map(_) => Node::Unset,
    }
}

fn float(v: f64) -> Node {
    let text = v.to_string();
    Node::Leaf {
        json: if v.is_finite() {
            text.clone()
        } else {
            "null".into()
        },
        text,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use strims_proto::debug::v1::MockStream;
    use strims_proto::metrics::v1::{
        ChannelInfo, DebugMetrics, DriverMetrics, LinkMetrics, MemoryMetrics, MetricsSnapshot,
        MockStreamReader, NodeMetrics, RunnerMetrics, RunnerPeerInfo, SwarmInfo,
        TransferMetricsSnapshot,
    };

    const T0: i64 = 1_700_000_000;

    fn at(s: i64) -> Metrics {
        Metrics {
            time: (T0 + s) * 1_000_000_000,
            ..Default::default()
        }
    }

    fn history(samples: impl IntoIterator<Item = Metrics>) -> History {
        let mut h = History::default();
        samples.into_iter().for_each(|m| h.push(m));
        h
    }

    /// Points by seconds after T0.
    fn points(s: &Series) -> Vec<(i64, f64)> {
        s.points.iter().map(|(x, y)| (*x as i64 - T0, *y)).collect()
    }

    fn find<'a>(tab: &'a Tab, title: &str) -> &'a Chart {
        tab.charts.iter().find(|c| c.title == title).unwrap()
    }

    fn allocations(s: i64, n: u64) -> Metrics {
        Metrics {
            memory: Some(MemoryMetrics {
                allocations: n,
                ..Default::default()
            }),
            ..at(s)
        }
    }

    fn link(host: &[u8], kind: LinkKind, read: u64) -> LinkInfo {
        LinkInfo {
            host_id: host.to_vec(),
            kind: kind.into(),
            metrics: Some(LinkMetrics {
                read_bytes: read,
                read_count: 2,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn node(s: i64, node: NodeMetrics) -> Metrics {
        Metrics {
            node: Some(node),
            ..at(s)
        }
    }

    fn linked(s: i64, links: Vec<LinkInfo>) -> Metrics {
        node(
            s,
            NodeMetrics {
                links,
                ..Default::default()
            },
        )
    }

    #[test]
    fn rates_divide_by_the_time_between_samples() {
        let h = history([
            allocations(0, 100),
            allocations(1, 150),
            allocations(3, 250),
        ]);
        let tab = h.activity();
        let line = &find(&tab, "Allocations").series[0];
        assert_eq!(points(line), [(1, 50.0), (3, 50.0)]);
        assert_eq!(last(line, h.end(), "/s"), "50/s");
    }

    #[test]
    fn rates_need_two_samples_in_a_row_and_a_fall_is_0() {
        let h = history([
            allocations(0, 100),
            at(1),
            allocations(2, 120),
            allocations(3, 20),
            allocations(3, 30),
        ]);
        let tab = h.activity();
        assert_eq!(points(&find(&tab, "Allocations").series[0]), [(3, 0.0)]);
    }

    #[test]
    fn a_node_that_counts_no_heap_has_no_heap_charts() {
        let driver = |s, queries| {
            node(
                s,
                NodeMetrics {
                    driver: Some(DriverMetrics {
                        queries,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        };
        let tab = history([driver(0, 1), driver(1, 4)]).activity();
        let titles: Vec<_> = tab.charts.iter().map(|c| c.title.as_str()).collect();
        let want = [
            "Loop Iterations",
            "Queries",
            "Query Wakes",
            "Link Read",
            "Link Write",
        ];
        assert_eq!(titles, want);
        assert_eq!(points(&tab.charts[1].series[0]), [(1, 3.0)]);
    }

    #[test]
    fn links_have_a_line_each_that_stops_when_they_close() {
        let (a, b) = ([0xaa, 0xbb, 0xcc, 0xdd, 0xee], [1, 2, 3, 4, 5]);
        let (ws, tcp) = (LinkKind::Ws, LinkKind::Tcp);
        let h = history([
            linked(0, vec![link(&a, ws, 0), link(&b, tcp, 0)]),
            linked(1, vec![link(&a, ws, 10), link(&b, tcp, 5)]),
            linked(2, vec![link(&a, ws, 30)]),
        ]);
        let tab = h.activity();
        let read = &find(&tab, "Link Read").series;
        assert_eq!(read[0].label, "aabbccdd WebSocket");
        assert_eq!(points(&read[0]), [(1, 10.0), (2, 20.0)]);
        assert_eq!(read[1].label, "01020304 TCP");
        assert_eq!(points(&read[1]), [(1, 5.0)]);
        assert_eq!(last(&read[1], h.end(), "B/s"), "–");
    }

    #[test]
    fn a_link_that_returns_goes_on_with_its_line() {
        let a = |read| link(&[0xaa], LinkKind::Tcp, read);
        let mut h = history([
            linked(0, vec![a(0)]),
            linked(1, vec![a(10)]),
            linked(2, vec![]),
            // Counted anew: no rate from before it left.
            linked(3, vec![a(400)]),
        ]);
        let read = |h: &History| find(&h.activity(), "Link Read").series.clone();
        assert_eq!(points(&read(&h)[0]), [(1, 10.0)]);
        assert_eq!(last(&read(&h)[0], h.end(), "B/s"), "–");
        h.push(linked(4, vec![a(420)]));
        assert_eq!(read(&h).len(), 1);
        assert_eq!(points(&read(&h)[0]), [(1, 10.0), (4, 20.0)]);
    }

    #[test]
    fn links_to_one_host_over_one_transport_add_up() {
        let rtc = LinkKind::Webrtc;
        let h = history([
            linked(0, vec![link(&[0xaa], rtc, 1), link(&[0xaa], rtc, 2)]),
            linked(1, vec![link(&[0xaa], rtc, 5), link(&[0xaa], rtc, 6)]),
            linked(
                2,
                vec![
                    link(&[0xaa], rtc, 1000),
                    link(&[0xaa], rtc, 234),
                    link(&[], LinkKind::Other, 7),
                ],
            ),
        ]);
        let tab = h.rtc();
        let read = &find(&tab, "Received").series;
        assert_eq!(read.len(), 1, "the other transports aren't WebRTC's");
        assert_eq!(points(&read[0]), [(1, 8.0), (2, 1223.0)]);
        let rows = &tab.tables[0].rows;
        assert_eq!(rows[0], ["Open links", "2"]);
        assert_eq!(rows[1], ["Bytes received", "1,234"]);
        assert_eq!(rows[3], ["Messages received", "4"]);
        let tab = h.activity();
        assert_eq!(find(&tab, "Link Read").series[1].label, "? other");
    }

    #[test]
    fn swarms_add_their_channels_up() {
        let count = |count| Some(TransferMetricsSnapshot { count, rate: 0 });
        let peer = |read, write| RunnerPeerInfo {
            channels: vec![ChannelInfo {
                swarm: 7,
                metrics: Some(MetricsSnapshot {
                    read: count(read),
                    write: count(write),
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let swarm = |swarm, id: &[u8], label: &str| SwarmInfo {
            swarm,
            id: id.to_vec(),
            label: label.into(),
            ..Default::default()
        };
        let sample = |s, peers| {
            node(
                s,
                NodeMetrics {
                    runner: Some(RunnerMetrics {
                        swarms: vec![
                            swarm(7, &[0x12, 0x34, 0x56, 0x78, 0x9a], ""),
                            swarm(9, &[0xff], "video"),
                        ],
                        peers,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        };
        let tab = history([
            sample(0, vec![peer(100, 10), peer(0, 0)]),
            sample(2, vec![peer(300, 30), peer(200, 50)]),
            sample(3, vec![peer(310, 40)]),
        ])
        .swarms();
        let [a, b] = tab.charts.as_slice() else {
            unreachable!("two swarms")
        };
        assert_eq!((a.title.as_str(), b.title.as_str()), ("12345678", "video"));
        assert_eq!(points(&a.series[0]), [(2, 200.0), (3, 0.0)]);
        assert_eq!(points(&a.series[1]), [(2, 35.0), (3, 0.0)]);
        assert_eq!(points(&b.series[0]), [(2, 0.0), (3, 0.0)]);
    }

    #[test]
    fn mock_streams_have_latencies_where_a_segment_was_read() {
        let sample = |s, latency: Option<i64>| Metrics {
            debug: Some(DebugMetrics {
                mock_streams: vec![MockStream {
                    id: 5,
                    bitrate_kbps: 4500,
                    bytes_written: 33_000_000,
                    ..Default::default()
                }],
                readers: vec![MockStreamReader {
                    network_key: vec![1],
                    listing_id: 3,
                    id: latency.map(|_| 42),
                    latency,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..at(s)
        };
        let mut h = history([sample(0, None)]);
        assert!(h.mock_streams().charts.is_empty());
        assert_eq!(h.mock_streams().tables[1].rows[0][5], "–");
        h.push(sample(1, Some(250_000_000)));
        let tab = h.mock_streams();
        let line = &tab.charts[0].series[0];
        assert_eq!(
            (line.key.as_str(), line.label.as_str()),
            ("01/3", "Stream 42")
        );
        assert_eq!(points(line), [(1, 0.25)]);
        assert_eq!(tab.tables[0].rows[0][1..2], ["4500 kbps"]);
        assert_eq!(tab.tables[0].rows[0][4], "33 MB");
        assert_eq!(tab.tables[1].rows[0][5], "250 ms");
    }

    #[test]
    fn the_history_is_bounded() {
        let line = |h: &History| points(&find(&h.activity(), "Allocations").series[0]);
        let mut h = history((0..1000).map(|s| allocations(s, s.cast_unsigned())));
        assert_eq!(line(&h).len(), MAX_POINTS);
        // A pause: what is left is in the span, and the line into it.
        h.push(allocations(1200, 2000));
        let left = line(&h);
        assert_eq!((left[0].0, left.last().unwrap().0), (959, 1200));
        h.push(allocations(9000, 2000));
        assert_eq!(line(&h), [(1200, 1001.0 / 201.0), (9000, 0.0)]);
    }

    #[test]
    fn a_line_goes_once_its_points_have() {
        let a = |read| link(&[0xaa], LinkKind::Tcp, read);
        let mut h = history([
            linked(0, vec![a(0)]),
            linked(1, vec![a(9)]),
            linked(241, vec![]),
        ]);
        assert_eq!(find(&h.activity(), "Link Read").series.len(), 1);
        h.push(linked(242, vec![]));
        assert!(find(&h.activity(), "Link Read").series.is_empty());
        // One too short-lived for a rate goes with its sample.
        h.push(linked(243, vec![a(0)]));
        assert_eq!(find(&h.activity(), "Link Read").series.len(), 1);
        h.push(linked(244, vec![]));
        assert!(find(&h.activity(), "Link Read").series.is_empty());
    }

    #[test]
    fn a_clock_set_back_leaves_no_later_points() {
        let samples = [(100, 0), (101, 10), (102, 20), (50, 30), (51, 45)];
        let h = history(samples.map(|(s, n)| allocations(s, n)));
        let tab = h.activity();
        assert_eq!(points(&find(&tab, "Allocations").series[0]), [(51, 15.0)]);
    }

    #[test]
    fn values_have_three_digits_and_a_prefix() {
        for (value, unit, text) in [
            (0.0, "B/s", "0 B/s"),
            (0.254, "/s", "0.25/s"),
            (0.0042, "s", "0.0042 s"),
            (0.002, "", "0.002"),
            (-0.000_01, "s", "0 s"),
            (358.0, "/s", "358/s"),
            (999.6, "B", "1 kB"),
            (50_900.0, "/s", "50.9k/s"),
            (48_900_000.0, "B", "48.9 MB"),
            (-1_500_000.0, "", "-1.5M"),
            (100.0, "", "100"),
            (1e24, "B", "1000000 EB"),
        ] {
            assert_eq!(format(value, unit), text);
        }
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(123_456), "123,456");
    }

    #[test]
    fn an_axis_has_round_ticks_around_its_values() {
        assert_eq!(ticks(0.0, 0.0), [0.0, 1.0]);
        assert_eq!(ticks(0.0, 210.0), [0.0, 100.0, 200.0, 300.0]);
        assert_eq!(ticks(40.0, 58.0), [0.0, 20.0, 40.0, 60.0]);
        assert_eq!(ticks(-50.0, 100.0), [-50.0, 0.0, 50.0, 100.0]);
        assert_eq!(ticks(f64::NAN, f64::INFINITY), [0.0, 1.0]);
        for high in [1e-9, 0.3, 7.0, 1234.0, 9.9e18] {
            let ticks = ticks(0.0, high);
            assert!((2..=6).contains(&ticks.len()), "{high}: {ticks:?}");
            assert!(*ticks.last().unwrap() >= high);
        }
    }

    #[test]
    fn a_sample_is_a_tree_and_json() {
        let schema = Schema::default();
        let mut m = linked(0, vec![link(&[0x0a; 9], LinkKind::Tcp, u64::MAX)]);
        m.debug = Some(DebugMetrics {
            mock_streams: vec![MockStream {
                swarm_uri: "a \"b\"\n<i>".into(),
                listing_id: Some(6),
                ..Default::default()
            }],
            ..Default::default()
        });
        let tree = schema.tree(&m);
        let get = |path: &str| {
            let mut node = &tree;
            for name in path.split('.') {
                node = &node.entries().iter().find(|(n, _)| n == name).unwrap().1;
            }
            node.text()
        };
        assert_eq!(get("time"), (T0 * 1_000_000_000).to_string());
        assert_eq!(get("memory"), "unset");
        assert_eq!(get("node"), "{…}");
        assert_eq!(get("node.links"), "[1]");
        assert_eq!(get("node.links.0.hostId"), "0a0a0a0a0a0a0a0a… (9 B)");
        assert_eq!(get("node.links.0.kind"), "LINK_KIND_TCP");
        assert_eq!(get("node.links.0.dialed"), "false");
        assert_eq!(get("debug.mockStreams.0.listingId"), "6");

        let json = tree.json();
        for part in [
            "{\n  \"time\": \"1700000000000000000\",\n  \"node\": {",
            "\n        \"hostId\": \"0a0a0a0a0a0a0a0a0a\",\n",
            "\"readBytes\": \"18446744073709551615\"",
            "\"swarmUri\": \"a \\\"b\\\"\\u000a<i>\"",
            "\"directory\": []",
            "\"dialed\": false",
        ] {
            assert!(json.contains(part), "{part} in {json}");
        }
        assert!(!json.contains("\"memory\""));
        assert!(json.ends_with("\n}"));
    }
}
