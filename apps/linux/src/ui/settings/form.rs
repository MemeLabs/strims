// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What the settings' pages are made of: rows, and pages that load as they
//! show and say why a change failed.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use strims_proto::service::UnaryMethod;
use strims_proto::r#type::{Image, ImageType};

use crate::api::ApiError;
use crate::ui::{Ctx, confirm, icon_button, images};

/// The most a picture's file holds.
pub const MAX_IMAGE: usize = 10 << 20;

/// The settings' navigation. Clones share it.
#[derive(Clone)]
pub struct Nav {
    pub ctx: Ctx,
    /// Weak, as its pages hold this.
    pub view: glib::WeakRef<adw::NavigationView>,
}

impl Nav {
    pub fn push(&self, page: &Page) {
        if let Some(view) = self.view.upgrade() {
            view.push(&page.page);
        }
    }

    pub fn pop(&self) {
        if let Some(view) = self.view.upgrade() {
            view.pop();
        }
    }

    pub fn pop_to_root(&self) {
        if let Some(view) = self.view.upgrade() {
            view.pop_to_tag("root");
        }
    }
}

/// A page of the settings. Clones share it.
#[derive(Clone)]
pub struct Page {
    pub page: adw::NavigationPage,
    content: gtk::Box,
    header: adw::HeaderBar,
    error: gtk::Label,
}

impl Page {
    pub fn new(title: &str) -> Page {
        let error = gtk::Label::builder()
            .css_classes(["error"])
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(18)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&error);
        let clamp = adw::Clamp::builder()
            .maximum_size(560)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let view = adw::ToolbarView::builder().content(&scroll).build();
        let header = adw::HeaderBar::new();
        view.add_top_bar(&header);
        let page = adw::NavigationPage::builder()
            .title(title)
            .child(&view)
            .build();
        Page {
            page,
            content,
            header,
            error,
        }
    }

    pub fn add(&self, widget: &impl IsA<gtk::Widget>) {
        self.content.append(widget);
    }

    pub fn group(&self, title: &str, rows: &[&dyn Row]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(title))
            .build();
        for row in rows {
            group.add(&row.widget());
        }
        self.add(&group);
        group
    }

    /// A button in the header.
    pub fn header_button(&self, icon: &str, label: &str, f: impl Fn() + 'static) {
        let button = icon_button(icon, label);
        button.connect_clicked(move |_| f());
        self.header.pack_end(&button);
    }

    /// Runs `load` each time the page shows: first, and again when one over
    /// it closes. It is given what loads the page again. Its error shows on
    /// the page.
    pub fn on_show<F>(&self, load: impl Fn(Rc<dyn Fn()>) -> F + 'static)
    where
        F: Future<Output = Result<(), ApiError>> + 'static,
    {
        let error = self.error.downgrade();
        let loader = Rc::new(Loader(Box::new(move |reload| {
            let (load, error) = (load(reload), error.clone());
            glib::spawn_future_local(async move {
                let res = load.await;
                if let (Err(e), Some(error)) = (res, error.upgrade()) {
                    error.set_label(&e.to_string());
                    error.set_visible(true);
                }
            });
        })));
        self.page.connect_showing(move |_| loader.run());
    }

    /// The button that saves the form: `save` checks and sends it, then
    /// `done` runs.
    pub fn submit<F>(&self, label: &str, save: impl Fn() -> F + 'static, done: impl Fn() + 'static)
    where
        F: Future<Output = Result<(), ApiError>> + 'static,
    {
        let button = gtk::Button::builder()
            .label(label)
            .halign(gtk::Align::Center)
            .css_classes(["suggested-action", "pill"])
            .build();
        let error = self.error.clone();
        let done = Rc::new(done);
        button.connect_clicked(move |button| {
            button.set_sensitive(false);
            error.set_visible(false);
            let (save, button, error, done) = (save(), button.clone(), error.clone(), done.clone());
            glib::spawn_future_local(async move {
                let res = save.await;
                button.set_sensitive(true);
                match res {
                    Ok(()) => done(),
                    Err(e) => {
                        error.set_label(&e.to_string());
                        error.set_visible(true);
                    }
                }
            });
        });
        self.add(&button);
    }
}

/// Loads a page, given what loads it again.
struct Loader(Box<dyn Fn(Rc<dyn Fn()>)>);

impl Loader {
    fn run(self: &Rc<Self>) {
        // Weak, as the rows it loads hold this.
        let again = Rc::downgrade(self);
        (self.0)(Rc::new(move || {
            if let Some(loader) = again.upgrade() {
                loader.run();
            }
        }));
    }
}

pub fn invalid<T>(why: &str) -> Result<T, ApiError> {
    Err(ApiError::new(why))
}

/// A form's row.
pub trait Row {
    fn widget(&self) -> gtk::Widget;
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
    adw::ActionRow,
    adw::ExpanderRow
);

pub fn entry(title: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).build()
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

    pub fn set(&self, options: Vec<(String, T)>) {
        let labels: Vec<&str> = options.iter().map(|(l, _)| l.as_str()).collect();
        self.row.set_model(Some(&gtk::StringList::new(&labels)));
        self.values
            .replace(options.into_iter().map(|(_, v)| v).collect());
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

/// A choice of one of the profile's networks, by key.
pub fn network(ctx: &Ctx) -> Choice<Vec<u8>> {
    let choice = Choice::new("Network");
    choice.set(
        ctx.networks
            .get()
            .ordered()
            .iter()
            .map(|n| (n.name.clone(), n.key.clone()))
            .collect(),
    );
    choice
}

/// A group whose rows are what a call listed.
#[derive(Clone)]
pub struct List {
    group: adw::PreferencesGroup,
    rows: Rc<RefCell<Vec<gtk::Widget>>>,
    empty: String,
}

impl List {
    pub fn new(page: &Page, title: &str, empty: &str) -> List {
        List {
            group: page.group(title, &[]),
            rows: Rc::default(),
            empty: empty.to_owned(),
        }
    }

    pub fn set(&self, rows: Vec<adw::ActionRow>) {
        for row in self.rows.take() {
            self.group.remove(&row);
        }
        let mut rows: Vec<gtk::Widget> = rows.into_iter().map(Cast::upcast).collect();
        if rows.is_empty() {
            rows.push(
                adw::ActionRow::builder()
                    .title(&self.empty)
                    .sensitive(false)
                    .build()
                    .upcast(),
            );
        }
        for row in &rows {
            self.group.add(row);
        }
        self.rows.replace(rows);
    }
}

/// Adds a button to a row that asks, calls `M`, then loads the page again.
pub fn delete<M: UnaryMethod>(
    row: &adw::ActionRow,
    ctx: &Ctx,
    what: &str,
    reload: &Rc<dyn Fn()>,
    req: M::Request,
) where
    M::Request: Clone + Send,
    M::Response: Send,
{
    let button = icon_button("user-trash-symbolic", &format!("Delete {what}"));
    button.set_valign(gtk::Align::Center);
    let heading = format!("Delete {what}?");
    let (ctx, reload) = (ctx.clone(), reload.clone());
    button.connect_clicked(move |b| {
        let (b, heading, req) = (b.clone(), heading.clone(), req.clone());
        let (ctx, reload) = (ctx.clone(), reload.clone());
        glib::spawn_future_local(async move {
            if confirm(&b, &heading, "This can't be undone.", "Delete").await
                && ctx
                    .call_or_toast::<M>(req, "Couldn't delete it")
                    .await
                    .is_some()
            {
                reload();
            }
        });
    });
    row.add_suffix(&button);
}

/// Adds a menu of calls to a row, each loading the page again after.
pub struct Actions {
    menu: gio::Menu,
    group: gio::SimpleActionGroup,
    ctx: Ctx,
    reload: Rc<dyn Fn()>,
}

impl Actions {
    pub fn new(row: &adw::ActionRow, ctx: &Ctx, reload: &Rc<dyn Fn()>) -> Actions {
        let menu = gio::Menu::new();
        let group = gio::SimpleActionGroup::new();
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Actions")
            .menu_model(&menu)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        button.insert_action_group("row", Some(&group));
        row.add_suffix(&button);
        Actions {
            menu,
            group,
            ctx: ctx.clone(),
            reload: reload.clone(),
        }
    }

    pub fn call<M: UnaryMethod>(&self, label: &str, req: M::Request) -> &Actions
    where
        M::Request: Clone + Send,
        M::Response: Send,
    {
        let (ctx, reload) = (self.ctx.clone(), self.reload.clone());
        self.run(label, move || {
            let (ctx, reload, req) = (ctx.clone(), reload.clone(), req.clone());
            glib::spawn_future_local(async move {
                if ctx.call_or_toast::<M>(req, "That failed").await.is_some() {
                    reload();
                }
            });
        })
    }

    pub fn run(&self, label: &str, f: impl Fn() + 'static) -> &Actions {
        let id = format!("a{}", self.menu.n_items());
        let action = gio::SimpleAction::new(&id, None);
        action.connect_activate(move |_, _| f());
        self.group.add_action(&action);
        self.menu.append(Some(label), Some(&format!("row.{id}")));
        self
    }
}

/// A picture to pick from a file.
#[derive(Clone)]
pub struct Picture {
    row: adw::ActionRow,
    preview: gtk::Image,
    image: Rc<RefCell<Option<Image>>>,
}

impl Picture {
    pub fn new(ctx: &Ctx, title: &str, max: usize) -> Picture {
        let preview = gtk::Image::builder()
            .pixel_size(48)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["logo"])
            .build();
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle("Click to pick a file")
            .activatable(true)
            .build();
        row.add_prefix(&preview);
        row.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
        let picture = Picture {
            row: row.clone(),
            preview,
            image: Rc::default(),
        };
        let (picked, ctx) = (picture.clone(), ctx.clone());
        row.connect_activated(move |row| {
            let filter = gtk::FileFilter::new();
            filter.add_pixbuf_formats();
            filter.set_name(Some("Images"));
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder()
                .title("Pick a Picture")
                .filters(&filters)
                .build();
            let window = row.root().and_downcast::<gtk::Window>();
            let (picked, ctx) = (picked.clone(), ctx.clone());
            glib::spawn_future_local(async move {
                // An error here is the user closing the dialog.
                let Ok(file) = dialog.open_future(window.as_ref()).await else {
                    return;
                };
                match read_image(&file, max).await {
                    Ok(image) => picked.set(Some(image)),
                    Err(e) => ctx.toast(&e.to_string()),
                }
            });
        });
        picture
    }

    pub fn set(&self, image: Option<Image>) {
        let texture = image.as_ref().and_then(images::image);
        self.preview.set_paintable(texture.as_ref());
        self.image.replace(image);
    }

    pub fn get(&self) -> Option<Image> {
        self.image.borrow().clone()
    }
}

impl Row for Picture {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }
}

async fn read_image(file: &gio::File, max: usize) -> Result<Image, ApiError> {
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
        return Err(ApiError::new(format!("The picture is larger than {max}")));
    }
    let (data, _) = file.load_contents_future().await.map_err(failed)?;
    image_from(data.to_vec()).ok_or_else(|| ApiError::new("that file isn't a picture strims takes"))
}

/// An image of a kind every client shows.
pub fn image_from(data: Vec<u8>) -> Option<Image> {
    let kind = match data.as_slice() {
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
        _ => return None,
    };
    let texture = images::texture(&data)?;
    Some(Image {
        r#type: kind.into(),
        width: u32::try_from(texture.width()).ok()?,
        height: u32::try_from(texture.height()).ok()?,
        data,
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
        let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
        let button = gtk::ColorDialogButton::builder()
            .dialog(&dialog)
            .valign(gtk::Align::Center)
            .build();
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
            self.set_rgba(&c);
        }
    }

    pub fn set_rgba(&self, color: &gdk::RGBA) {
        self.button.set_rgba(color);
    }

    pub fn get(&self) -> u32 {
        let c = self.button.rgba();
        [c.red(), c.green(), c.blue()].into_iter().fold(0, |n, v| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let v = (v.clamp(0.0, 1.0) * 255.0).round() as u32;
            n << 8 | v
        })
    }
}

impl Row for Color {
    fn widget(&self) -> gtk::Widget {
        self.row.clone().upcast()
    }
}

/// Formats a time in seconds since the epoch.
pub fn date(secs: i64) -> String {
    glib::DateTime::from_unix_local(secs)
        .and_then(|t| t.format("%x %H:%M"))
        .map(Into::into)
        .unwrap_or_default()
}
