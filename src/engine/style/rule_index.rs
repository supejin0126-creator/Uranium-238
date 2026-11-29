use super::fast_index::{FnvHashMap, FnvHashSet};
use super::StyleContext;
use crate::engine::arena::NodeId;
use crate::engine::css::{
    Combinator, CompoundSelector, Declaration, Property, PseudoClass, Selector, Stylesheet,
};
use crate::engine::dom::ElementData;

#[derive(Debug, Clone)]
pub(super) struct IndexedSelector<'a> {
    pub(super) selector: &'a Selector,
    pub(super) declarations: &'a [Declaration],
    pub(super) source_order: usize,
    pub(super) has_custom_vars: bool,
    pub(super) has_font_size: bool,
    pub(super) has_important: bool,
}

pub(super) struct RuleIndex<'a> {
    by_id: FnvHashMap<&'a str, Vec<IndexedSelector<'a>>>,
    by_class: FnvHashMap<&'a str, Vec<IndexedSelector<'a>>>,
    by_tag: FnvHashMap<&'a str, Vec<IndexedSelector<'a>>>,
    universal: Vec<IndexedSelector<'a>>,
    unsafe_classes: FnvHashSet<&'a str>,
    unsafe_tags: FnvHashSet<&'a str>,
    universal_unsafe: bool,
    pub(super) has_sensitive_ancestor_selectors: bool,
    pub(super) has_ancestor_nth_child: bool,
}

impl<'a> RuleIndex<'a> {
    pub(super) fn build_for_viewport(stylesheet: &'a Stylesheet, vw: f32, vh: f32) -> Self {
        let mut idx = Self {
            by_id: FnvHashMap::default(),
            by_class: FnvHashMap::default(),
            by_tag: FnvHashMap::default(),
            universal: Vec::new(),
            unsafe_classes: FnvHashSet::default(),
            unsafe_tags: FnvHashSet::default(),
            universal_unsafe: false,
            has_sensitive_ancestor_selectors: false,
            has_ancestor_nth_child: false,
        };
        for rule in &stylesheet.rules {
            if !stylesheet.media_matches(&rule.media_chain, vw, vh) {
                continue;
            }
            let mut has_custom_vars = false;
            let mut has_font_size = false;
            let mut has_important = false;
            for d in &rule.declarations {
                if d.important {
                    has_important = true;
                }
                match d.property {
                    Property::CustomVar { .. } => has_custom_vars = true,
                    Property::FontSize(_) => has_font_size = true,
                    Property::DeferredVar { ref prop, .. } if prop == "font-size" => {
                        has_font_size = true;
                    }
                    _ => {}
                }
            }
            for sel in &rule.selectors {
                if selector_unconditionally_never_matches(sel) {
                    continue;
                }
                let has_sibling = selector_has_sibling_combinator(sel);
                if sel.segments.len() > 1 {
                    if sel.segments.len() > 2 && has_sibling {
                        idx.has_sensitive_ancestor_selectors = true;
                    }
                    for (_, comp) in &sel.segments[..sel.segments.len() - 1] {
                        if comp.pseudos.iter().any(|p| {
                            matches!(
                                p,
                                PseudoClass::NthChild(_, _)
                                    | PseudoClass::FirstChild
                                    | PseudoClass::LastChild
                            )
                        }) {
                            idx.has_ancestor_nth_child = true;
                        }
                        if compound_has_sensitive_ancestor_cond(comp) {
                            idx.has_sensitive_ancestor_selectors = true;
                        }
                    }
                }
                if selector_has_sensitive_nested_ancestor(sel) {
                    idx.has_sensitive_ancestor_selectors = true;
                }
                let subj_safe =
                    !has_sibling && sel.subject().is_some_and(compound_is_cache_safe_subject);
                let entry = IndexedSelector {
                    selector: sel,
                    declarations: &rule.declarations,
                    source_order: rule.source_order,
                    has_custom_vars,
                    has_font_size,
                    has_important,
                };
                if let Some(subj) = sel.subject() {
                    if let Some(ref id) = subj.id {
                        idx.by_id.entry(id.as_str()).or_default().push(entry);
                    } else if let Some(first_cls) = subj.classes.first() {
                        if !subj_safe {
                            idx.unsafe_classes.insert(first_cls.as_str());
                        }
                        idx.by_class
                            .entry(first_cls.as_str())
                            .or_default()
                            .push(entry);
                    } else if let Some(ref tag) = subj.tag {
                        if !subj_safe {
                            idx.unsafe_tags.insert(tag.as_str());
                        }
                        idx.by_tag.entry(tag.as_str()).or_default().push(entry);
                    } else if subj.pseudos.contains(&PseudoClass::Root) {
                        if !subj_safe {
                            idx.unsafe_tags.insert("html");
                        }
                        idx.by_tag.entry("html").or_default().push(entry);
                    } else {
                        if !subj_safe {
                            idx.universal_unsafe = true;
                        }
                        idx.universal.push(entry);
                    }
                }
            }
        }
        idx
    }

    #[inline]
    pub(super) fn is_element_cacheable(
        &self,
        el: &ElementData,
        node_id: NodeId,
        ctx: &StyleContext<'_>,
    ) -> bool {
        if self.universal_unsafe || el.id.is_some() || el.tag == "input" {
            return false;
        }
        if ctx.focused == Some(node_id)
            || ctx.checked.contains(&node_id)
            || ctx.hovered_chain.contains(&node_id)
        {
            return false;
        }
        for (k, _) in &el.attrs {
            if k.eq_ignore_ascii_case("class") {
                continue;
            }
            if el.tag == "a" && k.eq_ignore_ascii_case("href") {
                continue;
            }
            if k.eq_ignore_ascii_case("id")
                || k.eq_ignore_ascii_case("style")
                || k.eq_ignore_ascii_case("hidden")
                || k.eq_ignore_ascii_case("align")
                || (el.tag == "table" && k.eq_ignore_ascii_case("border"))
            {
                return false;
            }
        }
        if self.unsafe_tags.contains(el.tag.as_str()) {
            return false;
        }
        for cls in &el.classes {
            if self.unsafe_classes.contains(cls.as_str()) {
                return false;
            }
        }
        true
    }

    pub(super) fn collect_candidates<'b>(
        &'b self,
        el: &ElementData,
        out: &mut Vec<&'b IndexedSelector<'a>>,
    ) {
        out.clear();
        if let Some(ref id) = el.id {
            if let Some(list) = self.by_id.get(id.as_str()) {
                out.extend(list.iter());
            }
        }
        for cls in &el.classes {
            if let Some(list) = self.by_class.get(cls.as_str()) {
                out.extend(list.iter());
            }
        }
        if let Some(list) = self.by_tag.get(el.tag.as_str()) {
            out.extend(list.iter());
        }
        out.extend(self.universal.iter());
    }
}

fn selector_unconditionally_never_matches(sel: &Selector) -> bool {
    sel.segments
        .iter()
        .any(|(_, comp)| comp.pseudos.contains(&PseudoClass::NeverMatch))
}

fn compound_is_cache_safe_subject(comp: &CompoundSelector) -> bool {
    if !comp.attrs.is_empty() {
        return false;
    }
    comp.pseudos.iter().all(|p| match p {
        PseudoClass::Root | PseudoClass::Link | PseudoClass::NeverMatch => true,
        PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
            sels.iter().all(|s| {
                !selector_has_sibling_combinator(s)
                    && s.subject()
                        .is_some_and(|sub| sub.id.is_none() && compound_is_cache_safe_subject(sub))
            })
        }
        PseudoClass::FirstChild
        | PseudoClass::LastChild
        | PseudoClass::NthChild(_, _)
        | PseudoClass::Hover
        | PseudoClass::Focus
        | PseudoClass::Checked => false,
    })
}

fn selector_has_sibling_combinator(sel: &Selector) -> bool {
    sel.segments.iter().any(|(comb, comp)| {
        matches!(
            comb,
            Some(Combinator::AdjacentSibling | Combinator::GeneralSibling)
        ) || comp.pseudos.iter().any(|p| match p {
            PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
                sels.iter().any(selector_has_sibling_combinator)
            }
            _ => false,
        })
    })
}

fn compound_has_sensitive_ancestor_cond(comp: &CompoundSelector) -> bool {
    if comp.id.is_some() || !comp.attrs.is_empty() {
        return true;
    }
    comp.pseudos.iter().any(|p| match p {
        PseudoClass::FirstChild
        | PseudoClass::LastChild
        | PseudoClass::NthChild(_, _)
        | PseudoClass::Hover
        | PseudoClass::Focus
        | PseudoClass::Checked => true,
        PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
            sels.iter().any(|s| {
                selector_has_sibling_combinator(s)
                    || s.segments
                        .iter()
                        .any(|(_, c)| compound_has_sensitive_ancestor_cond(c))
            })
        }
        PseudoClass::Root | PseudoClass::Link | PseudoClass::NeverMatch => false,
    })
}

fn selector_has_sensitive_nested_ancestor(sel: &Selector) -> bool {
    let Some(subj) = sel.subject() else {
        return false;
    };
    subj.pseudos.iter().any(|p| match p {
        PseudoClass::Is(sels) | PseudoClass::Where(sels) | PseudoClass::Not(sels) => {
            sels.iter().any(|s| {
                selector_has_sibling_combinator(s)
                    || (s.segments.len() > 1
                        && s.segments[..s.segments.len() - 1]
                            .iter()
                            .any(|(_, c)| compound_has_sensitive_ancestor_cond(c)))
            })
        }
        _ => false,
    })
}
