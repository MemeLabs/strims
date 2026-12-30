// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Style sheets: a bounded token tree, and the rules, selectors and
//! keyframes read from it.

use std::collections::BTreeMap;
use std::sync::Arc;

use cssparser::{Parser, Token};

use crate::image::ImageSet;
use crate::value::{self, Decl};

/// The most bytes of CSS in one sheet.
pub const MAX_CSS_BYTES: usize = 256 << 10;
/// The most rules and keyframes in one sheet.
pub const MAX_RULES: usize = 2048;
const MAX_TOKENS: usize = 128 << 10;
const MAX_DEPTH: usize = 16;

/// Why a style sheet was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SheetError {
    #[error("the style sheet is over {MAX_CSS_BYTES} bytes")]
    TooLong,
    #[error("the style sheet has too many rules or tokens, or nests too deeply")]
    TooComplex,
    #[error("a selector doesn't start with .this")]
    Selector,
    #[error("position is neither relative nor absolute")]
    Position,
    #[error("{0:?} isn't one of the style sheet's assets")]
    Asset(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ws,
    Ident(Arc<str>),
    /// Lowercase name, arguments.
    Func(Arc<str>, Vec<Tok>),
    At(Arc<str>),
    Hash(Arc<str>),
    Str(Arc<str>),
    Num(f32),
    /// 100% is 100.
    Pct(f32),
    /// Value, lowercase unit.
    Dim(f32, Arc<str>),
    Delim(char),
    Colon,
    Semi,
    Comma,
    Paren(Vec<Tok>),
    Square(Vec<Tok>),
    Curly(Vec<Tok>),
    /// A `url()` or `image-set()` of the sheet's assets.
    Image(ImageSet),
    Other,
}

impl Tok {
    pub fn ident(&self) -> Option<&str> {
        match self {
            Tok::Ident(s) => Some(s),
            _ => None,
        }
    }
}

type Assets = BTreeMap<String, crate::Image>;

struct Lexer<'a> {
    assets: &'a Assets,
    left: usize,
}

impl Lexer<'_> {
    fn asset(&self, name: &str) -> Result<crate::Image, SheetError> {
        self.assets
            .get(name)
            .cloned()
            .ok_or_else(|| SheetError::Asset(name.to_owned()))
    }

    fn tokens(&mut self, p: &mut Parser<'_>, depth: usize) -> Result<Vec<Tok>, SheetError> {
        if depth > MAX_DEPTH {
            return Err(SheetError::TooComplex);
        }
        let mut out = Vec::new();
        while let Ok(token) = p.next_including_whitespace() {
            self.left = self.left.checked_sub(1).ok_or(SheetError::TooComplex)?;
            let token = token.clone();
            let tok = match &token {
                Token::Ident(s) => Tok::Ident(s.as_ref().into()),
                Token::AtKeyword(s) => Tok::At(s.to_ascii_lowercase().into()),
                Token::Hash(s) | Token::IDHash(s) => Tok::Hash(s.as_ref().into()),
                Token::QuotedString(s) => Tok::Str(s.as_ref().into()),
                Token::UnquotedUrl(s) => Tok::Image(ImageSet::one(self.asset(s)?)),
                Token::BadUrl(s) => return Err(SheetError::Asset(s.to_string())),
                Token::Delim(c) => Tok::Delim(*c),
                Token::Number { value, .. } => Tok::Num(*value),
                Token::Percentage { unit_value, .. } => Tok::Pct(*unit_value * 100.0),
                Token::Dimension { value, unit, .. } => {
                    Tok::Dim(*value, unit.to_ascii_lowercase().into())
                }
                Token::WhiteSpace(_) => Tok::Ws,
                Token::Colon => Tok::Colon,
                Token::Semicolon => Tok::Semi,
                Token::Comma => Tok::Comma,
                Token::Function(name) => {
                    let name = name.to_ascii_lowercase();
                    let args = self.block(p, depth)?;
                    match name.as_str() {
                        "url" | "src" => self.url(&args)?,
                        "image-set" | "-webkit-image-set" => self.image_set(&args)?,
                        _ => Tok::Func(name.into(), args),
                    }
                }
                Token::ParenthesisBlock => Tok::Paren(self.block(p, depth)?),
                Token::SquareBracketBlock => Tok::Square(self.block(p, depth)?),
                Token::CurlyBracketBlock => Tok::Curly(self.block(p, depth)?),
                _ => Tok::Other,
            };
            out.push(tok);
        }
        Ok(out)
    }

    fn block(&mut self, p: &mut Parser<'_>, depth: usize) -> Result<Vec<Tok>, SheetError> {
        let mut inner = Ok(Vec::new());
        // The parser's own error only says the block had more tokens.
        let _ = p.parse_nested_block(|p| -> Result<(), cssparser::ParseError<()>> {
            inner = self.tokens(p, depth + 1);
            Ok(())
        });
        inner
    }

    fn url(&self, args: &[Tok]) -> Result<Tok, SheetError> {
        match args.iter().find(|t| **t != Tok::Ws) {
            Some(Tok::Str(s)) => Ok(Tok::Image(ImageSet::one(self.asset(s)?))),
            _ => Err(SheetError::Asset(String::new())),
        }
    }

    fn image_set(&self, args: &[Tok]) -> Result<Tok, SheetError> {
        let mut set = Vec::new();
        for option in split(args, &Tok::Comma) {
            let mut image = None;
            let mut scale = 1.0;
            for t in option {
                match t {
                    Tok::Image(i) => image = i.first(),
                    Tok::Str(s) => image = Some(self.asset(s)?),
                    Tok::Dim(v, unit) if matches!(&**unit, "x" | "dppx") => scale = *v,
                    Tok::Dim(v, unit) if &**unit == "dpi" => scale = *v / 96.0,
                    _ => {}
                }
            }
            if let Some(image) = image {
                set.push((image, scale));
            }
        }
        Ok(ImageSet::new(set).map_or(Tok::Other, Tok::Image))
    }
}

/// `toks` cut at each `at`.
pub fn split<'a>(toks: &'a [Tok], at: &'a Tok) -> impl Iterator<Item = &'a [Tok]> {
    toks.split(move |t| t == at)
}

#[derive(Clone, Debug, PartialEq)]
enum Simple {
    Class(Arc<str>),
    Hover,
    Not(Vec<Compound>),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Compound(Vec<Simple>);

/// Which box of an element a rule styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Element,
    Before,
    After,
}

/// Counts of ids, of classes and of elements.
pub type Specificity = (u16, u16, u16);

#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// Rightmost first; `true` where the next one to the left is the parent
    /// and not any ancestor.
    compounds: Vec<(Compound, bool)>,
    pub part: Part,
    pub specificity: Specificity,
}

/// What a selector can tell about an element.
pub struct Element {
    pub classes: Vec<Arc<str>>,
    pub hover: bool,
}

impl Compound {
    fn matches(&self, e: &Element) -> bool {
        self.0.iter().all(|s| match s {
            Simple::Class(c) => e.classes.contains(c),
            Simple::Hover => e.hover,
            Simple::Not(list) => !list.iter().any(|c| c.matches(e)),
        })
    }

    fn classes(&self) -> u16 {
        self.0.iter().fold(0u16, |n, s| {
            n.saturating_add(match s {
                Simple::Class(_) | Simple::Hover => 1,
                Simple::Not(list) => list.iter().map(Compound::classes).max().unwrap_or(0),
            })
        })
    }
}

impl Selector {
    /// Whether the innermost of `path`, outermost first, is selected.
    pub fn matches(&self, path: &[Element]) -> bool {
        fn go(compounds: &[(Compound, bool)], path: &[Element]) -> bool {
            let (Some(((compound, child), rest)), Some((e, up))) =
                (compounds.split_first(), path.split_last())
            else {
                return false;
            };
            if !compound.matches(e) {
                return false;
            }
            match rest.is_empty() {
                true => true,
                false if *child => go(rest, up),
                false => (1..=up.len())
                    .rev()
                    .any(|n| up.get(..n).is_some_and(|p| go(rest, p))),
            }
        }
        // Compounds times ancestors is small: both are capped.
        go(&self.compounds, path)
    }
}

/// The most compounds in a selector.
const MAX_COMPOUNDS: usize = 6;

/// How a sheet's selectors are read.
enum Scope<'a> {
    /// They start with `.this`, which stands for the class.
    This(&'a Arc<str>),
    /// The built-in sheet's: as written.
    Global,
}

fn compound(
    toks: &[Tok],
    scope: &Scope<'_>,
    depth: usize,
) -> Result<Option<(Compound, Part)>, SheetError> {
    let mut out = Compound::default();
    let mut part = Part::Element;
    let mut it = toks.iter();
    while let Some(t) = it.next() {
        if part != Part::Element {
            return Ok(None);
        }
        match (t, it.next()) {
            (Tok::Delim('.'), Some(Tok::Ident(name))) => match scope {
                Scope::This(class) if &**name == "this" => {
                    out.0.push(Simple::Class((*class).clone()))
                }
                _ => out.0.push(Simple::Class(name.clone())),
            },
            (Tok::Colon, Some(Tok::Ident(name))) => match &**name {
                "hover" => out.0.push(Simple::Hover),
                "before" => part = Part::Before,
                "after" => part = Part::After,
                _ => return Ok(None),
            },
            (Tok::Colon, Some(Tok::Colon)) => match it.next().and_then(Tok::ident) {
                Some("before") => part = Part::Before,
                Some("after") => part = Part::After,
                _ => return Ok(None),
            },
            (Tok::Colon, Some(Tok::Func(name, args))) if &**name == "not" && depth == 0 => {
                let mut list = Vec::new();
                for arg in split(args, &Tok::Comma) {
                    let arg = trim(arg);
                    check_scope(arg, scope)?;
                    match compound(arg, scope, depth + 1)? {
                        Some((c, Part::Element)) if !c.0.is_empty() => list.push(c),
                        _ => return Ok(None),
                    }
                }
                out.0.push(Simple::Not(list));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some((out, part)))
}

fn trim(mut toks: &[Tok]) -> &[Tok] {
    while let Some((Tok::Ws, rest)) = toks.split_first() {
        toks = rest;
    }
    while let Some((Tok::Ws, rest)) = toks.split_last() {
        toks = rest;
    }
    toks
}

/// Refuses a selector whose first part isn't `.this`.
fn check_scope(toks: &[Tok], scope: &Scope<'_>) -> Result<(), SheetError> {
    match (scope, toks) {
        (Scope::Global, _) => Ok(()),
        (Scope::This(_), [Tok::Delim('.'), Tok::Ident(name), ..]) if &**name == "this" => Ok(()),
        _ => Err(SheetError::Selector),
    }
}

/// A selector, or none for one this crate doesn't support.
fn selector(toks: &[Tok], scope: &Scope<'_>) -> Result<Option<Selector>, SheetError> {
    let toks = trim(toks);
    check_scope(toks, scope)?;
    let mut parts = Vec::new();
    let mut start = 0;
    let mut child = false;
    let mut i = 0;
    while let Some(t) = toks.get(i) {
        if !matches!(t, Tok::Ws | Tok::Delim('>')) {
            i += 1;
            continue;
        }
        parts.push((toks.get(start..i).unwrap_or_default(), child));
        child = false;
        while let Some(t @ (Tok::Ws | Tok::Delim('>'))) = toks.get(i) {
            child |= *t != Tok::Ws;
            i += 1;
        }
        start = i;
    }
    parts.push((toks.get(start..).unwrap_or_default(), child));
    if parts.len() > MAX_COMPOUNDS {
        return Ok(None);
    }
    let last = parts.len() - 1;
    let mut compounds = Vec::new();
    let mut part = Part::Element;
    for (i, (toks, child)) in parts.into_iter().enumerate() {
        match compound(toks, scope, 0)? {
            Some((c, p)) if !c.0.is_empty() && (p == Part::Element || i == last) => {
                part = p;
                compounds.push((c, child));
            }
            _ => return Ok(None),
        }
    }
    compounds.reverse();
    let classes = compounds
        .iter()
        .fold(0u16, |n, (c, _)| n.saturating_add(c.classes()));
    let specificity = (
        matches!(scope, Scope::This(_)).into(),
        classes,
        (part != Part::Element).into(),
    );
    Ok(Some(Selector {
        compounds,
        part,
        specificity,
    }))
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub decls: Arc<[Decl]>,
}

/// One keyframe: where it is, from 0 to 1, and what it sets.
#[derive(Clone, Debug)]
pub struct Keyframe {
    pub at: f32,
    pub decls: Arc<[Decl]>,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub rules: Vec<Rule>,
    pub keyframes: BTreeMap<String, Vec<Keyframe>>,
    pub unsupported: Vec<String>,
}

impl Sheet {
    /// A modifier's sheet, whose `.this` stands for `class`.
    pub fn scoped(css: &str, class: &Arc<str>, assets: &Assets) -> Result<Sheet, SheetError> {
        Sheet::read(css, &Scope::This(class), assets)
    }

    pub fn global(css: &str) -> Result<Sheet, SheetError> {
        Sheet::read(css, &Scope::Global, &Assets::new())
    }

    fn read(css: &str, scope: &Scope<'_>, assets: &Assets) -> Result<Sheet, SheetError> {
        if css.len() > MAX_CSS_BYTES {
            return Err(SheetError::TooLong);
        }
        let toks = Lexer {
            assets,
            left: MAX_TOKENS,
        }
        .tokens(&mut Parser::new(css), 0)?;
        let mut sheet = Sheet::default();
        let mut count = 0;
        let mut prelude = 0;
        let mut i = 0;
        while let Some(t) = toks.get(i) {
            let head = trim(toks.get(prelude..i).unwrap_or_default());
            i += 1;
            match (t, head.split_first()) {
                (Tok::Semi, Some((Tok::At(name), _))) => sheet.unsupported.push(format!("@{name}")),
                (Tok::Curly(body), Some((Tok::At(name), name_toks))) => {
                    match (&**name, trim(name_toks)) {
                        (
                            "keyframes" | "-webkit-keyframes",
                            [Tok::Ident(name) | Tok::Str(name)],
                        ) => {
                            let frames = sheet.keyframes(body, &mut count)?;
                            sheet.keyframes.insert(name.to_string(), frames);
                        }
                        _ => sheet.unsupported.push(format!("@{name}")),
                    }
                }
                (Tok::Curly(body), _) => {
                    let decls = sheet.decls(body)?;
                    let mut selectors = Vec::new();
                    for s in split(head, &Tok::Comma) {
                        count += 1;
                        match selector(s, scope)? {
                            Some(s) => selectors.push(s),
                            None => sheet.unsupported.push("selector".to_owned()),
                        }
                    }
                    // One selector that can't be read drops the whole rule.
                    if selectors.len() == split(head, &Tok::Comma).count() {
                        sheet.rules.push(Rule { selectors, decls });
                    }
                }
                _ => continue,
            }
            prelude = i;
            if count > MAX_RULES {
                return Err(SheetError::TooComplex);
            }
        }
        sheet.unsupported.sort();
        sheet.unsupported.dedup();
        Ok(sheet)
    }

    fn keyframes(&mut self, body: &[Tok], count: &mut usize) -> Result<Vec<Keyframe>, SheetError> {
        let mut out = Vec::new();
        let mut prelude = 0;
        for (i, t) in body.iter().enumerate() {
            let Tok::Curly(inner) = t else { continue };
            let decls = self.decls(inner)?;
            for at in split(body.get(prelude..i).unwrap_or_default(), &Tok::Comma) {
                *count += 1;
                match trim(at) {
                    [Tok::Pct(p)] if (0.0..=100.0).contains(p) => {
                        out.push(Keyframe {
                            at: p / 100.0,
                            decls: decls.clone(),
                        });
                    }
                    [Tok::Pct(_)] => {}
                    // As StyleSheet.tsx, which takes `from` for an element.
                    _ => return Err(SheetError::Selector),
                }
            }
            prelude = i + 1;
        }
        out.sort_by(|a, b| a.at.total_cmp(&b.at));
        Ok(out)
    }

    fn decls(&mut self, body: &[Tok]) -> Result<Arc<[Decl]>, SheetError> {
        let mut out = Vec::new();
        for decl in split(body, &Tok::Semi) {
            let mut parts = trim(decl).splitn(2, |t| *t == Tok::Colon);
            let (Some([Tok::Ident(name), Tok::Ws] | [Tok::Ident(name)]), Some(value)) =
                (parts.next(), parts.next())
            else {
                if !trim(decl).is_empty() {
                    self.unsupported.push("declaration".to_owned());
                }
                continue;
            };
            let name = match name.starts_with("--") {
                true => name.to_string(),
                false => name.to_ascii_lowercase(),
            };
            let mut value = trim(value);
            let mut important = false;
            if let [head @ .., Tok::Delim('!'), Tok::Ident(word)] = value
                && word.eq_ignore_ascii_case("important")
            {
                important = true;
                value = trim(head);
            }
            if name == "position"
                && !matches!(
                    value.first().and_then(Tok::ident),
                    Some("relative" | "absolute")
                )
            {
                return Err(SheetError::Position);
            }
            match value::declaration(&name, value, important) {
                Ok(decl) => out.extend(decl),
                Err(value::Unsupported) => self.unsupported.push(name),
            }
        }
        Ok(out.into())
    }
}

#[cfg(test)]
#[path = "css_test.rs"]
mod tests;
