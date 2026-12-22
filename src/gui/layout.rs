//! Window layouts: the rects the panes are drawn in, and the draggable
//! splitters between them.
//!
//! The arrangement itself comes from `[ui] layout` and is parsed in
//! [`crate::settings::layout_spec`]; what this module adds is where each of its
//! nodes reaches on the window and where the bars between them go. A
//! split nobody has dragged gives sidebar panes fixed widths and shares
//! the remaining room between mail panes;
//! a drag replaces that with a fraction, kept per node so it survives a
//! resize and a restart.

use std::collections::BTreeMap;

use super::draw::Rect;
pub use crate::settings::layout_spec::{Dynamic, Pane};
use crate::settings::layout_spec::{Axis, Layout, NodeKind, Resolved};

/// Half the width of the strip around a splitter that grabs the pointer.
pub const SPLITTER_GRAB_POINTS: f64 = 4.0;
/// Visible splitter bar thickness.
pub const SPLITTER_POINTS: f64 = 1.0;
/// Half the band of window background left between two panes a splitter
/// is drawn in. It is what the bar sits in, not what the pointer grabs:
/// the grab strip is [`SPLITTER_GRAB_POINTS`] wide and reaches over the
/// panes, so the panes can meet close enough to read as one surface split
/// by a rule.
const SPLITTER_GAP_POINTS: f64 = 1.0;
/// How close a boundary may be dragged to its neighbours, and to the
/// edges of the split it lives in.
const MIN_SPLIT: f64 = 0.1;
/// Default sidebar extent in logical points, including its splitter gap.
const SIDEBAR_WIDTH: f64 = 240.0;

/// The most rects a frame can hold: one per pane, since a view opened
/// over several of them takes their places.
const MAX_CONTENTS: usize = Pane::ALL.len();
/// Boundaries between those rects.
const MAX_BARS: usize = MAX_CONTENTS - 1;

/// What one rect of the window holds: a pane, or a view opened over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Pane(Pane),
    Dynamic(Dynamic),
}

/// A boundary inside one split: the split's node and which of its gaps
/// this is, counting from the leading edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splitter {
    node: usize,
    index: usize,
}

/// One boundary as it is drawn on the window.
#[derive(Debug, Clone, Copy)]
pub struct Bar {
    pub splitter: Splitter,
    /// The rule drawn in the gutter, when one is drawn at all.
    pub rect: Rect,
    /// The strip the pointer grabs, which reaches over the panes.
    pub grab: Rect,
    /// Whether the boundary sets a width, and so drags sideways.
    pub vertical: bool,
    /// Whether a rule is drawn. Folders and Tags are one column of the
    /// window and meet with nothing between them: the Tags title bar is
    /// already the line there. The boundary still drags.
    pub drawn: bool,
}

/// The window's panes and boundaries for one size, one scale and one set
/// of open views.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    contents: [Option<(Content, Rect)>; MAX_CONTENTS],
    bars: [Option<Bar>; MAX_BARS],
    /// The row kept back over the message list, when one is.
    banner: Option<Rect>,
}

impl Frame {
    fn empty() -> Self {
        Frame { contents: [None; MAX_CONTENTS], bars: [None; MAX_BARS], banner: None }
    }

    /// Keeps a row of `height` across the top of the message list for the
    /// window to draw something of its own on, and returns the row. The
    /// list loses that much of its top, so nothing it draws or hit-tests
    /// reaches under the row. Where the list is not on screen, the widest
    /// of the topmost contents gives the row up; `None` when the frame
    /// holds nothing.
    pub fn reserve_banner(&mut self, height: f64) -> Option<Rect> {
        let list = Content::Pane(Pane::MessageList);
        let slot = match self.contents.iter().flatten().position(|(content, _)| *content == list) {
            Some(index) => self.contents[index].as_mut()?,
            None => self.contents.iter_mut().flatten().min_by(|(_, a), (_, b)| {
                a.y.total_cmp(&b.y).then(b.w.total_cmp(&a.w))
            })?,
        };
        let rect = &mut slot.1;
        let height = height.clamp(0.0, rect.h);
        let banner = Rect { x: rect.x, y: rect.y, w: rect.w, h: height };
        rect.y += height;
        rect.h -= height;
        self.banner = Some(banner);
        Some(banner)
    }

    /// The row [`reserve_banner`](Self::reserve_banner) kept back.
    pub fn banner(&self) -> Option<Rect> {
        self.banner
    }

    fn push_content(&mut self, content: Content, rect: Rect) {
        let slot = self.contents.iter_mut().find(|slot| slot.is_none());
        if let Some(slot) = slot {
            *slot = Some((content, rect));
        }
    }

    fn push_bar(&mut self, bar: Bar) {
        if let Some(slot) = self.bars.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(bar);
        }
    }

    /// Everything the window draws, outermost split first.
    pub fn contents(&self) -> impl Iterator<Item = (Content, Rect)> + '_ {
        self.contents.iter().flatten().copied()
    }

    pub fn bars(&self) -> impl Iterator<Item = Bar> + '_ {
        self.bars.iter().flatten().copied()
    }

    /// Where something is drawn, or `None` when it is not on screen: a
    /// pane the layout leaves out, a pane a view has taken, or a view
    /// that is not open.
    pub fn rect_of(&self, content: Content) -> Option<Rect> {
        self.contents().find(|(held, _)| *held == content).map(|(_, rect)| rect)
    }

    pub fn rect_of_pane(&self, pane: Pane) -> Option<Rect> {
        self.rect_of(Content::Pane(pane))
    }

    /// What `(x, y)` is over.
    pub fn content_at(&self, x: f64, y: f64) -> Option<Content> {
        self.contents().find(|(_, rect)| rect.contains(x, y)).map(|(content, _)| content)
    }

    /// The boundary whose grab strip holds `(x, y)`. The bars are laid
    /// down outermost first, so where two strips cross the pointer goes to
    /// the outer boundary, the one that runs the whole way across.
    pub fn splitter_at(&self, x: f64, y: f64) -> Option<Splitter> {
        self.bars().find(|bar| bar.grab.contains(x, y)).map(|bar| bar.splitter)
    }

    /// Whether a boundary drags sideways, for the pointer's shape.
    pub fn is_vertical(&self, splitter: Splitter) -> bool {
        self.bars().find(|bar| bar.splitter == splitter).is_some_and(|bar| bar.vertical)
    }
}

/// An arrangement of panes, with wherever its boundaries have been dragged
/// to.
#[derive(Debug, Clone, PartialEq)]
pub struct Layouts {
    spec: Layout,
    /// Per node, the boundaries inside it as fractions of its own extent,
    /// ascending, one fewer than it has children. A pane has none.
    splits: Vec<Vec<f64>>,
    dragged: Vec<bool>,
    fixed_widths: Vec<Option<f64>>,
}

impl Default for Layouts {
    fn default() -> Self {
        Layouts::new(Layout::default())
    }
}

impl Layouts {
    /// A layout with default pane sizes.
    pub fn new(spec: Layout) -> Self {
        let splits = (0..spec.nodes().len()).map(|id| even_splits(&spec, id)).collect();
        let dragged = vec![false; spec.nodes().len()];
        let fixed_widths = (0..spec.nodes().len()).map(|id| fixed_width(&spec, id)).collect();
        Layouts { spec, splits, dragged, fixed_widths }
    }

    pub fn spec(&self) -> &Layout {
        &self.spec
    }

    /// Takes a new arrangement, keeping every boundary whose split is
    /// still there with the same axes and panes. A rearranged split starts
    /// from default pane sizes again.
    pub fn set_spec(&mut self, spec: Layout) {
        if spec == self.spec {
            return;
        }
        let mut dragged = self.dragged();
        let replacement = Layouts::new(spec);
        dragged.retain(|path, _| {
            let old = (0..self.spec.nodes().len()).find(|id| self.path(*id) == *path);
            let new = (0..replacement.spec.nodes().len()).find(|id| replacement.path(*id) == *path);
            matches!((old, new), (Some(old), Some(new))
                if same_split(&self.spec, old, &replacement.spec, new))
        });
        *self = replacement;
        self.apply_dragged(&dragged);
    }

    /// Which views the layout puts where, given what is open.
    pub fn resolve(&self, open: &[Dynamic]) -> Resolved {
        self.spec.resolve(open)
    }

    /// Where every pane and open view is drawn on a window of this size.
    pub fn frame(&self, resolved: &Resolved, width: f64, height: f64, scale: f64) -> Frame {
        let mut frame = Frame::empty();
        let window = Rect { x: 0.0, y: 0.0, w: width, h: height };
        self.place(self.spec.root(), window, resolved, scale, &mut frame);
        frame
    }

    fn place(&self, id: usize, rect: Rect, resolved: &Resolved, scale: f64, frame: &mut Frame) {
        if let Some(dynamic) = resolved.taken_by(id) {
            frame.push_content(Content::Dynamic(dynamic), rect);
            return;
        }
        let node = self.spec.node(id);
        let NodeKind::Split { axis, children } = &node.kind else {
            let NodeKind::Pane(pane) = node.kind else { unreachable!() };
            frame.push_content(Content::Pane(pane), rect);
            return;
        };
        let vertical = *axis == Axis::Columns;
        let extent = if vertical { rect.w } else { rect.h };
        let start = if vertical { rect.x } else { rect.y };
        let fractions = self.fractions(id, extent, scale);
        let gap = |index: usize| match self.is_join(id, index) {
            true => 0.0,
            false => SPLITTER_GAP_POINTS * scale,
        };
        // The bars go down before the children, so an outer boundary is
        // ahead of the ones inside the panes it separates.
        let grab = SPLITTER_GRAB_POINTS * scale;
        let bar = (SPLITTER_POINTS * scale).max(1.0);
        for (index, fraction) in fractions[..children.len() - 1].iter().enumerate() {
            let center = start + extent * fraction;
            let (rule, strip) = match vertical {
                true => (
                    Rect { x: center - bar / 2.0, y: rect.y, w: bar, h: rect.h },
                    Rect { x: center - grab, y: rect.y, w: 2.0 * grab, h: rect.h },
                ),
                false => (
                    Rect { x: rect.x, y: center - bar / 2.0, w: rect.w, h: bar },
                    Rect { x: rect.x, y: center - grab, w: rect.w, h: 2.0 * grab },
                ),
            };
            frame.push_bar(Bar {
                splitter: Splitter { node: id, index },
                rect: rule,
                grab: strip,
                vertical,
                drawn: !self.is_join(id, index),
            });
        }
        for (index, child) in children.iter().enumerate() {
            let from = match index {
                0 => 0.0,
                _ => fractions[index - 1],
            };
            let to = match index + 1 == children.len() {
                true => 1.0,
                false => fractions[index],
            };
            let leading = if index == 0 { 0.0 } else { gap(index - 1) };
            let trailing = if index + 1 == children.len() { 0.0 } else { gap(index) };
            let head = start + extent * from + leading;
            let size = (extent * (to - from) - leading - trailing).max(0.0);
            let child_rect = match vertical {
                true => Rect { x: head, y: rect.y, w: size, h: rect.h },
                false => Rect { x: rect.x, y: head, w: rect.w, h: size },
            };
            self.place(*child, child_rect, resolved, scale, frame);
        }
    }

    /// Whether the boundary is where Folders meets Tags. Those two are one
    /// column of the window with two title bars, so they meet with nothing
    /// between them and no rule drawn.
    fn is_join(&self, id: usize, index: usize) -> bool {
        let NodeKind::Split { children, .. } = &self.spec.node(id).kind else { return false };
        let sides = [children[index], children[index + 1]];
        let mut panes = sides.map(|child| match self.spec.node(child).kind {
            NodeKind::Pane(pane) => Some(pane),
            NodeKind::Split { .. } => None,
        });
        panes.sort_by_key(|pane| pane.map(|pane| pane.name()));
        panes == [Some(Pane::Folders), Some(Pane::Tags)]
    }

    /// Moves a boundary so it follows the pointer, keeping it clear of its
    /// neighbours and of the edges of the split it lives in.
    pub fn drag_to(
        &mut self,
        splitter: Splitter,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale: f64,
    ) {
        let Some(rect) = self.node_rect(splitter.node, width, height, scale) else { return };
        let NodeKind::Split { axis, .. } = self.spec.node(splitter.node).kind else { return };
        let (position, start, extent) = match axis {
            Axis::Columns => (x, rect.x, rect.w),
            Axis::Rows => (y, rect.y, rect.h),
        };
        if extent <= 0.0 {
            return;
        }
        if !self.dragged[splitter.node] {
            let fractions = self.fractions(splitter.node, extent, scale);
            let count = self.splits[splitter.node].len();
            self.splits[splitter.node].copy_from_slice(&fractions[..count]);
        }
        let fractions = &mut self.splits[splitter.node];
        let low = match splitter.index {
            0 => 0.0,
            index => fractions[index - 1],
        } + MIN_SPLIT;
        let high = match fractions.get(splitter.index + 1) {
            Some(next) => *next,
            None => 1.0,
        } - MIN_SPLIT;
        if low > high {
            return;
        }
        fractions[splitter.index] = ((position - start) / extent).clamp(low, high);
        self.dragged[splitter.node] = true;
    }

    /// The rect one node of the tree is given, boundaries and all. The
    /// drag reads it, needing the room the boundary divides and not the
    /// panes on either side of it.
    fn node_rect(&self, id: usize, width: f64, height: f64, scale: f64) -> Option<Rect> {
        let node = self.spec.node(id);
        let Some((parent, index)) = node.parent else {
            return Some(Rect { x: 0.0, y: 0.0, w: width, h: height });
        };
        let rect = self.node_rect(parent, width, height, scale)?;
        let NodeKind::Split { axis, children } = &self.spec.node(parent).kind else { return None };
        let vertical = *axis == Axis::Columns;
        let extent = if vertical { rect.w } else { rect.h };
        let start = if vertical { rect.x } else { rect.y };
        let fractions = self.fractions(parent, extent, scale);
        let gap = |at: usize| match self.is_join(parent, at) {
            true => 0.0,
            false => SPLITTER_GAP_POINTS * scale,
        };
        let from = match index {
            0 => 0.0,
            _ => fractions[index - 1],
        };
        let to = match index + 1 == children.len() {
            true => 1.0,
            false => fractions[index],
        };
        let leading = if index == 0 { 0.0 } else { gap(index - 1) };
        let trailing = if index + 1 == children.len() { 0.0 } else { gap(index) };
        let head = start + extent * from + leading;
        let size = (extent * (to - from) - leading - trailing).max(0.0);
        Some(match vertical {
            true => Rect { x: head, y: rect.y, w: size, h: rect.h },
            false => Rect { x: rect.x, y: head, w: rect.w, h: size },
        })
    }

    /// The boundaries as they are written down: keyed by where the split
    /// is in the tree, so a layout that keeps a split keeps its drag.
    pub fn dragged(&self) -> BTreeMap<String, Vec<f64>> {
        (0..self.spec.nodes().len())
            .filter(|id| self.dragged[*id])
            .map(|id| (self.path(id), self.splits[id].clone()))
            .collect()
    }

    /// Takes boundaries back from a file. A split whose child count has
    /// changed, or whose fractions do not climb through the split, keeps
    /// the panes' own proportions instead.
    pub fn apply_dragged(&mut self, dragged: &BTreeMap<String, Vec<f64>>) {
        for id in 0..self.spec.nodes().len() {
            if self.splits[id].is_empty() {
                continue;
            }
            let Some(fractions) = dragged.get(&self.path(id)) else { continue };
            if fractions.len() != self.splits[id].len() {
                continue;
            }
            if !usable(fractions) {
                continue;
            }
            self.splits[id].clone_from(fractions);
            self.dragged[id] = true;
        }
    }

    /// Resolve default widths at the current scale without allocating per frame.
    fn fractions(&self, id: usize, extent: f64, scale: f64) -> [f64; MAX_BARS] {
        let mut result = [0.0; MAX_BARS];
        result[..self.splits[id].len()].copy_from_slice(&self.splits[id]);
        let NodeKind::Split { axis: Axis::Columns, children } = &self.spec.node(id).kind else {
            return result;
        };
        if self.dragged[id] || extent <= 0.0 {
            return result;
        }
        let fixed: f64 = children.iter().filter_map(|child| self.fixed_widths[*child]).sum();
        let flexible: f64 = children
            .iter()
            .filter(|child| self.fixed_widths[**child].is_none())
            .map(|child| self.spec.weight(*child).0)
            .sum();
        if fixed == 0.0 || flexible == 0.0 {
            return result;
        }
        // In a small window, reserve at least half the split for the mail panes.
        let fixed_extent = (fixed * scale).min(extent * 0.5);
        let mut running = 0.0;
        for (index, child) in children[..children.len() - 1].iter().enumerate() {
            running += match self.fixed_widths[*child] {
                Some(width) => fixed_extent * width / fixed,
                None => (extent - fixed_extent) * self.spec.weight(*child).0 / flexible,
            };
            result[index] = running / extent;
        }
        result
    }

    /// A node's place in the tree, written as the child indices from the
    /// root down: `/` is the root, `/1/0` its second child's first.
    fn path(&self, id: usize) -> String {
        let mut steps = Vec::new();
        let mut at = id;
        while let Some((parent, index)) = self.spec.node(at).parent {
            steps.push(index);
            at = parent;
        }
        steps.reverse();
        let mut path = String::from("/");
        for (written, step) in steps.into_iter().enumerate() {
            if written > 0 {
                path.push('/');
            }
            path.push_str(&step.to_string());
        }
        path
    }
}

fn fixed_width(spec: &Layout, id: usize) -> Option<f64> {
    match &spec.node(id).kind {
        NodeKind::Pane(Pane::Folders | Pane::Tags) => Some(SIDEBAR_WIDTH),
        NodeKind::Pane(_) => None,
        NodeKind::Split { axis, children } => {
            let mut width: f64 = 0.0;
            for child in children {
                let child_width = fixed_width(spec, *child)?;
                width = match axis {
                    Axis::Columns => width + child_width,
                    Axis::Rows => width.max(child_width),
                };
            }
            Some(width)
        }
    }
}

fn same_split(a: &Layout, ai: usize, b: &Layout, bi: usize) -> bool {
    match (&a.node(ai).kind, &b.node(bi).kind) {
        (NodeKind::Pane(a), NodeKind::Pane(b)) => a == b,
        (
            NodeKind::Split { axis: aa, children: ac },
            NodeKind::Split { axis: ba, children: bc },
        ) => {
            aa == ba
                && ac.len() == bc.len()
                && ac.iter().zip(bc).all(|(ai, bi)| same_split(a, *ai, b, *bi))
        }
        _ => false,
    }
}

/// Whether a run of boundaries can divide a split: each one inside it,
/// each clear of the one before, and none of them a number that is not
/// one.
fn usable(fractions: &[f64]) -> bool {
    let mut previous = 0.0;
    for fraction in fractions {
        if !fraction.is_finite() || *fraction < previous + MIN_SPLIT {
            return false;
        }
        previous = *fraction;
    }
    previous + MIN_SPLIT <= 1.0
}

/// The boundaries a split opens with: each child takes the share of the
/// room its panes ask for.
fn even_splits(spec: &Layout, id: usize) -> Vec<f64> {
    let NodeKind::Split { axis, children } = &spec.node(id).kind else { return Vec::new() };
    let weight = |child: &usize| {
        let (width, height) = spec.weight(*child);
        match axis {
            Axis::Columns => width,
            Axis::Rows => height,
        }
    };
    let total: f64 = children.iter().map(weight).sum();
    if total <= 0.0 {
        let count = children.len() as f64;
        return (1..children.len()).map(|index| index as f64 / count).collect();
    }
    let mut running = 0.0;
    let mut fractions = Vec::with_capacity(children.len() - 1);
    for child in &children[..children.len() - 1] {
        running += weight(child) / total;
        fractions.push(running);
    }
    fractions
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 1000.0;
    const HEIGHT: f64 = 800.0;

    #[test]
    fn sidebar_defaults_keep_their_width_when_the_window_grows() {
        for source in [
            "folders | message_list",
            "message_list | tags",
            "( folders / tags ) | message_list | message",
            "message_list / ( folders | tags | message )",
            "message_list | message | ( folders | tags )",
        ] {
            let layouts = layouts(source);
            let resolved = layouts.resolve(&[]);
            for scale in [1.0, 2.0] {
                let small = layouts.frame(&resolved, 1600.0 * scale, HEIGHT * scale, scale);
                let large = layouts.frame(&resolved, 2400.0 * scale, HEIGHT * scale, scale);
                for pane in [Pane::Folders, Pane::Tags] {
                    if let Some(a) = small.rect_of_pane(pane) {
                        let b = large.rect_of_pane(pane).expect("sidebar");
                        assert!((a.w - b.w).abs() < 1e-8, "{source}: {a:?} {b:?}");
                        assert!(a.w < 400.0 * scale);
                    }
                }
                assert!(
                    large.rect_of_pane(Pane::MessageList).unwrap().w
                        > small.rect_of_pane(Pane::MessageList).unwrap().w
                );
            }
            assert!(layouts.dragged().is_empty());
        }
    }

    #[test]
    fn changed_split_discards_old_drag_with_the_same_child_count() {
        let mut layouts = layouts("message_list | message");
        layouts.drag_to(splitter(&layouts, 0), 500.0, 0.0, WIDTH, HEIGHT, 1.0);
        layouts.set_spec(Layout::parse("folders | message_list").unwrap());
        assert!(pane(&layouts, Pane::Folders).w < WIDTH / 3.0);
        assert!(layouts.dragged().is_empty());
    }

    #[test]
    fn nested_sidebar_drag_uses_displayed_geometry_and_survives_reload() {
        let mut layouts = layouts("message / ( folders | message_list )");
        let bar = frame(&layouts, &[]).bars().find(|bar| bar.vertical).unwrap();
        layouts.drag_to(bar.splitter, 350.0, 600.0, WIDTH, HEIGHT, 1.0);
        assert_eq!(pane(&layouts, Pane::Folders).right(), 350.0 - SPLITTER_GAP_POINTS);
        let mut restored = Layouts::new(layouts.spec().clone());
        restored.apply_dragged(&layouts.dragged());
        assert_eq!(pane(&restored, Pane::Folders), pane(&layouts, Pane::Folders));
    }

    #[test]
    fn changing_other_panes_preserves_a_matching_split_drag() {
        let mut layouts = Layouts::default();
        let join = frame(&layouts, &[]).bars().find(|bar| !bar.drawn).unwrap();
        layouts.drag_to(join.splitter, 100.0, 300.0, WIDTH, HEIGHT, 1.0);
        let before = pane(&layouts, Pane::Folders).h;
        layouts.set_spec(Layout::parse("( folders / tags ) | message_list | message").unwrap());
        assert_eq!(pane(&layouts, Pane::Folders).h, before);
        assert_eq!(layouts.dragged().len(), 1);
    }

    #[test]
    fn narrow_windows_keep_sidebar_and_mail_panes_visible() {
        let layouts = layouts("folders | tags | message_list");
        let frame = layouts.frame(&layouts.resolve(&[]), 300.0, HEIGHT, 2.0);
        for (_, rect) in frame.contents() {
            assert!(rect.w > 0.0);
            assert!(rect.x >= 0.0 && rect.right() <= 300.0);
        }
        assert!(frame.rect_of_pane(Pane::MessageList).unwrap().w > 140.0);
    }

    fn layouts(source: &str) -> Layouts {
        Layouts::new(Layout::parse(source).unwrap_or_else(|error| panic!("{source}: {error}")))
    }

    fn frame(layouts: &Layouts, open: &[Dynamic]) -> Frame {
        let resolved = layouts.resolve(open);
        layouts.frame(&resolved, WIDTH, HEIGHT, 1.0)
    }

    /// The boundary a bar divides. Bars are laid down outermost first,
    /// then depth first, which is the order the window draws them in.
    fn splitter(layouts: &Layouts, index: usize) -> Splitter {
        frame(layouts, &[]).bars().nth(index).expect("a bar").splitter
    }

    fn pane(layouts: &Layouts, pane: Pane) -> Rect {
        frame(layouts, &[]).rect_of_pane(pane).unwrap_or_else(|| panic!("{pane:?} is not drawn"))
    }

    /// The sidebar's two panes are one column of the window: Folders ends
    /// exactly where Tags begins, no band of background between them and
    /// no bar drawn, because the Tags title bar is already the join. The
    /// boundary still drags: what went away is what was drawn, not what
    /// the pointer can grab.
    #[test]
    fn folders_and_tags_meet_with_nothing_drawn_between_them() {
        for source in [
            "( folders / tags ) | ( message_list / message )",
            "( folders / tags ) | message_list | message",
        ] {
            let layouts = layouts(source);
            let folders = pane(&layouts, Pane::Folders);
            let tags = pane(&layouts, Pane::Tags);
            assert_eq!(folders.bottom(), tags.y, "{source}: {folders:?} then {tags:?}");
            assert_eq!(folders.x, tags.x);
            assert_eq!(folders.w, tags.w);
            let frame = frame(&layouts, &[]);
            let join = frame
                .splitter_at(folders.x + folders.w / 2.0, folders.bottom())
                .expect("the join still drags");
            assert!(!frame.bars().find(|bar| bar.splitter == join).expect("a bar").drawn);
        }
    }

    /// Where a splitter is drawn, the band around it is a hairline: narrow
    /// enough that the two panes read as one surface with a rule down it,
    /// and narrower than the strip the pointer grabs, which reaches over
    /// the panes so a thin bar is still catchable.
    #[test]
    fn a_drawn_splitter_sits_in_a_band_thinner_than_its_grab_strip() {
        for scale in [1.0, 2.0] {
            let layouts = Layouts::default();
            let resolved = layouts.resolve(&[]);
            let frame = layouts.frame(&resolved, WIDTH, HEIGHT, scale);
            let folders = frame.rect_of_pane(Pane::Folders).expect("folders");
            let list = frame.rect_of_pane(Pane::MessageList).expect("the list");
            let band = list.x - folders.right();
            assert!(band > 0.0, "the panes touch at scale {scale}");
            assert!(band < SPLITTER_GRAB_POINTS * scale, "the band is {band} at scale {scale}");
            let column = frame.splitter_at(folders.right() + band / 2.0, HEIGHT / 2.0);
            let column = column.expect("the sidebar edge is grabbable");
            assert!(frame.bars().find(|bar| bar.splitter == column).expect("a bar").drawn);
        }
    }

    /// A layout is read as it is written: three columns put the message
    /// beside the list, both the full height of the window, with the
    /// sidebar keeping its own column.
    #[test]
    fn three_columns_place_the_message_beside_the_list() {
        let layouts = layouts("( folders / tags ) | message_list | message");
        let list = pane(&layouts, Pane::MessageList);
        let message = pane(&layouts, Pane::Message);
        assert!(list.right() <= message.x, "{list:?} overlaps {message:?}");
        assert_eq!((list.y, list.h), (0.0, HEIGHT));
        assert_eq!((message.y, message.h), (0.0, HEIGHT));
        let folders = pane(&layouts, Pane::Folders);
        let tags = pane(&layouts, Pane::Tags);
        assert!(folders.right() <= list.x);
        assert!(folders.bottom() <= tags.y);
    }

    #[test]
    fn no_two_panes_overlap_in_any_arrangement() {
        for source in [
            "( folders / tags ) | ( message_list / message )",
            "( folders / tags ) | message_list | message",
            "message_list / ( folders | tags | message )",
            "message_list | message | ( folders | tags )",
            "folders / tags / message_list / message",
        ] {
            let layouts = layouts(source);
            let rects: Vec<_> = frame(&layouts, &[]).contents().collect();
            for (index, (one, a)) in rects.iter().enumerate() {
                for (other, b) in rects.iter().skip(index + 1) {
                    let apart = a.right() <= b.x
                        || b.right() <= a.x
                        || a.bottom() <= b.y
                        || b.bottom() <= a.y;
                    assert!(apart, "{source}: {one:?} {a:?} overlaps {other:?} {b:?}");
                }
            }
        }
    }

    /// A boundary drags along the axis of the split it divides, so the
    /// same expression written the other way turns a bar sideways.
    #[test]
    fn a_boundary_drags_along_the_axis_it_divides() {
        let columns = layouts("message_list | message");
        let rows = layouts("message_list / message");
        for (layouts, vertical) in [(&columns, true), (&rows, false)] {
            let frame = frame(layouts, &[]);
            let bar = frame.bars().next().expect("one boundary");
            assert_eq!(bar.vertical, vertical);
            assert!(frame.is_vertical(bar.splitter) == vertical);
        }
    }

    #[test]
    fn every_splitter_is_grabbable_on_its_own_bar() {
        let layouts = layouts("( folders / tags ) | ( message_list / message )");
        let frame = frame(&layouts, &[]);
        for bar in frame.bars() {
            let (x, y) = (bar.rect.x + bar.rect.w / 2.0, bar.rect.y + bar.rect.h / 2.0);
            assert_eq!(frame.splitter_at(x, y), Some(bar.splitter), "{bar:?} at ({x}, {y})");
        }
    }

    /// Where two grab strips cross, the pointer goes to the outer
    /// boundary, the one running the whole way across the window, so the
    /// sidebar's edge stays draggable at every height.
    #[test]
    fn the_outer_boundary_takes_the_pointer_where_strips_cross() {
        let layouts = layouts("( folders / tags ) | ( message_list / message )");
        let frame = frame(&layouts, &[]);
        let column = frame
            .splitter_at(pane(&layouts, Pane::Folders).right(), HEIGHT / 2.0)
            .expect("the sidebar edge");
        let crossing = pane(&layouts, Pane::Folders).bottom();
        assert_eq!(
            frame.splitter_at(pane(&layouts, Pane::Folders).right(), crossing),
            Some(column),
        );
    }

    #[test]
    fn a_boundary_cannot_be_dragged_onto_its_neighbour() {
        let mut layouts = layouts("folders | message_list | message");
        let (first, second) = (splitter(&layouts, 0), splitter(&layouts, 1));
        let root = first.node;
        layouts.drag_to(second, 0.0, 0.0, WIDTH, HEIGHT, 1.0);
        let fractions = layouts.splits[root].clone();
        assert!(fractions[0] + MIN_SPLIT <= fractions[1], "{fractions:?}");
        layouts.drag_to(first, WIDTH, 0.0, WIDTH, HEIGHT, 1.0);
        let fractions = layouts.splits[root].clone();
        assert!(fractions[0] + MIN_SPLIT <= fractions[1], "{fractions:?}");
        assert!(fractions[1] + MIN_SPLIT <= 1.0, "{fractions:?}");
    }

    /// A drag leaves the boundary under the pointer, and the same drag in
    /// a row split moves it up and down instead.
    #[test]
    fn a_drag_puts_the_boundary_under_the_pointer() {
        let mut columns = layouts("message_list | message");
        columns.drag_to(splitter(&columns, 0), 700.0, 400.0, WIDTH, HEIGHT, 1.0);
        assert_eq!(pane(&columns, Pane::MessageList).w, 700.0 - SPLITTER_GAP_POINTS);

        let mut rows = layouts("message_list / message");
        rows.drag_to(splitter(&rows, 0), 700.0, 200.0, WIDTH, HEIGHT, 1.0);
        assert_eq!(pane(&rows, Pane::MessageList).h, 200.0 - SPLITTER_GAP_POINTS);
    }

    /// A view opened over a group takes the room the whole group had, and
    /// the panes under it are not drawn at all.
    #[test]
    fn a_view_over_a_group_takes_the_rooms_of_every_pane_in_it() {
        let layouts = layouts("message_list | message | ( folders | tags ) ? dynamic");
        let closed = frame(&layouts, &[]);
        let folders = closed.rect_of_pane(Pane::Folders).expect("folders");
        let tags = closed.rect_of_pane(Pane::Tags).expect("tags");

        let open = frame(&layouts, &[Dynamic::Links]);
        let links = open.rect_of(Content::Dynamic(Dynamic::Links)).expect("the links");
        assert_eq!(links.x, folders.x);
        assert_eq!(links.right(), tags.right());
        assert_eq!(open.rect_of_pane(Pane::Folders), None);
        assert_eq!(open.rect_of_pane(Pane::Tags), None);
        // The panes beside the group keep what they had.
        assert_eq!(open.rect_of_pane(Pane::Message), closed.rect_of_pane(Pane::Message));
    }

    /// A view over one pane takes that pane's rect and nothing else, so
    /// what the window shows moves without the rest of it shifting.
    #[test]
    fn a_view_over_a_pane_takes_exactly_its_rect() {
        let layouts = Layouts::default();
        let closed = frame(&layouts, &[]);
        let open = frame(&layouts, &[Dynamic::ConfigEditor]);
        let editor = open.rect_of(Content::Dynamic(Dynamic::ConfigEditor)).expect("the editor");
        assert_eq!(Some(editor), closed.rect_of_pane(Pane::Message));
        assert_eq!(open.rect_of_pane(Pane::MessageList), closed.rect_of_pane(Pane::MessageList));
    }

    /// Boundaries are written down against where their split is, so a
    /// layout that keeps a split keeps what was dragged into it, and one
    /// that rearranges around it starts from the panes' proportions.
    #[test]
    fn dragged_boundaries_come_back_where_the_split_is_still_there() {
        let mut layouts = Layouts::default();
        let column = splitter(&layouts, 0);
        layouts.drag_to(column, 400.0, 0.0, WIDTH, HEIGHT, 1.0);
        let dragged = layouts.dragged();
        assert_eq!(dragged.get("/"), Some(&vec![0.4]));

        let mut same = Layouts::default();
        same.apply_dragged(&dragged);
        assert_eq!(same, layouts);

        // Rebuilt around a different arrangement, the root's own drag no
        // longer describes a split of two, and is left behind.
        let mut other = layouts.clone();
        other.set_spec(Layout::parse("folders | tags | message_list | message").expect("parses"));
        assert_eq!(
            other,
            Layouts::new(Layout::parse("folders | tags | message_list | message").expect("parses"))
        );
    }

    /// Fractions a file could hold but a drag could never produce are
    /// dropped, so a hand-edited file cannot fold a pane away.
    #[test]
    fn boundaries_a_drag_could_not_have_made_are_left_alone() {
        let fresh = Layouts::default();
        for nonsense in [vec![0.0], vec![1.0], vec![-0.5], vec![f64::NAN], vec![0.3, 0.2]] {
            let mut layouts = Layouts::default();
            let mut dragged = BTreeMap::new();
            dragged.insert("/".to_string(), nonsense.clone());
            dragged.insert("/1".to_string(), nonsense.clone());
            layouts.apply_dragged(&dragged);
            assert_eq!(layouts, fresh, "{nonsense:?} should have been dropped");
        }
    }

    /// The banner comes off the top of the message list, and nothing in
    /// the frame reaches under it.
    #[test]
    fn the_banner_takes_the_top_of_the_message_list_and_nothing_else() {
        let layouts = layouts("( folders / tags ) | message_list | message");
        let before = frame(&layouts, &[]);
        let mut after = before;
        let banner = after.reserve_banner(20.0).expect("a banner");

        let list_before = before.rect_of_pane(Pane::MessageList).unwrap();
        let list_after = after.rect_of_pane(Pane::MessageList).unwrap();
        assert_eq!(banner, Rect { x: list_before.x, y: list_before.y, w: list_before.w, h: 20.0 });
        assert_eq!(list_after.y, banner.bottom());
        assert_eq!(list_after.bottom(), list_before.bottom());
        assert_eq!(after.banner(), Some(banner));
        assert!(before.banner().is_none());

        for pane in [Pane::Folders, Pane::Tags, Pane::Message] {
            assert_eq!(before.rect_of_pane(pane), after.rect_of_pane(pane), "{pane:?} moved");
        }
        let (x, y) = (banner.x + banner.w / 2.0, banner.y + banner.h / 2.0);
        assert_eq!(after.content_at(x, y), None);
    }

    /// A layout without the list still shows the banner, over the widest
    /// pane at the top.
    #[test]
    fn without_the_list_the_banner_takes_the_widest_top_pane() {
        let layouts = layouts("message / folders");
        let before = frame(&layouts, &[]);
        let mut after = before;
        let banner = after.reserve_banner(20.0).expect("a banner");
        let top = before.rect_of_pane(Pane::Message).unwrap();
        assert_eq!(banner.y, top.y);
        assert_eq!(banner.w, top.w);
        assert_eq!(after.rect_of_pane(Pane::Message).unwrap().y, banner.bottom());
    }

    /// The arrangement the window opens in puts the sidebar in a narrow
    /// column and the list over the message, which is what the panes'
    /// own proportions come to.
    #[test]
    fn the_default_arrangement_opens_with_a_sidebar_down_the_left() {
        let layouts = Layouts::default();
        let folders = pane(&layouts, Pane::Folders);
        let list = pane(&layouts, Pane::MessageList);
        let message = pane(&layouts, Pane::Message);
        assert!(folders.w < list.w, "{folders:?} against {list:?}");
        assert!(list.right() > folders.right());
        assert_eq!(list.x, message.x);
        assert!(list.bottom() <= message.y);
    }
}
