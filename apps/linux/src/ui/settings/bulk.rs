// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Making several emotes at once, from their pictures.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use strims_proto::chat::v1::chat_server_frontend_methods as rpc;
use strims_proto::chat::v1::{self as pb, EmoteFileType, EmoteImage, EmoteScale};
use strims_proto::r#type::{Image, ImageType};

use super::chat::suggest_labels;
use super::fields::{MAX_IMAGE, Picture, Words, entry, on_files, switch};
use super::form::{Nav, Page, WeakForm, invalid, required};
use crate::ui::images::{Takes, read_image};
use crate::ui::{Ctx, icon_button};

/// An emote to make.
#[derive(Clone)]
struct Staged {
    group: adw::PreferencesGroup,
    name: adw::EntryRow,
    picture: Picture,
}

struct Stage {
    ctx: Ctx,
    section: gtk::Box,
    emotes: RefCell<Vec<Staged>>,
    form: WeakForm,
}

impl Stage {
    async fn add_files(self: Rc<Self>, files: Vec<gio::File>) {
        for file in files {
            let name = file.basename().unwrap_or_default();
            match read_image(&file, Takes::Emote, MAX_IMAGE).await {
                Ok(image) => {
                    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
                    self.add(&stem, image);
                }
                Err(e) => self.ctx.toast(&format!("{}: {e}", name.display())),
            }
        }
    }

    fn add(self: &Rc<Self>, name: &str, image: Image) {
        let Some(form) = self.form.upgrade() else {
            return;
        };
        let row = entry("Name");
        row.set_text(name);
        let picture = Picture::new("Picture", Takes::Emote, MAX_IMAGE);
        picture.store(Some(image));
        let group = form.add(&self.section, "", &[&row, &picture]);
        form.check(&row, {
            let row = row.downgrade();
            move || required(&row.upgrade()?.text(), "Enter the emote's name")
        });
        let remove = icon_button("user-trash-symbolic", "Remove emote");
        remove.set_valign(gtk::Align::Center);
        let (weak, at) = (Rc::downgrade(self), group.downgrade());
        remove.connect_clicked(move |_| {
            if let (Some(stage), Some(group)) = (weak.upgrade(), at.upgrade()) {
                stage.remove(&group);
            }
        });
        row.add_suffix(&remove);
        self.emotes.borrow_mut().push(Staged {
            group,
            name: row,
            picture,
        });
        form.edited();
    }

    fn remove(&self, group: &adw::PreferencesGroup) {
        self.emotes.borrow_mut().retain(|e| e.group != *group);
        if let Some(form) = self.form.upgrade() {
            form.remove(group);
        }
    }
}

/// The scale a picture of this height is drawn at.
fn scale(height: u32) -> EmoteScale {
    match height {
        101.. => EmoteScale::EmoteScale4x,
        51..=100 => EmoteScale::EmoteScale2x,
        _ => EmoteScale::EmoteScale1x,
    }
}

pub fn bulk(nav: &Nav, server_id: u64) -> Page {
    let page = Page::new("Create Several Emotes");
    let labels = Words::new("Labels");
    suggest_labels(nav, server_id, &labels);
    let enable = switch("Enabled");
    enable.set_active(true);
    page.fields("", &[&labels, &enable]);
    let add = adw::ActionRow::builder()
        .title("Add Pictures")
        .subtitle(
            "Click to pick PNGs and GIFs, or drop them here. Each is an emote of its file's name.",
        )
        .activatable(true)
        .build();
    add.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    page.group("", &[&add]);
    let stage = Rc::new(Stage {
        ctx: nav.ctx.clone(),
        section: page.section(),
        emotes: RefCell::default(),
        form: page.form.downgrade(),
    });
    let weak = Rc::downgrade(&stage);
    on_files(&add, Takes::Emote, true, move |files| {
        if let Some(stage) = weak.upgrade() {
            glib::spawn_future_local(stage.add_files(files));
        }
    });
    let nav = nav.clone();
    page.submit(
        "Create Emotes",
        move || {
            let stage = stage.clone();
            let (labels, enable) = (labels.get(), enable.is_active());
            async move {
                let staged = stage.emotes.borrow().clone();
                if staged.is_empty() {
                    return invalid("add a picture first");
                }
                for e in staged {
                    // It may be removed while the ones before it are made.
                    if e.group.parent().is_none() {
                        continue;
                    }
                    let Some(image) = e.picture.get() else {
                        continue;
                    };
                    let req = pb::CreateEmoteRequest {
                        server_id,
                        name: e.name.text().trim().to_owned(),
                        images: vec![EmoteImage {
                            file_type: match image.r#type() {
                                ImageType::Gif => EmoteFileType::FileTypeGif,
                                _ => EmoteFileType::FileTypePng,
                            }
                            .into(),
                            scale: scale(image.height).into(),
                            height: image.height,
                            width: image.width,
                            data: image.data,
                        }],
                        labels: labels.clone(),
                        enable,
                        ..Default::default()
                    };
                    stage.ctx.api.call::<rpc::CreateEmote>(req).await?;
                    // Those left are what trying again makes.
                    stage.remove(&e.group);
                }
                Ok(())
            }
        },
        move |()| nav.pop(),
    );
    page
}
