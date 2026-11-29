use std::thread;

use super::html::{find_byte_swar, is_tag_name_char, HtmlParser, MAX_DOM_DEPTH};
use crate::engine::arena::NodeId;
use crate::engine::dom::DomTree;

/// Minimum HTML byte length required before engaging parallel `<body>` chunk parsing.
pub(crate) const PARALLEL_HTML_THRESHOLD: usize = 128 * 1024;
const MIN_CHUNK_BYTES: usize = 32 * 1024;
const MAX_DESCENT_DEPTH: usize = 6;

struct ChunkOut {
    tree: DomTree,
    first: Option<NodeId>,
    last: Option<NodeId>,
}

struct SubRegion<'a> {
    content_start: usize,
    close_pos: usize,
    span: usize,
    tag: &'a [u8],
    bounds: Vec<usize>,
}

/// Attempts parallel `<body>` (or balanced container) chunk parsing for large HTML documents.
/// Falls back to `None` so serial `html.rs` handles small, foreign, or unbalanced inputs cleanly.
pub(crate) fn try_parse_html_parallel(input: &str) -> Option<DomTree> {
    if input.len() < PARALLEL_HTML_THRESHOLD { return None; }
    let bytes = input.as_bytes();
    let (body_start, has_body) = find_body_content_start(bytes)?;
    let init_prefix: Vec<&[u8]> = if has_body { vec![b"body"] } else { Vec::new() };
    let container_tag: Option<&[u8]> = if has_body { Some(b"body") } else { None };
    let (reg_start, reg_end, boundaries) =
        find_parallel_region(bytes, body_start, bytes.len(), container_tag, &init_prefix, 0)?;

    let region_len = reg_end.saturating_sub(reg_start);
    if region_len < PARALLEL_HTML_THRESHOLD || boundaries.len() < 2 { return None; }
    let workers = thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    let starts = pick_balanced_splits(reg_start, reg_end, &boundaries, (region_len / MIN_CHUNK_BYTES).clamp(2, workers));
    if starts.len() < 2 { return None; }
    let max_chunk = starts.windows(2).map(|w| w[1] - w[0]).chain(std::iter::once(reg_end - *starts.last()?)).max()?;
    if max_chunk * 10 > region_len * 8 { return None; }

    let prefix = &input[..reg_start];
    let mut final_dom = DomTree::with_capacity((prefix.len() / 18).max(64));
    let prefix_stack = if prefix.is_empty() {
        Vec::new()
    } else {
        let mut p = HtmlParser::new(prefix, &mut final_dom, MAX_DOM_DEPTH);
        p.parse();
        let stack = p.into_stack();
        let cid = *stack.last()?;
        if !stack_safe_for_split(&final_dom, &stack) || final_dom.node(cid).last_child.is_some() { return None; }
        stack
    };

    let container_id = prefix_stack.last().copied().unwrap_or(final_dom.root);
    let mut chunks = parse_chunks_parallel(input, &starts, reg_end, MAX_DOM_DEPTH.saturating_sub(prefix_stack.len()));

    let prefix_len = final_dom.node_count();
    let mut offsets = Vec::with_capacity(chunks.len());
    let (mut cur_off, mut total_style, mut total_form) = (prefix_len, 0usize, 0usize);
    for c in &chunks {
        offsets.push(cur_off);
        cur_off += c.tree.node_count();
        total_style += c.tree.style_nodes.len();
        total_form += c.tree.form_control_nodes.len();
    }

    let added_nodes = cur_off - prefix_len;
    rebase_chunks(&mut chunks, &offsets, container_id, added_nodes);

    let suffix = &input[reg_end..];
    final_dom.arena.reserve(added_nodes + suffix.len() / 18);
    final_dom.style_nodes.reserve(total_style);
    final_dom.form_control_nodes.reserve(total_form);
    stitch_chunks(&mut final_dom, container_id, chunks, &offsets);
    if !suffix.is_empty() {
        HtmlParser::with_stack(suffix, &mut final_dom, prefix_stack, MAX_DOM_DEPTH).parse();
    }
    Some(final_dom)
}

fn stitch_chunks(final_dom: &mut DomTree, container_id: NodeId, chunks: Vec<ChunkOut>, offsets: &[usize]) {
    let mut prev_tail = final_dom.node(container_id).last_child;
    for (idx, chunk) in chunks.into_iter().enumerate() {
        if chunk.tree.node_count() == 0 { continue; }
        let offset = offsets[idx];
        let (c_first, c_last) = (chunk.first.map(|id| NodeId(offset + id.0)), chunk.last.map(|id| NodeId(offset + id.0)));
        final_dom.has_script |= chunk.tree.has_script;
        final_dom.has_template |= chunk.tree.has_template;
        final_dom.has_inline_style |= chunk.tree.has_inline_style;
        final_dom.style_nodes.extend(chunk.tree.style_nodes);
        final_dom.form_control_nodes.extend(chunk.tree.form_control_nodes);
        let mut raw_nodes = chunk.tree.arena.into_vec();
        final_dom.arena.append_vec(&mut raw_nodes);
        if let (Some(first), Some(last)) = (c_first, c_last) {
            if let Some(pt) = prev_tail {
                final_dom.node_mut(pt).next_sibling = Some(first);
                final_dom.node_mut(first).prev_sibling = Some(pt);
            } else {
                final_dom.node_mut(container_id).first_child = Some(first);
            }
            prev_tail = Some(last);
        }
    }
    final_dom.node_mut(container_id).last_child = prev_tail;
}

fn parse_chunks_parallel(input: &str, starts: &[usize], region_end: usize, max_depth: usize) -> Vec<ChunkOut> {
    let parse_one = |slice: &str| {
        let mut tree = DomTree::with_capacity_chunk((slice.len() / 18).max(64));
        let mut parser = HtmlParser::new(slice, &mut tree, max_depth);
        parser.parse();
        let (first, last) = (parser.top_first, parser.top_last);
        ChunkOut { tree, first, last }
    };
    thread::scope(|s| {
        let mut handles = Vec::with_capacity(starts.len().saturating_sub(1));
        for idx in 1..starts.len() {
            let c_end = if idx + 1 < starts.len() { starts[idx + 1] } else { region_end };
            let slice = &input[starts[idx]..c_end];
            handles.push(s.spawn(move || parse_one(slice)));
        }
        let first_end = if starts.len() > 1 { starts[1] } else { region_end };
        let mut out = Vec::with_capacity(starts.len());
        out.push(parse_one(&input[starts[0]..first_end]));
        for h in handles { out.push(h.join().expect("html chunk worker panicked")); }
        out
    })
}

fn rebase_chunks(chunks: &mut [ChunkOut], offsets: &[usize], container_id: NodeId, added: usize) {
    let rebase_one = |chunk: &mut ChunkOut, offset: usize| {
        if chunk.tree.node_count() == 0 { return; }
        let rebase_opt = |opt: &mut Option<NodeId>| {
            if let Some(id) = opt { *id = if id.0 == usize::MAX { container_id } else { NodeId(offset + id.0) }; }
        };
        for n in chunk.tree.arena.as_mut_slice() {
            rebase_opt(&mut n.parent);
            rebase_opt(&mut n.first_child);
            rebase_opt(&mut n.last_child);
            rebase_opt(&mut n.prev_sibling);
            rebase_opt(&mut n.next_sibling);
        }
        for id in &mut chunk.tree.style_nodes { *id = NodeId(offset + id.0); }
        for id in &mut chunk.tree.form_control_nodes { *id = NodeId(offset + id.0); }
    };
    if added < 4_000 {
        for (c, &off) in chunks.iter_mut().zip(offsets) { rebase_one(c, off); }
        return;
    }
    thread::scope(|s| { for (c, &off) in chunks.iter_mut().zip(offsets) { s.spawn(move || rebase_one(c, off)); } });
}

fn stack_safe_for_split(dom: &DomTree, stack: &[NodeId]) -> bool {
    stack.iter().all(|&nid| dom.node(nid).as_element().is_some_and(|el| !matches!(
        el.tag.as_str(),
        "svg" | "template" | "script" | "style" | "textarea" | "pre"
            | "p" | "li" | "dt" | "dd" | "td" | "th" | "tr" | "option" | "head"
    )))
}

fn pick_balanced_splits(region_start: usize, region_end: usize, boundaries: &[usize], target_chunks: usize) -> Vec<usize> {
    let mut starts = Vec::with_capacity(target_chunks);
    starts.push(region_start);
    let step = (region_end - region_start) / target_chunks;
    for t in 1..target_chunks {
        let target = region_start + t * step;
        let prev = *starts.last().unwrap();
        let idx = boundaries.partition_point(|&b| b < target);
        let right = boundaries.get(idx).copied().filter(|&b| b > prev && b < region_end);
        let left = idx.checked_sub(1).and_then(|i| boundaries.get(i).copied()).filter(|&b| b > prev && b < region_end);
        let chosen = match (left, right) {
            (Some(l), Some(r)) => Some(if target.saturating_sub(l) <= r.saturating_sub(target) { l } else { r }),
            (Some(l), None) => Some(l),
            (None, Some(r)) => Some(r),
            (None, None) => None,
        };
        if let Some(pos) = chosen { starts.push(pos); }
    }
    starts
}

/// Scans prologue up to the first non-self-closing `<body>` outside comments/raw/template.
fn find_body_content_start(bytes: &[u8]) -> Option<(usize, bool)> {
    let (mut pos, mut tpl_depth, mut saw_shell) = (0usize, 0usize, false);
    while let Some(tag_pos) = next_lt(bytes, pos, bytes.len()) {
        pos = tag_pos;
        if bytes[pos..].starts_with(b"<!--") { pos = skip_comment(bytes, pos + 4, bytes.len()); continue; }
        if bytes[pos..].starts_with(b"<!") || bytes[pos..].starts_with(b"<?") { pos = skip_gt_fast(bytes, pos + 2, bytes.len()); continue; }
        if pos + 1 >= bytes.len() { break; }
        if bytes[pos + 1] == b'/' {
            let (end_tag, p) = read_tag_name(bytes, pos + 2, bytes.len());
            if end_tag.eq_ignore_ascii_case(b"template") { tpl_depth = tpl_depth.saturating_sub(1); }
            pos = skip_gt_fast(bytes, p, bytes.len());
            continue;
        }
        if !bytes[pos + 1].is_ascii_alphabetic() { pos += 1; continue; }
        let (tag, p) = read_tag_name(bytes, pos + 1, bytes.len());
        let (after_gt, self_closing, closed_ok) = scan_start_tag_fast(bytes, p, bytes.len());
        if !closed_ok { return None; }
        if !self_closing && is_script_or_style(tag) { pos = skip_raw_end_tag(bytes, after_gt, bytes.len(), tag); continue; }
        if !self_closing && tag.eq_ignore_ascii_case(b"template") {
            tpl_depth += 1;
        } else if tpl_depth == 0 {
            if tag.eq_ignore_ascii_case(b"body") { return (!self_closing).then_some((after_gt, true)); }
            if tag.eq_ignore_ascii_case(b"html") || tag.eq_ignore_ascii_case(b"head") { saw_shell = true; }
        }
        pos = after_gt;
    }
    (!saw_shell).then_some((0, false))
}

fn find_parallel_region<'a>(
    bytes: &'a [u8],
    start: usize,
    end_limit: usize,
    container_tag: Option<&'a [u8]>,
    prefix_tags: &[&'a [u8]],
    depth: usize,
) -> Option<(usize, usize, Vec<usize>)> {
    let (mut pos, mut stack, mut boundaries, mut sub_cur) =
        (start, Vec::<&'a [u8]>::with_capacity(32), Vec::with_capacity(256), Vec::with_capacity(256));
    let mut top_sib: Option<(usize, usize, &'a [u8], bool)> = None;
    let mut best_sub: Option<SubRegion<'a>> = None;
    let mut region_end: Option<usize> = None;

    let flush_top = |top_sib: &mut Option<(usize, usize, &'a [u8], bool)>, sub_cur: &mut Vec<usize>, best_sub: &mut Option<SubRegion<'a>>, end_p: usize| {
        if let Some((open_s, content_s, sib_tag, _)) = top_sib.take() {
            let span = end_p - open_s;
            if span >= PARALLEL_HTML_THRESHOLD && best_sub.as_ref().is_none_or(|b| span > b.span) {
                *best_sub = Some(SubRegion { content_start: content_s, close_pos: end_p, span, tag: sib_tag, bounds: std::mem::take(sub_cur) });
            } else {
                sub_cur.clear();
            }
        }
    };

    while let Some(tag_pos) = next_lt(bytes, pos, end_limit) {
        pos = tag_pos;
        if pos + 3 < end_limit && bytes[pos + 1] == b'!' && bytes[pos + 2] == b'-' && bytes[pos + 3] == b'-' {
            pos = skip_comment(bytes, pos + 4, end_limit);
            continue;
        }
        if pos + 1 < end_limit && (bytes[pos + 1] == b'!' || bytes[pos + 1] == b'?') {
            pos = skip_gt_fast(bytes, pos + 2, end_limit);
            continue;
        }
        if pos + 1 < end_limit && bytes[pos + 1] == b'/' {
            let (end_tag, p) = read_tag_name(bytes, pos + 2, end_limit);
            pos = skip_gt_fast(bytes, p, end_limit);
            if end_tag.is_empty() { continue; }
            let found = if stack.last().is_some_and(|t| *t == end_tag || t.eq_ignore_ascii_case(end_tag)) {
                Some(stack.len() - 1)
            } else {
                stack.iter().rposition(|t| t.eq_ignore_ascii_case(end_tag))
            };
            if let Some(idx) = found {
                if idx == 0 { flush_top(&mut top_sib, &mut sub_cur, &mut best_sub, tag_pos); }
                stack.truncate(idx);
            } else if container_tag.is_some_and(|ct| ct.eq_ignore_ascii_case(end_tag)) {
                if !stack.is_empty() { return None; }
                region_end = Some(tag_pos);
                break;
            } else if prefix_tags.iter().any(|pt| pt.eq_ignore_ascii_case(end_tag)) {
                return None;
            }
            continue;
        }
        if pos + 1 < end_limit && bytes[pos + 1].is_ascii_alphabetic() {
            let (tag, p) = read_tag_name(bytes, pos + 1, end_limit);
            let (after_gt, self_closing, closed_ok) = scan_start_tag_fast(bytes, p, end_limit);
            if !closed_ok { return None; }
            if stack.last().is_some_and(|&top| should_close_ci(top, tag)) {
                if stack.len() == 1 { flush_top(&mut top_sib, &mut sub_cur, &mut best_sub, tag_pos); }
                stack.pop();
            }
            if stack.is_empty() {
                boundaries.push(tag_pos);
            } else if stack.len() == 1 && top_sib.as_ref().is_some_and(|t| t.3) {
                sub_cur.push(tag_pos);
            }
            if !self_closing && is_script_or_style(tag) { pos = skip_raw_end_tag(bytes, after_gt, end_limit, tag); continue; }
            if self_closing || fast_is_void(tag) { pos = after_gt; continue; }
            stack.push(tag);
            if prefix_tags.len() + stack.len() >= MAX_DOM_DEPTH - 8 { return None; }
            if stack.len() == 1 {
                sub_cur.clear();
                top_sib = Some((tag_pos, after_gt, tag, is_descendable_container(tag)));
            }
            pos = after_gt;
        } else {
            pos += 1;
        }
    }

    if !stack.is_empty() { return None; }
    let reg_end = region_end.or_else(|| {
        (container_tag.is_none() || container_tag.is_some_and(|c| c.eq_ignore_ascii_case(b"body"))).then_some(end_limit)
    })?;
    let span = reg_end.saturating_sub(start);
    if depth < MAX_DESCENT_DEPTH {
        if let Some(sub) = best_sub {
            if sub.span >= PARALLEL_HTML_THRESHOLD && sub.span * 10 >= span * 6 && is_descendable_container(sub.tag) {
                if sub.bounds.len() >= 2 && has_balanced_spread(sub.content_start, sub.close_pos, &sub.bounds) {
                    return Some((sub.content_start, sub.close_pos, sub.bounds));
                }
                let mut next_prefix = prefix_tags.to_vec();
                next_prefix.push(sub.tag);
                if let Some(deeper) = find_parallel_region(bytes, sub.content_start, reg_end, Some(sub.tag), &next_prefix, depth + 1) {
                    return Some(deeper);
                }
            }
        }
    }
    Some((start, reg_end, boundaries))
}

fn has_balanced_spread(start: usize, end: usize, bounds: &[usize]) -> bool {
    let (mut prev, mut max_gap) = (start, 0usize);
    for &b in bounds { max_gap = max_gap.max(b.saturating_sub(prev)); prev = b; }
    max_gap.max(end.saturating_sub(prev)) * 10 <= end.saturating_sub(start) * 6
}

#[inline]
fn next_lt(bytes: &[u8], pos: usize, end_limit: usize) -> Option<usize> {
    if pos < end_limit && bytes[pos] == b'<' { return Some(pos); }
    find_byte_swar(bytes, pos, end_limit, b'<').map(|r| pos + r)
}

#[inline]
fn skip_gt_fast(bytes: &[u8], pos: usize, end_limit: usize) -> usize {
    if pos < end_limit && bytes[pos] == b'>' { return pos + 1; }
    find_byte_swar(bytes, pos, end_limit, b'>').map_or(end_limit, |r| pos + r + 1)
}

#[inline]
fn is_script_or_style(tag: &[u8]) -> bool {
    (tag.len() == 6 || tag.len() == 5) && (tag[0] | 0x20) == b's'
        && (tag.eq_ignore_ascii_case(b"script") || tag.eq_ignore_ascii_case(b"style"))
}

#[inline]
fn read_tag_name(bytes: &[u8], start: usize, end_limit: usize) -> (&[u8], usize) {
    let mut p = start;
    while p < end_limit && is_tag_name_char(bytes[p]) { p += 1; }
    (&bytes[start..p], p)
}

#[inline]
fn eq_ci_any(tag: &[u8], cands: &[&[u8]]) -> bool {
    cands.iter().any(|c| tag.eq_ignore_ascii_case(c))
}

#[inline]
fn is_descendable_container(tag: &[u8]) -> bool {
    (2..=8).contains(&tag.len()) && eq_ci_any(
        tag,
        &[b"main", b"div", b"section", b"article", b"aside", b"nav", b"header", b"footer", b"table", b"tbody", b"thead", b"tfoot", b"ul", b"ol", b"dl", b"form", b"fieldset"],
    )
}

#[inline]
fn should_close_ci(top: &[u8], new_tag: &[u8]) -> bool {
    if top.len() > 6 || !matches!(top[0] | 0x20, b'p' | b'l' | b'd' | b't' | b'o' | b'h') { return false; }
    if top.eq_ignore_ascii_case(b"p") {
        return !matches!(new_tag[0] | 0x20, b'c' | b'e' | b'g' | b'i' | b'r')
            && eq_ci_any(new_tag, &[b"p", b"div", b"h1", b"h2", b"h3", b"h4", b"h5", b"h6", b"ul", b"ol", b"li", b"table", b"section", b"article", b"header", b"footer", b"main", b"nav", b"aside", b"blockquote", b"pre", b"hr", b"form"]);
    }
    if top.eq_ignore_ascii_case(b"li") { return new_tag.eq_ignore_ascii_case(b"li"); }
    if top.eq_ignore_ascii_case(b"dt") || top.eq_ignore_ascii_case(b"dd") { return new_tag.eq_ignore_ascii_case(b"dt") || new_tag.eq_ignore_ascii_case(b"dd"); }
    if top.eq_ignore_ascii_case(b"td") || top.eq_ignore_ascii_case(b"th") { return new_tag.eq_ignore_ascii_case(b"td") || new_tag.eq_ignore_ascii_case(b"th") || new_tag.eq_ignore_ascii_case(b"tr"); }
    if top.eq_ignore_ascii_case(b"tr") { return new_tag.eq_ignore_ascii_case(b"tr"); }
    if top.eq_ignore_ascii_case(b"option") { return new_tag.eq_ignore_ascii_case(b"option"); }
    top.eq_ignore_ascii_case(b"head") && new_tag.eq_ignore_ascii_case(b"body")
}

#[inline]
fn fast_is_void(tag: &[u8]) -> bool {
    (2..=6).contains(&tag.len())
        && matches!(tag[0] | 0x20, b'a' | b'b' | b'c' | b'e' | b'h' | b'i' | b'l' | b'm' | b'p' | b's' | b't' | b'w')
        && eq_ci_any(tag, &[b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta", b"param", b"source", b"track", b"wbr"])
}

#[inline]
fn skip_comment(bytes: &[u8], start: usize, end_limit: usize) -> usize {
    bytes[start..end_limit].windows(3).position(|w| w == b"-->").map_or(end_limit, |r| start + r + 3)
}

#[inline]
fn scan_start_tag_fast(bytes: &[u8], pos: usize, end_limit: usize) -> (usize, bool, bool) {
    if pos < end_limit && bytes[pos] == b'>' { return (pos + 1, false, true); }
    scan_start_tag_end(bytes, pos, end_limit)
}

fn scan_start_tag_end(bytes: &[u8], mut pos: usize, end_limit: usize) -> (usize, bool, bool) {
    loop {
        while pos < end_limit && bytes[pos].is_ascii_whitespace() { pos += 1; }
        if pos >= end_limit { return (pos, false, false); }
        match bytes[pos] {
            b'>' => return (pos + 1, false, true),
            b'/' => {
                pos += 1;
                if pos < end_limit && bytes[pos] == b'>' { return (pos + 1, true, true); }
                continue;
            }
            _ => {}
        }
        let name_start = pos;
        while pos < end_limit && !matches!(bytes[pos], b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'=' | b'>' | b'/') { pos += 1; }
        if pos == name_start {
            pos += 1;
            while pos < end_limit && (bytes[pos] & 0b1100_0000) == 0b1000_0000 { pos += 1; }
            continue;
        }
        while pos < end_limit && bytes[pos].is_ascii_whitespace() { pos += 1; }
        if pos < end_limit && bytes[pos] == b'=' {
            pos += 1;
            while pos < end_limit && bytes[pos].is_ascii_whitespace() { pos += 1; }
            if pos >= end_limit { return (pos, false, false); }
            let q = bytes[pos];
            if q == b'"' || q == b'\'' {
                pos += 1;
                let Some(rel) = find_byte_swar(bytes, pos, end_limit, q) else { return (end_limit, false, false); };
                pos += rel + 1;
            } else {
                while pos < end_limit && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'>' { pos += 1; }
            }
        }
    }
}

fn skip_raw_end_tag(bytes: &[u8], mut pos: usize, end_limit: usize, end_tag: &[u8]) -> usize {
    while let Some(tag_pos) = next_lt(bytes, pos, end_limit) {
        pos = tag_pos;
        if pos + 2 + end_tag.len() <= end_limit && bytes[pos + 1] == b'/' && bytes[pos + 2..pos + 2 + end_tag.len()].eq_ignore_ascii_case(end_tag) {
            let after = pos + 2 + end_tag.len();
            if after == end_limit || bytes[after] == b'>' || bytes[after].is_ascii_whitespace() {
                return skip_gt_fast(bytes, after, end_limit);
            }
        }
        pos += 1;
    }
    end_limit
}
