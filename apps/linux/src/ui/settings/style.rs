// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The style sheets of emotes and modifiers: SCSS, the CSS it compiles to
//! and the pictures it names.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use strims_proto::chat::v1::{StyleSheet, style_sheet::Asset};

use super::fields::{MAX_IMAGE, Picture, TextArea, entry};
use super::form::{Page, WeakForm, required};
use super::scss::compile;
use crate::api::ApiError;
use crate::ui::icon_button;
use crate::ui::images::Takes;

/// The most pictures a style sheet is given here.
const MAX_ASSETS: usize = 4;

/// A style sheet's fields. Clones share them.
#[derive(Clone)]
pub struct Style(Rc<Inner>);

struct Inner {
    scss: TextArea,
    section: gtk::Box,
    add: adw::ActionRow,
    assets: RefCell<Vec<AssetFields>>,
    stored: RefCell<StyleSheet>,
    /// The last SCSS compiled, and its CSS or what is wrong with it.
    compiled: RefCell<(String, Result<String, String>)>,
    form: WeakForm,
}

struct AssetFields {
    group: adw::PreferencesGroup,
    name: adw::EntryRow,
    image: Picture,
}

impl Style {
    /// Adds the fields to `page`.
    pub fn new(page: &Page) -> Style {
        let scss = TextArea::new("SCSS", 160, true);
        page.fields("Style", &[&scss]);
        let section = page.section();
        let add = adw::ActionRow::builder()
            .title("Add Asset")
            .subtitle("A picture the style can name, up to four")
            .activatable(true)
            .build();
        add.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
        page.fields("", &[]).add(&add);
        let style = Style(Rc::new(Inner {
            scss: scss.clone(),
            section,
            add: add.clone(),
            assets: RefCell::default(),
            stored: RefCell::default(),
            compiled: RefCell::new((String::new(), Ok(String::new()))),
            form: page.form.downgrade(),
        }));
        let weak = Rc::downgrade(&style.0);
        add.connect_activated(move |_| {
            if let Some(style) = weak.upgrade() {
                let style = Style(style);
                let name = style.add(None);
                if let Some(form) = style.0.form.upgrade() {
                    form.edited();
                }
                name.grab_focus();
            }
        });
        let weak = Rc::downgrade(&style.0);
        page.form.check_later(&scss, move || {
            let style = weak.upgrade().map(Style);
            async move { style?.css().await.err() }
        });
        style
    }

    fn add(&self, asset: Option<&Asset>) -> adw::EntryRow {
        let (name, image) = (
            entry("Asset name"),
            Picture::new("Picture", Takes::Any, MAX_IMAGE),
        );
        if let Some(asset) = asset {
            name.set_text(&asset.name);
            image.store(asset.image.clone());
        }
        let Some(form) = self.0.form.upgrade() else {
            return name;
        };
        let group = form.add(&self.0.section, "Asset", &[&name, &image]);
        form.check(&name, {
            let name = name.downgrade();
            move || required(&name.upgrade()?.text(), "Enter the asset's name")
        });
        form.check(&image, {
            let image = image.clone();
            move || image.is_none().then(|| "Pick a picture".into())
        });
        let remove = icon_button("user-trash-symbolic", "Remove asset");
        remove.set_valign(gtk::Align::Center);
        let (weak, at) = (Rc::downgrade(&self.0), group.downgrade());
        remove.connect_clicked(move |_| {
            if let (Some(style), Some(group)) = (weak.upgrade(), at.upgrade()) {
                style.assets.borrow_mut().retain(|a| a.group != group);
                if let Some(form) = style.form.upgrade() {
                    form.remove(&group);
                }
                style.add.set_sensitive(true);
            }
        });
        group.set_header_suffix(Some(&remove));
        let mut assets = self.0.assets.borrow_mut();
        assets.push(AssetFields {
            group,
            name: name.clone(),
            image,
        });
        self.0.add.set_sensitive(assets.len() < MAX_ASSETS);
        name
    }

    /// Shows the style sheet that is stored.
    pub fn store(&self, sheet: Option<StyleSheet>) {
        let sheet = sheet.unwrap_or_default();
        let old = self.0.assets.take();
        if let Some(form) = self.0.form.upgrade() {
            for asset in old {
                form.remove(&asset.group);
            }
        }
        self.0.scss.set_text(&sheet.scss);
        for asset in &sheet.assets {
            self.add(Some(asset));
        }
        self.0.stored.replace(sheet);
    }

    /// The CSS the SCSS makes. What is stored keeps the CSS it came with.
    async fn css(&self) -> Result<String, String> {
        let scss = self.0.scss.text();
        {
            let stored = self.0.stored.borrow();
            if stored.scss == scss {
                return Ok(stored.css.clone());
            }
        }
        {
            let compiled = self.0.compiled.borrow();
            if compiled.0 == scss {
                return compiled.1.clone();
            }
        }
        let css = compile(scss.clone()).await;
        *self.0.compiled.borrow_mut() = (scss, css.clone());
        css
    }

    /// The style sheet as the fields say.
    pub async fn get(&self) -> Result<StyleSheet, ApiError> {
        let css = self.css().await.map_err(ApiError::new)?;
        let assets = self.0.assets.borrow();
        Ok(StyleSheet {
            scss: self.0.scss.text(),
            css,
            assets: assets
                .iter()
                .map(|a| Asset {
                    name: a.name.text().trim().to_owned(),
                    image: a.image.get(),
                })
                .collect(),
        })
    }
}

pub fn is_empty(sheet: &StyleSheet) -> bool {
    sheet.scss.trim().is_empty() && sheet.css.is_empty() && sheet.assets.is_empty()
}
