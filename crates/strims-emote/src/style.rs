// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Computed styles, and the cascade that makes them.

use std::sync::Arc;

use tiny_skia::BlendMode;

use crate::css::{Family, Keyframe, Part, Rule, Sheet, Specificity, Tok};
use crate::value::{
    self, Body, Cast, Corners, Decl, Direction, Fill, Filter, Len, Lerp, LineHeight, Outline,
    Picture, Repeat, Rgba, Size, Timing, Transform, Vars, Visible,
};

macro_rules! style {
    ($($prop:ident $css:literal $field:ident: $ty:ty = $initial:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Prop { $($prop),* }

        #[derive(Clone, Debug, PartialEq)]
        pub enum Value { $($prop($ty)),* }

        #[derive(Clone, Debug, PartialEq)]
        pub struct Style { $(pub $field: $ty),* }

        impl Default for Style {
            fn default() -> Style {
                Style { $($field: $initial),* }
            }
        }

        /// The properties a modifier's CSS can set, besides shorthands.
        pub const PROPERTIES: &[&str] = &[$($css),*];

        impl Prop {
            pub fn named(name: &str) -> Option<Prop> {
                match name {
                    $($css => Some(Prop::$prop),)*
                    _ => None,
                }
            }
        }

        impl Value {
            pub fn prop(&self) -> Prop {
                match self { $(Value::$prop(_) => Prop::$prop),* }
            }

            /// Part way to `to`, a value of the same property. `t` leaves 0 to 1
            /// where an easing overshoots, but the result stays one the
            /// property can have.
            pub fn lerp(&self, to: &Value, t: f32) -> Value {
                match (self, to) {
                    $((Value::$prop(a), Value::$prop(b)) => {
                        Value::$prop(a.lerp(b, t).unwrap_or_else(|| if t < 0.5 { a.clone() } else { b.clone() }))
                    })*
                    _ => self.clone(),
                }
                .bounded()
            }
        }

        impl Style {
            pub fn set(&mut self, value: Value) {
                match value { $(Value::$prop(v) => self.$field = v),* }
            }

            pub fn get(&self, prop: Prop) -> Value {
                match prop { $(Prop::$prop => Value::$prop(self.$field.clone())),* }
            }
        }
    };
}

style! {
    Top "top" top: Option<Len> = None;
    Right "right" right: Option<Len> = None;
    Bottom "bottom" bottom: Option<Len> = None;
    Left "left" left: Option<Len> = None;
    Width "width" width: Option<Len> = None;
    Height "height" height: Option<Len> = None;
    MinWidth "min-width" min_width: Len = Len::ZERO;
    MarginTop "margin-top" margin_top: Len = Len::ZERO;
    MarginRight "margin-right" margin_right: Len = Len::ZERO;
    MarginBottom "margin-bottom" margin_bottom: Len = Len::ZERO;
    MarginLeft "margin-left" margin_left: Len = Len::ZERO;
    PaddingTop "padding-top" padding_top: Len = Len::ZERO;
    PaddingRight "padding-right" padding_right: Len = Len::ZERO;
    PaddingBottom "padding-bottom" padding_bottom: Len = Len::ZERO;
    PaddingLeft "padding-left" padding_left: Len = Len::ZERO;
    BorderBox "box-sizing" border_box: bool = false;
    Absolute "position" absolute: bool = false;
    Clipped "overflow" clipped: bool = false;
    ZIndex "z-index" z_index: Option<i32> = None;
    FontSize "font-size" font_size: f32 = 16.0;
    LineHeight "line-height" line_height: LineHeight = LineHeight::Normal;
    Color "color" color: Rgba = Rgba { a: 1.0, ..Rgba::default() };
    Content "content" content: Option<String> = None;
    BackgroundImage "background-image" background_image: Vec<Picture> = Vec::new();
    BackgroundPositionX "background-position-x" background_x: Vec<Len> = vec![Len::ZERO];
    BackgroundPositionY "background-position-y" background_y: Vec<Len> = vec![Len::ZERO];
    BackgroundSize "background-size" background_size: Vec<Size> = vec![Size::AUTO];
    BackgroundRepeat "background-repeat" background_repeat: Vec<(Repeat, Repeat)> = Vec::new();
    BackgroundColor "background-color" background_color: Rgba = Rgba::default();
    BackgroundBlend "background-blend-mode" background_blend: Vec<BlendMode> = Vec::new();
    MaskImage "mask-image" mask_image: Vec<Picture> = Vec::new();
    MaskPositionX "-webkit-mask-position-x" mask_x: Vec<Len> = vec![Len::ZERO];
    MaskPositionY "-webkit-mask-position-y" mask_y: Vec<Len> = vec![Len::ZERO];
    MaskSize "mask-size" mask_size: Vec<Size> = vec![Size::AUTO];
    MaskRepeat "mask-repeat" mask_repeat: Vec<(Repeat, Repeat)> = Vec::new();
    ClipPath "clip-path" clip_path: Outline = Outline::None;
    BorderRadius "border-radius" border_radius: Corners = Corners::default();
    BoxShadow "box-shadow" box_shadow: Vec<Cast> = Vec::new();
    Filter "filter" filter: Vec<Filter> = Vec::new();
    Blend "mix-blend-mode" blend: BlendMode = BlendMode::SourceOver;
    Isolated "isolation" isolated: bool = false;
    Transform "transform" transform: Vec<Transform> = Vec::new();
    TransformOrigin "transform-origin" transform_origin: [Len; 2] = [Len::HALF; 2];
    Opacity "opacity" opacity: f32 = 1.0;
    Visibility "visibility" visibility: Visible = Visible(true);
    AnimationName "animation-name" animation_name: Vec<String> = Vec::new();
    AnimationDuration "animation-duration" animation_duration: Vec<f32> = Vec::new();
    AnimationDelay "animation-delay" animation_delay: Vec<f32> = Vec::new();
    AnimationTiming "animation-timing-function" animation_timing: Vec<Timing> = Vec::new();
    AnimationCount "animation-iteration-count" animation_count: Vec<f32> = Vec::new();
    AnimationDirection "animation-direction" animation_direction: Vec<Direction> = Vec::new();
    AnimationFill "animation-fill-mode" animation_fill: Vec<Fill> = Vec::new();
    AnimationRunning "animation-play-state" animation_running: Vec<bool> = Vec::new();
}

impl Value {
    fn bounded(self) -> Value {
        use Value::*;
        let size = Len::positive;
        let sizes = |list: Vec<Size>| {
            let bounded = |s| match s {
                Size::Given(sides) => Size::Given(sides.map(|v| v.map(size))),
                s => s,
            };
            list.into_iter().map(bounded).collect()
        };
        match self {
            Opacity(v) => Opacity(v.clamp(0.0, 1.0)),
            Filter(list) => Filter(list.into_iter().map(value::Filter::bounded).collect()),
            BorderRadius(v) => BorderRadius(v.bounded()),
            BoxShadow(list) => BoxShadow(list.into_iter().map(Cast::bounded).collect()),
            ClipPath(Outline::Inset(sides, round)) => {
                ClipPath(Outline::Inset(sides, round.bounded()))
            }
            FontSize(v) => FontSize(v.max(0.0)),
            Width(v) => Width(v.map(size)),
            Height(v) => Height(v.map(size)),
            MinWidth(v) => MinWidth(size(v)),
            BackgroundSize(list) => BackgroundSize(sizes(list)),
            MaskSize(list) => MaskSize(sizes(list)),
            PaddingTop(v) => PaddingTop(size(v)),
            PaddingRight(v) => PaddingRight(size(v)),
            PaddingBottom(v) => PaddingBottom(size(v)),
            PaddingLeft(v) => PaddingLeft(size(v)),
            v => v,
        }
    }
}

impl Prop {
    /// Whether this names a property or shorthand this crate reads.
    pub fn known(name: &str) -> bool {
        Prop::all_named(name).is_some()
    }

    /// The properties a name or shorthand sets.
    pub fn all_named(name: &str) -> Option<Vec<Prop>> {
        use Prop::*;
        Some(match name {
            "margin" => vec![MarginTop, MarginRight, MarginBottom, MarginLeft],
            "padding" => vec![PaddingTop, PaddingRight, PaddingBottom, PaddingLeft],
            "background-position" => vec![BackgroundPositionX, BackgroundPositionY],
            "mask-position" => vec![MaskPositionX, MaskPositionY],
            "background" => vec![
                BackgroundImage,
                BackgroundPositionX,
                BackgroundPositionY,
                BackgroundSize,
                BackgroundRepeat,
                BackgroundColor,
            ],
            "animation" => vec![
                AnimationName,
                AnimationDuration,
                AnimationDelay,
                AnimationTiming,
                AnimationCount,
                AnimationDirection,
                AnimationFill,
                AnimationRunning,
            ],
            "-webkit-background-size" => vec![BackgroundSize],
            "-webkit-border-radius" => vec![BorderRadius],
            name => vec![Prop::named(name)?],
        })
    }

    /// Whether an element without it has its parent's.
    pub fn inherits(self) -> bool {
        use Prop::*;
        matches!(self, FontSize | LineHeight | Color | Visibility)
    }

    /// Whether a change of this only moves or fades what is already drawn.
    pub fn moves(self) -> bool {
        use Prop::*;
        matches!(
            self,
            Top | Right | Bottom | Left | Transform | TransformOrigin | Opacity | Visibility
        )
    }
}

/// A style's list entry `i`, which repeats a list shorter than another.
pub fn nth<T: Clone>(list: &[T], i: usize) -> Option<T> {
    list.iter().cycle().nth(i % list.len().max(1)).cloned()
}

/// An animation with what it animates.
#[derive(Clone, Debug)]
pub struct Animation {
    pub duration: f32,
    pub delay: f32,
    pub count: f32,
    pub direction: Direction,
    pub fill: Fill,
    pub running: bool,
    pub tracks: Vec<Track>,
}

/// One property's keyframes, from 0 to 1: where each is, the timing towards
/// the next, and the value, which is the element's own where none is given.
#[derive(Clone, Debug)]
pub struct Track {
    pub prop: Prop,
    pub stops: Vec<(f32, Timing, Option<Value>)>,
}

/// An element's or pseudo-element's style with its animations.
#[derive(Clone, Debug, Default)]
pub struct Computed {
    pub style: Style,
    pub animations: Vec<Animation>,
    pub vars: Vars,
}

type Weight = (bool, Specificity, usize);

/// Style sheets, and which of an emote's elements each rule's selectors find.
pub struct Sheets<'a>(Vec<(&'a Sheet, Vec<Vec<u64>>)>);

impl<'a> Sheets<'a> {
    pub fn new(sheets: impl IntoIterator<Item = &'a Sheet>, family: &Family) -> Sheets<'a> {
        let find = |rule: &Rule| rule.selectors.iter().map(|s| s.find(family)).collect();
        let sheets = sheets.into_iter();
        Sheets(
            sheets
                .map(|s| (s, s.rules.iter().map(find).collect()))
                .collect(),
        )
    }
}

/// The style of the emote's `depth`th element's `part`, given its parent's.
/// `vars` are the emote's own variables.
pub fn compute(
    sheets: &Sheets<'_>,
    depth: usize,
    part: Part,
    parent: Option<&Computed>,
    own: &[(Specificity, Vec<Decl>)],
) -> Computed {
    let mut found: Vec<(Weight, &Decl, usize)> = Vec::new();
    let mut order = 0;
    for (specificity, decls) in own {
        for decl in decls {
            found.push(((decl.important, *specificity, order), decl, usize::MAX));
            order += 1;
        }
    }
    for (i, (sheet, found_by)) in sheets.0.iter().enumerate() {
        for (rule, found_by) in sheet.rules.iter().zip(found_by) {
            let hit = rule
                .selectors
                .iter()
                .zip(found_by)
                .filter(|(s, found)| s.part == part && **found >> depth & 1 == 1)
                .map(|(s, _)| s.specificity)
                .max();
            let Some(specificity) = hit else { continue };
            for decl in rule.decls.iter() {
                found.push(((decl.important, specificity, order), decl, i));
                order += 1;
            }
        }
    }
    found.sort_by_key(|(weight, ..)| *weight);

    let mut vars = parent.map(|p| p.vars.clone()).unwrap_or_default();
    let mut raw: Vars = found
        .iter()
        .filter_map(|(_, decl, _)| match &decl.body {
            Body::Custom(name, toks) => Some((name.clone(), toks.clone())),
            _ => None,
        })
        .collect();
    raw.retain(|name, toks| match value::wide(toks) {
        Some("initial") => {
            vars.remove(name);
            false
        }
        // Variables inherit.
        Some(_) => false,
        None => true,
    });
    let mut visible = vars.clone();
    visible.extend(raw.iter().map(|(k, v)| (k.clone(), v.clone())));
    for (name, toks) in &raw {
        match value::substitute(toks, &visible) {
            Some(toks) => vars.insert(name.clone(), toks.into()),
            None => vars.remove(name),
        };
    }

    let mut style = Style::default();
    if let Some(Computed { style: p, .. }) = parent {
        style.font_size = p.font_size;
        style.line_height = p.line_height;
        style.color = p.color;
        style.visibility = p.visibility;
    }
    // The sheet that set each animation name, whose keyframes it names.
    let mut named_by = usize::MAX;
    for (_, decl, sheet) in &found {
        for body in resolve(decl, &vars) {
            if let Some(value) = settle(body, parent) {
                if value.prop() == Prop::AnimationName {
                    named_by = *sheet;
                }
                style.set(value);
            }
        }
    }

    let frames = |name: &String| {
        sheets
            .0
            .get(named_by)
            .and_then(|(s, _)| s.keyframes.get(name))
    };
    let animations = style
        .animation_name
        .iter()
        .enumerate()
        .filter_map(|(i, name)| {
            let timing = nth(&style.animation_timing, i).unwrap_or(Timing::EASE);
            Some(Animation {
                tracks: tracks(frames(name)?, timing, &vars, parent),
                duration: nth(&style.animation_duration, i).unwrap_or(0.0),
                delay: nth(&style.animation_delay, i).unwrap_or(0.0),
                count: nth(&style.animation_count, i).unwrap_or(1.0),
                direction: nth(&style.animation_direction, i).unwrap_or(Direction {
                    reverse: false,
                    alternate: false,
                }),
                fill: nth(&style.animation_fill, i).unwrap_or(Fill {
                    before: false,
                    after: false,
                }),
                running: nth(&style.animation_running, i).unwrap_or(true),
            })
        })
        .collect();
    Computed {
        style,
        animations,
        vars,
    }
}

fn resolve(decl: &Decl, vars: &Vars) -> Vec<Body> {
    match &decl.body {
        Body::Deferred(name, toks) => value::substitute(toks, vars)
            .and_then(|toks| value::bodies_of(name, &toks))
            .unwrap_or_default(),
        Body::Custom(..) => Vec::new(),
        body => vec![body.clone()],
    }
}

/// What a declaration sets on a child of `parent`.
fn settle(body: Body, parent: Option<&Computed>) -> Option<Value> {
    match body {
        Body::Set(value) => Some(value),
        Body::Inherit(prop) => {
            Some(parent.map_or_else(|| Style::default().get(prop), |p| p.style.get(prop)))
        }
        Body::Initial(prop) => Some(Style::default().get(prop)),
        Body::Custom(..) | Body::Deferred(..) => None,
    }
}

fn tracks(
    frames: &[Keyframe],
    timing: Timing,
    vars: &Vars,
    parent: Option<&Computed>,
) -> Vec<Track> {
    let mut out: Vec<Track> = Vec::new();
    for frame in frames {
        let values: Vec<Value> = frame
            .decls
            .iter()
            .flat_map(|d| resolve(d, vars))
            .filter_map(|b| settle(b, parent))
            .collect();
        let own = values.iter().rev().find_map(|v| match v {
            Value::AnimationTiming(t) => t.first().copied(),
            _ => None,
        });
        for value in values {
            let prop = value.prop();
            if matches!(value, Value::AnimationTiming(_)) {
                continue;
            }
            let at = match out.iter().position(|t| t.prop == prop) {
                Some(at) => at,
                None => {
                    out.push(Track {
                        prop,
                        stops: Vec::new(),
                    });
                    out.len() - 1
                }
            };
            let Some(track) = out.get_mut(at) else {
                continue;
            };
            // A later keyframe at the same place wins.
            track.stops.retain(|(p, ..)| *p != frame.at);
            track
                .stops
                .push((frame.at, own.unwrap_or(timing), Some(value)));
        }
    }
    for track in &mut out {
        if track.stops.first().is_none_or(|(at, ..)| *at > 0.0) {
            track.stops.insert(0, (0.0, timing, None));
        }
        if track.stops.last().is_none_or(|(at, ..)| *at < 1.0) {
            track.stops.push((1.0, timing, None));
        }
    }
    out
}

/// A value's tokens as a variable's declaration.
pub fn custom(name: &str, toks: Vec<Tok>) -> Decl {
    Decl {
        important: false,
        body: Body::Custom(Arc::from(name), toks.into()),
    }
}
