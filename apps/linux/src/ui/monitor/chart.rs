// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Lines over time, with their latest values as text.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, pango};

use crate::metrics::{Chart, Point, SPAN_SECS, format, last, ticks};
use crate::ui::{clear_flow, line};

const HEIGHT: i32 = 96;
/// Room for the axis's labels.
const GUTTER: f64 = 48.0;
/// Room for half a label, and a line's width.
const EDGE: f64 = 8.0;
/// Samples further apart than this aren't joined.
const GAP_SECS: f64 = 5.0;
/// The lines' hues on the light and the dark theme, in the order that keeps
/// neighbours apart for the color-blind.
const COLORS: [(u32, u32); 8] = [
    (0x2a_78d6, 0x39_87e5),
    (0xeb_6834, 0xd9_5926),
    (0x1b_af7a, 0x19_9e70),
    (0xed_a100, 0xc9_8500),
    (0xe8_7ba4, 0xd5_5181),
    (0x00_8300, 0x00_8300),
    (0x4a_3aa7, 0x90_85e9),
    (0xe3_4948, 0xe6_6767),
];
/// Dashes tell lines apart without their hues.
const DASHES: [&[f64]; 4] = [&[], &[8.0, 5.0], &[1.0, 5.0], &[9.0, 5.0, 1.0, 5.0]];

/// A line's looks, by its place among the chart's.
fn style(cr: &cairo::Context, slot: usize) {
    let (light, dark) = COLORS.get(slot % COLORS.len()).copied().unwrap_or_default();
    let dark_theme = adw::StyleManager::default().is_dark();
    let [_, r, g, b] = if dark_theme { dark } else { light }.to_be_bytes();
    let part = |c| f64::from(c) / 255.0;
    cr.set_source_rgb(part(r), part(g), part(b));
    let dash = (slot + slot / COLORS.len()) % DASHES.len();
    cr.set_dash(DASHES.get(dash).copied().unwrap_or_default(), 0.0);
    cr.set_line_width(2.0);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
}

#[derive(Default)]
struct Data {
    lines: Vec<(usize, Vec<Point>)>,
    end: f64,
    mirror: bool,
}

/// A chart. It holds its lines alone, no history of its own.
pub struct ChartView {
    root: gtk::Box,
    title: gtk::Label,
    value: gtk::Label,
    area: gtk::DrawingArea,
    legend: gtk::FlowBox,
    entries: RefCell<Vec<(usize, gtk::Label, gtk::Label)>>,
    /// Each line's looks, kept while the line is there.
    slots: RefCell<BTreeMap<String, usize>>,
    data: Rc<RefCell<Data>>,
}

impl ChartView {
    pub fn new() -> ChartView {
        let data = Rc::<RefCell<Data>>::default();
        let title = line("", &["heading"]);
        let value = gtk::Label::builder()
            .css_classes(["numeric", "muted"])
            .build();
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        heading.append(&title);
        heading.append(&value);
        let area = gtk::DrawingArea::builder()
            .content_height(HEIGHT)
            .hexpand(true)
            .css_classes(["caption", "numeric"])
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        area.set_draw_func({
            let data = data.clone();
            move |area, cr, width, height| {
                // A drawing that fails is left as far as it got.
                let _ = draw(area, cr, (width, height), &data.borrow());
            }
        });
        let legend = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(12)
            .max_children_per_line(6)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.append(&heading);
        root.append(&area);
        root.append(&legend);
        ChartView {
            root,
            title,
            value,
            area,
            legend,
            entries: RefCell::default(),
            slots: RefCell::default(),
            data,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows `chart`, whose span ends at `end`.
    pub fn show(&self, chart: Chart, end: f64) {
        let Chart {
            title,
            unit,
            series,
            mirror,
            ..
        } = chart;
        if self.title.label() != title {
            self.title.set_label(&title);
            self.title.set_tooltip_text(Some(&title));
        }
        let mut slots = self.slots.borrow_mut();
        slots.retain(|key, _| series.iter().any(|s| s.key == *key));
        self.area.set_visible(!series.is_empty());
        let mut named = Vec::new();
        let mut value = if series.is_empty() { "None" } else { "" }.to_owned();
        let mut spoken = title;
        let mut lines = Vec::new();
        for s in series {
            let slot = slots.get(&s.key).copied().unwrap_or_else(|| {
                let free = (0..).find(|i| slots.values().all(|s| s != i));
                free.unwrap_or_default()
            });
            slots.insert(s.key.clone(), slot);
            let now = last(&s, end, unit);
            spoken = format!("{spoken}, {} {now}", s.label);
            if s.label.is_empty() {
                value = now;
            } else {
                named.push((slot, s.label, now));
            }
            lines.push((slot, s.points));
        }
        self.value.set_label(&value);
        self.show_legend(named);
        let spoken = format!("{spoken} {value}");
        self.area
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
        self.data.replace(Data { lines, end, mirror });
        self.area.queue_draw();
    }

    fn show_legend(&self, named: Vec<(usize, String, String)>) {
        self.legend.set_visible(!named.is_empty());
        let mut entries = self.entries.borrow_mut();
        let same = entries.iter().map(|e| e.0).eq(named.iter().map(|n| n.0));
        if !same {
            clear_flow(&self.legend);
            entries.clear();
            for (slot, ..) in &named {
                let slot = *slot;
                let swatch = gtk::DrawingArea::builder()
                    .content_width(24)
                    .content_height(10)
                    .valign(gtk::Align::Center)
                    .build();
                swatch.set_draw_func(move |_, cr, width, height| {
                    style(cr, slot);
                    let y = f64::from(height) / 2.0;
                    cr.move_to(2.0, y);
                    cr.line_to(f64::from(width) - 2.0, y);
                    let _ = cr.stroke();
                });
                let name = line("", &["caption"]);
                name.set_max_width_chars(28);
                let value = gtk::Label::builder()
                    .css_classes(["caption", "numeric", "muted"])
                    .build();
                let entry = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                entry.append(&swatch);
                entry.append(&name);
                entry.append(&value);
                self.legend.append(
                    &gtk::FlowBoxChild::builder()
                        .child(&entry)
                        .focusable(false)
                        .build(),
                );
                entries.push((slot, name, value));
            }
        }
        for ((_, name, value), (_, label, now)) in entries.iter().zip(named) {
            if name.label() != label {
                name.set_label(&label);
                name.set_tooltip_text(Some(&label));
            }
            value.set_label(&now);
        }
    }
}

fn draw(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    (width, height): (i32, i32),
    data: &Data,
) -> Result<(), cairo::Error> {
    let (width, height) = (f64::from(width), f64::from(height));
    let start = data.end - SPAN_SECS;
    let sign = |i: usize| if data.mirror && i == 1 { -1.0 } else { 1.0 };
    let values = || {
        data.lines.iter().enumerate().flat_map(|(i, (_, points))| {
            let shown = points.iter().filter(|p| p.0 >= start);
            shown.map(move |p| p.1 * sign(i))
        })
    };
    let ticks = ticks(values().fold(0.0, f64::min), values().fold(0.0, f64::max));
    let (Some(low), Some(high)) = (ticks.first(), ticks.last()) else {
        return Ok(());
    };
    let y = |v: f64| {
        let part = (v - low) / (high - low);
        height - EDGE - part * (height - 2.0 * EDGE)
    };
    let right = width - EDGE;
    let x = |t: f64| right - (data.end - t) / SPAN_SECS * (right - GUTTER);

    let text = area.color();
    let ink = |alpha: f32| {
        let part = f64::from;
        cr.set_source_rgba(
            part(text.red()),
            part(text.green()),
            part(text.blue()),
            part(text.alpha() * alpha),
        );
    };
    let layout = area.create_pango_layout(None);
    layout.set_alignment(pango::Alignment::Right);
    cr.set_line_width(1.0);
    for tick in &ticks {
        let at = y(*tick).round() + 0.5;
        let zero = data.mirror && *tick == 0.0;
        ink(if zero { 0.5 } else { 0.12 });
        cr.move_to(GUTTER, at);
        cr.line_to(right, at);
        cr.stroke()?;
        ink(0.7);
        // Both of a mirrored chart's halves are amounts.
        let tick = if data.mirror { tick.abs() } else { *tick };
        layout.set_text(&format(tick, ""));
        let (w, h) = layout.pixel_size();
        cr.move_to(GUTTER - 6.0 - f64::from(w), at - f64::from(h) / 2.0);
        pangocairo::functions::show_layout(cr, &layout);
    }

    cr.rectangle(GUTTER, 0.0, right - GUTTER + EDGE, height);
    cr.clip();
    for (i, (slot, points)) in data.lines.iter().enumerate() {
        style(cr, *slot);
        let at = |p: &Point| (x(p.0), y(p.1 * sign(i)));
        for run in points.chunk_by(|a, b| b.0 - a.0 <= GAP_SECS) {
            let (Some(from), Some(to)) = (run.first().map(at), run.last().map(at)) else {
                continue;
            };
            cr.move_to(from.0, from.1);
            for p in run {
                let (x, y) = at(p);
                cr.line_to(x, y);
            }
            if run.len() == 1 {
                cr.new_path();
                cr.arc(from.0, from.1, 1.5, 0.0, TAU);
                cr.fill()?;
                continue;
            }
            cr.stroke_preserve()?;
            if data.mirror {
                cr.line_to(to.0, y(0.0));
                cr.line_to(from.0, y(0.0));
                cr.close_path();
                cr.save()?;
                cr.clip();
                cr.paint_with_alpha(0.3)?;
                cr.restore()?;
            }
            cr.new_path();
        }
    }
    Ok(())
}
