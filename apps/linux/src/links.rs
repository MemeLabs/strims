// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `strims://` links to the app's pages and to invites, and the pages gone
//! back and forward through.
//!
//! - `strims://directory`, `strims://directory/KEY`
//! - `strims://player/KEY?mimeType=TYPE&swarmUri=URI`
//! - `strims://embed/SERVICE/ID?k=KEY`, and the site's own parameters
//! - `strims://invite/CODE`

use std::fmt::{self, Display};

use data_encoding::{BASE64_NOPAD, BASE64URL_NOPAD};
use gtk::glib::{self, Uri};
use strims_proto::network::v1::directory::listing::embed::Service;
use strims_proto::network::v1::directory::listing::{Content, Embed, Media};
use strims_proto::network::v1::directory::{Listing, listing};

use crate::ui::Go;

const SCHEME: &str = "strims://";
/// The longest link opened, over an invite's length.
const MAX_LEN: usize = 32 * 1024;
const MAX_KEY: usize = 64;
const MAX_PARAMS: usize = 16;
const SERVICES: [(&str, Service); 4] = [
    (
        "angelthump",
        Service::DirectoryListingEmbedServiceAngelthump,
    ),
    ("twitch", Service::DirectoryListingEmbedServiceTwitchStream),
    ("twitch-vod", Service::DirectoryListingEmbedServiceTwitchVod),
    ("youtube", Service::DirectoryListingEmbedServiceYoutube),
];

/// A page of a session.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// The directory of the network with this key, or of all of them.
    Directory(Option<Vec<u8>>),
    /// A listing of the network with this key, playing.
    Stream {
        network_key: Vec<u8>,
        listing: Listing,
    },
}

impl Page {
    /// Its link, if it can have one.
    pub fn link(&self) -> Option<String> {
        let (network_key, listing) = match self {
            Page::Directory(None) => return Some(format!("{SCHEME}directory")),
            Page::Directory(Some(key)) => {
                return Some(format!("{SCHEME}directory/{}", BASE64URL_NOPAD.encode(key)));
            }
            Page::Stream {
                network_key,
                listing,
            } => (BASE64URL_NOPAD.encode(network_key), listing),
        };
        match listing.content.as_ref()? {
            Content::Media(m) => Some(format!(
                "{SCHEME}player/{network_key}?mimeType={}&swarmUri={}",
                Escaped(&m.mime_type),
                Escaped(&m.swarm_uri)
            )),
            Content::Embed(e) => {
                let (slug, _) = SERVICES.iter().find(|(_, s)| *s == e.service())?;
                let mut link = format!("{SCHEME}embed/{slug}/{}?k={network_key}", Escaped(&e.id));
                let mut params: Vec<_> = e.query_params.iter().collect();
                params.sort();
                for (k, v) in params {
                    link += &format!("&{}={}", Escaped(k), Escaped(v));
                }
                Some(link)
            }
            Content::Service(_) | Content::Chat(_) => None,
        }
    }
}

/// What a link leads to.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Page(Page),
    Invite(String),
}

impl Link {
    pub fn parse(uri: &str) -> Option<Link> {
        let scheme = uri.get(..SCHEME.len())?;
        if uri.len() > MAX_LEN || !scheme.eq_ignore_ascii_case(SCHEME) {
            return None;
        }
        let rest = uri.get(SCHEME.len()..)?;
        let rest = rest.split('#').next()?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path: Vec<String> = path
            .trim_end_matches('/')
            .split('/')
            .map(unescape)
            .collect::<Option<_>>()?;
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match path.as_slice() {
            ["directory"] => Some(Link::Page(Page::Directory(None))),
            ["directory", network] => Some(Link::Page(Page::Directory(Some(key(network)?)))),
            ["player", network] => {
                let params = params(query)?;
                let swarm_uri = param(&params, "swarmUri")?;
                stream(
                    key(network)?,
                    Content::Media(Media {
                        mime_type: param(&params, "mimeType")?,
                        swarm_uri,
                    }),
                )
            }
            ["embed", slug, id] => {
                let (_, service) = SERVICES.iter().find(|(s, _)| s == slug)?;
                let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
                if id.is_empty() || id.len() > 64 || !id.bytes().all(ok) {
                    return None;
                }
                let params = params(query)?;
                stream(
                    key(&param(&params, "k")?)?,
                    Content::Embed(Embed {
                        service: (*service).into(),
                        id: (*id).to_owned(),
                        query_params: params.into_iter().filter(|(k, _)| k != "k").collect(),
                    }),
                )
            }
            // One of base64's digits is a slash.
            ["invite", code @ ..] => {
                let code = code.join("/");
                let ok = |b: u8| b.is_ascii_alphanumeric() || b"+/=-_".contains(&b);
                (!code.is_empty() && code.bytes().all(ok)).then_some(Link::Invite(code))
            }
            _ => None,
        }
    }
}

impl From<Page> for Go {
    fn from(page: Page) -> Go {
        match page {
            Page::Directory(network) => Go::Directory(network),
            Page::Stream {
                network_key,
                listing,
            } => Go::Watch {
                network_key,
                listing,
            },
        }
    }
}

impl From<Link> for Go {
    fn from(link: Link) -> Go {
        match link {
            Link::Page(page) => page.into(),
            Link::Invite(code) => Go::Invite(code),
        }
    }
}

fn stream(network_key: Vec<u8>, content: listing::Content) -> Option<Link> {
    Some(Link::Page(Page::Stream {
        network_key,
        listing: Listing {
            content: Some(content),
        },
    }))
}

struct Escaped<'a>(&'a str);

impl Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&Uri::escape_string(self.0, None, false))
    }
}

fn unescape(text: &str) -> Option<String> {
    let bytes: glib::Bytes = Uri::unescape_bytes(text, None).ok()?;
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    (!text.contains(char::is_control)).then_some(text)
}

/// A network's key, in either of base64's alphabets.
fn key(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    BASE64URL_NOPAD
        .decode(text)
        .or_else(|_| BASE64_NOPAD.decode(text))
        .ok()
        .filter(|k| (1..=MAX_KEY).contains(&k.len()))
}

fn params(query: &str) -> Option<Vec<(String, String)>> {
    let params: Vec<_> = query.split('&').filter(|p| !p.is_empty()).collect();
    if params.len() > MAX_PARAMS {
        return None;
    }
    params
        .into_iter()
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Some((unescape(k)?, unescape(v)?))
        })
        .collect()
}

fn param(params: &[(String, String)], name: &str) -> Option<String> {
    let (_, value) = params.iter().find(|(k, _)| k == name)?;
    (!value.is_empty()).then(|| value.clone())
}

/// The pages gone through, as a browser keeps them.
pub struct History {
    pages: Vec<Page>,
    at: usize,
}

impl History {
    const MAX: usize = 100;

    pub fn new() -> History {
        History {
            pages: vec![Page::Directory(None)],
            at: 0,
        }
    }

    pub fn current(&self) -> Page {
        self.pages
            .get(self.at)
            .cloned()
            .unwrap_or(Page::Directory(None))
    }

    /// Goes to `page`, forgetting those ahead, unless it is the current one.
    pub fn visit(&mut self, page: Page) {
        if self.current() == page {
            return;
        }
        self.pages.truncate(self.at + 1);
        if self.pages.len() == Self::MAX {
            self.pages.remove(0);
        }
        self.pages.push(page);
        self.at = self.pages.len() - 1;
    }

    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.at + 1 < self.pages.len()
    }

    /// Steps back; false at the first page.
    pub fn back(&mut self) -> bool {
        let can = self.can_go_back();
        self.at -= usize::from(can);
        can
    }

    /// Steps forward; false at the last page.
    pub fn forward(&mut self) -> bool {
        let can = self.can_go_forward();
        self.at += usize::from(can);
        can
    }
}

impl Default for History {
    fn default() -> History {
        History::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(content: Content) -> Page {
        Page::Stream {
            network_key: vec![0xfb; 32],
            listing: Listing {
                content: Some(content),
            },
        }
    }

    #[test]
    fn a_pages_link_leads_to_it() {
        let media = Content::Media(Media {
            mime_type: "video/x.strims-units;codecs=\"avc1,mp4a\"".into(),
            swarm_uri: "magnet:?xt=urn:ppspp:a+b&x.pk=1/2=#%é".into(),
        });
        let embed = Content::Embed(Embed {
            service: Service::DirectoryListingEmbedServiceTwitchVod.into(),
            id: "123_-a".into(),
            query_params: [("t".into(), "1h2m & more".into())].into(),
        });
        for page in [
            Page::Directory(None),
            Page::Directory(Some(vec![0xff; 32])),
            stream(media),
            stream(embed),
        ] {
            let link = page.link().unwrap_or_default();
            assert_eq!(Link::parse(&link), Some(Link::Page(page)), "{link}");
        }
        assert_eq!(
            Link::parse("strims://invite/ab%2B%2F="),
            Some(Link::Invite("ab+/=".into()))
        );
        assert_eq!(
            Link::parse("strims://invite/ab/cd"),
            Some(Link::Invite("ab/cd".into()))
        );
        let chat = Content::Chat(listing::Chat::default());
        assert_eq!(stream(chat).link(), None);
    }

    #[test]
    fn what_isnt_a_link_is_refused() {
        for uri in [
            "",
            "strims:",
            "é",
            "https://directory",
            "strims://",
            "strims://nowhere",
            "strims://directory/!!",
            "strims://directory/AAAA/more",
            "strims://player/AAAA",
            "strims://player/AAAA?mimeType=a",
            "strims://player/AAAA?mimeType=a&swarmUri=%ff",
            "strims://player/AAAA?mimeType=a&swarmUri=a%00b",
            "strims://embed/other/abc?k=AAAA",
            "strims://embed/twitch/a%2Fb?k=AAAA",
            "strims://embed/twitch/abc",
            "strims://invite/a%20b",
            "strims://invite/",
        ] {
            assert_eq!(Link::parse(uri), None, "{uri}");
        }
        let long = format!("strims://invite/{}", "a".repeat(MAX_LEN));
        assert_eq!(Link::parse(&long), None);
        let many = format!("strims://embed/twitch/abc?k=AAAA{}", "&a=b".repeat(16));
        assert_eq!(Link::parse(&many), None);
        assert!(Link::parse("STRIMS://directory/").is_some());
    }

    #[test]
    fn history_steps_as_a_browsers_does() {
        let page = |i: u8| Page::Directory(Some(vec![i]));
        let mut h = History::new();
        assert!(!h.back() && !h.forward());
        h.visit(Page::Directory(None));
        assert!(!h.can_go_back());
        h.visit(page(1));
        h.visit(page(1));
        h.visit(page(2));
        assert!(h.back() && h.current() == page(1));
        assert!(h.back() && h.current() == Page::Directory(None));
        assert!(!h.back());
        assert!(h.forward() && h.can_go_forward());
        h.visit(page(3));
        assert!(!h.can_go_forward() && h.current() == page(3));
        for i in 0..200 {
            h.visit(page(i));
        }
        assert_eq!((h.pages.len(), h.current()), (History::MAX, page(199)));
    }
}
