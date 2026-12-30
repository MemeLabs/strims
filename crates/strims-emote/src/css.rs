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
    #[error("a selector selects more than .this, what's in it and what's beside it")]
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
    Any,
    Class(Arc<str>),
    Hover,
    Not(Vec<Complex>),
    /// Each starts with how it's joined to the element that has it.
    Has(Vec<Complex>),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Compound(Vec<Simple>);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Joint {
    Inside,
    Child,
    Next,
}

/// Compounds from the left, each with how it's joined to what's before it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Complex(Vec<(Joint, Compound)>);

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
    complex: Complex,
    pub part: Part,
    pub specificity: Specificity,
}

/// What a selector can tell about an element.
#[derive(Clone, Debug)]
pub struct Element {
    pub classes: Vec<Arc<str>>,
    pub hover: bool,
}

/// An emote's elements, outermost first, between those of what's before it
/// and of what's after it.
#[derive(Clone, Debug, Default)]
pub struct Family(pub [Vec<Element>; 3]);

/// Some of a family: a bit for each element of each chain. Chains are shorter
/// than that: crate::MAX_WRAPS.
type Set = [u64; 3];

fn both([a, b, c]: Set, [x, y, z]: Set) -> Set {
    [a & x, b & y, c & z]
}

impl Family {
    fn find(&self, is: impl Fn(&Element) -> bool) -> Set {
        self.0.each_ref().map(|chain| {
            chain
                .iter()
                .take(64)
                .enumerate()
                .fold(0, |set, (i, e)| set | u64::from(is(e)) << i)
        })
    }
}

impl Joint {
    /// What is so joined to one of `set`.
    fn onwards(self, set: Set) -> Set {
        match self {
            Joint::Inside => set.map(|s| match s {
                0 => 0,
                s => u64::MAX << s.trailing_zeros() << 1,
            }),
            Joint::Child => set.map(|s| s << 1),
            Joint::Next => [0, set[0] & 1, set[1] & 1],
        }
    }

    /// What one of `set` is so joined to.
    fn back(self, set: Set) -> Set {
        match self {
            Joint::Inside => set.map(|s| match s {
                0 => 0,
                s => (1 << s.ilog2()) - 1,
            }),
            Joint::Child => set.map(|s| s >> 1),
            Joint::Next => [set[1] & 1, set[2] & 1, 0],
        }
    }
}

impl Compound {
    fn find(&self, family: &Family) -> Set {
        self.0.iter().fold(family.find(|_| true), |set, s| {
            let any = |list: &[Complex], of: fn(&Complex, &Family) -> Set| {
                list.iter().fold(Set::default(), |[a, b, c], one| {
                    let [x, y, z] = of(one, family);
                    [a | x, b | y, c | z]
                })
            };
            both(
                set,
                match s {
                    Simple::Any => return set,
                    Simple::Class(c) => family.find(|e| e.classes.contains(c)),
                    Simple::Hover => family.find(|e| e.hover),
                    Simple::Not(list) => any(list, Complex::find).map(|s| !s),
                    Simple::Has(list) => any(list, Complex::held),
                },
            )
        })
    }

    fn classes(&self) -> u16 {
        self.0.iter().fold(0u16, |n, s| {
            n.saturating_add(match s {
                Simple::Any => 0,
                Simple::Class(_) | Simple::Hover => 1,
                Simple::Not(list) | Simple::Has(list) => {
                    list.iter().map(Complex::classes).max().unwrap_or(0)
                }
            })
        })
    }
}

impl Complex {
    /// The elements selected.
    fn find(&self, family: &Family) -> Set {
        let mut before: Option<Set> = None;
        for (joint, compound) in &self.0 {
            let here = compound.find(family);
            before = Some(before.map_or(here, |set| both(here, joint.onwards(set))));
        }
        before.unwrap_or_default()
    }

    /// The elements that have one selected.
    fn held(&self, family: &Family) -> Set {
        self.0
            .iter()
            .rev()
            .fold([u64::MAX; 3], |after, (joint, compound)| {
                joint.back(both(compound.find(family), after))
            })
    }

    fn classes(&self) -> u16 {
        self.0
            .iter()
            .fold(0u16, |n, (_, c)| n.saturating_add(c.classes()))
    }
}

impl Selector {
    /// Which of the emote's own elements are selected, a bit for each from
    /// the outermost.
    pub fn find(&self, family: &Family) -> u64 {
        let [_, own, _] = self.complex.find(family);
        own
    }
}

/// The most compounds in a selector.
const MAX_COMPOUNDS: usize = 6;

/// How a sheet's selectors are read.
enum Scope<'a> {
    /// `.this` stands for the class.
    This(&'a Arc<str>),
    /// The built-in sheet's: as written.
    Global,
}

/// Where a selector is written.
#[derive(Clone, Copy, PartialEq)]
enum Within {
    Rule,
    Not,
    Has,
}

fn compound(toks: &[Tok], scope: &Scope<'_>, within: Within) -> Option<(Compound, Part)> {
    let mut out = Compound::default();
    let mut part = Part::Element;
    let mut toks = toks;
    if let [Tok::Delim('*'), rest @ ..] = toks {
        out.0.push(Simple::Any);
        toks = rest;
    }
    let mut it = toks.iter();
    while let Some(t) = it.next() {
        if part != Part::Element {
            return None;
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
                _ => return None,
            },
            (Tok::Colon, Some(Tok::Colon)) => match it.next().and_then(Tok::ident) {
                Some("before") => part = Part::Before,
                Some("after") => part = Part::After,
                _ => return None,
            },
            (Tok::Colon, Some(Tok::Func(name, args))) => {
                let inside = match &**name {
                    "not" if within == Within::Has => Within::Has,
                    "not" => Within::Not,
                    "has" if within != Within::Has => Within::Has,
                    _ => return None,
                };
                let relative = &**name == "has";
                let list: Option<Vec<Complex>> = split(args, &Tok::Comma)
                    .map(|arg| match complex(arg, scope, inside, relative)? {
                        (c, Part::Element) => Some(c),
                        _ => None,
                    })
                    .collect();
                out.0.push(match relative {
                    true => Simple::Has(list?),
                    false => Simple::Not(list?),
                });
            }
            _ => return None,
        }
    }
    (!out.0.is_empty()).then_some((out, part))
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

/// None for one this crate doesn't support.
fn complex(
    toks: &[Tok],
    scope: &Scope<'_>,
    within: Within,
    relative: bool,
) -> Option<(Complex, Part)> {
    let mut out = Complex::default();
    let mut part = Part::Element;
    let mut rest = trim(toks);
    loop {
        let joint = match rest.split_first() {
            Some((Tok::Delim('>'), after)) => {
                rest = after;
                Some(Joint::Child)
            }
            Some((Tok::Delim('+'), after)) => {
                rest = after;
                Some(Joint::Next)
            }
            _ => None,
        };
        if out.0.is_empty() && joint.is_some() && !relative {
            return None;
        }
        rest = trim(rest);
        let end = rest
            .iter()
            .position(|t| matches!(t, Tok::Ws | Tok::Delim('>' | '+')))
            .unwrap_or(rest.len());
        let (head, after) = rest.split_at_checked(end)?;
        if part != Part::Element || out.0.len() == MAX_COMPOUNDS {
            return None;
        }
        let (c, p) = compound(head, scope, within)?;
        part = p;
        out.0.push((joint.unwrap_or(Joint::Inside), c));
        rest = trim(after);
        if rest.is_empty() {
            return Some((out, part));
        }
    }
}

fn starts_with_this(toks: &[Tok]) -> bool {
    matches!(trim(toks), [Tok::Delim('.'), Tok::Ident(name), ..] if &**name == "this")
}

/// Every selector given to a pseudo-class in `toks`, with its name.
fn nested(toks: &[Tok]) -> impl Iterator<Item = (&str, &[Tok])> {
    toks.windows(2).filter_map(|pair| match pair {
        [Tok::Colon, Tok::Func(name, args)] => Some((&**name, args.as_slice())),
        _ => None,
    })
}

/// As src/components/Chat/selector.ts.
fn allowed(toks: &[Tok]) -> bool {
    let each = |args: &[Tok], ok: &dyn Fn(&[Tok]) -> bool| split(args, &Tok::Comma).all(ok);
    !toks.contains(&Tok::Delim('~'))
        && nested(toks).all(|(name, args)| match name {
            "not" | "has" => each(args, &allowed),
            "is" | "where" | "matches" | "-webkit-any" | "-moz-any" => {
                each(args, &|arg| starts_with_this(arg) && allowed(arg))
            }
            _ => true,
        })
}

/// Whether `toks` only selects where a `.this` is: on, in or right after one,
/// or right before one.
fn tied(toks: &[Tok]) -> bool {
    let before_this = |arg: &[Tok]| match trim(arg) {
        [Tok::Delim('+'), rest @ ..] => starts_with_this(rest),
        _ => false,
    };
    starts_with_this(toks)
        || nested(toks)
            .any(|(name, args)| name == "has" && split(args, &Tok::Comma).all(before_this))
}

/// A selector, or none for one this crate doesn't support.
fn selector(toks: &[Tok], scope: &Scope<'_>) -> Result<Option<Selector>, SheetError> {
    let scoped = matches!(scope, Scope::This(_));
    if scoped && !(tied(toks) && allowed(toks)) {
        return Err(SheetError::Selector);
    }
    let Some((complex, part)) = complex(toks, scope, Within::Rule, false) else {
        return Ok(None);
    };
    let specificity = (
        scoped.into(),
        complex.classes(),
        (part != Part::Element).into(),
    );
    Ok(Some(Selector {
        complex,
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
