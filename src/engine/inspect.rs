use crate::engine::arena::NodeId;
use crate::engine::css::{
    AlignItems, BoxShadowSpec, BoxSizing, CalcLength, Display, FlexDirection, GridAutoRepeat,
    GridPlacement, GridTemplate, GridTrack, GridTrackBound, JustifyContent, Length, LengthOrAuto,
    LinearGradient, Overflow, Position, TextAlign, TextOverflow, Visibility, ZIndex,
};
use crate::engine::dom::{DomTree, ElementData, NodeKind};
use crate::engine::layout::{
    find_node_box_with_scroll, hit_test_raw_element_viewport_with_motion, EdgeOffsets,
    StickyViewport,
};
use crate::engine::style::ComputedStyle;
use crate::engine::{Color, DomInspectNode, NodeInspection, PageDocument, Rect};

/// Maximum number of DOM element nodes returned by [`PageDocument::inspect_dom_tree`]
/// so large pages (~100k nodes) never stall the DevTools UI.
pub(crate) const MAX_INSPECT_DOM_NODES: usize = 500;
const MAX_LABEL_TEXT_CHARS: usize = 24;

pub(crate) fn inspect_node_id_at(
    doc: &PageDocument,
    vp_x: f32,
    vp_y: f32,
    page_scroll_y: f32,
) -> Option<usize> {
    let vp = StickyViewport {
        scroll_y: page_scroll_y,
        viewport_w: doc.viewport_width,
        viewport_h: doc.viewport_height,
    };
    hit_test_raw_element_viewport_with_motion(
        &doc.dom,
        &doc.styles,
        &doc.layout_root,
        vp_x,
        vp_y,
        vp,
        &doc.scroll_offsets,
        doc.motion_overrides(),
    )
    .map(|id| id.0)
}

/// Iterative pre-order DFS snapshot of DOM elements capped at [`MAX_INSPECT_DOM_NODES`].
pub(crate) fn inspect_dom_tree(dom: &DomTree) -> Vec<DomInspectNode> {
    let mut out = Vec::with_capacity(MAX_INSPECT_DOM_NODES.min(dom.node_count()));
    let mut stack: Vec<(NodeId, usize)> = Vec::with_capacity(64);
    let mut child_buf: Vec<NodeId> = Vec::with_capacity(64);

    if let Some(html_id) = dom.find_first_tag(dom.root, "html") {
        stack.push((html_id, 0));
    } else {
        push_element_children(
            dom,
            dom.root,
            0,
            MAX_INSPECT_DOM_NODES,
            &mut child_buf,
            &mut stack,
        );
    }

    while let Some((nid, depth)) = stack.pop() {
        if out.len() >= MAX_INSPECT_DOM_NODES {
            break;
        }
        let Some(el) = dom.node(nid).as_element() else {
            continue;
        };
        out.push(DomInspectNode {
            node_id: nid.0,
            depth,
            label: format_element_label(dom, nid, el),
        });
        let remaining = MAX_INSPECT_DOM_NODES - out.len();
        if remaining > 0 {
            push_element_children(dom, nid, depth + 1, remaining, &mut child_buf, &mut stack);
        }
    }
    out
}

pub(crate) fn inspect_node(doc: &PageDocument, node_id: usize) -> Option<NodeInspection> {
    if node_id >= doc.dom.node_count() {
        return None;
    }
    let nid = NodeId(node_id);
    let (tag, id, classes) = match &doc.dom.node(nid).kind {
        NodeKind::Element(el) => (el.tag.clone(), el.id.clone(), el.classes.clone()),
        NodeKind::Text(_) => ("#text".to_owned(), None, Vec::new()),
        NodeKind::Document | NodeKind::Comment(_) => return None,
    };

    let (has_box, rect, content_rect, margin, padding, border) = if let Some(info) =
        find_node_box_with_scroll(
            &doc.dom,
            &doc.styles,
            &doc.layout_root,
            nid,
            &doc.scroll_offsets,
        ) {
        (
            true,
            info.rect,
            info.content_rect,
            edge_array(info.margin),
            edge_array(info.padding),
            edge_array(info.border),
        )
    } else {
        (
            false,
            Rect::default(),
            Rect::default(),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
        )
    };

    let computed_styles = format_computed_styles(
        &doc.styles[node_id],
        has_box,
        rect,
        content_rect,
        margin,
        padding,
        border,
    );

    Some(NodeInspection {
        node_id,
        tag,
        id,
        classes,
        rect,
        content_rect,
        margin,
        padding,
        border,
        computed_styles,
    })
}

fn push_element_children(
    dom: &DomTree,
    parent: NodeId,
    child_depth: usize,
    limit: usize,
    buf: &mut Vec<NodeId>,
    stack: &mut Vec<(NodeId, usize)>,
) {
    buf.clear();
    let mut cur = dom.node(parent).first_child;
    while let Some(cid) = cur {
        if matches!(dom.node(cid).kind, NodeKind::Element(_)) {
            buf.push(cid);
            if buf.len() >= limit {
                break;
            }
        }
        cur = dom.node(cid).next_sibling;
    }
    for &cid in buf.iter().rev() {
        stack.push((cid, child_depth));
    }
}

fn format_element_label(dom: &DomTree, nid: NodeId, el: &ElementData) -> String {
    let mut label = String::with_capacity(el.tag.len() + 24);
    label.push('<');
    label.push_str(&el.tag);
    if let Some(ref id) = el.id {
        if !id.is_empty() {
            label.push('#');
            label.push_str(id);
        }
    }
    for cls in el.classes.iter().take(3) {
        if !cls.is_empty() {
            label.push('.');
            label.push_str(cls);
        }
    }
    label.push('>');

    // Show a compact text preview only for leaf elements with a single inline text node.
    let mut has_child_elem = false;
    let mut snippet = String::new();
    let mut truncated = false;
    let mut cid = dom.node(nid).first_child;
    while let Some(cur) = cid {
        match &dom.node(cur).kind {
            NodeKind::Element(_) => {
                has_child_elem = true;
                break;
            }
            NodeKind::Text(t) => {
                for word in t.split_whitespace() {
                    if !snippet.is_empty() {
                        if snippet.chars().count() + 1 > MAX_LABEL_TEXT_CHARS {
                            truncated = true;
                            break;
                        }
                        snippet.push(' ');
                    }
                    for ch in word.chars() {
                        if snippet.chars().count() >= MAX_LABEL_TEXT_CHARS {
                            truncated = true;
                            break;
                        }
                        snippet.push(ch);
                    }
                    if truncated {
                        break;
                    }
                }
            }
            NodeKind::Document | NodeKind::Comment(_) => {}
        }
        if truncated {
            break;
        }
        cid = dom.node(cur).next_sibling;
    }

    if !has_child_elem && !snippet.is_empty() {
        label.push(' ');
        label.push_str(&snippet);
        if truncated {
            label.push_str("...");
        }
    }
    label
}

#[inline]
fn edge_array(e: EdgeOffsets) -> [f32; 4] {
    [e.top, e.right, e.bottom, e.left]
}

fn format_computed_styles(
    st: &ComputedStyle,
    has_box: bool,
    rect: Rect,
    content_rect: Rect,
    margin: [f32; 4],
    padding: [f32; 4],
    border: [f32; 4],
) -> Vec<(String, String)> {
    let display_str = match st.display {
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Table => "table",
        Display::TableRowGroup => "table-row-group",
        Display::TableRow => "table-row",
        Display::TableCell => "table-cell",
        Display::None => "none",
    };
    let pos_str = match st.position {
        Position::Static => "static",
        Position::Relative => "relative",
        Position::Absolute => "absolute",
        Position::Fixed => "fixed",
        Position::Sticky => "sticky",
    };
    let z_str = match st.z_index {
        ZIndex::Auto => "auto".to_owned(),
        ZIndex::Value(v) => v.to_string(),
    };
    let width_val = if has_box {
        let w = if st.box_sizing == BoxSizing::BorderBox {
            rect.width
        } else {
            content_rect.width
        };
        fmt_px(w)
    } else {
        fmt_length_or_auto(st.width)
    };
    let height_val = if has_box {
        let h = if st.box_sizing == BoxSizing::BorderBox {
            rect.height
        } else {
            content_rect.height
        };
        fmt_px(h)
    } else {
        fmt_length_or_auto(st.height)
    };
    let overflow_str = match st.overflow {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    };
    let align_str = match st.text_align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
        TextAlign::Justify => "justify",
    };
    let vis_str = match st.visibility {
        Visibility::Visible => "visible",
        Visibility::Hidden => "hidden",
    };

    let mut out = vec![
        ("display".into(), display_str.into()),
        ("position".into(), pos_str.into()),
        ("z-index".into(), z_str),
        ("width".into(), width_val),
        ("height".into(), height_val),
        ("margin".into(), fmt_edges(margin)),
        ("padding".into(), fmt_edges(padding)),
        ("border-width".into(), fmt_edges(border)),
        ("border-color".into(), fmt_color(st.border_color)),
        ("border-radius".into(), fmt_length(st.border_radius)),
        ("color".into(), fmt_color(st.color)),
        ("background-color".into(), fmt_color(st.background_color)),
    ];

    if let Some(lg) = st.background_image.as_deref() {
        out.push(("background-image".into(), fmt_linear_gradient(lg)));
    }
    if let Some(sh) = st.box_shadow.as_deref() {
        out.push(("box-shadow".into(), fmt_box_shadow(sh, st.color)));
    }

    out.push(("font-size".into(), fmt_px(st.font_size)));
    out.push((
        "font-weight".into(),
        if st.bold { "bold" } else { "normal" }.into(),
    ));
    out.push((
        "font-style".into(),
        if st.italic { "italic" } else { "normal" }.into(),
    ));
    out.push(("line-height".into(), fmt_px(st.line_height_px)));
    out.push(("text-align".into(), align_str.into()));
    out.push((
        "text-overflow".into(),
        if st.text_overflow == TextOverflow::Ellipsis {
            "ellipsis"
        } else {
            "clip"
        }
        .into(),
    ));
    out.push(("overflow".into(), overflow_str.into()));
    out.push(("visibility".into(), vis_str.into()));
    out.push(("opacity".into(), fmt_num(st.effective_opacity)));

    if matches!(
        st.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    ) {
        out.push((
            "gap".into(),
            format!("{} {}", fmt_length(st.row_gap), fmt_length(st.column_gap)),
        ));
    }

    if matches!(st.display, Display::Flex | Display::InlineFlex) {
        let dir = match st.flex_direction {
            FlexDirection::Row => "row",
            FlexDirection::RowReverse => "row-reverse",
            FlexDirection::Column => "column",
            FlexDirection::ColumnReverse => "column-reverse",
        };
        let jc = match st.justify_content {
            JustifyContent::FlexStart => "flex-start",
            JustifyContent::Center => "center",
            JustifyContent::FlexEnd => "flex-end",
            JustifyContent::SpaceBetween => "space-between",
            JustifyContent::SpaceAround => "space-around",
            JustifyContent::SpaceEvenly => "space-evenly",
        };
        let ai = match st.align_items {
            AlignItems::Stretch => "stretch",
            AlignItems::FlexStart => "flex-start",
            AlignItems::Center => "center",
            AlignItems::FlexEnd => "flex-end",
            AlignItems::Baseline => "baseline",
        };
        out.push(("flex-direction".into(), dir.into()));
        out.push(("justify-content".into(), jc.into()));
        out.push(("align-items".into(), ai.into()));
    }

    if let Some(gt) = st.grid_template_columns.as_deref() {
        out.push(("grid-template-columns".into(), fmt_grid_template(gt)));
    }
    if st.grid_column != GridPlacement::default() {
        out.push(("grid-column".into(), fmt_grid_placement(st.grid_column)));
    }
    if st.grid_row != GridPlacement::default() {
        out.push(("grid-row".into(), fmt_grid_placement(st.grid_row)));
    }

    out
}

#[inline]
fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{:.1}", v)
    }
}

#[inline]
fn fmt_px(v: f32) -> String {
    format!("{}px", fmt_num(v))
}

#[inline]
fn fmt_edges(e: [f32; 4]) -> String {
    format!(
        "{} {} {} {}",
        fmt_px(e[0]),
        fmt_px(e[1]),
        fmt_px(e[2]),
        fmt_px(e[3])
    )
}

#[inline]
fn fmt_color(c: Color) -> String {
    if c.a == 255 {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    } else {
        format!(
            "rgba({}, {}, {}, {:.2})",
            c.r,
            c.g,
            c.b,
            c.a as f32 / 255.0
        )
    }
}

fn fmt_length(l: Length) -> String {
    match l {
        Length::Px(v) => fmt_px(v),
        Length::Percent(v) => format!("{}%", fmt_num(v)),
        Length::Em(v) => format!("{}em", fmt_num(v)),
        Length::Rem(v) => format!("{}rem", fmt_num(v)),
        Length::Vw(v) => format!("{}vw", fmt_num(v)),
        Length::Vh(v) => format!("{}vh", fmt_num(v)),
        Length::Calc(id) => fmt_calc(CalcLength::get(id)),
    }
}

fn fmt_calc(c: CalcLength) -> String {
    let mut parts = Vec::new();
    let units = [
        (c.px, "px"),
        (c.percent, "%"),
        (c.em, "em"),
        (c.rem, "rem"),
        (c.vw, "vw"),
        (c.vh, "vh"),
    ];
    for (v, suffix) in units {
        if v.abs() > f32::EPSILON {
            parts.push(format!("{}{}", fmt_num(v), suffix));
        }
    }
    if parts.is_empty() {
        "calc(0px)".to_owned()
    } else {
        format!("calc({})", parts.join(" + "))
    }
}

#[inline]
fn fmt_length_or_auto(l: LengthOrAuto) -> String {
    match l {
        LengthOrAuto::Auto => "auto".to_owned(),
        LengthOrAuto::Length(len) => fmt_length(len),
    }
}

#[inline]
fn fmt_linear_gradient(lg: &LinearGradient) -> String {
    format!(
        "linear-gradient({}deg, {}, {})",
        fmt_num(lg.angle_deg),
        fmt_color(lg.start_color),
        fmt_color(lg.end_color)
    )
}

#[inline]
fn fmt_box_shadow(sh: &BoxShadowSpec, current_color: Color) -> String {
    format!(
        "{} {} {} {} {}",
        fmt_px(sh.offset_x),
        fmt_px(sh.offset_y),
        fmt_px(sh.blur_radius),
        fmt_px(sh.spread_radius),
        fmt_color(sh.color.unwrap_or(current_color))
    )
}

fn fmt_grid_track(tr: &GridTrack) -> String {
    match tr {
        GridTrack::Length(l) => fmt_length(*l),
        GridTrack::Fr(w) => format!("{}fr", fmt_num(*w)),
        GridTrack::Auto => "auto".to_owned(),
        GridTrack::MinMax(a, b) => format!("minmax({}, {})", fmt_track_bound(*a), fmt_track_bound(*b)),
    }
}

fn fmt_track_bound(b: GridTrackBound) -> String {
    match b {
        GridTrackBound::Length(l) => fmt_length(l),
        GridTrackBound::Fr(w) => format!("{}fr", fmt_num(w)),
        GridTrackBound::MinContent => "min-content".to_owned(),
        GridTrackBound::MaxContent => "max-content".to_owned(),
        GridTrackBound::Auto => "auto".to_owned(),
    }
}

fn fmt_grid_template(gt: &GridTemplate) -> String {
    if let Some(ref rep) = gt.auto_repeat {
        match rep {
            GridAutoRepeat::None => {}
            GridAutoRepeat::AutoFill(tracks) => {
                let inner: Vec<String> = tracks.iter().map(fmt_grid_track).collect();
                return format!("repeat(auto-fill, {})", inner.join(" "));
            }
            GridAutoRepeat::AutoFit(tracks) => {
                let inner: Vec<String> = tracks.iter().map(fmt_grid_track).collect();
                return format!("repeat(auto-fit, {})", inner.join(" "));
            }
        }
    }
    let cols: Vec<String> = gt.tracks.iter().map(fmt_grid_track).collect();
    if cols.is_empty() {
        "none".to_owned()
    } else {
        cols.join(" ")
    }
}

fn fmt_grid_placement(gp: GridPlacement) -> String {
    match (gp.start, gp.end, gp.span) {
        (Some(s), Some(e), _) => format!("{} / {}", s, e),
        (Some(s), None, Some(sp)) => format!("{} / span {}", s, sp),
        (Some(s), None, None) => s.to_string(),
        (None, Some(e), Some(sp)) => format!("span {} / {}", sp, e),
        (None, Some(e), None) => format!("auto / {}", e),
        (None, None, Some(sp)) => format!("span {}", sp),
        (None, None, None) => "auto".to_owned(),
    }
}
