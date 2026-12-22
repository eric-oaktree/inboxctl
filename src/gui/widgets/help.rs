//! The help browser: a topic list on the left, the topic rendered on the
//! right.
//!
//! The topics are Markdown. `pulldown-cmark` turns one into a flat list of
//! [`Block`]s — headings, paragraphs, list items, fenced code, quotes,
//! rules and tables — and a layout pass turns those into positioned lines
//! of colored text. The pass is the expensive half, so its result is kept
//! and reused until the topic, the pane width or the font size changes;
//! scrolling and repainting only walk the lines it produced.
//!
//! The UI font is loaded in one weight, so structure is carried by color,
//! size and indentation rather than by bold and italic faces.

use std::ops::Range;

use pulldown_cmark::{
    CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use crate::gui::draw::{Canvas, Color, Rect};
use crate::gui::font::TextRenderer;
use crate::gui::help::{search_hint, topics, Topic};
use crate::gui::keys::{KeyFlow, KeyPress};

use super::editor::Measure;
use super::scrollbar::Scrollbar;
use super::text_input::{TextInput, TextInputAction};
use super::{
    clamp_scroll, draw_pane_frame, draw_pane_frame_badged, pane_content, row_at, HeaderTail,
    UiMetrics, style,
};
use winit::keyboard::NamedKey;
use crate::labels::panes as lb;

/// Sidebar width as a share of the window, and the logical-pixel bounds it
/// is held to so the topic keeps a readable measure at either extreme.
const SIDEBAR_SHARE: f64 = 0.26;
const SIDEBAR_MIN: f64 = 130.0;
const SIDEBAR_MAX: f64 = 240.0;

/// Font size of a heading relative to body text, by level.
const HEADING_SCALE: [f32; 6] = [1.6, 1.32, 1.16, 1.06, 1.0, 1.0];

/// How far one nesting level of list or quote indents, in `pad`s.
const INDENT_PADS: f64 = 2.0;

/// Room a line takes, as a multiple of the font's own line height. Prose
/// gets air between its lines; a code block's lines belong together and
/// get less.
const LINE_SPACING: f64 = 1.4;
const CODE_SPACING: f64 = 1.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanStyle {
    Normal,
    Strong,
    Emphasis,
    Code,
    Link,
}

impl SpanStyle {
    fn color(self) -> Color {
        match self {
            SpanStyle::Normal => style().text,
            SpanStyle::Strong => style().doc_strong,
            SpanStyle::Emphasis => style().doc_emphasis,
            SpanStyle::Code => style().doc_code,
            SpanStyle::Link => style().link,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Span {
    text: String,
    style: SpanStyle,
    /// Where a link points, kept beside the style so the run can be
    /// followed as well as colored.
    link: Option<String>,
}

impl Span {
    /// An unlinked run of one style. The parser builds its spans inline,
    /// with the link it carries; only tests reach for a bare one.
    #[cfg(test)]
    fn new(text: &str, style: SpanStyle) -> Self {
        Span { text: text.to_string(), style, link: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum BlockKind {
    Heading(u8),
    Paragraph,
    /// A fenced or indented code block; `spans` is unused and `lines` holds
    /// the source lines, which are never wrapped.
    Code,
    Rule,
    Table,
}

#[derive(Debug, Clone, PartialEq)]
struct Block {
    kind: BlockKind,
    /// List/quote nesting, in levels.
    indent: usize,
    quoted: bool,
    /// The bullet or number a list item leads with.
    marker: Option<String>,
    spans: Vec<Span>,
    lines: Vec<String>,
    /// `Table` only: the header row, then the body rows, each a row of
    /// cells.
    cells: Vec<Vec<Vec<Span>>>,
}

impl Block {
    fn new(kind: BlockKind, indent: usize, quoted: bool) -> Self {
        Block {
            kind,
            indent,
            quoted,
            marker: None,
            spans: Vec::new(),
            lines: Vec::new(),
            cells: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.spans.iter().all(|span| span.text.trim().is_empty())
            && self.lines.is_empty()
            && self.cells.is_empty()
            && self.marker.is_none()
            && !matches!(self.kind, BlockKind::Rule)
    }
}

/// A parsed topic.
#[derive(Debug, Default, PartialEq)]
struct Doc {
    blocks: Vec<Block>,
}

fn parse(source: &str) -> Doc {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut builder = Builder::default();
    for event in Parser::new_ext(source, options) {
        builder.event(event);
    }
    builder.finish()
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    current: Option<Block>,
    styles: Vec<SpanStyle>,
    /// Destinations of the links open around the text being read.
    links: Vec<String>,
    /// One entry per open list; `Some(n)` counts an ordered one.
    lists: Vec<Option<u64>>,
    quotes: usize,
    marker: Option<String>,
    /// Set between `Start(Table)` and its end; cells accumulate in `row`.
    table: Option<Block>,
    row: Vec<Vec<Span>>,
    cell: Vec<Span>,
    in_cell: bool,
}

impl Builder {
    fn style(&self) -> SpanStyle {
        self.styles.last().copied().unwrap_or(SpanStyle::Normal)
    }

    /// The link the text being read sits inside, if any. A code span
    /// written inside a link is part of the link.
    fn link(&self) -> Option<String> {
        self.links.last().cloned()
    }

    fn open(&mut self, kind: BlockKind) {
        self.flush();
        let mut block = Block::new(kind, self.lists.len(), self.quotes > 0);
        block.marker = self.marker.take();
        self.current = Some(block);
    }

    fn flush(&mut self) {
        if let Some(block) = self.current.take()
            && !block.is_empty()
        {
            self.blocks.push(block);
        }
    }

    fn push_text(&mut self, text: &str) {
        let style = self.style();
        let link = self.link();
        if self.in_cell {
            push_span(&mut self.cell, text, style, link);
            return;
        }
        let Some(block) = &mut self.current else { return };
        if block.kind == BlockKind::Code {
            block.lines.extend(text.lines().map(str::to_string));
        } else {
            push_span(&mut block.spans, text, style, link);
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(Tag::Paragraph) => {
                // A tight list item already opened a block for its text.
                if self.current.is_none() {
                    self.open(BlockKind::Paragraph);
                }
            }
            Event::End(TagEnd::Paragraph) => self.flush(),
            Event::Start(Tag::Heading { level, .. }) => {
                self.open(BlockKind::Heading(heading_level(level)));
            }
            Event::End(TagEnd::Heading(_)) => self.flush(),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_) | CodeBlockKind::Indented)) => {
                self.open(BlockKind::Code);
            }
            Event::End(TagEnd::CodeBlock) => self.flush(),
            Event::Start(Tag::List(start)) => {
                self.flush();
                self.lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                self.flush();
                self.lists.pop();
            }
            Event::Start(Tag::Item) => {
                self.flush();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}.");
                        *number += 1;
                        marker
                    }
                    _ => "•".to_string(),
                });
                self.open(BlockKind::Paragraph);
            }
            Event::End(TagEnd::Item) => self.flush(),
            Event::Start(Tag::BlockQuote(_)) => {
                self.flush();
                self.quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            Event::Start(Tag::Table(_)) => {
                self.flush();
                self.table = Some(Block::new(BlockKind::Table, self.lists.len(), self.quotes > 0));
            }
            Event::End(TagEnd::Table) => {
                if let Some(table) = self.table.take()
                    && !table.cells.is_empty()
                {
                    self.blocks.push(table);
                }
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => self.row.clear(),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                let row = std::mem::take(&mut self.row);
                if let Some(table) = &mut self.table {
                    table.cells.push(row);
                }
            }
            Event::Start(Tag::TableCell) => {
                self.cell.clear();
                self.in_cell = true;
            }
            Event::End(TagEnd::TableCell) => {
                self.in_cell = false;
                self.row.push(std::mem::take(&mut self.cell));
            }
            Event::Start(Tag::Strong) => self.styles.push(SpanStyle::Strong),
            Event::Start(Tag::Emphasis) => self.styles.push(SpanStyle::Emphasis),
            Event::Start(Tag::Link { dest_url, .. }) => {
                self.styles.push(SpanStyle::Link);
                self.links.push(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                self.styles.pop();
                self.links.pop();
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis) => {
                self.styles.pop();
            }
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) => {
                self.styles.push(SpanStyle::Code);
                self.push_text(&text);
                self.styles.pop();
            }
            Event::SoftBreak | Event::HardBreak => self.push_text(" "),
            Event::Rule => {
                self.flush();
                self.blocks.push(Block::new(BlockKind::Rule, 0, false));
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Doc {
        self.flush();
        Doc { blocks: self.blocks }
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Appends to the run already there when the style matches, so a paragraph
/// is a handful of spans rather than one per parser event.
fn push_span(spans: &mut Vec<Span>, text: &str, style: SpanStyle, link: Option<String>) {
    if text.is_empty() {
        return;
    }
    match spans.last_mut() {
        Some(last) if last.style == style && last.link == link => last.text.push_str(text),
        _ => spans.push(Span { text: text.to_string(), style, link }),
    }
}

/// One drawn run of same-styled text on a line.
#[derive(Debug, Clone, PartialEq)]
struct Seg {
    text: String,
    x: f64,
    size: f32,
    color: Color,
    /// Byte offset of this run in its line's `text`, filled in by [`Lines`].
    start: usize,
    /// Where clicking this run goes, for a run that came from a link.
    link: Option<String>,
}

/// A rule, a code background or a quote bar drawn behind a line.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Deco {
    Rule { x: f64, w: f64 },
    Code { x: f64, w: f64 },
    Quote { x: f64 },
}

#[derive(Debug, Clone, PartialEq)]
struct LineBox {
    /// Top of the line, from the start of the topic.
    y: f64,
    height: f64,
    /// Baseline within the line.
    baseline: f64,
    segs: Vec<Seg>,
    deco: Option<Deco>,
    /// The line as selectable text, with `Seg::start` indexing into it. A
    /// run that starts clear of where the last one ended — a list marker,
    /// a table column — is separated by one space, so a copied row does
    /// not run together.
    text: String,
    /// The block of the parsed topic the line came from, which is how a
    /// section named in the sidebar finds its place on the page.
    block: usize,
}

/// Collects laid-out lines, giving each the text its runs spell.
struct Lines<'a> {
    out: Vec<LineBox>,
    measure: &'a dyn Measure,
    /// The block the lines being pushed came from, so the sidebar can find
    /// where on the page a section starts.
    block: usize,
}

impl<'a> Lines<'a> {
    fn new(measure: &'a dyn Measure) -> Self {
        Lines { out: Vec::new(), measure, block: 0 }
    }

    /// Names the block the pushes that follow belong to.
    fn at_block(&mut self, block: usize) {
        self.block = block;
    }

    fn push(&mut self, y: f64, height: f64, baseline: f64, mut segs: Vec<Seg>, deco: Option<Deco>) {
        let mut text = String::new();
        let mut pen = 0.0;
        for seg in &mut segs {
            let gap = self.measure.measure_str(" ", seg.size) / 2.0;
            if !text.is_empty() && seg.x > pen + gap {
                text.push(' ');
            }
            seg.start = text.len();
            text.push_str(&seg.text);
            pen = seg.x + self.measure.measure_str(&seg.text, seg.size);
        }
        self.out.push(LineBox { y, height, baseline, segs, deco, text, block: self.block });
    }
}

/// A place in a laid-out topic: a line, and a byte offset into its text.
/// Ordered down the page, so a drag either way names the same range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    line: usize,
    offset: usize,
}

/// Where `offset` sits along the line, in pixels from the text's left edge.
/// An offset in the space between two runs resolves to the start of the
/// second.
fn x_at(line: &LineBox, offset: usize, measure: &dyn Measure) -> f64 {
    let Some(first) = line.segs.first() else { return 0.0 };
    if offset <= first.start {
        return first.x;
    }
    for seg in &line.segs {
        if offset <= seg.start + seg.text.len() {
            let inside = offset.saturating_sub(seg.start).min(seg.text.len());
            if !seg.text.is_char_boundary(inside) {
                return seg.x;
            }
            return seg.x + measure.measure_str(&seg.text[..inside], seg.size);
        }
    }
    let last = line.segs.last().expect("the line has a first run");
    last.x + measure.measure_str(&last.text, last.size)
}

/// The character boundary nearest `x` along the line.
fn offset_at(line: &LineBox, x: f64, measure: &dyn Measure) -> usize {
    let Some(first) = line.segs.first() else { return 0 };
    if x <= first.x {
        return first.start;
    }
    for seg in &line.segs {
        let width = measure.measure_str(&seg.text, seg.size);
        if x >= seg.x + width {
            continue;
        }
        let mut best = seg.start;
        let mut best_distance = (x - seg.x).abs();
        for (byte, _) in seg.text.char_indices().skip(1) {
            let at = seg.x + measure.measure_str(&seg.text[..byte], seg.size);
            if (x - at).abs() < best_distance {
                best_distance = (x - at).abs();
                best = seg.start + byte;
            }
        }
        if (x - (seg.x + width)).abs() < best_distance {
            best = seg.start + seg.text.len();
        }
        return best;
    }
    line.text.len()
}

/// A laid-out topic, and what it was laid out for.
struct Laid {
    topic: usize,
    width: f64,
    font_size: f32,
    lines: Vec<LineBox>,
    height: f64,
}

/// A topic as the browser holds it: the sidebar's name, the file a link
/// naming it resolves to, and the parsed page.
struct Entry {
    title: &'static str,
    file: Option<&'static str>,
    doc: Doc,
    /// Everything the page says, run together, which is what a search
    /// reads to tell whether a topic it is not showing holds the query.
    text: String,
    /// The page's own sections, in the order it writes them.
    sections: Vec<Section>,
}

/// A second-level heading of a topic, as the sidebar lists it under the
/// topic's name.
#[derive(Debug, Clone, PartialEq)]
struct Section {
    title: String,
    /// The heading's block, which is what a laid-out line names.
    block: usize,
}

/// The sections of a parsed topic: its second-level headings. The first
/// level is the page's own title, which the sidebar already carries, and
/// the levels under the second are too many to list beside it.
fn sections(doc: &Doc) -> Vec<Section> {
    doc.blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.kind == BlockKind::Heading(2))
        .map(|(block, heading)| Section {
            title: heading.spans.iter().map(|span| span.text.as_str()).collect(),
            block,
        })
        .collect()
}

/// A row of the sidebar: a topic, or one section of the open topic, which
/// is the only topic whose sections are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Topic(usize),
    Section(usize),
}

/// A parsed topic as one run of text, its blocks and cells separated by
/// newlines.
fn doc_text(doc: &Doc) -> String {
    let mut out = String::new();
    for block in &doc.blocks {
        for span in &block.spans {
            out.push_str(&span.text);
        }
        for line in &block.lines {
            out.push_str(line);
            out.push('\n');
        }
        for row in &block.cells {
            for cell in row {
                for span in cell {
                    out.push_str(&span.text);
                }
                out.push(' ');
            }
        }
        out.push('\n');
    }
    out
}

/// A search running over the documentation.
struct Search {
    input: TextInput,
    /// What the query covers, down the page: a laid-out line, and the
    /// bytes of its text.
    hits: Vec<(usize, Range<usize>)>,
    /// Which hit the keys are on, as an index into `hits`.
    current: Option<usize>,
    /// The layout the hits were found in. A fresh one renumbers the lines
    /// under them, so they are found again.
    generation: u64,
    /// The topic and place the search started from, to go back to when it
    /// is called off.
    origin: (usize, f64),
}

impl Search {
    /// The query as a regular expression: a literal, and case-insensitive
    /// until the query itself carries a capital.
    fn pattern(&self) -> Option<regex::Regex> {
        let query = self.input.text();
        if query.is_empty() {
            return None;
        }
        regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(!query.chars().any(char::is_uppercase))
            .build()
            .ok()
    }

    /// The bar's left half: the query with the caret written into it.
    fn written(&self) -> String {
        let text = self.input.text();
        let byte = text
            .char_indices()
            .nth(self.input.cursor())
            .map_or(text.len(), |(byte, _)| byte);
        let (left, right) = text.split_at(byte);
        lb::help_search(left, right)
    }

    /// The bar's right half: which hit of how many, or why there is none.
    fn count(&self) -> String {
        match self.current {
            Some(index) => format!("{}/{}", index + 1, self.hits.len()),
            None if self.input.text().is_empty() => String::new(),
            None => lb::HELP_NO_MATCHES.to_string(),
        }
    }
}

pub struct HelpView {
    entries: Vec<Entry>,
    selected: usize,
    scroll: f64,
    scrollbar: Scrollbar,
    laid: Option<Laid>,
    /// Counts the layout passes, so a search can tell whether the lines
    /// its hits name are still the lines on screen.
    generation: u64,
    /// Where a drag began and where it has reached; the pair is ordered
    /// on use, not on capture.
    selection: Option<(Spot, Spot)>,
    /// True between the press and the release of a selecting drag.
    selecting: bool,
    /// The section of the open topic the sidebar marks: the one the page
    /// is scrolled into, or the one just gone to. `None` above the first.
    section: Option<usize>,
    /// The search bar, while one is up.
    search: Option<Search>,
    /// Whether the idle title bar names the key that starts a search.
    /// The documentation says so; the About window has nothing to search.
    search_hinted: bool,
}

/// What a click on a link came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Followed {
    /// No link under the click, or a drag that ended over one.
    Nothing,
    /// Another topic is now showing.
    Topic,
    /// A destination that is no topic: a URL, or a name the caller
    /// answers itself. The view leaves it to the caller.
    Link(String),
}

impl HelpView {
    /// The documentation: the topics under `docs/`, and the key list as
    /// `keymap` binds it.
    pub fn new(keymap: &crate::gui::keys::Keymap) -> Self {
        let mut view = Self::with_topics(topics(keymap));
        view.search_hinted = true;
        view
    }

    /// A browser over any set of pages; the About window is one.
    pub fn with_topics(topics: Vec<Topic>) -> Self {
        let entries = topics
            .into_iter()
            .map(|Topic { title, file, source }| {
                let doc = parse(&source);
                let text = doc_text(&doc);
                let sections = sections(&doc);
                Entry { title, file, doc, text, sections }
            })
            .collect();
        HelpView {
            entries,
            selected: 0,
            scroll: 0.0,
            scrollbar: Scrollbar::new(),
            laid: None,
            generation: 0,
            selection: None,
            selecting: false,
            section: None,
            search: None,
            search_hinted: false,
        }
    }

    /// The title-bar badge while no search is up: the key that starts one,
    /// on a browser that has something to search.
    fn idle_badge(&self) -> Option<&'static str> {
        self.search_hinted.then(search_hint)
    }

    fn sidebar_width(rect: Rect, m: &UiMetrics) -> f64 {
        (rect.w * SIDEBAR_SHARE)
            .clamp(SIDEBAR_MIN * m.scale, SIDEBAR_MAX * m.scale)
            .min(rect.w / 2.0)
            .round()
    }

    fn sidebar_rect(rect: Rect, m: &UiMetrics) -> Rect {
        Rect { w: Self::sidebar_width(rect, m), ..rect }
    }

    fn body_rect(rect: Rect, m: &UiMetrics) -> Rect {
        let width = Self::sidebar_width(rect, m);
        Rect { x: rect.x + width, w: (rect.w - width).max(0.0), ..rect }
    }

    /// The text area inside the body pane, scrollbar space already taken off.
    fn text_rect(rect: Rect, m: &UiMetrics) -> Rect {
        let content = pane_content(Self::body_rect(rect, m), m);
        Rect {
            x: content.x + m.pad * 2.0,
            y: content.y + m.pad,
            w: (content.w - m.pad * 4.0).max(1.0),
            h: (content.h - m.pad * 2.0).max(0.0),
        }
    }

    /// Lays the selected topic out for this width, reusing the previous
    /// pass when nothing it depended on has changed.
    fn ensure_laid(&mut self, width: f64, m: &UiMetrics, measure: &dyn Measure) -> &Laid {
        let stale = match &self.laid {
            Some(laid) => {
                laid.topic != self.selected
                    || (laid.width - width).abs() > 0.5
                    || laid.font_size != m.font_size
            }
            None => true,
        };
        if stale {
            // Line numbers are what a selection is made of; a fresh layout
            // renumbers them.
            self.selection = None;
            self.generation += 1;
            let doc = &self.entries[self.selected].doc;
            let (lines, height) = layout(doc, width, m, measure);
            self.laid = Some(Laid {
                topic: self.selected,
                width,
                font_size: m.font_size,
                lines,
                height,
            });
        }
        self.laid.as_ref().expect("just laid out")
    }

    fn content_height(&mut self, rect: Rect, m: &UiMetrics, measure: &dyn Measure) -> f64 {
        let width = Self::text_rect(rect, m).w;
        self.ensure_laid(width, m, measure).height
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) {
        self.draw_sidebar(canvas, text, m, rect);

        let body = Self::body_rect(rect, m);
        let view = Self::text_rect(rect, m);
        let height = self.content_height(rect, m, text);
        self.refind();
        let title = self.entries[self.selected].title;
        // The title bar carries the search: the query at the left of the
        // bar's tail, how far through the hits it is at the right. With
        // none up it names the key that starts one.
        let (written, count) = match &self.search {
            Some(search) => (search.written(), search.count()),
            None => (String::new(), String::new()),
        };
        let tail = match &self.search {
            Some(_) => HeaderTail {
                note: Some(&written),
                badge: (!count.is_empty()).then_some(count.as_str()),
                marker: None,
                reserved: 0.0,
            },
            None => HeaderTail::badge(self.idle_badge()),
        };
        draw_pane_frame_badged(canvas, text, m, body, title, tail, style().pane_bg);
        self.scroll = clamp_scroll(self.scroll, height, view.h);
        let scroll = self.scroll;
        let marked = self.range();
        let hits = self.search.as_ref();
        let laid = self.laid.as_ref().expect("laid out by content_height");
        for (index, line) in laid.lines.iter().enumerate() {
            let top = view.y + line.y - scroll;
            if top + line.height < view.y || top > view.bottom() {
                continue;
            }
            match line.deco {
                Some(Deco::Rule { x, w }) => {
                    let thickness = m.scale.round().max(1.0);
                    canvas.fill_rect(
                        Rect {
                            x: view.x + x,
                            y: (top + line.height / 2.0).round(),
                            w,
                            h: thickness,
                        },
                        style().doc_rule,
                    );
                }
                Some(Deco::Code { x, w }) => canvas.fill_rect(
                    Rect { x: view.x + x, y: top, w, h: line.height },
                    style().doc_code_bg,
                ),
                Some(Deco::Quote { x }) => canvas.fill_rect(
                    Rect {
                        x: view.x + x,
                        y: top,
                        w: (2.0 * m.scale).round().max(1.0),
                        h: line.height,
                    },
                    style().doc_quote_bar,
                ),
                None => {}
            }
            if let Some(search) = hits {
                for (at, (line_index, range)) in search.hits.iter().enumerate() {
                    if *line_index != index {
                        continue;
                    }
                    let x0 = x_at(line, range.start, &*text);
                    let x1 = x_at(line, range.end, &*text);
                    if x1 <= x0 {
                        continue;
                    }
                    // The hit the keys are on is drawn as a selection; the
                    // rest are marked, so the page shows where else the
                    // query lands without pretending the caret is there.
                    let color = if search.current == Some(at) {
                        style().selected_bg
                    } else {
                        style().marked_bg
                    };
                    canvas.fill_rect(Rect { x: view.x + x0, y: top, w: x1 - x0, h: line.height }, color);
                }
            }
            if let Some((start, end)) = marked
                && index >= start.line
                && index <= end.line
            {
                let from = if index == start.line { start.offset } else { 0 };
                let to = if index == end.line { end.offset } else { line.text.len() };
                let x0 = x_at(line, from, &*text);
                let x1 = x_at(line, to, &*text);
                if x1 > x0 {
                    canvas.fill_rect(
                        Rect { x: view.x + x0, y: top, w: x1 - x0, h: line.height },
                        style().selected_bg,
                    );
                }
            }
            for seg in &line.segs {
                text.draw_text(
                    canvas,
                    &seg.text,
                    view.x + seg.x,
                    top + line.baseline,
                    seg.size,
                    seg.color,
                    view,
                );
            }
        }
        let content = pane_content(body, m);
        self.scrollbar.draw(canvas, content, self.scroll, height, m.scale);
    }

    fn draw_sidebar(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) {
        let sidebar = Self::sidebar_rect(rect, m);
        let content = draw_pane_frame(canvas, text, m, sidebar, lb::HELP_TOPICS);
        for (index, entry) in self.rows().into_iter().enumerate() {
            let row = Rect {
                x: content.x,
                y: content.y + index as f64 * m.row_height,
                w: content.w,
                h: m.row_height,
            };
            if row.bottom() > content.bottom() {
                break;
            }
            // The row the keys are on carries the fill: the open topic
            // itself, or the section of it the page is showing.
            let (title, indent, marked, resting) = match entry {
                Row::Topic(topic) => (
                    self.entries[topic].title,
                    m.pad * 2.0,
                    topic == self.selected && self.section.is_none(),
                    style().text,
                ),
                Row::Section(section) => (
                    self.entries[self.selected].sections[section].title.as_str(),
                    m.pad * 4.0,
                    self.section == Some(section),
                    style().dim_text,
                ),
            };
            let color = if marked {
                canvas.fill_rect(row, style().selected_bg);
                style().selected_text
            } else {
                resting
            };
            let baseline = m.baseline_in(row.y, m.row_height);
            text.draw_text(canvas, title, row.x + indent, baseline, m.font_size, color, row);
        }
        // The seam between the two panes.
        canvas.fill_rect(
            Rect {
                x: sidebar.right() - m.scale.round().max(1.0),
                y: sidebar.y,
                w: m.scale.round().max(1.0),
                h: sidebar.h,
            },
            style().splitter,
        );
    }

    /// The open topic, by the name the sidebar gives it.
    pub fn topic(&self) -> &'static str {
        self.entries.get(self.selected).map_or("", |entry| entry.title)
    }

    pub fn scroll(&self) -> f64 {
        self.scroll
    }

    /// Opens the topic an earlier visit was reading, at the place it was
    /// left. A topic the documentation no longer has keeps the first one.
    pub fn restore(&mut self, topic: &str, scroll: f64) {
        let Some(index) = self.entries.iter().position(|entry| entry.title == topic) else {
            return;
        };
        self.selected = index;
        self.selection = None;
        self.section = None;
        self.laid = None;
        // Clamped by the frame that draws it, which is what knows how tall
        // the topic laid out.
        self.scroll = scroll.max(0.0);
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.entries.len() || index == self.selected {
            return false;
        }
        self.selected = index;
        self.scroll = 0.0;
        self.selection = None;
        self.section = None;
        true
    }

    /// The sidebar, top to bottom: every topic, with the sections of the
    /// open one written under it.
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for index in 0..self.entries.len() {
            rows.push(Row::Topic(index));
            if index == self.selected {
                rows.extend((0..self.entries[index].sections.len()).map(Row::Section));
            }
        }
        rows
    }

    /// Where a section of the open topic starts on the page, from the top
    /// of the topic. `None` before the topic has been laid out.
    fn section_y(&self, index: usize) -> Option<f64> {
        let block = self.entries[self.selected].sections.get(index)?.block;
        let laid = self.laid.as_ref()?;
        laid.lines.iter().find(|line| line.block == block).map(|line| line.y)
    }

    /// The section the top of the page has reached, which is the one the
    /// sidebar marks while the reader scrolls.
    fn section_at(&self, scroll: f64) -> Option<usize> {
        let laid = self.laid.as_ref()?;
        let mut current = None;
        for (index, section) in self.entries[self.selected].sections.iter().enumerate() {
            let Some(line) = laid.lines.iter().find(|line| line.block == section.block) else {
                continue;
            };
            // Half a line of slack, so a heading drawn at the very top of
            // the view counts as reached.
            if line.y <= scroll + line.height / 2.0 {
                current = Some(index);
            } else {
                break;
            }
        }
        current
    }

    /// Takes the page to a section of the open topic.
    fn go_to_section(
        &mut self,
        index: usize,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        self.ensure_laid(Self::text_rect(rect, m).w, m, measure);
        let Some(y) = self.section_y(index) else { return false };
        self.scroll_to(y, rect, m, measure);
        // A section near the foot of a short page cannot reach the top of
        // the view, so the mark is set here rather than read back off the
        // scroll the clamp allowed.
        self.section = Some(index);
        true
    }

    /// Moves the keys to the next row of the sidebar, or the one before:
    /// through the open topic's sections, then on to the next topic.
    fn step_row(
        &mut self,
        forward: bool,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        let rows = self.rows();
        let at = rows
            .iter()
            .position(|row| match row {
                Row::Topic(index) => *index == self.selected && self.section.is_none(),
                Row::Section(index) => self.section == Some(*index),
            })
            .unwrap_or(0);
        let next = if forward { Some(at + 1) } else { at.checked_sub(1) };
        match next.and_then(|next| rows.get(next)).copied() {
            // Stepping back out of the first section is the open topic's
            // own row, which is the head of its page.
            Some(Row::Topic(index)) if index == self.selected => {
                self.scroll_to(0.0, rect, m, measure);
                self.section = None;
                true
            }
            Some(Row::Topic(index)) => self.select(index),
            Some(Row::Section(index)) => self.go_to_section(index, rect, m, measure),
            None => false,
        }
    }

    fn scroll_to(&mut self, scroll: f64, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        let view = Self::text_rect(rect, m);
        let height = self.content_height(rect, m, measure);
        self.scroll = clamp_scroll(scroll, height, view.h);
        self.section = self.section_at(self.scroll);
    }

    pub fn scroll_by(&mut self, pixels: f64, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        self.scroll_to(self.scroll - pixels, rect, m, measure);
    }

    /// True while a search bar is up, which is what makes Escape put the
    /// bar away rather than close the window.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    fn start_search(&mut self) {
        self.search = Some(Search {
            input: TextInput::new(String::new()),
            hits: Vec::new(),
            current: None,
            generation: self.generation,
            origin: (self.selected, self.scroll),
        });
    }

    /// Puts the bar away. A cancelled search goes back to the topic and
    /// the place it started from; an accepted one stays on its hit.
    fn end_search(&mut self, cancel: bool, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        let Some(search) = self.search.take() else { return };
        if !cancel {
            return;
        }
        let (topic, scroll) = search.origin;
        if topic != self.selected {
            self.selected = topic;
            self.laid = None;
            self.selection = None;
        }
        self.scroll_to(scroll, rect, m, measure);
    }

    /// Finds the hits again where the pass that drew the page renumbered
    /// the lines they name.
    fn refind(&mut self) {
        if self.search.as_ref().is_some_and(|search| search.generation != self.generation) {
            self.find_hits(true);
        }
    }

    /// Walks the laid-out lines for the query. `keep` holds the keys on
    /// the hit they were on, which is what a relayout wants and a changed
    /// query does not.
    ///
    /// A hit is found within one laid-out line, so a query long enough to
    /// wrap is not one the page can point at.
    fn find_hits(&mut self, keep: bool) {
        let generation = self.generation;
        let scroll = self.scroll;
        let Some(laid) = &self.laid else { return };
        let Some(search) = &mut self.search else { return };
        let previous = if keep { search.current } else { None };
        search.generation = generation;
        search.hits.clear();
        if let Some(pattern) = search.pattern() {
            for (index, line) in laid.lines.iter().enumerate() {
                for found in pattern.find_iter(&line.text) {
                    search.hits.push((index, found.start()..found.end()));
                }
            }
        }
        search.current = match previous {
            Some(index) if index < search.hits.len() => Some(index),
            // A fresh query starts at the first hit from where the reader
            // already is, so typing does not throw the page to the top.
            _ if !search.hits.is_empty() => Some(
                search
                    .hits
                    .iter()
                    .position(|(line, _)| laid.lines[*line].y >= scroll)
                    .unwrap_or(0),
            ),
            _ => None,
        };
    }

    /// Moves to the next hit, or the previous one, wrapping at the ends.
    fn step_hit(&mut self, forward: bool) {
        let Some(search) = &mut self.search else { return };
        let Some(index) = search.current else { return };
        let count = search.hits.len();
        search.current = Some(if forward {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        });
    }

    /// Scrolls the hit the keys are on into view, leaving it where it is
    /// when it is already there.
    fn show_hit(&mut self, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        let view = Self::text_rect(rect, m);
        let target = (|| {
            let search = self.search.as_ref()?;
            let (line, _) = search.hits.get(search.current?)?;
            let box_ = self.laid.as_ref()?.lines.get(*line)?;
            Some(if box_.y < self.scroll {
                box_.y
            } else if box_.y + box_.height > self.scroll + view.h {
                box_.y + box_.height - view.h
            } else {
                self.scroll
            })
        })();
        if let Some(scroll) = target {
            self.scroll_to(scroll, rect, m, measure);
        }
    }

    /// Where the open topic holds nothing the query matches, opens the
    /// next topic that does. The sidebar is walked from the one below the
    /// open topic, so a search runs through the documentation in the order
    /// it is listed in.
    fn follow_query(&mut self, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        let Some(search) = &self.search else { return };
        if !search.hits.is_empty() {
            return;
        }
        let Some(pattern) = search.pattern() else { return };
        let count = self.entries.len();
        let found = (1..=count)
            .map(|step| (self.selected + step) % count)
            .find(|index| pattern.is_match(&self.entries[*index].text));
        let Some(index) = found else { return };
        self.selected = index;
        self.scroll = 0.0;
        self.laid = None;
        self.ensure_laid(Self::text_rect(rect, m).w, m, measure);
        self.find_hits(false);
    }

    /// One press while the search bar is up. Every press is the bar's:
    /// what it does not spend on stepping through the hits goes into the
    /// query.
    fn search_key(
        &mut self,
        press: &KeyPress,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> KeyFlow {
        if press.is_modifier() {
            return KeyFlow::Handled;
        }
        if press.named() == Some(NamedKey::Escape)
            || (press.ctrl && !press.alt && press.key_is('g'))
        {
            self.end_search(true, rect, m, measure);
            return KeyFlow::Handled;
        }
        // The keys that open a search step through what it found once one
        // is up, and so does Enter.
        let stepping = ((press.cmd || press.ctrl)
            && !press.alt
            && (press.key_is('f') || press.key_is('g')))
            || (!press.cmd && !press.ctrl && !press.alt && press.named() == Some(NamedKey::Enter));
        if stepping {
            self.step_hit(!press.shift);
            self.show_hit(rect, m, measure);
            return KeyFlow::Handled;
        }
        let Some(search) = &mut self.search else { return KeyFlow::Handled };
        if search.input.key(press) == TextInputAction::Changed {
            self.find_hits(false);
            self.follow_query(rect, m, measure);
            self.show_hit(rect, m, measure);
        }
        KeyFlow::Handled
    }

    pub fn key(
        &mut self,
        press: &KeyPress,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> KeyFlow {
        let view = Self::text_rect(rect, m);
        let page = (view.h - m.line_height).max(m.line_height);
        if self.searching() {
            return self.search_key(press, rect, m, measure);
        }
        if press.cmd && !press.ctrl && !press.alt && press.key_is('f') {
            self.start_search();
            return KeyFlow::Handled;
        }
        // Ctrl-J/K walk the sidebar, matching the folder tree in the main
        // window: through the open topic's sections, then on to the next
        // topic. The plain keys scroll what is shown.
        if press.ctrl && !press.cmd && !press.alt {
            // A press at the first or last topic is still the window's;
            // letting it pass would hand Ctrl-K to nothing.
            if press.key_is('j') {
                self.step_row(true, rect, m, measure);
                return KeyFlow::Handled;
            }
            if press.key_is('k') {
                self.step_row(false, rect, m, measure);
                return KeyFlow::Handled;
            }
            if press.key_is('f') {
                self.start_search();
                return KeyFlow::Handled;
            }
            if press.key_is('v') {
                self.scroll_to(self.scroll + page, rect, m, measure);
                return KeyFlow::Handled;
            }
            return KeyFlow::Pass;
        }
        if press.alt && !press.ctrl && !press.cmd && press.key_is('v') {
            self.scroll_to(self.scroll - page, rect, m, measure);
            return KeyFlow::Handled;
        }
        if !press.plain() {
            return KeyFlow::Pass;
        }
        let named = press.named();
        if press.key_is('j') || named == Some(NamedKey::ArrowDown) {
            self.scroll_to(self.scroll + m.row_height, rect, m, measure);
        } else if press.key_is('k') || named == Some(NamedKey::ArrowUp) {
            self.scroll_to(self.scroll - m.row_height, rect, m, measure);
        } else if named == Some(NamedKey::PageDown) || named == Some(NamedKey::Space) {
            self.scroll_to(self.scroll + page, rect, m, measure);
        } else if named == Some(NamedKey::PageUp) {
            self.scroll_to(self.scroll - page, rect, m, measure);
        } else if named == Some(NamedKey::Home) {
            self.scroll_to(0.0, rect, m, measure);
        } else if named == Some(NamedKey::End) {
            self.scroll_to(f64::MAX / 2.0, rect, m, measure);
        } else if named == Some(NamedKey::Escape) {
            return if self.clear_selection() { KeyFlow::Handled } else { KeyFlow::Pass };
        } else {
            return KeyFlow::Pass;
        }
        KeyFlow::Handled
    }

    /// A press on the scrollbar; the caller routes the drag back here.
    pub fn scrollbar_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        let content = pane_content(Self::body_rect(rect, m), m);
        let height = self.content_height(rect, m, measure);
        match self.scrollbar.mouse_down(x, y, content, self.scroll, height, m.scale) {
            Some(scroll) => {
                self.scroll_to(scroll, rect, m, measure);
                true
            }
            None => false,
        }
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics, measure: &dyn Measure) {
        let content = pane_content(Self::body_rect(rect, m), m);
        let height = self.content_height(rect, m, measure);
        if let Some(scroll) = self.scrollbar.drag_to(y, content, height, m.scale) {
            self.scroll_to(scroll, rect, m, measure);
        }
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    /// The selection, ordered down the page.
    fn range(&self) -> Option<(Spot, Spot)> {
        let (anchor, focus) = self.selection?;
        Some(if anchor <= focus { (anchor, focus) } else { (focus, anchor) })
    }

    /// The place in the topic under the cursor.
    fn spot_at(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> Option<Spot> {
        let view = Self::text_rect(rect, m);
        self.ensure_laid(view.w, m, measure);
        let scroll = self.scroll;
        let laid = self.laid.as_ref()?;
        let down = y - view.y + scroll;
        let along = x - view.x;
        let line = laid
            .lines
            .iter()
            .position(|line| down < line.y + line.height)
            .unwrap_or(laid.lines.len().saturating_sub(1));
        let box_ = laid.lines.get(line)?;
        Some(Spot { line, offset: offset_at(box_, along, measure) })
    }

    /// Starts a selection where the topic was pressed. `true` when the
    /// press changed what is drawn.
    pub fn press(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        if !Self::body_rect(rect, m).contains(x, y) {
            return false;
        }
        let had = self.selection.is_some();
        let spot = self.spot_at(x, y, rect, m, measure);
        self.selection = spot.map(|spot| (spot, spot));
        self.selecting = spot.is_some();
        had || self.selection.is_some()
    }

    /// True while a press is extending the topic's own selection, so the
    /// window leaves the drag to it.
    pub fn selecting(&self) -> bool {
        self.selecting
    }

    /// Extends the selection to the cursor mid-drag.
    pub fn drag_to(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        if !self.selecting {
            return false;
        }
        let Some(spot) = self.spot_at(x, y, rect, m, measure) else { return false };
        match &mut self.selection {
            Some((_, focus)) if *focus != spot => {
                *focus = spot;
                true
            }
            _ => false,
        }
    }

    /// The link under the cursor, if the run there came from one.
    fn link_at(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> Option<String> {
        let view = Self::text_rect(rect, m);
        if !view.contains(x, y) {
            return None;
        }
        self.ensure_laid(view.w, m, measure);
        let scroll = self.scroll;
        let laid = self.laid.as_ref()?;
        let down = y - view.y + scroll;
        let along = x - view.x;
        let line = laid.lines.iter().find(|line| down < line.y + line.height)?;
        if down < line.y {
            return None;
        }
        line.segs
            .iter()
            .find(|seg| {
                along >= seg.x && along < seg.x + measure.measure_str(&seg.text, seg.size)
            })?
            .link
            .clone()
    }

    /// The topic a link's destination names: a file among the topics, with
    /// any `#fragment` and `./` dropped. `None` for anything else — a URL,
    /// or a page that is not a topic — which stays unfollowed text.
    fn topic_for(&self, destination: &str) -> Option<usize> {
        let file = destination.split('#').next()?.trim_start_matches("./");
        if file.is_empty() {
            return None;
        }
        self.entries.iter().position(|entry| entry.file == Some(file))
    }

    /// Ends a drag, and follows the link the click landed on. A drag that
    /// selected text is a selection, not a click, and follows nothing.
    pub fn mouse_released(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> Followed {
        let dragged = self.range().is_some_and(|(start, end)| start != end);
        self.selecting = false;
        if dragged {
            return Followed::Nothing;
        }
        match self.link_at(x, y, rect, m, measure) {
            Some(destination) => self.follow(&destination),
            None => Followed::Nothing,
        }
    }

    /// Opens the topic `destination` names, or hands anything else back.
    pub fn follow(&mut self, destination: &str) -> Followed {
        match self.topic_for(destination) {
            Some(topic) => {
                self.clear_selection();
                if self.select(topic) { Followed::Topic } else { Followed::Nothing }
            }
            None => Followed::Link(destination.to_string()),
        }
    }

    /// Selects the whole topic on screen. False before the first draw has
    /// laid one out, or when the topic has no lines.
    pub fn select_all(&mut self) -> bool {
        let Some(laid) = &self.laid else { return false };
        let Some(last) = laid.lines.len().checked_sub(1) else { return false };
        let end = Spot { line: last, offset: laid.lines[last].text.len() };
        self.selection = Some((Spot { line: 0, offset: 0 }, end));
        self.selecting = false;
        true
    }

    /// The selected text, its lines joined by newlines.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.range()?;
        let laid = self.laid.as_ref()?;
        let mut out = String::new();
        for index in start.line..=end.line {
            let line = laid.lines.get(index)?;
            let from = if index == start.line { start.offset } else { 0 };
            let to = if index == end.line { end.offset } else { line.text.len() };
            let (from, to) = (from.min(line.text.len()), to.min(line.text.len()));
            if from < to && line.text.is_char_boundary(from) && line.text.is_char_boundary(to) {
                out.push_str(&line.text[from..to]);
            }
            if index < end.line {
                out.push('\n');
            }
        }
        (!out.trim().is_empty()).then_some(out)
    }

    fn clear_selection(&mut self) -> bool {
        self.selecting = false;
        self.selection.take().is_some()
    }

    /// A click anywhere in the window; `true` when it changed what is shown.
    pub fn click(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        measure: &dyn Measure,
    ) -> bool {
        let sidebar = Self::sidebar_rect(rect, m);
        if !sidebar.contains(x, y) {
            return false;
        }
        let content = pane_content(sidebar, m);
        let rows = self.rows();
        let Some(index) = row_at(y, content.y, 0.0, m.row_height, rows.len()) else {
            return false;
        };
        match rows[index] {
            Row::Topic(topic) => self.select(topic),
            Row::Section(section) => self.go_to_section(section, rect, m, measure),
        }
    }
}

/// Lays a parsed topic out into positioned lines. Returns them and the
/// total height.
fn layout(
    doc: &Doc,
    width: f64,
    m: &UiMetrics,
    measure: &dyn Measure,
) -> (Vec<LineBox>, f64) {
    let mut lines = Lines::new(measure);
    let mut y = 0.0;
    let gap = (m.line_height * 0.55).round();
    for (index, block) in doc.blocks.iter().enumerate() {
        lines.at_block(index);
        if index > 0 {
            y += block_gap(block, gap);
        }
        let indent = block.indent as f64 * INDENT_PADS * m.pad
            + if block.quoted { m.pad * 1.5 } else { 0.0 };
        let quote = block.quoted.then_some(Deco::Quote { x: indent - m.pad });
        match &block.kind {
            BlockKind::Rule => {
                lines.push(y, m.line_height, m.ascent, Vec::new(), Some(Deco::Rule { x: 0.0, w: width }));
                y += m.line_height;
            }
            BlockKind::Heading(level) => {
                let size = m.font_size * HEADING_SCALE[(*level as usize - 1).min(5)];
                let own = (m.line_height * f64::from(size / m.font_size)).round();
                let ascent = (m.ascent * f64::from(size / m.font_size)).round();
                let height = (own * LINE_SPACING).round();
                let baseline = ((height - own) / 2.0 + ascent).round();
                let wrapped =
                    wrap(&block.spans, (width - indent).max(1.0), size, measure, style().doc_heading);
                for segs in wrapped {
                    lines.push(y, height, baseline, shift(segs, indent), quote);
                    y += height;
                }
                // A rule under the top two levels, the way a page separates
                // its sections.
                if *level <= 2 {
                    let rule_height = (m.line_height * 0.5).round();
                    let rule = Some(Deco::Rule { x: indent, w: (width - indent).max(0.0) });
                    lines.push(y, rule_height, rule_height, Vec::new(), rule);
                    y += rule_height;
                }
            }
            BlockKind::Code => {
                let pad_line = (m.line_height * 0.35).round();
                let x = indent + m.pad;
                let w = (width - indent).max(0.0);
                let slab = Some(Deco::Code { x: indent, w });
                let height = (m.line_height * CODE_SPACING).round();
                let baseline = ((height - m.line_height) / 2.0 + m.ascent).round();
                lines.push(y, pad_line, pad_line, Vec::new(), slab);
                y += pad_line;
                for source in &block.lines {
                    let seg = Seg {
                        text: source.clone(),
                        x,
                        size: m.font_size,
                        color: style().doc_code,
                        start: 0,
                        link: None,
                    };
                    lines.push(y, height, baseline, vec![seg], slab);
                    y += height;
                }
                lines.push(y, pad_line, pad_line, Vec::new(), slab);
                y += pad_line;
            }
            BlockKind::Paragraph => {
                let height = (m.line_height * LINE_SPACING).round();
                let baseline = ((height - m.line_height) / 2.0 + m.ascent).round();
                let marker_width = match &block.marker {
                    Some(marker) => measure.measure_str(marker, m.font_size) + m.pad,
                    None => 0.0,
                };
                let text_x = indent + marker_width;
                let wrapped = wrap(
                    &block.spans,
                    (width - text_x).max(1.0),
                    m.font_size,
                    measure,
                    style().text,
                );
                for (row, segs) in wrapped.into_iter().enumerate() {
                    let mut segs = shift(segs, text_x);
                    if row == 0
                        && let Some(marker) = &block.marker
                    {
                        segs.insert(
                            0,
                            Seg {
                                text: marker.clone(),
                                x: indent,
                                size: m.font_size,
                                color: style().doc_marker,
                                start: 0,
                                link: None,
                            },
                        );
                    }
                    lines.push(y, height, baseline, segs, quote);
                    y += height;
                }
            }
            BlockKind::Table => {
                y = layout_table(block, indent, width, m, measure, y, &mut lines);
            }
        }
    }
    (lines.out, y)
}

/// The space above a block. Headings get more air than the run of prose
/// they open.
fn block_gap(block: &Block, gap: f64) -> f64 {
    match block.kind {
        BlockKind::Heading(level) if level <= 2 => (gap * 2.0).round(),
        BlockKind::Heading(_) => (gap * 1.5).round(),
        // Consecutive list items read as one list, not as separate blocks.
        BlockKind::Paragraph if block.marker.is_some() => (gap * 0.3).round(),
        _ => gap,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_table(
    block: &Block,
    indent: f64,
    width: f64,
    m: &UiMetrics,
    measure: &dyn Measure,
    mut y: f64,
    lines: &mut Lines,
) -> f64 {
    let columns = block.cells.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return y;
    }
    let available = (width - indent).max(1.0);
    let gutter = m.pad * 1.5;
    let text_width = (available - gutter * (columns - 1) as f64).max(1.0);
    // Natural widths first; the columns are then squeezed in proportion,
    // never below their widest word, which cannot wrap and would otherwise
    // run under the column beside it.
    let mut natural = vec![0.0f64; columns];
    let mut floor = vec![0.0f64; columns];
    for row in &block.cells {
        for (column, cell) in row.iter().enumerate() {
            let plain: String = cell.iter().map(|span| span.text.as_str()).collect();
            natural[column] = natural[column].max(measure.measure_str(&plain, m.font_size));
            for span in cell {
                for word in span.text.split_whitespace() {
                    floor[column] = floor[column].max(measure.measure_str(word, m.font_size));
                }
            }
        }
    }
    let widths = column_widths(&natural, &floor, text_width);

    for (index, row) in block.cells.iter().enumerate() {
        let header = index == 0;
        let color = if header { style().doc_heading } else { style().text };
        let empty = Vec::new();
        let wrapped: Vec<Vec<Vec<Seg>>> = widths
            .iter()
            .enumerate()
            .map(|(column, width)| {
                let cell = row.get(column).unwrap_or(&empty);
                wrap(cell, *width, m.font_size, measure, color)
            })
            .collect();
        let rows = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let height = (m.line_height * LINE_SPACING).round();
        let baseline = ((height - m.line_height) / 2.0 + m.ascent).round();
        for line in 0..rows {
            let mut segs = Vec::new();
            let mut x = indent;
            for (column, cell) in wrapped.iter().enumerate() {
                if let Some(cell_line) = cell.get(line) {
                    segs.extend(shift(cell_line.clone(), x));
                }
                x += widths[column] + gutter;
            }
            lines.push(y, height, baseline, segs, None);
            y += height;
        }
        if header {
            let rule_height = (m.line_height * 0.4).round();
            let rule = Some(Deco::Rule { x: indent, w: available });
            lines.push(y, rule_height, rule_height, Vec::new(), rule);
            y += rule_height;
        }
    }
    y
}

/// How wide each column gets.
///
/// A column that fits its fair share of the row keeps its natural width,
/// and the columns too wide for their share split what is left in
/// proportion. Squeezing every column in proportion instead is what makes
/// a table of short keys against long prose wrap the keys: the keys need a
/// few percent of the row, so they lose a few percent of very little, and
/// `mark read / mark unread` breaks across two lines while the prose beside
/// it has room to spare.
///
/// `floor` is the widest unbreakable word of each column. A squeezed
/// column keeps at least that much while the floors fit the row; the
/// share above the floors is what gets split in proportion.
fn column_widths(natural: &[f64], floor: &[f64], available: f64) -> Vec<f64> {
    let mut widths = natural.to_vec();
    if natural.iter().sum::<f64>() <= available {
        return widths;
    }
    // Settling one column raises the share left for the rest, which can let
    // a further column fit; hence the loop rather than one pass.
    let mut settled = vec![false; natural.len()];
    let mut spare = available;
    let mut unsettled = natural.len();
    while unsettled > 0 {
        let share = spare / unsettled as f64;
        let fits = natural
            .iter()
            .enumerate()
            .find(|(index, width)| !settled[*index] && **width <= share)
            .map(|(index, _)| index);
        let Some(index) = fits else { break };
        settled[index] = true;
        spare -= natural[index];
        unsettled -= 1;
    }
    let wide: f64 = natural
        .iter()
        .enumerate()
        .filter(|(index, _)| !settled[*index])
        .map(|(_, width)| *width)
        .sum();
    if wide <= 0.0 {
        return widths;
    }
    let unsettled = |index: &usize| !settled[*index];
    let floors: f64 = (0..natural.len()).filter(unsettled).map(|i| floor[i]).sum();
    if floors <= spare {
        let extra = spare - floors;
        let above = |i: usize| (natural[i] - floor[i]).max(0.0);
        let stretch: f64 = (0..natural.len()).filter(unsettled).map(above).sum();
        for (index, width) in widths.iter_mut().enumerate() {
            if !settled[index] {
                let grow = if stretch > 0.0 { above(index) / stretch * extra } else { 0.0 };
                *width = floor[index] + grow;
            }
        }
    } else {
        for (index, width) in widths.iter_mut().enumerate() {
            if !settled[index] {
                *width = natural[index] / wide * spare;
            }
        }
    }
    widths
}

fn shift(segs: Vec<Seg>, by: f64) -> Vec<Seg> {
    segs.into_iter().map(|seg| Seg { x: seg.x + by, ..seg }).collect()
}

/// Greedy word wrap over styled spans. `fallback` colors the normal runs,
/// so a heading's plain text takes the heading color while its code spans
/// and links keep their own.
fn wrap(
    spans: &[Span],
    width: f64,
    size: f32,
    measure: &dyn Measure,
    fallback: Color,
) -> Vec<Vec<Seg>> {
    let color = |style: SpanStyle| match style {
        SpanStyle::Normal => fallback,
        style => style.color(),
    };
    let mut lines: Vec<Vec<Seg>> = Vec::new();
    let mut current: Vec<Seg> = Vec::new();
    let mut x = 0.0;
    // Whether the next word is preceded by a space. It outlives the span
    // it was seen in: `the ` and `**From**` arrive as two spans, and the
    // space between them belongs to the end of the first.
    let mut spacing = false;
    for span in spans {
        let mut rest = span.text.as_str();
        while !rest.is_empty() {
            spacing |= rest.starts_with(char::is_whitespace);
            let trimmed = rest.trim_start();
            if trimmed.is_empty() {
                break;
            }
            let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
            let (word, remainder) = trimmed.split_at(end);
            rest = remainder;
            let spaced = spacing && !current.is_empty();
            spacing = false;
            let piece = if spaced { format!(" {word}") } else { word.to_string() };
            let advance = measure.measure_str(&piece, size);
            if x + advance > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                x = 0.0;
            } else if spaced {
                place(&mut current, &mut x, " ", size, measure, color(span.style), &span.link);
            }
            // A word wider than the line on its own breaks between
            // characters: overrunning would put it under whatever stands
            // to the right, such as the next table column.
            let mut word = word;
            while measure.measure_str(word, size) > width - x {
                let cut = longest_fitting_prefix(word, width - x, size, measure);
                if cut == 0 || cut == word.len() {
                    break;
                }
                let (head, tail) = word.split_at(cut);
                place(&mut current, &mut x, head, size, measure, color(span.style), &span.link);
                lines.push(std::mem::take(&mut current));
                x = 0.0;
                word = tail;
            }
            place(&mut current, &mut x, word, size, measure, color(span.style), &span.link);
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// The byte length of the longest prefix of `word` no wider than `width`,
/// at least one character when nothing fits.
fn longest_fitting_prefix(word: &str, width: f64, size: f32, measure: &dyn Measure) -> usize {
    let mut cut = 0;
    for (index, ch) in word.char_indices() {
        let end = index + ch.len_utf8();
        if measure.measure_str(&word[..end], size) > width && cut > 0 {
            break;
        }
        cut = end;
    }
    cut
}

fn place(
    line: &mut Vec<Seg>,
    x: &mut f64,
    piece: &str,
    size: f32,
    measure: &dyn Measure,
    color: Color,
    link: &Option<String>,
) {
    match line.last_mut() {
        // Same style: one shaped run instead of one per word. Two links
        // running together stay apart, so a click lands on one of them.
        Some(last) if last.color == color && last.size == size && &last.link == link => {
            last.text.push_str(piece);
        }
        _ => line.push(Seg {
            text: piece.to_string(),
            x: *x,
            size,
            color,
            start: 0,
            link: link.clone(),
        }),
    }
    *x += measure.measure_str(piece, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in font: every character one unit wide.
    struct Mono;

    impl Measure for Mono {
        fn measure_str(&self, text: &str, _size: f32) -> f64 {
            text.chars().count() as f64
        }
    }

    fn plain(line: &LineBox) -> String {
        line.segs.iter().map(|seg| seg.text.as_str()).collect()
    }

    /// A press of one character, with the modifiers it was held under.
    fn chord(key: &winit::keyboard::Key, ctrl: bool, cmd: bool) -> KeyPress<'_> {
        KeyPress { key, key_unmodified: None, text: None, cmd, shift: false, ctrl, alt: false }
    }

    /// A press that types one character into the search bar.
    fn typed<'a>(key: &'a winit::keyboard::Key, text: &'a str) -> KeyPress<'a> {
        KeyPress {
            key,
            key_unmodified: None,
            text: Some(text),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        }
    }

    fn named(key: &winit::keyboard::Key) -> KeyPress<'_> {
        KeyPress {
            key,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        }
    }

    #[test]
    fn only_the_documentation_browser_names_the_search_key() {
        assert!(HelpView::new(&crate::gui::keys::Keymap::default()).idle_badge().is_some());
        let about = HelpView::with_topics(vec![Topic {
            title: "One",
            file: Some("one.md"),
            source: "# One\n".into(),
        }]);
        assert!(about.idle_badge().is_none());
    }

    /// A view holding two topics of known text, searched over a pane wide
    /// enough that nothing wraps.
    fn searchable() -> (HelpView, Rect, UiMetrics) {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.entries.truncate(2);
        view.entries[0].doc = parse("# One\n\nsalmon and trout\n\nsalmon again\n");
        view.entries[0].text = doc_text(&view.entries[0].doc);
        view.entries[1].doc = parse("# Two\n\na herring swims here\n");
        view.entries[1].text = doc_text(&view.entries[1].doc);
        (view, Rect { x: 0.0, y: 0.0, w: 1000.0, h: 1000.0 }, metrics())
    }

    /// A view of two topics with sections of known height, laid out over a
    /// pane short enough that a section below the first is off screen.
    fn sectioned() -> (HelpView, Rect, UiMetrics) {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.entries.truncate(2);
        let page = |name: &str| {
            // The tail is long enough that the last section can reach the
            // top of the view, so a page scrolled to it says so.
            format!("# {name}\n\n## First\n\n{0}\n\n## Second\n\n{0}\n\n## Third\n\n{1}\n", "prose ".repeat(30), "prose ".repeat(200))
        };
        for (index, name) in ["One", "Two"].into_iter().enumerate() {
            view.entries[index].doc = parse(&page(name));
            view.entries[index].text = doc_text(&view.entries[index].doc);
            view.entries[index].sections = sections(&view.entries[index].doc);
        }
        let (rect, m) = (Rect { x: 0.0, y: 0.0, w: 400.0, h: 120.0 }, metrics());
        view.ensure_laid(HelpView::text_rect(rect, &m).w, &m, &Mono);
        (view, rect, m)
    }

    #[test]
    fn the_sidebar_lists_the_open_topics_sections_and_no_others() {
        let (mut view, _, _) = sectioned();

        assert_eq!(
            view.rows(),
            vec![
                Row::Topic(0),
                Row::Section(0),
                Row::Section(1),
                Row::Section(2),
                Row::Topic(1),
            ],
        );

        view.select(1);
        assert_eq!(
            view.rows(),
            vec![
                Row::Topic(0),
                Row::Topic(1),
                Row::Section(0),
                Row::Section(1),
                Row::Section(2),
            ],
        );
    }

    #[test]
    fn a_section_is_named_by_its_heading() {
        let (view, _, _) = sectioned();
        let named: Vec<_> =
            view.entries[0].sections.iter().map(|section| section.title.as_str()).collect();
        assert_eq!(named, ["First", "Second", "Third"]);
    }

    #[test]
    fn ctrl_j_walks_the_sections_before_reaching_the_next_topic() {
        let (mut view, rect, m) = sectioned();
        let j = winit::keyboard::Key::Character("j".into());
        let step = |view: &mut HelpView| {
            view.key(&chord(&j, true, false), rect, &m, &Mono);
        };

        for section in 0..3 {
            step(&mut view);
            assert_eq!(view.section, Some(section), "at section {section}");
            assert_eq!(view.selected, 0);
        }
        step(&mut view);
        assert_eq!(view.selected, 1);
        assert_eq!(view.section, None);
    }

    #[test]
    fn walking_to_a_section_takes_the_page_to_it() {
        let (mut view, rect, m) = sectioned();
        let j = winit::keyboard::Key::Character("j".into());

        view.key(&chord(&j, true, false), rect, &m, &Mono);
        view.key(&chord(&j, true, false), rect, &m, &Mono);

        let second = view.section_y(1).expect("the second section was laid out");
        assert_eq!(view.scroll, second);
    }

    #[test]
    fn ctrl_k_walks_back_up_the_sidebar() {
        let (mut view, rect, m) = sectioned();
        let j = winit::keyboard::Key::Character("j".into());
        let k = winit::keyboard::Key::Character("k".into());
        for _ in 0..4 {
            view.key(&chord(&j, true, false), rect, &m, &Mono);
        }
        assert_eq!(view.selected, 1);

        // The topic above is closed, so it is reached at its own row, and
        // its sections open under it again.
        view.key(&chord(&k, true, false), rect, &m, &Mono);
        assert_eq!((view.selected, view.section, view.scroll), (0, None, 0.0));

        view.key(&chord(&j, true, false), rect, &m, &Mono);
        assert_eq!(view.section, Some(0));

        // Back out of the first section is the topic's own row.
        view.key(&chord(&k, true, false), rect, &m, &Mono);
        assert_eq!((view.selected, view.section), (0, None));
    }

    #[test]
    fn a_click_on_a_section_row_takes_the_page_to_it() {
        let (mut view, rect, m) = sectioned();
        let sidebar = pane_content(HelpView::sidebar_rect(rect, &m), &m);
        // The third row of the sidebar: the topic, its first section, then
        // its second.
        let y = sidebar.y + 2.5 * m.row_height;

        assert!(view.click(sidebar.x + 1.0, y, rect, &m, &Mono));

        assert_eq!(view.section, Some(1));
        assert_eq!(view.scroll, view.section_y(1).expect("laid out"));
    }

    #[test]
    fn scrolling_marks_the_section_the_page_has_reached() {
        let (mut view, rect, m) = sectioned();
        let third = view.section_y(2).expect("laid out");

        view.scroll_to(third, rect, &m, &Mono);

        assert_eq!(view.section, Some(2));

        view.scroll_to(0.0, rect, &m, &Mono);
        assert_eq!(view.section, None);
    }

    /// Types a query into a view whose search bar is already up.
    fn type_query(view: &mut HelpView, query: &str, rect: Rect, m: &UiMetrics) {
        for character in query.chars() {
            let key = winit::keyboard::Key::Character(character.to_string().into());
            let text = character.to_string();
            view.key(&typed(&key, &text), rect, m, &Mono);
        }
    }

    #[test]
    fn ctrl_f_opens_a_search_and_typing_finds_what_the_topic_says() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());

        assert_eq!(view.key(&chord(&f, true, false), rect, &m, &Mono), KeyFlow::Handled);
        assert!(view.searching());

        type_query(&mut view, "salmon", rect, &m);
        let search = view.search.as_ref().expect("a search is up");
        assert_eq!(search.hits.len(), 2);
        assert_eq!(search.current, Some(0));
    }

    #[test]
    fn cmd_f_opens_the_same_search() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());

        assert_eq!(view.key(&chord(&f, false, true), rect, &m, &Mono), KeyFlow::Handled);
        assert!(view.searching());
    }

    #[test]
    fn enter_walks_the_hits_and_wraps_at_the_last() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());
        view.key(&chord(&f, true, false), rect, &m, &Mono);
        type_query(&mut view, "salmon", rect, &m);

        let enter = winit::keyboard::Key::Named(NamedKey::Enter);
        view.key(&named(&enter), rect, &m, &Mono);
        assert_eq!(view.search.as_ref().expect("a search").current, Some(1));
        view.key(&named(&enter), rect, &m, &Mono);
        assert_eq!(view.search.as_ref().expect("a search").current, Some(0));
    }

    #[test]
    fn a_query_the_open_topic_lacks_opens_the_topic_that_has_it() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());
        view.key(&chord(&f, true, false), rect, &m, &Mono);

        type_query(&mut view, "herring", rect, &m);

        assert_eq!(view.selected, 1);
        assert_eq!(view.search.as_ref().expect("a search").hits.len(), 1);
    }

    #[test]
    fn escape_puts_the_search_away_and_leaves_the_next_one_to_the_window() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());
        view.key(&chord(&f, true, false), rect, &m, &Mono);
        type_query(&mut view, "herring", rect, &m);

        let escape = winit::keyboard::Key::Named(NamedKey::Escape);
        assert_eq!(view.key(&named(&escape), rect, &m, &Mono), KeyFlow::Handled);
        assert!(!view.searching());
        // Cancelling goes back to the topic the search started from.
        assert_eq!(view.selected, 0);
        // With nothing of its own left, the press is the window's, which is
        // what closes it.
        assert_eq!(view.key(&named(&escape), rect, &m, &Mono), KeyFlow::Pass);
    }

    #[test]
    fn a_hit_below_the_fold_is_scrolled_to() {
        let (mut view, rect, m) = searchable();
        let tall = "# One\n\n".to_string() + &"filler\n\n".repeat(200) + "salmon\n";
        view.entries[0].doc = parse(&tall);
        view.entries[0].text = doc_text(&view.entries[0].doc);
        let short = Rect { h: 200.0, ..rect };
        let f = winit::keyboard::Key::Character("f".into());
        view.key(&chord(&f, true, false), short, &m, &Mono);

        type_query(&mut view, "salmon", short, &m);

        assert!(view.scroll > 0.0, "the page stayed at the top");
    }

    #[test]
    fn a_relayout_finds_the_hits_again() {
        let (mut view, rect, m) = searchable();
        let f = winit::keyboard::Key::Character("f".into());
        view.key(&chord(&f, true, false), rect, &m, &Mono);
        type_query(&mut view, "salmon", rect, &m);

        // A narrower pane renumbers the lines the hits name.
        view.ensure_laid(200.0, &m, &Mono);
        view.refind();

        let search = view.search.as_ref().expect("a search is up");
        assert_eq!(search.generation, view.generation);
        assert_eq!(search.hits.len(), 2);
    }

    #[test]
    fn headings_paragraphs_and_rules_become_blocks_in_order() {
        let doc = parse("# Title\n\nsome prose\n\n---\n");
        let kinds: Vec<_> = doc.blocks.iter().map(|block| block.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![BlockKind::Heading(1), BlockKind::Paragraph, BlockKind::Rule]
        );
    }

    #[test]
    fn inline_styles_split_a_paragraph_into_runs() {
        let doc = parse("plain **strong** `code` [link](x)\n");
        let styles: Vec<_> =
            doc.blocks[0].spans.iter().map(|span| span.style).collect();
        assert_eq!(
            styles,
            vec![
                SpanStyle::Normal,
                SpanStyle::Strong,
                SpanStyle::Normal,
                SpanStyle::Code,
                SpanStyle::Normal,
                SpanStyle::Link,
            ]
        );
    }

    #[test]
    fn list_items_carry_a_marker_and_nest() {
        let doc = parse("- one\n- two\n  - deeper\n");
        let markers: Vec<_> =
            doc.blocks.iter().map(|block| (block.marker.clone(), block.indent)).collect();
        assert_eq!(markers.len(), 3);
        assert!(markers.iter().all(|(marker, _)| marker.is_some()));
        assert_eq!(markers[0].1, 1);
        assert_eq!(markers[2].1, 2);
    }

    #[test]
    fn an_ordered_list_numbers_its_items_from_its_start() {
        let doc = parse("3. third\n4. fourth\n");
        let markers: Vec<_> =
            doc.blocks.iter().filter_map(|block| block.marker.clone()).collect();
        assert_eq!(markers, vec!["3.".to_string(), "4.".to_string()]);
    }

    #[test]
    fn a_fenced_block_keeps_its_lines_unwrapped() {
        let doc = parse("```\nfirst line\nsecond line\n```\n");
        assert_eq!(doc.blocks[0].kind, BlockKind::Code);
        assert_eq!(doc.blocks[0].lines, vec!["first line", "second line"]);
    }

    #[test]
    fn a_quote_marks_its_blocks() {
        let doc = parse("> quoted\n\nnot quoted\n");
        assert!(doc.blocks[0].quoted);
        assert!(!doc.blocks[1].quoted);
    }

    #[test]
    fn a_table_keeps_its_header_row_first() {
        let doc = parse("| a | b |\n|---|---|\n| 1 | 2 |\n");
        let table = &doc.blocks[0];
        assert_eq!(table.kind, BlockKind::Table);
        assert_eq!(table.cells.len(), 2);
        assert_eq!(table.cells[0].len(), 2);
        assert_eq!(table.cells[1][1][0].text, "2");
    }

    #[test]
    fn wrapping_keeps_words_whole_and_inside_the_width() {
        let spans = vec![Span::new("aaa bbb ccc ddd", SpanStyle::Normal)];
        let lines = wrap(&spans, 7.0, 1.0, &Mono, style().text);
        let rows: Vec<String> = lines
            .iter()
            .map(|segs| segs.iter().map(|seg| seg.text.as_str()).collect())
            .collect();
        assert_eq!(rows, vec!["aaa bbb".to_string(), "ccc ddd".to_string()]);
    }

    #[test]
    fn a_wrapped_line_starts_at_the_left_edge() {
        let spans = vec![Span::new("aaa bbb ccc", SpanStyle::Normal)];
        let lines = wrap(&spans, 7.0, 1.0, &Mono, style().text);
        assert_eq!(lines[1][0].x, 0.0);
    }

    #[test]
    fn a_space_at_the_end_of_a_run_survives_into_the_next_one() {
        // The space belongs to the run that ends, not to the one that
        // starts, so it is the easy one to drop.
        let spans = vec![
            Span::new("the ", SpanStyle::Normal),
            Span::new("From", SpanStyle::Strong),
            Span::new(" part", SpanStyle::Normal),
        ];
        let lines = wrap(&spans, 100.0, 1.0, &Mono, style().text);
        let row: String = lines[0].iter().map(|seg| seg.text.as_str()).collect();
        assert_eq!(row, "the From part");
    }

    #[test]
    fn a_parsed_paragraph_keeps_the_spaces_around_its_styled_words() {
        let doc = parse("edited with **c d**, and `from:` or a [link](x) after it\n");
        let (lines, _) = layout(&doc, 1000.0, &metrics(), &Mono);
        assert_eq!(plain(&lines[0]), "edited with c d, and from: or a link after it");
    }

    #[test]
    fn styled_runs_keep_their_own_colors() {
        let spans = vec![
            Span::new("see ", SpanStyle::Normal),
            Span::new("here", SpanStyle::Link),
        ];
        let lines = wrap(&spans, 100.0, 1.0, &Mono, style().text);
        assert_eq!(lines[0][0].color, style().text);
        assert_eq!(lines[0][1].color, style().link);
    }

    fn metrics() -> UiMetrics {
        UiMetrics {
            font_size: 1.0,
            line_height: 10.0,
            ascent: 8.0,
            // The fixture's face has no line gap, so its ink fills the line box.
            ink_height: 10.0,
            scale: 1.0,
            row_height: 12.0,
            header_height: 14.0,
            pad: 4.0,
        }
    }

    #[test]
    fn laid_out_lines_run_down_the_page_without_overlapping() {
        let doc = parse("# Title\n\nsome prose that is long enough to wrap a few times\n");
        let (lines, height) = layout(&doc, 40.0, &metrics(), &Mono);
        assert!(lines.len() > 2);
        for pair in lines.windows(2) {
            assert!(pair[1].y >= pair[0].y + pair[0].height - 0.01);
        }
        let last = lines.last().expect("laid out something");
        assert!(height >= last.y + last.height);
    }

    #[test]
    fn a_list_item_draws_its_marker_before_its_text() {
        let doc = parse("- item\n");
        let (lines, _) = layout(&doc, 100.0, &metrics(), &Mono);
        let line = &lines[0];
        assert_eq!(line.segs[0].text, "•");
        assert!(line.segs[1].x > line.segs[0].x);
        assert!(plain(line).contains("item"));
    }

    #[test]
    fn a_code_block_is_backed_and_padded() {
        let doc = parse("```\ncode\n```\n");
        let (lines, _) = layout(&doc, 100.0, &metrics(), &Mono);
        assert!(lines.iter().all(|line| matches!(line.deco, Some(Deco::Code { .. }))));
        assert!(lines.iter().any(|line| plain(line) == "code"));
        // A blank line of background above and below the source.
        assert!(lines.len() >= 3);
    }

    #[test]
    fn a_quoted_paragraph_gets_a_bar_and_an_indent() {
        let doc = parse("> quoted\n");
        let (lines, _) = layout(&doc, 100.0, &metrics(), &Mono);
        assert!(matches!(lines[0].deco, Some(Deco::Quote { .. })));
        assert!(lines[0].segs[0].x > 0.0);
    }

    #[test]
    fn a_narrow_column_keeps_its_width_when_a_wider_one_can_give() {
        let widths = column_widths(&[10.0, 90.0], &[0.0, 0.0], 60.0);
        assert_eq!(widths[0], 10.0);
        assert_eq!(widths[1], 50.0);
    }

    #[test]
    fn columns_that_all_overrun_their_share_split_the_width_in_proportion() {
        let widths = column_widths(&[60.0, 40.0], &[0.0, 0.0], 50.0);
        assert!(widths[0] > widths[1]);
        assert!((widths.iter().sum::<f64>() - 50.0).abs() < 0.01);
    }

    #[test]
    fn columns_that_all_fit_are_left_alone() {
        assert_eq!(column_widths(&[10.0, 20.0], &[0.0, 0.0], 100.0), vec![10.0, 20.0]);
    }

    #[test]
    fn a_squeezed_column_keeps_its_widest_word() {
        let widths = column_widths(&[40.0, 90.0], &[30.0, 5.0], 60.0);
        assert!(widths[0] >= 30.0, "{widths:?}");
        assert!((widths.iter().sum::<f64>() - 60.0).abs() < 0.01);
    }

    #[test]
    fn floors_wider_than_the_row_fall_back_to_proportion() {
        let widths = column_widths(&[60.0, 40.0], &[50.0, 30.0], 50.0);
        assert!((widths.iter().sum::<f64>() - 50.0).abs() < 0.01);
    }

    #[test]
    fn a_word_wider_than_the_line_breaks_between_characters() {
        let spans = vec![Span::new("ab cdefghijkl m", SpanStyle::Normal)];
        let lines = wrap(&spans, 5.0, 1.0, &Mono, style().text);
        let rows: Vec<String> = lines
            .iter()
            .map(|segs| segs.iter().map(|seg| seg.text.as_str()).collect())
            .collect();
        assert_eq!(rows, vec!["ab", "cdefg", "hijkl", "m"]);
    }

    #[test]
    fn a_long_key_stays_clear_of_the_prose_beside_it() {
        let doc = parse(
            "| Written | Does |\n|---|---|\n\
             | count [icon|folder|folder:<path>] [color <color>] [background <color>] \
             | draws the number of matching messages on the icon and beside the folders holding them |\n",
        );
        let m = metrics();
        let (lines, _) = layout(&doc, 80.0, &m, &Mono);
        for line in &lines {
            let mut right_edge = 0.0f64;
            let mut segs: Vec<_> = line.segs.iter().collect();
            segs.sort_by(|a, b| a.x.total_cmp(&b.x));
            for seg in segs {
                assert!(seg.x >= right_edge, "overlap at {} in {:?}", seg.x, line.text);
                right_edge = seg.x + Mono.measure_str(&seg.text, m.font_size);
            }
        }
    }

    #[test]
    fn a_column_of_keys_beside_prose_does_not_wrap() {
        let doc = parse(
            "| Written | Matches |\n|---|---|\n\
             | mark read / mark unread | sets the seen flag on the message it matched |\n",
        );
        let (lines, _) = layout(&doc, 90.0, &metrics(), &Mono);
        assert!(
            lines.iter().any(|line| line.text.starts_with("mark read / mark unread")),
            "the key column wrapped: {:?}",
            lines.iter().map(|line| line.text.clone()).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn table_columns_are_squeezed_to_fit_the_width() {
        let wide = "| aaaaaaaaaaaaaaaaaaaa | bbbbbbbbbbbbbbbbbbbb |\n|---|---|\n| 1 | 2 |\n";
        let doc = parse(wide);
        let (lines, _) = layout(&doc, 20.0, &metrics(), &Mono);
        for line in &lines {
            for seg in &line.segs {
                assert!(seg.x < 20.0, "a cell starts past the pane at {}", seg.x);
            }
        }
    }

    #[test]
    fn every_shipped_topic_lays_out() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        assert!(!view.entries.is_empty());
        for index in 0..view.entries.len() {
            view.selected = index;
            view.laid = None;
            let laid = view.ensure_laid(400.0, &metrics(), &Mono);
            assert!(laid.height > 0.0, "{} laid out to nothing", view.entries[index].title);
        }
    }

    #[test]
    fn the_layout_is_reused_until_the_topic_or_the_width_changes() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        let m = metrics();
        view.ensure_laid(400.0, &m, &Mono);
        let first = view.laid.as_ref().map(|laid| laid.lines.len());
        view.ensure_laid(400.0, &m, &Mono);
        assert_eq!(view.laid.as_ref().map(|laid| laid.lines.len()), first);
        view.ensure_laid(200.0, &m, &Mono);
        assert_eq!(view.laid.as_ref().expect("laid out").width, 200.0);
    }

    #[test]
    fn prose_lines_stand_further_apart_than_the_font_demands() {
        let m = metrics();
        let doc = parse("some prose\n\n```\ncode\n```\n");
        let (lines, _) = layout(&doc, 1000.0, &m, &Mono);
        let prose = lines.iter().find(|line| line.text == "some prose").expect("the prose");
        let code = lines.iter().find(|line| line.text == "code").expect("the code");
        assert!(prose.height > m.line_height);
        // A code block's lines belong together and get less air.
        assert!(code.height < prose.height);
        assert!(prose.baseline >= m.ascent);
    }

    #[test]
    fn a_line_carries_the_text_its_runs_spell() {
        let doc = parse("- item **bold** end\n");
        let (lines, _) = layout(&doc, 1000.0, &metrics(), &Mono);
        // The marker sits clear of the text, so copying the line keeps them
        // apart.
        assert_eq!(lines[0].text, "\u{2022} item bold end");
    }

    #[test]
    fn a_copied_table_row_keeps_its_columns_apart() {
        let doc = parse("| a | b |\n|---|---|\n| one | two |\n");
        let (lines, _) = layout(&doc, 1000.0, &metrics(), &Mono);
        let row = lines.iter().find(|line| line.text.contains("one")).expect("a body row");
        assert_eq!(row.text, "one two");
    }

    #[test]
    fn a_position_along_a_line_and_its_offset_agree() {
        let doc = parse("alpha beta gamma\n");
        let (lines, _) = layout(&doc, 1000.0, &metrics(), &Mono);
        let line = &lines[0];
        for offset in [0, 5, 10, line.text.len()] {
            let x = x_at(line, offset, &Mono);
            assert_eq!(offset_at(line, x, &Mono), offset, "at offset {offset}");
        }
    }

    #[test]
    fn a_selection_reads_the_same_dragged_either_way() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.ensure_laid(400.0, &metrics(), &Mono);
        let far = Spot { line: 2, offset: 3 };
        view.selection = Some((Spot { line: 0, offset: 0 }, far));
        let forwards = view.selected_text().expect("something is selected");
        assert_eq!(forwards.lines().count(), 3);
        view.selection = Some((far, Spot { line: 0, offset: 0 }));
        assert_eq!(view.selected_text(), Some(forwards));
    }

    #[test]
    fn moving_to_another_topic_drops_the_selection() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.ensure_laid(400.0, &metrics(), &Mono);
        view.selection = Some((Spot { line: 0, offset: 0 }, Spot { line: 1, offset: 1 }));
        assert!(view.select(1));
        assert!(view.selected_text().is_none());
    }

    #[test]
    fn a_link_keeps_its_destination_all_the_way_to_the_drawn_run() {
        let doc = parse("see [Configuration](configuration.md) for the keys\n");
        let (lines, _) = layout(&doc, 400.0, &metrics(), &Mono);
        let seg = lines[0]
            .segs
            .iter()
            .find(|seg| seg.text.trim() == "Configuration")
            .expect("the link is its own run");
        assert_eq!(seg.link.as_deref(), Some("configuration.md"));
        // The prose around it is not clickable.
        assert!(lines[0].segs.iter().any(|seg| seg.link.is_none()));
    }

    #[test]
    fn a_destination_names_a_topic_by_file_and_nothing_else_does() {
        let view = HelpView::new(&crate::gui::keys::Keymap::default());
        let configuration = view.topic_for("configuration.md").expect("a topic");
        assert_eq!(view.entries[configuration].title, "Configuration");
        // A fragment or a leading `./` still names the file.
        assert_eq!(view.topic_for("./configuration.md#ui"), Some(configuration));
        assert_eq!(view.topic_for("https://example.com/configuration.md"), None);
        assert_eq!(view.topic_for("rule-language.md"), None);
        assert_eq!(view.topic_for(""), None);
    }

    #[test]
    fn a_link_to_no_topic_is_handed_back_and_changes_nothing() {
        let mut view = HelpView::with_topics(vec![Topic {
            title: "Page",
            file: Some("page.md"),
            source: std::borrow::Cow::Borrowed("# Page

<https://example.com>
"),
        }]);
        assert_eq!(
            view.follow("https://example.com"),
            Followed::Link("https://example.com".to_string())
        );
        // The open topic is the only one, so following it moves nowhere.
        assert_eq!(view.follow("page.md"), Followed::Nothing);
        assert_eq!(view.topic(), "Page");
    }

    #[test]
    fn every_cross_reference_in_a_shipped_topic_opens_one() {
        let view = HelpView::new(&crate::gui::keys::Keymap::default());
        for entry in &view.entries {
            for block in &entry.doc.blocks {
                let cells = block.cells.iter().flatten().flatten();
                for span in block.spans.iter().chain(cells) {
                    let Some(destination) = &span.link else { continue };
                    assert!(
                        view.topic_for(destination).is_some(),
                        "{} links to {destination}, which is no topic",
                        entry.title,
                    );
                }
            }
        }
    }

    #[test]
    fn a_click_on_a_cross_reference_opens_the_topic_it_names() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.entries[0].doc = parse("see [Configuration](configuration.md)\n");
        let (rect, m) = (Rect { x: 0.0, y: 0.0, w: 1000.0, h: 1000.0 }, metrics());
        let text = HelpView::text_rect(rect, &m);
        view.ensure_laid(text.w, &m, &Mono);

        let laid = view.laid.as_ref().expect("laid out");
        let line = &laid.lines[0];
        let seg = line.segs.iter().find(|seg| seg.link.is_some()).expect("a link");
        let (x, y) = (text.x + seg.x + 1.0, text.y + line.y + line.height / 2.0);

        assert_eq!(view.mouse_released(x, y, rect, &m, &Mono), Followed::Topic);
        assert_eq!(view.entries[view.selected].title, "Configuration");
    }

    #[test]
    fn a_drag_that_ended_on_a_link_selected_text_rather_than_followed_it() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.entries[0].doc = parse("see [Configuration](configuration.md)\n");
        let (rect, m) = (Rect { x: 0.0, y: 0.0, w: 1000.0, h: 1000.0 }, metrics());
        let text = HelpView::text_rect(rect, &m);
        view.ensure_laid(text.w, &m, &Mono);

        let laid = view.laid.as_ref().expect("laid out");
        let line = &laid.lines[0];
        let seg = line.segs.iter().find(|seg| seg.link.is_some()).expect("a link");
        let (x, y) = (text.x + seg.x + 1.0, text.y + line.y + line.height / 2.0);

        view.selection = Some((Spot { line: 0, offset: 0 }, Spot { line: 0, offset: 4 }));
        assert_eq!(view.mouse_released(x, y, rect, &m, &Mono), Followed::Nothing);
        assert_eq!(view.selected, 0);
    }

    #[test]
    fn selecting_a_topic_returns_to_its_top() {
        let mut view = HelpView::new(&crate::gui::keys::Keymap::default());
        view.scroll = 120.0;
        assert!(view.select(1));
        assert_eq!(view.scroll, 0.0);
        assert_eq!(view.selected, 1);
        // Selecting what is already shown changes nothing.
        assert!(!view.select(1));
        assert!(!view.select(view.entries.len()));
    }
}
