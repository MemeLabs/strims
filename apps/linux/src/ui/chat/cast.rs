// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The emotes in a message's text, which keeps places of their size for them.

// GObject's subclassing macros implement unsafe traits.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::subclass::prelude::*;
use strims_emote_stage::{Piece, Show, ViewId};

use crate::format::{Content, Span};
use crate::ui::emotes::Shown;

/// Where an emote is.
pub struct Place {
    pub piece: usize,
    pub at: gtk::TextMark,
    pub size: (i32, i32),
}

/// A message's emotes.
pub struct Cast {
    pub pieces: Vec<Piece>,
    pub show: Show,
    pub places: Vec<Place>,
    /// While the message is in view.
    pub shown: Option<Shown>,
}

impl Cast {
    pub fn view(&self, place: &Place) -> Option<ViewId> {
        *self.shown.as_ref()?.views().get(place.piece)?
    }

    /// Whether another's emotes, where they are in their animations, will do
    /// for this one's.
    pub fn is_like(&self, other: &Cast) -> bool {
        self.show == other.show && self.pieces == other.pieces
    }
}

/// A message's emotes and the other elements between them, as the web has
/// them, and which of them each span is.
pub fn pieces(spans: &[Span]) -> (Vec<Piece>, Vec<Option<usize>>) {
    let mut pieces = Vec::new();
    let element = |class: &str| Piece::Element {
        classes: vec![format!("chat__message__{class}")],
    };
    let mut within = (None, false, false);
    let mut each = Vec::new();
    for span in spans {
        let style = &span.style;
        let now = (style.spoiler, style.code, style.tag);
        if now != within {
            // An element's sides, which emotes on either don't see past.
            for (spoiler, code, tag) in [within, now] {
                if spoiler.is_some() {
                    pieces.push(element("spoiler"));
                } else if code {
                    pieces.push(element("code"));
                } else if tag {
                    pieces.push(element("tag"));
                }
            }
            within = now;
        }
        each.push(match &span.content {
            Content::Emote {
                name, modifiers, ..
            } => {
                pieces.push(Piece::Emote {
                    name: name.clone(),
                    modifiers: modifiers.clone(),
                });
                Some(pieces.len() - 1)
            }
            Content::Link { .. } => {
                pieces.push(element("link"));
                None
            }
            Content::Nick { .. } => {
                pieces.push(element("nick"));
                None
            }
            Content::Text(_) => None,
        });
    }
    (pieces, each)
}

type Painter = Rc<dyn Fn(&gtk::Snapshot)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EmoteText {
        pub painter: RefCell<Option<Painter>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EmoteText {
        const NAME: &'static str = "StrimsEmoteText";
        type Type = super::EmoteText;
        type ParentType = gtk::TextView;
    }

    impl ObjectImpl for EmoteText {}
    impl WidgetImpl for EmoteText {}

    impl TextViewImpl for EmoteText {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            let painter = self.painter.borrow().clone();
            if layer == gtk::TextViewLayer::AboveText
                && let Some(painter) = painter
            {
                painter(&snapshot);
            }
        }
    }
}

glib::wrapper! {
    /// A text view with more drawn over its text.
    pub struct EmoteText(ObjectSubclass<imp::EmoteText>)
        @extends gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleText, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Scrollable;
}

impl EmoteText {
    pub fn new() -> EmoteText {
        glib::Object::new()
    }

    /// Draws over the text, in the buffer's coordinates.
    pub fn on_paint(&self, f: impl Fn(&gtk::Snapshot) + 'static) {
        self.imp().painter.replace(Some(Rc::new(f)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Style;

    #[test]
    fn emotes_have_the_elements_beside_them() {
        let span = |content, spoiler| Span {
            content,
            style: Style {
                spoiler,
                ..Style::default()
            },
        };
        let emote = || Content::Emote {
            name: "PEPE".into(),
            modifiers: vec!["wide".into()],
            text: "PEPE:wide".into(),
        };
        let text = || Content::Text(" ".into());
        let nick = Content::Nick {
            text: "a".into(),
            peer_key: Vec::new(),
        };
        let spans = [
            span(emote(), None),
            span(text(), None),
            span(emote(), None),
            span(emote(), Some(0)),
            span(text(), None),
            span(nick, None),
        ];
        let (pieces, each) = pieces(&spans);
        let pepe = || Piece::emote("PEPE", &["wide"]);
        let element = |class: &str| Piece::Element {
            classes: vec![class.to_owned()],
        };
        let spoiler = || element("chat__message__spoiler");
        assert_eq!(
            pieces,
            [
                pepe(),
                pepe(),
                spoiler(),
                pepe(),
                spoiler(),
                element("chat__message__nick"),
            ]
        );
        assert_eq!(each, [Some(0), None, Some(1), Some(3), None, None]);
    }
}
