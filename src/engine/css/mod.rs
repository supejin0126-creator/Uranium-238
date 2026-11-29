mod calc;
mod colors;
mod effects;
pub(crate) mod ext_parse;
pub mod font_face;
mod media;
pub mod motion;
pub mod motion_parse;
mod parser;
mod properties;
mod properties_box;
mod selector_parse;
mod values;

#[cfg(test)]
mod tests;

pub use calc::{CalcId, CalcLength};
pub use colors::parse_color;
pub use crate::engine::real_web::extract_css_imports;
pub use effects::{
    BoxShadow, BoxShadowSpec, GridAutoRepeat, GridPlacement, GridTemplate, GridTrack,
    GridTrackBound, LinearGradient,
};
pub use font_face::{normalize_font_family_key, FontFaceRule, FontSource};
pub use media::{MediaBranch, MediaQuery, MediaTerm};
pub use motion::{
    AnimationDirection, AnimationFillMode, AnimationPlayState, AnimationSpec, KeyframeStop,
    KeyframesRule, StepPosition, TimingFunction, TransformOp, TransformOrigin, TransitionProperty,
    TransitionSpec,
};
pub use parser::{parse_inline_declarations, parse_stylesheet};
pub use properties::expand_property_resolved;
pub use selector_parse::parse_selector_list;
pub(crate) use values::{contains_ci, starts_with_ci, strip_suffix_ci};
pub use values::{parse_length, parse_length_or_auto, resolve_css_vars, resolve_css_vars_fast};

use std::sync::Arc;

use crate::engine::Color;

/// Selector specificity `(id, class/attr/pseudo, tag)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Specificity {
    pub ids: u16,
    pub classes: u16,
    pub tags: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrOp {
    Exists,
    Equals,
    WordMatch,
    DashMatch,
    Prefix,
    Suffix,
    Contains,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrSelector {
    pub name: String,
    pub op: AttrOp,
    pub value: String,
    pub case_insensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PseudoClass {
    Root,
    FirstChild,
    LastChild,
    NthChild(i32, i32), // an + b
    Link,
    Hover,
    Focus,
    Checked,
    Is(Vec<Selector>),
    Where(Vec<Selector>),
    Not(Vec<Selector>),
    NeverMatch, // :active, :visited, ::before, ::after, etc.
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompoundSelector {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<AttrSelector>,
    pub pseudos: Vec<PseudoClass>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    /// Sequence of `(combinator_from_previous, compound)` from left to right.
    /// First element always has `None`.
    pub segments: Vec<(Option<Combinator>, CompoundSelector)>,
    pub specificity: Specificity,
}

impl Selector {
    pub fn subject(&self) -> Option<&CompoundSelector> {
        self.segments.last().map(|(_, c)| c)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Px(f32),
    Percent(f32),
    Em(f32),
    Rem(f32),
    Vw(f32),
    Vh(f32),
    Calc(CalcId),
}

impl Length {
    #[inline]
    pub const fn zero() -> Self {
        Self::Px(0.0)
    }

    #[inline]
    pub fn calc(c: CalcLength) -> Self {
        Self::Calc(CalcLength::intern(c))
    }

    #[inline]
    pub fn resolve_calc(self, pct_base: f32, vw: f32, vh: f32) -> Option<f32> {
        match self {
            Self::Calc(id) => Some(CalcLength::get(id).eval(pct_base, vw, vh)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LengthOrAuto {
    Length(Length),
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    TableRowGroup,
    TableRow,
    TableCell,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWrap {
    Nowrap,
    Wrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    Center,
    FlexEnd,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    Center,
    FlexEnd,
    Baseline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Stretch,
    FlexStart,
    Center,
    FlexEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDecoration {
    None,
    Underline,
    LineThrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Scroll,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListStyleType {
    None,
    Disc,
    Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZIndex {
    Auto,
    Value(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Auto,
    Default,
    Pointer,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatMode {
    None,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearMode {
    None,
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Property {
    CustomVar { name: String, value: String },
    DeferredVar { prop: String, raw_val: String },
    Display(Display),
    BoxSizing(BoxSizing),
    Position(Position),
    ZIndex(ZIndex),
    Cursor(Cursor),
    Top(LengthOrAuto),
    Right(LengthOrAuto),
    Bottom(LengthOrAuto),
    Left(LengthOrAuto),
    Width(LengthOrAuto),
    Height(LengthOrAuto),
    MinWidth(Length),
    MaxWidth(Option<Length>),
    MinHeight(Length),
    MaxHeight(Option<Length>),
    MarginTop(LengthOrAuto),
    MarginRight(LengthOrAuto),
    MarginBottom(LengthOrAuto),
    MarginLeft(LengthOrAuto),
    PaddingTop(Length),
    PaddingRight(Length),
    PaddingBottom(Length),
    PaddingLeft(Length),
    BorderTopWidth(Length),
    BorderRightWidth(Length),
    BorderBottomWidth(Length),
    BorderLeftWidth(Length),
    BorderColor(Color),
    BorderRadius(Length),
    BackgroundColor(Color),
    BackgroundImage(Option<LinearGradient>),
    BoxShadow(Option<BoxShadowSpec>),
    GridTemplateColumns(GridTemplate),
    GridTemplateRows(GridTemplate),
    GridColumn(GridPlacement),
    GridRow(GridPlacement),
    Color(Color),
    Opacity(f32),
    FontSize(Length),
    FontWeightBold(bool),
    FontStyleItalic(bool),
    FontFamily(Option<Arc<str>>),
    LineHeightSpec(LineHeightValue),
    TextAlign(TextAlign),
    TextDecoration(TextDecoration),
    TextOverflow(TextOverflow),
    TextTransform(TextTransform),
    ClipEmpty(bool),
    DeferredMath {
        slot: ext_parse::StyleMathSlot,
        expr: ext_parse::MathLenExpr,
    },
    WhiteSpace(WhiteSpace),
    Overflow(Overflow),
    Float(FloatMode),
    Clear(ClearMode),
    Visibility(Visibility),
    ListStyleType(ListStyleType),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    JustifyContent(JustifyContent),
    AlignItems(AlignItems),
    AlignSelf(AlignSelf),
    FlexGrow(f32),
    FlexShrink(f32),
    FlexBasis(LengthOrAuto),
    RowGap(Length),
    ColumnGap(Length),
    Transform(Vec<TransformOp>),
    TransformOrigin(TransformOrigin),
    Transition(Vec<TransitionSpec>),
    TransitionProperty(Vec<TransitionProperty>),
    TransitionDuration(Vec<f32>),
    TransitionTimingFunction(Vec<TimingFunction>),
    TransitionDelay(Vec<f32>),
    Animation(Vec<AnimationSpec>),
    AnimationName(Vec<String>),
    AnimationDuration(Vec<f32>),
    AnimationTimingFunction(Vec<TimingFunction>),
    AnimationDelay(Vec<f32>),
    AnimationIterationCount(Vec<Option<f32>>),
    AnimationDirection(Vec<AnimationDirection>),
    AnimationFillMode(Vec<AnimationFillMode>),
    AnimationPlayState(Vec<AnimationPlayState>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeightValue {
    Normal,
    Multiplier(f32),
    Length(Length),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub property: Property,
    pub important: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    pub source_order: usize,
    pub media_chain: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    pub media_queries: Vec<MediaQuery>,
    pub keyframes: Vec<KeyframesRule>,
    pub font_faces: Vec<FontFaceRule>,
    pub has_hover: bool,
    pub has_focus: bool,
    pub has_motion_or_sticky: bool,
    pub hover_segments: Vec<(usize, usize, usize)>,
}

impl Stylesheet {
    #[inline]
    pub fn has_media_queries(&self) -> bool {
        !self.media_queries.is_empty()
    }

    #[inline]
    pub fn has_hover_rules(&self) -> bool {
        self.has_hover
    }

    #[inline]
    pub fn has_focus_rules(&self) -> bool {
        self.has_focus
    }

    #[inline]
    pub fn media_matches(&self, media_chain: &[usize], vw: f32, vh: f32) -> bool {
        for &idx in media_chain {
            if let Some(mq) = self.media_queries.get(idx) {
                if !mq.matches(vw, vh) {
                    return false;
                }
            }
        }
        true
    }
}
