// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Rows of text, their labels kept as the values change.

use std::cell::Cell;

use adw::prelude::*;

use crate::metrics::Table;
use crate::ui::clear;

pub struct TableView {
    root: gtk::Box,
    title: gtk::Label,
    grid: gtk::Grid,
    /// Columns with headings, and rows.
    size: Cell<(usize, usize)>,
}

impl TableView {
    pub fn new() -> TableView {
        let title = gtk::Label::builder()
            .css_classes(["heading"])
            .xalign(0.0)
            .build();
        let grid = gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(4)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.append(&title);
        root.append(
            &gtk::ScrolledWindow::builder()
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(true)
                .child(&grid)
                .build(),
        );
        TableView {
            root,
            title,
            grid,
            size: Cell::new((usize::MAX, 0)),
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn show(&self, table: &Table) {
        self.title.set_visible(!table.title.is_empty());
        self.title.set_label(table.title);
        let size = (table.columns.len(), table.rows.len());
        if self.size.replace(size) != size {
            clear(&self.grid);
        }
        let pairs = table.columns.is_empty();
        for (column, name) in (0..).zip(table.columns) {
            self.cell(column, 0, name, &["caption", "muted"], 1.0);
        }
        for (row, cells) in (1..).zip(&table.rows) {
            for (column, text) in (0..).zip(cells) {
                match (pairs, column) {
                    (true, 0) => self.cell(column, row, text, &["muted"], 1.0),
                    (true, _) => self.cell(column, row, text, &["numeric"], 0.0),
                    (false, _) => self.cell(column, row, text, &["numeric"], 1.0),
                }
            }
        }
    }

    fn cell(&self, column: i32, row: i32, text: &str, classes: &[&str], xalign: f32) {
        let old = self.grid.child_at(column, row).and_downcast::<gtk::Label>();
        let label = old.unwrap_or_else(|| {
            let value = xalign == 0.0;
            let label = gtk::Label::builder()
                .css_classes(classes.to_vec())
                .xalign(xalign)
                .yalign(0.0)
                .selectable(value)
                .wrap(value)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .build();
            self.grid.attach(&label, column, row, 1, 1);
            label
        });
        if label.label() != text {
            label.set_label(text);
        }
    }
}
