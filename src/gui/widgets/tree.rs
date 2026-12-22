//! A collapsible tree of named paths with counts — folders (`Work/Clients`) and tags.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::rules::badge::CountPaint;
use crate::rules::rules_engine::FolderPaint;

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::super::keys::ListAction;
use super::scrollbar::Scrollbar;
use super::{style, HeaderTail, UiMetrics, clamp_scroll, draw_pane_frame_badged, pane_content, reveal_row, row_at};

/// How much larger than a row's label the disclosure triangle is drawn.
const DISCLOSURE_SCALE: f32 = 1.3;

/// Space between a counter's digits and each end of the pill a rule fills
/// behind them.
const COUNT_PILL_PAD: f64 = 4.0;

fn rgb(color: crate::color::Rgb) -> Color {
    Color::rgb(color.0, color.1, color.2)
}

pub struct TreeRow {
    pub depth: usize,
    pub label: String,
    /// Full path this row stands for.
    pub path: String,
    /// The numbers beside this row, one per counter the sidebar draws, in
    /// the tree's counter order. `None` for structural prefix rows.
    pub counts: Option<Vec<u64>>,
    pub has_children: bool,
    pub collapsed: bool,
    /// This row is a blank line parting the folders above it from the ones
    /// below, not a folder. It carries no path and cannot be selected: the
    /// keys step over it and a click on it is ignored.
    pub separator: bool,
    /// The colors a `file ... color/background` rule gave this row.
    pub paint: FolderPaint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeClick {
    Selected(String),
    StateChanged,
}

#[derive(Default)]
struct Node {
    label: String,
    counts: Option<Vec<u64>>,
    parent: Option<String>,
    children: Vec<String>,
    /// Where this node's path stood in the list it came in: the store hands
    /// the folders over in the order they are to be drawn in, and siblings
    /// keep that order.
    arrival: usize,
    /// The colors a rule gave this row.
    paint: FolderPaint,
}

/// One independently selectable account root and the folders beneath it.
#[derive(Clone)]
pub struct TreeGroup {
    pub key: String,
    pub label: String,
    pub counts: Vec<u64>,
    /// Prepended to displayed folder paths to form opaque selection keys.
    pub key_prefix: String,
    pub entries: Vec<(String, Vec<u64>)>,
    /// Folders of this account a separating rule is drawn above, spelled
    /// the way the tree spells them (`Archive`, `Work/Clients`).
    pub separators: Vec<String>,
    /// Folders a `file ... sort` rule ranks, spelled the same way. These
    /// stay in the order they arrive in: the rule speaks for them, and the
    /// order the reader dragged the rest into does not.
    pub ranked: Vec<String>,
}

/// Rows standing at the top level, under no group: the folders rules file
/// mail into, which name no account and so sit beside the accounts rather
/// than under one.
#[derive(Clone, Default)]
pub struct TreeLoose {
    /// Prepended to displayed folder paths to form opaque selection keys.
    pub key_prefix: String,
    pub entries: Vec<(String, Vec<u64>)>,
    /// Folders here a separating rule is drawn above, spelled the way the
    /// tree spells them.
    pub separators: Vec<String>,
    /// Folders a `file ... sort` rule ranks, spelled the same way.
    pub ranked: Vec<String>,
    /// Folders a `file ... color/background` rule colors, spelled the same
    /// way, with the colors it gave them.
    pub paints: Vec<(String, FolderPaint)>,
}

pub struct TreeView {
    pub title: &'static str,
    pub rows: Vec<TreeRow>,
    pub selected: Option<usize>,
    pub scroll: f64,
    pub scrollbar: Scrollbar,
    /// Shown instead of rows while there are none.
    pub empty_note: &'static str,
    /// Written against the right end of the title bar — the clock the
    /// Folders pane carries.
    badge: Option<String>,
    entries: Vec<(String, Vec<u64>)>,
    groups: Vec<TreeGroup>,
    loose: TreeLoose,
    /// How each counter's number is drawn, in the order the rows list them.
    /// Shorter than a row's numbers when nothing painted them, which is the
    /// tag tree and a sidebar no `count` rule colored.
    paints: Vec<CountPaint>,
    collapsed: HashSet<String>,
    order: Vec<String>,
    /// Node keys a separating rule is drawn above.
    separators: HashSet<String>,
    /// Node keys a rule ranks, which the saved order has no say over.
    ranked: HashSet<String>,
}

impl TreeView {
    pub fn new(title: &'static str, empty_note: &'static str) -> Self {
        TreeView {
            title,
            rows: Vec::new(),
            selected: None,
            scroll: 0.0,
            scrollbar: Scrollbar::new(),
            empty_note,
            loose: TreeLoose::default(),
            badge: None,
            ranked: HashSet::new(),
            entries: Vec::new(),
            groups: Vec::new(),
            paints: Vec::new(),
            collapsed: HashSet::new(),
            order: Vec::new(),
            separators: HashSet::new(),
        }
    }

    /// Sets what the title bar's right end reads, `None` for nothing.
    pub fn set_badge(&mut self, badge: Option<String>) {
        self.badge = badge;
    }

    pub fn set_state(&mut self, collapsed: &[String], order: &[String]) {
        self.collapsed = collapsed.iter().cloned().collect();
        self.order = order.to_vec();
        self.rebuild_rows();
    }

    pub fn collapsed_paths(&self) -> Vec<String> {
        let mut paths = self.collapsed.iter().cloned().collect::<Vec<_>>();
        paths.sort();
        paths
    }

    pub fn order_paths(&self) -> Vec<String> {
        self.order.clone()
    }

    fn content_height(&self, m: &UiMetrics) -> f64 {
        self.rows.len() as f64 * m.row_height
    }

    /// True when the press landed on the scrollbar (and was handled).
    pub fn scrollbar_pressed(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> bool {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.press(&mut self.scroll, x, y, view, height, m.scale)
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.drag(&mut self.scroll, y, view, height, m.scale);
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    /// Rebuilds rows while retaining expansion, order, and surviving selection.
    pub fn set_entries(&mut self, entries: &[(String, u64)]) {
        self.entries =
            entries.iter().map(|(path, count)| (path.clone(), vec![*count])).collect();
        self.groups.clear();
        self.loose = TreeLoose::default();
        self.paints.clear();
        self.rebuild_rows();
    }

    /// How the counters are drawn, in the order every row lists its numbers
    /// in. Set before the entries holding those numbers.
    pub fn set_count_paints(&mut self, paints: &[CountPaint]) {
        self.paints = paints.to_vec();
    }

    /// `loose` holds the rows that belong to no group and are drawn at the
    /// top level beside the group roots.
    pub fn set_grouped_entries(&mut self, groups: &[TreeGroup], loose: &TreeLoose) {
        self.entries.clear();
        self.groups = groups.to_vec();
        self.loose = loose.clone();
        self.separators = groups
            .iter()
            .flat_map(|group| {
                group
                    .separators
                    .iter()
                    .map(|path| format!("{}{path}", group.key_prefix))
            })
            .chain(
                loose.separators.iter().map(|path| format!("{}{path}", loose.key_prefix)),
            )
            .collect();
        self.ranked = groups
            .iter()
            .flat_map(|group| {
                group.ranked.iter().map(|path| format!("{}{path}", group.key_prefix))
            })
            .chain(
                loose.ranked.iter().map(|path| format!("{}{path}", loose.key_prefix)),
            )
            .collect();
        self.rebuild_rows();
    }

    fn nodes(&self) -> BTreeMap<String, Node> {
        let mut nodes = BTreeMap::<String, Node>::new();
        let mut arrived = 0;
        for (path, counts) in &self.entries {
            insert_path(&mut nodes, "", None, path, counts, &mut arrived);
        }
        for (path, counts) in &self.loose.entries {
            insert_path(&mut nodes, &self.loose.key_prefix, None, path, counts, &mut arrived);
        }
        for (path, paint) in &self.loose.paints {
            if let Some(node) = nodes.get_mut(&format!("{}{path}", self.loose.key_prefix)) {
                node.paint = *paint;
            }
        }
        for group in &self.groups {
            arrived += 1;
            nodes.insert(
                group.key.clone(),
                Node {
                    label: group.label.clone(),
                    counts: Some(group.counts.clone()),
                    parent: None,
                    children: Vec::new(),
                    arrival: arrived,
                    paint: FolderPaint::default(),
                },
            );
            for (path, counts) in &group.entries {
                insert_path(
                    &mut nodes,
                    &group.key_prefix,
                    Some(&group.key),
                    path,
                    counts,
                    &mut arrived,
                );
            }
        }
        nodes
    }

    fn rebuild_rows(&mut self) {
        let selected_path = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|row| row.path.clone());
        let nodes = self.nodes();
        let rank = self
            .order
            .iter()
            .enumerate()
            .map(|(i, path)| (path.as_str(), i))
            .collect::<HashMap<_, _>>();
        let mut roots = nodes
            .iter()
            .filter(|(_, node)| node.parent.is_none())
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        sort_paths(&mut roots, &nodes, &rank, &self.ranked);
        let mut rows = Vec::with_capacity(nodes.len());
        for root in roots {
            flatten(
                &root,
                0,
                &nodes,
                &rank,
                &self.ranked,
                &self.collapsed,
                &self.separators,
                &mut rows,
            );
        }
        self.rows = rows;
        self.selected =
            selected_path.and_then(|path| self.rows.iter().position(|row| row.path == path));
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
        focused: bool,
    ) {
        let content = draw_pane_frame_badged(
            canvas,
            text,
            m,
            rect,
            self.title,
            HeaderTail::badge(self.badge.as_deref()),
            style().pane_bg,
        );
        if self.rows.is_empty() {
            let baseline = content.y + m.row_height / 2.0 + m.ascent / 2.0;
            text.draw_text(
                canvas,
                self.empty_note,
                content.x + m.pad,
                baseline,
                m.font_size,
                style().dim_text,
                content,
            );
            return;
        }
        self.scroll = clamp_scroll(self.scroll, self.content_height(m), content.h);
        let gutter = Scrollbar::reserved_width(content, self.content_height(m), m.scale);
        let indent = m.pad * 2.0;
        for (index, row) in self.rows.iter().enumerate() {
            let top = content.y + index as f64 * m.row_height - self.scroll;
            if top + m.row_height < content.y {
                continue;
            }
            if top > content.bottom() {
                break;
            }
            let row_rect = Rect {
                x: content.x,
                y: top,
                w: content.w,
                h: m.row_height,
            };
            if row.separator {
                continue;
            }
            let selected = focused && self.selected == Some(index);
            // The selection highlight is the one fill a row carries; a
            // rule's background gives way to it, so the reader can still
            // see where they stand.
            let ground = match (selected, row.paint.background) {
                (true, _) => Some(style().selected_bg),
                (false, Some(background)) => Some(rgb(background)),
                (false, None) => None,
            };
            if let Some(ground) = ground {
                canvas.fill_rect(
                    Rect {
                        y: row_rect.y.max(content.y),
                        h: row_rect.h.min(row_rect.bottom() - content.y),
                        ..row_rect
                    },
                    ground,
                );
            }
            let baseline = m.baseline_in(top, m.row_height);
            // A rule's color is read against whatever is behind the label,
            // its own fill or the selection, deepened or lit until it does.
            let color = match (row.paint.text, selected, row.counts.is_some()) {
                (Some(color), _, _) => rgb(color).readable_on(ground.unwrap_or(style().pane_bg)),
                (None, true, _) => style().selected_text,
                (None, false, true) => style().text,
                (None, false, false) => style().dim_text,
            };
            let x = content.x + m.pad + row.depth as f64 * indent;
            let label_x = label_left(content.x, row.depth, m);
            if row.has_children {
                // The triangle is the one hit target in the row that is not
                // a word, and at body size it shrinks to a speck. It is
                // drawn a size up in the theme's accent, deepened when the
                // highlight underneath is too pale to carry it.
                let disclosure = if row.collapsed { "▸" } else { "▾" };
                let surface = if selected { style().selected_bg } else { style().pane_bg };
                text.draw_text(
                    canvas,
                    disclosure,
                    x,
                    baseline,
                    m.font_size * DISCLOSURE_SCALE,
                    style().marked_accent.readable_on(surface),
                    content,
                );
            }
            let mut label_clip = content;
            // The numbers read left to right in counter order, so the row
            // is laid out from its right edge backwards: the last counter
            // first, each earlier one placed to the left of it.
            let mut right = content.right() - gutter - m.pad;
            let numbers = row.counts.as_deref().unwrap_or_default();
            for (slot, count) in numbers.iter().enumerate().rev() {
                if *count == 0 {
                    continue;
                }
                let count_text = count.to_string();
                let width = text.measure_weighted(&count_text, m.font_size, selected);
                let paint = self.paints.get(slot).copied().unwrap_or_default();
                let count_x = right - width;
                let surface = if selected { style().selected_bg } else { style().pane_bg };
                if let Some(background) = paint.background {
                    let pill = Rect {
                        x: count_x - COUNT_PILL_PAD,
                        y: (top + (m.row_height - m.ink_height) / 2.0).max(content.y),
                        w: width + COUNT_PILL_PAD * 2.0,
                        h: m.ink_height,
                    };
                    canvas.fill_rect(
                        Rect { h: pill.h.min(content.bottom() - pill.y).max(0.0), ..pill },
                        rgb(background),
                    );
                }
                let digits = match (paint.color, paint.background) {
                    // The rule's color is read against whatever is behind
                    // the digits: its own pill when it asked for one, the
                    // row underneath when it did not.
                    (Some(color), background) => {
                        rgb(color).readable_on(background.map_or(surface, rgb))
                    }
                    // A pill whose rule named no color for the digits takes
                    // the pane's own ground, moved off any fill it sinks
                    // into.
                    (None, Some(background)) => {
                        style().pane_bg.readable_on(rgb(background))
                    }
                    (None, None) if selected => style().selected_text,
                    (None, None) => style().dim_text,
                };
                text.draw_text_weighted(
                    canvas,
                    &count_text,
                    count_x,
                    baseline,
                    m.font_size,
                    digits,
                    content,
                    selected,
                );
                right = count_x
                    - if paint.background.is_some() { COUNT_PILL_PAD } else { 0.0 }
                    - m.pad / 2.0;
            }
            if right < content.right() - gutter - m.pad {
                label_clip.w = (right - label_clip.x).max(0.0);
            }
            text.draw_text_weighted(
                canvas,
                &row.label,
                label_x,
                baseline,
                m.font_size,
                color,
                label_clip,
                selected,
            );
        }
        self.scrollbar.draw(
            canvas,
            content,
            self.scroll,
            self.content_height(m),
            m.scale,
        );
    }

    /// Toggles a disclosure control or selects the clicked row.
    pub fn click(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> Option<TreeClick> {
        let content_top = rect.y + m.header_height;
        if y < content_top || !rect.contains(x, y) {
            return None;
        }
        let index = row_at(y, content_top, self.scroll, m.row_height, self.rows.len())?;
        if self.rows[index].separator {
            return None;
        }
        let disclosure_right = label_left(rect.x, self.rows[index].depth, m);
        if self.rows[index].has_children && x < disclosure_right {
            self.selected = Some(index);
            self.toggle_selected();
            Some(TreeClick::StateChanged)
        } else {
            self.selected = Some(index);
            Some(TreeClick::Selected(self.rows[index].path.clone()))
        }
    }

    pub fn toggle_selected(&mut self) -> bool {
        let expanded = self
            .selected
            .and_then(|index| self.rows.get(index))
            .is_some_and(|row| !row.collapsed);
        self.fold_selected(expanded)
    }

    /// Folds or unfolds the selected row, and returns whether it moved.
    pub fn fold_selected(&mut self, folded: bool) -> bool {
        let Some(row) = self.selected.and_then(|index| self.rows.get(index)) else {
            return false;
        };
        if !row.has_children {
            return false;
        }
        let path = row.path.clone();
        let changed = if folded {
            self.collapsed.insert(path)
        } else {
            self.collapsed.remove(&path)
        };
        if changed {
            self.rebuild_rows();
        }
        changed
    }

    /// Moves the selected folder before/after its sibling and returns whether
    /// it moved. A folder a rule ranks stays where the rule put it: it would
    /// take the drag and be back in its old place on the next refresh.
    pub fn move_selected(&mut self, action: ListAction) -> bool {
        let Some(selected) = self
            .selected
            .and_then(|index| self.rows.get(index))
            .map(|row| row.path.clone())
        else {
            return false;
        };
        if self.ranked.contains(&selected) {
            return false;
        }
        let nodes = self.nodes();
        let parent = nodes.get(&selected).and_then(|node| node.parent.as_ref());
        let siblings = nodes
            .iter()
            .filter(|(_, node)| node.parent.as_ref() == parent)
            .map(|(path, _)| path.clone())
            .collect::<HashSet<_>>();
        let mut ordered = self.all_paths_in_display_order();
        let Some(position) = ordered.iter().position(|path| path == &selected) else {
            return false;
        };
        let target = match action {
            ListAction::PrevRow => ordered[..position]
                .iter()
                .rposition(|path| siblings.contains(path)),
            ListAction::NextRow => ordered[position + 1..]
                .iter()
                .position(|path| siblings.contains(path))
                .map(|i| position + 1 + i),
            ListAction::PageForward
            | ListAction::PageBack
            | ListAction::FirstRow
            | ListAction::LastRow => None,
        };
        let Some(target) = target else { return false };
        ordered.swap(position, target);
        self.order = ordered;
        self.rebuild_rows();
        self.selected = self.rows.iter().position(|row| row.path == selected);
        true
    }

    /// Every selectable path — visible or collapsed — as
    /// (display label, selection key) in display order.
    pub fn all_entries(&self) -> Vec<(String, String)> {
        let nodes = self.nodes();
        self.all_paths_in_display_order()
            .into_iter()
            .map(|path| {
                let mut labels = Vec::new();
                let mut current = Some(&path);
                while let Some(node) = current.map(|path| &nodes[path]) {
                    labels.push(node.label.clone());
                    current = node.parent.as_ref();
                }
                labels.reverse();
                (labels.join("/"), path)
            })
            .collect()
    }

    fn all_paths_in_display_order(&self) -> Vec<String> {
        let nodes = self.nodes();
        let rank = self
            .order
            .iter()
            .enumerate()
            .map(|(i, path)| (path.as_str(), i))
            .collect::<HashMap<_, _>>();
        let mut paths = nodes.keys().cloned().collect::<Vec<_>>();
        paths.sort_by(|left, right| {
            rank.get(left.as_str())
                .copied()
                .unwrap_or(usize::MAX)
                .cmp(&rank.get(right.as_str()).copied().unwrap_or(usize::MAX))
                .then_with(|| left.cmp(right))
        });
        paths
    }

    /// Moves the selection one visible row, keeps it visible, and returns its path.
    pub fn select_relative(
        &mut self,
        action: ListAction,
        rect: Rect,
        m: &UiMetrics,
    ) -> Option<String> {
        if self.rows.is_empty() {
            return None;
        }
        let step = match action {
            ListAction::NextRow => 1,
            ListAction::PrevRow => -1,
            ListAction::PageForward
            | ListAction::PageBack
            | ListAction::FirstRow
            | ListAction::LastRow => return None,
        };
        let index = match self.selected {
            // A blank line is not somewhere the selection can rest, so the
            // step carries on past it and stops where it started when there
            // is nothing selectable left in that direction.
            Some(from) => self.selectable_from(from as i64 + step, step)?,
            None => self.selectable_from(0, 1)?,
        };
        self.selected = Some(index);
        self.scroll_row_into_view(index, rect, m);
        Some(self.rows[index].path.clone())
    }

    /// The first selectable row at or beyond `start`, walking by `step`.
    fn selectable_from(&self, start: i64, step: i64) -> Option<usize> {
        let mut index = start;
        while (0..self.rows.len() as i64).contains(&index) {
            if !self.rows[index as usize].separator {
                return Some(index as usize);
            }
            index += step;
        }
        None
    }

    /// Selects the row `path` names, unfolding whatever hides it and
    /// scrolling it into view. Returns whether a fold was opened, which the
    /// caller persists.
    pub fn select_path(&mut self, path: &str, rect: Rect, m: &UiMetrics) -> bool {
        let nodes = self.nodes();
        if !nodes.contains_key(path) {
            return false;
        }
        let mut unfolded = false;
        let mut ancestor = nodes[path].parent.clone();
        while let Some(current) = ancestor {
            unfolded |= self.collapsed.remove(&current);
            ancestor = nodes[&current].parent.clone();
        }
        if unfolded {
            self.rebuild_rows();
        }
        if let Some(index) = self.rows.iter().position(|row| row.path == path) {
            self.selected = Some(index);
            self.scroll_row_into_view(index, rect, m);
        }
        unfolded
    }

    /// True when the selection sits on the first visible row — the edge
    /// Ctrl-K steps off to reach the tree above.
    pub fn at_first_row(&self) -> bool {
        self.selected.is_some() && self.selected == self.selectable_from(0, 1)
    }

    /// True when the selection sits on the last visible row.
    pub fn at_last_row(&self) -> bool {
        self.selected.is_some()
            && self.selected == self.selectable_from(self.rows.len() as i64 - 1, -1)
    }

    /// Selects the first or last visible row and returns its path.
    pub fn select_edge(&mut self, action: ListAction, rect: Rect, m: &UiMetrics) -> Option<String> {
        let index = match action {
            ListAction::FirstRow => self.selectable_from(0, 1)?,
            ListAction::LastRow => {
                self.selectable_from(self.rows.len() as i64 - 1, -1)?
            }
            ListAction::NextRow
            | ListAction::PrevRow
            | ListAction::PageForward
            | ListAction::PageBack => return None,
        };
        let path = self.rows.get(index)?.path.clone();
        self.selected = Some(index);
        self.scroll_row_into_view(index, rect, m);
        Some(path)
    }

    fn scroll_row_into_view(&mut self, index: usize, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m).h;
        self.scroll = reveal_row(self.scroll, index, m.row_height, view);
    }

    pub fn scroll_by(&mut self, delta: f64, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m).h;
        self.scroll = clamp_scroll(self.scroll - delta, self.content_height(m), view);
    }
}

fn insert_path(
    nodes: &mut BTreeMap<String, Node>,
    key_prefix: &str,
    root_parent: Option<&str>,
    path: &str,
    counts: &[u64],
    arrived: &mut usize,
) {
    let segments = path.split('/').collect::<Vec<_>>();
    for depth in 0..segments.len() {
        let node_path = format!("{key_prefix}{}", segments[..=depth].join("/"));
        let parent = if depth == 0 {
            root_parent.map(str::to_string)
        } else {
            Some(format!("{key_prefix}{}", segments[..depth].join("/")))
        };
        *arrived += 1;
        let arrival = *arrived;
        let node = nodes.entry(node_path.clone()).or_insert_with(|| Node {
            arrival,
            ..Node::default()
        });
        node.label = segments[depth].to_string();
        node.parent = parent.clone();
        if depth + 1 == segments.len() {
            node.counts = Some(counts.to_vec());
        }
        if let Some(parent) = parent {
            let children = &mut nodes.entry(parent).or_default().children;
            if !children.contains(&node_path) {
                children.push(node_path);
            }
        }
    }
}

fn sort_paths(
    paths: &mut [String],
    nodes: &BTreeMap<String, Node>,
    rank: &HashMap<&str, usize>,
    ranked: &HashSet<String>,
) {
    paths.sort_by(|left, right| {
        place(left, nodes, rank, ranked).cmp(&place(right, nodes, rank, ranked))
    });
}

/// Where a row sits among its siblings. A folder a rule ranks takes the
/// place the store handed it over in and leads the ones no rule ranks; the
/// rest go by the order the reader dragged them into, then by that same
/// arrival order, which is name order until a rule says otherwise.
fn place(
    path: &str,
    nodes: &BTreeMap<String, Node>,
    rank: &HashMap<&str, usize>,
    ranked: &HashSet<String>,
) -> (usize, usize, usize) {
    let arrival = nodes[path].arrival;
    match ranked.contains(path) {
        true => (0, 0, arrival),
        false => (1, rank.get(path).copied().unwrap_or(usize::MAX), arrival),
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten(
    path: &str,
    depth: usize,
    nodes: &BTreeMap<String, Node>,
    rank: &HashMap<&str, usize>,
    ranked: &HashSet<String>,
    collapsed: &HashSet<String>,
    separators: &HashSet<String>,
    rows: &mut Vec<TreeRow>,
) {
    let node = &nodes[path];
    let has_children = !node.children.is_empty();
    let is_collapsed = has_children && collapsed.contains(path);
    // A blank line needs something above it to part from — never the pane's
    // first row — and one blank line is the whole gesture, so two folders
    // both asking for one do not open a hole.
    if separators.contains(path)
        && rows.last().is_some_and(|previous| !previous.separator)
    {
        rows.push(TreeRow {
            depth,
            label: String::new(),
            path: String::new(),
            counts: None,
            has_children: false,
            collapsed: false,
            separator: true,
            paint: FolderPaint::default(),
        });
    }
    rows.push(TreeRow {
        depth,
        label: node.label.clone(),
        path: path.to_string(),
        counts: node.counts.clone(),
        has_children,
        collapsed: is_collapsed,
        separator: false,
        paint: node.paint,
    });
    if !is_collapsed {
        let mut children = node.children.clone();
        sort_paths(&mut children, nodes, rank, ranked);
        for child in children {
            flatten(&child, depth + 1, nodes, rank, ranked, collapsed, separators, rows);
        }
    }
}

/// Left edge of a row's label, counted from the pane's left edge. Every row
/// of a depth shares it: the disclosure arrow of a folder that opens is laid
/// in the column to the left of it, so the arrow leaves the labels where a
/// leaf row's label already is.
fn label_left(origin_x: f64, depth: usize, m: &UiMetrics) -> f64 {
    origin_x + m.pad + (depth as f64 + 1.0) * m.pad * 2.0
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::compact_metrics as metrics;
    use super::*;

    /// The disclosure arrow keeps to the column left of the labels: a folder
    /// that opens and a leaf beside it start their names on one column, and
    /// the arrow is hit only left of that column.
    #[test]
    fn a_disclosure_arrow_keeps_to_the_column_left_of_the_labels() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[("Work/Alpha".into(), 1), ("Inbox".into(), 3)]);
        let m = metrics();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
        };
        let folder = tree
            .rows
            .iter()
            .position(|row| row.has_children)
            .expect("Work holds Alpha");
        let leaf = tree
            .rows
            .iter()
            .position(|row| !row.has_children && row.depth == tree.rows[folder].depth)
            .expect("Inbox sits at the depth Work sits at");
        let column = label_left(rect.x, tree.rows[folder].depth, &m);
        assert_eq!(
            column,
            label_left(rect.x, tree.rows[leaf].depth, &m),
            "the folder and the leaf name themselves on one column",
        );
        assert_eq!(
            label_left(rect.x, 1, &m) - column,
            m.pad * 2.0,
            "each depth steps the column by one indent",
        );
        let row_middle = |index: usize| {
            rect.y + m.header_height + index as f64 * m.row_height + m.row_height / 2.0
        };
        assert_eq!(
            tree.click(column - 1.0, row_middle(folder), rect, &m),
            Some(TreeClick::StateChanged),
            "left of the column the arrow takes the click",
        );
        assert_eq!(
            tree.click(column + 1.0, row_middle(folder), rect, &m),
            Some(TreeClick::Selected(tree.rows[folder].path.clone())),
            "the label column selects the row",
        );
    }

    #[test]
    fn structural_prefix_rows_are_clickable() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[("Work/Alpha".into(), 1), ("Work/Beta".into(), 2)]);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
        };
        assert_eq!(
            tree.click(40.0, 34.0, rect, &metrics()),
            Some(TreeClick::Selected("Work".into()))
        );
    }

    #[test]
    fn collapsed_folders_hide_descendants_and_survive_refresh() {
        let mut tree = TreeView::new("Folders", "empty");
        let entries = [("Work/Alpha".into(), 1), ("Work/Beta".into(), 2)];
        tree.set_entries(&entries);
        tree.selected = Some(0);
        assert!(tree.toggle_selected());
        assert_eq!(
            tree.rows
                .iter()
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            vec!["Work"]
        );
        tree.set_entries(&entries);
        assert_eq!(tree.collapsed_paths(), vec!["Work"]);
        assert_eq!(tree.rows.len(), 1);
    }

    #[test]
    fn selecting_a_hidden_path_unfolds_what_covers_it() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[("Work/Clients/Alpha".into(), 1), ("Inbox".into(), 2)]);
        tree.set_state(&["Work".into(), "Work/Clients".into()], &[]);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
        };
        assert!(tree.select_path("Work/Clients/Alpha", rect, &metrics()));
        assert_eq!(
            tree.selected.map(|index| tree.rows[index].path.as_str()),
            Some("Work/Clients/Alpha")
        );
        assert!(tree.collapsed_paths().is_empty());
    }

    #[test]
    fn selecting_a_visible_path_leaves_the_folds_alone() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[("Work/Alpha".into(), 1), ("Inbox".into(), 2)]);
        tree.set_state(&["Work".into()], &[]);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
        };
        assert!(!tree.select_path("Inbox", rect, &metrics()));
        assert_eq!(
            tree.selected.map(|index| tree.rows[index].path.as_str()),
            Some("Inbox")
        );
        assert_eq!(tree.collapsed_paths(), vec!["Work"]);
    }

    #[test]
    fn selected_folder_can_move_among_siblings() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[
            ("Archive".into(), 1),
            ("Inbox".into(), 2),
            ("Sent".into(), 3),
        ]);
        tree.selected = Some(1);
        assert!(tree.move_selected(ListAction::PrevRow));
        assert_eq!(
            tree.rows
                .iter()
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            vec!["Inbox", "Archive", "Sent"]
        );
        let order = tree.order_paths();
        let mut restored = TreeView::new("Folders", "empty");
        restored.set_state(&[], &order);
        restored.set_entries(&[
            ("Archive".into(), 1),
            ("Inbox".into(), 2),
            ("Sent".into(), 3),
        ]);
        assert_eq!(
            restored
                .rows
                .iter()
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            vec!["Inbox", "Archive", "Sent"]
        );
    }

    /// Two counters on one folder read left to right in the order the
    /// rules named them, and a counter nothing matched leaves the ones
    /// beside it where they were: the last counter keeps the right edge
    /// whether or not the first one drew anything.
    #[test]
    fn counters_keep_their_order_and_their_column_from_row_to_row() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let red = (0xff, 0x00, 0x00);
        let blue = (0x00, 0x00, 0xff);
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_count_paints(&[
            CountPaint { color: Some(red), background: None },
            CountPaint { color: None, background: Some(blue) },
        ]);
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:7".into(),
            label: "Personal".into(),
            counts: vec![7, 9],
            key_prefix: "folder:7:".into(),
            entries: vec![
                ("Inbox".into(), vec![2, 1]),
                // Nothing reached the first counter here.
                ("Archive".into(), vec![0, 3]),
            ],
            separators: Vec::new(),
            ranked: Vec::new(),
        }], &TreeLoose::default());

        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 400.0 };
        let mut canvas = Canvas::new(200, 400);
        text.begin_capture();
        tree.draw(&mut canvas, &mut text, &m, rect, true);
        let mut runs = Vec::new();
        text.take_capture(&mut runs);
        let run = |label: &str| {
            runs.iter().find(|run| run.text == label).unwrap_or_else(|| panic!("drew {runs:?}"))
        };

        // Inbox: the first counter's number is left of the second's.
        assert!(run("2").x < run("1").x, "drew {runs:?}");
        // Archive's only number is the second counter's, and it keeps the
        // column the second counter had on the row above.
        let second = run("1").x + run("1").width;
        let alone = run("3").x + run("3").width;
        assert!((second - alone).abs() < 1.0, "drew {runs:?}");

        // The pill the second counter asked for is painted behind it.
        let pixel = |x: f64, y: f64| {
            let index = (y as usize * canvas.width + x as usize) * 4;
            (canvas.pixels[index], canvas.pixels[index + 1], canvas.pixels[index + 2])
        };
        let row = run("1");
        assert_eq!(pixel(row.x - 1.0, row.top + row.height / 2.0), blue, "drew {runs:?}");
        // The first counter named no ground, so the row shows through.
        let plain = run("2");
        assert_ne!(pixel(plain.x - 1.0, plain.top + plain.height / 2.0), blue);
    }

    /// A `file ... background` fills the folder's whole row, and the
    /// selection highlight takes its place while the row is selected.
    #[test]
    fn a_painted_folder_fills_its_row_unless_it_is_selected() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let blue = (0x00, 0x00, 0xff);
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(
            &[],
            &TreeLoose {
                key_prefix: "folder::".into(),
                entries: vec![("Alerts".into(), vec![1]), ("Plain".into(), vec![1])],
                separators: Vec::new(),
                ranked: Vec::new(),
                paints: vec![(
                    "Alerts".into(),
                    FolderPaint { text: Some((0xff, 0x00, 0x00)), background: Some(blue) },
                )],
            },
        );
        assert_eq!(tree.rows[0].paint.background, Some(blue));
        assert_eq!(tree.rows[1].paint, FolderPaint::default());

        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 400.0 };
        let mut canvas = Canvas::new(200, 400);
        let pixel = |canvas: &Canvas, x: f64, y: f64| {
            let index = (y as usize * canvas.width + x as usize) * 4;
            (canvas.pixels[index], canvas.pixels[index + 1], canvas.pixels[index + 2])
        };
        let middle = |run: &crate::gui::font::DrawnText| run.top + run.height / 2.0;

        tree.selected = Some(1);
        text.begin_capture();
        tree.draw(&mut canvas, &mut text, &m, rect, true);
        let mut runs = Vec::new();
        text.take_capture(&mut runs);
        let run = |label: &str| {
            runs.iter().find(|run| run.text == label).unwrap_or_else(|| panic!("drew {runs:?}"))
        };
        // The fill reaches the pane's edge, well left of the label.
        assert_eq!(pixel(&canvas, 1.0, middle(run("Alerts"))), blue, "drew {runs:?}");
        assert_ne!(pixel(&canvas, 1.0, middle(run("Plain"))), blue, "drew {runs:?}");

        tree.selected = Some(0);
        let mut canvas = Canvas::new(200, 400);
        tree.draw(&mut canvas, &mut text, &m, rect, true);
        assert_ne!(pixel(&canvas, 1.0, middle(run("Alerts"))), blue, "drew {runs:?}");
    }

    /// The blank line is a row of its own, so it needs something above it
    /// to part from and two folders asking for one do not open a hole.
    #[test]
    fn a_separator_is_a_blank_row_above_the_folder_it_names() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:Personal".into(),
            label: "Personal".into(),
            counts: vec![3],
            key_prefix: "folder:Personal:".into(),
            entries: vec![("Archive".into(), vec![2]), ("Inbox".into(), vec![1])],
            separators: vec!["Archive".into(), String::new()],
            ranked: Vec::new(),
        }], &TreeLoose::default());

        assert_eq!(
            tree.rows
                .iter()
                .map(|row| if row.separator { "—" } else { row.path.as_str() })
                .collect::<Vec<_>>(),
            vec![
                "account:Personal",
                "—",
                "folder:Personal:Archive",
                "folder:Personal:Inbox",
            ]
        );
    }

    /// The line names a folder, not a position, so reordering the folder
    /// carries it along instead of leaving it where the folder used to be.
    #[test]
    fn a_separator_travels_with_the_folder_it_names() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:Personal".into(),
            label: "Personal".into(),
            counts: vec![0],
            key_prefix: "folder:Personal:".into(),
            entries: vec![("Inbox".into(), vec![0]), ("Archive".into(), vec![0])],
            separators: vec!["Archive".into()],
            ranked: Vec::new(),
        }], &TreeLoose::default());
        tree.set_state(
            &[],
            &[
                "account:Personal".into(),
                "folder:Personal:Archive".into(),
                "folder:Personal:Inbox".into(),
            ],
        );

        assert_eq!(
            tree.rows
                .iter()
                .map(|row| if row.separator { "—" } else { row.path.as_str() })
                .collect::<Vec<_>>(),
            vec![
                "account:Personal",
                "—",
                "folder:Personal:Archive",
                "folder:Personal:Inbox",
            ]
        );
    }

    /// Nothing rests on a blank line: the arrow keys carry across it, a
    /// click on it changes nothing, and the row below it is still the last
    /// row for the sake of stepping out of the pane.
    #[test]
    fn the_selection_steps_over_a_separator_and_never_lands_on_one() {
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 400.0 };
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:Personal".into(),
            label: "Personal".into(),
            counts: vec![0],
            key_prefix: "folder:Personal:".into(),
            entries: vec![("Archive".into(), vec![0]), ("Inbox".into(), vec![0])],
            separators: vec!["Inbox".into()],
            ranked: Vec::new(),
        }], &TreeLoose::default());
        // account, Archive, —, Inbox
        assert!(tree.rows[2].separator);

        tree.selected = Some(1);
        assert_eq!(
            tree.select_relative(ListAction::NextRow, rect, &m).as_deref(),
            Some("folder:Personal:Inbox"),
            "the step crosses the blank line in one press"
        );
        assert!(tree.at_last_row());
        assert_eq!(
            tree.select_relative(ListAction::PrevRow, rect, &m).as_deref(),
            Some("folder:Personal:Archive")
        );

        // A click landing on the blank line leaves the selection alone.
        let separator_y = m.header_height + 2.5 * m.row_height;
        assert_eq!(tree.click(50.0, separator_y, rect, &m), None);
        assert_eq!(tree.selected, Some(1));
    }

    /// Dragging one folder saves the whole tree's order, so the saved
    /// order names folders the reader never placed on purpose. A rule
    /// ranking a folder speaks for it, and the saved order does not.
    #[test]
    fn a_ranked_folder_keeps_the_order_it_arrived_in() {
        let mut tree = TreeView::new("Folders", "empty");
        let sorted = |tree: &TreeView| {
            tree.rows.iter().map(|row| row.path.clone()).collect::<Vec<_>>()
        };
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:7".into(),
            label: "Personal".into(),
            counts: vec![0],
            key_prefix: "folder:7:".into(),
            // The store hands the ranked folders over busiest first, and
            // `Archive` after them: it ranks nothing.
            entries: vec![
                ("GH/zoo".into(), vec![3]),
                ("GH/ant".into(), vec![1]),
                ("Archive".into(), vec![0]),
            ],
            separators: Vec::new(),
            ranked: vec!["GH/zoo".into(), "GH/ant".into()],
        }], &TreeLoose::default());
        // What an earlier drag left behind: everything, in name order.
        tree.set_state(
            &[],
            &[
                "account:7".into(),
                "folder:7:Archive".into(),
                "folder:7:GH".into(),
                "folder:7:GH/ant".into(),
                "folder:7:GH/zoo".into(),
            ],
        );

        assert_eq!(
            sorted(&tree),
            vec![
                "account:7",
                // `Archive` and `GH` are ranked by nothing, so the saved
                // order still places them.
                "folder:7:Archive",
                "folder:7:GH",
                "folder:7:GH/zoo",
                "folder:7:GH/ant",
            ]
        );

        // And the reader cannot drag a ranked folder out of that order.
        tree.selected = Some(3);
        assert!(!tree.move_selected(ListAction::NextRow));
        assert_eq!(sorted(&tree)[3], "folder:7:GH/zoo");
    }

    #[test]
    fn grouped_folder_state_uses_opaque_account_scoped_keys() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(&[TreeGroup {
            key: "account:7".into(),
            label: "Personal".into(),
            counts: vec![3],
            key_prefix: "folder:7:".into(),
            entries: vec![("Work/Alpha".into(), vec![1]), ("Work/Beta".into(), vec![2])],
            separators: Vec::new(),
            ranked: Vec::new(),
        }], &TreeLoose::default());

        assert_eq!(
            tree.rows
                .iter()
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "account:7",
                "folder:7:Work",
                "folder:7:Work/Alpha",
                "folder:7:Work/Beta"
            ]
        );
        tree.selected = Some(1);
        assert!(tree.toggle_selected());
        assert_eq!(tree.collapsed_paths(), vec!["folder:7:Work"]);
        assert_eq!(
            tree.rows
                .iter()
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            vec!["account:7", "folder:7:Work"]
        );
    }

    #[test]
    fn relative_selection_moves_and_scrolls_through_visible_rows() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[
            ("Archive".into(), 1),
            ("Inbox".into(), 2),
            ("Sent".into(), 3),
        ]);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 44.0,
        };
        assert_eq!(
            tree.select_relative(ListAction::NextRow, rect, &metrics())
                .as_deref(),
            Some("Archive")
        );
        assert_eq!(
            tree.select_relative(ListAction::NextRow, rect, &metrics())
                .as_deref(),
            Some("Inbox")
        );
        assert!(tree.scroll > 0.0);
    }

    #[test]
    fn folding_and_unfolding_report_only_real_changes() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_entries(&[("Work/Alpha".into(), 1)]);
        tree.selected = Some(0);
        assert!(!tree.fold_selected(false));
        assert!(tree.fold_selected(true));
        assert!(!tree.fold_selected(true));
        assert_eq!(tree.collapsed_paths(), vec!["Work"]);
        assert!(tree.fold_selected(false));
        assert!(tree.collapsed_paths().is_empty());
        // A leaf has nothing to fold.
        tree.selected = Some(1);
        assert!(!tree.fold_selected(true));
    }

    #[test]
    fn edge_selection_jumps_to_the_ends_of_the_visible_rows() {
        let mut tree = TreeView::new("Folders", "empty");
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 44.0 };
        assert_eq!(tree.select_edge(ListAction::LastRow, rect, &metrics()), None);
        tree.set_entries(&[
            ("Archive".into(), 1),
            ("Inbox".into(), 2),
            ("Sent".into(), 3),
        ]);
        assert_eq!(
            tree.select_edge(ListAction::LastRow, rect, &metrics())
                .as_deref(),
            Some("Sent")
        );
        assert!(tree.at_last_row());
        assert_eq!(
            tree.select_edge(ListAction::FirstRow, rect, &metrics())
                .as_deref(),
            Some("Archive")
        );
        assert!(tree.at_first_row());
        assert_eq!(tree.scroll, 0.0);
    }
    /// A filed folder belongs to no account, so it stands at the top level
    /// beside the account roots and nests its own path there.
    #[test]
    fn filed_folders_stand_beside_the_accounts() {
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(
            &[TreeGroup {
                key: "account:Personal".into(),
                label: "Personal".into(),
                counts: vec![0],
                key_prefix: "folder:Personal:".into(),
                entries: vec![("Inbox".into(), vec![0])],
                separators: Vec::new(),
                ranked: Vec::new(),
            }],
            &TreeLoose {
                key_prefix: "folder::".into(),
                separators: Vec::new(),
                // The store hands them over in path order.
                entries: vec![("GH/acme".into(), vec![1]), ("Unread".into(), vec![3])],
                ranked: Vec::new(),
                paints: Vec::new(),
            },
        );

        let paths = tree.rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>();
        assert_eq!(
            paths,
            vec!["folder::GH", "folder::GH/acme", "folder::Unread", "account:Personal", "folder:Personal:Inbox"]
        );
        let unread = tree.rows.iter().find(|row| row.path == "folder::Unread").expect("the row");
        assert_eq!(unread.depth, 0);
        assert_eq!(unread.counts, Some(vec![3]));
    }

    /// The list names folder paths, not rows of one account, so one entry
    /// draws its line above that folder in every account holding one and
    /// among the filed folders.
    #[test]
    fn a_separator_reaches_the_folder_in_every_account_and_among_the_filed() {
        let group = |name: &str| TreeGroup {
            key: format!("account:{name}"),
            label: name.into(),
            counts: vec![0],
            key_prefix: format!("folder:{name}:"),
            entries: vec![("Archive".into(), vec![0]), ("Inbox".into(), vec![0])],
            separators: vec!["Archive".into(), "Important".into()],
            ranked: Vec::new(),
        };
        let mut tree = TreeView::new("Folders", "empty");
        tree.set_grouped_entries(
            &[group("Fastmail"), group("GMail")],
            &TreeLoose {
                key_prefix: "folder::".into(),
                entries: vec![("Important".into(), vec![2])],
                separators: vec!["Archive".into(), "Important".into()],
                ranked: Vec::new(),
                paints: Vec::new(),
            },
        );

        assert_eq!(
            tree.rows
                .iter()
                .map(|row| if row.separator { "—" } else { row.path.as_str() })
                .collect::<Vec<_>>(),
            vec![
                "folder::Important",
                "account:Fastmail",
                "—",
                "folder:Fastmail:Archive",
                "folder:Fastmail:Inbox",
                "account:GMail",
                "—",
                "folder:GMail:Archive",
                "folder:GMail:Inbox",
            ]
        );
    }
}
