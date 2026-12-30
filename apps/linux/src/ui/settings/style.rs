// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The style sheets of emotes and modifiers: SCSS, the CSS it compiles to
//! and the pictures it names.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::chat::v1::{StyleSheet, style_sheet::Asset};

use super::fields::{MAX_IMAGE, Picture, Takes, TextArea, entry};
use super::form::{Page, WeakForm, required};
use crate::api::ApiError;
use crate::ui::icon_button;

/// The most pictures a style sheet is given here.
const MAX_ASSETS: usize = 4;
/// How long SCSS may take to compile.
const COMPILE: Duration = Duration::from_secs(10);

/// A style sheet's fields. Clones share them.
#[derive(Clone)]
pub struct Style(Rc<Inner>);

struct Inner {
    scss: TextArea,
    section: gtk::Box,
    add: adw::ActionRow,
    assets: RefCell<Vec<AssetFields>>,
    stored: RefCell<StyleSheet>,
    /// The last SCSS that compiled, and its CSS.
    compiled: RefCell<(String, String)>,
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
            compiled: RefCell::default(),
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
        for (from, css) in [
            {
                let stored = self.0.stored.borrow();
                (stored.scss.clone(), stored.css.clone())
            },
            self.0.compiled.borrow().clone(),
        ] {
            if from == scss {
                return Ok(css);
            }
        }
        let css = compile(scss.clone()).await?;
        self.0.compiled.replace((scss, css.clone()));
        Ok(css)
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
    sheet.scss.trim().is_empty() && sheet.assets.is_empty()
}

/// Compiles SCSS on another thread: it is a program, and may not end.
async fn compile(scss: String) -> Result<String, String> {
    let css = gio::spawn_blocking(move || to_css(&scss));
    match glib::future_with_timeout(COMPILE, css).await {
        Ok(Ok(css)) => css,
        Ok(Err(_)) => Err("The SCSS couldn't be compiled".into()),
        Err(_) => Err("The SCSS takes too long to compile".into()),
    }
}

/// The name a definition or a use starts with.
fn name(text: &str) -> &str {
    let text = text.trim_start();
    let end = text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')));
    text.get(..end.unwrap_or(text.len())).unwrap_or_default()
}

/// What follows a definition's name, to the end of its block.
fn block(text: &str) -> &str {
    let mut depth = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth <= 1 => return text.get(..at).unwrap_or(text),
            '}' => depth -= 1,
            _ => {}
        }
    }
    text
}

/// A function or mixin used by itself, or by one that comes before it. The
/// compiler has no limit to how deep these go: it would overflow the stack,
/// and end the app.
fn recursion(scss: &str) -> Option<String> {
    // Both spell the same name.
    let scss = scss.replace('_', "-");
    let mut before = String::new();
    let mut defined: Vec<_> = ["@function", "@mixin"]
        .into_iter()
        .flat_map(|kind| {
            scss.match_indices(kind)
                .map(move |(at, _)| (at, kind == "@mixin", at + kind.len()))
        })
        .collect();
    defined.sort_unstable();
    for (_, mixin, at) in defined {
        let rest = scss.get(at..).unwrap_or_default();
        let own = name(rest);
        before.push_str(block(
            rest.trim_start().strip_prefix(own).unwrap_or_default(),
        ));
        before.push(' ');
        let used = if mixin {
            before.split("@include").skip(1).any(|r| name(r) == own)
        } else {
            before.match_indices(own).any(|(i, _)| {
                let word = before
                    .get(..i)
                    .and_then(|b| b.chars().next_back())
                    .is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '$'));
                let after = before.get(i + own.len()..);
                !word && after.is_some_and(|r| r.starts_with('('))
            })
        };
        if used && !own.is_empty() {
            return Some(own.to_owned());
        }
    }
    None
}

/// The CSS that SCSS makes. It can't read files.
fn to_css(scss: &str) -> Result<String, String> {
    if let Some(name) = recursion(scss) {
        return Err(format!(
            "{name} is used by itself or by one defined before it"
        ));
    }
    let options = grass::Options::default().fs(&grass::NullFs).quiet(true);
    grass::from_string(scss, &options).map_err(|e| match e.kind() {
        grass::ErrorKind::ParseError { message, loc, .. } => {
            format!("Line {}: {message}", loc.begin.line + 1)
        }
        _ => "The SCSS couldn't be read".to_owned(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn scss_compiles_to_css() {
        let css = to_css("$w: 4px; .emote { &:hover { width: $w * 2 } }").unwrap();
        assert!(css.contains(".emote:hover"), "{css}");
        assert!(css.contains("width: 8px"), "{css}");
        assert_eq!(to_css("").unwrap(), "");
    }

    #[test]
    fn scss_errors_name_their_line() {
        let e = to_css(".a { }\n.b { width: $nope }").unwrap_err();
        assert!(e.starts_with("Line 2: "), "{e}");
    }

    #[test]
    fn scss_reads_no_files() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/css/chat.css");
        for rule in ["import", "use"] {
            let scss = format!("@{rule} \"{}\";", file.trim_end_matches(".css"));
            assert!(to_css(&scss).is_err(), "{scss}");
        }
    }

    #[test]
    fn scss_that_calls_itself_is_refused() {
        for scss in [
            "@function f($x) { @return f($x); } .a { width: f(1); }",
            "@function a-b() { @return a_b(); } .a { width: a-b(); }",
            "@mixin m { .b { @include m; } } .a { @include m; }",
            "@mixin m { @include n; } @mixin n { @include m; } .a { @include m; }",
        ] {
            let e = to_css(scss).unwrap_err();
            assert!(e.contains("is used by itself"), "{scss}: {e}");
        }
        let scss = "@function half($w) { @return $w * 0.5; }
            @mixin shake($w) { animation: shake 1s; width: half($w); }
            .a { @include shake(4px); }";
        assert!(to_css(scss).unwrap().contains("width: 2px"));
    }
}
