// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A room's emotes as paintables, made as they are first shown.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use strims_proto::chat::v1::emote_effect::Effect;
use strims_proto::chat::v1::{Emote, EmoteScale};

use super::images;
use super::sprite::Sprite;

/// The tallest an emote draws in a line.
const MAX_HEIGHT: i32 = 128;

/// Paintables by emote id. Clones share them.
#[derive(Clone, Default)]
pub struct Emotes(Rc<RefCell<BTreeMap<u64, Option<Sprite>>>>);

impl Emotes {
    /// `emote`'s picture; `None` when it has none that decodes. All of an
    /// emote's places in a room animate together.
    pub fn get(&self, emote: &Emote, forever: bool) -> Option<Sprite> {
        self.0
            .borrow_mut()
            .entry(emote.id)
            .or_insert_with(|| load(emote, forever))
            .clone()
    }

    /// Drops the pictures, for those of a new asset bundle.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

fn load(emote: &Emote, forever: bool) -> Option<Sprite> {
    let scale = |s: EmoteScale| match s {
        EmoteScale::EmoteScale1x => 1,
        EmoteScale::EmoteScale2x => 2,
        EmoteScale::EmoteScale4x => 4,
    };
    let image = emote.images.iter().max_by_key(|i| scale(i.scale()))?;
    let sheet = images::pixbuf(&image.data)?;
    let scale = scale(image.scale());
    if sheet.height() / scale > MAX_HEIGHT {
        return None;
    }
    let animation = emote.effects.iter().find_map(|e| match &e.effect {
        Some(Effect::SpriteAnimation(a)) => Some(a),
        _ => None,
    });
    Some(Sprite::new(&sheet, scale, animation, forever))
}
