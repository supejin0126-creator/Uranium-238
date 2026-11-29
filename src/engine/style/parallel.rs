use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::apply::{layout_affecting_props_equal, propagate_body_background};
use super::rule_index::{IndexedSelector, RuleIndex};
use super::{
    resolve_single_node_cached, resolve_single_node_style, ComputedStyle, StyleContext,
    StyleScratch,
};
use crate::engine::arena::NodeId;
use crate::engine::css::Stylesheet;
use crate::engine::dom::{DomTree, NodeKind};

/// Minimum DOM node count before spawning worker threads for parallel style resolution.
pub(super) const PARALLEL_STYLE_THRESHOLD: usize = 1024;

#[derive(Debug, Clone, Default)]
pub(crate) struct IncrementalStyleOutcome {
    pub any_changed: bool,
    pub layout_changed: bool,
    pub changed_motion: Vec<(NodeId, ComputedStyle)>,
}

#[derive(Clone)]
struct FrontierTask {
    node_id: NodeId,
    elem_index: usize,
    parent_style: ComputedStyle,
    parent_key: u64,
    parent_inline_op: f32,
    root_font_size: f32,
}

/// Computes 1-based element sibling indices for every DOM node in a single iterative `O(N)` pass.
pub(crate) fn compute_elem_indices(dom: &DomTree) -> Vec<u32> {
    let mut indices = vec![0u32; dom.node_count()];
    if dom.node_count() == 0 {
        return indices;
    }
    let mut stack = Vec::with_capacity(64);
    stack.push((dom.root, 1u32));
    while let Some((nid, idx)) = stack.pop() {
        indices[nid.0] = idx;
        let start = stack.len();
        let mut child = dom.node(nid).first_child;
        let mut cidx = 0u32;
        while let Some(cid) = child {
            if matches!(dom.node(cid).kind, NodeKind::Element(_)) {
                cidx += 1;
                stack.push((cid, cidx));
            } else {
                stack.push((cid, 1));
            }
            child = dom.node(cid).next_sibling;
        }
        stack[start..].reverse();
    }
    indices
}

pub(super) fn resolve_styles_parallel(
    ctx: &StyleContext<'_>,
    index: &RuleIndex<'_>,
    workers: usize,
) -> (Vec<ComputedStyle>, bool) {
    let dom = ctx.dom;
    let node_count = dom.node_count();
    let elem_indices = if index.has_ancestor_nth_child {
        compute_elem_indices(dom)
    } else {
        Vec::new()
    };
    let elem_indices_ref: &[u32] = &elem_indices;
    let mut styles = Vec::with_capacity(node_count);
    let fill_step = node_count.div_ceil(workers.max(1));
    let mut filled = 0usize;
    while filled < node_count {
        filled = (filled + fill_step).min(node_count);
        styles.resize(filled, ComputedStyle::fresh_default());
    }
    let mut scratch = StyleScratch::new();
    let mut has_inline_motion = false;

    // Expand top-of-tree sequentially until we have enough independent subtrees to balance across threads.
    let target_frontier = (workers * 4).max(8);
    let (root_style, root_child_inline_op, root_fs, root_key) = resolve_single_node_cached(
        ctx, dom.root, 1, None, 1, 1.0, 16.0, index, elem_indices_ref, &mut scratch,
        &mut has_inline_motion,
    );
    let root_key = if root_key == 0 { 1 } else { root_key };
    styles[dom.root.0] = root_style.clone();

    let mut frontier: Vec<FrontierTask> = Vec::with_capacity(target_frontier * 2);
    push_children_to_frontier(
        dom, dom.root, &root_style, root_key, root_child_inline_op, root_fs, &mut frontier,
    );

    let mut expanded = 1usize;
    while !frontier.is_empty() && frontier.len() < target_frontier && expanded < 128 {
        let mut next_frontier = Vec::with_capacity(frontier.len() * 4);
        let mut any_expanded = false;
        for task in frontier {
            let (st, child_inl_op, next_root_fs, self_key) = resolve_single_node_cached(
                ctx, task.node_id, task.elem_index, Some(&task.parent_style), task.parent_key,
                task.parent_inline_op, task.root_font_size, index, elem_indices_ref, &mut scratch,
                &mut has_inline_motion,
            );
            styles[task.node_id.0] = st.clone();
            expanded += 1;
            if dom.node(task.node_id).first_child.is_some() {
                any_expanded = true;
                push_children_to_frontier(
                    dom, task.node_id, &st, self_key, child_inl_op, next_root_fs, &mut next_frontier,
                );
            }
        }
        frontier = next_frontier;
        if !any_expanded {
            break;
        }
    }

    if frontier.len() < 2 {
        for task in frontier {
            resolve_subtree_into_slice(
                ctx, task.node_id, task.elem_index, &task.parent_style, task.parent_key,
                task.parent_inline_op, task.root_font_size, index, elem_indices_ref,
                &mut scratch, &mut styles, &mut has_inline_motion,
            );
        }
        propagate_body_background(dom, &mut styles);
        return (styles, has_inline_motion);
    }

    // Sort frontier subtrees by arena NodeId and split `styles` into disjoint `&mut [ComputedStyle]`
    // slices via safe `split_at_mut`, eliminating temporary multi-hundred-MB buffers & scatter copies.
    frontier.sort_by_key(|t| t.node_id.0);
    let actual_workers = workers.min(frontier.len());
    let chunk_sz = frontier.len().div_ceil(actual_workers);

    let mut buckets: Vec<Vec<FrontierTask>> = Vec::with_capacity(actual_workers);
    let mut it = frontier.into_iter();
    for _ in 0..actual_workers {
        let bucket: Vec<FrontierTask> = it.by_ref().take(chunk_sz).collect();
        if !bucket.is_empty() {
            buckets.push(bucket);
        }
    }

    let mut boundaries: Vec<usize> = Vec::with_capacity(buckets.len() + 1);
    boundaries.push(0);
    for b in buckets.iter().skip(1) {
        boundaries.push(b[0].node_id.0.min(node_count));
    }
    boundaries.push(node_count);

    let mut rem_slice: &mut [ComputedStyle] = &mut styles[..];
    let mut work_items: Vec<(usize, &mut [ComputedStyle], Vec<FrontierTask>)> =
        Vec::with_capacity(buckets.len());
    for (i, bucket) in buckets.into_iter().enumerate() {
        let start = boundaries[i];
        let end = boundaries[i + 1].max(start);
        let (head, tail) = rem_slice.split_at_mut(end - start);
        rem_slice = tail;
        work_items.push((start, head, bucket));
    }

    let results: Vec<(Vec<(NodeId, ComputedStyle)>, bool)> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(work_items.len());
        for (slice_start, slice_mut, bucket) in work_items {
            handles.push(s.spawn(move || {
                let mut local_scratch = StyleScratch::new();
                let mut overflow = Vec::new();
                let mut local_has_inl_motion = false;
                let mut local_parent_cache: Option<(u64, ComputedStyle)> = None;
                let mut local_var_cache: Option<(usize, Arc<HashMap<String, String>>)> = None;
                for task in bucket {
                    let parent_ref = match &local_parent_cache {
                        Some((ck, cs)) if *ck == task.parent_key && task.parent_key != 0 => cs.clone(),
                        _ => {
                            let mut cloned = ComputedStyle(Arc::new((*task.parent_style.0).clone()));
                            if let Some(ref arc) = cloned.0.custom_vars {
                                let ptr = Arc::as_ptr(arc) as usize;
                                let local_arc = match &local_var_cache {
                                    Some((cached_ptr, cached_arc)) if *cached_ptr == ptr => {
                                        Arc::clone(cached_arc)
                                    }
                                    _ => {
                                        let fresh = Arc::new((**arc).clone());
                                        local_var_cache = Some((ptr, Arc::clone(&fresh)));
                                        fresh
                                    }
                                };
                                cloned.custom_vars = Some(local_arc);
                            }
                            if task.parent_key != 0 {
                                local_parent_cache = Some((task.parent_key, cloned.clone()));
                            }
                            cloned
                        }
                    };
                    resolve_subtree_into_window(
                        ctx,
                        task.node_id,
                        task.elem_index,
                        &parent_ref,
                        task.parent_key,
                        task.parent_inline_op,
                        task.root_font_size,
                        index,
                        elem_indices_ref,
                        &mut local_scratch,
                        slice_start,
                        slice_mut,
                        &mut overflow,
                        &mut local_has_inl_motion,
                    );
                }
                (overflow, local_has_inl_motion)
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("style worker thread panicked"))
            .collect()
    });

    for (chunk, worker_inl_motion) in results {
        has_inline_motion |= worker_inl_motion;
        for (nid, st) in chunk {
            styles[nid.0] = st;
        }
    }

    propagate_body_background(dom, &mut styles);
    (styles, has_inline_motion)
}

fn push_children_to_frontier(
    dom: &DomTree,
    parent: NodeId,
    parent_style: &ComputedStyle,
    parent_key: u64,
    child_inline_op: f32,
    root_fs: f32,
    out: &mut Vec<FrontierTask>,
) {
    let mut child = dom.node(parent).first_child;
    let mut elem_idx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(dom.node(cid).kind, NodeKind::Element(_)) {
            elem_idx += 1;
            elem_idx
        } else {
            1
        };
        out.push(FrontierTask {
            node_id: cid,
            elem_index: next_idx,
            parent_style: parent_style.clone(),
            parent_key,
            parent_inline_op: child_inline_op,
            root_font_size: root_fs,
        });
        child = dom.node(cid).next_sibling;
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_subtree_into_window<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: &ComputedStyle,
    parent_key: u64,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
    slice_start: usize,
    slice_mut: &mut [ComputedStyle],
    overflow: &mut Vec<(NodeId, ComputedStyle)>,
    has_inline_motion: &mut bool,
) {
    let (style, child_inline_op, next_root_fs, self_key) = resolve_single_node_cached(
        ctx, node_id, elem_index, Some(parent_style), parent_key, parent_inline_op,
        root_font_size, index, elem_indices, scratch, has_inline_motion,
    );
    let mut child = ctx.dom.node(node_id).first_child;
    let mut cidx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            cidx += 1;
            cidx
        } else {
            1
        };
        resolve_subtree_into_window(
            ctx, cid, next_idx, &style, self_key, child_inline_op, next_root_fs,
            index, elem_indices, scratch, slice_start, slice_mut, overflow, has_inline_motion,
        );
        child = ctx.dom.node(cid).next_sibling;
    }
    if node_id.0 >= slice_start && node_id.0 - slice_start < slice_mut.len() {
        slice_mut[node_id.0 - slice_start] = style;
    } else {
        overflow.push((node_id, style));
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_subtree_into_slice<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: &ComputedStyle,
    parent_key: u64,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
    styles: &mut [ComputedStyle],
    has_inline_motion: &mut bool,
) {
    let (style, child_inline_op, next_root_fs, self_key) = resolve_single_node_cached(
        ctx, node_id, elem_index, Some(parent_style), parent_key, parent_inline_op,
        root_font_size, index, elem_indices, scratch, has_inline_motion,
    );
    let mut child = ctx.dom.node(node_id).first_child;
    let mut cidx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            cidx += 1;
            cidx
        } else {
            1
        };
        resolve_subtree_into_slice(
            ctx, cid, next_idx, &style, self_key, child_inline_op, next_root_fs,
            index, elem_indices, scratch, styles, has_inline_motion,
        );
        child = ctx.dom.node(cid).next_sibling;
    }
    styles[node_id.0] = style;
}

/// Incrementally restyles only the specified `dirty_roots` subtrees in place,
/// reporting whether any style changed and whether any layout-affecting property changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_styles_incremental(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    viewport_width: f32,
    viewport_height: f32,
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    checked: &HashSet<NodeId>,
    dirty_roots: &[NodeId],
    styles: &mut [ComputedStyle],
) -> IncrementalStyleOutcome {
    if dirty_roots.is_empty() || styles.len() != dom.node_count() {
        return IncrementalStyleOutcome::default();
    }

    let index = RuleIndex::build_for_viewport(stylesheet, viewport_width, viewport_height);
    let mut hovered_chain = Vec::new();
    let mut cur = hovered;
    while let Some(id) = cur {
        hovered_chain.push(id);
        cur = dom.node(id).parent;
    }

    let ctx = StyleContext {
        dom,
        vw: viewport_width,
        vh: viewport_height,
        hovered_chain,
        focused,
        checked,
        force_hover: false,
    };

    let root_font_size = dom
        .find_first_tag(dom.root, "html")
        .map(|hid| styles[hid.0].font_size)
        .unwrap_or(16.0);
    let html_id = dom.find_first_tag(dom.root, "html");
    let body_id = html_id.and_then(|h| dom.find_first_tag(h, "body"));

    // Deduplicate dirty roots in O(K) with a HashSet and include following element siblings
    // when `+` or `~` sibling combinators exist so no sibling stays stale.
    let (has_adj_sib, has_gen_sib) = stylesheet_sibling_combinators(stylesheet);
    let mut seen: HashSet<NodeId> = HashSet::with_capacity(dirty_roots.len() * 2);
    let mut roots: Vec<NodeId> = Vec::with_capacity(dirty_roots.len() * 2);
    for &nid in dirty_roots {
        if nid.0 < dom.node_count() {
            if seen.insert(nid) {
                roots.push(nid);
            }
            if has_gen_sib {
                let mut sib = dom.next_element_sibling(nid);
                while let Some(sid) = sib {
                    if seen.insert(sid) {
                        roots.push(sid);
                    }
                    sib = dom.next_element_sibling(sid);
                }
            } else if has_adj_sib {
                if let Some(sid) = dom.next_element_sibling(nid) {
                    if seen.insert(sid) {
                        roots.push(sid);
                    }
                }
            }
        }
    }
    let filtered: Vec<NodeId> = roots
        .iter()
        .copied()
        .filter(|&nid| {
            let mut cur = dom.node(nid).parent;
            while let Some(pid) = cur {
                if seen.contains(&pid) {
                    return false;
                }
                cur = dom.node(pid).parent;
            }
            true
        })
        .collect();

    let mut scratch = StyleScratch::new();
    let empty_indices: [u32; 0] = [];
    let mut outcome = IncrementalStyleOutcome::default();
    let mut touched_html_or_body = false;

    for root_id in filtered {
        if Some(root_id) == html_id || Some(root_id) == body_id || root_id == dom.root {
            touched_html_or_body = true;
        }
        let parent_style = dom.node(root_id).parent.map(|pid| styles[pid.0].clone());
        let parent_inline_op = parent_style.as_ref().map(|p| p.inline_opacity).unwrap_or(1.0);
        let root_elem_idx = compute_single_elem_index(dom, root_id);
        restyle_subtree_incremental(
            &ctx,
            root_id,
            root_elem_idx,
            parent_style.as_ref(),
            parent_inline_op,
            root_font_size,
            &index,
            &empty_indices,
            &mut scratch,
            styles,
            &mut outcome,
            html_id,
            body_id,
            &mut touched_html_or_body,
        );
    }

    if touched_html_or_body {
        propagate_body_background(dom, styles);
    }
    outcome
}

fn stylesheet_sibling_combinators(stylesheet: &Stylesheet) -> (bool, bool) {
    use crate::engine::css::Combinator;
    let (mut adj, mut gen) = (false, false);
    for rule in &stylesheet.rules {
        for sel in &rule.selectors {
            for &(comb, _) in &sel.segments {
                match comb {
                    Some(Combinator::AdjacentSibling) => adj = true,
                    Some(Combinator::GeneralSibling) => gen = true,
                    _ => {}
                }
            }
        }
    }
    (adj, gen)
}

fn compute_single_elem_index(dom: &DomTree, id: NodeId) -> usize {
    if !matches!(dom.node(id).kind, NodeKind::Element(_)) {
        return 1;
    }
    let mut pos = 1usize;
    let mut cur = dom.prev_element_sibling(id);
    while let Some(pid) = cur {
        pos += 1;
        cur = dom.prev_element_sibling(pid);
    }
    pos
}

#[allow(clippy::too_many_arguments)]
fn restyle_subtree_incremental<'a, 'idx>(
    ctx: &StyleContext<'a>,
    node_id: NodeId,
    elem_index: usize,
    parent_style: Option<&ComputedStyle>,
    parent_inline_op: f32,
    root_font_size: f32,
    index: &'idx RuleIndex<'a>,
    elem_indices: &[u32],
    scratch: &mut StyleScratch<'a, 'idx>,
    styles: &mut [ComputedStyle],
    outcome: &mut IncrementalStyleOutcome,
    html_id: Option<NodeId>,
    body_id: Option<NodeId>,
    touched_html_or_body: &mut bool,
) {
    let (new_style, child_inline_op, next_root_fs) = resolve_single_node_style(
        ctx,
        node_id,
        elem_index,
        parent_style,
        parent_inline_op,
        root_font_size,
        index,
        elem_indices,
        scratch,
    );
    let old = &styles[node_id.0];
    if *old != new_style {
        outcome.any_changed = true;
        if !layout_affecting_props_equal(old, &new_style) {
            outcome.layout_changed = true;
        }
        if old.motion.is_some()
            || new_style.motion.is_some()
            || old.position == crate::engine::css::Position::Sticky
            || new_style.position == crate::engine::css::Position::Sticky
        {
            outcome.changed_motion.push((node_id, old.clone()));
        }
        if Some(node_id) == html_id || Some(node_id) == body_id {
            *touched_html_or_body = true;
        }
        styles[node_id.0] = new_style;
    }
    let parent_ref = styles[node_id.0].clone();
    let mut child = ctx.dom.node(node_id).first_child;
    let mut cidx = 0usize;
    while let Some(cid) = child {
        let next_idx = if matches!(ctx.dom.node(cid).kind, NodeKind::Element(_)) {
            cidx += 1;
            cidx
        } else {
            1
        };
        restyle_subtree_incremental(
            ctx,
            cid,
            next_idx,
            Some(&parent_ref),
            child_inline_op,
            next_root_fs,
            index,
            elem_indices,
            scratch,
            styles,
            outcome,
            html_id,
            body_id,
            touched_html_or_body,
        );
        child = ctx.dom.node(cid).next_sibling;
    }
}

#[allow(dead_code)]
fn _keep_indexed_selector_import(_: &IndexedSelector<'_>) {}
