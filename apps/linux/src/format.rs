// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A chat message's body as spans to draw, from the entities its server
//! found in it.

use std::ops::Range;

use strims_proto::chat::v1::UiConfig;
use strims_proto::chat::v1::message::Entities;
use strims_proto::chat::v1::message::entities::Bounds;

/// Links longer than this show their two ends.
const LINK_SHORTEN_THRESHOLD: usize = 75;
const LINK_SHORTEN_AFFIX: usize = 35;

/// How a span's text is styled. Several can hold at once: a mention inside
/// greentext inside a spoiler.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub code: bool,
    pub green: bool,
    pub me: bool,
    pub tag: bool,
    /// The spoiler it is in, counted from the body's start.
    pub spoiler: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Link {
        text: String,
        url: String,
    },
    Emote {
        name: String,
        modifiers: Vec<String>,
        text: String,
    },
    Nick {
        text: String,
        peer_key: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub content: Content,
    pub style: Style,
}

enum Node {
    Text(Range<usize>),
    Atom(Content),
    /// Nodes under one more style.
    Styled(Mark, Vec<Node>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Code,
    Green,
    Me,
    Tag,
    Spoiler(usize),
}

struct Formatter {
    chars: Vec<char>,
    /// The nodes and where each starts, and the body's end.
    nodes: Vec<Node>,
    bounds: Vec<usize>,
}

impl Formatter {
    fn new(body: &str) -> Formatter {
        let chars: Vec<char> = body.chars().collect();
        Formatter {
            nodes: vec![Node::Text(0..chars.len())],
            bounds: vec![0, chars.len()],
            chars,
        }
    }

    fn text(&self, range: Range<usize>) -> String {
        self.chars.get(range).unwrap_or_default().iter().collect()
    }

    /// The index of the node that starts at `offset`, splitting the text
    /// there; `None` inside an entity.
    fn split(&mut self, offset: usize) -> Option<usize> {
        let i = self.bounds.partition_point(|&b| b < offset);
        if self.bounds.get(i) == Some(&offset) {
            return Some(i);
        }
        let i = i.checked_sub(1)?;
        let Some(Node::Text(range)) = self.nodes.get_mut(i) else {
            return None;
        };
        let end = range.end;
        range.end = offset;
        self.nodes.insert(i + 1, Node::Text(offset..end));
        self.bounds.insert(i + 1, offset);
        Some(i + 1)
    }

    /// Replaces what `bounds` covers with what `f` makes of it. Bounds that
    /// are out of the body, or cut an entity, are skipped.
    fn insert(&mut self, bounds: Option<&Bounds>, f: impl FnOnce(String, Vec<Node>) -> Node) {
        let Some(b) = bounds else { return };
        let (start, end) = (b.start as usize, b.end as usize);
        if start >= end || end > self.chars.len() {
            return;
        }
        let (Some(from), Some(to)) = (self.split(start), self.split(end)) else {
            return;
        };
        let text = self.text(start..end);
        let covered = self.nodes.splice(from..to, []).collect();
        self.nodes.insert(from, f(text, covered));
        self.bounds.drain(from + 1..to);
    }

    fn flatten(&self, nodes: &[Node], style: &Style, out: &mut Vec<Span>) {
        for node in nodes {
            match node {
                Node::Text(range) if range.is_empty() => {}
                Node::Text(range) => out.push(Span {
                    content: Content::Text(self.text(range.clone())),
                    style: style.clone(),
                }),
                Node::Atom(content) => out.push(Span {
                    content: content.clone(),
                    style: style.clone(),
                }),
                Node::Styled(mark, inner) => {
                    let mut style = style.clone();
                    match mark {
                        Mark::Code => style.code = true,
                        Mark::Green => style.green = true,
                        Mark::Me => style.me = true,
                        Mark::Tag => style.tag = true,
                        Mark::Spoiler(n) => style.spoiler = Some(*n),
                    }
                    let from = out.len();
                    self.flatten(inner, &style, out);
                    match mark {
                        Mark::Code => trim(out, from, '`'),
                        Mark::Spoiler(_) => trim(out, from, '|'),
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Drops the fence of `c` and spaces around the spans from `from` on.
fn trim(spans: &mut Vec<Span>, from: usize, c: char) {
    let fence = |x: char| x == c || x.is_whitespace();
    if let Some(Span {
        content: Content::Text(t),
        ..
    }) = spans.get_mut(from)
    {
        *t = t.trim_start_matches(fence).to_owned();
    }
    if spans.len() > from
        && let Some(Span {
            content: Content::Text(t),
            ..
        }) = spans.last_mut()
    {
        t.truncate(t.trim_end_matches(fence).len());
    }
    let mut i = 0;
    spans.retain(|s| {
        i += 1;
        i <= from || !matches!(&s.content, Content::Text(t) if t.is_empty())
    });
}

/// `body`'s spans in order, by the user's formatting settings.
pub fn spans(body: &str, entities: &Entities, config: &UiConfig) -> Vec<Span> {
    let mut f = Formatter::new(body);
    for e in &entities.code_blocks {
        f.insert(e.bounds.as_ref(), |_, n| Node::Styled(Mark::Code, n));
    }
    for e in &entities.links {
        f.insert(e.bounds.as_ref(), |text, _| {
            Node::Atom(Content::Link {
                text: if config.shorten_links {
                    shorten(&text)
                } else {
                    text
                },
                url: e.url.clone(),
            })
        });
    }
    if config.formatter_emote {
        for e in &entities.emotes {
            f.insert(e.bounds.as_ref(), |text, _| {
                Node::Atom(if config.hidden_emotes.contains(&e.name) {
                    Content::Text(e.name.clone())
                } else {
                    Content::Emote {
                        name: e.name.clone(),
                        modifiers: if config.emote_modifiers {
                            e.modifiers.clone()
                        } else {
                            Vec::new()
                        },
                        text,
                    }
                })
            });
        }
    }
    for e in &entities.nicks {
        f.insert(e.bounds.as_ref(), |text, _| {
            Node::Atom(Content::Nick {
                text: if config.normalize_alias_case {
                    e.nick.clone()
                } else {
                    text
                },
                peer_key: e.peer_key.clone(),
            })
        });
    }
    for e in &entities.tags {
        f.insert(e.bounds.as_ref(), |_, n| Node::Styled(Mark::Tag, n));
    }
    if !config.disable_spoilers {
        for (i, e) in entities.spoilers.iter().enumerate() {
            f.insert(e.bounds.as_ref(), |_, n| Node::Styled(Mark::Spoiler(i), n));
        }
    }
    if config.formatter_green
        && let Some(e) = &entities.green_text
    {
        f.insert(e.bounds.as_ref(), |_, n| Node::Styled(Mark::Green, n));
    }
    if let Some(e) = &entities.self_message {
        f.insert(e.bounds.as_ref(), |_, n| Node::Styled(Mark::Me, n));
    }
    let mut out = Vec::new();
    f.flatten(&f.nodes, &Style::default(), &mut out);
    out
}

fn shorten(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= LINK_SHORTEN_THRESHOLD {
        return text.to_owned();
    }
    let head = chars.iter().take(LINK_SHORTEN_AFFIX);
    let tail = chars.iter().skip(chars.len() - LINK_SHORTEN_AFFIX);
    head.chain(&['…']).chain(tail).collect()
}

/// The `strftime` form of a timestamp format such as `HH:mm` or
/// `MMM DD, h:mm A`.
pub fn strftime(format: &str) -> String {
    const TOKENS: &[(&str, &str)] = &[
        ("YYYY", "%Y"),
        ("YY", "%y"),
        ("MMMM", "%B"),
        ("MMM", "%b"),
        ("MM", "%m"),
        ("M", "%-m"),
        ("DD", "%d"),
        ("D", "%-d"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("HH", "%H"),
        ("H", "%-H"),
        ("hh", "%I"),
        ("h", "%-I"),
        ("mm", "%M"),
        ("m", "%-M"),
        ("ss", "%S"),
        ("s", "%-S"),
        ("A", "%p"),
        ("a", "%P"),
    ];
    let mut out = String::new();
    let mut rest = format;
    while let Some(c) = rest.chars().next() {
        if let Some((token, to)) = TOKENS.iter().find(|(t, _)| rest.starts_with(t)) {
            out.push_str(to);
            rest = rest.get(token.len()..).unwrap_or_default();
        } else {
            out.push_str(if c == '%' { "%%" } else { "" });
            if c != '%' {
                out.push(c);
            }
            rest = rest.get(c.len_utf8()..).unwrap_or_default();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use strims_proto::chat::v1::message::entities::{
        CodeBlock, Emote, GenericEntity, Link, Nick, Spoiler,
    };

    use super::*;

    fn config() -> UiConfig {
        crate::chat::default_config()
    }

    /// The char bounds of `text` in `body`.
    fn at(body: &str, text: &str) -> Option<Bounds> {
        let byte = body.find(text).unwrap();
        let start = body.get(..byte).unwrap().chars().count() as u32;
        Some(Bounds {
            start,
            end: start + text.chars().count() as u32,
        })
    }

    fn text(t: &str, style: Style) -> Span {
        Span {
            content: Content::Text(t.into()),
            style,
        }
    }

    #[test]
    fn entities_nest_and_count_characters_not_bytes() {
        let body = ">héé || bob PEPE || x";
        let entities = Entities {
            emotes: vec![Emote {
                bounds: at(body, "PEPE"),
                name: "PEPE".into(),
                ..Default::default()
            }],
            nicks: vec![Nick {
                bounds: at(body, "bob"),
                nick: "Bob".into(),
                peer_key: vec![1],
                ..Default::default()
            }],
            spoilers: vec![Spoiler {
                bounds: at(body, "|| bob PEPE ||"),
            }],
            green_text: Some(GenericEntity {
                bounds: at(body, body),
            }),
            ..Default::default()
        };
        let green = Style {
            green: true,
            ..Default::default()
        };
        let hidden = Style {
            spoiler: Some(0),
            ..green.clone()
        };
        assert_eq!(
            spans(body, &entities, &config()),
            [
                text(">héé ", green.clone()),
                Span {
                    content: Content::Nick {
                        text: "Bob".into(),
                        peer_key: vec![1]
                    },
                    style: hidden.clone(),
                },
                text(" ", hidden.clone()),
                Span {
                    content: Content::Emote {
                        name: "PEPE".into(),
                        modifiers: vec![],
                        text: "PEPE".into(),
                    },
                    style: hidden,
                },
                text(" x", green),
            ]
        );
    }

    #[test]
    fn hostile_bounds_are_skipped() {
        let body = "`a PEPE b`";
        let emote = |start, end| Emote {
            bounds: Some(Bounds { start, end }),
            name: "PEPE".into(),
            ..Default::default()
        };
        let entities = Entities {
            code_blocks: vec![CodeBlock {
                bounds: at(body, body),
            }],
            emotes: vec![
                emote(3, 7),
                emote(0, 99),
                emote(5, 2),
                emote(u32::MAX, u32::MAX),
            ],
            ..Default::default()
        };
        let code = Style {
            code: true,
            ..Default::default()
        };
        assert_eq!(spans(body, &entities, &config()), [text("a PEPE b", code)]);
        // All of a body no entity trims stays.
        let entities = Entities {
            emotes: vec![emote(0, 99)],
            ..Default::default()
        };
        assert_eq!(
            spans(body, &entities, &config()),
            [text(body, Style::default())]
        );
    }

    #[test]
    fn long_links_shorten_and_keep_their_url() {
        let url = format!("https://example.com/{}", "a".repeat(100));
        let entities = Entities {
            links: vec![Link {
                bounds: at(&url, &url),
                url: url.clone(),
            }],
            ..Default::default()
        };
        let [
            Span {
                content: Content::Link { text, url: to },
                ..
            },
        ] = &spans(&url, &entities, &config())[..]
        else {
            unreachable!("one link");
        };
        assert_eq!(text.chars().count(), 71);
        assert_eq!(*to, url);
    }

    #[test]
    fn timestamp_formats_convert() {
        assert_eq!(strftime("HH:mm"), "%H:%M");
        assert_eq!(strftime("MMM DD, h:mm A"), "%b %d, %-I:%M %p");
        assert_eq!(strftime("100% é"), "100%% é");
    }
}
