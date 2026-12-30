// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Making a network.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk_pixbuf::PixbufLoader;
use gtk::{gio, glib};
use strims_proto::network::v1::CreateServerRequest;
use strims_proto::network::v1::network_frontend_methods::CreateServer;
use strims_proto::r#type::{Image, ImageType};

use super::landing::Field;
use super::{Ctx, Go, images};
use crate::api::ApiError;
use crate::networks::root;

/// The most an icon's file holds.
const MAX_ICON: usize = 10 << 20;

struct Form {
    ctx: Ctx,
    dialog: glib::WeakRef<adw::Dialog>,
    icon: Icon,
    error: gtk::Label,
    name: adw::EntryRow,
    field: Field,
    create: gtk::Button,
}

/// Asks for a network's name and icon, makes it and opens its directory.
pub fn show(ctx: &Ctx) {
    let Some(parent) = ctx.toasts.upgrade() else {
        return;
    };
    let error = error_label();
    let icon = Icon::new(&error);
    let name = adw::EntryRow::builder()
        .title("Network name")
        .text(format!("{}'s Network", ctx.name))
        .build();
    let field = Field::new(&name);
    let list = list();
    field.add_to(&list);
    let create = primary("Create");
    let content = body();
    content.append(
        &gtk::Label::builder()
            .label(
                "Give your new network a personality with a name and an icon. \
                 You can always change it later.",
            )
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build(),
    );
    content.append(&icon.button);
    content.append(&error);
    content.append(&list);
    content.append(&create);
    let dialog = dialog("Create a Network", &content);
    let form = Rc::new(Form {
        ctx: ctx.clone(),
        dialog: dialog.downgrade(),
        icon,
        error,
        name: name.clone(),
        field,
        create: create.clone(),
    });
    let submit = {
        let weak = Rc::downgrade(&form);
        move || {
            if let Some(form) = weak.upgrade() {
                form.submit();
            }
        }
    };
    create.connect_clicked({
        let submit = submit.clone();
        move |_| submit()
    });
    name.connect_entry_activated(move |_| submit());
    own(&dialog, form);
    dialog.set_focus(Some(&name));
    dialog.present(Some(&parent));
}

impl Form {
    fn submit(self: Rc<Self>) {
        let name = self.name.text().trim().to_owned();
        if name.is_empty() {
            self.field.set_error(Some("Name is required"));
            self.name.grab_focus();
            return;
        }
        if !self.create.is_sensitive() {
            return;
        }
        self.create.set_sensitive(false);
        show_error(&self.error, "");
        let req = CreateServerRequest {
            name,
            icon: self.icon.image.borrow().clone(),
            ..Default::default()
        };
        glib::spawn_future_local(async move {
            let res = self.ctx.api.call::<CreateServer>(req).await;
            self.create.set_sensitive(true);
            match res {
                Ok(res) => {
                    // Closed meanwhile: the network waits in the rail.
                    if close(&self.dialog) {
                        let cert = res.network.and_then(|n| n.certificate);
                        let key = cert.as_ref().and_then(root).map(|r| r.key);
                        self.ctx.go(Go::Directory(key));
                    }
                }
                Err(e) => report(
                    &self.ctx,
                    &self.dialog,
                    &self.error,
                    "Couldn't create the network",
                    &e,
                ),
            }
        });
    }
}

/// Keeps `value` for as long as `dialog`.
pub(super) fn own<T: 'static>(dialog: &adw::Dialog, value: T) {
    let value = Cell::new(Some(value));
    dialog.connect_destroy(move |_| drop(value.take()));
}

/// Closes a dialog; false if it no longer shows.
pub(super) fn close(dialog: &glib::WeakRef<adw::Dialog>) -> bool {
    let shown = dialog.upgrade().filter(|d| d.root().is_some());
    if let Some(dialog) = &shown {
        dialog.force_close();
    }
    shown.is_some()
}

/// Says in the dialog why what it asked for failed, or in a toast once the
/// dialog is closed.
pub(super) fn report(
    ctx: &Ctx,
    dialog: &glib::WeakRef<adw::Dialog>,
    label: &gtk::Label,
    failed: &str,
    error: &ApiError,
) {
    if dialog.upgrade().is_some_and(|d| d.root().is_some()) {
        show_error(label, &error.to_string());
    } else {
        ctx.toast(&format!("{failed}: {error}"));
    }
}

pub(super) fn primary(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .halign(gtk::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build()
}

pub(super) fn error_label() -> gtk::Label {
    gtk::Label::builder()
        .css_classes(["error"])
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .visible(false)
        .accessible_role(gtk::AccessibleRole::Alert)
        .build()
}

pub(super) fn show_error(label: &gtk::Label, text: &str) {
    label.set_label(text);
    label.set_visible(!text.is_empty());
}

pub(super) fn list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

pub(super) fn body() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(6)
        .margin_bottom(24)
        .margin_start(18)
        .margin_end(18)
        .build()
}

/// A dialog as tall as what it holds, which scrolls in a shorter window.
pub(super) fn dialog(title: &str, content: &impl IsA<gtk::Widget>) -> adw::Dialog {
    let clamp = adw::Clamp::builder()
        .maximum_size(420)
        .tightening_threshold(420)
        .width_request(340)
        .child(content)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&clamp)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .build();
    let view = adw::ToolbarView::builder().content(&scroll).build();
    view.add_top_bar(&adw::HeaderBar::new());
    adw::Dialog::builder()
        .title(title)
        .child(&view)
        .follows_content_size(true)
        .build()
}

/// The picture on the button that picks it.
struct Icon {
    button: gtk::Button,
    image: Rc<RefCell<Option<Image>>>,
}

impl Icon {
    fn new(error: &gtk::Label) -> Icon {
        let preview = gtk::Image::builder()
            .icon_name("camera-photo-symbolic")
            .pixel_size(32)
            .width_request(96)
            .height_request(96)
            .build();
        let button = gtk::Button::builder()
            .child(&preview)
            .halign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .tooltip_text("Pick an icon")
            .css_classes(["circular", "network-icon"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label("Pick an icon")]);
        let image = Rc::new(RefCell::new(None));
        button.connect_clicked({
            let (image, error) = (image.clone(), error.clone());
            move |button| {
                let (image, error) = (image.clone(), error.clone());
                let (preview, button) = (preview.clone(), button.clone());
                glib::spawn_future_local(async move {
                    let Some(file) = pick(&button).await else {
                        return;
                    };
                    match read_icon(&file).await {
                        Ok(icon) => {
                            show_error(&error, "");
                            preview.set_paintable(images::image(&icon).as_ref());
                            preview.set_pixel_size(96);
                            image.replace(Some(icon));
                        }
                        Err(e) => show_error(&error, &e),
                    }
                });
            }
        });
        Icon { button, image }
    }
}

/// The file the user picked; none if they closed the dialog.
async fn pick(button: &gtk::Button) -> Option<gio::File> {
    let filter = gtk::FileFilter::new();
    filter.add_pixbuf_formats();
    filter.set_name(Some("Images"));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title("Pick an Icon")
        .filters(&filters)
        .build();
    let window = button.root().and_downcast::<gtk::Window>();
    dialog.open_future(window.as_ref()).await.ok()
}

async fn read_icon(file: &gio::File) -> Result<Image, String> {
    let failed = |e: glib::Error| e.message().to_owned();
    let info = file
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_SIZE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(failed)?;
    if usize::try_from(info.size()).map_or(true, |size| size > MAX_ICON) {
        let max = glib::format_size(MAX_ICON as u64);
        return Err(format!("The picture is larger than {max}"));
    }
    let (data, _) = file.load_contents_future().await.map_err(failed)?;
    icon(data.to_vec()).ok_or_else(|| "That file isn't a PNG, JPEG, GIF or WebP picture".into())
}

/// An image of a kind every client shows.
fn icon(data: Vec<u8>) -> Option<Image> {
    let texture = images::texture(&data)?;
    let loader = PixbufLoader::new();
    // Only to name its format; it may end early.
    let _ = loader.write(data.get(..data.len().min(4096))?);
    let format = loader.format().and_then(|f| f.name());
    let _ = loader.close();
    let kind = match format.as_deref()? {
        "png" => ImageType::Png,
        "jpeg" => ImageType::Jpeg,
        "gif" => ImageType::Gif,
        "webp" => ImageType::Webp,
        _ => return None,
    };
    Some(Image {
        r#type: kind.into(),
        width: u32::try_from(texture.width()).ok()?,
        height: u32::try_from(texture.height()).ok()?,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_pictures_of_known_kinds() {
        let png = icon(super::super::LOGO.to_vec());
        assert!(
            png.is_some_and(|i| i.r#type == i32::from(ImageType::Png) && i.width > 0),
            "a PNG"
        );
        assert!(icon(b"<svg/>".to_vec()).is_none());
        assert!(icon(Vec::new()).is_none());
    }
}
