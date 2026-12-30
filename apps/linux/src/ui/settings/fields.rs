// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The rows the settings' forms are made of.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::r#type::{Image, ImageType};

use crate::api::ApiError;
use crate::ui::{Ctx, clear, images};

/// The most a picture's file holds.
pub const MAX_IMAGE: usize = 10 << 20;
/// The most suggestions shown at once.
const SUGGESTIONS: usize = 6;

/// A page's row.
pub trait Row {
    fn widget(&self) -> gtk::Widget;
}

/// A row whose value the user edits.
pub trait Field: Row {
    /// Runs `f` as the value changes.
    fn on_edit(&self, f: Rc<dyn Fn()>);

    /// Runs `f` with why a value the user gave wasn't taken.
    fn on_refuse(&self, _f: Rc<dyn Fn(&str)>) {}

    /// What has the focus as the user edits it.
    fn input(&self) -> gtk::Widget {
        let row = self.widget();
        texts(&row).pop().map_or(row, Cast::upcast)
    }

    /// A row that goes under it.
    fn under(&self) -> Option<gtk::Widget> {
        None
    }
}

macro_rules! row {
    ($($t:ty),*) => {
        $(impl Row for $t {
            fn widget(&self) -> gtk::Widget {
                self.clone().upcast()
            }
        })*
    };
}
row!(
    adw::EntryRow,
    adw::PasswordEntryRow,
    adw::SwitchRow,
    adw::SpinRow,
    adw::ActionRow
);

macro_rules! editable {
    ($($t:ty),*) => {
        $(impl Field for $t {
            fn on_edit(&self, f: Rc<dyn Fn()>) {
                self.connect_changed(move |_| f());
            }
        })*
    };
}
editable!(adw::EntryRow, adw::PasswordEntryRow, adw::SpinRow);

impl Field for adw::SwitchRow {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.connect_active_notify(move |_| f());
    }
}

/// The one-line texts of a row, but not those of its popovers.
pub fn texts(row: &gtk::Widget) -> Vec<gtk::Text> {
    if let Some(text) = row.downcast_ref::<gtk::Text>() {
        return vec![text.clone()];
    }
    let mut found = Vec::new();
    let mut child = row.first_child();
    while let Some(c) = child {
        if !c.is::<gtk::Popover>() {
            found.extend(texts(&c));
        }
        child = c.next_sibling();
    }
    found
}

pub fn entry(title: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).build()
}

pub fn password(title: &str) -> adw::PasswordEntryRow {
    adw::PasswordEntryRow::builder().title(title).build()
}

pub fn switch(title: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).build()
}

pub fn number(title: &str, min: u32, max: u32, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(f64::from(min), f64::from(max), 1.0);
    row.set_title(title);
    row.set_value(f64::from(value));
    row
}

pub fn value(row: &adw::SpinRow) -> u32 {
    // What is typed counts only once this is called or the focus leaves.
    row.update();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = row.value() as u32;
    value
}

/// A row that opens another page.
pub fn link(title: &str, open: impl Fn() + 'static) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title))
        .activatable(true)
        .build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(move |_| open());
    row
}

/// A choice of one of several values.
#[derive(Clone)]
pub struct Choice<T> {
    row: adw::ComboRow,
    values: Rc<RefCell<Vec<T>>>,
}

impl<T: Clone + PartialEq + 'static> Choice<T> {
    pub fn new(title: &str) -> Choice<T> {
        Choice {
            row: adw::ComboRow::builder().title(title).build(),
            values: Rc::default(),
        }
    }

    /// One whose list is searched by typing.
    pub fn searchable(title: &str) -> Choice<T> {
        let choice = Choice::new(title);
        choice.row.set_expression(Some(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            gtk::Expression::NONE,
            "string",
        )));
        choice
            .row
            .set_search_match_mode(gtk::StringFilterMatchMode::Substring);
        choice.row.set_enable_search(true);
        choice
    }

    /// Offers `options`, the first picked.
    pub fn set(&self, options: Vec<(String, T)>) {
        let labels: Vec<&str> = options.iter().map(|(l, _)| l.as_str()).collect();
        let model = gtk::StringList::new(&labels);
        self.values
            .replace(options.into_iter().map(|(_, v)| v).collect());
        self.row.set_model(Some(&model));
    }

    pub fn select(&self, value: &T) {
        let at = self.values.borrow().iter().position(|v| v == value);
        if let Some(at) = at.and_then(|at| u32::try_from(at).ok()) {
            self.row.set_selected(at);
        }
    }

    pub fn get(&self) -> Option<T> {
        let at = usize::try_from(self.row.selected()).ok()?;
        self.values.borrow().get(at).cloned()
    }

    pub fn on_change(&self, f: impl Fn(T) + 'static) {
        let values = self.values.clone();
        self.row.connect_selected_notify(move |row| {
            let at = usize::try_from(row.selected()).ok();
            let value = at.and_then(|at| values.borrow().get(at).cloned());
            if let Some(value) = value {
                f(value);
            }
        });
    }
}

impl<T> Row for Choice<T> {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }
}

impl<T> Field for Choice<T> {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.row.connect_selected_notify(move |_| f());
    }
}

/// A choice of one of the profile's networks, by key.
#[derive(Clone)]
pub struct NetworkPicker {
    choice: Choice<Vec<u8>>,
    listed: Rc<Vec<(String, Vec<u8>)>>,
    optional: bool,
}

impl NetworkPicker {
    /// One that has to be picked.
    pub fn new(ctx: &Ctx) -> NetworkPicker {
        NetworkPicker::build(ctx, false)
    }

    /// One with none to pick: an empty key.
    pub fn optional(ctx: &Ctx) -> NetworkPicker {
        NetworkPicker::build(ctx, true)
    }

    fn build(ctx: &Ctx, optional: bool) -> NetworkPicker {
        let choice = Choice::searchable("Network");
        choice
            .row
            .connect_selected_notify(|row| row.set_subtitle(""));
        let listed: Vec<_> = ctx
            .networks
            .get()
            .ordered()
            .iter()
            .map(|n| (n.name.clone(), n.key.clone()))
            .collect();
        let picker = NetworkPicker {
            choice,
            listed: Rc::new(listed),
            optional,
        };
        picker.offer(None);
        if picker.listed.is_empty() {
            picker
                .choice
                .row
                .set_subtitle("You aren't on a network yet");
        }
        picker
    }

    /// Offers the profile's networks and `more`, with none picked.
    fn offer(&self, more: Option<(String, Vec<u8>)>) {
        let none = if self.optional { "None" } else { "Not set" };
        let options = std::iter::once((none.to_owned(), Vec::new()))
            .chain(self.listed.iter().cloned())
            .chain(more);
        self.choice.set(options.collect());
    }

    /// Picks the network that is stored. One the profile isn't on is
    /// offered too, as what it is.
    pub fn store(&self, key: &[u8]) {
        let key = key.to_vec();
        if key.is_empty() {
            self.offer(None);
        } else if self.listed.iter().any(|(_, k)| *k == key) {
            self.offer(None);
            self.choice.select(&key);
        } else {
            let id = data_encoding::HEXLOWER.encode(key.get(..4).unwrap_or(&key));
            self.offer(Some((format!("Unlisted ({id})"), key.clone())));
            self.choice.select(&key);
            self.choice
                .row
                .set_subtitle("It was set to a network you aren't on");
        }
    }

    pub fn get(&self) -> Option<Vec<u8>> {
        self.choice.get().filter(|key| !key.is_empty())
    }

    /// Whether the profile is on the one picked.
    pub fn listed(&self) -> bool {
        self.get()
            .is_some_and(|key| self.listed.iter().any(|(_, k)| *k == key))
    }
}

impl Row for NetworkPicker {
    fn widget(&self) -> gtk::Widget {
        self.choice.widget()
    }
}

impl Field for NetworkPicker {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.choice.on_edit(f);
    }
}

/// Text of several lines.
#[derive(Clone)]
pub struct TextArea {
    row: adw::PreferencesRow,
    view: gtk::TextView,
}

impl TextArea {
    pub fn new(title: &str, height: i32, code: bool) -> TextArea {
        let label = gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .css_classes(["caption", "muted"])
            .build();
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            // Tab goes on to the next row.
            .accepts_tab(false)
            .monospace(code)
            .css_classes(["settings-text"])
            .build();
        view.update_relation(&[gtk::accessible::Relation::LabelledBy(&[label.upcast_ref()])]);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .min_content_height(height)
            .max_content_height(height.saturating_mul(3))
            .propagate_natural_height(true)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&label);
        content.append(&scroll);
        let row = adw::PreferencesRow::builder()
            .title(title)
            .child(&content)
            .activatable(false)
            .focusable(false)
            .build();
        TextArea { row, view }
    }

    pub fn text(&self) -> String {
        let b = self.view.buffer();
        b.text(&b.start_iter(), &b.end_iter(), true).into()
    }

    pub fn set_text(&self, text: &str) {
        self.view.buffer().set_text(text);
    }
}

impl Row for TextArea {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }
}

impl Field for TextArea {
    fn input(&self) -> gtk::Widget {
        self.view.clone().upcast()
    }

    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.view.buffer().connect_changed(move |_| f());
    }
}

/// Words separated by commas, with suggestions for the one being typed.
#[derive(Clone)]
pub struct Words {
    entry: adw::EntryRow,
    line: adw::PreferencesRow,
    buttons: gtk::Box,
    known: Rc<RefCell<Vec<String>>>,
    stored: Rc<RefCell<(String, Vec<String>)>>,
}

impl Words {
    pub fn new(title: &str) -> Words {
        let entry = entry(&format!("{title}, separated by commas"));
        let buttons = gtk::Box::builder()
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        buttons.update_property(&[gtk::accessible::Property::Label("Suggestions")]);
        // Those that don't fit scroll.
        let scroll = gtk::ScrolledWindow::builder()
            .child(&buttons)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let line = adw::PreferencesRow::builder()
            .child(&scroll)
            .activatable(false)
            .focusable(false)
            .visible(false)
            .build();
        let words = Words {
            entry: entry.clone(),
            line: line.clone(),
            buttons: buttons.clone(),
            known: Rc::default(),
            stored: Rc::default(),
        };
        let (known, line, buttons) = (words.known.clone(), line.downgrade(), buttons.downgrade());
        entry.connect_changed(move |entry| {
            if let (Some(line), Some(buttons)) = (line.upgrade(), buttons.upgrade()) {
                offer(entry, &line, &buttons, &known.borrow());
            }
        });
        words
    }

    /// Suggests from `known`.
    pub fn suggest(&self, known: Vec<String>) {
        self.known.replace(known);
        offer(&self.entry, &self.line, &self.buttons, &self.known.borrow());
    }

    pub fn set(&self, words: &[String]) {
        let text = words.join(", ");
        self.stored.replace((text.clone(), words.to_vec()));
        self.entry.set_text(&text);
    }

    pub fn get(&self) -> Vec<String> {
        let text = self.entry.text();
        let stored = self.stored.borrow();
        // Those that were stored can hold commas.
        if stored.0 == text.as_str() {
            stored.1.clone()
        } else {
            split(&text)
        }
    }
}

fn split(text: &str) -> Vec<String> {
    text.split(',')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

/// The known words that hold the last of `text`'s, and that it hasn't yet.
fn matches<'a>(text: &str, known: &'a [String]) -> Vec<&'a String> {
    let typed = split(text);
    let last = text.rsplit(',').next().unwrap_or_default();
    let last = last.trim().to_lowercase();
    known
        .iter()
        .filter(|k| !typed.contains(k) && k.to_lowercase().contains(&last))
        .take(SUGGESTIONS)
        .collect()
}

fn offer(entry: &adw::EntryRow, line: &adw::PreferencesRow, buttons: &gtk::Box, known: &[String]) {
    clear(buttons);
    let found = matches(&entry.text(), known);
    line.set_visible(!found.is_empty());
    for word in found {
        let label = gtk::Label::builder()
            .label(word)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .width_chars(i32::try_from(word.chars().count().min(12)).unwrap_or(12))
            .max_width_chars(12)
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .tooltip_text(format!("Add {word}"))
            .css_classes(["pill", "settings-word"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&format!("Add {word}"))]);
        let (entry, word) = (entry.downgrade(), word.clone());
        button.connect_clicked(move |_| {
            let Some(entry) = entry.upgrade() else {
                return;
            };
            let text = entry.text();
            let before = text.rfind(',').and_then(|at| text.get(..at));
            let text = match before.map(str::trim_end) {
                None | Some("") => format!("{word}, "),
                Some(before) => format!("{before}, {word}, "),
            };
            entry.set_text(&text);
            entry.grab_focus();
            entry.set_position(-1);
        });
        buttons.append(&button);
    }
}

impl Row for Words {
    fn widget(&self) -> gtk::Widget {
        self.entry.clone().upcast()
    }
}

impl Field for Words {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.entry.on_edit(f);
    }

    fn under(&self) -> Option<gtk::Widget> {
        Some(self.line.clone().upcast())
    }
}

fn color_button() -> gtk::ColorDialogButton {
    let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
    gtk::ColorDialogButton::builder()
        .dialog(&dialog)
        .valign(gtk::Align::Center)
        .build()
}

fn rgb(c: &gdk::RGBA) -> u32 {
    [c.red(), c.green(), c.blue()].into_iter().fold(0, |n, v| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let v = (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        n << 8 | v
    })
}

/// A color to pick, as `0xRRGGBB`.
#[derive(Clone)]
pub struct Color {
    row: adw::ActionRow,
    button: gtk::ColorDialogButton,
}

impl Color {
    pub fn new(title: &str, rgb: u32) -> Color {
        let button = color_button();
        let row = adw::ActionRow::builder()
            .title(title)
            .activatable_widget(&button)
            .build();
        row.add_suffix(&button);
        let color = Color { row, button };
        color.set(rgb);
        color
    }

    pub fn set(&self, rgb: u32) {
        if let Ok(c) = gdk::RGBA::parse(format!("#{:06x}", rgb & 0xff_ffff)) {
            self.button.set_rgba(&c);
        }
    }

    pub fn get(&self) -> u32 {
        rgb(&self.button.rgba())
    }
}

impl Row for Color {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }
}

impl Field for Color {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.button.connect_rgba_notify(move |_| f());
    }
}

/// A color as CSS writes it, typed or picked.
pub fn css_color(title: &str) -> adw::EntryRow {
    let row = entry(title);
    let button = color_button();
    button.set_tooltip_text(Some("Pick a color"));
    button.update_property(&[gtk::accessible::Property::Label("Pick a color")]);
    row.add_suffix(&button);
    let setting = Rc::new(Cell::new(false));
    row.connect_changed({
        let (button, setting) = (button.downgrade(), setting.clone());
        move |row| {
            let (Some(button), false) = (button.upgrade(), setting.replace(true)) else {
                return;
            };
            // GTK reads fewer colors than browsers do.
            let color = gdk::RGBA::parse(row.text().trim());
            button.set_rgba(&color.unwrap_or(gdk::RGBA::TRANSPARENT));
            setting.set(false);
        }
    });
    let weak = row.downgrade();
    button.connect_rgba_notify(move |button| {
        let (Some(row), false) = (weak.upgrade(), setting.replace(true)) else {
            return;
        };
        row.set_text(&format!("#{:06x}", rgb(&button.rgba())));
        setting.set(false);
    });
    row
}

/// The kinds of pictures a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    /// Any kind a browser shows.
    Any,
    /// PNG and GIF.
    Emote,
}

/// A picture to pick from a file, or to drop.
#[derive(Clone)]
pub struct Picture(Rc<PictureRow>);

struct PictureRow {
    row: adw::ActionRow,
    preview: gtk::Image,
    image: RefCell<Option<Image>>,
    /// The user gave it.
    picked: Cell<bool>,
    takes: Takes,
    max: usize,
    edited: RefCell<Option<Rc<dyn Fn()>>>,
    refused: RefCell<Option<Rc<dyn Fn(&str)>>>,
}

impl Picture {
    pub fn new(title: &str, takes: Takes, max: usize) -> Picture {
        let preview = gtk::Image::builder()
            .pixel_size(48)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["logo"])
            .visible(false)
            .build();
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(match takes {
                Takes::Any => "Click to pick a file, or drop one here",
                Takes::Emote => "Click to pick a PNG or GIF, or drop one here",
            })
            .activatable(true)
            .build();
        row.add_prefix(&preview);
        row.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
        let picture = Rc::new(PictureRow {
            row: row.clone(),
            preview,
            image: RefCell::default(),
            picked: Cell::new(false),
            takes,
            max,
            edited: RefCell::default(),
            refused: RefCell::default(),
        });
        let weak = Rc::downgrade(&picture);
        on_files(&row, takes, false, move |files| {
            let Some((picture, file)) = weak.upgrade().zip(files.into_iter().next()) else {
                return;
            };
            glib::spawn_future_local(async move {
                match read_image(&file, picture.takes, picture.max).await {
                    Ok(image) => Picture(picture).pick(image),
                    Err(e) => {
                        let refused = picture.refused.borrow().clone();
                        if let Some(refused) = refused {
                            refused(&e.to_string());
                        }
                    }
                }
            });
        });
        Picture(picture)
    }

    /// Shows the picture that is stored.
    pub fn store(&self, image: Option<Image>) {
        let texture = image.as_ref().and_then(images::image);
        self.0.preview.set_paintable(texture.as_ref());
        self.0.preview.set_visible(texture.is_some());
        self.0.image.replace(image);
        self.0.picked.set(false);
    }

    /// Takes the picture the user gave.
    pub fn pick(&self, image: Image) {
        self.store(Some(image));
        self.0.picked.set(true);
        let edited = self.0.edited.borrow().clone();
        if let Some(edited) = edited {
            edited();
        }
    }

    pub fn get(&self) -> Option<Image> {
        self.0.image.borrow().clone()
    }

    /// The picture the user gave, in place of what is stored.
    pub fn picked(&self) -> Option<Image> {
        self.get().filter(|_| self.0.picked.get())
    }

    pub fn is_none(&self) -> bool {
        self.0.image.borrow().is_none()
    }

    pub fn say(&self, about: &str) {
        self.0.row.set_subtitle(&glib::markup_escape_text(about));
    }
}

impl Row for Picture {
    fn widget(&self) -> gtk::Widget {
        self.0.row.clone().upcast()
    }
}

impl Field for Picture {
    fn on_edit(&self, f: Rc<dyn Fn()>) {
        self.0.edited.replace(Some(f));
    }

    fn on_refuse(&self, f: Rc<dyn Fn(&str)>) {
        self.0.refused.replace(Some(f));
    }
}

/// Runs `f` with the files picked when `row` is clicked, or dropped on it.
pub fn on_files(
    row: &adw::ActionRow,
    takes: Takes,
    several: bool,
    f: impl Fn(Vec<gio::File>) + 'static,
) {
    let f = Rc::new(f);
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    drop.connect_drop({
        let f = f.clone();
        move |_, files, _, _| {
            let files = files.get::<gdk::FileList>().map(|l| l.files());
            let taken = files.as_ref().is_ok_and(|f| !f.is_empty());
            f(files.unwrap_or_default());
            taken
        }
    });
    row.add_controller(drop);
    row.connect_activated(move |row| {
        let filter = gtk::FileFilter::new();
        let kinds: &[&str] = match takes {
            Takes::Any => &[
                "image/png",
                "image/apng",
                "image/jpeg",
                "image/gif",
                "image/webp",
                "image/avif",
                "image/svg+xml",
            ],
            Takes::Emote => &["image/png", "image/apng", "image/gif"],
        };
        for kind in kinds {
            filter.add_mime_type(kind);
        }
        filter.set_name(Some("Images"));
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title(if several {
                "Pick Pictures"
            } else {
                "Pick a Picture"
            })
            .filters(&filters)
            .build();
        let window = row.root().and_downcast::<gtk::Window>();
        let f = f.clone();
        glib::spawn_future_local(async move {
            // An error here is the user closing the dialog.
            if several {
                if let Ok(files) = dialog.open_multiple_future(window.as_ref()).await {
                    f(files.iter::<gio::File>().flatten().collect());
                }
            } else if let Ok(file) = dialog.open_future(window.as_ref()).await {
                f(vec![file]);
            }
        });
    });
}

pub async fn read_image(file: &gio::File, takes: Takes, max: usize) -> Result<Image, ApiError> {
    let failed = |e: glib::Error| ApiError::new(e.message());
    let info = file
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_SIZE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(failed)?;
    if usize::try_from(info.size()).map_or(true, |size| size > max) {
        let max = glib::format_size(max as u64);
        return Err(ApiError::new(format!("the picture is larger than {max}")));
    }
    let (data, _) = file.load_contents_future().await.map_err(failed)?;
    let kind = image_kind(&data).ok_or_else(|| ApiError::new("that file isn't a picture"))?;
    if takes == Takes::Emote && !matches!(kind, ImageType::Png | ImageType::Gif) {
        return Err(ApiError::new("an emote's picture is a PNG or a GIF"));
    }
    let texture =
        images::texture(&data).ok_or_else(|| ApiError::new("that picture can't be read here"))?;
    Ok(Image {
        r#type: kind.into(),
        width: texture.width().unsigned_abs(),
        height: texture.height().unsigned_abs(),
        data: data.to_vec(),
    })
}

/// The kind of picture a file is, of those every client shows.
fn image_kind(data: &[u8]) -> Option<ImageType> {
    let kind = match data {
        [0x89, b'P', b'N', b'G', ..] => ImageType::Png,
        [0xff, 0xd8, 0xff, ..] => ImageType::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageType::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageType::Webp,
        [_, _, _, size, b'f', b't', b'y', b'p', ..]
            if data
                .get(8..usize::from(*size).min(data.len()))
                .unwrap_or_default()
                .chunks(4)
                .any(|brand| brand == b"avif" || brand == b"avis") =>
        {
            ImageType::Avif
        }
        _ => {
            let start = String::from_utf8_lossy(data.get(..4096).unwrap_or(data));
            let start = start.trim_start_matches('\u{feff}').trim_start();
            if !(start.starts_with('<') && start.contains("<svg")) {
                return None;
            }
            ImageType::Svg
        }
    };
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_match_the_word_being_typed() {
        let known: Vec<String> = ["cat", "animated", "Static"].map(Into::into).to_vec();
        for (text, found) in [
            ("", vec!["cat", "animated", "Static"]),
            ("stat", vec!["Static"]),
            ("cat, at", vec!["animated", "Static"]),
            ("cat, animated, ", vec!["Static"]),
            ("nothing", vec![]),
        ] {
            assert_eq!(matches(text, &known), found, "{text}");
        }
    }

    #[test]
    fn picture_kinds_are_told_by_their_bytes() {
        for (data, kind) in [
            (&b"\x89PNG\r\n"[..], Some(ImageType::Png)),
            (b"GIF89a", Some(ImageType::Gif)),
            (b"\0\0\0\x1cftypavif\0\0\0\0mif1miaf", Some(ImageType::Avif)),
            (b"\0\0\0\x18ftypmif1\0\0\0\0avif", Some(ImageType::Avif)),
            (b"\0\0\0\x14ftypisom\0\0\0\0mp41", None),
            (b"<svg xmlns='x'/>", Some(ImageType::Svg)),
            (
                b"\xef\xbb\xbf<?xml version='1.0'?>\n<!-- a -->\n<svg/>",
                Some(ImageType::Svg),
            ),
            (b"<html></html>", None),
            (b"the <svg> element", None),
            (b"", None),
        ] {
            assert_eq!(image_kind(data), kind, "{data:?}");
        }
    }
}
