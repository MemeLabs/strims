// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The chat settings. Each change is saved as it is made, and undone if the
//! node refuses it.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use strims_proto::chat::v1::SetUiConfigRequest;
use strims_proto::chat::v1::UiConfig;
use strims_proto::chat::v1::chat_frontend_methods::SetUiConfig;
use strims_proto::chat::v1::ui_config::AnimateEmotes;

use crate::ui::Ctx;

type Get = fn(&UiConfig) -> bool;
type Set = fn(&mut UiConfig, bool);

/// Comes right after how emotes are animated.
const LOOP: &str = "Loop animated emotes";

const GROUPS: &[(&str, &[(&str, Get, Set)])] = &[
    (
        "Messages",
        &[
            ("Show time", |c| c.show_time, |c, v| c.show_time = v),
            (
                "Greentext",
                |c| c.formatter_green,
                |c, v| c.formatter_green = v,
            ),
            (
                "Shorten links",
                |c| c.shorten_links,
                |c, v| c.shorten_links = v,
            ),
            (
                "Disable spoilers",
                |c| c.disable_spoilers,
                |c, v| c.disable_spoilers = v,
            ),
            (
                "Hide messages tagged as sensitive",
                |c| c.hide_nsfw,
                |c, v| c.hide_nsfw = v,
            ),
            (
                "Normalize the case of names",
                |c| c.normalize_alias_case,
                |c, v| {
                    c.normalize_alias_case = v;
                },
            ),
            (
                "Hide messages that mention ignored users",
                |c| c.ignore_mentions,
                |c, v| {
                    c.ignore_mentions = v;
                },
            ),
        ],
    ),
    (
        "Emotes",
        &[
            (
                "Show emotes",
                |c| c.formatter_emote,
                |c, v| c.formatter_emote = v,
            ),
            (
                "Show emote modifiers",
                |c| c.emote_modifiers,
                |c, v| c.emote_modifiers = v,
            ),
            (LOOP, |c| c.animate_forever, |c, v| c.animate_forever = v),
            (
                "Combos",
                |c| c.formatter_combo,
                |c, v| c.formatter_combo = v,
            ),
        ],
    ),
    (
        "Highlights and Notifications",
        &[
            (
                "Highlight when mentioned",
                |c| c.highlight,
                |c, v| c.highlight = v,
            ),
            (
                "Notify of highlights",
                |c| c.notification_highlight,
                |c, v| {
                    c.notification_highlight = v;
                },
            ),
            (
                "Notify of whispers",
                |c| c.notification_whisper,
                |c, v| {
                    c.notification_whisper = v;
                },
            ),
        ],
    ),
    (
        "Writing and Devices",
        &[
            (
                "Suggest completions",
                |c| c.autocomplete_helper,
                |c, v| {
                    c.autocomplete_helper = v;
                },
            ),
            (
                "Keep in sync between devices",
                |c| c.replicate,
                |c, v| c.replicate = v,
            ),
        ],
    ),
];

/// Changes the chat settings here and on the node, one save at a time.
pub fn save(ctx: &Ctx, change: impl FnOnce(&mut UiConfig)) {
    let mut next = ctx.chat.update(|s| s.change(change));
    if next.is_none() {
        return;
    }
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        while let Some(config) = next {
            let req = SetUiConfigRequest {
                ui_config: Some(config.clone()),
            };
            let failed = "Couldn't save the chat settings";
            let res = ctx.call_or_toast::<SetUiConfig>(req, failed).await;
            next = ctx.chat.update(|s| {
                s.saved(res.map(|_| config));
                s.next_save()
            });
        }
    });
}

type Save = Rc<dyn Fn(&dyn Fn(&mut UiConfig))>;

fn animate(ctx: &Ctx, following: &Rc<Cell<bool>>, save: &Save) -> adw::ComboRow {
    const CHOICES: [(&str, AnimateEmotes); 3] = [
        ("Follow system", AnimateEmotes::System),
        ("Always", AnimateEmotes::Always),
        ("Never", AnimateEmotes::Never),
    ];
    let row = adw::ComboRow::builder()
        .title("Animate emotes")
        .model(&gtk::StringList::new(&CHOICES.map(|(label, _)| label)))
        .build();
    ctx.chat.watch(&row, {
        let (row, following) = (row.downgrade(), following.clone());
        move |s| {
            let setting = s.config.animate_emotes();
            let at = (0..).zip(CHOICES).find(|(_, (_, c))| *c == setting);
            if let (Some(row), Some((at, _))) = (row.upgrade(), at) {
                let was = following.replace(true);
                row.set_selected(at);
                following.set(was);
            }
        }
    });
    let save = save.clone();
    row.connect_selected_notify(move |row| {
        let choice = (0..).zip(CHOICES).find(|(at, _)| *at == row.selected());
        if let Some((_, (_, choice))) = choice {
            save(&|c| c.set_animate_emotes(choice));
        }
    });
    row
}

pub fn build(ctx: &Ctx) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    // Rows follow the config without saving it again.
    let following = Rc::new(Cell::new(false));
    let save: Save = Rc::new({
        let (ctx, following) = (ctx.clone(), following.clone());
        move |change| {
            if following.get() {
                return;
            }
            following.set(true);
            self::save(&ctx, change);
            following.set(false);
        }
    });
    for (title, rows) in GROUPS {
        let group = adw::PreferencesGroup::builder().title(*title).build();
        for &(label, get, set) in *rows {
            if label == LOOP {
                group.add(&animate(ctx, &following, &save));
            }
            let row = adw::SwitchRow::builder().title(label).build();
            ctx.chat.watch(&row, {
                let (row, following) = (row.downgrade(), following.clone());
                move |s| {
                    if let Some(row) = row.upgrade() {
                        let was = following.replace(true);
                        row.set_active(get(&s.config));
                        following.set(was);
                    }
                }
            });
            row.connect_active_notify({
                let save = save.clone();
                move |row| save(&|c| set(c, row.is_active()))
            });
            group.add(&row);
        }
        page.add(&group);
    }

    let group = adw::PreferencesGroup::new();
    let lines = adw::SpinRow::with_range(32.0, 8192.0, 32.0);
    lines.set_title("Messages to keep");
    ctx.chat.watch(&lines, {
        let (lines, following) = (lines.downgrade(), following.clone());
        move |s| {
            if let Some(lines) = lines.upgrade() {
                let was = following.replace(true);
                lines.set_value(f64::from(s.config.max_lines));
                following.set(was);
            }
        }
    });
    lines.connect_value_notify({
        let save = save.clone();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        move |row| save(&|c| c.max_lines = row.value() as u32)
    });
    group.add(&lines);
    let phrases = adw::EntryRow::builder()
        .title("Phrases to highlight, separated by commas")
        .show_apply_button(true)
        .build();
    phrases.set_text(&ctx.chat.get().config.custom_highlight.join(", "));
    phrases.connect_apply(move |row| {
        let phrases: Vec<String> = row
            .text()
            .split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        save(&|c| c.custom_highlight.clone_from(&phrases));
    });
    group.add(&phrases);
    page.add(&group);
    page.upcast()
}
